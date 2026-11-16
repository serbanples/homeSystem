# homeSystem

A self-hosted home server: personal drive, movie and music streaming, and a plugin API for more apps, reachable from browsers, phones and TVs at home or away (via a cloud relay). Rust services on a NixOS-based OS image.

**Status:** milestone 2: login and a personal/shared drive work end to end in the browser. See the [milestones](https://github.com/serbanples/homeSystem/milestones) and [`docs/architecture.md`](docs/architecture.md).

## Quick start (development)

Needs Rust (pinned in `rust-toolchain.toml`, installed automatically by rustup) and Node 22.

```sh
scripts/dev.sh --build-web
```

Open http://127.0.0.1:8080 and sign in as `admin` / `homesystem-dev`. State lives in `.dev/`; delete it to start over.

## Layout

| Path | What |
|---|---|
| `crates/hs-gateway` | Single entry point: routing, TLS, auth pre-check, rate limits, serves the web app |
| `crates/hs-identity` | Users, device sessions, login, access tokens |
| `crates/hs-drive` | Personal (`home`) and `shared` file storage |
| `crates/hs-core`, `crates/hs-api-types` | Shared service plumbing and the public API contract |
| `api/openapi-v1.json` | Generated API spec (`cargo xtask openapi`) |
| `clients/packages/api-client` | Typed TypeScript client generated from the spec |
| `clients/web` | React web app |

## Checks

There is no hosted CI; run `scripts/check.sh` (add `--e2e` for browser tests) before pushing.
