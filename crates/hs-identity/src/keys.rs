//! The service's token signing key: created on first start, persisted with
//! owner-only permissions, and its public half published for verifiers.

use std::path::Path;

use anyhow::Context;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use hs_core::auth::{PublicKeySet, SigningKeyPair};
use serde::{Deserialize, Serialize};

const KEY_FILE: &str = "signing-key.json";

#[derive(Serialize, Deserialize)]
struct StoredKey {
    kid: String,
    /// base64url Ed25519 seed.
    seed: String,
}

/// Load `<dir>/signing-key.json`, creating a new key if it does not exist.
pub fn load_or_create(dir: &Path) -> anyhow::Result<SigningKeyPair> {
    let path = dir.join(KEY_FILE);
    if path.exists() {
        let stored: StoredKey = serde_json::from_slice(
            &std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?,
        )
        .context("parsing signing key file")?;
        let seed: [u8; 32] = URL_SAFE_NO_PAD
            .decode(&stored.seed)
            .context("decoding signing key")?
            .try_into()
            .map_err(|_| anyhow::anyhow!("signing key seed must be 32 bytes"))?;
        return Ok(SigningKeyPair::from_seed(stored.kid, seed));
    }

    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let key = SigningKeyPair::generate();
    let stored = StoredKey {
        kid: key.kid().to_owned(),
        seed: URL_SAFE_NO_PAD.encode(key.seed()),
    };
    write_private(&path, &serde_json::to_vec_pretty(&stored)?)?;
    tracing::info!(kid = key.kid(), "generated new token signing key");
    Ok(key)
}

/// Write the public half for other services.
pub fn publish(key: &SigningKeyPair, path: &Path) -> anyhow::Result<()> {
    PublicKeySet {
        keys: vec![key.public_key()],
    }
    .save(path)
    .with_context(|| format!("publishing public keys to {}", path.display()))
}

#[cfg(unix)]
fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("creating {}", path.display()))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(not(unix))]
fn write_private(path: &Path, _bytes: &[u8]) -> anyhow::Result<()> {
    anyhow::bail!(
        "refusing to write {} without unix permissions",
        path.display()
    )
}
