// `figment::Jail::expect_with` closures must return figment's (large) error type.
#![allow(clippy::result_large_err)]

use hs_core::load_config;
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
struct Listen {
    host: String,
    port: u16,
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
struct TestConfig {
    name: String,
    listen: Listen,
}

/// Point `HS_CONFIG_DIR` at the jail's temp directory.
fn use_jail_dir(jail: &mut figment::Jail) {
    let dir = jail.directory().to_path_buf();
    jail.set_env("HS_CONFIG_DIR", dir.display());
}

#[test]
fn layers_defaults_file_and_env() {
    figment::Jail::expect_with(|jail| {
        use_jail_dir(jail);
        jail.create_file(
            "my-svc.toml",
            "name = \"from-file\"\n[listen]\nhost = \"0.0.0.0\"\nport = 1\n",
        )?;
        jail.set_env("HS_MY_SVC__LISTEN__PORT", "8443");

        let cfg: TestConfig = load_config("my-svc").expect("config loads");
        assert_eq!(
            cfg,
            TestConfig {
                name: "from-file".into(),
                listen: Listen {
                    host: "0.0.0.0".into(),
                    port: 8443,
                },
            }
        );
        Ok(())
    });
}

#[test]
fn missing_file_uses_defaults() {
    figment::Jail::expect_with(|jail| {
        use_jail_dir(jail);
        let cfg: TestConfig = load_config("absent").expect("defaults load");
        assert_eq!(cfg, TestConfig::default());
        Ok(())
    });
}

#[test]
fn bad_value_reports_service() {
    figment::Jail::expect_with(|jail| {
        use_jail_dir(jail);
        jail.set_env("HS_BAD__LISTEN__PORT", "not-a-port");
        let err = load_config::<TestConfig>("bad").unwrap_err();
        assert!(err.to_string().contains("`bad`"), "{err}");
        Ok(())
    });
}
