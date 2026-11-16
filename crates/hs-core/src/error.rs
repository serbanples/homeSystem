//! The error type every handler returns. It renders as the API's single error
//! format ([`ApiError`]) with the right HTTP status.

use std::collections::BTreeMap;

use axum::{
    extract::rejection::{JsonRejection, PathRejection, QueryRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use hs_api_types::v1::{ApiError, ErrorCode};

/// Handler error. Construct with the helpers (`AppError::not_found(..)` etc.) or
/// convert from internal errors with `?` (those become a generic 500; the cause is
/// logged, never sent to the client).
#[derive(Debug)]
pub struct AppError {
    body: ApiError,
    source: Option<anyhow::Error>,
}

pub type AppResult<T> = Result<T, AppError>;

impl AppError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            body: ApiError::new(code, message),
            source: None,
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::BadRequest, message)
    }
    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Unauthorized, message)
    }
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Forbidden, message)
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotFound, message)
    }
    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Conflict, message)
    }

    /// An unexpected failure. `err` is logged; the client sees a generic message.
    pub fn internal(err: impl Into<anyhow::Error>) -> Self {
        Self {
            body: ApiError::new(ErrorCode::Internal, "internal server error"),
            source: Some(err.into()),
        }
    }

    /// Attach per-field validation messages (for `bad_request`).
    pub fn with_field(mut self, field: impl Into<String>, message: impl Into<String>) -> Self {
        self.body
            .fields
            .get_or_insert_with(BTreeMap::new)
            .insert(field.into(), message.into());
        self
    }

    pub fn code(&self) -> ErrorCode {
        self.body.code
    }

    pub fn body(&self) -> &ApiError {
        &self.body
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.body.code, self.body.message)?;
        if let Some(source) = &self.source {
            write!(f, " ({source:#})")?;
        }
        Ok(())
    }
}

/// Marks a response as an API error so middleware can add the request id to it.
#[derive(Clone, Debug)]
pub(crate) struct ErrorBody(pub(crate) ApiError);

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.body.code.http_status())
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        match &self.source {
            Some(source) => tracing::error!(error = %format!("{source:#}"), "internal error"),
            None if status.is_server_error() => tracing::error!(message = %self.body.message),
            None => tracing::debug!(code = ?self.body.code, message = %self.body.message),
        }
        let mut response = (status, Json(&self.body)).into_response();
        response.extensions_mut().insert(ErrorBody(self.body));
        response
    }
}

impl From<anyhow::Error> for AppError {
    fn from(err: anyhow::Error) -> Self {
        Self::internal(err)
    }
}

impl From<std::io::Error> for AppError {
    fn from(err: std::io::Error) -> Self {
        Self::internal(err)
    }
}

impl From<sqlx::Error> for AppError {
    fn from(err: sqlx::Error) -> Self {
        Self::internal(err)
    }
}

impl From<JsonRejection> for AppError {
    fn from(rejection: JsonRejection) -> Self {
        let code = if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
            ErrorCode::PayloadTooLarge
        } else {
            ErrorCode::BadRequest
        };
        Self::new(code, rejection.body_text())
    }
}

impl From<QueryRejection> for AppError {
    fn from(rejection: QueryRejection) -> Self {
        Self::bad_request(rejection.body_text())
    }
}

impl From<PathRejection> for AppError {
    fn from(rejection: PathRejection) -> Self {
        Self::bad_request(rejection.body_text())
    }
}
