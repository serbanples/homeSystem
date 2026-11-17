use std::{net::SocketAddr, path::PathBuf, time::Duration};

use hs_core::serve::Listen;
use serde::{Deserialize, Serialize};

/// `/etc/homesystem/identity.toml` (or `HS_IDENTITY__*` env vars).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub listen: Listen,
    /// Holds `identity.db` and the private signing key.
    pub data_dir: PathBuf,
    /// Where the public key set is published for other services to verify tokens.
    pub public_keys_path: PathBuf,
    pub access_token_ttl_secs: u64,
    pub refresh_token_ttl_days: u64,
    /// How long a device pairing code stays valid.
    pub pairing_ttl_secs: u64,
    /// Pending pairing requests allowed at once (server-wide).
    pub max_pending_pairings: i64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: Listen::Tcp(SocketAddr::from(([127, 0, 0, 1], 8081))),
            data_dir: "/var/lib/homesystem/identity".into(),
            public_keys_path: "/var/lib/homesystem/keys/public.json".into(),
            access_token_ttl_secs: 15 * 60,
            refresh_token_ttl_days: 30,
            pairing_ttl_secs: 600,
            max_pending_pairings: 50,
        }
    }
}

impl Config {
    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("identity.db")
    }

    pub fn access_ttl(&self) -> Duration {
        Duration::from_secs(self.access_token_ttl_secs)
    }

    pub fn pairing(&self) -> crate::pairing::PairingSettings {
        crate::pairing::PairingSettings {
            ttl_secs: self.pairing_ttl_secs,
            max_pending: self.max_pending_pairings,
            ..Default::default()
        }
    }

    pub fn refresh_ttl(&self) -> Duration {
        Duration::from_secs(self.refresh_token_ttl_days * 24 * 60 * 60)
    }
}
