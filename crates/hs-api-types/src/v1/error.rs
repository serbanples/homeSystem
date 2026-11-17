use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Machine-readable error category. Clients branch on this, never on `message`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The request is malformed or fails validation (HTTP 400).
    BadRequest,
    /// Missing, invalid or expired credentials (HTTP 401).
    Unauthorized,
    /// Authenticated but not allowed (HTTP 403).
    Forbidden,
    /// The resource does not exist or is not visible to the caller (HTTP 404).
    NotFound,
    /// The request conflicts with the current state, e.g. a name already exists (HTTP 409).
    Conflict,
    /// A required precondition header is missing or wrong, e.g. an unsupported
    /// `Tus-Resumable` version (HTTP 412).
    PreconditionFailed,
    /// The payload exceeds a limit such as quota or max upload size (HTTP 413).
    PayloadTooLarge,
    /// Too many requests; retry after the `Retry-After` header (HTTP 429).
    RateLimited,
    /// Unexpected server failure (HTTP 500).
    Internal,
    /// A dependency is temporarily unavailable (HTTP 503).
    Unavailable,
}

impl ErrorCode {
    /// The HTTP status code this error is returned with.
    pub const fn http_status(self) -> u16 {
        match self {
            Self::BadRequest => 400,
            Self::Unauthorized => 401,
            Self::Forbidden => 403,
            Self::NotFound => 404,
            Self::Conflict => 409,
            Self::PreconditionFailed => 412,
            Self::PayloadTooLarge => 413,
            Self::RateLimited => 429,
            Self::Internal => 500,
            Self::Unavailable => 503,
        }
    }
}

/// Body of every non-2xx response from the API.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApiError {
    pub code: ErrorCode,
    /// Human-readable description, safe to show to users; not stable across versions.
    pub message: String,
    /// Correlates the error with server logs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub request_id: Option<String>,
    /// Per-field validation messages for `bad_request`, keyed by camelCase field name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub fields: Option<std::collections::BTreeMap<String, String>>,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            request_id: None,
            fields: None,
        }
    }
}
