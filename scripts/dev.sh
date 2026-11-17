#!/usr/bin/env bash
# Run the whole stack locally: identity + drive on Unix sockets behind the gateway,
# plus a NATS server for events when `nats-server` is installed (the dev shell has it).
#
#   scripts/dev.sh              # gateway on http://127.0.0.1:8080, serves clients/web/dist
#   scripts/dev.sh --build-web  # build the web client first
#
# State lives in .dev/ (or $HS_DEV_ROOT; delete it to start over). On first run an admin user is
# created: username `admin`, password from HS_DEV_PASSWORD (default below).
# For hot-reloading UI work, also run `pnpm --filter @homesystem/web dev`
# (http://localhost:5173, proxies /api to the gateway).
set -euo pipefail
cd "$(dirname "$0")/.."

root="${HS_DEV_ROOT:-$PWD/.dev}"
password="${HS_DEV_PASSWORD:-homesystem-dev}"
port="${HS_DEV_PORT:-8080}"
build_web=0
for arg in "$@"; do
  case "$arg" in
    --build-web) build_web=1 ;;
    -h|--help) sed -n '2,11p' "$0"; exit 0 ;;
    *) echo "unknown argument: $arg" >&2; exit 2 ;;
  esac
done

cargo build --quiet -p hs-identity -p hs-drive -p hs-gateway
if [ "$build_web" = 1 ]; then
  pnpm_version=$(sed -n 's/.*"packageManager": *"pnpm@\([^"]*\)".*/\1/p' package.json)
  npx -y "pnpm@$pnpm_version" install --frozen-lockfile
  npx -y "pnpm@$pnpm_version" --filter @homesystem/web build
fi

mkdir -p "$root/config" "$root/run"
nats_port="${HS_DEV_NATS_PORT:-4222}"
events_url=""
if command -v nats-server >/dev/null; then
  events_url="nats://127.0.0.1:$nats_port"
else
  echo "nats-server not found: events stay inside each service" >&2
fi
cat > "$root/config/identity.toml" <<EOF
listen = "unix:$root/run/identity.sock"
data_dir = "$root/identity"
public_keys_path = "$root/keys/public.json"
EOF
cat > "$root/config/drive.toml" <<EOF
listen = "unix:$root/run/drive.sock"
storage_root = "$root/drive"
public_keys_path = "$root/keys/public.json"
EOF
if [ -n "$events_url" ]; then
  printf '\n[events]\nurl = "%s"\n' "$events_url" >> "$root/config/drive.toml"
fi
cat > "$root/config/gateway.toml" <<EOF
listen = "127.0.0.1:$port"
public_keys_path = "$root/keys/public.json"
web_root = "$PWD/clients/web/dist"
public_paths = ["/api/v1/auth/login", "/api/v1/auth/refresh", "/api/v1/auth/pair/start", "/api/v1/auth/pair/poll"]
public_prefixes = ["/api/v1/drive/public/"]

[rate_limit]
requests_per_sec = 200.0
burst = 1000.0
logins_per_min = 30.0
login_burst = 30.0

[[routes]]
prefix = "/api/v1/auth"
upstream = "unix:$root/run/identity.sock"
[[routes]]
prefix = "/api/v1/me"
upstream = "unix:$root/run/identity.sock"
[[routes]]
prefix = "/api/v1/users"
upstream = "unix:$root/run/identity.sock"
[[routes]]
prefix = "/api/v1/drive"
upstream = "unix:$root/run/drive.sock"
EOF

export HS_CONFIG_DIR="$root/config"
export RUST_LOG="${RUST_LOG:-info}"
bin=target/debug

if [ ! -f "$root/identity/identity.db" ]; then
  HS_PASSWORD="$password" "$bin/hs-identity" user add admin --role admin --display-name "Admin" >/dev/null
  echo "created admin user: admin / $password"
fi

pids=()
cleanup() { kill "${pids[@]}" 2>/dev/null || true; wait 2>/dev/null || true; }
trap cleanup EXIT INT TERM

if [ -n "$events_url" ]; then
  nats-server -js -a 127.0.0.1 -p "$nats_port" -sd "$root/nats" >"$root/nats.log" 2>&1 & pids+=($!)
  for _ in $(seq 50); do (exec 3<>"/dev/tcp/127.0.0.1/$nats_port") 2>/dev/null && break; sleep 0.1; done
fi
"$bin/hs-identity" serve & pids+=($!)
for _ in $(seq 50); do [ -S "$root/run/identity.sock" ] && break; sleep 0.1; done
"$bin/hs-drive" & pids+=($!)
"$bin/hs-gateway" & pids+=($!)
for _ in $(seq 50); do curl -fsS "http://127.0.0.1:$port/healthz" >/dev/null 2>&1 && break; sleep 0.1; done

echo
echo "homeSystem dev stack is up: http://127.0.0.1:$port  (admin / $password)"
[ -f clients/web/dist/index.html ] || echo "web client not built yet: run with --build-web, or use 'pnpm --filter @homesystem/web dev'"
# Exit (stopping the rest) as soon as any service dies. Portable to macOS bash 3.2.
while true; do
  for pid in "${pids[@]}"; do
    kill -0 "$pid" 2>/dev/null || { echo "a service exited; stopping" >&2; exit 1; }
  done
  sleep 1
done
