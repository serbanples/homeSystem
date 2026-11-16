use hs_api_types::v1::{ApiError, ErrorCode};
use serde_json::json;

#[test]
fn serializes_compactly_in_camel_case() {
    let mut err = ApiError::new(ErrorCode::NotFound, "no such file");
    assert_eq!(
        serde_json::to_value(&err).unwrap(),
        json!({ "code": "not_found", "message": "no such file" })
    );

    err.request_id = Some("req-1".into());
    assert_eq!(serde_json::to_value(&err).unwrap()["requestId"], "req-1");
}

#[test]
fn round_trips_through_json() {
    let body = json!({
        "code": "bad_request",
        "message": "invalid input",
        "fields": { "name": "must not be empty" }
    });
    let err: ApiError = serde_json::from_value(body.clone()).unwrap();
    assert_eq!(err.code, ErrorCode::BadRequest);
    assert_eq!(serde_json::to_value(&err).unwrap(), body);
}

#[test]
fn status_mapping() {
    assert_eq!(ErrorCode::BadRequest.http_status(), 400);
    assert_eq!(ErrorCode::Unauthorized.http_status(), 401);
    assert_eq!(ErrorCode::RateLimited.http_status(), 429);
    assert_eq!(ErrorCode::Unavailable.http_status(), 503);
}
