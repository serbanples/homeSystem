//! Version 1 of the public API, served under [`BASE_PATH`].

mod drive;
mod error;
mod identity;
mod page;

pub use drive::{
    CreateFolderRequest, CreateShareRequest, DeleteQuery, Entry, EntryKind, ListQuery, MoveRequest,
    PathQuery, RestoreRequest, ShareLink, SharedItem, SharedPathQuery, Space, ThumbnailQuery,
    ThumbnailSize, TrashItem, UploadQuery,
};
pub use error::{ApiError, ErrorCode};
pub use identity::{
    ChangePasswordRequest, CreateUserRequest, LoginRequest, PairDecisionRequest, PairPollRequest,
    PairPollResponse, PairStartRequest, PairStartResponse, PairStatus, PairingRequest,
    RefreshRequest, Role, Session, SignInMethod, TokenResponse, UpdateUserRequest, User,
};
pub use page::{Page, PageQuery, DEFAULT_PAGE_LIMIT, MAX_PAGE_LIMIT};

use utoipa::{
    openapi::{
        security::{HttpAuthScheme, HttpBuilder, SecurityScheme},
        OpenApi as OpenApiDoc,
    },
    Modify, OpenApi,
};

/// URL prefix every v1 endpoint is mounted under.
pub const BASE_PATH: &str = "/api/v1";

/// Name of the bearer-token security scheme referenced by protected endpoints
/// (`security(("bearer" = []))` in `#[utoipa::path]`).
pub const BEARER_SCHEME: &str = "bearer";

/// Base document: API metadata, security scheme and shared schemas.
/// Service documents are merged into this one.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "homeSystem API",
        description = "Public API of a homeSystem home server, used by first-party clients and third-party apps.",
        version = "1.0.0",
    ),
    servers((url = "/api/v1")),
    // Schemas only used as path/query parameters must be listed here explicitly.
    components(schemas(ApiError, ErrorCode, Role, Space, ThumbnailSize)),
    modifiers(&BearerAuth),
)]
struct BaseDoc;

struct BearerAuth;

impl Modify for BearerAuth {
    fn modify(&self, openapi: &mut OpenApiDoc) {
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            BEARER_SCHEME,
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("JWT")
                    .description(Some(
                        "Short-lived access token issued by the identity service.",
                    ))
                    .build(),
            ),
        );
    }
}

/// The v1 base OpenAPI document (no paths yet; services merge theirs in).
pub fn openapi() -> OpenApiDoc {
    BaseDoc::openapi()
}
