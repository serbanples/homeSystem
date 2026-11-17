//! Trash: deleting moves an entry to `<storage>/trash/<id>` with a database
//! record; it can be restored or purged, and is purged automatically after
//! `trash_retention_days`. Each space has its own trash; managing the shared
//! space's trash needs write access to it.

use axum::{extract::State, http::StatusCode};
use hs_api_types::v1::{
    ApiError, Entry, EntryKind, Page, PageQuery, RestoreRequest, Space, TrashItem,
};
use hs_core::{
    auth::{AuthUser, Claims},
    events::drive::{EntryDeleted, EntryRestored},
    http::{ApiJson, ApiPath, ApiQuery},
    AppError, AppResult,
};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    api::{file_created, open_space, owner},
    paths::DrivePath,
    store::{self, TrashRecord},
    AppState,
};

const TAG: &str = "trash";

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_trash, empty_trash))
        .routes(routes!(restore))
        .routes(routes!(purge_item))
}

/// Move `path` to the trash (the `DELETE .../entry` default).
pub async fn trash_entry(
    state: &AppState,
    claims: &Claims,
    space: Space,
    path: &DrivePath,
) -> AppResult<()> {
    let root = open_space(state, claims, space, true).await?;
    let (_, meta) = root.existing(path).await?;
    let record = TrashRecord {
        id: Uuid::now_v7(),
        space,
        owner: owner(space, claims),
        original_path: path.to_string(),
        kind: if meta.is_dir() {
            EntryKind::Folder
        } else {
            EntryKind::File
        },
        size: if meta.is_dir() { 0 } else { meta.len() },
        deleted_at: store::now(),
    };
    // Record first: a crash after this leaves a record without bytes (restore
    // reports it gone), never bytes nobody knows about.
    store::add_trash(&state.db, &record, claims.sub).await?;
    if let Err(e) = root
        .move_out(path, &state.storage.trash_path(record.id))
        .await
    {
        store::remove_trash(&state.db, record.id).await?;
        return Err(e);
    }
    tracing::info!(user = %claims.sub, ?space, %path, trash = %record.id, "moved to trash");
    publish_deleted(state, claims, space, path).await;
    Ok(())
}

pub async fn publish_deleted(state: &AppState, claims: &Claims, space: Space, path: &DrivePath) {
    state
        .events
        .publish_or_log(EntryDeleted {
            space,
            owner: owner(space, claims),
            path: path.to_string(),
            actor: claims.sub,
        })
        .await;
}

/// Items in the trash, most recently deleted first.
#[utoipa::path(get, path = "/drive/{space}/trash", tag = TAG,
    security(("bearer" = [])),
    params(("space" = Space, Path), PageQuery),
    responses((status = 200, body = Page<TrashItem>), (status = 403, body = ApiError)))]
async fn list_trash(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(space): ApiPath<Space>,
    ApiQuery(page): ApiQuery<PageQuery>,
) -> AppResult<ApiJson<Page<TrashItem>>> {
    open_space(&state, &claims, space, true).await?;
    let before = page
        .cursor
        .as_deref()
        .map(|c| Uuid::try_parse(c).map_err(|_| AppError::bad_request("invalid cursor")))
        .transpose()?;
    let limit = page.effective_limit();
    let mut records =
        store::list_trash(&state.db, space, owner(space, &claims), before, limit + 1).await?;
    let next_cursor = (records.len() > limit as usize).then(|| {
        records.truncate(limit as usize);
        records.last().map(|r| r.id.to_string())
    });
    Ok(ApiJson(Page {
        items: records.iter().map(|r| state.trash_item(r)).collect(),
        next_cursor: next_cursor.flatten(),
    }))
}

/// Put an item back, at its original path or at `path`. Missing parent folders
/// are recreated.
#[utoipa::path(post, path = "/drive/{space}/trash/{id}/restore", tag = TAG,
    security(("bearer" = [])),
    params(("space" = Space, Path), ("id" = Uuid, Path)),
    request_body = RestoreRequest,
    responses(
        (status = 200, body = Entry),
        (status = 404, body = ApiError),
        (status = 409, description = "Something already exists at the destination", body = ApiError),
    ))]
async fn restore(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath((space, id)): ApiPath<(Space, Uuid)>,
    ApiJson(req): ApiJson<RestoreRequest>,
) -> AppResult<ApiJson<Entry>> {
    let root = open_space(&state, &claims, space, true).await?;
    let record = store::get_trash(&state.db, space, owner(space, &claims), id)
        .await?
        .ok_or_else(|| AppError::not_found("not in the trash"))?;
    let dest = DrivePath::parse(req.path.as_deref().unwrap_or(&record.original_path))?;

    // Claim the record so a concurrent restore or purge can't use it too.
    if !store::remove_trash(&state.db, id).await? {
        return Err(AppError::not_found("not in the trash"));
    }
    let src = state.storage.trash_path(id);
    if tokio::fs::symlink_metadata(&src).await.is_err() {
        return Err(AppError::not_found("the trashed item's data is missing"));
    }
    let entry = match root.move_in(&src, &dest).await {
        Ok(entry) => entry,
        Err(e) => {
            store::add_trash(&state.db, &record, claims.sub).await?;
            return Err(e);
        }
    };
    tracing::info!(user = %claims.sub, ?space, path = %dest, trash = %id, "restored");
    state
        .events
        .publish_or_log(EntryRestored {
            space,
            owner: owner(space, &claims),
            path: entry.path.clone(),
            folder: entry.kind == EntryKind::Folder,
            actor: claims.sub,
        })
        .await;
    if entry.kind == EntryKind::File {
        state
            .events
            .publish_or_log(file_created(space, &claims, &entry))
            .await;
    }
    Ok(ApiJson(entry))
}

/// Delete one item from the trash for good.
#[utoipa::path(delete, path = "/drive/{space}/trash/{id}", tag = TAG,
    security(("bearer" = [])),
    params(("space" = Space, Path), ("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = ApiError)))]
async fn purge_item(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath((space, id)): ApiPath<(Space, Uuid)>,
) -> AppResult<StatusCode> {
    open_space(&state, &claims, space, true).await?;
    store::get_trash(&state.db, space, owner(space, &claims), id)
        .await?
        .ok_or_else(|| AppError::not_found("not in the trash"))?;
    purge(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Delete everything in the trash for good.
#[utoipa::path(delete, path = "/drive/{space}/trash", tag = TAG,
    security(("bearer" = [])),
    params(("space" = Space, Path)),
    responses((status = 204), (status = 403, body = ApiError)))]
async fn empty_trash(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(space): ApiPath<Space>,
) -> AppResult<StatusCode> {
    open_space(&state, &claims, space, true).await?;
    for id in store::trash_ids(&state.db, space, owner(space, &claims)).await? {
        purge(&state, id).await?;
    }
    tracing::info!(user = %claims.sub, ?space, "emptied trash");
    Ok(StatusCode::NO_CONTENT)
}

/// Remove an item's record and bytes.
pub async fn purge(state: &AppState, id: Uuid) -> anyhow::Result<()> {
    if store::remove_trash(&state.db, id).await? {
        state.storage.purge_trashed(id).await?;
    }
    Ok(())
}

impl AppState {
    fn trash_item(&self, record: &TrashRecord) -> TrashItem {
        let retention =
            i64::try_from(self.settings.trash_retention.as_secs()).unwrap_or(i64::MAX / 2);
        TrashItem {
            id: record.id,
            name: record
                .original_path
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned(),
            original_path: record.original_path.clone(),
            kind: record.kind,
            size: record.size,
            deleted_at: store::ts(record.deleted_at),
            purge_at: store::ts(record.deleted_at.saturating_add(retention)),
        }
    }
}
