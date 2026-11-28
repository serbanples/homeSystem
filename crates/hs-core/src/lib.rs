//! Shared building blocks used by every homeSystem service.

pub mod auth;
pub mod config;
pub mod db;
pub mod error;
pub mod events;
pub mod http;
pub mod serve;
pub mod systemd;
pub mod telemetry;
#[cfg(feature = "testing")]
pub mod testing;

pub use config::{load_config, ConfigError};
pub use error::{AppError, AppResult};
