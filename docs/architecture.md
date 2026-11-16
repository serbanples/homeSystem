# homeSystem — Architecture & Build Plan

## Context
`homeSystem` is an empty repo (only `README.md` and a placeholder `CLAUDE.md`). Goal: a self-hosted home server product:
- A custom **NixOS-based** distribution with a branded boot/launch screen and a first-boot setup flow.
- Base **Rust services**: personal drive, movie streaming, music streaming.
- A versioned **public API** + **containerized app platform** so new apps can be plugged in later.
- **Clients**: web app, plus React Native apps for phones and TVs (Android/iOS, Android TV/tvOS).
- A **cloud component** that does two things only: **relay** remote traffic (streaming/uploads when away from home) and **status checks** (is my server online/healthy). Media and files never live in the cloud.

Decisions confirmed with the user: NixOS image · relay + status cloud · OCI-container apps with a manifest · Web + React Native clients.

---

## 1. System overview

```
 Phone / TV / Browser
   │  LAN: mDNS discovery → https://<server>.local (direct)
   │  Away: https://<server-id>.relay.<domain> ──► Cloud Relay ══(QUIC tunnel, outbound from home)══╗
   ▼                                                                                               ║
 ┌───────────────────────────── Home server (NixOS) ───────────────────────────────────────────────╨┐
 │  hs-gateway (TLS, auth, routing, OpenAPI)                                         hs-agent       │
 │     ├── hs-identity   users, devices, tokens, pairing                            (tunnel+heartbeat)│
 │     ├── hs-drive      files, resumable uploads, sharing, thumbnails                               │
 │     ├── hs-media      library scan, metadata, HLS transcode (movies + music)                      │
 │     ├── hs-apps       app manager: podman containers + manifests → routes/permissions             │
 │     └── /apps/<id>/*  → third-party app containers                                               │
 │  NATS (event bus) · SQLite per service · btrfs data pool · ffmpeg (VAAPI/QSV)                     │
 │  hs-setup + kiosk (first boot / HDMI screen) · Plymouth splash                                    │
 └──────────────────────────────────────────────────────────────────────────────────────────────────┘
 Cloud: hs-relay (SNI-passthrough relay) · hs-cloud-api (accounts, server claims, status, push, ACME DNS-01)
```

Key properties:
- **End-to-end TLS**: the home server holds its own cert for `<server-id>.relay.<domain>` (issued via ACME DNS-01 brokered by the cloud). The relay forwards by SNI and cannot read traffic.
- **Outbound only**: home server needs no port forwarding; `hs-agent` dials the relay over QUIC (`quinn`) and multiplexes inbound client streams.
- **One API for everyone**: first-party clients, core services and third-party apps all use the same versioned gateway API (`/api/v1`), described by OpenAPI, from which the TS client is generated.

## 2. Repository layout (monorepo)

```
flake.nix                  # single entry: dev shells, packages, NixOS modules, images, VM tests
crates/                    # Cargo workspace (server + cloud)
  hs-core/                 # shared: config, errors, tracing, auth token verification, db helpers
  hs-api-types/            # request/response types (serde + utoipa) → OpenAPI
  hs-gateway/  hs-identity/  hs-drive/  hs-media/  hs-apps/  hs-agent/  hs-setup/
  hs-relay/  hs-cloud-api/ # cloud side
  hs-app-sdk/              # Rust SDK for app authors (token exchange, API client, manifest types)
os/
  modules/                 # NixOS modules: services.homesystem.*, kiosk, plymouth theme, storage
  hosts/                   # image targets: x86_64 ISO installer, qcow2 VM, raspberry-pi (later)
  tests/                   # nixosTest end-to-end tests
clients/                   # pnpm workspace
  packages/api-client/     # generated from OpenAPI (orval/openapi-typescript)
  packages/core/           # shared logic: auth, server discovery/connection, player state
  web/                     # React + Vite web app (also served by the gateway; setup wizard UI)
  mobile/                  # React Native (react-native-tvos fork → phones + Android TV + tvOS)
apps-examples/hello-app/   # reference third-party app + manifest
docs/                      # API docs, app manifest spec, ADRs
```

## 3. Components

### Home server services (Rust: `tokio`, `axum`, `sqlx`/SQLite, `tracing`)
- **hs-gateway**: TLS termination (`rustls`), JWT verification, rate limits, routes `/api/v1/<service>/*` to services over Unix sockets, proxies `/apps/<id>/*` to app containers, serves the web client, aggregates OpenAPI.
- **hs-identity**: users and roles (admin/member/child), device registration, short-lived EdDSA JWT access tokens + refresh tokens, **QR/code pairing** for TVs and phones, scoped tokens for apps.
- **hs-drive**: per-user and shared folders on the btrfs pool, **tus** resumable uploads (key for remote and mobile), HTTP range downloads, share links, thumbnails, trash, btrfs snapshots for versioning. Emits `file.created` events.
- **hs-media**: watches library folders (and drive events), probes with ffprobe, fetches metadata (TMDB for movies/TV, MusicBrainz/Cover Art Archive for music), keeps watch progress per user, and streams by **direct play** when the client supports the codec, else **HLS** with on-the-fly ffmpeg transcode (hardware accelerated). Bitrate caps for remote/relayed sessions.
- **hs-apps**: installs and runs app containers through rootless **podman** (its REST API), validates manifests, assigns permissions, registers routes with the gateway, health-checks apps, handles updates and uninstall.
- **hs-agent**: keeps the QUIC tunnel to the relay open, sends **heartbeats with a status summary** (version, uptime, disk health/space, service health, last backup), and renews certs.
- **hs-setup**: first-boot mode. Serves the setup wizard on the LAN and drives the kiosk screen.
- **Infrastructure**: NATS (JetStream) for events between services, SQLite (WAL) per service for simple backups, Prometheus metrics endpoint per service.

### Plugin / app platform
- App = OCI image + `homesystem-app.toml` manifest:
  - `id`, `name`, `version`, `image`, `icon`
  - `http.port`, `routes` (mounted under `/apps/<id>/`)
  - `ui.entry` (web entry shown in the clients' app launcher, embedded via iframe)
  - `permissions` (e.g. `drive:read:/Photos`, `media:read`, `events:subscribe:file.*`, `network:outbound`)
  - `volumes`, `healthcheck`, `min_api_version`
- At runtime an app gets an app identity. It calls `/api/v1/*` with tokens limited to the permissions the user approved at install, and receives user context via gateway-injected headers. Apps can subscribe to events through a gateway WebSocket/SSE endpoint, never raw NATS.
- API versioning: `/api/v1` is stable; breaking changes go in `/api/v2`, and both run side by side.
- Deliver `hs-app-sdk` (Rust) plus a TS SDK in `clients/packages`, and `apps-examples/hello-app`.

### OS (NixOS)
- Single flake producing an **installer ISO** (x86_64 first, aarch64/RPi later) and a **qcow2 VM image** for development.
- `services.homesystem.*` NixOS module enables all services as systemd units with hardening (DynamicUser, ProtectSystem, etc.).
- **Launch screen**: custom Plymouth theme at boot. Then a `cage` (Wayland kiosk) + browser window on the HDMI output shows a status dashboard (setup QR code / URL before setup, then IP, health and active streams).
- **First-boot setup wizard** (web UI, reachable from the kiosk or from a phone via the QR code): language/time → create admin → choose and format data disks (btrfs, optional RAID1) → network → optional **claim with cloud account** (enables relay) → done.
- **Updates**: we publish flake releases plus a binary cache (e.g. Cachix/S3). The device does `nixos-rebuild switch` to a pinned release and automatically rolls back to the previous generation if health checks fail after the upgrade.

### Cloud (Rust, deployed as containers on a small VPS/Fly.io + Postgres)
- **hs-cloud-api**: user accounts, server **claim** (pairing code shown in setup), server registry, **status API** (`GET /servers/:id/status`, based on the last heartbeat plus an offline timeout), push notifications to phones when the server goes offline or a disk is degrading, ACME DNS-01 broker for `<server-id>.relay.<domain>`, client lookup ("which servers does my account own and how do I reach them").
- **hs-relay**: accepts agent QUIC tunnels (authenticated by a server key issued at claim), accepts client TLS on :443, routes by SNI to the right tunnel, and enforces per-server bandwidth limits and metering. Stateless, so it scales horizontally. Peer-to-peer hole punching is a later optimization.

### Remote connectivity: direct first, relay as fallback
The cloud handles **signaling** for every connection, but carries **traffic** only when nothing better works. Clients try these paths in order and use the first one that succeeds:

| # | Path | How it works | Clients |
|---|------|--------------|---------|
| 1 | **LAN** | mDNS / last-known IP | all |
| 2 | **Direct public** | hs-agent opens a port via UPnP-IGD/NAT-PMP/PCP, or uses a global IPv6 address with a firewall pinhole. The cloud **dials back to verify** the port is reachable, then publishes DNS `<id>.direct.<domain>` (A/AAAA). | all, including browsers |
| 3 | **Hole-punched QUIC** | The cloud acts as rendezvous: it learns both sides' public UDP endpoints (the server's over its existing tunnel, the client's via a STUN-style probe) and tells each side to send QUIC packets to the other at the same moment. Fails on symmetric NAT / some carrier-grade NAT (common on cellular), which is why IPv6 matters. | native apps only (browsers can't do this) |
| 4 | **Relay** | SNI-passthrough via hs-relay. Always works. | all |

- **Same security on every path**: one cert covering `<id>.relay.<domain>` and `<id>.direct.<domain>`, end-to-end TLS. Native clients also pin the server's public key from the cloud lookup.
- **Path 2 exposes the gateway to the internet**, so the gateway needs rate limiting, auth-failure lockout, and no unauthenticated endpoints beyond login/pairing. It is opt-in in settings.
- **`hs-connect` crate (Rust)** holds all path selection, hole punching and QUIC logic, built for iOS/Android via `uniffi` and exposed to React Native as a native module. It runs a **localhost HTTP proxy on the device**, so the app and native video/audio players (AVPlayer, ExoPlayer) just request `http://127.0.0.1:<port>/…`. The library picks the path and keeps re-probing in the background.
- **Switching paths mid-stream** is cheap: HLS segments and tus upload chunks are independent HTTP requests, so the next request simply goes over the better path, and QUIC connection migration handles Wi-Fi ↔ cellular changes.
- **Cost**: traffic over paths 1–3 never touches the cloud, so relay bandwidth (the main cloud cost) only covers clients that can't connect any other way. The relay caps bitrate for those sessions.

### Clients
- **Connection logic** (`clients/packages/core`): try LAN (mDNS/last-known IP) → fall back to relay URL from the cloud lookup. Show offline status from the cloud status API.
- **web**: drive (browse, upload with tus, share), movies/TV and music libraries, player (hls.js), admin settings, app launcher, and the setup wizard.
- **mobile** (React Native, `react-native-tvos`): phones get drive with camera-roll backup, movies and music (background audio); TV targets get a focus-navigation 10-foot UI for movies and music and code-based pairing.

## 4. Build order (milestones)
1. **Scaffolding**: `flake.nix` dev shell (Rust, Node/pnpm, ffmpeg, podman, NATS), Cargo and pnpm workspaces, local check script `scripts/check.sh` (fmt, clippy, tests, pnpm, `nix flake check`; no hosted CI), and an update to `CLAUDE.md` with the real commands.
2. **Core backend on dev machine**: hs-core, hs-api-types, hs-gateway, hs-identity, hs-drive, OpenAPI → generated TS client, and a minimal web app (login, browse, upload).
3. **OS image**: NixOS module, qcow2 VM, installer ISO, Plymouth theme, kiosk, hs-setup wizard, btrfs disk setup.
4. **Media**: hs-media scan, metadata, direct play + HLS, web movie and music players.
5. **Cloud**: hs-cloud-api (accounts, claim, status, ACME), hs-relay, hs-agent tunnel and heartbeat, client LAN→relay fallback.
5b. **Direct paths**: UPnP/PCP/IPv6 + dial-back verification + direct DNS (path 2), then `hs-connect` hole punching with uniffi bindings (path 3).
6. **App platform**: hs-apps with podman, manifest spec, scoped tokens, gateway routing, SDKs, hello-app, app launcher UI.
7. **Mobile and TV clients**: React Native app for phones and TVs on top of the shared core.
8. **Hardening**: backups (btrfs snapshots plus optional off-site), update/rollback flow, metrics dashboard, security review.

## 5. Verification
There is no hosted CI: everything below runs locally via `scripts/check.sh` (heavy VM tests may get their own flag).

- **Unit and integration**: `cargo test --workspace` (services tested with in-memory SQLite and a temp storage dir). `pnpm -r test` for clients.
- **API contract**: `scripts/check.sh` regenerates OpenAPI and fails if the TS client is out of date.
- **End-to-end OS tests**: `nix flake check` runs `nixosTest` VMs that boot the image, run setup via HTTP, upload a file over tus, stream an HLS movie segment, and install hello-app and call its route.
- **Remote path**: a multi-VM `nixosTest` (home server + cloud relay/api + client node) checks the claim flow, tunnel, access via the relay hostname with end-to-end TLS, and that the status flips to offline when the server node is stopped.
- **Path selection**: `nixosTest` with simulated NATs (iptables MASQUERADE for cone NAT vs. randomized ports for symmetric NAT) between client and server nodes. Assert that hs-connect chooses direct/punched/relay as expected and keeps streaming when a path is dropped.
- **Clients**: Playwright for web (login, upload, play). Detox, or manual runs on emulators, for mobile and Android TV.
- **Manual**: boot the ISO in QEMU/UTM, then check the splash screen, the kiosk QR code, and finishing the wizard from a phone.
