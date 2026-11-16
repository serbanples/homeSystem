//! Repo automation. Run via the cargo alias: `cargo xtask <task>`.
//!
//! Tasks:
//! - `openapi [--check]`: write the merged v1 OpenAPI spec to `api/openapi-v1.json`;
//!   with `--check`, fail instead if the committed file is out of date.

use std::{fs, path::PathBuf, process::ExitCode};

use anyhow::{bail, Context, Result};

const SPEC_PATH: &str = "api/openapi-v1.json";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["openapi"] => openapi(false),
        ["openapi", "--check"] => openapi(true),
        _ => bail!("usage: cargo xtask openapi [--check]"),
    }
}

/// Repo root (xtask lives in `crates/xtask`).
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The full v1 document: base doc plus every service's paths.
///
/// Each service merges its document here as it lands, e.g.
/// `doc.merge(hs_identity::openapi());`
fn v1_spec() -> utoipa::openapi::OpenApi {
    let mut doc = hs_api_types::v1::openapi();
    doc.merge(hs_identity::openapi());
    doc.merge(hs_drive::openapi());
    doc
}

fn openapi(check: bool) -> Result<()> {
    let mut rendered = serde_json::to_string_pretty(&v1_spec())?;
    rendered.push('\n');
    let path = repo_root().join(SPEC_PATH);

    if check {
        let committed = fs::read_to_string(&path).unwrap_or_default();
        if committed != rendered {
            bail!("{SPEC_PATH} is out of date; run `cargo xtask openapi` and commit the result");
        }
        println!("{SPEC_PATH} is up to date");
    } else {
        fs::create_dir_all(path.parent().expect("spec path has a parent"))?;
        fs::write(&path, rendered).with_context(|| format!("writing {SPEC_PATH}"))?;
        println!("wrote {SPEC_PATH}");
    }
    Ok(())
}
