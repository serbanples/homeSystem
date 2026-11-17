//! Test helpers (feature `testing`): a throwaway NATS server.

use std::{
    net::TcpListener,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// A `nats-server -js` on a free local port with a temporary store; killed on drop.
pub struct NatsServer {
    child: Child,
    _store: tempfile::TempDir,
    pub url: String,
}

impl NatsServer {
    /// Start one, or `None` (with a note on stderr) when no `nats-server` binary is
    /// available. Set `HS_NATS_SERVER` to its path, or put it on `PATH` (the
    /// dev shell and the Nix build both do).
    pub fn start() -> Option<Self> {
        let binary = std::env::var_os("HS_NATS_SERVER")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("nats-server"));
        let port = TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("finding a free port")
            .port();
        let store = tempfile::tempdir().expect("creating NATS store dir");
        let child = match Command::new(&binary)
            .args(["-js", "-a", "127.0.0.1", "-p", &port.to_string(), "-sd"])
            .arg(store.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(e) => {
                eprintln!("skipping NATS test: can't run {}: {e}", binary.display());
                return None;
            }
        };
        let server = Self {
            child,
            _store: store,
            url: format!("nats://127.0.0.1:{port}"),
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(Instant::now() < deadline, "nats-server did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        Some(server)
    }
}

impl Drop for NatsServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
