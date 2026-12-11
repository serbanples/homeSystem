# Rust roadmap: depth, numbers and failure modes

**Status:** proposal, 2026-12-02. Per `CLAUDE.md`, work is tracked as GitHub issues, one at a time. Each item below
either maps to an existing issue or is a candidate new issue. Nothing here changes `docs/architecture.md`
decisions (btrfs pool, tus uploads, SQLite per service, Prometheus endpoints, QUIC relay).

**Why:** homeSystem is already the strongest evidence for a Rust **backend** role (axum, sqlx, tower, tracing, NixOS
VM tests). Rerun's backend posting asks for things it doesn't show yet: "scalable, reliable, and **observable**",
"find and fix bottlenecks as load and data grow", "distributed systems trade-offs: coordination, consistency,
**failure modes**". Background: `~/Work/rust-camp/docs/projects.md`.

## Work items

### 1. Observability (do it as issue #59, "Metrics + admin health dashboard")
- [ ] RED metrics per route and per service (rate, errors, duration histograms) on the Prometheus endpoint the
      architecture already specifies.
- [ ] `tracing` spans that follow a request **gateway → service over the Unix socket**, joined by the existing request ID,
      so one slow request can be followed end to end.
- [ ] `tokio-console` enabled in `scripts/dev.sh` builds, to catch stuck tasks.
- [ ] The admin dashboard shows p50/p99 per route, upload throughput, and disk/queue health.

### 2. Performance pass (candidate new issue)
- [ ] Load-test the drive path through the gateway: tus uploads (1, 10 and 100 concurrent), range downloads, and folder browsing.
      Use `oha` or `goose`, and script it under `scripts/bench/`.
- [ ] Profile with `samply` and fix the top bottleneck. Check that request bodies are **streamed, not buffered**, and that memory
      stays flat with 100 parallel uploads (backpressure end to end).
- [ ] Publish before/after numbers in `docs/perf.md`. "Made X faster by Y%" with a method behind it is a resume line.

### 3. Upload durability and integrity (candidate new issue, extending #12 tus uploads)
- [ ] Crash-consistent assembly: write to a temp file, `fsync`, `rename`, then `fsync` the directory. A partial upload is never
      visible as a file.
- [ ] Integrity: support the tus **checksum** extension, store a BLAKE3 hash in SQLite, and verify on a scrub job.
- [ ] **Crash-test harness**: in a loop, `kill -9` `hs-drive` at random points during uploads, restart it, and assert the
      invariants (no torn files, offsets resumable, SQLite and disk agree). This could be a `nixosTest`.
- [ ] Don't re-implement dedup or versioning. btrfs reflinks and snapshots already cover that in the design. Say so in
      interviews; knowing what *not* to build counts.

### 4. Relay and tunnel with failure-mode depth (do it as issues #34 hs-relay, #35 hs-agent, #31 status)
- [ ] `quinn` tunnel: one QUIC stream per client connection, flow control and **backpressure across the tunnel**, and
      per-server bandwidth limits (token bucket).
- [ ] Reconnect with exponential backoff and jitter; heartbeat timeouts feed the status API (#31).
- [ ] **Failure injection** in the multi-VM `nixosTest`: kill the relay mid-download, then assert the client resumes (tus or range
      requests) once the agent reconnects. Also test packet loss and latency with `tc netem`.
- [ ] Write down the consistency model of server status: what "online" means and how stale it can be.

### 5. Decision note (no code)
- [ ] `docs/decisions/`: why per-service SQLite and not an analytical engine (Arrow/DataFusion) for metadata. This is
      a ready-made answer to "when would you *not* use the tools in our stack?".

## Order
1 (#59) → 2 → 3 → 4 (#34/#35/#31 are milestone 5 work anyway). 1 makes 2 measurable; 2 and 3 are the backend
story; 4 is the distributed-systems story.

## Interview talking points
- How a request is traced across services, and the first dashboard you look at when p99 regresses.
- The bottleneck you found and how you proved the fix.
- Crash consistency: which `fsync`s are needed and why; what the crash harness found.
- QUIC tunnel failure modes: what the client sees when the relay dies, and how it recovers.

## Resume bullet (fill in measured numbers only)
> Built a self-hosted home server in Rust (axum, sqlx, QUIC relay, NixOS). Added per-route tracing and metrics,
> raised upload throughput [X]% after load testing and profiling, and proved crash-consistent resumable uploads
> with a kill -9 fault-injection harness.
