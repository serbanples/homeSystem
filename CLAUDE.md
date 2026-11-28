# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

homeSystem is a self-hosted home server product: a NixOS-based OS image with a branded boot/setup flow, Rust services (gateway, identity, drive, media, app manager, cloud agent), a cloud relay + status service for remote access, and web / React Native (phone + TV) clients. Third-party apps plug in as OCI containers described by a manifest and talk to the same versioned `/api/v1` as first-party clients.

The full design (components, remote-connectivity path ladder LAN → direct → hole-punch → relay, plugin model, milestones) is in `docs/architecture.md`. Read it before starting a new feature.

## Workflow

- Work is tracked as GitHub milestones and issues (one issue per feature). Implement **one issue at a time**, explain the feature before building it, and reference the issue number in commits/PRs.
- Milestones are sequential; later ones assume earlier ones exist (e.g. clients rely on the OpenAPI-generated TS client from the core-backend milestone).

## Commands

There is no hosted CI. Before committing, run all checks locally:
```sh
scripts/check.sh            # rust fmt/clippy/test, pnpm install/typecheck/lint/test, nix flake check
scripts/check.sh --no-nix   # skip the slow nix step
scripts/check.sh --e2e      # also run the Playwright browser tests against a real stack
```

Run the whole system locally (identity + drive on Unix sockets behind the gateway; state in `.dev/`, first run creates `admin` / `homesystem-dev`):
```sh
scripts/dev.sh --build-web                 # http://127.0.0.1:8080
pnpm --filter @homesystem/web dev          # optional: hot-reload UI on :5173, proxies /api to :8080
```
Nix runs natively if installed, otherwise inside a `nixos/nix` Docker container. Nix only sees git-tracked files, so `git add` new files first.

Rust (workspace at repo root, toolchain pinned in `rust-toolchain.toml`):
```sh
cargo build --workspace
cargo clippy --workspace --all-targets -- -D warnings   # warnings are errors in check.sh
cargo fmt --all
cargo test --workspace
cargo test -p hs-core config::tests::layers_defaults_file_and_env   # single test
cargo xtask openapi            # regenerate api/openapi-v1.json after changing API types/handlers
cargo xtask openapi --check    # fails if the committed spec is stale (run by check.sh)
```

Nix (not installed on every dev machine; check.sh falls back to Docker):
```sh
nix develop          # dev shell: Rust toolchain, node 22, pnpm, ffmpeg, nats-server, sqlx-cli (+podman on Linux)
nix build            # builds all workspace binaries (also runs cargo tests)
nix build .#homesystem-web                        # web client as static files
nix build .#checks.aarch64-linux.nixos-module -L  # one VM test (x86_64-linux on Intel/AMD)
nix flake check      # package build (runs cargo tests) + rustfmt check + nixosTest VMs (Linux)
```
VM tests need KVM to be fast; check.sh's Docker fallback has none, so QEMU emulates (minutes, not seconds). After changing client dependencies, update the `fetchPnpmDeps` hash in `flake.nix` (set it to `lib.fakeHash`, build `.#homesystem-web`, copy the hash from the error).
`flake.lock` is generated on the first `nix` invocation and should be committed.

Clients (pnpm workspace: `clients/web`, `clients/mobile`, `clients/packages/*`; pnpm is pinned in `package.json`, run it as `npx pnpm@9.15.0` if not installed): `pnpm install`, then `pnpm build|lint|test|typecheck` at the root runs across all packages.
```sh
pnpm --filter @homesystem/api-client generate   # regenerate TS types after `cargo xtask openapi`
pnpm --filter @homesystem/api-client test -- -t "refreshes once"   # single vitest test by name
```
TypeScript is pinned to 5.9 (openapi-typescript doesn't support TS 7 yet).

## Conventions

- **Tests are separated from source code, in every crate and package.** Rust tests go in `<crate>/tests/*.rs` (integration-style, exercising the public API), never inline `#[cfg(test)] mod tests` in `src/`. Client tests go in `<package>/tests/`, never `*.test.ts(x)` next to source files. If something needs testing but isn't public, expose it deliberately (e.g. a `pub` function in a well-named module) rather than testing privately. `scripts/check.sh` fails if tests appear under `src/`.
- Add dependencies to `[workspace.dependencies]` in the root `Cargo.toml` and reference them with `foo.workspace = true` in crates; crates opt into shared lints with `[lints] workspace = true` (`unsafe_code` is forbidden by default).
- Every service loads config via `hs_core::load_config::<T>("<service>")`: `T::default()` → `$HS_CONFIG_DIR/<service>.toml` (default `/etc/homesystem`) → env `HS_<SERVICE>__<KEY>` with `__` for nesting. The NixOS module renders the TOML files from `services.homesystem.<service>.settings`; env vars are for dev overrides.
- The public API contract lives in `hs-api-types` (`v1` module): all wire types derive `utoipa::ToSchema`, use camelCase JSON, and omit absent optionals (`skip_serializing_if` + `#[schema(nullable = false)]`) instead of sending `null`. Errors are always `ApiError { code: ErrorCode, message, requestId?, fields? }`; list endpoints take `PageQuery` and return `Page<T>` (cursor pagination). Each service exposes its own `utoipa` document, merged in `crates/xtask` (`v1_spec`) into the committed `api/openapi-v1.json`, which the TS client (`@homesystem/api-client`) is generated from. Schemas used only as path/query parameters must be listed in `BaseDoc`'s `components(schemas(..))`; `cargo xtask openapi` fails on dangling `$ref`s. Clients use `createApi()` from that package: it owns token storage, proactive refresh and the single-flight refresh rule (refresh tokens are single-use; parallel refreshes would revoke the session).
- Service skeleton (all from `hs-core`): handlers return `AppResult<T>` (`AppError::not_found(..)` etc.; `?` on internal errors gives a generic 500 with the cause only in logs); use `ApiJson`/`ApiQuery`/`ApiPath` instead of axum's extractors so rejections use the API error format; wrap the router in `http::with_common_layers` (request ids, tracing, JSON 404/panic handling); run with `serve::serve(router, &listen)` where `listen` is a string: `"127.0.0.1:8081"` or `"unix:/run/homesystem/x.sock"` (env: `HS_DRIVE__LISTEN=unix:/tmp/drive.sock`). Config values that pick a variant must be plain strings, not tables, or layered overrides get merged into the defaults instead of replacing them.
- Auth: `hs-identity` signs Ed25519 JWTs (`auth::TokenIssuer`) and publishes `auth::PublicKeySet` as a JSON file; every service verifies tokens itself with `auth::TokenVerifier` via the `AuthUser` extractor (state must provide `Arc<TokenVerifier>` through `FromRef`). Nothing trusts identity headers set by the gateway.
- Storage: one SQLite file per service via `db::open_sqlite` (WAL, foreign keys), migrations in `<crate>/migrations/` run with `sqlx::migrate!()`. Use runtime `sqlx::query*` functions, not the compile-time `query!` macros (no `DATABASE_URL` needed to build). Tests use `db::open_sqlite_memory()`.
- Events between services: `hs_core::events`. An event is a serde type implementing `Event` with a fixed `SUBJECT` (`hs.<service>.<noun>.<verb>`; drive's live in `events::drive`). `EventBus::from_config(&config.events)` connects to NATS JetStream when `[events] url` is set (stream `HOMESYSTEM`, durable consumers: `bus.subscribe::<E>("<service>-<purpose>")`, ack each `Delivery`), else uses an in-process bus (dev/tests). Publish after the change is done, with `publish_or_log` so a bus outage never fails a request. Tests that need a real broker use `hs_core::testing::NatsServer::start()` (feature `testing`; returns `None` and skips if `nats-server` isn't installed; the Nix build provides it).
- Every service calls `hs_core::telemetry::init("<service>")` first; `RUST_LOG` filters, `HS_LOG_FORMAT=json` for structured logs.
- OS: `os/modules/homesystem.nix` (`services.homesystem`, exported as `nixosModules.default`) runs each service as a `Type=notify` systemd unit: `serve::serve` reports ready via `hs_core::systemd` once listening, so a service that serves some other way must call `systemd::notify_ready()` itself (the gateway does). Each service has its own system user in the `homesystem` group, a private (0700) state dir, and a group-readable `/run/homesystem/<service>/` for its socket; identity publishes the token public keys there. A new service needs a user, unit, socket route in the gateway settings and a check in `os/tests/`. VM tests live in `os/tests/` and are wired into `checks` in `flake.nix`.
