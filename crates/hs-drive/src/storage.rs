//! Filesystem operations for the drive. The disk is the source of truth.
//!
//! Layout under the storage root:
//! - `users/<user id>/` – each user's `home` space
//! - `shared/`          – the `shared` space
//! - `tmp/`             – in-progress single-request uploads
//! - `uploads/<id>`     – resumable (tus) uploads in progress
//! - `trash/<id>`       – deleted files and folders, until restored or purged
//! - `thumbs/`          – cached thumbnails
//!
//! Everything is on one filesystem, so finished uploads are moved into place
//! atomically (rename, or hard link when an existing file must not be replaced).
//!
//! Symlinks are never followed out of a space: intermediate folders are
//! canonicalised and checked against the space root, and a symlink as the final
//! component is treated as "not found" (listings skip them).

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

use axum::body::Body;
use hs_api_types::v1::{Entry, EntryKind, Space};
use hs_core::AppError;
use http_body_util::BodyExt;
use time::OffsetDateTime;
use tokio::{fs, io::AsyncWriteExt};
use uuid::Uuid;

use crate::paths::DrivePath;

pub struct Storage {
    root: PathBuf,
}

/// A space root for one request (user's home or shared), canonicalised.
pub struct SpaceRoot {
    root: PathBuf,
}

impl Storage {
    /// Create the layout under `root` if needed.
    pub fn open(root: &Path) -> anyhow::Result<Self> {
        for dir in ["users", "shared", "tmp", "uploads", "trash", "thumbs"] {
            std::fs::create_dir_all(root.join(dir))?;
        }
        Ok(Self {
            root: root.canonicalize()?,
        })
    }

    pub async fn space(&self, space: Space, user: Uuid) -> Result<SpaceRoot, AppError> {
        let dir = match space {
            Space::Home => self.root.join("users").join(user.to_string()),
            Space::Shared => self.root.join("shared"),
        };
        fs::create_dir_all(&dir).await?;
        Ok(SpaceRoot {
            root: fs::canonicalize(&dir).await?,
        })
    }

    fn tmp_file(&self) -> PathBuf {
        self.root.join("tmp").join(Uuid::now_v7().to_string())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where a resumable upload's bytes are kept until it completes.
    pub fn upload_file(&self, id: Uuid) -> PathBuf {
        self.root.join("uploads").join(id.simple().to_string())
    }

    pub fn uploads_dir(&self) -> PathBuf {
        self.root.join("uploads")
    }

    pub fn tmp_dir(&self) -> PathBuf {
        self.root.join("tmp")
    }

    pub fn trash_dir(&self) -> PathBuf {
        self.root.join("trash")
    }

    /// Where a trashed item's file or folder is kept.
    pub fn trash_path(&self, id: Uuid) -> PathBuf {
        self.trash_dir().join(id.simple().to_string())
    }

    pub fn thumbs_dir(&self) -> PathBuf {
        self.root.join("thumbs")
    }

    /// Delete a trashed item's bytes (no error if already gone).
    pub async fn purge_trashed(&self, id: Uuid) -> std::io::Result<()> {
        let path = self.trash_path(id);
        let result = match fs::symlink_metadata(&path).await {
            Ok(meta) if meta.is_dir() => fs::remove_dir_all(&path).await,
            Ok(_) => fs::remove_file(&path).await,
            Err(e) => Err(e),
        };
        match result {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Free bytes on the storage filesystem.
    pub fn available_space(&self) -> std::io::Result<u64> {
        fs4::available_space(&self.root)
    }

    /// Stream `body` into `path`, replacing an existing file only if `overwrite`.
    /// Returns (entry, created).
    pub async fn write_file(
        &self,
        space: &SpaceRoot,
        path: &DrivePath,
        overwrite: bool,
        mut body: Body,
    ) -> Result<(Entry, bool), AppError> {
        // Fail before reading the body if the file can't be created.
        space.check_new_file(path, overwrite).await?;

        let tmp = self.tmp_file();
        let result = async {
            let mut file = fs::File::create(&tmp).await?;
            while let Some(frame) = body.frame().await {
                let frame =
                    frame.map_err(|e| AppError::bad_request(format!("upload interrupted: {e}")))?;
                if let Some(data) = frame.data_ref() {
                    file.write_all(data).await?;
                }
            }
            file.sync_all().await?;
            space.place_file(path, &tmp, overwrite).await
        }
        .await;
        if result.is_err() {
            let _ = fs::remove_file(&tmp).await;
        }
        result
    }
}

impl SpaceRoot {
    /// Filesystem path for `path` without following a symlink in the final
    /// component; all parents must be real folders inside the space.
    async fn locate(&self, path: &DrivePath) -> Result<PathBuf, AppError> {
        let Some(name) = path.name() else {
            return Ok(self.root.clone());
        };
        let parent = path.parent().unwrap_or_else(DrivePath::root);
        let canonical_parent = fs::canonicalize(parent.under(&self.root))
            .await
            .map_err(|e| not_found_or(e, path))?;
        if !canonical_parent.starts_with(&self.root) {
            // A symlinked folder pointing outside the space.
            return Err(AppError::not_found(format!("{path} not found")));
        }
        Ok(canonical_parent.join(name))
    }

    /// Locate an existing, non-symlink entry.
    async fn locate_existing(
        &self,
        path: &DrivePath,
    ) -> Result<(PathBuf, std::fs::Metadata), AppError> {
        let fs_path = self.locate(path).await?;
        let meta = fs::symlink_metadata(&fs_path)
            .await
            .map_err(|e| not_found_or(e, path))?;
        if meta.is_symlink() || !(meta.is_file() || meta.is_dir()) {
            return Err(AppError::not_found(format!("{path} not found")));
        }
        Ok((fs_path, meta))
    }

    async fn locate_folder(&self, path: &DrivePath) -> Result<PathBuf, AppError> {
        let (fs_path, meta) = self.locate_existing(path).await?;
        if meta.is_dir() {
            Ok(fs_path)
        } else {
            Err(AppError::bad_request(format!("{path} is not a folder")))
        }
    }

    /// Check that a file can be written at `path`: the parent folder exists and
    /// nothing is there yet (or a file is, and `overwrite` is set). Returns the
    /// destination and whether a file already exists.
    pub async fn check_new_file(
        &self,
        path: &DrivePath,
        overwrite: bool,
    ) -> Result<(PathBuf, bool), AppError> {
        let name = path
            .name()
            .ok_or_else(|| AppError::bad_request("can't write to the root folder"))?;
        let parent = self
            .locate_folder(&path.parent().unwrap_or_else(DrivePath::root))
            .await?;
        let dest = parent.join(name);
        let existed = match fs::symlink_metadata(&dest).await {
            Ok(meta) if meta.is_file() && overwrite => true,
            Ok(_) => return Err(AppError::conflict(format!("{path} already exists"))),
            Err(e) if e.kind() == ErrorKind::NotFound => false,
            Err(e) => return Err(e.into()),
        };
        Ok((dest, existed))
    }

    /// Move a finished file at `src` (on the storage filesystem) to `path`.
    /// Without `overwrite` this never replaces a file, even one created
    /// concurrently. Returns the new entry and whether it was created (vs replaced).
    pub async fn place_file(
        &self,
        path: &DrivePath,
        src: &Path,
        overwrite: bool,
    ) -> Result<(Entry, bool), AppError> {
        let (dest, existed) = self.check_new_file(path, overwrite).await?;
        if overwrite {
            fs::rename(src, &dest).await?;
        } else {
            // link(2) fails if `dest` exists, closing the check-then-act race.
            match fs::hard_link(src, &dest).await {
                Ok(()) => fs::remove_file(src).await?,
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    return Err(AppError::conflict(format!("{path} already exists")))
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok((self.entry(path).await?, !existed))
    }

    pub async fn entry(&self, path: &DrivePath) -> Result<Entry, AppError> {
        let (_, meta) = self.locate_existing(path).await?;
        Ok(to_entry(path, &meta))
    }

    /// The file's filesystem path, for streaming downloads.
    pub async fn file(&self, path: &DrivePath) -> Result<PathBuf, AppError> {
        let (fs_path, meta) = self.locate_existing(path).await?;
        if meta.is_file() {
            Ok(fs_path)
        } else {
            Err(AppError::bad_request(format!("{path} is a folder")))
        }
    }

    /// Folder contents: folders first, then files, each by name.
    pub async fn list(&self, path: &DrivePath) -> Result<Vec<Entry>, AppError> {
        let dir = self.locate_folder(path).await?;
        let mut reader = fs::read_dir(&dir).await?;
        let mut entries = Vec::new();
        while let Some(item) = reader.next_entry().await? {
            let Ok(name) = item.file_name().into_string() else {
                continue; // not valid UTF-8: not addressable through the API
            };
            let meta = match fs::symlink_metadata(item.path()).await {
                Ok(meta) if meta.is_file() || meta.is_dir() => meta,
                _ => continue, // symlinks, sockets, vanished entries
            };
            entries.push(to_entry(&path.join(&name), &meta));
        }
        entries.sort_by_key(sort_key);
        Ok(entries)
    }

    pub async fn create_folder(&self, path: &DrivePath) -> Result<Entry, AppError> {
        if path.is_root() {
            return Err(AppError::conflict("the root folder already exists"));
        }
        let fs_path = self.locate(path).await?;
        match fs::create_dir(&fs_path).await {
            Ok(()) => self.entry(path).await,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                Err(AppError::conflict(format!("{path} already exists")))
            }
            Err(e) => Err(e.into()),
        }
    }

    pub async fn move_entry(
        &self,
        from: &DrivePath,
        to: &DrivePath,
        overwrite: bool,
    ) -> Result<Entry, AppError> {
        if from.is_root() || to.is_root() {
            return Err(AppError::bad_request("can't move the root folder"));
        }
        if to.starts_with(from) {
            return Err(AppError::bad_request("can't move a folder into itself"));
        }
        let (src, src_meta) = self.locate_existing(from).await?;
        self.locate_folder(&to.parent().unwrap_or_else(DrivePath::root))
            .await?;
        let dest = self.locate(to).await?;
        match fs::symlink_metadata(&dest).await {
            Ok(meta) if overwrite && meta.is_file() && src_meta.is_file() => {}
            Ok(_) => return Err(AppError::conflict(format!("{to} already exists"))),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        fs::rename(&src, &dest).await?;
        self.entry(to).await
    }

    /// Move an entry out of the space to `dest` (a trash slot on the same
    /// filesystem). Returns the entry as it was.
    pub async fn move_out(&self, path: &DrivePath, dest: &Path) -> Result<Entry, AppError> {
        if path.is_root() {
            return Err(AppError::bad_request("can't delete the root folder"));
        }
        let (fs_path, meta) = self.locate_existing(path).await?;
        let entry = to_entry(path, &meta);
        fs::rename(&fs_path, dest).await?;
        Ok(entry)
    }

    /// Move a file or folder from `src` (outside the space, same filesystem) to
    /// `path`, creating missing parent folders. Never replaces anything.
    pub async fn move_in(&self, src: &Path, path: &DrivePath) -> Result<Entry, AppError> {
        if path.is_root() {
            return Err(AppError::bad_request("can't restore onto the root folder"));
        }
        self.ensure_folder(&path.parent().unwrap_or_else(DrivePath::root))
            .await?;
        let src_meta = fs::symlink_metadata(src).await?;
        if src_meta.is_dir() {
            let dest = self.locate(path).await?;
            if fs::symlink_metadata(&dest).await.is_ok() {
                return Err(AppError::conflict(format!("{path} already exists")));
            }
            fs::rename(src, &dest).await?;
            self.entry(path).await
        } else {
            self.place_file(path, src, false)
                .await
                .map(|(entry, _)| entry)
        }
    }

    /// Create `path` and any missing parents as folders.
    pub async fn ensure_folder(&self, path: &DrivePath) -> Result<(), AppError> {
        let mut current = DrivePath::root();
        for name in path.to_string().split('/').filter(|c| !c.is_empty()) {
            current = current.join(name);
            match self.create_folder(&current).await {
                Ok(_) => {}
                Err(e) if e.code() == hs_api_types::v1::ErrorCode::Conflict => {
                    // Exists: fine if it's a folder.
                    self.locate_folder(&current).await?;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Filesystem path and metadata of an existing entry (never a symlink).
    pub async fn existing(
        &self,
        path: &DrivePath,
    ) -> Result<(PathBuf, std::fs::Metadata), AppError> {
        self.locate_existing(path).await
    }

    pub async fn delete(&self, path: &DrivePath) -> Result<(), AppError> {
        if path.is_root() {
            return Err(AppError::bad_request("can't delete the root folder"));
        }
        let (fs_path, meta) = self.locate_existing(path).await?;
        if meta.is_dir() {
            fs::remove_dir_all(&fs_path).await?;
        } else {
            fs::remove_file(&fs_path).await?;
        }
        Ok(())
    }
}

fn not_found_or(err: std::io::Error, path: &DrivePath) -> AppError {
    match err.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory => {
            AppError::not_found(format!("{path} not found"))
        }
        _ => AppError::internal(err),
    }
}

fn sort_key(entry: &Entry) -> (bool, String, String) {
    (
        entry.kind == EntryKind::File,
        entry.name.to_lowercase(),
        entry.name.clone(),
    )
}

/// Pagination cursor for an entry: stable under the listing order.
pub fn cursor_for(entry: &Entry) -> String {
    let (is_file, _, name) = sort_key(entry);
    format!("{}{name}", if is_file { 'f' } else { 'd' })
}

/// Entries after `cursor` in listing order.
pub fn after_cursor(entries: Vec<Entry>, cursor: &str) -> Vec<Entry> {
    match entries.iter().position(|e| cursor_for(e) == cursor) {
        Some(i) => entries.into_iter().skip(i + 1).collect(),
        None => {
            // The cursor entry was deleted: resume after where it would sort.
            let (is_file, name) = match cursor.split_at_checked(1) {
                Some(("f", name)) => (true, name),
                Some((_, name)) => (false, name),
                None => (false, ""),
            };
            let key = (is_file, name.to_lowercase(), name.to_owned());
            entries.into_iter().filter(|e| sort_key(e) > key).collect()
        }
    }
}

fn to_entry(path: &DrivePath, meta: &std::fs::Metadata) -> Entry {
    let is_dir = meta.is_dir();
    let name = path.name().unwrap_or("").to_owned();
    Entry {
        mime_type: (!is_dir).then(|| {
            mime_guess::from_path(&name)
                .first_or_octet_stream()
                .essence_str()
                .to_owned()
        }),
        name,
        path: path.to_string(),
        kind: if is_dir {
            EntryKind::Folder
        } else {
            EntryKind::File
        },
        size: if is_dir { 0 } else { meta.len() },
        modified_at: meta
            .modified()
            .map(OffsetDateTime::from)
            .unwrap_or(OffsetDateTime::UNIX_EPOCH),
    }
}
