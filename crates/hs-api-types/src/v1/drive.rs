//! Personal and shared file storage (served by `hs-drive`).

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

/// Which storage area a path refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Space {
    /// Private to the calling user.
    Home,
    /// Shared by everyone on the server (read-only for children).
    Shared,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    File,
    Folder,
}

/// A file or folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    /// Absolute path within the space, e.g. `/Photos/2026/beach.jpg`.
    pub path: String,
    pub kind: EntryKind,
    /// Bytes; 0 for folders.
    pub size: u64,
    #[serde(with = "time::serde::rfc3339")]
    pub modified_at: OffsetDateTime,
    /// Guessed from the extension; files only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub mime_type: Option<String>,
}

/// `?path=` query parameter used by most drive endpoints.
#[derive(Debug, Clone, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PathQuery {
    /// Absolute path within the space, starting with `/` (`/` is the space root).
    pub path: String,
}

/// Query for `PUT .../content`.
#[derive(Debug, Clone, Serialize, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
#[into_params(parameter_in = Query)]
pub struct UploadQuery {
    /// Destination file path; the parent folder must exist.
    pub path: String,
    /// Replace an existing file instead of failing with `conflict`.
    #[serde(default)]
    pub overwrite: bool,
}

/// Query for listing a folder.
#[derive(Debug, Clone, Serialize, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
#[into_params(parameter_in = Query)]
pub struct ListQuery {
    /// Folder to list (`/` for the root).
    #[serde(default = "root")]
    pub path: String,
    /// Opaque cursor from a previous page's `nextCursor`.
    pub cursor: Option<String>,
    /// Maximum entries (1–500, default 50).
    #[param(minimum = 1, maximum = 500)]
    pub limit: Option<u32>,
}

fn root() -> String {
    "/".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateFolderRequest {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct MoveRequest {
    pub from: String,
    pub to: String,
    /// Replace an existing file at `to` (never replaces folders).
    #[serde(default)]
    pub overwrite: bool,
}

/// Query for `DELETE .../entry`.
#[derive(Debug, Clone, Serialize, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
#[into_params(parameter_in = Query)]
pub struct DeleteQuery {
    /// Absolute path within the space.
    pub path: String,
    /// Delete for good instead of moving to the trash.
    #[serde(default)]
    pub permanent: bool,
}

/// Something in a space's trash.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TrashItem {
    pub id: Uuid,
    pub name: String,
    /// Where it was when it was deleted (restores go back there by default).
    pub original_path: String,
    pub kind: EntryKind,
    /// Bytes; 0 for folders.
    pub size: u64,
    #[serde(with = "time::serde::rfc3339")]
    pub deleted_at: OffsetDateTime,
    /// Deleted for good after this.
    #[serde(with = "time::serde::rfc3339")]
    pub purge_at: OffsetDateTime,
}

/// Body for restoring a trash item.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RestoreRequest {
    /// Restore here instead of the original path (e.g. when that name is taken).
    /// Missing parent folders are created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub path: Option<String>,
}

/// A public, read-only link to a file or folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ShareLink {
    pub id: Uuid,
    /// Secret part of the link; anyone with it can read the shared item.
    pub token: String,
    /// Path of the share page on the server, e.g. `/s/<token>`.
    pub url: String,
    pub space: Space,
    /// Current path of the shared item (links follow renames and moves).
    pub path: String,
    pub kind: EntryKind,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// The link stops working after this; absent means never.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "time::serde::rfc3339::option"
    )]
    #[schema(nullable = false)]
    pub expires_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateShareRequest {
    /// File or folder to share.
    pub path: String,
    /// Link lifetime in hours (1 hour to 1 year); absent means it never expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, minimum = 1, maximum = 8760)]
    pub expires_in_hours: Option<u32>,
}

/// What a share link points at, as seen by anyone holding the link.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SharedItem {
    pub name: String,
    pub kind: EntryKind,
    /// Bytes; 0 for folders.
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub mime_type: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "time::serde::rfc3339::option"
    )]
    #[schema(nullable = false)]
    pub expires_at: Option<OffsetDateTime>,
}

/// Query for paths inside a shared folder (`/` is the shared item itself).
#[derive(Debug, Clone, Serialize, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
#[into_params(parameter_in = Query)]
pub struct SharedPathQuery {
    /// Path relative to the shared item, starting with `/`.
    #[serde(default = "root")]
    pub path: String,
}

/// Thumbnail sizes (longest side, pixels).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ThumbnailSize {
    /// 256 px, for lists and grids.
    #[default]
    Small,
    /// 1024 px, for previews.
    Large,
}

impl ThumbnailSize {
    pub fn pixels(self) -> u32 {
        match self {
            Self::Small => 256,
            Self::Large => 1024,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
#[into_params(parameter_in = Query)]
pub struct ThumbnailQuery {
    /// Image or video file.
    #[serde(default = "root")]
    pub path: String,
    #[serde(default)]
    pub size: ThumbnailSize,
}
