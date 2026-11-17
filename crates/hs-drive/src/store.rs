//! All SQL for the drive's bookkeeping (the files themselves live on disk).

use hs_api_types::v1::Space;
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
