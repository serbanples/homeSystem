//! Test harness: an identity app on an in-memory database, driven via `oneshot`.

#![allow(dead_code)] // each test file uses a different subset

use std::time::Duration;

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use hs_api_types::v1::{CreateUserRequest, Role, User};
use hs_core::auth::SigningKeyPair;
use hs_identity::{api, store, AppState};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

pub const PASSWORD: &str = "correct horse battery";

pub struct TestApp {
    pub router: Router,
    pub state: AppState,
}

pub async fn app() -> TestApp {
    let db = hs_core::db::open_sqlite_memory().await.unwrap();
    store::MIGRATOR.run(&db).await.unwrap();
    let state = AppState::new(
        db,
        &SigningKeyPair::generate(),
        Duration::from_secs(300),
        Duration::from_secs(86_400),
    )
    .unwrap();
    TestApp {
        router: hs_identity::router(state.clone()),
        state,
    }
}

impl TestApp {
    pub async fn add_user(&self, username: &str, role: Role) -> User {
        api::create_user_inner(
            &self.state,
            CreateUserRequest {
                username: username.into(),
                display_name: None,
                password: PASSWORD.into(),
                role,
            },
        )
        .await
        .unwrap()
    }

    pub async fn call(
        &self,
        method: Method,
        uri: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut req = Request::builder()
            .method(method)
            .uri(format!("/api/v1{uri}"));
        if let Some(token) = token {
            req = req.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let req = match body {
            Some(body) => req
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string())),
            None => req.body(Body::empty()),
        }
        .unwrap();
        let res = self.router.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, value)
    }

    /// Log in and return the token response, asserting success.
    pub async fn login(&self, username: &str) -> Value {
        let (status, body) = self
            .call(
                Method::POST,
                "/auth/login",
                None,
                Some(json!({ "username": username, "password": PASSWORD, "deviceName": "test" })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    pub async fn access_token(&self, username: &str) -> String {
        self.login(username).await["accessToken"]
            .as_str()
            .unwrap()
            .to_owned()
    }
}
