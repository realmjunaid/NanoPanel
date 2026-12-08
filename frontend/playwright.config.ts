import { defineConfig, devices } from "@playwright/test";

const port = process.env.NANOPANEL_E2E_PORT ?? "18443";
export const E2E_DIR = process.env.NANOPANEL_E2E_DIR ?? "/tmp/nanopanel-e2e";

export default defineConfig({
  testDir: "./e2e",
  timeout: 60_000,
  workers: 1,
  fullyParallel: false,
  reporter: [["list"]],
  use: {
    baseURL: `http://localhost:${port}`,
    trace: "retain-on-failure",
    launchOptions: process.env.PW_CHROME ? { executablePath: process.env.PW_CHROME } : {},
  },
  projects: [
    { name: "desktop", use: { ...devices["Desktop Chrome"] } },
    { name: "phone", use: { ...devices["Pixel 7"] }, dependencies: ["desktop"] },
  ],
  webServer: {
    command: `NANOPANEL_E2E_DIR=${E2E_DIR} NANOPANEL_E2E_PORT=${port} ../scripts/e2e-server.sh`,
    url: `http://localhost:${port}/api/setup/status`,
    timeout: 300_000,
    reuseExistingServer: false,
  },
});
