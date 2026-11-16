mod common;

use axum::http::{Method, StatusCode};
use common::app;
use hs_api_types::v1::Role;
use serde_json::json;

#[tokio::test]
async fn admin_creates_lists_updates_and_deletes_users() {
    let app = app().await;
    app.add_user("root", Role::Admin).await;
    let admin = app.access_token("root").await;

    let (status, created) = app
        .call(
            Method::POST,
            "/users",
            Some(&admin),
            Some(json!({ "username": "Ana", "displayName": "Ana P.", "password": "a long password", "role": "member" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["username"], "ana");
    assert_eq!(created["displayName"], "Ana P.");
    let id = created["id"].as_str().unwrap().to_owned();

    let (status, dup) = app
        .call(
            Method::POST,
            "/users",
            Some(&admin),
            Some(json!({ "username": "ana", "password": "a long password", "role": "member" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(dup["fields"]["username"], "already taken");

    let (status, updated) = app
        .call(
            Method::PATCH,
            &format!("/users/{id}"),
            Some(&admin),
            Some(json!({ "role": "child", "displayName": "Ana" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["role"], "child");
    assert_eq!(updated["displayName"], "Ana");

    let (status, _) = app
        .call(Method::DELETE, &format!("/users/{id}"), Some(&admin), None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = app
        .call(Method::GET, &format!("/users/{id}"), Some(&admin), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn list_users_paginates_by_username() {
    let app = app().await;
    app.add_user("root", Role::Admin).await;
    for name in ["dan", "bob", "cat", "ana"] {
        app.add_user(name, Role::Member).await;
    }
    let admin = app.access_token("root").await;

    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let uri = match &cursor {
            Some(c) => format!("/users?limit=2&cursor={c}"),
            None => "/users?limit=2".to_owned(),
        };
        let (status, page) = app.call(Method::GET, &uri, Some(&admin), None).await;
        assert_eq!(status, StatusCode::OK);
        for user in page["items"].as_array().unwrap() {
            seen.push(user["username"].as_str().unwrap().to_owned());
        }
        match page.get("nextCursor") {
            Some(next) => cursor = Some(next.as_str().unwrap().to_owned()),
            None => break,
        }
    }
    assert_eq!(seen, ["ana", "bob", "cat", "dan", "root"]);
}

#[tokio::test]
async fn members_cannot_manage_users() {
    let app = app().await;
    let other = app.add_user("bob", Role::Member).await;
    app.add_user("ana", Role::Member).await;
    let member = app.access_token("ana").await;

    let (status, _) = app.call(Method::GET, "/users", Some(&member), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = app
        .call(
            Method::POST,
            "/users",
            Some(&member),
            Some(json!({ "username": "eve", "password": "a long password", "role": "admin" })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = app
        .call(
            Method::PATCH,
            &format!("/users/{}", other.id),
            Some(&member),
            Some(json!({ "role": "admin" })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Other users are invisible rather than forbidden.
    let (status, _) = app
        .call(
            Method::GET,
            &format!("/users/{}", other.id),
            Some(&member),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn members_can_read_themselves() {
    let app = app().await;
    let ana = app.add_user("ana", Role::Member).await;
    let token = app.access_token("ana").await;
    let (status, body) = app
        .call(
            Method::GET,
            &format!("/users/{}", ana.id),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["username"], "ana");
}

#[tokio::test]
async fn last_admin_is_protected() {
    let app = app().await;
    let root = app.add_user("root", Role::Admin).await;
    let admin = app.access_token("root").await;

    let (status, _) = app
        .call(
            Method::DELETE,
            &format!("/users/{}", root.id),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "can't delete yourself");

    for change in [json!({ "role": "member" }), json!({ "disabled": true })] {
        let (status, _) = app
            .call(
                Method::PATCH,
                &format!("/users/{}", root.id),
                Some(&admin),
                Some(change),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "can't remove the last admin");
    }

    // With a second admin, demoting the first is allowed.
    app.add_user("second", Role::Admin).await;
    let (status, _) = app
        .call(
            Method::PATCH,
            &format!("/users/{}", root.id),
            Some(&admin),
            Some(json!({ "role": "member" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn validation_errors_name_the_field() {
    let app = app().await;
    app.add_user("root", Role::Admin).await;
    let admin = app.access_token("root").await;
    for (body, field) in [
        (
            json!({ "username": "x", "password": "a long password", "role": "member" }),
            "username",
        ),
        (
            json!({ "username": "has space", "password": "a long password", "role": "member" }),
            "username",
        ),
        (
            json!({ "username": "ana", "password": "short", "role": "member" }),
            "password",
        ),
        (
            json!({ "username": "ana", "displayName": "   ", "password": "a long password", "role": "member" }),
            "displayName",
        ),
    ] {
        let (status, err) = app
            .call(Method::POST, "/users", Some(&admin), Some(body))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(err["fields"][field].is_string(), "{err}");
    }
    let (status, _) = app
        .call(
            Method::POST,
            "/users",
            Some(&admin),
            Some(json!({ "username": "ana", "password": "a long password", "role": "superuser" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn admin_password_reset_revokes_sessions() {
    let app = app().await;
    app.add_user("root", Role::Admin).await;
    let ana = app.add_user("ana", Role::Member).await;
    let admin = app.access_token("root").await;
    let ana_tokens = app.login("ana").await;

    let (status, _) = app
        .call(
            Method::PATCH,
            &format!("/users/{}", ana.id),
            Some(&admin),
            Some(json!({ "password": "reset by admin" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = app
        .call(
            Method::POST,
            "/auth/refresh",
            None,
            Some(json!({ "refreshToken": ana_tokens["refreshToken"] })),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
