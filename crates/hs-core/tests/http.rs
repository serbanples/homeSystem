//! The standard middleware stack, error rendering and auth extractor, exercised
//! through a small router.

use std::{sync::Arc, time::Duration};

use axum::{
    body::Body,
    extract::FromRef,
    http::{header::AUTHORIZATION, Request, StatusCode},
    response::Response,
    routing::{get, post},
    Router,
};
use hs_api_types::v1::Role;
use hs_core::{
    auth::{AuthUser, Claims, PublicKeySet, SigningKeyPair, TokenIssuer, TokenVerifier},
    http::{with_common_layers, ApiJson, ApiPath, REQUEST_ID_HEADER},
    AppError, AppResult,
};
use http_body_util::BodyExt;
use serde::Deserialize;
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

#[derive(Clone)]
struct State {
    verifier: Arc<TokenVerifier>,
}

impl FromRef<State> for Arc<TokenVerifier> {
    fn from_ref(state: &State) -> Self {
        state.verifier.clone()
    }
}

#[derive(Deserialize)]
struct Echo {
    name: String,
}

fn app(key: &SigningKeyPair) -> Router {
    let state = State {
        verifier: Arc::new(
            TokenVerifier::new(&PublicKeySet {
                keys: vec![key.public_key()],
            })
            .unwrap(),
        ),
    };
    let router =
        Router::new()
            .route("/ok", get(|| async { "ok" }))
            .route(
                "/missing",
                get(|| async { AppResult::<()>::Err(AppError::not_found("no such file")) }),
            )
            .route(
                "/boom",
                get(|| async {
                    AppResult::<()>::Err(AppError::internal(anyhow::anyhow!("db password=hunter2")))
                }),
            )
            .route(
                "/panic",
                get(|| async {
                    panic!("oh no");
                    #[allow(unreachable_code)]
                    ""
                }),
            )
            .route(
                "/echo",
                post(|ApiJson(body): ApiJson<Echo>| async move {
                    ApiJson(json!({ "hello": body.name }))
                }),
            )
            .route(
                "/items/{id}",
                get(|ApiPath(id): ApiPath<Uuid>| async move { id.to_string() }),
            )
            .route(
                "/me",
                get(|AuthUser(claims): AuthUser| async move { claims.sub.to_string() }),
            )
            .route(
                "/admin",
                get(|AuthUser(claims): AuthUser| async move {
                    claims.require_admin().map(|()| "welcome")
                }),
            )
            .with_state(state);
    with_common_layers(router)
}

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, Response) {
    let res = app.clone().oneshot(req).await.unwrap();
    (res.status(), res)
}

async fn json_body(res: Response) -> Value {
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

fn get_req(uri: &str) -> Request<Body> {
    Request::get(uri).body(Body::empty()).unwrap()
}

fn token(key: &SigningKeyPair, role: Role) -> (String, Claims) {
    let claims = Claims::new(
        Uuid::now_v7(),
        Uuid::now_v7(),
        role,
        Duration::from_secs(60),
    );
    (TokenIssuer::new(key).sign(&claims).unwrap(), claims)
}

#[tokio::test]
async fn success_gets_a_generated_request_id() {
    let app = app(&SigningKeyPair::generate());
    let (status, res) = send(&app, get_req("/ok")).await;
    assert_eq!(status, StatusCode::OK);
    let id = res
        .headers()
        .get(REQUEST_ID_HEADER)
        .expect("request id echoed");
    assert!(Uuid::parse_str(id.to_str().unwrap()).is_ok());
}

#[tokio::test]
async fn incoming_request_id_is_kept_and_put_in_error_body() {
    let app = app(&SigningKeyPair::generate());
    let req = Request::get("/missing")
        .header(REQUEST_ID_HEADER, "from-gateway-1")
        .body(Body::empty())
        .unwrap();
    let (status, res) = send(&app, req).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(res.headers()[REQUEST_ID_HEADER], "from-gateway-1");
    assert_eq!(
        json_body(res).await,
        json!({ "code": "not_found", "message": "no such file", "requestId": "from-gateway-1" })
    );
}

#[tokio::test]
async fn internal_errors_hide_details() {
    let app = app(&SigningKeyPair::generate());
    let (status, res) = send(&app, get_req("/boom")).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let body = json_body(res).await;
    assert_eq!(body["code"], "internal");
    assert!(!body.to_string().contains("hunter2"));
}

#[tokio::test]
async fn panics_become_json_500() {
    let app = app(&SigningKeyPair::generate());
    let (status, res) = send(&app, get_req("/panic")).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let body = json_body(res).await;
    assert_eq!(body["code"], "internal");
    assert!(body["requestId"].is_string());
}

#[tokio::test]
async fn unknown_route_is_json_404() {
    let app = app(&SigningKeyPair::generate());
    let (status, res) = send(&app, get_req("/nope")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(json_body(res).await["code"], "not_found");
}

#[tokio::test]
async fn json_extractor_success_and_rejection() {
    let app = app(&SigningKeyPair::generate());
    let ok = Request::post("/echo")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"name":"ana"}"#))
        .unwrap();
    let (status, res) = send(&app, ok).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json_body(res).await, json!({ "hello": "ana" }));

    let bad = Request::post("/echo")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"nom":"ana"}"#))
        .unwrap();
    let (status, res) = send(&app, bad).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(json_body(res).await["code"], "bad_request");
}

#[tokio::test]
async fn path_extractor_rejection_is_bad_request() {
    let app = app(&SigningKeyPair::generate());
    let (status, _) = send(&app, get_req(&format!("/items/{}", Uuid::nil()))).await;
    assert_eq!(status, StatusCode::OK);
    let (status, res) = send(&app, get_req("/items/not-a-uuid")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(json_body(res).await["code"], "bad_request");
}

#[tokio::test]
async fn auth_extractor() {
    let key = SigningKeyPair::generate();
    let app = app(&key);

    let (status, res) = send(&app, get_req("/me")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(json_body(res).await["code"], "unauthorized");

    let (member, claims) = token(&key, Role::Member);
    let req = |uri: &str, t: &str| {
        Request::get(uri)
            .header(AUTHORIZATION, format!("Bearer {t}"))
            .body(Body::empty())
            .unwrap()
    };
    let (status, res) = send(&app, req("/me", &member)).await;
    assert_eq!(status, StatusCode::OK);
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(bytes, claims.sub.to_string());

    let (status, _) = send(&app, req("/me", "garbage")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, res) = send(&app, req("/admin", &member)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(json_body(res).await["code"], "forbidden");

    let (admin, _) = token(&key, Role::Admin);
    let (status, _) = send(&app, req("/admin", &admin)).await;
    assert_eq!(status, StatusCode::OK);
}
