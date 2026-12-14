# homeSystem

**A self-hosted home server you own end to end:** a personal and household drive today, and movie/music streaming, a plugin platform for third-party apps, and secure remote access through a cloud relay on the roadmap. Rust microservices behind a single gateway, a typed OpenAPI contract, and a React client, packaged for a NixOS-based OS image.

![Rust](https://img.shields.io/badge/Rust-axum%20·%20tokio%20·%20sqlx-b7410e)
![TypeScript](https://img.shields.io/badge/TypeScript-React%20·%20Vite-3178c6)
![NATS](https://img.shields.io/badge/events-NATS%20JetStream-27aae1)
![Nix](https://img.shields.io/badge/build-Nix%20flake-5277c3)

> **Status:** milestones 1 and 2 of 9 are done: login, device pairing and the personal/shared drive work end to end in the browser. Milestone 3 (the NixOS module and OS image) has started. See [`docs/architecture.md`](docs/architecture.md) for the full design and the [milestones](https://github.com/serbanples/homeSystem/milestones) for progress.

---

## What works today

**Identity and sessions** (`hs-identity`)
- Username/password login with **Argon2id** password hashing.
- Short-lived **Ed25519-signed JWT** access tokens plus **single-use rotating refresh tokens**. Replaying an old refresh token revokes the whole session.
- **Key rotation**: keys carry a `kid`, and verifiers accept every key in the published set.
- **Device pairing for TVs and phones** without typing a password on the device. This follows the OAuth device-authorization flow (RFC 8628): the device shows a short code or QR code, a signed-in user approves it, and the device polls for its own session.
- Per-device session list with remote logout. Changing a password logs out your other devices.
- Admin user management: create, disable, reset or delete users, with role checks.

**Drive** (`hs-drive`)
- A private `home` space per user and a household `shared` space, stored as plain files on disk.
- **Resumable uploads using the [tus](https://tus.io) protocol** for large files, plus simple `PUT` for small ones.
- Downloads with HTTP `Range` (seeking, resuming) and conditional requests.
- Folders, move and rename, **trash with restore** (missing parent folders are recreated), and permanent delete.
- **Public share links** for files or folders, with expiry and revocation. Browsing, downloads and thumbnails work without an account.
- **Thumbnails for images and videos**: generated in the background from a `file.created` event, or on demand. Images are decoded with the `image` crate (respecting EXIF orientation); videos and HEIC go through ffmpeg. Thumbnails are cached by inode, mtime and size, so renames keep them and edits regenerate them.
- **Path-traversal-safe by construction**: every client path is validated lexically and then resolved symlink-safely, so a request can never escape its space. Dedicated security tests cover this.

**Gateway** (`hs-gateway`)
- The single entry point: routes `/api/v1/*` to services over Unix sockets, serves the web app, and terminates TLS (rustls).
- Per-client **token-bucket rate limiting**.
- Services **verify tokens themselves**; nothing trusts identity headers set by the gateway.

**Web client** (`clients/web`)
- React + Vite. Pages for login, drive, trash, share links, public shares, devices and pairing.
- Uses a **TypeScript API client generated from the OpenAPI spec**. The client handles token storage, proactive refresh and a *single-flight* refresh rule, because refresh tokens are single-use and parallel refreshes would revoke the session.

## Architecture

```mermaid
flowchart LR
    subgraph Clients
        W[Web app<br/>React]
        M[Phone / TV apps<br/><i>planned</i>]
    end

    subgraph Home server
        G[hs-gateway<br/>TLS · routing · rate limits]
        I[hs-identity<br/>users · sessions · pairing]
        D[hs-drive<br/>files · uploads · shares · thumbnails]
        N[(NATS JetStream<br/>event bus)]
        S1[(SQLite)]
        S2[(SQLite)]
        FS[(Files on disk)]
    end

    R[Cloud relay<br/><i>planned</i>]

    W -->|HTTPS /api/v1| G
    M -.->|LAN or relay| R -.-> G
    G -->|Unix socket| I
    G -->|Unix socket| D
    I --- S1
    D --- S2
    D --- FS
    D -->|file.created| N -->|durable consumer| D
    I -.->|public key set| D
```

Main design decisions:

| Decision | Why |
|---|---|
| **One versioned API (`/api/v1`) for everything** | First-party clients, core services and future third-party apps all use the same contract. Breaking changes go into a `v2` served alongside it. |
| **OpenAPI generated from Rust types** (`utoipa`) | `hs-api-types` is the single source of truth. `cargo xtask openapi` merges each service's document into [`api/openapi-v1.json`](api/openapi-v1.json), and the TS client is generated from it. The check script fails if the spec is stale. |
| **One SQLite database per service** | Services stay independent. WAL mode, foreign keys, `sqlx` migrations, and in-memory databases in tests. |
| **Durable events over NATS JetStream** | A service that was down catches up on restart. Events are published only after the change is on disk, and a bus outage never fails a request. Without a NATS URL, an in-process bus is used for dev and tests. |
| **Consistent errors and pagination** | Every error is `ApiError { code, message, requestId?, fields? }`. Every list uses cursor pagination (`Page<T>`). |
| **Layered config** | Defaults, then `/etc/homesystem/<service>.toml` (rendered by the NixOS module), then `HS_<SERVICE>__<KEY>` environment variables. |
| **`unsafe_code` forbidden** across the workspace; clippy warnings are errors. | |

## Roadmap

One GitHub milestone per stage, one issue per feature.

| # | Milestone | State |
|---|---|---|
| 1 | Scaffolding: Nix dev shell, Cargo and pnpm workspaces, local check script | ✅ done |
| 2 | **Core backend + web MVP**: gateway, identity, drive, OpenAPI, generated TS client, web app | ✅ done |
| 3 | OS image + first boot: NixOS module, installer ISO, setup wizard, branded boot screen | in progress |
| 4 | Media streaming: library scan, metadata, HLS transcoding (VAAPI/QSV), movie and music players | planned |
| 5 | Cloud relay + status: accounts, server claim, status, ACME certificates, QUIC relay tunnel | planned |
| 6 | Direct connectivity: UPnP/PCP/IPv6 with dial-back verification, then QUIC hole punching | planned |
| 7 | App platform: third-party apps as OCI containers (podman) with a manifest, scoped tokens and SDKs | planned |
| 8 | Mobile + TV apps: React Native for phones and TVs | planned |
| 9 | Hardening: btrfs snapshot backups, update/rollback, metrics, security review | planned |

**Remote access plan:** clients try LAN, then a direct public port, then hole-punched QUIC, and finally the relay. The relay forwards by SNI only, so TLS stays end to end and the cloud never sees your files. Traffic only goes through the cloud when nothing else works. Details are in [`docs/architecture.md`](docs/architecture.md#remote-connectivity-direct-first-relay-as-fallback).

## Quick start

Requirements: Rust (the version in `rust-toolchain.toml` is installed automatically by rustup) and Node 22. `nats-server` and `ffmpeg` are optional; `nix develop` provides everything.

```sh
scripts/dev.sh --build-web
```

Open <http://127.0.0.1:8080> and sign in as `admin` / `homesystem-dev` (local development only). State lives in `.dev/`; delete it to start over.

For hot-reloading UI work, also run:

```sh
pnpm --filter @homesystem/web dev   # http://localhost:5173, proxies /api to the gateway
```

## Repository layout

| Path | What |
|---|---|
| `crates/hs-gateway` | Entry point: routing, TLS, rate limits, serves the web app |
| `crates/hs-identity` | Users, device sessions, pairing, token issuing |
| `crates/hs-drive` | File storage, resumable uploads, trash, shares, thumbnails |
| `crates/hs-core` | Shared plumbing: config, errors, auth, SQLite, events, HTTP middleware, telemetry |
| `crates/hs-api-types` | The public API contract (wire types and OpenAPI schemas) |
| `crates/xtask` | Generates and checks `api/openapi-v1.json` |
| `clients/packages/api-client` | Typed TypeScript client generated from the spec |
| `clients/web` | React web app |
| `docs/architecture.md` | Full system design and build plan |

## Testing

There is no hosted CI. Run every check locally before pushing:

```sh
scripts/check.sh            # rustfmt, clippy (-D warnings), cargo test, pnpm typecheck/lint/test, nix flake check
scripts/check.sh --no-nix   # skip the slow Nix step
scripts/check.sh --e2e      # also run Playwright browser tests against a real stack
```

- **133 Rust integration tests** in each crate's `tests/` directory, against the public API, with in-memory SQLite, temporary storage directories and a throwaway NATS server when one is installed. Coverage includes auth, pairing, uploads, shares, trash, thumbnails, rate limiting, proxying and path security. One more, a real 4 GiB upload, is opt-in (`-- --ignored`).
- **26 Vitest** unit tests for the API client and web app, plus a **Playwright** end-to-end smoke test.
- Tests are kept out of `src/` by convention, and the check script enforces it.

## How it is built

homeSystem is built with Claude Code in a spec-driven workflow. The design lives in [`docs/architecture.md`](docs/architecture.md); each milestone is split into GitHub issues, one per feature, and agents implement them one at a time on their own branches, following the conventions in [`CLAUDE.md`](CLAUDE.md) (tests outside `src/`, one API contract, shared service skeleton). Every change has to pass `scripts/check.sh` before it is merged.

## Tech stack

**Backend:** Rust, tokio, axum, tower, sqlx (SQLite), utoipa (OpenAPI), jsonwebtoken + ed25519-dalek, argon2, async-nats (JetStream), rustls, tracing, figment, image, ffmpeg
**Frontend:** TypeScript, React, Vite, openapi-typescript, Vitest, Playwright
**Build and infra:** Cargo workspace, pnpm workspace, Nix flakes, NixOS (planned image), podman (planned app platform)
