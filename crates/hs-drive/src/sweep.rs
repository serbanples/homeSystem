//! Periodic housekeeping: expired resumable uploads, leftover temp files, old
//! trash, long-expired share links and old cached thumbnails.

use std::time::{Duration, SystemTime};

use tokio::fs;

use crate::{store, trash, uploads, AppState};

pub const INTERVAL: Duration = Duration::from_secs(10 * 60);
/// Files in `uploads/` without a database row (a crash between the two writes)
/// and files in `tmp/` (an interrupted single-request upload) older than this
/// are deleted.
pub const STALE_AFTER: Duration = Duration::from_secs(60 * 60);
/// Expired share links stay listed (as expired) this long, then are deleted.
pub const EXPIRED_SHARE_GRACE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// Cached thumbnails are dropped after this long (regenerated on demand), and
/// "no thumbnail possible" markers sooner, so fixes (e.g. installing ffmpeg) apply.
pub const THUMB_MAX_AGE: Duration = Duration::from_secs(90 * 24 * 60 * 60);
pub const THUMB_MARKER_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Run [`sweep_once`] every [`INTERVAL`], forever.
pub async fn run(state: AppState) {
    let mut tick = tokio::time::interval(INTERVAL);
    loop {
        tick.tick().await;
        if let Err(e) = sweep_once(&state).await {
            tracing::warn!(error = %format!("{e:#}"), "housekeeping failed");
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SweepReport {
    pub expired_uploads: usize,
    pub stale_files: usize,
    pub purged_trash: usize,
    pub expired_shares: u64,
    pub old_thumbnails: usize,
}

pub async fn sweep_once(state: &AppState) -> anyhow::Result<SweepReport> {
    let mut report = SweepReport::default();

    for id in store::take_expired_uploads(&state.db).await? {
        uploads::discard(state, id).await?;
        report.expired_uploads += 1;
    }

    let live: std::collections::HashSet<String> = store::all_upload_ids(&state.db)
        .await?
        .into_iter()
        .map(|id| id.simple().to_string())
        .collect();
    let cutoff = SystemTime::now() - STALE_AFTER;
    for (dir, keep) in [
        (state.storage.uploads_dir(), Some(&live)),
        (state.storage.tmp_dir(), None),
    ] {
        let mut entries = fs::read_dir(&dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let name = entry.file_name().to_string_lossy().into_owned();
            if keep.is_some_and(|live| live.contains(&name)) {
                continue;
            }
            let Ok(meta) = entry.metadata().await else {
                continue;
            };
            if meta.is_file() && meta.modified().is_ok_and(|m| m < cutoff) {
                fs::remove_file(entry.path()).await?;
                report.stale_files += 1;
            }
        }
    }
    let retention = i64::try_from(state.settings.trash_retention.as_secs()).unwrap_or(i64::MAX / 2);
    for id in store::trash_older_than(&state.db, store::now().saturating_sub(retention)).await? {
        trash::purge(state, id).await?;
        report.purged_trash += 1;
    }
    // Trash slots without a record: an interrupted purge.
    let known: std::collections::HashSet<String> = store::all_trash_ids(&state.db)
        .await?
        .into_iter()
        .map(|id| id.simple().to_string())
        .collect();
    let mut entries = fs::read_dir(state.storage.trash_dir()).await?;
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if known.contains(&name) {
            continue;
        }
        if let Ok(id) = uuid::Uuid::try_parse(&name) {
            // Records are written before the move, so no record means it's
            // garbage (re-checked: the item may have been trashed just now).
            if store::trash_exists(&state.db, id).await? {
                continue;
            }
            state.storage.purge_trashed(id).await?;
            report.stale_files += 1;
        }
    }

    let grace = i64::try_from(EXPIRED_SHARE_GRACE.as_secs()).unwrap_or(i64::MAX / 2);
    report.expired_shares = store::delete_expired_shares(&state.db, grace).await?;

    let now = SystemTime::now();
    let mut thumbs = fs::read_dir(state.storage.thumbs_dir()).await?;
    while let Some(entry) = thumbs.next_entry().await? {
        let name = entry.file_name().to_string_lossy().into_owned();
        let max_age = if name.ends_with(".none") {
            THUMB_MARKER_MAX_AGE
        } else if name.ends_with(".part.jpg") {
            STALE_AFTER
        } else {
            THUMB_MAX_AGE
        };
        let Ok(meta) = entry.metadata().await else {
            continue;
        };
        let old = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > max_age);
        if old {
            fs::remove_file(entry.path()).await?;
            report.old_thumbnails += 1;
        }
    }

    if report != SweepReport::default() {
        tracing::info!(?report, "housekeeping");
    }
    Ok(report)
}
