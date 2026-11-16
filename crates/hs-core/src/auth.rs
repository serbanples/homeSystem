//! Access tokens: short-lived EdDSA (Ed25519) JWTs.
//!
//! - `hs-identity` owns the signing key ([`SigningKeyPair`]) and issues tokens via
//!   [`TokenIssuer`]. It publishes the public keys as a [`PublicKeySet`] file.
//! - Every other service loads that file into a [`TokenVerifier`] and protects
//!   handlers with the [`AuthUser`] extractor. Services verify tokens themselves
//!   (cheap with Ed25519), so nothing trusts headers set by the gateway.
//! - Keys carry a `kid` so they can be rotated: verifiers accept every key in the set.

use std::{collections::HashMap, path::Path, sync::Arc, time::Duration};

use anyhow::{bail, Context};
use axum::{
    extract::{FromRef, FromRequestParts},
    http::{header::AUTHORIZATION, request::Parts},
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use hs_api_types::v1::Role;
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::AppError;

pub const ISSUER: &str = "homesystem";
pub const AUDIENCE: &str = "homesystem-api";
/// Clock skew tolerated when checking `exp`.
pub const LEEWAY_SECS: u64 = 5;

/// Claims carried by an access token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    /// User id.
    pub sub: Uuid,
    /// Session (device login) id; revoking the session stops refreshes.
    pub sid: Uuid,
    pub role: Role,
    /// Permission scopes for app tokens; empty for first-party user tokens.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
    pub iss: String,
    pub aud: String,
    /// Issued at (unix seconds).
    pub iat: u64,
    /// Expires at (unix seconds).
    pub exp: u64,
}

impl Claims {
    /// Claims for `user`/`session` valid for `ttl` from now.
    pub fn new(user: Uuid, session: Uuid, role: Role, ttl: Duration) -> Self {
        let now = jsonwebtoken::get_current_timestamp();
        Self {
            sub: user,
            sid: session,
            role,
            scopes: Vec::new(),
            iss: ISSUER.to_owned(),
            aud: AUDIENCE.to_owned(),
            iat: now,
            exp: now + ttl.as_secs(),
        }
    }

    pub fn require_admin(&self) -> Result<(), AppError> {
        if self.role.is_admin() {
            Ok(())
        } else {
            Err(AppError::forbidden("administrator role required"))
        }
    }
}

/// An Ed25519 signing key with its key id. Persist the seed (32 bytes) securely.
#[derive(Clone)]
pub struct SigningKeyPair {
    kid: String,
    seed: [u8; 32],
}

impl std::fmt::Debug for SigningKeyPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SigningKeyPair")
            .field("kid", &self.kid)
            .finish_non_exhaustive()
    }
}

impl SigningKeyPair {
    /// A fresh random key with a random `kid`.
    pub fn generate() -> Self {
        let mut seed = [0u8; 32];
        rand::fill(&mut seed);
        Self::from_seed(Uuid::now_v7().simple().to_string(), seed)
    }

    pub fn from_seed(kid: impl Into<String>, seed: [u8; 32]) -> Self {
        Self {
            kid: kid.into(),
            seed,
        }
    }

    pub fn kid(&self) -> &str {
        &self.kid
    }

    pub fn seed(&self) -> &[u8; 32] {
        &self.seed
    }

    pub fn public_key(&self) -> PublicKey {
        let verifying = ed25519_dalek::SigningKey::from_bytes(&self.seed).verifying_key();
        PublicKey {
            kid: self.kid.clone(),
            x: URL_SAFE_NO_PAD.encode(verifying.to_bytes()),
        }
    }

    /// PKCS#8 v1 DER encoding of the private key (RFC 8410), as jsonwebtoken expects.
    fn pkcs8_der(&self) -> Vec<u8> {
        const PREFIX: [u8; 16] = [
            0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22,
            0x04, 0x20,
        ];
        let mut der = PREFIX.to_vec();
        der.extend_from_slice(&self.seed);
        der
    }
}

/// A public verification key: `x` is the base64url raw Ed25519 key (as in a JWK).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicKey {
    pub kid: String,
    pub x: String,
}

/// The set of currently valid public keys, published by identity for verifiers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicKeySet {
    pub keys: Vec<PublicKey>,
}

impl PublicKeySet {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let raw = std::fs::read(path)
            .with_context(|| format!("reading public keys from {}", path.display()))?;
        serde_json::from_slice(&raw).context("parsing public key set")
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

/// Signs access tokens.
pub struct TokenIssuer {
    kid: String,
    key: EncodingKey,
}

impl TokenIssuer {
    pub fn new(key: &SigningKeyPair) -> Self {
        Self {
            kid: key.kid.clone(),
            key: EncodingKey::from_ed_der(&key.pkcs8_der()),
        }
    }

    pub fn sign(&self, claims: &Claims) -> anyhow::Result<String> {
        let mut header = Header::new(Algorithm::EdDSA);
        header.kid = Some(self.kid.clone());
        jsonwebtoken::encode(&header, claims, &self.key).context("signing access token")
    }
}

/// Why a token was rejected (all map to 401).
#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    #[error("malformed token")]
    Malformed,
    #[error("unknown signing key")]
    UnknownKey,
    #[error("token expired")]
    Expired,
    #[error("invalid token: {0}")]
    Invalid(String),
}

/// Verifies access tokens against a [`PublicKeySet`].
#[derive(Clone)]
pub struct TokenVerifier {
    keys: HashMap<String, DecodingKey>,
    validation: Validation,
}

impl TokenVerifier {
    pub fn new(set: &PublicKeySet) -> anyhow::Result<Self> {
        if set.keys.is_empty() {
            bail!("public key set is empty");
        }
        let keys = set
            .keys
            .iter()
            .map(|k| {
                let raw = URL_SAFE_NO_PAD
                    .decode(&k.x)
                    .with_context(|| format!("decoding public key {}", k.kid))?;
                if raw.len() != 32 {
                    bail!("public key {} is not a 32-byte Ed25519 key", k.kid);
                }
                Ok((k.kid.clone(), DecodingKey::from_ed_der(&raw)))
            })
            .collect::<anyhow::Result<_>>()?;

        let mut validation = Validation::new(Algorithm::EdDSA);
        validation.set_issuer(&[ISSUER]);
        validation.set_audience(&[AUDIENCE]);
        validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        validation.leeway = LEEWAY_SECS;
        Ok(Self { keys, validation })
    }

    pub fn from_file(path: &Path) -> anyhow::Result<Self> {
        Self::new(&PublicKeySet::load(path)?)
    }

    pub fn verify(&self, token: &str) -> Result<Claims, TokenError> {
        let header = jsonwebtoken::decode_header(token).map_err(|_| TokenError::Malformed)?;
        let kid = header.kid.ok_or(TokenError::UnknownKey)?;
        let key = self.keys.get(&kid).ok_or(TokenError::UnknownKey)?;
        jsonwebtoken::decode::<Claims>(token, key, &self.validation)
            .map(|data| data.claims)
            .map_err(|e| match e.kind() {
                jsonwebtoken::errors::ErrorKind::ExpiredSignature => TokenError::Expired,
                _ => TokenError::Invalid(e.to_string()),
            })
    }
}

/// Extractor for an authenticated request: requires `Authorization: Bearer <jwt>`.
/// The router state must provide `Arc<TokenVerifier>` via `FromRef`.
#[derive(Debug, Clone)]
pub struct AuthUser(pub Claims);

impl<S> FromRequestParts<S> for AuthUser
where
    S: Send + Sync,
    Arc<TokenVerifier>: FromRef<S>,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let header = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| AppError::unauthorized("missing bearer token"))?;
        let token = header
            .strip_prefix("Bearer ")
            .or_else(|| header.strip_prefix("bearer "))
            .ok_or_else(|| AppError::unauthorized("expected a bearer token"))?;
        let verifier = Arc::<TokenVerifier>::from_ref(state);
        verifier
            .verify(token.trim())
            .map(AuthUser)
            .map_err(|e| AppError::unauthorized(e.to_string()))
    }
}
