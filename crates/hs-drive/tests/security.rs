//! Attempts to escape a space or reach someone else's files.

mod common;

use axum::{
    body::Body,
    http::{Method, StatusCode},
};
use common::{app, enc};
use hs_api_types::v1::Role;
use hs_drive::paths::DrivePath;

#[test]
fn path_parsing_rejects_traversal_and_junk() {
    for bad in [
        "relative", "", "/..", "/a/../b", "/a/./b", "/a\\b", "/a\u{0}b", "/a\nb",
    ] {
        assert!(DrivePath::parse(bad).is_err(), "{bad:?} should be rejected");
    }
    assert!(DrivePath::parse(&format!("/{}", "a".repeat(256))).is_err());

    let ok = DrivePath::parse("//a///b/").unwrap();
    assert_eq!(ok.to_string(), "/a/b");
    assert!(DrivePath::parse("/").unwrap().is_root());
    assert_eq!(
        DrivePath::parse("/.hidden/..dots").unwrap().to_string(),
        "/.hidden/..dots"
    );
}

#[tokio::test]
async fn traversal_through_the_api_is_rejected() {
    let app = app().await;
    let ana = app.user(Role::Member);
    for path in ["/../../etc/passwd", "/x/../../..", "/%2e%2e/secret"] {
        let res = app.get(&ana, &format!("/home/content?path={path}")).await;
        assert!(
            res.status == StatusCode::BAD_REQUEST || res.status == StatusCode::NOT_FOUND,
            "{path}: {}",
            res.status
        );
        assert_ne!(res.status, StatusCode::OK);
    }
}

#[tokio::test]
async fn homes_are_private() {
    let app = app().await;
    let ana = app.user(Role::Member);
    let bob = app.user(Role::Admin); // even admins don't see others' homes
    app.upload(&ana, "home", "/diary.txt", b"secret").await;

    assert!(app.list(&bob, "home", "/").await.is_empty());
    let res = app.get(&bob, "/home/content?path=/diary.txt").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn shared_space_is_shared_and_read_only_for_children() {
    let app = app().await;
    let ana = app.user(Role::Member);
    let kid = app.user(Role::Child);
    assert_eq!(
        app.upload(&ana, "shared", "/family.jpg", b"img")
            .await
            .status,
        StatusCode::CREATED
    );
    assert_eq!(app.list(&kid, "shared", "/").await, ["family.jpg"]);
    assert_eq!(
        app.get(&kid, "/shared/content?path=/family.jpg")
            .await
            .bytes,
        b"img"
    );

    assert_eq!(
        app.upload(&kid, "shared", "/mine.jpg", b"x").await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.mkdir(&kid, "shared", "/kid").await.status,
        StatusCode::FORBIDDEN
    );
    let res = app
        .send(
            Some(&kid),
            Method::DELETE,
            "/shared/entry?path=/family.jpg",
            &[],
            Body::empty(),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    // Children still have a writable home.
    assert_eq!(
        app.upload(&kid, "home", "/drawing.png", b"x").await.status,
        StatusCode::CREATED
    );
}

#[cfg(unix)]
#[tokio::test]
async fn symlinks_cannot_escape_the_space() {
    use std::os::unix::fs::symlink;

    let app = app().await;
    let ana = app.user(Role::Member);
    app.mkdir(&ana, "home", "/inside").await; // creates the home dir too

    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), b"top secret").unwrap();
    let home = app.home_dir(&ana);
    symlink(outside.path().join("secret.txt"), home.join("link.txt")).unwrap();
    symlink(outside.path(), home.join("linkdir")).unwrap();

    // Not listed…
    assert_eq!(app.list(&ana, "home", "/").await, ["inside"]);
    // …and not reachable directly, as a file or as a folder to walk through.
    for path in ["/link.txt", "/linkdir/secret.txt"] {
        let res = app
            .get(&ana, &format!("/home/content?path={}", enc(path)))
            .await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{path}");
    }
    let res = app.get(&ana, "/home/entries?path=/linkdir").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    let res = app.upload(&ana, "home", "/linkdir/planted.txt", b"x").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert!(!outside.path().join("planted.txt").exists());

    // Deleting a symlink must never delete its target.
    let res = app
        .send(
            Some(&ana),
            Method::DELETE,
            "/home/entry?path=/linkdir",
            &[],
            Body::empty(),
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert!(outside.path().join("secret.txt").exists());
}
