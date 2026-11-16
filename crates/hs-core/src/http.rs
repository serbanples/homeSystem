//! HTTP building blocks shared by all services: extractors whose failures use the
//! API error format, and the standard middleware stack.

use std::any::Any;

use axum::{
    body::Body,
    extract::{FromRequest, FromRequestParts, Request},
    http::{header::HeaderName, HeaderValue},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    Json, Router,
};
use tower::ServiceBuilder;
use tower_http::{
    catch_panic::CatchPanicLayer,
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    trace::TraceLayer,
};

use crate::error::{AppError, ErrorBody};

/// Header carrying the request id; set by the gateway (or here if missing) and
/// echoed on every response.
pub const REQUEST_ID_HEADER: HeaderName = HeaderName::from_static("x-request-id");

/// JSON body extractor/response whose rejection is an [`AppError`].
#[derive(Debug, Clone, Copy, Default, FromRequest)]
#[from_request(via(axum::Json), rejection(AppError))]
pub struct ApiJson<T>(pub T);

impl<T: serde::Serialize> IntoResponse for ApiJson<T> {
    fn into_response(self) -> Response {
        Json(self.0).into_response()
    }
}

/// Query-string extractor whose rejection is an [`AppError`].
#[derive(Debug, Clone, Copy, Default, FromRequestParts)]
#[from_request(via(axum::extract::Query), rejection(AppError))]
pub struct ApiQuery<T>(pub T);

/// Path-parameter extractor whose rejection is an [`AppError`].
#[derive(Debug, Clone, Copy, Default, FromRequestParts)]
#[from_request(via(axum::extract::Path), rejection(AppError))]
pub struct ApiPath<T>(pub T);

/// Wrap a service router with the standard stack:
/// - JSON 404 for unknown routes
/// - request id: reuse incoming `x-request-id` or generate one; echo it on the response
/// - tracing span per request (includes the request id)
/// - panics become a JSON 500 instead of a dropped connection
/// - every error body gets its `requestId` filled in
pub fn with_common_layers(router: Router) -> Router {
    router
        .fallback(|| async { AppError::not_found("no such route") })
        // Inside attach_request_id so panic responses get the request id too.
        .layer(CatchPanicLayer::custom(panic_response))
        .layer(middleware::from_fn(attach_request_id))
        .layer(
            ServiceBuilder::new()
                .layer(SetRequestIdLayer::new(REQUEST_ID_HEADER, MakeRequestUuid))
                .layer(TraceLayer::new_for_http().make_span_with(|req: &Request| {
                    let id = req
                        .headers()
                        .get(REQUEST_ID_HEADER)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("-");
                    tracing::info_span!("request", method = %req.method(), uri = %req.uri(), request_id = %id)
                }))
                .layer(PropagateRequestIdLayer::new(REQUEST_ID_HEADER)),
        )
}

/// Re-render API error bodies with the request id of the current request.
async fn attach_request_id(req: Request, next: Next) -> Response {
    let request_id = req.headers().get(REQUEST_ID_HEADER).cloned();
    let response = next.run(req).await;
    let (Some(id), Some(ErrorBody(body))) = (
        request_id,
        response.extensions().get::<ErrorBody>().cloned(),
    ) else {
        return response;
    };
    let mut body = body;
    body.request_id = id.to_str().ok().map(str::to_owned);
    let (mut parts, _) = response.into_parts();
    parts.headers.remove(axum::http::header::CONTENT_LENGTH);
    let json = serde_json::to_vec(&body).unwrap_or_default();
    parts.headers.insert(
        axum::http::header::CONTENT_LENGTH,
        HeaderValue::from(json.len()),
    );
    Response::from_parts(parts, Body::from(json))
}

fn panic_response(_panic: Box<dyn Any + Send + 'static>) -> Response {
    AppError::internal(anyhow::anyhow!("handler panicked")).into_response()
}
