//! Identity service: users, device sessions, login, device pairing and access tokens.
//!
//! - Passwords: Argon2id. Unknown users and wrong passwords look identical
//!   (same error, same timing).
//! - Access tokens: Ed25519 JWTs (`hs_core::auth`), short-lived.
//! - Refresh tokens: single-use and rotated on every refresh; replaying an old one
//!   revokes the session (token theft detection).
//! - Role changes apply on the next refresh; disabling a user or resetting their
//!   password revokes their sessions immediately (access tokens expire within the
//!   access TTL).

pub mod api;
pub mod config;
pub mod keys;
pub mod pairing;
pub mod passwords;
pub mod store;
pub mod tokens;

use std::{sync::Arc, time::Duration};

use axum::{extract::FromRef, Router};
use hs_core::{
    auth::{PublicKeySet, SigningKeyPair, TokenIssuer, TokenVerifier},
    db::Pool,
};

pub use config::Config;

#[derive(Clone)]
pub struct AppState {
    pub db: Pool,
    pub issuer: Arc<TokenIssuer>,
    pub verifier: Arc<TokenVerifier>,
    pub access_ttl: Duration,
    pub refresh_ttl: Duration,
    pub pairing: pairing::PairingSettings,
}

impl FromRef<AppState> for Arc<TokenVerifier> {
    fn from_ref(state: &AppState) -> Self {
        state.verifier.clone()
    }
}

impl AppState {
    pub fn new(
        db: Pool,
        key: &SigningKeyPair,
        access_ttl: Duration,
        refresh_ttl: Duration,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            db,
            issuer: Arc::new(TokenIssuer::new(key)),
            verifier: Arc::new(TokenVerifier::new(&PublicKeySet {
                keys: vec![key.public_key()],
            })?),
            access_ttl,
            refresh_ttl,
            pairing: pairing::PairingSettings::default(),
        })
    }
}

/// The service's HTTP app: `/api/v1/...` routes plus the standard middleware.
pub fn router(state: AppState) -> Router {
    let (routes, _) = api::routes().split_for_parts();
    hs_core::http::with_common_layers(
        Router::new()
            .nest(hs_api_types::v1::BASE_PATH, routes)
            .with_state(state),
    )
}

/// This service's part of the v1 OpenAPI document (paths relative to `/api/v1`).
pub fn openapi() -> utoipa::openapi::OpenApi {
    api::routes().split_for_parts().1
}

/// Open the database (running migrations) and load or create the signing key,
/// publishing its public half.
pub async fn init(config: &Config) -> anyhow::Result<AppState> {
    let db = hs_core::db::open_sqlite(&config.db_path()).await?;
    store::MIGRATOR.run(&db).await?;
    let key = keys::load_or_create(&config.data_dir)?;
    keys::publish(&key, &config.public_keys_path)?;
    let mut state = AppState::new(db, &key, config.access_ttl(), config.refresh_ttl())?;
    state.pairing = config.pairing();
    Ok(state)
}
