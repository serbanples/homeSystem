#![allow(dead_code)]

use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use axum::{
    body::Body,
    extract::{ConnectInfo, Request},
    http::{HeaderMap, Method, StatusCode},
    routing::any,
    Json, Router,
};
use hs_api_types::v1::Role;
use hs_core::{
    auth::{Claims, PublicKeySet, SigningKeyPair, TokenIssuer, TokenVerifier},
    serve::Listen,
};
use hs_gateway::{
    config::{RateLimitConfig, Route},
    Config, Gateway,
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

/// A fake service that echoes what it received and counts hits.
pub struct Upstream {
    pub listen: Listen,
    pub hits: Arc<AtomicUsize>,
}

fn echo_app(name: &'static str, hits: Arc<AtomicUsize>) -> Router {
    Router::new().fallback(any(move |req: Request| {
        let hits = hits.clone();
        async move {
            hits.fetch_add(1, Ordering::SeqCst);
            let (parts, body) = req.into_parts();
            if parts.uri.path().ends_with("/echo-body") {
                // Stream the request body straight back.
                return axum::response::IntoResponse::into_response(Body::new(body));
            }
            let len = body.collect().await.unwrap().to_bytes().len();
            let headers: serde_json::Map<String, Value> = parts
                .headers
                .iter()
                .map(|(k, v)| (k.to_string(), json!(v.to_str().unwrap_or(""))))
                .collect();
            axum::response::IntoResponse::into_response(Json(json!({
                "service": name,
                "path": parts.uri.path(),
                "query": parts.uri.query(),
                "headers": headers,
                "bodyLen": len,
            })))
        }
    }))
}

pub async fn tcp_upstream(name: &'static str) -> Upstream {
    let hits = Arc::new(AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = echo_app(name, hits.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Upstream {
        listen: Listen::Tcp(addr),
        hits,
    }
}

pub async fn unix_upstream(name: &'static str, path: PathBuf) -> Upstream {
    let hits = Arc::new(AtomicUsize::new(0));
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    let app = echo_app(name, hits.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Upstream {
        listen: Listen::Unix(path),
        hits,
    }
}

pub struct TestGateway {
    pub router: Router,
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

pub fn gateway(routes: Vec<(&str, &Upstream)>, web_root: Option<PathBuf>) -> TestGateway {
    gateway_with_limits(routes, web_root, RateLimitConfig::default())
}

pub fn gateway_with_limits(
    routes: Vec<(&str, &Upstream)>,
    web_root: Option<PathBuf>,
    rate_limit: RateLimitConfig,
) -> TestGateway {
    let key = SigningKeyPair::generate();
    let config = Config {
        routes: routes
            .into_iter()
            .map(|(prefix, up)| Route {
                prefix: prefix.into(),
                upstream: up.listen.clone(),
            })
            .collect(),
        web_root,
        rate_limit,
        ..Config::default()
    };
    let verifier = TokenVerifier::new(&PublicKeySet {
        keys: vec![key.public_key()],
    })
    .unwrap();
    TestGateway {
        router: hs_gateway::router(Arc::new(Gateway::new(&config, verifier))),
        issuer: TokenIssuer::new(&key),
    }
}

impl TestGateway {
    pub fn token(&self) -> String {
        let claims = Claims::new(
            Uuid::now_v7(),
            Uuid::now_v7(),
            Role::Member,
            Duration::from_secs(60),
        );
        self.issuer.sign(&claims).unwrap()
    }

    pub async fn send(&self, req: axum::http::request::Builder, body: Body) -> Res {
        self.send_from("203.0.113.7:5555", req, body).await
    }

    pub async fn send_from(
        &self,
        client: &str,
        req: axum::http::request::Builder,
        body: Body,
    ) -> Res {
        let mut req = req.body(body).unwrap();
        let addr: SocketAddr = client.parse().unwrap();
        req.extensions_mut().insert(ConnectInfo(addr));
        let res = self.router.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
        Res {
            status,
            headers,
            bytes,
        }
    }

    pub async fn get(&self, uri: &str, token: Option<&str>) -> Res {
        let mut req = axum::http::Request::builder().method(Method::GET).uri(uri);
        if let Some(t) = token {
            req = req.header("authorization", format!("Bearer {t}"));
        }
        self.send(req, Body::empty()).await
    }
}
