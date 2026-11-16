//! Forwarding a request to an upstream service over TCP or a Unix socket, with
//! bodies streamed in both directions.

use std::{net::IpAddr, time::Duration};

use axum::{
    body::Body,
    extract::Request,
    http::{
        header::{self, HeaderName},
        HeaderMap, HeaderValue,
    },
    response::Response,
};
use hs_core::{serve::Listen, AppError};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// Headers that describe a single connection and must not be forwarded (RFC 9110 §7.6.1).
const HOP_BY_HOP: [HeaderName; 8] = [
    header::CONNECTION,
    HeaderName::from_static("keep-alive"),
    header::PROXY_AUTHENTICATE,
    header::PROXY_AUTHORIZATION,
    header::TE,
    header::TRAILER,
    header::TRANSFER_ENCODING,
    header::UPGRADE,
];

pub struct ClientInfo {
    pub ip: IpAddr,
    pub https: bool,
}

pub async fn forward(
    mut req: Request,
    upstream: &Listen,
    client: &ClientInfo,
) -> Result<Response, AppError> {
    let host = req.headers().get(header::HOST).cloned();
    strip_hop_by_hop(req.headers_mut());
    let headers = req.headers_mut();
    // Replace (never append to) client-supplied forwarding headers.
    headers.insert(
        HeaderName::from_static("x-forwarded-for"),
        HeaderValue::from_str(&client.ip.to_string()).expect("ip is a valid header"),
    );
    headers.insert(
        HeaderName::from_static("x-forwarded-proto"),
        HeaderValue::from_static(if client.https { "https" } else { "http" }),
    );
    match host {
        Some(host) => headers.insert(HeaderName::from_static("x-forwarded-host"), host),
        None => headers.remove(HeaderName::from_static("x-forwarded-host")),
    };
    // hyper's http1 client wants an origin-form URI (path + query).
    let path = req
        .uri()
        .path_and_query()
        .map_or("/", |pq| pq.as_str())
        .to_owned();
    *req.uri_mut() = path.parse().map_err(AppError::internal)?;

    let mut response = match upstream {
        Listen::Tcp(addr) => {
            let stream = connect(tokio::net::TcpStream::connect(addr), upstream).await?;
            stream.set_nodelay(true).ok();
            send(stream, req, upstream).await?
        }
        Listen::Unix(path) => {
            let stream = connect(tokio::net::UnixStream::connect(path), upstream).await?;
            send(stream, req, upstream).await?
        }
    };
    strip_hop_by_hop(response.headers_mut());
    Ok(response)
}

async fn connect<S>(
    fut: impl std::future::Future<Output = std::io::Result<S>>,
    upstream: &Listen,
) -> Result<S, AppError> {
    match tokio::time::timeout(CONNECT_TIMEOUT, fut).await {
        Ok(Ok(stream)) => Ok(stream),
        Ok(Err(e)) => Err(unavailable(upstream, &e)),
        Err(_) => Err(unavailable(upstream, &"connect timed out")),
    }
}

async fn send<S>(stream: S, req: Request, upstream: &Listen) -> Result<Response, AppError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|e| unavailable(upstream, &e))?;
    tokio::spawn(async move {
        if let Err(e) = conn.await {
            tracing::debug!(error = %e, "upstream connection ended with error");
        }
    });
    let response = sender
        .send_request(req)
        .await
        .map_err(|e| unavailable(upstream, &e))?;
    Ok(response.map(Body::new))
}

fn strip_hop_by_hop(headers: &mut HeaderMap) {
    // Headers named in `Connection` are hop-by-hop too.
    let named: Vec<HeaderName> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|name| HeaderName::from_bytes(name.trim().as_bytes()).ok())
        .collect();
    for name in named.iter().chain(HOP_BY_HOP.iter()) {
        headers.remove(name);
    }
}

fn unavailable(upstream: &Listen, err: &dyn std::fmt::Display) -> AppError {
    tracing::warn!(%upstream, error = %err, "upstream unavailable");
    AppError::new(
        hs_api_types::v1::ErrorCode::Unavailable,
        "service temporarily unavailable",
    )
}
