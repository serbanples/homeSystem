//! Layered service configuration.
//!
//! Precedence (lowest → highest):
//! 1. `T::default()`
//! 2. TOML file: `$HS_CONFIG_DIR/<service>.toml` (default dir `/etc/homesystem`)
//! 3. Environment: `HS_<SERVICE>__<KEY>`; `__` separates nested keys,
//!    e.g. `HS_GATEWAY__LISTEN__PORT=8443` → `listen.port`.
//!
//! The NixOS module renders the TOML file; env vars are for dev and overrides.

use std::path::PathBuf;

use figment::{
    providers::{Env, Format, Serialized, Toml},
    Figment,
};
use serde::{de::DeserializeOwned, Serialize};

pub const DEFAULT_CONFIG_DIR: &str = "/etc/homesystem";

#[derive(Debug, thiserror::Error)]
#[error("invalid configuration for service `{service}`: {source}")]
pub struct ConfigError {
    service: String,
    #[source]
    source: Box<figment::Error>,
}

/// Directory holding `<service>.toml` files.
pub fn config_dir() -> PathBuf {
    std::env::var_os("HS_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_CONFIG_DIR))
}

/// Build the figment for `service` without extracting it (useful for tests and tooling).
pub fn figment<T: Serialize + Default>(service: &str) -> Figment {
    let file = config_dir().join(format!("{service}.toml"));
    let env_prefix = format!("HS_{}__", service.to_ascii_uppercase().replace('-', "_"));
    Figment::from(Serialized::defaults(T::default()))
        .merge(Toml::file(file))
        .merge(Env::prefixed(&env_prefix).split("__"))
}

/// Load the configuration for `service` (e.g. `"gateway"`).
pub fn load_config<T>(service: &str) -> Result<T, ConfigError>
where
    T: Serialize + DeserializeOwned + Default,
{
    figment::<T>(service).extract().map_err(|e| ConfigError {
        service: service.to_owned(),
        source: Box::new(e),
    })
}
