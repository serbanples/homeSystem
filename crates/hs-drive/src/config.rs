use std::{net::SocketAddr, path::PathBuf, time::Duration};

use hs_core::{events::EventsConfig, serve::Listen};
use serde::{Deserialize, Serialize};

/// `/etc/homesystem/drive.toml` (or `HS_DRIVE__*` env vars).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub listen: Listen,
    /// Root of the file store (on the data pool in production). Also holds the
    /// service's database (`drive.db`), outside every user-visible space.
    pub storage_root: PathBuf,
    /// Public key set published by the identity service.
    pub public_keys_path: PathBuf,
    pub events: EventsConfig,
    /// Largest resumable upload accepted; unset means only free space limits it.
    pub max_upload_bytes: Option<u64>,
    /// Unfinished resumable uploads are discarded after this long without progress.
    pub upload_expiry_hours: u64,
    /// Trashed items are deleted for good after this many days.
    pub trash_retention_days: u64,
    /// ffmpeg binary for video thumbnails (and images the built-in decoders can't read).
    pub ffmpeg_path: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: Listen::Tcp(SocketAddr::from(([127, 0, 0, 1], 8082))),
            storage_root: "/var/lib/homesystem/drive".into(),
            public_keys_path: "/var/lib/homesystem/keys/public.json".into(),
            events: EventsConfig::default(),
            max_upload_bytes: None,
            upload_expiry_hours: 24,
            trash_retention_days: 30,
            ffmpeg_path: "ffmpeg".into(),
        }
    }
}

impl Config {
    pub fn db_path(&self) -> PathBuf {
        self.storage_root.join("drive.db")
    }

    pub fn settings(&self) -> Settings {
        Settings {
            max_upload_bytes: self.max_upload_bytes,
            upload_expiry: Duration::from_secs(self.upload_expiry_hours * 60 * 60),
            trash_retention: Duration::from_secs(self.trash_retention_days * 24 * 60 * 60),
            ffmpeg_path: self.ffmpeg_path.clone(),
        }
    }
}

/// Runtime limits derived from [`Config`].
#[derive(Debug, Clone)]
pub struct Settings {
    pub max_upload_bytes: Option<u64>,
    pub upload_expiry: Duration,
    pub trash_retention: Duration,
    pub ffmpeg_path: PathBuf,
}

impl Default for Settings {
    fn default() -> Self {
        Config::default().settings()
    }
}
