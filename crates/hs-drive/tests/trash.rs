mod common;

use std::time::Duration;

use axum::{
    body::Body,
    http::{Method, StatusCode},
};
use common::{app, app_with, TestApp, TestUser};
use hs_api_types::v1::Role;
use hs_core::events::EventBus;
use hs_drive::{sweep, Settings};
use serde_json::{json, Value};

async fn delete(
    app: &TestApp,
    user: &TestUser,
    space: &str,
    path: &str,
    permanent: bool,
) -> StatusCode {
    app.send(
        Some(user),
        Method::DELETE,
        &format!(
            "/{space}/entry?path={}&permanent={permanent}",
            common::enc(path)
        ),
        &[],
        Body::empty(),
    )
    .await
    .status
}

async fn trash(app: &TestApp, user: &TestUser, space: &str) -> Vec<Value> {
    let res = app.get(user, &format!("/{space}/trash")).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json());
    res.json()["items"].as_array().unwrap().clone()
}

async fn restore(
    app: &TestApp,
    user: &TestUser,
    space: &str,
    id: &str,
    body: Value,
) -> (StatusCode, Value) {
    let res = app
        .json(
            user,
            Method::POST,
            &format!("/{space}/trash/{id}/restore"),
            body,
        )
        .await;
    (res.status, res.json())
}

#[tokio::test]
async fn delete_moves_to_trash_and_restore_brings_it_back() {
    let app = app().await;
    let ana = app.user(Role::Member);
    app.mkdir(&ana, "home", "/Docs").await;
    app.upload(&ana, "home", "/Docs/cv.pdf", b"pdf!").await;

    assert_eq!(
        delete(&app, &ana, "home", "/Docs/cv.pdf", false).await,
        StatusCode::NO_CONTENT
    );
    assert!(app.list(&ana, "home", "/Docs").await.is_empty());

    let items = trash(&app, &ana, "home").await;
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item["name"], "cv.pdf");
    assert_eq!(item["originalPath"], "/Docs/cv.pdf");
    assert_eq!(item["kind"], "file");
    assert_eq!(item["size"], 4);
    assert!(item["purgeAt"].as_str().unwrap() > item["deletedAt"].as_str().unwrap());

    let (status, entry) =
        restore(&app, &ana, "home", item["id"].as_str().unwrap(), json!({})).await;
    assert_eq!(status, StatusCode::OK, "{entry}");
    assert_eq!(entry["path"], "/Docs/cv.pdf");
    assert_eq!(
        app.get(&ana, "/home/content?path=/Docs/cv.pdf").await.bytes,
        b"pdf!"
    );
    assert!(trash(&app, &ana, "home").await.is_empty());
}

#[tokio::test]
async fn folders_restore_with_contents_and_recreate_parents() {
    let app = app().await;
    let ana = app.user(Role::Member);
    app.mkdir(&ana, "home", "/A").await;
    app.mkdir(&ana, "home", "/A/B").await;
    app.upload(&ana, "home", "/A/B/x.txt", b"x").await;

    delete(&app, &ana, "home", "/A/B", false).await;
    delete(&app, &ana, "home", "/A", false).await;
    let items = trash(&app, &ana, "home").await;
    assert_eq!(items[0]["name"], "A", "newest first");
    let b = items.iter().find(|i| i["name"] == "B").unwrap();

    // /A is gone, so restoring /A/B recreates /A.
    let (status, _) = restore(&app, &ana, "home", b["id"].as_str().unwrap(), json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(app.list(&ana, "home", "/A/B").await, ["x.txt"]);
}

#[tokio::test]
async fn restore_conflicts_unless_given_a_new_path() {
    let app = app().await;
    let ana = app.user(Role::Member);
    app.upload(&ana, "home", "/a.txt", b"old").await;
    delete(&app, &ana, "home", "/a.txt", false).await;
    app.upload(&ana, "home", "/a.txt", b"new").await;
    let id = trash(&app, &ana, "home").await[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (status, _) = restore(&app, &ana, "home", &id, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        trash(&app, &ana, "home").await.len(),
        1,
        "still in the trash"
    );

    let (status, entry) = restore(
        &app,
        &ana,
        "home",
        &id,
        json!({ "path": "/a (restored).txt" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{entry}");
    assert_eq!(
        app.get(&ana, "/home/content?path=/a.txt").await.bytes,
        b"new"
    );
    assert_eq!(
        app.get(
            &ana,
            &format!("/home/content?path={}", common::enc("/a (restored).txt"))
        )
        .await
        .bytes,
        b"old"
    );
}

#[tokio::test]
async fn permanent_delete_skips_the_trash() {
    let app = app().await;
    let ana = app.user(Role::Member);
    app.upload(&ana, "home", "/gone.txt", b"x").await;
    assert_eq!(
        delete(&app, &ana, "home", "/gone.txt", true).await,
        StatusCode::NO_CONTENT
    );
    assert!(trash(&app, &ana, "home").await.is_empty());
}

#[tokio::test]
async fn purge_and_empty_delete_for_good() {
    let app = app().await;
    let ana = app.user(Role::Member);
    for name in ["/1", "/2", "/3"] {
        app.upload(&ana, "home", name, b"x").await;
        delete(&app, &ana, "home", name, false).await;
    }
    let items = trash(&app, &ana, "home").await;
    let id = items[0]["id"].as_str().unwrap();
    let res = app
        .send(
            Some(&ana),
            Method::DELETE,
            &format!("/home/trash/{id}"),
            &[],
            Body::empty(),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(trash(&app, &ana, "home").await.len(), 2);

    let res = app
        .send(
            Some(&ana),
            Method::DELETE,
            "/home/trash",
            &[],
            Body::empty(),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert!(trash(&app, &ana, "home").await.is_empty());
    assert_eq!(
        std::fs::read_dir(app.dir.path().join("trash"))
            .unwrap()
            .count(),
        0
    );
}

#[tokio::test]
async fn trash_is_per_user_and_shared_trash_needs_write_access() {
    let app = app().await;
    let ana = app.user(Role::Member);
    let bob = app.user(Role::Member);
    let kid = app.user(Role::Child);
    app.upload(&ana, "home", "/private.txt", b"x").await;
    delete(&app, &ana, "home", "/private.txt", false).await;
    let id = trash(&app, &ana, "home").await[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    assert!(trash(&app, &bob, "home").await.is_empty());
    let (status, _) = restore(&app, &bob, "home", &id, json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    app.upload(&ana, "shared", "/family.jpg", b"x").await;
    delete(&app, &ana, "shared", "/family.jpg", false).await;
    let shared = trash(&app, &bob, "shared").await;
    assert_eq!(shared.len(), 1, "household members share the shared trash");
    assert_eq!(
        app.get(&kid, "/shared/trash").await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        delete(&app, &kid, "shared", "/x", false).await,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn trash_paginates() {
    let app = app().await;
    let ana = app.user(Role::Member);
    for i in 0..5 {
        let name = format!("/f{i}");
        app.upload(&ana, "home", &name, b"x").await;
        delete(&app, &ana, "home", &name, false).await;
    }
    let mut names = Vec::new();
    let mut uri = "/home/trash?limit=2".to_owned();
    loop {
        let page = app.get(&ana, &uri).await.json();
        names.extend(
            page["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["name"].as_str().unwrap().to_owned()),
        );
        match page["nextCursor"].as_str() {
            Some(c) => uri = format!("/home/trash?limit=2&cursor={c}"),
            None => break,
        }
    }
    assert_eq!(names, ["f4", "f3", "f2", "f1", "f0"]);
}

#[tokio::test]
async fn old_trash_is_purged_by_the_sweeper() {
    let app = app_with(
        EventBus::memory(),
        Settings {
            trash_retention: Duration::ZERO,
            ..Settings::default()
        },
    )
    .await;
    let ana = app.user(Role::Member);
    app.upload(&ana, "home", "/old.txt", b"x").await;
    delete(&app, &ana, "home", "/old.txt", false).await;
    tokio::time::sleep(Duration::from_millis(1100)).await; // deleted_at has 1 s resolution

    let report = sweep::sweep_once(&app.state).await.unwrap();
    assert_eq!(report.purged_trash, 1);
    assert!(trash(&app, &ana, "home").await.is_empty());
    assert_eq!(
        std::fs::read_dir(app.dir.path().join("trash"))
            .unwrap()
            .count(),
        0
    );
}
