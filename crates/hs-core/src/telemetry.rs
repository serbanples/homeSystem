//! Logging/tracing setup shared by all services.
//!
//! - Filter: `RUST_LOG` (default `info`).
//! - Format: `HS_LOG_FORMAT=json` for journald/log shipping, otherwise human-readable.

use tracing_subscriber::{fmt, prelude::*, EnvFilter};

/// Install the global tracing subscriber. Call once at the top of `main`.
pub fn init(service: &str) {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let json = std::env::var("HS_LOG_FORMAT").is_ok_and(|v| v.eq_ignore_ascii_case("json"));

    let registry = tracing_subscriber::registry().with(filter);
    let result = if json {
        registry
            .with(fmt::layer().json().with_current_span(false))
            .try_init()
    } else {
        registry.with(fmt::layer()).try_init()
    };

    match result {
        Ok(()) => tracing::info!(
            service,
            version = env!("CARGO_PKG_VERSION"),
            "telemetry initialised"
        ),
        Err(_) => tracing::debug!(service, "telemetry already initialised"),
    }
}
