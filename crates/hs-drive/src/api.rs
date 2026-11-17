//! HTTP handlers. Paths are relative to `/api/v1`.

use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use hs_api_types::v1::{
    ApiError, CreateFolderRequest, DeleteQuery, Entry, ListQuery, MoveRequest, Page, PageQuery,
    PathQuery, Role, Space, UploadQuery,
};
use hs_core::{
    auth::{AuthUser, Claims},
    events::drive::{EntryMoved, FileCreated},
    http::{ApiJson, ApiPath, ApiQuery},
    AppError, AppResult,
};
use tower::ServiceExt;
use tower_http::services::ServeFile;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    paths::DrivePath,
    storage::{after_cursor, cursor_for, SpaceRoot},
    store, AppState,
};

const TAG: &str = "drive";

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_entries))
        .routes(routes!(get_entry, delete_entry))
        .routes(routes!(create_folder))
        .routes(routes!(move_entry))
        .routes(routes!(download, upload))
        .merge(crate::uploads::routes())
        .merge(crate::trash::routes())
        .merge(crate::shares::routes())
        .merge(crate::thumbs::routes())
}

/// Resolve the space for this request, enforcing write access.
pub(crate) async fn open_space(
    state: &AppState,
    claims: &Claims,
    space: Space,
    write: bool,
) -> AppResult<SpaceRoot> {
    if write && space == Space::Shared && claims.role == Role::Child {
        return Err(AppError::forbidden("the shared space is read-only for you"));
    }
    state.storage.space(space, claims.sub).await
}

/// The user whose home space this is; `None` for the shared space.
pub(crate) fn owner(space: Space, claims: &Claims) -> Option<uuid::Uuid> {
    (space == Space::Home).then_some(claims.sub)
}

pub(crate) fn file_created(space: Space, claims: &Claims, entry: &Entry) -> FileCreated {
    FileCreated {
        space,
        owner: owner(space, claims),
        path: entry.path.clone(),
        size: entry.size,
        mime_type: entry
            .mime_type
            .clone()
            .unwrap_or_else(|| "application/octet-stream".to_owned()),
        actor: claims.sub,
    }
}

/// List a folder: folders first, then files, by name.
#[utoipa::path(get, path = "/drive/{space}/entries", tag = TAG,
    security(("bearer" = [])),
    params(("space" = Space, Path), ListQuery),
    responses((status = 200, body = Page<Entry>), (status = 404, body = ApiError)))]
async fn list_entries(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(space): ApiPath<Space>,
    ApiQuery(query): ApiQuery<ListQuery>,
) -> AppResult<ApiJson<Page<Entry>>> {
    let path = DrivePath::parse(&query.path)?;
    let root = open_space(&state, &claims, space, false).await?;
    let entries = root.list(&path).await?;
    Ok(ApiJson(page_of(entries, &query)))
}

/// One page of a folder listing, per the query's cursor and limit.
pub(crate) fn page_of(mut entries: Vec<Entry>, query: &ListQuery) -> Page<Entry> {
    if let Some(cursor) = &query.cursor {
        entries = after_cursor(entries, cursor);
    }
    let limit = PageQuery {
        cursor: None,
        limit: query.limit,
    }
    .effective_limit() as usize;
    let next_cursor = (entries.len() > limit).then(|| cursor_for(&entries[limit - 1]));
    entries.truncate(limit);
    Page {
        items: entries,
        next_cursor,
    }
}

/// Stream a file with `Range` and conditional-request support, named `name`.
pub(crate) async fn serve_file(
    file: &std::path::Path,
    name: Option<&str>,
    request: Request,
) -> AppResult<Response> {
    let mut response = ServeFile::new(file)
        .oneshot(request)
        .await
        .map_err(AppError::internal)?
        .into_response();
    if let Some(name) = name {
        if let Ok(value) = HeaderValue::from_str(&content_disposition(name)) {
            response
                .headers_mut()
                .insert(header::CONTENT_DISPOSITION, value);
        }
    }
    Ok(response)
}

/// Details of a file or folder.
#[utoipa::path(get, path = "/drive/{space}/entry", tag = TAG,
    security(("bearer" = [])),
    params(("space" = Space, Path), PathQuery),
    responses((status = 200, body = Entry), (status = 404, body = ApiError)))]
async fn get_entry(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(space): ApiPath<Space>,
    ApiQuery(query): ApiQuery<PathQuery>,
) -> AppResult<ApiJson<Entry>> {
    let path = DrivePath::parse(&query.path)?;
    let root = open_space(&state, &claims, space, false).await?;
    root.entry(&path).await.map(ApiJson)
}

/// Delete a file, or a folder with everything in it: moves it to the space's
/// trash, or deletes it for good with `permanent=true`.
#[utoipa::path(delete, path = "/drive/{space}/entry", tag = TAG,
    security(("bearer" = [])),
    params(("space" = Space, Path), DeleteQuery),
    responses((status = 204), (status = 403, body = ApiError), (status = 404, body = ApiError)))]
async fn delete_entry(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(space): ApiPath<Space>,
    ApiQuery(query): ApiQuery<DeleteQuery>,
) -> AppResult<StatusCode> {
    let path = DrivePath::parse(&query.path)?;
    if !query.permanent {
        crate::trash::trash_entry(&state, &claims, space, &path).await?;
        return Ok(StatusCode::NO_CONTENT);
    }
    let root = open_space(&state, &claims, space, true).await?;
    root.delete(&path).await?;
    tracing::info!(user = %claims.sub, ?space, %path, "deleted permanently");
    crate::trash::publish_deleted(&state, &claims, space, &path).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Create a folder (its parent must exist).
#[utoipa::path(post, path = "/drive/{space}/folders", tag = TAG,
    security(("bearer" = [])),
    params(("space" = Space, Path)),
    request_body = CreateFolderRequest,
    responses((status = 201, body = Entry), (status = 409, body = ApiError)))]
async fn create_folder(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(space): ApiPath<Space>,
    ApiJson(req): ApiJson<CreateFolderRequest>,
) -> AppResult<(StatusCode, ApiJson<Entry>)> {
    let path = DrivePath::parse(&req.path)?;
    let root = open_space(&state, &claims, space, true).await?;
    let entry = root.create_folder(&path).await?;
    Ok((StatusCode::CREATED, ApiJson(entry)))
}

/// Move or rename within a space.
#[utoipa::path(post, path = "/drive/{space}/move", tag = TAG,
    security(("bearer" = [])),
    params(("space" = Space, Path)),
    request_body = MoveRequest,
    responses((status = 200, body = Entry), (status = 404, body = ApiError), (status = 409, body = ApiError)))]
async fn move_entry(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(space): ApiPath<Space>,
    ApiJson(req): ApiJson<MoveRequest>,
) -> AppResult<ApiJson<Entry>> {
    let from = DrivePath::parse(&req.from)?;
    let to = DrivePath::parse(&req.to)?;
    let root = open_space(&state, &claims, space, true).await?;
    let entry = root.move_entry(&from, &to, req.overwrite).await?;
    store::move_shares(
        &state.db,
        space,
        owner(space, &claims),
        &from.to_string(),
        &entry.path,
    )
    .await?;
    state
        .events
        .publish_or_log(EntryMoved {
            space,
            owner: owner(space, &claims),
            from: from.to_string(),
            to: entry.path.clone(),
            actor: claims.sub,
        })
        .await;
    Ok(ApiJson(entry))
}

/// Download a file. Supports `Range` (seeking, resuming) and conditional requests.
#[utoipa::path(get, path = "/drive/{space}/content", tag = TAG,
    security(("bearer" = [])),
    params(("space" = Space, Path), PathQuery),
    responses(
        (status = 200, description = "File bytes", content_type = "application/octet-stream"),
        (status = 206, description = "Requested byte range"),
        (status = 404, body = ApiError),
    ))]
async fn download(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(space): ApiPath<Space>,
    ApiQuery(query): ApiQuery<PathQuery>,
    request: Request,
) -> AppResult<Response> {
    let path = DrivePath::parse(&query.path)?;
    let root = open_space(&state, &claims, space, false).await?;
    let file = root.file(&path).await?;
    serve_file(&file, path.name(), request).await
}

/// Upload a file as the raw request body (best for small files; large files use
/// resumable uploads at `/drive/{space}/uploads`). Returns 201 when created,
/// 200 when replaced.
#[utoipa::path(put, path = "/drive/{space}/content", tag = TAG,
    security(("bearer" = [])),
    params(("space" = Space, Path), UploadQuery),
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses(
        (status = 201, body = Entry),
        (status = 200, description = "Replaced an existing file", body = Entry),
        (status = 409, body = ApiError),
    ))]
async fn upload(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(space): ApiPath<Space>,
    ApiQuery(query): ApiQuery<UploadQuery>,
    body: Body,
) -> AppResult<(StatusCode, ApiJson<Entry>)> {
    let path = DrivePath::parse(&query.path)?;
    let root = open_space(&state, &claims, space, true).await?;
    let (entry, created) = state
        .storage
        .write_file(&root, &path, query.overwrite, body)
        .await?;
    tracing::info!(user = %claims.sub, ?space, %path, size = entry.size, "uploaded");
    state
        .events
        .publish_or_log(file_created(space, &claims, &entry))
        .await;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, ApiJson(entry)))
}

/// `inline; filename*=UTF-8''<percent-encoded>` (RFC 6266 / 5987).
fn content_disposition(name: &str) -> String {
    let mut encoded = String::with_capacity(name.len());
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&byte) {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    format!("inline; filename*=UTF-8''{encoded}")
}
