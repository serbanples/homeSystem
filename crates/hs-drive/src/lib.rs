//! Drive service: each user's private `home` space and the household `shared`
//! space, stored as plain files on disk.

pub mod api;
pub mod config;
pub mod paths;
pub mod shares;
pub mod storage;
pub mod store;
pub mod sweep;
pub mod thumbs;
pub mod trash;
pub mod uploads;

use std::sync::Arc;

use axum::{extract::FromRef, Router};
use hs_core::{auth::TokenVerifier, db::Pool, events::EventBus};

pub use config::{Config, Settings};
use storage::Storage;
use thumbs::Thumbnailer;
use uploads::UploadLocks;

#[derive(Clone)]
pub struct AppState {
    pub storage: Arc<Storage>,
    pub verifier: Arc<TokenVerifier>,
    pub events: EventBus,
    pub db: Pool,
    pub settings: Arc<Settings>,
    pub upload_locks: Arc<UploadLocks>,
    pub thumbnailer: Arc<Thumbnailer>,
}

impl FromRef<AppState> for Arc<TokenVerifier> {
    fn from_ref(state: &AppState) -> Self {
        state.verifier.clone()
    }
}

impl AppState {
    pub fn new(
        storage: Storage,
        verifier: TokenVerifier,
        events: EventBus,
        db: Pool,
        settings: Settings,
    ) -> Self {
        let thumbnailer = Thumbnailer::new(storage.thumbs_dir(), settings.ffmpeg_path.clone());
        Self {
            thumbnailer: Arc::new(thumbnailer),
            storage: Arc::new(storage),
            verifier: Arc::new(verifier),
            events,
            db,
            settings: Arc::new(settings),
            upload_locks: Arc::default(),
        }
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

/// Open storage and the database (running migrations) and connect to the event bus.
pub async fn init(config: &Config) -> anyhow::Result<AppState> {
    let storage = Storage::open(&config.storage_root)?;
    let db = hs_core::db::open_sqlite(&config.db_path()).await?;
    store::MIGRATOR.run(&db).await?;
    Ok(AppState::new(
        storage,
        TokenVerifier::from_file(&config.public_keys_path)?,
        EventBus::from_config(&config.events).await?,
        db,
        config.settings(),
    ))
}
