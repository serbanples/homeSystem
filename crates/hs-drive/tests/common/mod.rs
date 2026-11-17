#![allow(dead_code)] // each test file uses a different subset

use std::{path::PathBuf, time::Duration};

use axum::{
    body::Body,
    http::{header, HeaderMap, Method, Request, StatusCode},
    Router,
};
use hs_api_types::v1::Role;
use hs_core::{
    auth::{Claims, PublicKeySet, SigningKeyPair, TokenIssuer, TokenVerifier},
    events::EventBus,
};
use hs_drive::{storage::Storage, store, AppState, Settings};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;
use uuid::Uuid;

pub struct TestApp {
    pub router: Router,
    pub state: AppState,
    pub events: EventBus,
    pub dir: tempfile::TempDir,
    issuer: TokenIssuer,
}

pub struct Res {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub bytes: Vec<u8>,
}

impl Res {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.bytes).unwrap_or(Value::Null)
    }
}

pub struct TestUser {
    pub id: Uuid,
    pub token: String,
}

pub async fn app() -> TestApp {
    app_with(EventBus::memory(), Settings::default()).await
}

pub async fn app_with_events(events: EventBus) -> TestApp {
    app_with(events, Settings::default()).await
}

pub async fn app_with(events: EventBus, settings: Settings) -> TestApp {
    let dir = tempfile::tempdir().unwrap();
    let key = SigningKeyPair::generate();
    let db = hs_core::db::open_sqlite_memory().await.unwrap();
    store::MIGRATOR.run(&db).await.unwrap();
    let state = AppState::new(
        Storage::open(dir.path()).unwrap(),
        TokenVerifier::new(&PublicKeySet {
            keys: vec![key.public_key()],
        })
        .unwrap(),
        events.clone(),
        db,
        settings,
    );
    TestApp {
        router: hs_drive::router(state.clone()),
        state,
        events,
        dir,
        issuer: TokenIssuer::new(&key),
    }
}

impl TestApp {
    pub fn user(&self, role: Role) -> TestUser {
        let id = Uuid::now_v7();
        let claims = Claims::new(id, Uuid::now_v7(), role, Duration::from_secs(300));
        TestUser {
            id,
            token: self.issuer.sign(&claims).unwrap(),
        }
    }

    /// The on-disk folder of a user's home space.
    pub fn home_dir(&self, user: &TestUser) -> PathBuf {
        self.dir.path().join("users").join(user.id.to_string())
    }

    pub async fn send(
        &self,
        user: Option<&TestUser>,
        method: Method,
        uri: &str,
        headers: &[(&str, &str)],
        body: Body,
    ) -> Res {
        let mut req = Request::builder()
            .method(method)
            .uri(format!("/api/v1/drive{uri}"));
        if let Some(user) = user {
            req = req.header(header::AUTHORIZATION, format!("Bearer {}", user.token));
        }
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let res = self
            .router
            .clone()
            .oneshot(req.body(body).unwrap())
            .await
            .unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
        Res {
            status,
            headers,
            bytes,
        }
    }

    pub async fn get(&self, user: &TestUser, uri: &str) -> Res {
        self.send(Some(user), Method::GET, uri, &[], Body::empty())
            .await
    }

    pub async fn json(&self, user: &TestUser, method: Method, uri: &str, body: Value) -> Res {
        self.send(
            Some(user),
            method,
            uri,
            &[("content-type", "application/json")],
            Body::from(body.to_string()),
        )
        .await
    }

    pub async fn upload(&self, user: &TestUser, space: &str, path: &str, data: &[u8]) -> Res {
        self.send(
            Some(user),
            Method::PUT,
            &format!("/{space}/content?path={}", enc(path)),
            &[],
            Body::from(data.to_vec()),
        )
        .await
    }

    pub async fn mkdir(&self, user: &TestUser, space: &str, path: &str) -> Res {
        self.json(
            user,
            Method::POST,
            &format!("/{space}/folders"),
            serde_json::json!({ "path": path }),
        )
        .await
    }

    pub async fn list(&self, user: &TestUser, space: &str, path: &str) -> Vec<String> {
        let res = self
            .get(user, &format!("/{space}/entries?path={}", enc(path)))
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.json());
        res.json()["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap().to_owned())
            .collect()
    }
}

/// Minimal query-string encoding for test paths.
pub fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
