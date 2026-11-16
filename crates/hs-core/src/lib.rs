//! Shared building blocks used by every homeSystem service.

pub mod config;
pub mod telemetry;

pub use config::{load_config, ConfigError};
