use std::{net::SocketAddr, time::Duration};

use anyhow::Context;
use hs_gateway::Config;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    hs_core::telemetry::init("gateway");
    let config: Config = hs_core::load_config("gateway")?;
    let state = hs_gateway::init(&config)?;
    let app = hs_gateway::router(state).into_make_service_with_connect_info::<SocketAddr>();

    match &config.tls {
        Some(tls) => {
            let rustls =
                axum_server::tls_rustls::RustlsConfig::from_pem_file(&tls.cert_path, &tls.key_path)
                    .await
                    .context("loading TLS certificate")?;
            let handle = axum_server::Handle::new();
            let shutdown = handle.clone();
            tokio::spawn(async move {
                hs_core::serve::shutdown_signal().await;
                shutdown.graceful_shutdown(Some(Duration::from_secs(10)));
            });
            let bound = handle.clone();
            tokio::spawn(async move {
                if bound.listening().await.is_some() {
                    hs_core::systemd::notify_ready();
                }
            });
            tracing::info!(listen = %config.listen, "listening (https)");
            axum_server::bind_rustls(config.listen, rustls)
                .handle(handle)
                .serve(app)
                .await?;
        }
        None => {
            tracing::warn!(listen = %config.listen, "listening over plain HTTP (no TLS configured)");
            let listener = tokio::net::TcpListener::bind(config.listen)
                .await
                .with_context(|| format!("binding {}", config.listen))?;
            hs_core::systemd::notify_ready();
            axum::serve(listener, app)
                .with_graceful_shutdown(hs_core::serve::shutdown_signal())
                .await?;
        }
    }
    Ok(())
}
