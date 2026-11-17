//! All SQL for users, sessions and pairing requests.

use hs_api_types::v1::{PairStatus, Role, Session, SignInMethod, User};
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

fn parse_role(raw: &str) -> Result<Role, sqlx::Error> {
    raw.parse()
        .map_err(|e: String| sqlx::Error::Decode(e.into()))
}

fn user_from_row(row: &sqlx::sqlite::SqliteRow) -> Result<User, sqlx::Error> {
    Ok(User {
        id: row.try_get("id")?,
        username: row.try_get("username")?,
        display_name: row.try_get("display_name")?,
        role: parse_role(row.try_get("role")?)?,
        disabled: row.try_get("disabled")?,
        created_at: ts(row.try_get("created_at")?),
    })
}

/// Columns read by `user_from_row`; a macro so queries stay `&'static str` literals.
macro_rules! user_columns {
    () => {
        "id, username, display_name, role, disabled, created_at"
    };
}

pub struct NewUser<'a> {
    pub username: &'a str,
    pub display_name: &'a str,
    pub password_hash: &'a str,
    pub role: Role,
}

/// Returns `Ok(None)` if the username is taken.
pub async fn create_user(db: &Pool, new: NewUser<'_>) -> Result<Option<User>, sqlx::Error> {
    let id = Uuid::now_v7();
    let now = now();
    let result = sqlx::query(
        "INSERT INTO users (id, username, display_name, password_hash, role, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT (username) DO NOTHING",
    )
    .bind(id)
    .bind(new.username)
    .bind(new.display_name)
    .bind(new.password_hash)
    .bind(new.role.as_str())
    .bind(now)
    .bind(now)
    .execute(db)
    .await?;
    if result.rows_affected() == 0 {
        return Ok(None);
    }
    get_user(db, id).await
}

pub async fn get_user(db: &Pool, id: Uuid) -> Result<Option<User>, sqlx::Error> {
    sqlx::query(concat!(
        "SELECT ",
        user_columns!(),
        " FROM users WHERE id = ?"
    ))
    .bind(id)
    .fetch_optional(db)
    .await?
    .map(|row| user_from_row(&row))
    .transpose()
}

/// User plus password hash, for login.
pub async fn get_user_for_login(
    db: &Pool,
    username: &str,
) -> Result<Option<(User, String)>, sqlx::Error> {
    sqlx::query(concat!(
        "SELECT ",
        user_columns!(),
        ", password_hash FROM users WHERE username = ?"
    ))
    .bind(username)
    .fetch_optional(db)
    .await?
    .map(|row| Ok((user_from_row(&row)?, row.try_get("password_hash")?)))
    .transpose()
}

pub async fn get_password_hash(db: &Pool, id: Uuid) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await
}

/// Users ordered by username, starting after `after` (the cursor).
pub async fn list_users(
    db: &Pool,
    after: Option<&str>,
    limit: u32,
) -> Result<Vec<User>, sqlx::Error> {
    let rows = sqlx::query(concat!(
        "SELECT ",
        user_columns!(),
        " FROM users WHERE username > ? ORDER BY username LIMIT ?"
    ))
    .bind(after.unwrap_or(""))
    .bind(i64::from(limit))
    .fetch_all(db)
    .await?;
    rows.iter().map(user_from_row).collect()
}

pub async fn count_users(db: &Pool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(db)
        .await
}

/// Enabled admins, excluding `except`.
pub async fn count_other_active_admins(db: &Pool, except: Uuid) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT count(*) FROM users WHERE role = 'admin' AND disabled = 0 AND id != ?",
    )
    .bind(except)
    .fetch_one(db)
    .await
}

pub async fn update_user(
    db: &Pool,
    id: Uuid,
    display_name: Option<&str>,
    role: Option<Role>,
    disabled: Option<bool>,
    password_hash: Option<&str>,
) -> Result<Option<User>, sqlx::Error> {
    sqlx::query(
        "UPDATE users SET
            display_name  = coalesce(?, display_name),
            role          = coalesce(?, role),
            disabled      = coalesce(?, disabled),
            password_hash = coalesce(?, password_hash),
            updated_at    = ?
         WHERE id = ?",
    )
    .bind(display_name)
    .bind(role.map(Role::as_str))
    .bind(disabled)
    .bind(password_hash)
    .bind(now())
    .bind(id)
    .execute(db)
    .await?;
    get_user(db, id).await
}

pub async fn delete_user(db: &Pool, id: Uuid) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?
        .rows_affected()
        == 1)
}

// --- sessions -------------------------------------------------------------

pub struct SessionRecord {
    pub id: Uuid,
    pub user_id: Uuid,
    pub refresh_hash: Vec<u8>,
    pub expires_at: i64,
    pub revoked: bool,
}

pub async fn create_session(
    db: &Pool,
    user_id: Uuid,
    device_name: &str,
    method: SignInMethod,
    refresh_hash: &[u8],
    expires_at: i64,
) -> Result<Uuid, sqlx::Error> {
    let id = Uuid::now_v7();
    let now = now();
    sqlx::query(
        "INSERT INTO sessions (id, user_id, device_name, sign_in_method, refresh_hash, created_at, last_used_at, expires_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(user_id)
    .bind(device_name)
    .bind(method.as_str())
    .bind(refresh_hash)
    .bind(now)
    .bind(now)
    .bind(expires_at)
    .execute(db)
    .await?;
    Ok(id)
}

pub async fn get_session(db: &Pool, id: Uuid) -> Result<Option<SessionRecord>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, user_id, refresh_hash, expires_at, revoked_at FROM sessions WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    row.map(|row| {
        Ok(SessionRecord {
            id: row.try_get("id")?,
            user_id: row.try_get("user_id")?,
            refresh_hash: row.try_get("refresh_hash")?,
            expires_at: row.try_get("expires_at")?,
            revoked: row.try_get::<Option<i64>, _>("revoked_at")?.is_some(),
        })
    })
    .transpose()
}

/// Atomically replace the refresh hash, only if it still equals `old_hash` and the
/// session is live. Returns false if another refresh won the race or it was revoked.
pub async fn rotate_refresh(
    db: &Pool,
    id: Uuid,
    old_hash: &[u8],
    new_hash: &[u8],
    expires_at: i64,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query(
        "UPDATE sessions SET refresh_hash = ?, expires_at = ?, last_used_at = ?
         WHERE id = ? AND refresh_hash = ? AND revoked_at IS NULL",
    )
    .bind(new_hash)
    .bind(expires_at)
    .bind(now())
    .bind(id)
    .bind(old_hash)
    .execute(db)
    .await?
    .rows_affected()
        == 1)
}

pub async fn revoke_session(db: &Pool, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
        .bind(now())
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Revoke a session only if it belongs to `user_id`. Returns false if not found.
pub async fn revoke_user_session(db: &Pool, user_id: Uuid, id: Uuid) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query(
        "UPDATE sessions SET revoked_at = coalesce(revoked_at, ?) WHERE id = ? AND user_id = ?",
    )
    .bind(now())
    .bind(id)
    .bind(user_id)
    .execute(db)
    .await?
    .rows_affected()
        == 1)
}

/// Revoke all of a user's sessions except `keep`.
pub async fn revoke_all_sessions(
    db: &Pool,
    user_id: Uuid,
    keep: Option<Uuid>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE sessions SET revoked_at = ?
         WHERE user_id = ? AND revoked_at IS NULL AND (? IS NULL OR id != ?)",
    )
    .bind(now())
    .bind(user_id)
    .bind(keep)
    .bind(keep)
    .execute(db)
    .await?;
    Ok(())
}

/// Live (not revoked, not expired) sessions, newest first.
pub async fn list_sessions(
    db: &Pool,
    user_id: Uuid,
    current: Uuid,
) -> Result<Vec<Session>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, device_name, sign_in_method, created_at, last_used_at FROM sessions
         WHERE user_id = ? AND revoked_at IS NULL AND expires_at > ?
         ORDER BY last_used_at DESC",
    )
    .bind(user_id)
    .bind(now())
    .fetch_all(db)
    .await?;
    rows.iter()
        .map(|row| {
            let id: Uuid = row.try_get("id")?;
            Ok(Session {
                id,
                device_name: row.try_get("device_name")?,
                created_at: ts(row.try_get("created_at")?),
                last_used_at: ts(row.try_get("last_used_at")?),
                current: id == current,
                sign_in_method: row
                    .try_get::<&str, _>("sign_in_method")?
                    .parse()
                    .map_err(|e: String| sqlx::Error::Decode(e.into()))?,
            })
        })
        .collect()
}

// --- pairing ----------------------------------------------------------------

pub struct NewPairing<'a> {
    pub id: Uuid,
    pub secret_hash: &'a [u8],
    pub code: &'a str,
    pub device_name: &'a str,
    pub expires_at: i64,
}

pub struct PairingRecord {
    pub id: Uuid,
    pub secret_hash: Vec<u8>,
    pub code: String,
    pub device_name: String,
    pub status: PairStatus,
    pub user_id: Option<Uuid>,
    pub created_at: i64,
    pub expires_at: i64,
}

fn parse_status(raw: &str) -> Result<PairStatus, sqlx::Error> {
    match raw {
        "pending" => Ok(PairStatus::Pending),
        "approved" => Ok(PairStatus::Approved),
        "denied" => Ok(PairStatus::Denied),
        other => Err(sqlx::Error::Decode(
            format!("unknown pairing status `{other}`").into(),
        )),
    }
}

fn pairing_from_row(row: &sqlx::sqlite::SqliteRow) -> Result<PairingRecord, sqlx::Error> {
    Ok(PairingRecord {
        id: row.try_get("id")?,
        secret_hash: row.try_get("secret_hash")?,
        code: row.try_get("code")?,
        device_name: row.try_get("device_name")?,
        status: parse_status(row.try_get("status")?)?,
        user_id: row.try_get("user_id")?,
        created_at: row.try_get("created_at")?,
        expires_at: row.try_get("expires_at")?,
    })
}

macro_rules! pairing_columns {
    () => {
        "id, secret_hash, code, device_name, status, user_id, created_at, expires_at"
    };
}

pub async fn delete_expired_pairings(db: &Pool) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM pairings WHERE expires_at <= ?")
        .bind(now())
        .execute(db)
        .await?;
    Ok(())
}

pub async fn count_pending_pairings(db: &Pool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT count(*) FROM pairings WHERE status = 'pending' AND expires_at > ?")
        .bind(now())
        .fetch_one(db)
        .await
}

/// Returns false if the code is already in use (pick another).
pub async fn create_pairing(db: &Pool, new: NewPairing<'_>) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "INSERT INTO pairings (id, secret_hash, code, device_name, created_at, expires_at)
         VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT (code) DO NOTHING",
    )
    .bind(new.id)
    .bind(new.secret_hash)
    .bind(new.code)
    .bind(new.device_name)
    .bind(now())
    .bind(new.expires_at)
    .execute(db)
    .await?;
    Ok(result.rows_affected() == 1)
}

/// A live, still pending request by its user code.
pub async fn get_pending_pairing(
    db: &Pool,
    code: &str,
) -> Result<Option<PairingRecord>, sqlx::Error> {
    sqlx::query(concat!(
        "SELECT ",
        pairing_columns!(),
        " FROM pairings WHERE code = ? AND status = 'pending' AND expires_at > ?"
    ))
    .bind(code)
    .bind(now())
    .fetch_optional(db)
    .await?
    .map(|row| pairing_from_row(&row))
    .transpose()
}

/// A live request by id, whatever its status.
pub async fn get_pairing(db: &Pool, id: Uuid) -> Result<Option<PairingRecord>, sqlx::Error> {
    sqlx::query(concat!(
        "SELECT ",
        pairing_columns!(),
        " FROM pairings WHERE id = ? AND expires_at > ?"
    ))
    .bind(id)
    .bind(now())
    .fetch_optional(db)
    .await?
    .map(|row| pairing_from_row(&row))
    .transpose()
}

/// Approve (for `user_id`) or deny a pending request. False if it isn't pending
/// any more (answered by someone else, or expired).
pub async fn decide_pairing(
    db: &Pool,
    code: &str,
    status: PairStatus,
    user_id: Option<Uuid>,
) -> Result<bool, sqlx::Error> {
    let status = match status {
        PairStatus::Approved => "approved",
        PairStatus::Denied => "denied",
        PairStatus::Pending => "pending",
    };
    Ok(sqlx::query(
        "UPDATE pairings SET status = ?, user_id = ?
         WHERE code = ? AND status = 'pending' AND expires_at > ?",
    )
    .bind(status)
    .bind(user_id)
    .bind(code)
    .bind(now())
    .execute(db)
    .await?
    .rows_affected()
        == 1)
}

/// Delete an answered request, returning it, exactly once: concurrent polls
/// can't both receive the tokens.
pub async fn take_answered_pairing(
    db: &Pool,
    id: Uuid,
) -> Result<Option<PairingRecord>, sqlx::Error> {
    sqlx::query(concat!(
        "DELETE FROM pairings WHERE id = ? AND status != 'pending' RETURNING ",
        pairing_columns!()
    ))
    .bind(id)
    .fetch_optional(db)
    .await?
    .map(|row| pairing_from_row(&row))
    .transpose()
}
