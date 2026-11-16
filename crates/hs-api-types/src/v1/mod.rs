//! Version 1 of the public API, served under [`BASE_PATH`].

mod error;
mod page;

pub use error::{ApiError, ErrorCode};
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
    components(schemas(ApiError, ErrorCode)),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_doc_has_security_scheme_and_shared_schemas() {
        let doc = openapi();
        let components = doc.components.expect("components present");
        assert!(components.security_schemes.contains_key(BEARER_SCHEME));
        assert!(components.schemas.contains_key("ApiError"));
        assert!(components.schemas.contains_key("ErrorCode"));
        assert_eq!(doc.servers.expect("servers")[0].url, BASE_PATH);
    }
}
