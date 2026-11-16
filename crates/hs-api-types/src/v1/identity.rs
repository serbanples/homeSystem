use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// What a user is allowed to do on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Full control: users, storage, apps, settings.
    Admin,
    /// Regular household member: own files, shared libraries.
    Member,
    /// Restricted member (e.g. parental limits on media).
    Child,
}

impl Role {
    pub fn is_admin(self) -> bool {
        self == Self::Admin
    }
}
