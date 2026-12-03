import { defineConfig } from "@playwright/test";

// E2E_PORT: another worktree's dev server may hold the default port (it would be reused).
const port = Number(process.env.E2E_PORT ?? 5179);

export default defineConfig({
  testDir: "e2e",
  timeout: 120_000,
  // The search test runs a wasm worker pool per page; parallel pages starve each other.
  workers: 1,
  use: { baseURL: `http://localhost:${port}`, viewport: { width: 1440, height: 900 } },
  webServer: { command: `npx vite --port ${port} --strictPort`, url: `http://localhost:${port}`, reuseExistingServer: true },
});
