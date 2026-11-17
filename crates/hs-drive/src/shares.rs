//! Share links: read-only public access to one file or folder via an
//! unguessable token (128 random bits).
//!
//! - Owners create, list and revoke links (`/drive/{space}/shares`,
//!   `/drive/shares`). Children can't create links.
//! - Anyone with the token reads through `/drive/public/{token}/...` without an
//!   account: details, folder listings, downloads (with `Range`), thumbnails.
//!   Paths there are relative to the shared item, and can't leave it.
//! - Expired or revoked links, and links whose item was deleted, answer 404.
//!   Links follow their item when it's renamed or moved.

use axum::{
    extract::{Request, State},
    http::{header, HeaderName, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use hs_api_types::v1::{
    ApiError, CreateShareRequest, Entry, EntryKind, ListQuery, Page, PageQuery, Role, ShareLink,
    SharedItem, SharedPathQuery, Space,
};
use hs_core::{
    auth::AuthUser,
    http::{ApiJson, ApiPath, ApiQuery},
    AppError, AppResult,
};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::{open_space, owner, page_of, serve_file},
    paths::DrivePath,
    storage::SpaceRoot,
    store::{self, ShareRecord},
    AppState,
};

const TAG: &str = "shares";
const PUBLIC_TAG: &str = "public";
const MAX_EXPIRY_HOURS: u32 = 24 * 366;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(create_share))
        .routes(routes!(list_shares))
        .routes(routes!(revoke_share))
        .routes(routes!(shared_item))
        .routes(routes!(shared_entries))
        .routes(routes!(shared_content))
}

/// Share a file or folder through a public link.
#[utoipa::path(post, path = "/drive/{space}/shares", tag = TAG,
    security(("bearer" = [])),
    params(("space" = Space, Path)),
    request_body = CreateShareRequest,
    responses(
        (status = 201, body = ShareLink),
        (status = 400, body = ApiError),
        (status = 403, description = "Children can't create links", body = ApiError),
        (status = 404, body = ApiError),
    ))]
async fn create_share(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(space): ApiPath<Space>,
    ApiJson(req): ApiJson<CreateShareRequest>,
) -> AppResult<(StatusCode, ApiJson<ShareLink>)> {
    if claims.role == Role::Child {
        return Err(AppError::forbidden("you can't create share links"));
    }
    let path = DrivePath::parse(&req.path)?;
    if path.is_root() {
        return Err(AppError::bad_request(
            "share a folder inside the space, not its root",
        ));
    }
    let expires_at = match req.expires_in_hours {
        Some(h) if (1..=MAX_EXPIRY_HOURS).contains(&h) => {
            Some(store::now() + i64::from(h) * 60 * 60)
        }
        Some(_) => {
            return Err(
                AppError::bad_request("expiresInHours must be between 1 and 8784")
                    .with_field("expiresInHours", "out of range"),
            )
        }
        None => None,
    };
    let root = open_space(&state, &claims, space, false).await?;
    let (_, meta) = root.existing(&path).await?;

    let mut secret = [0u8; 16];
    rand::fill(&mut secret);
    let record = ShareRecord {
        id: Uuid::now_v7(),
        token: URL_SAFE_NO_PAD.encode(secret),
        created_by: claims.sub,
        space,
        owner: owner(space, &claims),
        path: path.to_string(),
        kind: if meta.is_dir() {
            EntryKind::Folder
        } else {
            EntryKind::File
        },
        created_at: store::now(),
        expires_at,
    };
    store::create_share(&state.db, &record).await?;
    tracing::info!(user = %claims.sub, ?space, %path, share = %record.id, "share link created");
    Ok((StatusCode::CREATED, ApiJson(to_link(&record))))
}

/// Links you created (including expired ones), newest first.
#[utoipa::path(get, path = "/drive/shares", tag = TAG,
    security(("bearer" = [])),
    params(PageQuery),
    responses((status = 200, body = Page<ShareLink>)))]
async fn list_shares(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiQuery(page): ApiQuery<PageQuery>,
) -> AppResult<ApiJson<Page<ShareLink>>> {
    let before = page
        .cursor
        .as_deref()
        .map(|c| Uuid::try_parse(c).map_err(|_| AppError::bad_request("invalid cursor")))
        .transpose()?;
    let limit = page.effective_limit();
    let mut records = store::list_shares(&state.db, claims.sub, before, limit + 1).await?;
    let more = records.len() > limit as usize;
    records.truncate(limit as usize);
    Ok(ApiJson(Page {
        next_cursor: more
            .then(|| records.last().map(|r| r.id.to_string()))
            .flatten(),
        items: records.iter().map(to_link).collect(),
    }))
}

/// Revoke one of your links; it stops working immediately.
#[utoipa::path(delete, path = "/drive/shares/{id}", tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = ApiError)))]
async fn revoke_share(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(id): ApiPath<Uuid>,
) -> AppResult<StatusCode> {
    if store::delete_share(&state.db, claims.sub, id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::not_found("no such link"))
    }
}

/// What a link points at. No account needed.
#[utoipa::path(get, path = "/drive/public/{token}", tag = PUBLIC_TAG,
    params(("token" = String, Path)),
    responses((status = 200, body = SharedItem), (status = 404, description = "Unknown, expired or revoked link", body = ApiError)))]
async fn shared_item(
    State(state): State<AppState>,
    ApiPath(token): ApiPath<String>,
) -> AppResult<Response> {
    let target = resolve(&state, &token, "/").await?;
    let entry = target.root.entry(&target.path).await?;
    Ok(public(ApiJson(SharedItem {
        name: entry.name,
        kind: entry.kind,
        size: entry.size,
        mime_type: entry.mime_type,
        expires_at: target.share.expires_at.map(store::ts),
    })))
}

/// List a folder inside a shared folder (paths are relative to the share).
#[utoipa::path(get, path = "/drive/public/{token}/entries", tag = PUBLIC_TAG,
    params(("token" = String, Path), ListQuery),
    responses((status = 200, body = Page<Entry>), (status = 404, body = ApiError)))]
async fn shared_entries(
    State(state): State<AppState>,
    ApiPath(token): ApiPath<String>,
    ApiQuery(query): ApiQuery<ListQuery>,
) -> AppResult<Response> {
    let target = resolve(&state, &token, &query.path).await?;
    let base = DrivePath::parse(&target.share.path)?;
    let mut entries = target.root.list(&target.path).await?;
    for entry in &mut entries {
        let absolute = DrivePath::parse(&entry.path)?;
        entry.path = absolute
            .strip_prefix(&base)
            .map(|p| p.to_string())
            .unwrap_or_default();
    }
    Ok(public(ApiJson(page_of(entries, &query))))
}

/// Download the shared file, or a file inside the shared folder. Supports `Range`.
#[utoipa::path(get, path = "/drive/public/{token}/content", tag = PUBLIC_TAG,
    params(("token" = String, Path), SharedPathQuery),
    responses(
        (status = 200, description = "File bytes", content_type = "application/octet-stream"),
        (status = 206, description = "Requested byte range"),
        (status = 404, body = ApiError),
    ))]
async fn shared_content(
    State(state): State<AppState>,
    ApiPath(token): ApiPath<String>,
    ApiQuery(query): ApiQuery<SharedPathQuery>,
    request: Request,
) -> AppResult<Response> {
    let target = resolve(&state, &token, &query.path).await?;
    let file = target.root.file(&target.path).await?;
    let response = serve_file(&file, target.path.name(), request).await?;
    Ok(public(response))
}

/// A link resolved to a location on disk.
pub struct SharedTarget {
    pub share: ShareRecord,
    pub root: SpaceRoot,
    /// Absolute path within the space.
    pub path: DrivePath,
}

/// Resolve `token` and a path relative to the shared item. 404 for anything
/// unknown, expired, or no longer the same kind of entry.
pub async fn resolve(state: &AppState, token: &str, relative: &str) -> AppResult<SharedTarget> {
    let gone = || AppError::not_found("this link doesn't exist or has expired");
    // Tokens are 22 base64url chars; skip the database for junk.
    if token.len() != 22
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(gone());
    }
    let share = store::get_live_share(&state.db, token)
        .await?
        .ok_or_else(gone)?;
    let relative = DrivePath::parse(relative)?;
    if share.kind == EntryKind::File && !relative.is_root() {
        return Err(gone());
    }
    let base = DrivePath::parse(&share.path)?;
    let root = state
        .storage
        .space(share.space, share.owner.unwrap_or(share.created_by))
        .await?;
    let (_, meta) = root.existing(&base).await.map_err(|_| gone())?;
    if meta.is_dir() != (share.kind == EntryKind::Folder) {
        return Err(gone());
    }
    Ok(SharedTarget {
        path: base.append(&relative),
        share,
        root,
    })
}

fn to_link(record: &ShareRecord) -> ShareLink {
    ShareLink {
        id: record.id,
        url: format!("/s/{}", record.token),
        token: record.token.clone(),
        space: record.space,
        path: record.path.clone(),
        kind: record.kind,
        created_at: store::ts(record.created_at),
        expires_at: record.expires_at.map(store::ts),
    }
}

/// Headers for responses to link holders: keep the token out of referrers and
/// search engines.
pub fn public(response: impl IntoResponse) -> Response {
    let mut response = response.into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        HeaderName::from_static("x-robots-tag"),
        HeaderValue::from_static("noindex, nofollow"),
    );
    response
}
