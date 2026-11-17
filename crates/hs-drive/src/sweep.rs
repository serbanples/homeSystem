//! Periodic housekeeping: expired resumable uploads and leftover temp files.

use std::time::{Duration, SystemTime};

use tokio::fs;

use crate::{store, uploads, AppState};

pub const INTERVAL: Duration = Duration::from_secs(10 * 60);
/// Files in `uploads/` without a database row (a crash between the two writes)
/// and files in `tmp/` (an interrupted single-request upload) older than this
/// are deleted.
pub const STALE_AFTER: Duration = Duration::from_secs(60 * 60);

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
    if report != SweepReport::default() {
        tracing::info!(?report, "housekeeping");
    }
    Ok(report)
}
