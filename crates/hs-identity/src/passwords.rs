//! Password hashing (Argon2id, default parameters) and input validation.
//! Hashing is CPU-heavy: callers run it on the blocking thread pool.

use std::sync::LazyLock;

use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use hs_core::AppError;

pub const MIN_PASSWORD_LEN: usize = 8;
pub const MAX_PASSWORD_LEN: usize = 1024;

/// Hash of a random password, verified against when the username does not exist
/// so that unknown users take as long as wrong passwords.
static DUMMY_HASH: LazyLock<String> = LazyLock::new(|| {
    let mut random = [0u8; 32];
    rand::fill(&mut random);
    hash_blocking(&format!("{random:?}")).expect("hashing dummy password")
});

pub fn validate(password: &str) -> Result<(), AppError> {
    let len = password.chars().count();
    if len < MIN_PASSWORD_LEN {
        return Err(AppError::bad_request("password is too short").with_field(
            "password",
            format!("must be at least {MIN_PASSWORD_LEN} characters"),
        ));
    }
    if password.len() > MAX_PASSWORD_LEN {
        return Err(AppError::bad_request("password is too long").with_field(
            "password",
            format!("must be at most {MAX_PASSWORD_LEN} bytes"),
        ));
    }
    Ok(())
}

fn hash_blocking(password: &str) -> anyhow::Result<String> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| anyhow::anyhow!("hashing password: {e}"))
}

pub async fn hash(password: String) -> Result<String, AppError> {
    tokio::task::spawn_blocking(move || hash_blocking(&password))
        .await
        .map_err(AppError::internal)?
        .map_err(AppError::internal)
}

/// Verify `password` against `hash`, or against a dummy hash when `hash` is `None`
/// (unknown user). Always takes roughly the same time.
pub async fn verify(password: String, hash: Option<String>) -> Result<bool, AppError> {
    tokio::task::spawn_blocking(move || {
        let (hash, real) = match hash {
            Some(h) => (h, true),
            None => (DUMMY_HASH.clone(), false),
        };
        let ok = Argon2::default()
            .verify_password(password.as_bytes(), hash.as_str())
            .is_ok();
        ok && real
    })
    .await
    .map_err(AppError::internal)
}

/// Normalise and validate a username: lowercase, 3–32 chars of `a-z 0-9 . _ -`,
/// starting with a letter or digit.
pub fn normalize_username(raw: &str) -> Result<String, AppError> {
    let username = raw.trim().to_lowercase();
    let valid_len = (3..=32).contains(&username.len());
    let valid_chars = username
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'));
    let valid_start = username
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric());
    if valid_len && valid_chars && valid_start {
        Ok(username)
    } else {
        Err(AppError::bad_request("invalid username").with_field(
            "username",
            "3–32 characters: letters, digits, '.', '_' or '-', starting with a letter or digit",
        ))
    }
}

pub fn normalize_display_name(raw: &str) -> Result<String, AppError> {
    let name = raw.trim().to_owned();
    if name.is_empty() || name.chars().count() > 64 {
        Err(AppError::bad_request("invalid display name")
            .with_field("displayName", "1–64 characters"))
    } else {
        Ok(name)
    }
}
