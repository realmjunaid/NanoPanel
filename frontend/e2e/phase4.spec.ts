import { expect, test } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { E2E_DIR } from "../playwright.config";
import { signIn, watchErrors } from "./helpers";

// Build a zip with python's zipfile (no extra npm packages needed).
function makeZip(name: string, files: Record<string, string>) {
  const out = `${E2E_DIR}/${name}`;
  const py = "import sys, json, zipfile\nz = zipfile.ZipFile(sys.argv[1], 'w')\nfor k, v in json.loads(sys.argv[2]).items():\n    z.writestr(k, v)\nz.close()\n";
  execFileSync("python3", ["-c", py, out, JSON.stringify(files)]);
  return out;
}

const server = (v: string) => `
const http = require('http');
console.log('server ${v} starting on', process.env.PORT);
http.createServer((q, r) => r.end('${v} ' + (process.env.GREETING || ''))).listen(+process.env.PORT, '127.0.0.1');
`;

test("apps: node deploy, env, redeploy, rollback, logs, bot", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(240_000);
  const errors = watchErrors(page);
  await signIn(page);

  await page.getByRole("navigation", { name: "Main", exact: true }).getByRole("link", { name: "Projects" }).click();
  await page.getByRole("link", { name: "New Project" }).first().click();
  await page.getByRole("tab", { name: "Node.js" }).click();
  await expect(page.getByLabel("Start command")).toHaveValue("npm start");

  // shell syntax is refused with a clear message
  await page.getByLabel("Domain", { exact: true }).fill("api.example.com");
  await page.getByLabel("Install command").fill("");
  await page.getByLabel("Start command").fill("node server.js && rm -rf /");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("alert").first()).toContainText("without a shell");

  await page.getByLabel("Start command").fill("node server.js");
  await expect(page.getByTestId("summary")).toContainText("Nginx → app port");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "api" })).toBeVisible();
  await expect(page.getByText("Not deployed yet")).toBeVisible();

  // env vars
  await page.getByRole("tab", { name: "Environment" }).click();
  // one text box, NAME=value per line; values are hidden until the eye is pressed
  await expect(page.getByRole("heading", { name: "Environment Settings" })).toBeVisible();
  await page.getByRole("button", { name: "Show values" }).click();
  const box = page.getByRole("textbox", { name: "Environment variables" });
  await box.fill("greeting=nope");
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByRole("alert").first()).toContainText("Line 1");
  await box.fill("# greeting for the test app\n\nGREETING=hello from env\nexport OTHER=a=b");
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Saved.")).toBeVisible();
  await page.getByRole("button", { name: "Hide values" }).click();
  await expect(page.getByTestId("env-hidden")).toHaveValue(/^GREETING=\u2022{12}\nOTHER=\u2022{3}$/);
  await expect(page.getByTestId("env-hidden")).not.toHaveValue(/hello/);

  // first deploy
  await page.getByRole("tab", { name: "Deploy" }).click();
  await page.getByTestId("zip-input").setInputFiles(makeZip("v1.zip", { "server.js": server("v1"), "package.json": "{}" }));
  await page.getByRole("button", { name: "Deploy", exact: true }).click();
  await expect(page.getByTestId("deploy-log")).toContainText("Deploy finished.", { timeout: 90_000 });
  await expect(page.locator('[data-testid="deploy-steps"] li[data-state="done"]')).toHaveCount(5);
  await expect(page.getByTestId("releases").locator("li")).toHaveCount(1);
  await expect(page.getByTestId("releases")).toContainText("Live");

  await page.getByRole("tab", { name: "Overview" }).click();
  await expect(page.getByTestId("app-status")).toContainText("127.0.0.1:");
  const portText = (await page.getByTestId("app-status").textContent()) ?? "";
  const port = Number(/127\.0\.0\.1:(\d+)/.exec(portText)![1]);
  expect(await (await fetch(`http://127.0.0.1:${port}/`)).text()).toBe("v1 hello from env");

  // second deploy goes to the other slot
  await page.getByRole("tab", { name: "Deploy" }).click();
  await page.getByTestId("zip-input").setInputFiles(makeZip("v2.zip", { "server.js": server("v2") }));
  await page.getByRole("button", { name: "Deploy", exact: true }).click();
  await expect(page.getByTestId("deploy-log")).toContainText("Deploy finished.", { timeout: 90_000 });
  await expect(page.getByTestId("releases").locator("li")).toHaveCount(2);
  expect(await (await fetch(`http://127.0.0.1:${port + 1}/`)).text()).toBe("v2 hello from env");

  // a broken release fails and v2 keeps serving
  await page.getByTestId("zip-input").setInputFiles(makeZip("bad.zip", { "server.js": "process.exit(3)" }));
  await page.getByRole("button", { name: "Deploy", exact: true }).click();
  await expect(page.getByTestId("deploy-log")).toContainText("Deploy failed", { timeout: 90_000 });
  await expect(page.getByText("The previous version keeps running.")).toBeVisible();
  expect(await (await fetch(`http://127.0.0.1:${port + 1}/`)).text()).toContain("v2");

  // roll back to v1
  await page.getByTestId("releases").getByRole("button", { name: "Roll back" }).click();
  const dlg = page.getByRole("dialog");
  await dlg.getByLabel("Type api to confirm").fill("api");
  await dlg.getByRole("button", { name: "Roll back" }).click();
  await expect(page.getByText("is live again")).toBeVisible({ timeout: 90_000 });
  expect(await (await fetch(`http://127.0.0.1:${port}/`)).text()).toContain("v1");

  // logs
  await page.getByRole("tab", { name: "Logs" }).click();
  await expect(page.getByTestId("app-logs")).toContainText("server v1 starting");

  // stop / start
  await page.getByRole("tab", { name: "Overview" }).click();
  await page.getByRole("button", { name: "Stop", exact: true }).click();
  await expect(page.getByText("Stopped. It stays stopped")).toBeVisible();
  await page.getByRole("button", { name: "Start", exact: true }).click();
  await expect(page.getByText("Started.")).toBeVisible();

  // a Python bot, no domain
  await page.getByRole("link", { name: "New Project" }).first().click();
  await page.getByRole("tab", { name: "Python" }).click();
  await page.getByRole("radio", { name: /Python bot/ }).click();
  await expect(page.getByLabel("Domain", { exact: true })).toHaveCount(0);
  await page.getByTestId("bot-discord").click();
  await page.getByLabel("Project name").fill("tgbot");
  await page.getByLabel("Install command").fill("");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "tgbot" })).toBeVisible();
  await expect(page.getByRole("tab", { name: "Domains" })).toHaveCount(0);
  await expect(page.getByText("Discord bot").first()).toBeVisible();
  await page.getByRole("tab", { name: "Deploy" }).click();
  await page.getByTestId("zip-input").setInputFiles(makeZip("bot.zip", { "bot.py": "import time\nprint('bot online', flush=True)\nwhile True:\n    time.sleep(1)\n" }));
  await page.getByRole("button", { name: "Deploy", exact: true }).click();
  await expect(page.getByTestId("deploy-log")).toContainText("Deploy finished.", { timeout: 90_000 });
  await page.getByRole("tab", { name: "Logs" }).click();
  await expect(page.getByTestId("app-logs")).toContainText("bot online");

  // clean up both
  for (const n of ["tgbot", "api"]) {
    await page.goto(`/projects/${n}`);
    await page.getByRole("tab", { name: "Settings" }).click();
    await page.getByRole("button", { name: `Delete ${n}` }).click();
    await page.getByRole("dialog").getByLabel(`Type ${n} to confirm`).fill(n);
    await page.getByRole("dialog").getByRole("button", { name: "Delete project" }).click();
    await expect(page.getByRole("heading", { name: "Projects" })).toBeVisible();
  }
  expect(errors).toEqual([]);
});
