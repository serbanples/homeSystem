import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// `pnpm dev` serves the app with hot reload and proxies the API to the gateway
// started by scripts/dev.sh.
const gateway = process.env.HS_GATEWAY_URL ?? "http://127.0.0.1:8080";

export default defineConfig({
  plugins: [react()],
  server: {
    port: 5173,
    proxy: { "/api": gateway },
  },
  build: { outDir: "dist", sourcemap: true },
});
