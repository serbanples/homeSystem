//! Refresh tokens: `<session id>.<random secret>`. Only SHA-256 of the secret is
//! stored, and it changes on every refresh.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;

pub struct RefreshSecret {
    pub secret: String,
    pub hash: Vec<u8>,
}

pub fn new_secret() -> RefreshSecret {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes);
    let secret = URL_SAFE_NO_PAD.encode(bytes);
    let hash = hash_secret(&secret);
    RefreshSecret { secret, hash }
}

pub fn hash_secret(secret: &str) -> Vec<u8> {
    Sha256::digest(secret.as_bytes()).to_vec()
}

pub fn format(session: Uuid, secret: &str) -> String {
    format!("{}.{secret}", session.simple())
}

/// Split a refresh token into (session id, secret).
pub fn parse(token: &str) -> Option<(Uuid, &str)> {
    let (session, secret) = token.split_once('.')?;
    let session = Uuid::try_parse(session).ok()?;
    (!secret.is_empty()).then_some((session, secret))
}

pub fn hashes_match(a: &[u8], b: &[u8]) -> bool {
    a.ct_eq(b).into()
}
