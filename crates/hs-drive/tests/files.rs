mod common;

use axum::{
    body::Body,
    http::{Method, StatusCode},
};
use common::{app, enc};
use hs_api_types::v1::Role;
use serde_json::json;

#[tokio::test]
async fn upload_list_download_round_trip() {
    let app = app().await;
    let ana = app.user(Role::Member);

    assert_eq!(
        app.mkdir(&ana, "home", "/Photos").await.status,
        StatusCode::CREATED
    );
    let res = app
        .upload(&ana, "home", "/Photos/beach.jpg", b"jpeg bytes")
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.json());
    let entry = res.json();
    assert_eq!(entry["path"], "/Photos/beach.jpg");
    assert_eq!(entry["kind"], "file");
    assert_eq!(entry["size"], 10);
    assert_eq!(entry["mimeType"], "image/jpeg");

    assert_eq!(app.list(&ana, "home", "/Photos").await, ["beach.jpg"]);

    let res = app.get(&ana, "/home/content?path=/Photos/beach.jpg").await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.bytes, b"jpeg bytes");
    assert_eq!(res.headers["content-type"], "image/jpeg");
    assert!(res.headers.contains_key("last-modified"));
}

#[tokio::test]
async fn range_requests_return_partial_content() {
    let app = app().await;
    let ana = app.user(Role::Member);
    app.upload(&ana, "home", "/movie.mp4", b"0123456789").await;

    let res = app
        .send(
            Some(&ana),
            Method::GET,
            "/home/content?path=/movie.mp4",
            &[("range", "bytes=2-5")],
            Body::empty(),
        )
        .await;
    assert_eq!(res.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(res.bytes, b"2345");
    assert_eq!(res.headers["content-range"], "bytes 2-5/10");
}

#[tokio::test]
async fn listing_puts_folders_first_and_paginates() {
    let app = app().await;
    let ana = app.user(Role::Member);
    for f in ["b.txt", "A.txt", "c.txt"] {
        app.upload(&ana, "home", &format!("/{f}"), b"x").await;
    }
    for d in ["zeta", "Alpha"] {
        app.mkdir(&ana, "home", &format!("/{d}")).await;
    }
    assert_eq!(
        app.list(&ana, "home", "/").await,
        ["Alpha", "zeta", "A.txt", "b.txt", "c.txt"]
    );

    let mut names = Vec::new();
    let mut uri = "/home/entries?path=/&limit=2".to_owned();
    loop {
        let page = app.get(&ana, &uri).await.json();
        names.extend(
            page["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["name"].as_str().unwrap().to_owned()),
        );
        match page.get("nextCursor").and_then(|c| c.as_str()) {
            Some(c) => uri = format!("/home/entries?path=/&limit=2&cursor={}", enc(c)),
            None => break,
        }
    }
    assert_eq!(names, ["Alpha", "zeta", "A.txt", "b.txt", "c.txt"]);
}

#[tokio::test]
async fn upload_conflicts_unless_overwrite() {
    let app = app().await;
    let ana = app.user(Role::Member);
    app.upload(&ana, "home", "/a.txt", b"one").await;
    let res = app.upload(&ana, "home", "/a.txt", b"two").await;
    assert_eq!(res.status, StatusCode::CONFLICT);

    let res = app
        .send(
            Some(&ana),
            Method::PUT,
            "/home/content?path=/a.txt&overwrite=true",
            &[],
            Body::from("two"),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(
        app.get(&ana, "/home/content?path=/a.txt").await.bytes,
        b"two"
    );

    // Never overwrite a folder with a file.
    app.mkdir(&ana, "home", "/dir").await;
    let res = app
        .send(
            Some(&ana),
            Method::PUT,
            "/home/content?path=/dir&overwrite=true",
            &[],
            Body::from("x"),
        )
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn upload_into_missing_folder_is_not_found() {
    let app = app().await;
    let ana = app.user(Role::Member);
    let res = app.upload(&ana, "home", "/nope/a.txt", b"x").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn large_upload_streams_past_default_body_limit() {
    let app = app().await;
    let ana = app.user(Role::Member);
    let data = vec![7u8; 5 * 1024 * 1024];
    let res = app.upload(&ana, "home", "/big.bin", &data).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.json());
    assert_eq!(res.json()["size"], 5 * 1024 * 1024);
    // Temp files are cleaned up by the rename.
    assert_eq!(
        std::fs::read_dir(app.dir.path().join("tmp"))
            .unwrap()
            .count(),
        0
    );
}

#[tokio::test]
async fn move_rename_and_delete() {
    let app = app().await;
    let ana = app.user(Role::Member);
    app.mkdir(&ana, "home", "/docs").await;
    app.upload(&ana, "home", "/draft.txt", b"hi").await;

    let res = app
        .json(
            &ana,
            Method::POST,
            "/home/move",
            json!({ "from": "/draft.txt", "to": "/docs/final.txt" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json());
    assert_eq!(res.json()["path"], "/docs/final.txt");
    assert_eq!(app.list(&ana, "home", "/").await, ["docs"]);

    let res = app
        .json(
            &ana,
            Method::POST,
            "/home/move",
            json!({ "from": "/docs", "to": "/docs/inside" }),
        )
        .await;
    assert_eq!(
        res.status,
        StatusCode::BAD_REQUEST,
        "can't move into itself"
    );

    let res = app
        .send(
            Some(&ana),
            Method::DELETE,
            "/home/entry?path=/docs",
            &[],
            Body::empty(),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert!(app.list(&ana, "home", "/").await.is_empty());

    let res = app
        .send(
            Some(&ana),
            Method::DELETE,
            "/home/entry?path=/",
            &[],
            Body::empty(),
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "root can't be deleted");
}

#[tokio::test]
async fn create_folder_conflict() {
    let app = app().await;
    let ana = app.user(Role::Member);
    assert_eq!(
        app.mkdir(&ana, "home", "/x").await.status,
        StatusCode::CREATED
    );
    assert_eq!(
        app.mkdir(&ana, "home", "/x").await.status,
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn unicode_names_round_trip_and_set_content_disposition() {
    let app = app().await;
    let ana = app.user(Role::Member);
    let res = app.upload(&ana, "home", "/vacanță 🌊.txt", b"x").await;
    assert_eq!(res.status, StatusCode::CREATED);
    assert_eq!(app.list(&ana, "home", "/").await, ["vacanță 🌊.txt"]);
    let res = app
        .get(
            &ana,
            &format!("/home/content?path={}", enc("/vacanță 🌊.txt")),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let disposition = res.headers["content-disposition"].to_str().unwrap();
    assert!(
        disposition.starts_with("inline; filename*=UTF-8''vacan%C8%9B%C4%83%20"),
        "{disposition}"
    );
}

#[tokio::test]
async fn requires_authentication() {
    let app = app().await;
    let res = app
        .send(
            None,
            Method::GET,
            "/home/entries?path=/",
            &[],
            Body::empty(),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn unknown_space_is_bad_request() {
    let app = app().await;
    let ana = app.user(Role::Member);
    let res = app.get(&ana, "/everyone/entries?path=/").await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
}
