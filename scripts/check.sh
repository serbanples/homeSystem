#!/usr/bin/env bash
# Run every project check locally (there is no hosted CI).
#
#   scripts/check.sh            # rust + clients + nix
#   scripts/check.sh --no-nix   # skip the (slow) nix flake check
#   scripts/check.sh --e2e      # also run the browser end-to-end tests (Playwright)
#
# Nix runs natively if installed, otherwise in a `nixos/nix` Docker container
# (store cached in the `hs-nix-store` volume). Nix only sees git-tracked files,
# so `git add` new files before running.
set -euo pipefail
cd "$(dirname "$0")/.."

run_nix=1
run_e2e=0
for arg in "$@"; do
  case "$arg" in
    --no-nix) run_nix=0 ;;
    --e2e) run_e2e=1 ;;
    -h|--help) sed -n '2,11p' "$0"; exit 0 ;;
    *) echo "unknown argument: $arg" >&2; exit 2 ;;
  esac
done

step() { printf '\n\033[1m==> %s\033[0m\n' "$*"; }

step "layout: tests live outside src/"
# Rule: tests never sit next to source code. Rust tests go in <crate>/tests/,
# client tests in <package>/tests/ (no inline #[cfg(test)], no *.test.ts in src/).
misplaced=$(
  { grep -rlE '#\[cfg\(test\)\]|#\[test\]' --include='*.rs' crates/*/src 2>/dev/null || true
    find clients -path '*/node_modules' -prune -o -path '*/src/*' -type f \
      \( -name '*.test.*' -o -name '*.spec.*' -o -path '*/__tests__/*' \) -print 2>/dev/null || true
  } | sort -u
)
if [ -n "$misplaced" ]; then
  echo "tests found inside src/ (move them to the package's tests/ directory):" >&2
  echo "$misplaced" >&2
  exit 1
fi

step "rust: fmt"
cargo fmt --all -- --check
step "rust: clippy"
cargo clippy --workspace --all-targets --locked -- -D warnings
step "rust: test"
cargo test --workspace --locked
step "api: OpenAPI spec up to date"
cargo xtask openapi --check

step "clients: pnpm install/typecheck/lint/test"
pnpm_version=$(sed -n 's/.*"packageManager": *"pnpm@\([^"]*\)".*/\1/p' package.json)
if command -v pnpm >/dev/null && [ "$(pnpm --version)" = "$pnpm_version" ]; then
  pnpm() { command pnpm "$@"; }
else
  pnpm() { npx -y "pnpm@$pnpm_version" "$@"; }
fi
pnpm install --frozen-lockfile

step "clients: TS API client matches the spec"
schema=clients/packages/api-client/src/schema.d.ts
fresh=$(mktemp "${TMPDIR:-/tmp}/schema.XXXXXX")
(cd clients/packages/api-client && pnpm exec openapi-typescript ../../../api/openapi-v1.json -o "$fresh" >/dev/null 2>&1)
if ! cmp -s "$fresh" "$schema"; then
  rm -f "$fresh"
  echo "$schema is stale; run: pnpm --filter @homesystem/api-client generate" >&2
  exit 1
fi
rm -f "$fresh"
pnpm typecheck
pnpm lint
pnpm test

if [ "$run_e2e" = 1 ]; then
  step "web: end-to-end (Playwright, real stack)"
  (cd clients/web && pnpm exec playwright install chromium >/dev/null && pnpm e2e)
fi

if [ "$run_nix" = 1 ]; then
  step "nix: flake check"
  if command -v nix >/dev/null; then
    nix flake check -L
  elif command -v docker >/dev/null; then
    # The container has no /dev/kvm: claim the `kvm` feature anyway so the nixosTest
    # VM checks run, with QEMU falling back to (slow) software emulation.
    docker run --rm -v "$PWD":/src -v hs-nix-store:/nix -w /src nixos/nix sh -c \
      'git config --global --add safe.directory /src &&
       nix --extra-experimental-features "nix-command flakes" --option sandbox false \
         --option system-features "nixos-test benchmark big-parallel kvm" flake check -L'
  else
    echo "skipped: neither nix nor docker available" >&2
  fi
fi

step "all checks passed"
