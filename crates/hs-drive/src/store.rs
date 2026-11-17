//! All SQL for the drive's bookkeeping (the files themselves live on disk).

use hs_api_types::v1::{EntryKind, Space};
use hs_core::db::Pool;
use sqlx::Row;
use time::OffsetDateTime;
use uuid::Uuid;

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!();

pub fn now() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

pub fn ts(secs: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(secs).unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

pub fn space_str(space: Space) -> &'static str {
    match space {
        Space::Home => "home",
        Space::Shared => "shared",
    }
}

pub fn parse_space(raw: &str) -> Result<Space, sqlx::Error> {
    match raw {
        "home" => Ok(Space::Home),
        "shared" => Ok(Space::Shared),
        other => Err(sqlx::Error::Decode(
            format!("unknown space `{other}`").into(),
        )),
    }
}

fn to_i64(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

fn to_u64(n: i64) -> u64 {
    u64::try_from(n).unwrap_or(0)
}

// --- uploads ----------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Upload {
    pub id: Uuid,
    pub user_id: Uuid,
    pub space: Space,
    pub path: String,
    pub overwrite: bool,
    pub length: u64,
    pub committed: u64,
    pub expires_at: i64,
}

pub struct NewUpload<'a> {
    pub user_id: Uuid,
    pub space: Space,
    pub path: &'a str,
    pub overwrite: bool,
    pub length: u64,
    pub expires_at: i64,
}

pub async fn create_upload(db: &Pool, new: NewUpload<'_>) -> Result<Upload, sqlx::Error> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO uploads (id, user_id, space, path, overwrite, length, created_at, expires_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(new.user_id)
    .bind(space_str(new.space))
    .bind(new.path)
    .bind(new.overwrite)
    .bind(to_i64(new.length))
    .bind(now())
    .bind(new.expires_at)
    .execute(db)
    .await?;
    Ok(Upload {
        id,
        user_id: new.user_id,
        space: new.space,
        path: new.path.to_owned(),
        overwrite: new.overwrite,
        length: new.length,
        committed: 0,
        expires_at: new.expires_at,
    })
}

/// A live (unexpired) upload.
pub async fn get_upload(db: &Pool, id: Uuid) -> Result<Option<Upload>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, user_id, space, path, overwrite, length, committed, expires_at
         FROM uploads WHERE id = ? AND expires_at > ?",
    )
    .bind(id)
    .bind(now())
    .fetch_optional(db)
    .await?;
    row.map(|row| {
        Ok(Upload {
            id: row.try_get("id")?,
            user_id: row.try_get("user_id")?,
            space: parse_space(row.try_get("space")?)?,
            path: row.try_get("path")?,
            overwrite: row.try_get("overwrite")?,
            length: to_u64(row.try_get("length")?),
            committed: to_u64(row.try_get("committed")?),
            expires_at: row.try_get("expires_at")?,
        })
    })
    .transpose()
}

/// Record durably written bytes and push the expiry out.
pub async fn commit_upload(
    db: &Pool,
    id: Uuid,
    committed: u64,
    expires_at: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE uploads SET committed = ?, expires_at = ? WHERE id = ?")
        .bind(to_i64(committed))
        .bind(expires_at)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn delete_upload(db: &Pool, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM uploads WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Remove expired uploads; returns their ids so the files can be deleted.
pub async fn take_expired_uploads(db: &Pool) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar("DELETE FROM uploads WHERE expires_at <= ? RETURNING id")
        .bind(now())
        .fetch_all(db)
        .await
}

/// Ids of all uploads (live or not yet swept), to find orphaned files.
pub async fn all_upload_ids(db: &Pool) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM uploads")
        .fetch_all(db)
        .await
}

fn kind_str(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::File => "file",
        EntryKind::Folder => "folder",
    }
}

fn parse_kind(raw: &str) -> Result<EntryKind, sqlx::Error> {
    match raw {
        "file" => Ok(EntryKind::File),
        "folder" => Ok(EntryKind::Folder),
        other => Err(sqlx::Error::Decode(
            format!("unknown kind `{other}`").into(),
        )),
    }
}

// --- trash ------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct TrashRecord {
    pub id: Uuid,
    pub space: Space,
    pub owner: Option<Uuid>,
    pub original_path: String,
    pub kind: EntryKind,
    pub size: u64,
    pub deleted_at: i64,
}

macro_rules! trash_columns {
    () => {
        "id, space, owner, original_path, kind, size, deleted_at"
    };
}

fn trash_from_row(row: &sqlx::sqlite::SqliteRow) -> Result<TrashRecord, sqlx::Error> {
    Ok(TrashRecord {
        id: row.try_get("id")?,
        space: parse_space(row.try_get("space")?)?,
        owner: row.try_get("owner")?,
        original_path: row.try_get("original_path")?,
        kind: parse_kind(row.try_get("kind")?)?,
        size: to_u64(row.try_get("size")?),
        deleted_at: row.try_get("deleted_at")?,
    })
}

pub async fn add_trash(db: &Pool, item: &TrashRecord, deleted_by: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO trash (id, space, owner, original_path, kind, size, deleted_by, deleted_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(item.id)
    .bind(space_str(item.space))
    .bind(item.owner)
    .bind(&item.original_path)
    .bind(kind_str(item.kind))
    .bind(to_i64(item.size))
    .bind(deleted_by)
    .bind(item.deleted_at)
    .execute(db)
    .await?;
    Ok(())
}

/// A space's trash, newest first, after the `before` cursor (an item id).
pub async fn list_trash(
    db: &Pool,
    space: Space,
    owner: Option<Uuid>,
    before: Option<Uuid>,
    limit: u32,
) -> Result<Vec<TrashRecord>, sqlx::Error> {
    let rows = sqlx::query(concat!(
        "SELECT ",
        trash_columns!(),
        " FROM trash WHERE space = ? AND owner IS ? AND (? IS NULL OR id < ?)
          ORDER BY id DESC LIMIT ?"
    ))
    .bind(space_str(space))
    .bind(owner)
    .bind(before)
    .bind(before)
    .bind(i64::from(limit))
    .fetch_all(db)
    .await?;
    rows.iter().map(trash_from_row).collect()
}

pub async fn get_trash(
    db: &Pool,
    space: Space,
    owner: Option<Uuid>,
    id: Uuid,
) -> Result<Option<TrashRecord>, sqlx::Error> {
    sqlx::query(concat!(
        "SELECT ",
        trash_columns!(),
        " FROM trash WHERE id = ? AND space = ? AND owner IS ?"
    ))
    .bind(id)
    .bind(space_str(space))
    .bind(owner)
    .fetch_optional(db)
    .await?
    .map(|row| trash_from_row(&row))
    .transpose()
}

/// Remove a trash record; false if it was already gone (lost a race).
pub async fn remove_trash(db: &Pool, id: Uuid) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query("DELETE FROM trash WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?
        .rows_affected()
        == 1)
}

/// Ids of every item in a space's trash.
pub async fn trash_ids(
    db: &Pool,
    space: Space,
    owner: Option<Uuid>,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM trash WHERE space = ? AND owner IS ?")
        .bind(space_str(space))
        .bind(owner)
        .fetch_all(db)
        .await
}

/// Ids of items deleted before `cutoff` (unix seconds).
pub async fn trash_older_than(db: &Pool, cutoff: i64) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM trash WHERE deleted_at < ?")
        .bind(cutoff)
        .fetch_all(db)
        .await
}

pub async fn trash_exists(db: &Pool, id: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM trash WHERE id = ?)")
        .bind(id)
        .fetch_one(db)
        .await
}

pub async fn all_trash_ids(db: &Pool) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM trash")
        .fetch_all(db)
        .await
}

// --- shares -----------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ShareRecord {
    pub id: Uuid,
    pub token: String,
    pub created_by: Uuid,
    pub space: Space,
    pub owner: Option<Uuid>,
    pub path: String,
    pub kind: EntryKind,
    pub created_at: i64,
    pub expires_at: Option<i64>,
}

macro_rules! share_columns {
    () => {
        "id, token, created_by, space, owner, path, kind, created_at, expires_at"
    };
}

fn share_from_row(row: &sqlx::sqlite::SqliteRow) -> Result<ShareRecord, sqlx::Error> {
    Ok(ShareRecord {
        id: row.try_get("id")?,
        token: row.try_get("token")?,
        created_by: row.try_get("created_by")?,
        space: parse_space(row.try_get("space")?)?,
        owner: row.try_get("owner")?,
        path: row.try_get("path")?,
        kind: parse_kind(row.try_get("kind")?)?,
        created_at: row.try_get("created_at")?,
        expires_at: row.try_get("expires_at")?,
    })
}

pub async fn create_share(db: &Pool, share: &ShareRecord) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO shares (id, token, created_by, space, owner, path, kind, created_at, expires_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(share.id)
    .bind(&share.token)
    .bind(share.created_by)
    .bind(space_str(share.space))
    .bind(share.owner)
    .bind(&share.path)
    .bind(kind_str(share.kind))
    .bind(share.created_at)
    .bind(share.expires_at)
    .execute(db)
    .await?;
    Ok(())
}

/// A share by token, if it hasn't expired.
pub async fn get_live_share(db: &Pool, token: &str) -> Result<Option<ShareRecord>, sqlx::Error> {
    sqlx::query(concat!(
        "SELECT ",
        share_columns!(),
        " FROM shares WHERE token = ? AND (expires_at IS NULL OR expires_at > ?)"
    ))
    .bind(token)
    .bind(now())
    .fetch_optional(db)
    .await?
    .map(|row| share_from_row(&row))
    .transpose()
}

/// Links created by `user`, newest first, after the `before` cursor.
pub async fn list_shares(
    db: &Pool,
    user: Uuid,
    before: Option<Uuid>,
    limit: u32,
) -> Result<Vec<ShareRecord>, sqlx::Error> {
    let rows = sqlx::query(concat!(
        "SELECT ",
        share_columns!(),
        " FROM shares WHERE created_by = ? AND (? IS NULL OR id < ?) ORDER BY id DESC LIMIT ?"
    ))
    .bind(user)
    .bind(before)
    .bind(before)
    .bind(i64::from(limit))
    .fetch_all(db)
    .await?;
    rows.iter().map(share_from_row).collect()
}

/// Delete one of `user`'s links; false if there is no such link.
pub async fn delete_share(db: &Pool, user: Uuid, id: Uuid) -> Result<bool, sqlx::Error> {
    Ok(
        sqlx::query("DELETE FROM shares WHERE id = ? AND created_by = ?")
            .bind(id)
            .bind(user)
            .execute(db)
            .await?
            .rows_affected()
            == 1,
    )
}

/// Point links at `from` (or inside it) to `to` after a move.
pub async fn move_shares(
    db: &Pool,
    space: Space,
    owner: Option<Uuid>,
    from: &str,
    to: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE shares SET path = ? || substr(path, length(?) + 1)
         WHERE space = ? AND owner IS ? AND (path = ? OR substr(path, 1, length(?) + 1) = ? || '/')",
    )
    .bind(to)
    .bind(from)
    .bind(space_str(space))
    .bind(owner)
    .bind(from)
    .bind(from)
    .bind(from)
    .execute(db)
    .await?;
    Ok(())
}

/// Delete links that expired more than `grace_secs` ago.
pub async fn delete_expired_shares(db: &Pool, grace_secs: i64) -> Result<u64, sqlx::Error> {
    Ok(
        sqlx::query("DELETE FROM shares WHERE expires_at IS NOT NULL AND expires_at < ?")
            .bind(now() - grace_secs)
            .execute(db)
            .await?
            .rows_affected(),
    )
}
