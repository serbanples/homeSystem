mod common;

use std::{process::Command, time::Duration};

use axum::{
    body::Body,
    http::{Method, StatusCode},
};
use common::{app, TestApp, TestUser};
use hs_api_types::v1::Role;
use serde_json::json;

fn png(width: u32, height: u32) -> Vec<u8> {
    let img =
        image::RgbImage::from_fn(width, height, |x, _| image::Rgb([(x % 256) as u8, 80, 160]));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn dimensions(jpeg: &[u8]) -> (u32, u32) {
    let img = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg).unwrap();
    (img.width(), img.height())
}

async fn thumb(app: &TestApp, user: &TestUser, path: &str, size: &str) -> common::Res {
    app.get(
        user,
        &format!("/home/thumbnail?path={}&size={size}", common::enc(path)),
    )
    .await
}

fn thumb_files(app: &TestApp) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(app.dir.path().join("thumbs"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn image_thumbnails_keep_aspect_and_never_enlarge() {
    let app = app().await;
    let ana = app.user(Role::Member);
    app.upload(&ana, "home", "/wide.png", &png(800, 400)).await;
    app.upload(&ana, "home", "/tiny.png", &png(100, 50)).await;

    let res = thumb(&app, &ana, "/wide.png", "small").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json());
    assert_eq!(res.headers["content-type"], "image/jpeg");
    assert_eq!(res.headers["cache-control"], "private, max-age=86400");
    assert_eq!(dimensions(&res.bytes), (256, 128));

    let res = thumb(&app, &ana, "/wide.png", "large").await;
    assert_eq!(
        dimensions(&res.bytes),
        (800, 400),
        "smaller than 1024: kept as is"
    );

    let res = thumb(&app, &ana, "/tiny.png", "small").await;
    assert_eq!(dimensions(&res.bytes), (100, 50));
}

#[tokio::test]
async fn unsupported_or_broken_files_have_no_thumbnail() {
    let app = app().await;
    let ana = app.user(Role::Member);
    app.upload(&ana, "home", "/notes.txt", b"hello").await;
    app.upload(&ana, "home", "/broken.jpg", b"not really a jpeg")
        .await;

    assert_eq!(
        thumb(&app, &ana, "/notes.txt", "small").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        thumb(&app, &ana, "/missing.jpg", "small").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        thumb(&app, &ana, "/broken.jpg", "small").await.status,
        StatusCode::NOT_FOUND
    );
    // The failure is remembered instead of retried on every request.
    assert!(thumb_files(&app).iter().any(|n| n.ends_with(".none")));
    assert_eq!(
        thumb(&app, &ana, "/broken.jpg", "small").await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn thumbnails_survive_renames() {
    let app = app().await;
    let ana = app.user(Role::Member);
    app.upload(&ana, "home", "/a.png", &png(600, 600)).await;
    thumb(&app, &ana, "/a.png", "small").await;
    let before = thumb_files(&app);
    assert_eq!(before.len(), 1);

    app.json(
        &ana,
        Method::POST,
        "/home/move",
        json!({ "from": "/a.png", "to": "/b.png" }),
    )
    .await;
    assert_eq!(
        thumb(&app, &ana, "/b.png", "small").await.status,
        StatusCode::OK
    );
    assert_eq!(
        thumb_files(&app),
        before,
        "same file, same cached thumbnail"
    );

    // A new file at the same path gets a new thumbnail.
    app.send(
        Some(&ana),
        Method::PUT,
        "/home/content?path=/b.png&overwrite=true",
        &[],
        Body::from(png(300, 100)),
    )
    .await;
    let res = thumb(&app, &ana, "/b.png", "small").await;
    assert_eq!(dimensions(&res.bytes), (256, 85));
}

#[tokio::test]
async fn thumbnails_respect_access_and_work_through_share_links() {
    let app = app().await;
    let ana = app.user(Role::Member);
    let bob = app.user(Role::Member);
    app.mkdir(&ana, "home", "/Album").await;
    app.upload(&ana, "home", "/Album/p.png", &png(512, 512))
        .await;

    assert_eq!(
        thumb(&app, &bob, "/Album/p.png", "small").await.status,
        StatusCode::NOT_FOUND
    );
    let res = app
        .send(
            None,
            Method::GET,
            "/home/thumbnail?path=/Album/p.png",
            &[],
            Body::empty(),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);

    let token = app
        .json(
            &ana,
            Method::POST,
            "/home/shares",
            json!({ "path": "/Album" }),
        )
        .await
        .json()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let res = app
        .send(
            None,
            Method::GET,
            &format!("/public/{token}/thumbnail?path=/p.png"),
            &[],
            Body::empty(),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(dimensions(&res.bytes), (256, 256));
}

#[tokio::test]
async fn new_images_are_thumbnailed_in_the_background() {
    let app = app().await;
    tokio::spawn(hs_drive::thumbs::run_worker(app.state.clone()));
    tokio::time::sleep(Duration::from_millis(50)).await; // let it subscribe
    let ana = app.user(Role::Member);
    app.upload(&ana, "home", "/new.png", &png(400, 300)).await;

    for _ in 0..100 {
        if thumb_files(&app).iter().any(|n| n.ends_with("-256.jpg")) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no thumbnail was generated in the background");
}

#[tokio::test]
async fn video_thumbnails_use_ffmpeg() {
    let dir = tempfile::tempdir().unwrap();
    let video = dir.path().join("clip.mp4");
    let made = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=1:size=640x360:rate=10",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&video)
        .status();
    if !made.is_ok_and(|s| s.success()) {
        eprintln!("skipping: ffmpeg not available");
        return;
    }
    let app = app().await;
    let ana = app.user(Role::Member);
    app.upload(&ana, "home", "/clip.mp4", &std::fs::read(&video).unwrap())
        .await;

    let res = thumb(&app, &ana, "/clip.mp4", "small").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json());
    assert_eq!(dimensions(&res.bytes), (256, 144));
}
