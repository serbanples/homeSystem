//! Readiness notification for systemd `Type=notify` units (the `sd_notify` protocol).
//!
//! Services report `READY=1` once they are listening, so units ordered after them
//! (e.g. the gateway after identity) start only when they can actually be reached,
//! and after identity has published its token keys. Outside systemd
//! (`NOTIFY_SOCKET` unset) this does nothing.

use std::os::unix::net::UnixDatagram;

use anyhow::Context;

/// Tell the service manager this service is ready. Errors are logged, not
/// returned: a failed notification must not take the service down (systemd
/// times the unit out on its own if it never hears back).
pub fn notify_ready() {
    let Some(socket) = std::env::var_os("NOTIFY_SOCKET") else {
        return;
    };
    let socket = socket.to_string_lossy();
    match notify(&socket, "READY=1") {
        Ok(()) => tracing::debug!("notified systemd: ready"),
        Err(err) => {
            tracing::warn!(error = %format!("{err:#}"), "systemd readiness notification failed")
        }
    }
}

/// Send `state` (newline-separated `KEY=VALUE` assignments) to the notification
/// socket at `socket`: a filesystem path, or `@name` for a Linux abstract socket.
pub fn notify(socket: &str, state: &str) -> anyhow::Result<()> {
    let sock = UnixDatagram::unbound().context("creating notification socket")?;
    match socket.strip_prefix('@') {
        Some(name) => send_abstract(&sock, name, state),
        None => sock
            .send_to(state.as_bytes(), socket)
            .map(drop)
            .with_context(|| format!("sending to {socket}")),
    }
}

#[cfg(target_os = "linux")]
fn send_abstract(sock: &UnixDatagram, name: &str, state: &str) -> anyhow::Result<()> {
    use std::os::{linux::net::SocketAddrExt, unix::net::SocketAddr};
    let addr = SocketAddr::from_abstract_name(name.as_bytes())?;
    sock.send_to_addr(state.as_bytes(), &addr)
        .with_context(|| format!("sending to abstract socket @{name}"))?;
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn send_abstract(_: &UnixDatagram, name: &str, _: &str) -> anyhow::Result<()> {
    anyhow::bail!("abstract socket @{name} is only supported on Linux")
}
