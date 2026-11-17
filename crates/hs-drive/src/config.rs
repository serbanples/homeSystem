use std::{net::SocketAddr, path::PathBuf};

use hs_core::{events::EventsConfig, serve::Listen};
use serde::{Deserialize, Serialize};

/// `/etc/homesystem/drive.toml` (or `HS_DRIVE__*` env vars).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub listen: Listen,
    /// Root of the file store (on the data pool in production).
    pub storage_root: PathBuf,
    /// Public key set published by the identity service.
    pub public_keys_path: PathBuf,
    pub events: EventsConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: Listen::Tcp(SocketAddr::from(([127, 0, 0, 1], 8082))),
            storage_root: "/var/lib/homesystem/drive".into(),
            public_keys_path: "/var/lib/homesystem/keys/public.json".into(),
            events: EventsConfig::default(),
        }
    }
}
