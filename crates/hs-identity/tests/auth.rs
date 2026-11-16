mod common;

use axum::http::{Method, StatusCode};
use common::{app, PASSWORD};
use hs_api_types::v1::Role;
use serde_json::json;

#[tokio::test]
async fn login_returns_tokens_and_user() {
    let app = app().await;
    let ana = app.add_user("ana", Role::Member).await;

    let body = app.login("ana").await;
    assert_eq!(body["tokenType"], "Bearer");
    assert_eq!(body["expiresIn"], 300);
    assert_eq!(body["user"]["id"], ana.id.to_string());
    assert_eq!(body["user"]["role"], "member");

    let token = body["accessToken"].as_str().unwrap();
    let (status, me) = app.call(Method::GET, "/me", Some(token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["username"], "ana");
}

#[tokio::test]
async fn username_is_case_insensitive() {
    let app = app().await;
    app.add_user("ana", Role::Member).await;
    let (status, _) = app
        .call(
            Method::POST,
            "/auth/login",
            None,
            Some(json!({ "username": "  ANA ", "password": PASSWORD })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn wrong_password_and_unknown_user_look_the_same() {
    let app = app().await;
    app.add_user("ana", Role::Member).await;
    let attempt = |username: &'static str, password: &'static str| {
        let app = &app;
        async move {
            app.call(
                Method::POST,
                "/auth/login",
                None,
                Some(json!({ "username": username, "password": password })),
            )
            .await
        }
    };
    let (s1, b1) = attempt("ana", "wrong password").await;
    let (s2, b2) = attempt("nobody", PASSWORD).await;
    let (s3, b3) = attempt("!!", PASSWORD).await; // invalid username format
    for (status, body) in [(s1, &b1), (s2, &b2), (s3, &b3)] {
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body["message"], "invalid username or password");
    }
}

#[tokio::test]
async fn disabled_user_cannot_log_in() {
    let app = app().await;
    let admin = app.access_token_for_new_admin().await;
    let bob = app.add_user("bob", Role::Member).await;
    let (status, _) = app
        .call(
            Method::PATCH,
            &format!("/users/{}", bob.id),
            Some(&admin),
            Some(json!({ "disabled": true })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = app
        .call(
            Method::POST,
            "/auth/login",
            None,
            Some(json!({ "username": "bob", "password": PASSWORD })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["message"], "account disabled");
}

#[tokio::test]
async fn refresh_rotates_and_old_token_reuse_revokes_session() {
    let app = app().await;
    app.add_user("ana", Role::Member).await;
    let first = app.login("ana").await;
    let refresh1 = first["refreshToken"].as_str().unwrap().to_owned();

    let refresh = |token: String| {
        let app = &app;
        async move {
            app.call(
                Method::POST,
                "/auth/refresh",
                None,
                Some(json!({ "refreshToken": token })),
            )
            .await
        }
    };

    let (status, second) = refresh(refresh1.clone()).await;
    assert_eq!(status, StatusCode::OK);
    let refresh2 = second["refreshToken"].as_str().unwrap().to_owned();
    assert_ne!(refresh1, refresh2);

    // Replaying the rotated token is treated as theft…
    let (status, _) = refresh(refresh1).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // …and kills the session, so even the newest token stops working.
    let (status, _) = refresh(refresh2).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn malformed_refresh_tokens_are_rejected() {
    let app = app().await;
    for token in [
        "",
        "garbage",
        "not-a-uuid.secret",
        "0195f1c2e7a87c3db7d4a1b2c3d4e5f6.",
    ] {
        let (status, body) = app
            .call(
                Method::POST,
                "/auth/refresh",
                None,
                Some(json!({ "refreshToken": token })),
            )
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{token}: {body}");
    }
}

#[tokio::test]
async fn logout_revokes_refresh_token() {
    let app = app().await;
    app.add_user("ana", Role::Member).await;
    let tokens = app.login("ana").await;
    let access = tokens["accessToken"].as_str().unwrap();

    let (status, _) = app
        .call(Method::POST, "/auth/logout", Some(access), None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _) = app
        .call(
            Method::POST,
            "/auth/refresh",
            None,
            Some(json!({ "refreshToken": tokens["refreshToken"] })),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn protected_routes_need_a_token() {
    let app = app().await;
    for (method, uri) in [
        (Method::GET, "/me"),
        (Method::POST, "/auth/logout"),
        (Method::GET, "/users"),
        (Method::GET, "/me/sessions"),
    ] {
        let (status, body) = app.call(method, uri, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
        assert_eq!(body["code"], "unauthorized");
    }
}

#[tokio::test]
async fn change_password_logs_out_other_devices() {
    let app = app().await;
    app.add_user("ana", Role::Member).await;
    let phone = app.login("ana").await;
    let laptop = app.login("ana").await;
    let laptop_access = laptop["accessToken"].as_str().unwrap();

    let (status, _) = app
        .call(
            Method::PUT,
            "/me/password",
            Some(laptop_access),
            Some(
                json!({ "currentPassword": "nope nope nope", "newPassword": "brand new password" }),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = app
        .call(
            Method::PUT,
            "/me/password",
            Some(laptop_access),
            Some(json!({ "currentPassword": PASSWORD, "newPassword": "short" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = app
        .call(
            Method::PUT,
            "/me/password",
            Some(laptop_access),
            Some(json!({ "currentPassword": PASSWORD, "newPassword": "brand new password" })),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let refresh = |token: &serde_json::Value| {
        let app = &app;
        let token = token.clone();
        async move {
            app.call(
                Method::POST,
                "/auth/refresh",
                None,
                Some(json!({ "refreshToken": token })),
            )
            .await
            .0
        }
    };
    assert_eq!(
        refresh(&phone["refreshToken"]).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(refresh(&laptop["refreshToken"]).await, StatusCode::OK);

    let (status, _) = app
        .call(
            Method::POST,
            "/auth/login",
            None,
            Some(json!({ "username": "ana", "password": "brand new password" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn sessions_list_and_revoke() {
    let app = app().await;
    app.add_user("ana", Role::Member).await;
    app.add_user("bob", Role::Member).await;
    let phone = app.login("ana").await;
    let laptop = app.login("ana").await;
    let laptop_access = laptop["accessToken"].as_str().unwrap();

    let (status, sessions) = app
        .call(Method::GET, "/me/sessions", Some(laptop_access), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let sessions = sessions.as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions.iter().filter(|s| s["current"] == true).count(), 1);

    let phone_session = sessions.iter().find(|s| s["current"] == false).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Bob can't revoke Ana's session.
    let bob = app.access_token("bob").await;
    let (status, _) = app
        .call(
            Method::DELETE,
            &format!("/me/sessions/{phone_session}"),
            Some(&bob),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = app
        .call(
            Method::DELETE,
            &format!("/me/sessions/{phone_session}"),
            Some(laptop_access),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = app
        .call(
            Method::POST,
            "/auth/refresh",
            None,
            Some(json!({ "refreshToken": phone["refreshToken"] })),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

trait AdminHelper {
    async fn access_token_for_new_admin(&self) -> String;
}

impl AdminHelper for common::TestApp {
    async fn access_token_for_new_admin(&self) -> String {
        self.add_user("root", Role::Admin).await;
        self.access_token("root").await
    }
}
