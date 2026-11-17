//! Events published by `hs-drive`.
//!
//! A file is identified by `(space, owner, path)`: `owner` is the user whose home
//! space it is, or `None` for the shared space. `actor` is the user who made the
//! change.

use hs_api_types::v1::Space;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::Event;

/// A file appeared: uploaded (whole or resumable), replaced, or restored from trash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileCreated {
    pub space: Space,
    pub owner: Option<Uuid>,
    pub path: String,
    pub size: u64,
    pub mime_type: String,
    pub actor: Uuid,
}

impl Event for FileCreated {
    const SUBJECT: &'static str = "hs.drive.file.created";
}

/// A file or folder was renamed or moved within its space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryMoved {
    pub space: Space,
    pub owner: Option<Uuid>,
    pub from: String,
    pub to: String,
    pub actor: Uuid,
}

impl Event for EntryMoved {
    const SUBJECT: &'static str = "hs.drive.entry.moved";
}

/// A file or folder was removed (moved to trash or deleted permanently).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryDeleted {
    pub space: Space,
    pub owner: Option<Uuid>,
    pub path: String,
    pub actor: Uuid,
}

impl Event for EntryDeleted {
    const SUBJECT: &'static str = "hs.drive.entry.deleted";
}

/// A file or folder came back from the trash. (Restored files also get a
/// [`FileCreated`]; a restored folder's contents don't get individual events.)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryRestored {
    pub space: Space,
    pub owner: Option<Uuid>,
    pub path: String,
    pub folder: bool,
    pub actor: Uuid,
}

impl Event for EntryRestored {
    const SUBJECT: &'static str = "hs.drive.entry.restored";
}
