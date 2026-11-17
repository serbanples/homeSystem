//! The gateway: the one address clients and apps talk to.
//!
//! For each request: match the routing table (longest prefix) → rate-limit per
//! client IP (stricter for login) → require a valid access token unless the path
//! is public (exact `public_paths` or a `public_prefixes` match) → stream it to the upstream service. Non-API paths serve the web
//! client. Services verify tokens again themselves; the gateway check just keeps
//! unauthenticated traffic away from them.

pub mod config;
pub mod proxy;
pub mod ratelimit;

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::Arc,
};

use axum::{
    extract::{ConnectInfo, Request, State},
    http::{header, HeaderValue, Method},
    response::{IntoResponse, Response},
    routing::{any, get},
    Router,
};
use hs_api_types::v1::ErrorCode;
use hs_core::{auth::TokenVerifier, AppError};
use tower::ServiceExt;
use tower_http::services::{ServeDir, ServeFile};

pub use config::Config;
use config::{Route, LOGIN_RATE_PATHS};
use proxy::ClientInfo;
use ratelimit::RateLimiter;

pub struct Gateway {
    routes: Vec<Route>,
    public_paths: Vec<String>,
    public_prefixes: Vec<String>,
    verifier: TokenVerifier,
    limiter: RateLimiter,
    login_limiter: RateLimiter,
    web_root: Option<std::path::PathBuf>,
    https: bool,
}

pub type AppState = Arc<Gateway>;

impl Gateway {
    pub fn new(config: &Config, verifier: TokenVerifier) -> Self {
        let mut routes = config.routes.clone();
        // Longest prefix first, so the first match is the most specific.
        routes.sort_by_key(|r| std::cmp::Reverse(r.prefix.len()));
        let rl = &config.rate_limit;
        Self {
            routes,
            public_paths: config.public_paths.clone(),
            public_prefixes: config.public_prefixes.clone(),
            verifier,
            limiter: RateLimiter::new(rl.requests_per_sec, rl.burst),
            login_limiter: RateLimiter::new(rl.logins_per_min / 60.0, rl.login_burst),
            web_root: config.web_root.clone(),
            https: config.tls.is_some(),
        }
    }

    fn is_public(&self, path: &str) -> bool {
        self.public_paths.iter().any(|p| p == path)
            || self
                .public_prefixes
                .iter()
                .any(|prefix| path.starts_with(prefix.as_str()))
    }

    fn route_for(&self, path: &str) -> Option<&Route> {
        self.routes.iter().find(|r| {
            let prefix = r.prefix.trim_end_matches('/');
            path == prefix
                || path
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    }
}

pub fn init(config: &Config) -> anyhow::Result<AppState> {
    let verifier = TokenVerifier::from_file(&config.public_keys_path)?;
    Ok(Arc::new(Gateway::new(config, verifier)))
}

pub fn router(state: AppState) -> Router {
    let app = Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/", any(handle))
        .route("/{*path}", any(handle))
        .with_state(state);
    hs_core::http::with_common_layers(app)
}

async fn handle(State(gw): State<AppState>, req: Request) -> Response {
    let ip = client_ip(&req);
    let path = req.uri().path().to_owned();

    let Some(route) = gw.route_for(&path) else {
        if path.starts_with("/api/") {
            return AppError::not_found("no such API endpoint").into_response();
        }
        return serve_web(&gw, req).await;
    };

    let limited = if LOGIN_RATE_PATHS.contains(&path.as_str()) {
        gw.login_limiter.check(ip)
    } else {
        gw.limiter.check(ip)
    };
    if let Err(retry_after) = limited {
        return rate_limited(retry_after);
    }

    if !gw.is_public(&path) && req.method() != Method::OPTIONS {
        if let Err(e) = authenticate(&gw, &req) {
            return e.into_response();
        }
    }

    let client = ClientInfo {
        ip,
        https: gw.https,
    };
    match proxy::forward(req, &route.upstream, &client).await {
        Ok(response) => response,
        Err(e) => e.into_response(),
    }
}

fn authenticate(gw: &Gateway, req: &Request) -> Result<(), AppError> {
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .ok_or_else(|| AppError::unauthorized("missing bearer token"))?;
    gw.verifier
        .verify(token.trim())
        .map(|_| ())
        .map_err(|e| AppError::unauthorized(e.to_string()))
}

fn client_ip(req: &Request) -> IpAddr {
    req.extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED), |ci| ci.0.ip())
}

fn rate_limited(retry_after: std::time::Duration) -> Response {
    let secs = retry_after.as_secs().max(1);
    let mut response =
        AppError::new(ErrorCode::RateLimited, "too many requests; slow down").into_response();
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(secs));
    response
}

/// The single-page web client: real files when they exist, `index.html` otherwise.
async fn serve_web(gw: &Gateway, req: Request) -> Response {
    let Some(root) = &gw.web_root else {
        return AppError::not_found("not found").into_response();
    };
    if !matches!(*req.method(), Method::GET | Method::HEAD) {
        return AppError::not_found("not found").into_response();
    }
    let service = ServeDir::new(root).fallback(ServeFile::new(root.join("index.html")));
    match service.oneshot(req).await {
        Ok(response) => response.into_response(),
        Err(e) => AppError::internal(e).into_response(),
    }
}
