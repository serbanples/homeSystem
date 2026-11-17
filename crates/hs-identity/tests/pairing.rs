mod common;

use axum::http::{Method, StatusCode};
use common::{app, TestApp};
use hs_api_types::v1::Role;
use hs_identity::pairing::{display_code, normalize_code};
use serde_json::{json, Value};

async fn start(app: &TestApp, device: &str) -> Value {
    let (status, body) = app
        .call(
            Method::POST,
            "/auth/pair/start",
            None,
            Some(json!({ "deviceName": device })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn poll(app: &TestApp, pairing_id: &str) -> (StatusCode, Value) {
    app.call(
        Method::POST,
        "/auth/pair/poll",
        None,
        Some(json!({ "pairingId": pairing_id })),
    )
    .await
}

async fn decide(app: &TestApp, token: &str, verb: &str, code: &str) -> StatusCode {
    app.call(
        Method::POST,
        &format!("/auth/pair/{verb}"),
        Some(token),
        Some(json!({ "code": code })),
    )
    .await
    .0
}

#[tokio::test]
async fn approved_device_gets_its_own_session_once() {
    let app = app().await;
    app.add_user("ana", Role::Member).await;
    let ana = app.access_token("ana").await;

    let started = start(&app, "Living room TV").await;
    let code = started["code"].as_str().unwrap();
    let pairing_id = started["pairingId"].as_str().unwrap();
    assert!(regex_like_code(code), "{code}");
    assert_eq!(started["verificationPath"], "/pair");
    assert_eq!(started["expiresIn"], 600);
    assert!(started["interval"].as_u64().unwrap() >= 1);

    assert_eq!(poll(&app, pairing_id).await.1["status"], "pending");

    // Ana looks it up (typing it however she likes) and approves.
    let typed = code.to_lowercase().replace('-', " ");
    let (status, request) = app
        .call(
            Method::GET,
            &format!("/auth/pair/{}", typed.replace(' ', "%20")),
            Some(&ana),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{request}");
    assert_eq!(request["deviceName"], "Living room TV");
    assert_eq!(request["code"], code);
    assert_eq!(
        decide(&app, &ana, "approve", &typed).await,
        StatusCode::NO_CONTENT
    );

    let (status, body) = poll(&app, pairing_id).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "approved");
    let tokens = &body["tokens"];
    assert_eq!(tokens["user"]["username"], "ana");
    let tv_token = tokens["accessToken"].as_str().unwrap();
    let (status, me) = app.call(Method::GET, "/me", Some(tv_token), None).await;
    assert_eq!(
        (status, me["username"].as_str()),
        (StatusCode::OK, Some("ana"))
    );

    // The refresh token works like any other.
    let (status, _) = app
        .call(
            Method::POST,
            "/auth/refresh",
            None,
            Some(json!({ "refreshToken": tokens["refreshToken"] })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // Delivered once: the request is gone now.
    assert_eq!(poll(&app, pairing_id).await.0, StatusCode::NOT_FOUND);
}

fn regex_like_code(code: &str) -> bool {
    code.len() == 9
        && code.as_bytes()[4] == b'-'
        && code
            .chars()
            .filter(|c| *c != '-')
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

#[tokio::test]
async fn paired_devices_are_listed_and_revocable() {
    let app = app().await;
    app.add_user("ana", Role::Member).await;
    let ana = app.access_token("ana").await;
    let started = start(&app, "Kitchen tablet").await;
    decide(&app, &ana, "approve", started["code"].as_str().unwrap()).await;
    let tablet = poll(&app, started["pairingId"].as_str().unwrap()).await.1["tokens"].clone();

    let (_, sessions) = app
        .call(Method::GET, "/me/sessions", Some(&ana), None)
        .await;
    let sessions = sessions.as_array().unwrap();
    let paired = sessions
        .iter()
        .find(|s| s["deviceName"] == "Kitchen tablet")
        .unwrap();
    assert_eq!(paired["signInMethod"], "pairing");
    assert_eq!(paired["current"], false);
    let this = sessions.iter().find(|s| s["current"] == true).unwrap();
    assert_eq!(this["signInMethod"], "password");

    let id = paired["id"].as_str().unwrap();
    let (status, _) = app
        .call(
            Method::DELETE,
            &format!("/me/sessions/{id}"),
            Some(&ana),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = app
        .call(
            Method::POST,
            "/auth/refresh",
            None,
            Some(json!({ "refreshToken": tablet["refreshToken"] })),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "revoked device can't refresh"
    );
}

#[tokio::test]
async fn denied_requests_tell_the_device() {
    let app = app().await;
    app.add_user("ana", Role::Member).await;
    let ana = app.access_token("ana").await;
    let started = start(&app, "Unknown TV").await;
    assert_eq!(
        decide(&app, &ana, "deny", started["code"].as_str().unwrap()).await,
        StatusCode::NO_CONTENT
    );

    let (status, body) = poll(&app, started["pairingId"].as_str().unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "denied");
    assert!(body.get("tokens").is_none());
    // Answered once; approving afterwards does nothing.
    assert_eq!(
        decide(&app, &ana, "approve", started["code"].as_str().unwrap()).await,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn codes_and_ids_must_be_right() {
    let app = app().await;
    app.add_user("ana", Role::Member).await;
    let ana = app.access_token("ana").await;
    let started = start(&app, "TV").await;
    let pairing_id = started["pairingId"].as_str().unwrap();

    // Approving needs a signed-in user.
    let (status, _) = app
        .call(
            Method::POST,
            "/auth/pair/approve",
            None,
            Some(json!({ "code": started["code"] })),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    for wrong in ["AAAA-AAAA", "short", "", "ABCD-EFG0"] {
        assert_eq!(
            decide(&app, &ana, "approve", wrong).await,
            StatusCode::NOT_FOUND,
            "{wrong:?}"
        );
    }
    // A forged pairing id (right id, wrong secret) gets nothing, even once approved.
    decide(&app, &ana, "approve", started["code"].as_str().unwrap()).await;
    let (id, _) = pairing_id.split_once('.').unwrap();
    let (status, _) = poll(&app, &format!("{id}.forged-secret")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(poll(&app, "garbage").await.0, StatusCode::NOT_FOUND);
    // The real device still gets its tokens.
    assert_eq!(poll(&app, pairing_id).await.1["status"], "approved");
}

#[tokio::test]
async fn expired_codes_stop_working() {
    let app = app().await;
    app.add_user("ana", Role::Member).await;
    let ana = app.access_token("ana").await;
    let started = start(&app, "TV").await;
    sqlx::query("UPDATE pairings SET expires_at = 1")
        .execute(&app.state.db)
        .await
        .unwrap();
    assert_eq!(
        decide(&app, &ana, "approve", started["code"].as_str().unwrap()).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        poll(&app, started["pairingId"].as_str().unwrap()).await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn disabled_users_cant_complete_pairing() {
    let app = app().await;
    app.add_user("root", Role::Admin).await;
    let ana_user = app.add_user("ana", Role::Member).await;
    let admin = app.access_token("root").await;
    let ana = app.access_token("ana").await;
    let started = start(&app, "TV").await;
    decide(&app, &ana, "approve", started["code"].as_str().unwrap()).await;

    let (status, _) = app
        .call(
            Method::PATCH,
            &format!("/users/{}", ana_user.id),
            Some(&admin),
            Some(json!({ "disabled": true })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        poll(&app, started["pairingId"].as_str().unwrap()).await.1["status"],
        "denied"
    );
}

#[tokio::test]
async fn pending_requests_are_capped() {
    let mut app = app().await;
    app.state.pairing.max_pending = 2;
    app.router = hs_identity::router(app.state.clone());
    start(&app, "a").await;
    start(&app, "b").await;
    let (status, body) = app
        .call(
            Method::POST,
            "/auth/pair/start",
            None,
            Some(json!({ "deviceName": "c" })),
        )
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["code"], "rate_limited");
}

#[test]
fn code_formatting() {
    assert_eq!(display_code("ABCDEFGH"), "ABCD-EFGH");
    assert_eq!(normalize_code("abcd-efgh").as_deref(), Some("ABCDEFGH"));
    assert_eq!(normalize_code(" ab cd ef gh ").as_deref(), Some("ABCDEFGH"));
    assert_eq!(normalize_code("ABCD-EFG"), None, "too short");
    assert_eq!(normalize_code("ABCD-EFG0"), None, "0 isn't in the alphabet");
    assert_eq!(normalize_code("ABCD-EFGI"), None, "I isn't either");
}
