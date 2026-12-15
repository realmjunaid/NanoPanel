// Rust projects: the Rust tab and the Laravel Rust card, a zip with a Linux
// program, the queue worker as its own service, a Windows build refused.
import { execFileSync } from "node:child_process";
import { expect, test } from "@playwright/test";
import { E2E_DIR } from "../playwright.config";
import { signIn, watchErrors } from "./helpers";

function makeZip(name: string, files: Record<string, string>) {
  const out = `${E2E_DIR}/${name}`;
  const py = "import sys, json, zipfile\nz = zipfile.ZipFile(sys.argv[1], 'w')\nfor k, v in json.loads(sys.argv[2]).items():\n    z.writestr(k, v)\nz.close()\n";
  execFileSync("python3", ["-c", py, out, JSON.stringify(files)]);
  return out;
}

// stands in for the compiled program: serves HTTP on SERVER_PORT, or (queue:work) just keeps running
const PROGRAM = `#!/usr/bin/python3
import os, sys, time, http.server
if len(sys.argv) > 1 and sys.argv[1] in ("queue:work", "schedule:work"):
    while True:
        time.sleep(1)
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.end_headers()
        self.wfile.write(("rust ok " + os.environ["SERVER_HOST"]).encode())
    def log_message(self, *a):
        pass
http.server.HTTPServer((os.environ["SERVER_HOST"], int(os.environ["SERVER_PORT"])), H).serve_forever()
`;

test("rust: Laravel Rust card, zip deploy, queue worker, Windows build refused", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(240_000);
  const errors = watchErrors(page);
  await signIn(page);

  await page.goto("/projects/new");
  await page.getByRole("tab", { name: "Rust" }).click();
  await expect(page.getByRole("radio", { name: /Laravel Rust/ })).toBeChecked();
  await expect(page.getByLabel("Start command")).toHaveValue("./laravel-store serve --port {port}");
  await expect(page.getByLabel("Health check path")).toHaveValue("/up");
  await expect(page.getByLabel("Queue worker command")).toHaveValue("./laravel-store queue:work");
  await expect(page.getByLabel("Install command")).toHaveCount(0);
  await expect(page.getByTestId("summary")).toContainText("Nginx → app port");

  // the switch for GitHub builds changes the commands, and back
  const src = page.getByRole("switch", { name: /Build from source/ });
  await src.click();
  await expect(page.getByLabel("Build command")).toHaveValue("cargo install --path . --root . --locked");
  await expect(page.getByLabel("Start command")).toHaveValue("./bin/laravel-store serve --port {port}");
  await expect(page.getByLabel("Queue worker command")).toHaveValue("./bin/laravel-store queue:work");
  await src.click();
  await expect(page.getByLabel("Build command")).toHaveCount(0);
  await expect(page.getByLabel("Start command")).toHaveValue("./laravel-store serve --port {port}");

  // shell tricks in the worker command are refused
  await page.getByLabel("Domain", { exact: true }).fill("rustshop.example.com");
  await page.getByLabel("Queue worker command").fill("./laravel-store queue:work && reboot");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("alert").first()).toContainText("without a shell");

  await page.getByLabel("Queue worker command").fill("./laravel-store queue:work");
  await page.getByLabel("Scheduler command").fill("./laravel-store schedule:work");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "rustshop" })).toBeVisible();
  await expect(page.getByText("Not deployed yet")).toBeVisible();

  // deploy a Linux program (zip without an executable bit)
  await page.getByRole("tab", { name: "Deploy" }).click();
  await page.getByTestId("zip-input").setInputFiles(makeZip("rust1.zip", { "laravel-store": PROGRAM, "public/app.css": "body{}" }));
  await page.getByRole("button", { name: "Deploy", exact: true }).click();
  await expect(page.getByTestId("deploy-log")).toContainText("Deploy finished.", { timeout: 90_000 });
  await expect(page.getByTestId("deploy-log")).toContainText("The worker is running");

  await page.getByRole("tab", { name: "Overview" }).click();
  await expect(page.getByTestId("app-status")).toContainText("127.0.0.1:");
  await expect(page.getByTestId("worker-state")).toHaveText("Running");
  await expect(page.getByTestId("scheduler-state")).toHaveText("Running");
  const port = Number(/127\.0\.0\.1:(\d+)/.exec((await page.getByTestId("app-status").textContent()) ?? "")![1]);
  expect(await (await fetch(`http://127.0.0.1:${port}/up`)).text()).toBe("rust ok 127.0.0.1");

  // a Windows build is refused in plain words; the live release keeps serving
  await page.getByRole("tab", { name: "Deploy" }).click();
  await page.getByTestId("zip-input").setInputFiles(makeZip("rustbad.zip", { "laravel-store": "MZ this is an exe" }));
  await page.getByRole("button", { name: "Deploy", exact: true }).click();
  await expect(page.getByTestId("deploy-log")).toContainText("Windows program", { timeout: 90_000 });
  expect(await (await fetch(`http://127.0.0.1:${port}/up`)).text()).toBe("rust ok 127.0.0.1");

  // the worker can be changed in Settings
  await page.getByRole("tab", { name: "Settings" }).click();
  const w = page.getByLabel("Queue worker command");
  await expect(w).toHaveValue("./laravel-store queue:work");
  await expect(page.getByLabel("Install command")).toHaveCount(0);
  await w.fill("");
  await expect(page.getByLabel("Scheduler command")).toHaveValue("./laravel-store schedule:work");
  await page.getByLabel("Scheduler command").fill("");
  await page.locator("form", { has: w }).getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Saved. Deploy again")).toBeVisible();

  expect(errors).toEqual([]);
});
