//! Drive service: each user's private `home` space and the household `shared`
//! space, stored as plain files on disk.

pub mod api;
pub mod config;
pub mod paths;
pub mod storage;

use std::sync::Arc;

use axum::{extract::FromRef, Router};
use hs_core::{auth::TokenVerifier, events::EventBus};

pub use config::Config;
use storage::Storage;

#[derive(Clone)]
pub struct AppState {
    pub storage: Arc<Storage>,
    pub verifier: Arc<TokenVerifier>,
    pub events: EventBus,
}

impl FromRef<AppState> for Arc<TokenVerifier> {
    fn from_ref(state: &AppState) -> Self {
        state.verifier.clone()
    }
}

/// The service's HTTP app: `/api/v1/drive/...` plus the standard middleware.
pub fn router(state: AppState) -> Router {
    let (routes, _) = api::routes().split_for_parts();
    hs_core::http::with_common_layers(
        Router::new()
            .nest(hs_api_types::v1::BASE_PATH, routes)
            .with_state(state),
    )
}

/// This service's part of the v1 OpenAPI document.
pub fn openapi() -> utoipa::openapi::OpenApi {
    api::routes().split_for_parts().1
}

pub async fn init(config: &Config) -> anyhow::Result<AppState> {
    Ok(AppState {
        storage: Arc::new(Storage::open(&config.storage_root)?),
        verifier: Arc::new(TokenVerifier::from_file(&config.public_keys_path)?),
        events: EventBus::from_config(&config.events).await?,
    })
}
