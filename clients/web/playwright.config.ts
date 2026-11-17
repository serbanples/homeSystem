import { defineConfig, devices } from "@playwright/test";

// End-to-end smoke test against the real stack (identity + drive + gateway)
// started by scripts/dev.sh in a throwaway state directory. Run `pnpm e2e`
// (builds the web client first).
const port = 18090;

export default defineConfig({
  testDir: "tests/e2e",
  timeout: 30_000,
  fullyParallel: false,
  reporter: [["list"]],
  use: {
    baseURL: `http://127.0.0.1:${port}`,
    trace: "retain-on-failure",
  },
  projects: [{ name: "chromium", use: { ...devices["Desktop Chrome"] } }],
  webServer: {
    command: `HS_DEV_ROOT="$(mktemp -d)" HS_DEV_PORT=${port} HS_DEV_NATS_PORT=${port + 1} HS_DEV_PASSWORD=e2e-password RUST_LOG=warn ../../scripts/dev.sh`,
    url: `http://127.0.0.1:${port}/healthz`,
    reuseExistingServer: false,
    timeout: 300_000,
    stdout: "pipe",
  },
});
