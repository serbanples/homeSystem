mod common;

use std::sync::atomic::Ordering;

use axum::{
    body::Body,
    http::{Method, Request, StatusCode},
};
use common::{gateway, gateway_with_limits, tcp_upstream, unix_upstream};
use hs_gateway::config::RateLimitConfig;

#[tokio::test]
async fn routes_by_longest_prefix_over_tcp_and_unix() {
    let dir = tempfile::tempdir().unwrap();
    let identity = tcp_upstream("identity").await;
    let drive = unix_upstream("drive", dir.path().join("drive.sock")).await;
    let special = tcp_upstream("special").await;
    let gw = gateway(
        vec![
            ("/api/v1/auth", &identity),
            ("/api/v1/drive", &drive),
            ("/api/v1/drive/special", &special),
        ],
        None,
    );
    let token = gw.token();

    let res = gw
        .get("/api/v1/drive/home/entries?path=/", Some(&token))
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let body = res.json();
    assert_eq!(body["service"], "drive", "unix socket upstream");
    assert_eq!(body["path"], "/api/v1/drive/home/entries");
    assert_eq!(body["query"], "path=/");

    let res = gw.get("/api/v1/drive/special/x", Some(&token)).await;
    assert_eq!(res.json()["service"], "special", "longest prefix wins");

    let res = gw.get("/api/v1/auth/whatever", Some(&token)).await;
    assert_eq!(res.json()["service"], "identity");
}

#[tokio::test]
async fn prefix_must_match_a_whole_segment() {
    let drive = tcp_upstream("drive").await;
    let gw = gateway(vec![("/api/v1/drive", &drive)], None);
    let res = gw.get("/api/v1/drivex/steal", Some(&gw.token())).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(res.json()["code"], "not_found");
    assert_eq!(drive.hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn unauthenticated_requests_never_reach_services() {
    let drive = tcp_upstream("drive").await;
    let gw = gateway(vec![("/api/v1/drive", &drive)], None);

    for token in [None, Some("garbage")] {
        let res = gw.get("/api/v1/drive/home/entries", token).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED);
        assert_eq!(res.json()["code"], "unauthorized");
    }
    assert_eq!(drive.hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn public_paths_pass_without_a_token() {
    let identity = tcp_upstream("identity").await;
    let gw = gateway(vec![("/api/v1/auth", &identity)], None);
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/login");
    let res = gw.send(req, Body::from("{}")).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["bodyLen"], 2);
    // But not other identity paths.
    assert_eq!(
        gw.get("/api/v1/auth/logout", None).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn forwards_auth_request_id_and_forwarding_headers() {
    let drive = tcp_upstream("drive").await;
    let gw = gateway(vec![("/api/v1/drive", &drive)], None);
    let token = gw.token();
    let req = Request::builder()
        .uri("/api/v1/drive/x")
        .header("authorization", format!("Bearer {token}"))
        .header("host", "home.local")
        .header("x-forwarded-for", "1.2.3.4") // spoofed by the client
        .header("connection", "keep-alive, x-secret-hop")
        .header("x-secret-hop", "should not be forwarded");
    let res = gw.send(req, Body::empty()).await;
    assert_eq!(res.status, StatusCode::OK);
    let echoed = res.json();
    let headers = &echoed["headers"];
    assert_eq!(headers["authorization"], format!("Bearer {token}"));
    assert_eq!(
        headers["x-forwarded-for"], "203.0.113.7",
        "client IP, not the spoofed one"
    );
    assert_eq!(headers["x-forwarded-proto"], "http");
    assert_eq!(headers["x-forwarded-host"], "home.local");
    assert!(headers.get("x-secret-hop").is_none());
    // The request id the upstream saw is the one the client gets back.
    assert_eq!(
        headers["x-request-id"].as_str().unwrap(),
        res.headers["x-request-id"].to_str().unwrap()
    );
}

#[tokio::test]
async fn streams_large_bodies_both_ways() {
    let drive = tcp_upstream("drive").await;
    let gw = gateway(vec![("/api/v1/drive", &drive)], None);
    let data: Vec<u8> = (0..8 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
    let req = Request::builder()
        .method(Method::PUT)
        .uri("/api/v1/drive/echo-body")
        .header("authorization", format!("Bearer {}", gw.token()));
    let res = gw.send(req, Body::from(data.clone())).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.bytes.len(), data.len());
    assert!(res.bytes == data);
}

#[tokio::test]
async fn upstream_down_is_503() {
    // Nothing listens on port 1.
    let dead = common::Upstream {
        listen: hs_core::serve::Listen::Tcp("127.0.0.1:1".parse().unwrap()),
        hits: Default::default(),
    };
    let gw = gateway(vec![("/api/v1/drive", &dead)], None);
    let res = gw.get("/api/v1/drive/x", Some(&gw.token())).await;
    assert_eq!(res.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(res.json()["code"], "unavailable");
    assert!(res.json()["requestId"].is_string());
}

#[tokio::test]
async fn unknown_api_path_is_json_404() {
    let gw = gateway(vec![], None);
    let res = gw.get("/api/v1/nothing", None).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(res.json()["code"], "not_found");
}

#[tokio::test]
async fn login_is_rate_limited_per_client() {
    let identity = tcp_upstream("identity").await;
    let gw = gateway_with_limits(
        vec![("/api/v1/auth", &identity)],
        None,
        RateLimitConfig {
            logins_per_min: 1.0,
            login_burst: 3.0,
            ..RateLimitConfig::default()
        },
    );
    let login = || {
        Request::builder()
            .method(Method::POST)
            .uri("/api/v1/auth/login")
    };
    for _ in 0..3 {
        assert_eq!(gw.send(login(), Body::empty()).await.status, StatusCode::OK);
    }
    let res = gw.send(login(), Body::empty()).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(res.json()["code"], "rate_limited");
    let retry: u64 = res.headers["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=60).contains(&retry), "{retry}");
    assert_eq!(identity.hits.load(Ordering::SeqCst), 3);

    // Another client is unaffected.
    let res = gw.send_from("198.51.100.1:1", login(), Body::empty()).await;
    assert_eq!(res.status, StatusCode::OK);
}

#[tokio::test]
async fn health_check() {
    let gw = gateway(vec![], None);
    let res = gw.get("/healthz", None).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.bytes, b"ok");
}

#[tokio::test]
async fn share_links_pass_without_a_token() {
    let drive = tcp_upstream("drive").await;
    let gw = gateway(vec![("/api/v1/drive", &drive)], None);
    let res = gw
        .get("/api/v1/drive/public/AbCdEf/content?path=/", None)
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["path"], "/api/v1/drive/public/AbCdEf/content");
    // The prefix is matched as a whole segment.
    for path in [
        "/api/v1/drive/publicity/x",
        "/api/v1/drive/public",
        "/api/v1/drive/home/entries",
    ] {
        assert_eq!(
            gw.get(path, None).await.status,
            StatusCode::UNAUTHORIZED,
            "{path}"
        );
    }
}

#[tokio::test]
async fn pairing_start_is_public_and_rate_limited_like_login() {
    let identity = tcp_upstream("identity").await;
    let gw = gateway_with_limits(
        vec![("/api/v1/auth", &identity)],
        None,
        RateLimitConfig {
            logins_per_min: 1.0,
            login_burst: 2.0,
            ..RateLimitConfig::default()
        },
    );
    let start = || {
        Request::builder()
            .method(Method::POST)
            .uri("/api/v1/auth/pair/start")
    };
    assert_eq!(gw.send(start(), Body::empty()).await.status, StatusCode::OK);
    assert_eq!(gw.send(start(), Body::empty()).await.status, StatusCode::OK);
    assert_eq!(
        gw.send(start(), Body::empty()).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
    // Polling is public too, under the normal limit; approving needs a token.
    let poll = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/pair/poll");
    assert_eq!(gw.send(poll, Body::empty()).await.status, StatusCode::OK);
    let approve = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/pair/approve");
    assert_eq!(
        gw.send(approve, Body::empty()).await.status,
        StatusCode::UNAUTHORIZED
    );
}
