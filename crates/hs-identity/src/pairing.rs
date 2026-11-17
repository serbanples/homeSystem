//! Device pairing: sign a TV or phone in without typing a password there
//! (the OAuth "device authorization" flow, RFC 8628, in this API's style).
//!
//! 1. The device calls `POST /auth/pair/start` (public) and shows the returned
//!    `code` (and a QR code linking to `/pair?code=...`). It keeps `pairingId`.
//! 2. A signed-in user opens `/pair`, checks the device name
//!    (`GET /auth/pair/{code}`) and approves or denies it.
//! 3. The device polls `POST /auth/pair/poll` with `pairingId`. After approval
//!    it receives tokens for a new session of its own, exactly once; the request
//!    is then gone. Codes expire after `pairing_ttl_secs`.
//!
//! The user code (40 bits, short-lived, only usable by a signed-in user) is what
//! people type; the `pairingId` secret (256 bits) is what proves the device.

use axum::{extract::State, http::StatusCode};
use hs_api_types::v1::{
    ApiError, ErrorCode, PairDecisionRequest, PairPollRequest, PairPollResponse, PairStartRequest,
    PairStartResponse, PairStatus, PairingRequest, SignInMethod,
};
use hs_core::{
    auth::AuthUser,
    http::{ApiJson, ApiPath},
    AppError, AppResult,
};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::device_label,
    store::{self, NewPairing},
    tokens, AppState,
};

const TAG: &str = "pairing";
/// Unambiguous characters (no 0/O, 1/I): 32 symbols, 5 bits each.
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const CODE_LEN: usize = 8;
pub const VERIFICATION_PATH: &str = "/pair";

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(start))
        .routes(routes!(poll))
        .routes(routes!(show))
        .routes(routes!(approve))
        .routes(routes!(deny))
}

/// Pairing limits, from config.
#[derive(Debug, Clone)]
pub struct PairingSettings {
    pub ttl_secs: u64,
    pub interval_secs: u64,
    /// Pending requests allowed at once (server-wide), to bound abuse of the
    /// public start endpoint.
    pub max_pending: i64,
}

impl Default for PairingSettings {
    fn default() -> Self {
        Self {
            ttl_secs: 600,
            interval_secs: 2,
            max_pending: 50,
        }
    }
}

/// A random user code, normalised (no dash).
fn new_code() -> String {
    let mut bytes = [0u8; CODE_LEN];
    rand::fill(&mut bytes);
    bytes
        .iter()
        .map(|b| CODE_ALPHABET[usize::from(b & 31)] as char)
        .collect()
}

/// `ABCDEFGH` → `ABCD-EFGH`.
pub fn display_code(code: &str) -> String {
    let (a, b) = code.split_at(code.len().min(4));
    format!("{a}-{b}")
}

/// Accept what people type: any case, with or without dash or spaces.
pub fn normalize_code(input: &str) -> Option<String> {
    let code: String = input
        .chars()
        .filter(|c| !matches!(c, '-' | ' '))
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (code.len() == CODE_LEN && code.bytes().all(|b| CODE_ALPHABET.contains(&b))).then_some(code)
}

fn not_found() -> AppError {
    AppError::not_found("no pending pairing request with that code")
}

/// Start pairing this device. No account needed.
#[utoipa::path(post, path = "/auth/pair/start", tag = TAG,
    request_body = PairStartRequest,
    responses(
        (status = 200, body = PairStartResponse),
        (status = 429, description = "Too many pending requests", body = ApiError),
    ))]
async fn start(
    State(state): State<AppState>,
    ApiJson(req): ApiJson<PairStartRequest>,
) -> AppResult<ApiJson<PairStartResponse>> {
    store::delete_expired_pairings(&state.db).await?;
    if store::count_pending_pairings(&state.db).await? >= state.pairing.max_pending {
        return Err(AppError::new(
            ErrorCode::RateLimited,
            "too many devices are waiting to be paired; try again in a few minutes",
        ));
    }
    let device = device_label(Some(req.device_name));
    let secret = tokens::new_secret();
    let id = Uuid::now_v7();
    let ttl = i64::try_from(state.pairing.ttl_secs).unwrap_or(600);
    // Codes are random; retry the rare collision with a live one.
    for _ in 0..5 {
        let code = new_code();
        let created = store::create_pairing(
            &state.db,
            NewPairing {
                id,
                secret_hash: &secret.hash,
                code: &code,
                device_name: &device,
                expires_at: store::now() + ttl,
            },
        )
        .await?;
        if created {
            tracing::info!(pairing = %id, device = %device, "pairing started");
            return Ok(ApiJson(PairStartResponse {
                code: display_code(&code),
                verification_path: VERIFICATION_PATH.to_owned(),
                pairing_id: tokens::format(id, &secret.secret),
                expires_in: state.pairing.ttl_secs,
                interval: state.pairing.interval_secs,
            }));
        }
    }
    Err(AppError::internal(anyhow::anyhow!(
        "could not find a free pairing code"
    )))
}

/// Check whether the request was answered. No account needed (the
/// `pairingId` is the device's proof).
#[utoipa::path(post, path = "/auth/pair/poll", tag = TAG,
    request_body = PairPollRequest,
    responses(
        (status = 200, body = PairPollResponse),
        (status = 404, description = "Unknown or expired; start over", body = ApiError),
    ))]
async fn poll(
    State(state): State<AppState>,
    ApiJson(req): ApiJson<PairPollRequest>,
) -> AppResult<ApiJson<PairPollResponse>> {
    let gone = || AppError::not_found("pairing request expired or unknown; start over");
    let (id, secret) = tokens::parse(&req.pairing_id).ok_or_else(gone)?;
    let pairing = store::get_pairing(&state.db, id).await?.ok_or_else(gone)?;
    if !tokens::hashes_match(&tokens::hash_secret(secret), &pairing.secret_hash) {
        return Err(gone());
    }
    if pairing.status == PairStatus::Pending {
        return Ok(ApiJson(PairPollResponse {
            status: PairStatus::Pending,
            tokens: None,
        }));
    }
    // Answered: consume it so the tokens are handed out once.
    let pairing = store::take_answered_pairing(&state.db, id)
        .await?
        .ok_or_else(gone)?;
    let user = match (pairing.status, pairing.user_id) {
        (PairStatus::Approved, Some(user_id)) => store::get_user(&state.db, user_id)
            .await?
            .filter(|u| !u.disabled),
        _ => None,
    };
    let Some(user) = user else {
        return Ok(ApiJson(PairPollResponse {
            status: PairStatus::Denied,
            tokens: None,
        }));
    };

    let refresh = tokens::new_secret();
    let session = store::create_session(
        &state.db,
        user.id,
        &pairing.device_name,
        SignInMethod::Pairing,
        &refresh.hash,
        store::now() + state.refresh_ttl_secs(),
    )
    .await?;
    tracing::info!(user = %user.id, %session, device = %pairing.device_name, "device paired");
    Ok(ApiJson(PairPollResponse {
        status: PairStatus::Approved,
        tokens: Some(state.token_response(user, session, &refresh.secret)?),
    }))
}

/// Look up a pending request before approving it (shows the device name).
#[utoipa::path(get, path = "/auth/pair/{code}", tag = TAG,
    security(("bearer" = [])),
    params(("code" = String, Path, description = "As shown on the device")),
    responses((status = 200, body = PairingRequest), (status = 404, body = ApiError)))]
async fn show(
    State(state): State<AppState>,
    AuthUser(_claims): AuthUser,
    ApiPath(code): ApiPath<String>,
) -> AppResult<ApiJson<PairingRequest>> {
    let code = normalize_code(&code).ok_or_else(not_found)?;
    let pairing = store::get_pending_pairing(&state.db, &code)
        .await?
        .ok_or_else(not_found)?;
    Ok(ApiJson(PairingRequest {
        code: display_code(&pairing.code),
        device_name: pairing.device_name,
        created_at: store::ts(pairing.created_at),
        expires_at: store::ts(pairing.expires_at),
    }))
}

/// Sign the device in as yourself.
#[utoipa::path(post, path = "/auth/pair/approve", tag = TAG,
    security(("bearer" = [])),
    request_body = PairDecisionRequest,
    responses((status = 204), (status = 404, body = ApiError)))]
async fn approve(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiJson(req): ApiJson<PairDecisionRequest>,
) -> AppResult<StatusCode> {
    decide(&state, &req.code, PairStatus::Approved, Some(claims.sub)).await?;
    tracing::info!(user = %claims.sub, "pairing approved");
    Ok(StatusCode::NO_CONTENT)
}

/// Refuse the request; the device is told so.
#[utoipa::path(post, path = "/auth/pair/deny", tag = TAG,
    security(("bearer" = [])),
    request_body = PairDecisionRequest,
    responses((status = 204), (status = 404, body = ApiError)))]
async fn deny(
    State(state): State<AppState>,
    AuthUser(_claims): AuthUser,
    ApiJson(req): ApiJson<PairDecisionRequest>,
) -> AppResult<StatusCode> {
    decide(&state, &req.code, PairStatus::Denied, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn decide(
    state: &AppState,
    code: &str,
    status: PairStatus,
    user: Option<Uuid>,
) -> AppResult<()> {
    let code = normalize_code(code).ok_or_else(not_found)?;
    if store::decide_pairing(&state.db, &code, status, user).await? {
        Ok(())
    } else {
        Err(not_found())
    }
}
