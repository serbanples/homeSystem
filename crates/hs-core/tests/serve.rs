// `figment::Jail::expect_with` closures must return figment's (large) error type.
#![allow(clippy::result_large_err)]

use std::net::SocketAddr;

use hs_core::{load_config, serve::Listen};
use serde::{Deserialize, Serialize};

#[test]
fn parses_tcp_and_unix() {
    assert_eq!(
        "127.0.0.1:8080".parse::<Listen>().unwrap(),
        Listen::Tcp("127.0.0.1:8080".parse().unwrap())
    );
    assert_eq!(
        "unix:/run/x.sock".parse::<Listen>().unwrap(),
        Listen::Unix("/run/x.sock".into())
    );
    for bad in ["", "unix:", "localhost", "8080", "tcp://1.2.3.4:5"] {
        assert!(bad.parse::<Listen>().is_err(), "{bad:?}");
    }
}

#[test]
fn display_round_trips() {
    for s in [
        "127.0.0.1:8080",
        "[::1]:443",
        "unix:/run/homesystem/drive.sock",
    ] {
        assert_eq!(s.parse::<Listen>().unwrap().to_string(), s);
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
struct Svc {
    listen: Listen,
}

impl Default for Svc {
    fn default() -> Self {
        Self {
            listen: Listen::Tcp(SocketAddr::from(([127, 0, 0, 1], 8081))),
        }
    }
}

/// Regression: with `{ tcp = .. }` tables, an env override to a unix socket was
/// merged into the TCP default and silently ignored.
#[test]
fn env_override_switches_tcp_default_to_unix() {
    figment::Jail::expect_with(|jail| {
        let dir = jail.directory().to_path_buf();
        jail.set_env("HS_CONFIG_DIR", dir.display());
        jail.set_env("HS_SVC__LISTEN", "unix:/tmp/svc.sock");
        let cfg: Svc = load_config("svc").unwrap();
        assert_eq!(cfg.listen, Listen::Unix("/tmp/svc.sock".into()));
        Ok(())
    });
}

#[test]
fn toml_file_value_is_used() {
    figment::Jail::expect_with(|jail| {
        let dir = jail.directory().to_path_buf();
        jail.set_env("HS_CONFIG_DIR", dir.display());
        jail.create_file("svc.toml", "listen = \"unix:/run/svc.sock\"\n")?;
        let cfg: Svc = load_config("svc").unwrap();
        assert_eq!(cfg.listen, Listen::Unix("/run/svc.sock".into()));
        Ok(())
    });
}
