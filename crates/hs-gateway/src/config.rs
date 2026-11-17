use std::{net::SocketAddr, path::PathBuf};

use hs_core::serve::Listen;
use serde::{Deserialize, Serialize};

/// `/etc/homesystem/gateway.toml` (or `HS_GATEWAY__*` env vars).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Public address (`0.0.0.0:443` in production).
    pub listen: SocketAddr,
    /// Serve HTTPS with this certificate; plain HTTP when absent (dev only).
    pub tls: Option<TlsConfig>,
    /// Public key set published by the identity service.
    pub public_keys_path: PathBuf,
    /// Built web client to serve for non-API paths (single-page app).
    pub web_root: Option<PathBuf>,
    /// Path-prefix routing table; the longest matching prefix wins.
    pub routes: Vec<Route>,
    /// Exact paths that don't need an access token.
    pub public_paths: Vec<String>,
    /// Path prefixes that don't need an access token (end them with `/`), e.g.
    /// share links, which carry their own secret.
    pub public_prefixes: Vec<String>,
    pub rate_limit: RateLimitConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlsConfig {
    pub cert_path: PathBuf,
    pub key_path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Route {
    /// e.g. `/api/v1/drive`; matches the prefix itself and anything under `prefix/`.
    pub prefix: String,
    pub upstream: Listen,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RateLimitConfig {
    /// Sustained requests per second per client IP.
    pub requests_per_sec: f64,
    pub burst: f64,
    /// Login attempts (and pairing starts) per minute per client IP.
    pub logins_per_min: f64,
    pub login_burst: f64,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            requests_per_sec: 50.0,
            burst: 200.0,
            logins_per_min: 5.0,
            login_burst: 10.0,
        }
    }
}

pub const LOGIN_PATH: &str = "/api/v1/auth/login";
pub const PAIR_START_PATH: &str = "/api/v1/auth/pair/start";
pub const PAIR_POLL_PATH: &str = "/api/v1/auth/pair/poll";
/// Unauthenticated paths that create credentials or sessions: limited by the
/// stricter login rate.
pub const LOGIN_RATE_PATHS: [&str; 2] = [LOGIN_PATH, PAIR_START_PATH];
/// Public share-link endpoints served by the drive.
pub const SHARE_LINK_PREFIX: &str = "/api/v1/drive/public/";

impl Default for Config {
    fn default() -> Self {
        let tcp = |port| Listen::Tcp(SocketAddr::from(([127, 0, 0, 1], port)));
        let identity = tcp(8081);
        let drive = tcp(8082);
        Self {
            listen: SocketAddr::from(([127, 0, 0, 1], 8080)),
            tls: None,
            public_keys_path: "/var/lib/homesystem/keys/public.json".into(),
            web_root: None,
            routes: vec![
                route("/api/v1/auth", &identity),
                route("/api/v1/me", &identity),
                route("/api/v1/users", &identity),
                route("/api/v1/drive", &drive),
            ],
            public_paths: vec![
                LOGIN_PATH.into(),
                "/api/v1/auth/refresh".into(),
                PAIR_START_PATH.into(),
                PAIR_POLL_PATH.into(),
            ],
            public_prefixes: vec![SHARE_LINK_PREFIX.into()],
            rate_limit: RateLimitConfig::default(),
        }
    }
}

fn route(prefix: &str, upstream: &Listen) -> Route {
    Route {
        prefix: prefix.into(),
        upstream: upstream.clone(),
    }
}
