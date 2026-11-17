mod common;

use std::time::Duration;

use axum::{
    body::{Body, Bytes},
    http::{Method, StatusCode},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use common::{app, app_with, Res, TestApp, TestUser};
use hs_api_types::v1::Role;
use hs_core::events::{drive::FileCreated, EventBus};
use hs_drive::{sweep, Settings};

const TUS: (&str, &str) = ("tus-resumable", "1.0.0");
const OCTETS: (&str, &str) = ("content-type", "application/offset+octet-stream");

fn metadata(path: &str, overwrite: bool) -> String {
    let mut meta = format!("path {}", STANDARD.encode(path));
    if overwrite {
        meta.push_str(&format!(",overwrite {}", STANDARD.encode("true")));
    }
    meta.push_str(",filename"); // key without value is allowed
    meta
}

/// POST a new upload; returns the response and the upload URI relative to
/// `/api/v1/drive`.
async fn create(
    app: &TestApp,
    user: &TestUser,
    space: &str,
    path: &str,
    length: u64,
) -> (Res, String) {
    create_with(app, user, space, &metadata(path, false), length).await
}

async fn create_with(
    app: &TestApp,
    user: &TestUser,
    space: &str,
    meta: &str,
    length: u64,
) -> (Res, String) {
    let length = length.to_string();
    let res = app
        .send(
            Some(user),
            Method::POST,
            &format!("/{space}/uploads"),
            &[TUS, ("upload-length", &length), ("upload-metadata", meta)],
            Body::empty(),
        )
        .await;
    let location = res
        .headers
        .get("location")
        .map(|l| {
            l.to_str()
                .unwrap()
                .strip_prefix("/api/v1/drive")
                .unwrap()
                .to_owned()
        })
        .unwrap_or_default();
    (res, location)
}

async fn patch(app: &TestApp, user: &TestUser, uri: &str, offset: u64, body: Body) -> Res {
    let offset = offset.to_string();
    app.send(
        Some(user),
        Method::PATCH,
        uri,
        &[TUS, OCTETS, ("upload-offset", &offset)],
        body,
    )
    .await
}

async fn head(app: &TestApp, user: &TestUser, uri: &str) -> Res {
    app.send(Some(user), Method::HEAD, uri, &[TUS], Body::empty())
        .await
}

fn header(res: &Res, name: &str) -> String {
    res.headers
        .get(name)
        .unwrap_or_else(|| panic!("missing {name}"))
        .to_str()
        .unwrap()
        .to_owned()
}

/// A body that delivers `data` and then fails, like a dropped connection.
fn interrupted(data: &[u8]) -> Body {
    let chunks: Vec<Result<Bytes, std::io::Error>> = vec![
        Ok(Bytes::copy_from_slice(data)),
        Err(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "connection reset",
        )),
    ];
    Body::from_stream(futures::stream::iter(chunks))
}

#[tokio::test]
async fn options_advertises_tus_without_auth() {
    let app = app_with(
        EventBus::memory(),
        Settings {
            max_upload_bytes: Some(1000),
            ..Settings::default()
        },
    )
    .await;
    let res = app
        .send(None, Method::OPTIONS, "/home/uploads", &[], Body::empty())
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(header(&res, "tus-version"), "1.0.0");
    assert_eq!(header(&res, "tus-resumable"), "1.0.0");
    assert_eq!(
        header(&res, "tus-extension"),
        "creation,termination,expiration"
    );
    assert_eq!(header(&res, "tus-max-size"), "1000");
}

#[tokio::test]
async fn upload_in_chunks_then_file_appears() {
    let app = app().await;
    let mut events = app.events.subscribe::<FileCreated>("t").await.unwrap();
    let ana = app.user(Role::Member);
    app.mkdir(&ana, "home", "/Videos").await;

    let (res, uri) = create(&app, &ana, "home", "/Videos/clip.mp4", 10).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.json());
    assert!(uri.starts_with("/home/uploads/"), "{uri}");
    assert!(header(&res, "upload-expires").ends_with(" GMT"));
    // Nothing visible until it's complete.
    assert!(app.list(&ana, "home", "/Videos").await.is_empty());

    let res = patch(&app, &ana, &uri, 0, Body::from("0123")).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.json());
    assert_eq!(header(&res, "upload-offset"), "4");

    let res = head(&app, &ana, &uri).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(header(&res, "upload-offset"), "4");
    assert_eq!(header(&res, "upload-length"), "10");
    assert_eq!(header(&res, "cache-control"), "no-store");

    let res = patch(&app, &ana, &uri, 4, Body::from("456789")).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(header(&res, "upload-offset"), "10");

    let res = app.get(&ana, "/home/content?path=/Videos/clip.mp4").await;
    assert_eq!(res.bytes, b"0123456789");
    let event = tokio::time::timeout(Duration::from_secs(5), events.next())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.event().path, "/Videos/clip.mp4");
    assert_eq!(event.event().size, 10);

    // The upload is gone once it's done, and so are its bytes.
    assert_eq!(head(&app, &ana, &uri).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        std::fs::read_dir(app.dir.path().join("uploads"))
            .unwrap()
            .count(),
        0
    );
}

#[tokio::test]
async fn interrupted_patch_keeps_received_bytes_and_resumes() {
    let app = app().await;
    let ana = app.user(Role::Member);
    let data: Vec<u8> = (0..3000u32).map(|i| (i % 251) as u8).collect();
    let (_, uri) = create(&app, &ana, "home", "/backup.bin", data.len() as u64).await;

    // The connection drops after 1200 bytes.
    let res = patch(&app, &ana, &uri, 0, interrupted(&data[..1200])).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);

    // The client asks where to resume and sends the rest.
    let res = head(&app, &ana, &uri).await;
    assert_eq!(header(&res, "upload-offset"), "1200");
    let res = patch(&app, &ana, &uri, 1200, Body::from(data[1200..].to_vec())).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.json());

    let res = app.get(&ana, "/home/content?path=/backup.bin").await;
    assert_eq!(res.bytes, data);
}

#[tokio::test]
async fn protocol_errors() {
    let app = app().await;
    let ana = app.user(Role::Member);
    let (_, uri) = create(&app, &ana, "home", "/a.txt", 5).await;

    // Wrong offset.
    let res = patch(&app, &ana, &uri, 3, Body::from("xx")).await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    // Missing Tus-Resumable.
    let res = app
        .send(
            Some(&ana),
            Method::PATCH,
            &uri,
            &[OCTETS, ("upload-offset", "0")],
            Body::from("x"),
        )
        .await;
    assert_eq!(res.status, StatusCode::PRECONDITION_FAILED);
    assert_eq!(res.json()["code"], "precondition_failed");
    // Wrong content type.
    let res = app
        .send(
            Some(&ana),
            Method::PATCH,
            &uri,
            &[TUS, ("content-type", "text/plain"), ("upload-offset", "0")],
            Body::from("x"),
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    // More bytes than declared: stored up to the length, then rejected.
    let res = patch(&app, &ana, &uri, 0, Body::from("123456789")).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(header(&head(&app, &ana, &uri).await, "upload-offset"), "5");
    // A deferred length isn't supported.
    let res = app
        .send(
            Some(&ana),
            Method::POST,
            "/home/uploads",
            &[
                TUS,
                ("upload-defer-length", "1"),
                ("upload-metadata", &metadata("/b", false)),
            ],
            Body::empty(),
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn creation_validates_destination_and_permissions() {
    let app = app().await;
    let ana = app.user(Role::Member);
    let kid = app.user(Role::Child);
    app.upload(&ana, "home", "/taken.txt", b"x").await;

    let (res, _) = create_with(&app, &ana, "home", "filename Zm9v", 3).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "path is required");
    let (res, _) = create_with(&app, &ana, "home", "path !!!", 3).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "bad base64");
    let (res, _) = create(&app, &ana, "home", "/../etc/passwd", 3).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    let (res, _) = create(&app, &ana, "home", "/missing/folder/x", 3).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    let (res, _) = create(&app, &ana, "home", "/taken.txt", 3).await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    let (res, _) = create(&app, &kid, "shared", "/x.txt", 3).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let (res, _) = create(&app, &ana, "home", "/huge", u64::MAX).await;
    assert_eq!(res.status, StatusCode::PAYLOAD_TOO_LARGE);

    // Overwrite replaces the file at the end.
    let (res, uri) = create_with(&app, &ana, "home", &metadata("/taken.txt", true), 3).await;
    assert_eq!(res.status, StatusCode::CREATED);
    patch(&app, &ana, &uri, 0, Body::from("new")).await;
    let res = app.get(&ana, "/home/content?path=/taken.txt").await;
    assert_eq!(res.bytes, b"new");
}

#[tokio::test]
async fn sizes_past_4_gib_are_accepted() {
    let app = app().await;
    let ana = app.user(Role::Member);
    let length = (4u64 << 30) + 1; // just over u32::MAX
    let (res, uri) = create(&app, &ana, "home", "/disk.img", length).await;
    if res.status == StatusCode::PAYLOAD_TOO_LARGE {
        eprintln!("skipping: less than 4 GiB free on this machine");
        return;
    }
    assert_eq!(res.status, StatusCode::CREATED);
    assert_eq!(
        header(&head(&app, &ana, &uri).await, "upload-length"),
        length.to_string()
    );
}

#[tokio::test]
async fn max_upload_size_is_enforced() {
    let app = app_with(
        EventBus::memory(),
        Settings {
            max_upload_bytes: Some(10),
            ..Settings::default()
        },
    )
    .await;
    let ana = app.user(Role::Member);
    let (res, _) = create(&app, &ana, "home", "/ok", 10).await;
    assert_eq!(res.status, StatusCode::CREATED);
    let (res, _) = create(&app, &ana, "home", "/big", 11).await;
    assert_eq!(res.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(res.json()["code"], "payload_too_large");
}

#[tokio::test]
async fn uploads_are_private_to_their_creator() {
    let app = app().await;
    let ana = app.user(Role::Member);
    let bob = app.user(Role::Member);
    let (_, uri) = create(&app, &ana, "shared", "/a.txt", 3).await;

    assert_eq!(head(&app, &bob, &uri).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        patch(&app, &bob, &uri, 0, Body::from("abc")).await.status,
        StatusCode::NOT_FOUND
    );
    let res = app
        .send(Some(&bob), Method::DELETE, &uri, &[TUS], Body::empty())
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    // Same id under the other space is not the same upload.
    let wrong_space = uri.replacen("/shared/", "/home/", 1);
    assert_eq!(
        head(&app, &ana, &wrong_space).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.send(None, Method::HEAD, &uri, &[TUS], Body::empty())
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn termination_discards_the_upload() {
    let app = app().await;
    let ana = app.user(Role::Member);
    let (_, uri) = create(&app, &ana, "home", "/a.txt", 10).await;
    patch(&app, &ana, &uri, 0, Body::from("abc")).await;

    let res = app
        .send(Some(&ana), Method::DELETE, &uri, &[TUS], Body::empty())
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(head(&app, &ana, &uri).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        std::fs::read_dir(app.dir.path().join("uploads"))
            .unwrap()
            .count(),
        0
    );
    assert!(app.list(&ana, "home", "/").await.is_empty());
}

#[tokio::test]
async fn empty_file_completes_on_creation() {
    let app = app().await;
    let ana = app.user(Role::Member);
    let (res, _) = create(&app, &ana, "home", "/empty.txt", 0).await;
    assert_eq!(res.status, StatusCode::CREATED);
    assert_eq!(app.list(&ana, "home", "/").await, ["empty.txt"]);
}

#[tokio::test]
async fn idle_uploads_expire_and_are_swept() {
    let app = app_with(
        EventBus::memory(),
        Settings {
            upload_expiry: Duration::ZERO,
            ..Settings::default()
        },
    )
    .await;
    let ana = app.user(Role::Member);
    let (res, uri) = create(&app, &ana, "home", "/a.txt", 10).await;
    assert_eq!(res.status, StatusCode::CREATED);
    assert_eq!(head(&app, &ana, &uri).await.status, StatusCode::NOT_FOUND);

    let report = sweep::sweep_once(&app.state).await.unwrap();
    assert_eq!(report.expired_uploads, 1);
    assert_eq!(
        std::fs::read_dir(app.dir.path().join("uploads"))
            .unwrap()
            .count(),
        0
    );
}

/// Uploads a real 4 GiB + 1 byte file. Slow and needs the disk space:
/// `cargo test -p hs-drive --test uploads -- --ignored`.
#[tokio::test]
#[ignore]
async fn real_upload_past_4_gib() {
    let app = app().await;
    let ana = app.user(Role::Member);
    let length = (4u64 << 30) + 1;
    let (res, uri) = create(&app, &ana, "home", "/big.bin", length).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.json());

    // Send it in 1 GiB PATCHes of 8 MiB chunks, like a client would.
    const CHUNK: u64 = 8 << 20;
    let mut offset = 0;
    while offset < length {
        let size = (1u64 << 30).min(length - offset);
        let chunks = (0..size.div_ceil(CHUNK)).map(move |i| {
            let n = CHUNK.min(size - i * CHUNK) as usize;
            Ok::<_, std::io::Error>(Bytes::from(vec![0xA5u8; n]))
        });
        let res = patch(
            &app,
            &ana,
            &uri,
            offset,
            Body::from_stream(futures::stream::iter(chunks)),
        )
        .await;
        assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.json());
        offset += size;
        assert_eq!(header(&res, "upload-offset"), offset.to_string());
    }
    let res = app.get(&ana, "/home/entry?path=/big.bin").await;
    assert_eq!(res.json()["size"], length);
}
