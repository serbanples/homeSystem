//! Resumable uploads: the tus 1.0 protocol (<https://tus.io/protocols/resumable-upload>),
//! core plus the `creation`, `termination` and `expiration` extensions.
//!
//! 1. `POST /drive/{space}/uploads` with `Upload-Length` and `Upload-Metadata`
//!    (`path`, optional `overwrite`) creates an upload and returns its URL in
//!    `Location`.
//! 2. `PATCH <url>` with `Upload-Offset` appends bytes. Every PATCH ends by
//!    fsyncing and recording the offset, even when the connection drops mid-body,
//!    so a client resumes with `HEAD <url>` (→ `Upload-Offset`) and PATCHes on.
//! 3. When the offset reaches the length the file is moved into place
//!    atomically and `file.created` is published.
//!
//! Uploads are private to their creator (anyone else gets 404) and expire after
//! `upload_expiry_hours` without progress.

use std::{
    collections::HashSet,
    io::SeekFrom,
    sync::{Arc, Mutex},
};

use axum::{
    body::Body,
    extract::State,
    http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use hs_api_types::v1::{ApiError, ErrorCode, Space, BASE_PATH};
use hs_core::{
    auth::{AuthUser, Claims},
    http::ApiPath,
    AppError, AppResult,
};
use http_body_util::BodyExt;
use time::OffsetDateTime;
use tokio::{
    fs,
    io::{AsyncSeekExt, AsyncWriteExt},
};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::{file_created, open_space},
    paths::DrivePath,
    store::{self, NewUpload, Upload},
    AppState,
};

pub const TUS_VERSION: &str = "1.0.0";
pub const TUS_EXTENSIONS: &str = "creation,termination,expiration";
pub const OFFSET_CONTENT_TYPE: &str = "application/offset+octet-stream";

pub const TUS_RESUMABLE: HeaderName = HeaderName::from_static("tus-resumable");
pub const TUS_VERSION_HEADER: HeaderName = HeaderName::from_static("tus-version");
pub const TUS_EXTENSION: HeaderName = HeaderName::from_static("tus-extension");
pub const TUS_MAX_SIZE: HeaderName = HeaderName::from_static("tus-max-size");
pub const UPLOAD_LENGTH: HeaderName = HeaderName::from_static("upload-length");
pub const UPLOAD_OFFSET: HeaderName = HeaderName::from_static("upload-offset");
pub const UPLOAD_METADATA: HeaderName = HeaderName::from_static("upload-metadata");
pub const UPLOAD_EXPIRES: HeaderName = HeaderName::from_static("upload-expires");
pub const UPLOAD_DEFER_LENGTH: HeaderName = HeaderName::from_static("upload-defer-length");

const TAG: &str = "uploads";

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(capabilities, create_upload))
        .routes(routes!(upload_status, append, cancel))
}

/// Uploads currently receiving a PATCH (or being cancelled). One request per
/// upload at a time; a second gets 409 and retries.
#[derive(Default)]
pub struct UploadLocks(Mutex<HashSet<Uuid>>);

pub struct UploadGuard {
    locks: Arc<UploadLocks>,
    id: Uuid,
}

impl UploadLocks {
    fn try_lock(self: &Arc<Self>, id: Uuid) -> Option<UploadGuard> {
        let mut held = self.0.lock().unwrap_or_else(|e| e.into_inner());
        held.insert(id).then(|| UploadGuard {
            locks: self.clone(),
            id,
        })
    }
}

impl Drop for UploadGuard {
    fn drop(&mut self) {
        let mut held = self.locks.0.lock().unwrap_or_else(|e| e.into_inner());
        held.remove(&self.id);
    }
}

/// Discover the server's tus support. No authentication needed.
#[utoipa::path(options, path = "/drive/{space}/uploads", tag = TAG,
    params(("space" = Space, Path)),
    responses((status = 204, headers(
        ("Tus-Resumable" = String, description = "Always `1.0.0`"),
        ("Tus-Version" = String),
        ("Tus-Extension" = String, description = "`creation,termination,expiration`"),
        ("Tus-Max-Size" = u64, description = "Largest accepted upload, when limited"),
    ))))]
async fn capabilities(State(state): State<AppState>, ApiPath(_space): ApiPath<Space>) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(TUS_RESUMABLE, HeaderValue::from_static(TUS_VERSION));
    headers.insert(TUS_VERSION_HEADER, HeaderValue::from_static(TUS_VERSION));
    headers.insert(TUS_EXTENSION, HeaderValue::from_static(TUS_EXTENSIONS));
    if let Some(max) = state.settings.max_upload_bytes {
        headers.insert(TUS_MAX_SIZE, HeaderValue::from(max));
    }
    (StatusCode::NO_CONTENT, headers).into_response()
}

/// Start a resumable upload. `Upload-Metadata` must carry `path` (destination,
/// parent folder must exist) and may carry `overwrite` (`true` to replace a file).
#[utoipa::path(post, path = "/drive/{space}/uploads", tag = TAG,
    security(("bearer" = [])),
    params(
        ("space" = Space, Path),
        ("Tus-Resumable" = String, Header, description = "`1.0.0`"),
        ("Upload-Length" = u64, Header, description = "Total size in bytes"),
        ("Upload-Metadata" = String, Header,
            description = "tus metadata: comma-separated `key base64(value)` pairs; keys `path` (required) and `overwrite`"),
    ),
    responses(
        (status = 201, description = "Created; continue with PATCH at `Location`", headers(
            ("Location" = String, description = "Upload URL"),
            ("Upload-Expires" = String, description = "HTTP date after which an idle upload is discarded"),
        )),
        (status = 400, body = ApiError),
        (status = 403, body = ApiError),
        (status = 409, description = "The destination exists", body = ApiError),
        (status = 412, description = "Unsupported tus version", body = ApiError),
        (status = 413, description = "Larger than allowed or than the free space", body = ApiError),
    ))]
async fn create_upload(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(space): ApiPath<Space>,
    headers: HeaderMap,
) -> AppResult<Response> {
    require_tus(&headers)?;
    if headers.contains_key(UPLOAD_DEFER_LENGTH) {
        return Err(AppError::bad_request(
            "Upload-Defer-Length is not supported; send Upload-Length",
        ));
    }
    let length = header_u64(&headers, &UPLOAD_LENGTH)?
        .ok_or_else(|| AppError::bad_request("missing Upload-Length"))?;
    let metadata = parse_metadata(header_str(&headers, &UPLOAD_METADATA)?.unwrap_or(""))?;
    let raw_path = metadata_value(&metadata, "path")
        .ok_or_else(|| AppError::bad_request("Upload-Metadata must include `path`"))?;
    let path = DrivePath::parse(&raw_path)?;
    let overwrite = metadata_value(&metadata, "overwrite").is_some_and(|v| v == "true" || v == "1");

    let root = open_space(&state, &claims, space, true).await?;
    root.check_new_file(&path, overwrite).await?;
    if state
        .settings
        .max_upload_bytes
        .is_some_and(|max| length > max)
    {
        return Err(AppError::new(
            ErrorCode::PayloadTooLarge,
            "the file is larger than this server accepts",
        ));
    }
    let free = state.storage.available_space()?;
    if length > free {
        return Err(AppError::new(
            ErrorCode::PayloadTooLarge,
            "not enough free space on the server",
        ));
    }

    let upload = store::create_upload(
        &state.db,
        NewUpload {
            user_id: claims.sub,
            space,
            path: &path.to_string(),
            overwrite,
            length,
            expires_at: state.next_upload_expiry(),
        },
    )
    .await?;
    fs::File::create(state.storage.upload_file(upload.id)).await?;
    tracing::info!(user = %claims.sub, ?space, %path, length, upload = %upload.id, "upload started");

    let mut response = StatusCode::CREATED.into_response();
    let headers = response.headers_mut();
    tus_headers(headers);
    headers.insert(
        header::LOCATION,
        HeaderValue::from_str(&format!(
            "{BASE_PATH}/drive/{}/uploads/{}",
            store::space_str(space),
            upload.id.simple()
        ))
        .map_err(AppError::internal)?,
    );
    headers.insert(UPLOAD_EXPIRES, http_date(upload.expires_at)?);

    if length == 0 {
        // Nothing to PATCH: complete right away.
        finish(&state, &claims, &upload).await?;
    }
    Ok(response)
}

/// Where an upload stands: `Upload-Offset` is where to resume.
#[utoipa::path(head, path = "/drive/{space}/uploads/{id}", tag = TAG,
    security(("bearer" = [])),
    params(("space" = Space, Path), ("id" = Uuid, Path)),
    responses(
        (status = 200, headers(
            ("Upload-Offset" = u64, description = "Bytes received and stored"),
            ("Upload-Length" = u64),
            ("Upload-Expires" = String),
        )),
        (status = 404, description = "Unknown, expired, finished or someone else's upload"),
    ))]
async fn upload_status(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath((space, id)): ApiPath<(Space, Uuid)>,
) -> AppResult<Response> {
    let upload = load(&state, &claims, space, id).await?;
    let mut response = StatusCode::OK.into_response();
    let headers = response.headers_mut();
    tus_headers(headers);
    headers.insert(UPLOAD_OFFSET, HeaderValue::from(upload.committed));
    headers.insert(UPLOAD_LENGTH, HeaderValue::from(upload.length));
    headers.insert(UPLOAD_EXPIRES, http_date(upload.expires_at)?);
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

/// Append bytes at `Upload-Offset` (must equal the current offset). When the
/// upload is complete the file appears at its destination.
#[utoipa::path(patch, path = "/drive/{space}/uploads/{id}", tag = TAG,
    security(("bearer" = [])),
    params(
        ("space" = Space, Path), ("id" = Uuid, Path),
        ("Tus-Resumable" = String, Header, description = "`1.0.0`"),
        ("Upload-Offset" = u64, Header, description = "Current offset (from HEAD or the previous PATCH)"),
    ),
    request_body(content = Vec<u8>, content_type = "application/offset+octet-stream"),
    responses(
        (status = 204, description = "Stored", headers(
            ("Upload-Offset" = u64, description = "New offset"),
            ("Upload-Expires" = String, description = "Absent once the upload is complete"),
        )),
        (status = 400, body = ApiError),
        (status = 404, body = ApiError),
        (status = 409, description = "Offset mismatch, another request is writing this upload, or the destination now exists", body = ApiError),
        (status = 412, body = ApiError),
    ))]
async fn append(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath((space, id)): ApiPath<(Space, Uuid)>,
    headers: HeaderMap,
    body: Body,
) -> AppResult<Response> {
    require_tus(&headers)?;
    let content_type = header_str(&headers, &header::CONTENT_TYPE)?.unwrap_or("");
    if content_type != OFFSET_CONTENT_TYPE {
        return Err(AppError::bad_request(format!(
            "Content-Type must be {OFFSET_CONTENT_TYPE}"
        )));
    }
    let offset = header_u64(&headers, &UPLOAD_OFFSET)?
        .ok_or_else(|| AppError::bad_request("missing Upload-Offset"))?;

    let _guard = state
        .upload_locks
        .try_lock(id)
        .ok_or_else(|| AppError::conflict("another request is writing this upload; retry"))?;
    let upload = load(&state, &claims, space, id).await?;
    if offset != upload.committed {
        return Err(AppError::conflict(format!(
            "Upload-Offset is {offset} but the upload is at {}",
            upload.committed
        )));
    }

    let (committed, outcome) = write_chunk(&state, &upload, body).await?;
    let expires_at = state.next_upload_expiry();
    store::commit_upload(&state.db, id, committed, expires_at).await?;
    outcome?;

    let mut response = StatusCode::NO_CONTENT.into_response();
    tus_headers(response.headers_mut());
    response
        .headers_mut()
        .insert(UPLOAD_OFFSET, HeaderValue::from(committed));
    if committed == upload.length {
        finish(&state, &claims, &upload).await?;
    } else {
        response
            .headers_mut()
            .insert(UPLOAD_EXPIRES, http_date(expires_at)?);
    }
    Ok(response)
}

/// Cancel an upload and discard its bytes.
#[utoipa::path(delete, path = "/drive/{space}/uploads/{id}", tag = TAG,
    security(("bearer" = [])),
    params(
        ("space" = Space, Path), ("id" = Uuid, Path),
        ("Tus-Resumable" = String, Header, description = "`1.0.0`"),
    ),
    responses(
        (status = 204),
        (status = 404, body = ApiError),
        (status = 409, description = "A PATCH is in progress; retry", body = ApiError),
    ))]
async fn cancel(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath((space, id)): ApiPath<(Space, Uuid)>,
    headers: HeaderMap,
) -> AppResult<Response> {
    require_tus(&headers)?;
    let _guard = state
        .upload_locks
        .try_lock(id)
        .ok_or_else(|| AppError::conflict("another request is writing this upload; retry"))?;
    load(&state, &claims, space, id).await?;
    discard(&state, id).await?;
    let mut response = StatusCode::NO_CONTENT.into_response();
    tus_headers(response.headers_mut());
    Ok(response)
}

/// Stream `body` onto the upload's file at its committed offset, then fsync.
/// Returns the new durable offset, and whether the body was received cleanly:
/// on an interrupted body the bytes that did arrive are kept (and committed).
async fn write_chunk(
    state: &AppState,
    upload: &Upload,
    mut body: Body,
) -> AppResult<(u64, AppResult<()>)> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .open(state.storage.upload_file(upload.id))
        .await
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => AppError::not_found("upload not found"),
            _ => AppError::internal(e),
        })?;
    // Drop anything past the committed offset (written but never acknowledged).
    file.set_len(upload.committed).await?;
    file.seek(SeekFrom::Start(upload.committed)).await?;

    let mut offset = upload.committed;
    let outcome = loop {
        let Some(frame) = body.frame().await else {
            break Ok(());
        };
        let frame = match frame {
            Ok(frame) => frame,
            Err(e) => {
                tracing::info!(upload = %upload.id, offset, error = %e, "upload interrupted; keeping what arrived");
                break Err(AppError::bad_request(format!("upload interrupted: {e}")));
            }
        };
        let Some(data) = frame.data_ref() else {
            continue;
        };
        let room = upload.length - offset;
        let take = data.len().min(usize::try_from(room).unwrap_or(usize::MAX));
        file.write_all(&data[..take]).await?;
        offset += take as u64;
        if take < data.len() {
            break Err(AppError::bad_request(
                "the request carries more bytes than Upload-Length",
            ));
        }
    };
    file.flush().await?;
    file.sync_data().await?;
    Ok((offset, outcome))
}

/// Move a complete upload to its destination and forget it.
async fn finish(state: &AppState, claims: &Claims, upload: &Upload) -> AppResult<()> {
    let path = DrivePath::parse(&upload.path)?;
    let root = open_space(state, claims, upload.space, true).await?;
    let (entry, _) = root
        .place_file(
            &path,
            &state.storage.upload_file(upload.id),
            upload.overwrite,
        )
        .await?;
    store::delete_upload(&state.db, upload.id).await?;
    tracing::info!(user = %claims.sub, space = ?upload.space, %path, size = entry.size, upload = %upload.id, "upload finished");
    state
        .events
        .publish_or_log(file_created(upload.space, claims, &entry))
        .await;
    Ok(())
}

/// Delete an upload's record and bytes.
pub async fn discard(state: &AppState, id: Uuid) -> anyhow::Result<()> {
    store::delete_upload(&state.db, id).await?;
    match fs::remove_file(state.storage.upload_file(id)).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// The caller's live upload in `space`, or 404.
async fn load(state: &AppState, claims: &Claims, space: Space, id: Uuid) -> AppResult<Upload> {
    store::get_upload(&state.db, id)
        .await?
        .filter(|u| u.user_id == claims.sub && u.space == space)
        .ok_or_else(|| AppError::not_found("upload not found"))
}

impl AppState {
    fn next_upload_expiry(&self) -> i64 {
        let secs = i64::try_from(self.settings.upload_expiry.as_secs()).unwrap_or(i64::MAX / 2);
        store::now().saturating_add(secs)
    }
}

fn tus_headers(headers: &mut HeaderMap) {
    headers.insert(TUS_RESUMABLE, HeaderValue::from_static(TUS_VERSION));
}

fn require_tus(headers: &HeaderMap) -> AppResult<()> {
    match header_str(headers, &TUS_RESUMABLE)? {
        Some(TUS_VERSION) => Ok(()),
        Some(other) => Err(AppError::new(
            ErrorCode::PreconditionFailed,
            format!("unsupported tus version {other}; this server speaks {TUS_VERSION}"),
        )),
        None => Err(AppError::new(
            ErrorCode::PreconditionFailed,
            format!("missing Tus-Resumable: {TUS_VERSION}"),
        )),
    }
}

fn header_str<'a>(headers: &'a HeaderMap, name: &HeaderName) -> AppResult<Option<&'a str>> {
    headers
        .get(name)
        .map(|v| {
            v.to_str()
                .map_err(|_| AppError::bad_request(format!("invalid {name} header")))
        })
        .transpose()
}

fn header_u64(headers: &HeaderMap, name: &HeaderName) -> AppResult<Option<u64>> {
    header_str(headers, name)?
        .map(|v| {
            v.trim().parse::<u64>().map_err(|_| {
                AppError::bad_request(format!("{name} must be a non-negative integer"))
            })
        })
        .transpose()
}

/// Parse `Upload-Metadata`: `key base64value,key2,key3 base64value`.
pub fn parse_metadata(raw: &str) -> AppResult<Vec<(String, Option<String>)>> {
    let invalid = || AppError::bad_request("malformed Upload-Metadata");
    raw.split(',')
        .map(str::trim)
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let mut parts = pair.splitn(2, ' ');
            let key = parts.next().filter(|k| !k.is_empty()).ok_or_else(invalid)?;
            let value = parts
                .next()
                .map(|v| {
                    STANDARD
                        .decode(v.trim())
                        .ok()
                        .and_then(|bytes| String::from_utf8(bytes).ok())
                        .ok_or_else(invalid)
                })
                .transpose()?;
            Ok((key.to_owned(), value))
        })
        .collect()
}

fn metadata_value(metadata: &[(String, Option<String>)], key: &str) -> Option<String> {
    metadata
        .iter()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| v.clone())
}

/// An HTTP date (`Sun, 06 Nov 1994 08:49:37 GMT`) for a unix timestamp.
fn http_date(unix: i64) -> AppResult<HeaderValue> {
    let format = time::format_description::parse_borrowed::<1>(
        "[weekday repr:short], [day] [month repr:short] [year] [hour]:[minute]:[second] GMT",
    )
    .map_err(AppError::internal)?;
    let formatted = OffsetDateTime::from_unix_timestamp(unix)
        .map_err(AppError::internal)?
        .format(&format)
        .map_err(AppError::internal)?;
    HeaderValue::from_str(&formatted).map_err(AppError::internal)
}
