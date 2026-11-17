mod common;

use axum::{
    body::Body,
    http::{Method, StatusCode},
};
use common::{app, enc, Res, TestApp, TestUser};
use hs_api_types::v1::Role;
use serde_json::{json, Value};

async fn share(app: &TestApp, user: &TestUser, space: &str, body: Value) -> Res {
    app.json(user, Method::POST, &format!("/{space}/shares"), body)
        .await
}

/// Unauthenticated request to a public share URL (relative to /api/v1/drive).
async fn public(app: &TestApp, uri: &str) -> Res {
    app.send(None, Method::GET, uri, &[], Body::empty()).await
}

#[tokio::test]
async fn file_link_gives_anyone_read_access() {
    let app = app().await;
    let ana = app.user(Role::Member);
    app.upload(&ana, "home", "/holiday.mp4", b"0123456789")
        .await;

    let res = share(&app, &ana, "home", json!({ "path": "/holiday.mp4" })).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.json());
    let link = res.json();
    let token = link["token"].as_str().unwrap();
    assert_eq!(token.len(), 22);
    assert_eq!(link["url"], format!("/s/{token}"));
    assert_eq!(link["kind"], "file");
    assert!(link.get("expiresAt").is_none());

    let res = public(&app, &format!("/public/{token}")).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["name"], "holiday.mp4");
    assert_eq!(res.json()["size"], 10);
    assert_eq!(res.headers["referrer-policy"], "no-referrer");

    let res = public(&app, &format!("/public/{token}/content")).await;
    assert_eq!(res.bytes, b"0123456789");
    let res = app
        .send(
            None,
            Method::GET,
            &format!("/public/{token}/content"),
            &[("range", "bytes=2-3")],
            Body::empty(),
        )
        .await;
    assert_eq!(res.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(res.bytes, b"23");

    // A file link can't be used to reach anything else.
    let res = public(&app, &format!("/public/{token}/content?path=/other")).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn folder_link_allows_browsing_inside_only() {
    let app = app().await;
    let ana = app.user(Role::Member);
    app.mkdir(&ana, "shared", "/Trip").await;
    app.mkdir(&ana, "shared", "/Trip/Day 1").await;
    app.upload(&ana, "shared", "/Trip/Day 1/a.jpg", b"jpg")
        .await;
    app.upload(&ana, "shared", "/secret.txt", b"no").await;

    let token = share(&app, &ana, "shared", json!({ "path": "/Trip" }))
        .await
        .json()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let res = public(&app, &format!("/public/{token}/entries")).await;
    assert_eq!(res.status, StatusCode::OK);
    let items = res.json()["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1);
    assert_eq!(
        items[0]["path"], "/Day 1",
        "paths are relative to the share"
    );

    let res = public(
        &app,
        &format!("/public/{token}/entries?path={}", enc("/Day 1")),
    )
    .await;
    assert_eq!(res.json()["items"][0]["path"], "/Day 1/a.jpg");
    let res = public(
        &app,
        &format!("/public/{token}/content?path={}", enc("/Day 1/a.jpg")),
    )
    .await;
    assert_eq!(res.bytes, b"jpg");

    for escape in ["/../secret.txt", "/..", "/Day 1/../../secret.txt"] {
        let res = public(
            &app,
            &format!("/public/{token}/content?path={}", enc(escape)),
        )
        .await;
        assert!(
            res.status == StatusCode::BAD_REQUEST || res.status == StatusCode::NOT_FOUND,
            "{escape}"
        );
    }
}

#[tokio::test]
async fn expired_revoked_and_unknown_links_are_not_found() {
    let app = app().await;
    let ana = app.user(Role::Member);
    let bob = app.user(Role::Member);
    app.upload(&ana, "home", "/a.txt", b"x").await;

    let res = share(
        &app,
        &ana,
        "home",
        json!({ "path": "/a.txt", "expiresInHours": 24 }),
    )
    .await;
    let link = res.json();
    assert!(link["expiresAt"].is_string());
    let token = link["token"].as_str().unwrap().to_owned();
    let id = link["id"].as_str().unwrap().to_owned();

    // Expire it by rewinding the clock in the database.
    sqlx::query("UPDATE shares SET expires_at = 1")
        .execute(&app.state.db)
        .await
        .unwrap();
    let res = public(&app, &format!("/public/{token}")).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(res.json()["code"], "not_found");

    // Only the creator can revoke.
    let res = app
        .send(
            Some(&bob),
            Method::DELETE,
            &format!("/shares/{id}"),
            &[],
            Body::empty(),
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    let res = app
        .send(
            Some(&ana),
            Method::DELETE,
            &format!("/shares/{id}"),
            &[],
            Body::empty(),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);

    for token in [
        "",
        "short",
        "AAAAAAAAAAAAAAAAAAAAAA",
        "../../../../etc/passwd",
    ] {
        let res = public(&app, &format!("/public/{}", enc(token))).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{token:?}");
    }
}

#[tokio::test]
async fn links_follow_moves_and_break_on_delete() {
    let app = app().await;
    let ana = app.user(Role::Member);
    app.mkdir(&ana, "home", "/Old").await;
    app.upload(&ana, "home", "/Old/doc.txt", b"doc").await;
    let token = share(&app, &ana, "home", json!({ "path": "/Old/doc.txt" }))
        .await
        .json()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    app.json(
        &ana,
        Method::POST,
        "/home/move",
        json!({ "from": "/Old", "to": "/New" }),
    )
    .await;
    let res = public(&app, &format!("/public/{token}/content")).await;
    assert_eq!(res.bytes, b"doc", "followed the parent folder's rename");
    let mine = app.get(&ana, "/shares").await.json();
    assert_eq!(mine["items"][0]["path"], "/New/doc.txt");

    app.send(
        Some(&ana),
        Method::DELETE,
        "/home/entry?path=/New/doc.txt",
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(
        public(&app, &format!("/public/{token}")).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn creating_links_is_validated() {
    let app = app().await;
    let ana = app.user(Role::Member);
    let kid = app.user(Role::Child);
    let bob = app.user(Role::Member);
    app.upload(&ana, "home", "/a.txt", b"x").await;

    assert_eq!(
        share(&app, &kid, "home", json!({ "path": "/a.txt" }))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        share(&app, &ana, "home", json!({ "path": "/" }))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        share(&app, &ana, "home", json!({ "path": "/nope" }))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        share(
            &app,
            &ana,
            "home",
            json!({ "path": "/a.txt", "expiresInHours": 0 })
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    // Bob's home is his own: he can't share Ana's file by path.
    assert_eq!(
        share(&app, &bob, "home", json!({ "path": "/a.txt" }))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    // And he doesn't see Ana's links.
    share(&app, &ana, "home", json!({ "path": "/a.txt" })).await;
    assert_eq!(
        app.get(&bob, "/shares").await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        app.get(&ana, "/shares").await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}
