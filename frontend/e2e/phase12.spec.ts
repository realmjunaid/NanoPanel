import { spawn, execFileSync, type ChildProcess } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { expect, test } from "@playwright/test";
import { signIn, watchErrors } from "./helpers";

const SYS = `${process.env.NANOPANEL_E2E_DIR ?? "/tmp/nanopanel-e2e"}/sys`;

test("PHP limits, Redis per project, staging copy and push to live", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(150_000);
  const errors = watchErrors(page);
  await signIn(page);

  // a project with a file
  await page.goto("/projects/new");
  await page.getByRole("tab", { name: "Static" }).click();
  await page.getByLabel("Domain", { exact: true }).fill("shop-live.example.com");
  await expect(page.getByLabel("Project name")).toHaveValue("shoplive");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "shoplive" })).toBeVisible();
  writeFileSync(`${SYS}/home/np_shoplive/public/index.html`, "live v1");

  // limits
  await page.getByRole("tab", { name: "Settings" }).click();
  await page.getByLabel("Upload limit (MB)").fill("300");
  await page.locator("form").filter({ has: page.getByLabel("Upload limit (MB)") }).getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText("Settings saved.")).toBeVisible();
  expect(readFileSync(`${SYS}/nginx/np-shoplive.conf`, "utf8")).toMatch(/client_max_body_size 300[mM]/);

  // Redis: set up on the Server page, then turn it on for the project
  mkdirSync(`${SYS}/etc/redis`, { recursive: true });
  mkdirSync(`${SYS}/redis-data`, { recursive: true });
  writeFileSync(`${SYS}/etc/redis/redis.conf`, `daemonize no\nsave ""\ndir ${SYS}/redis-data\n`);
  await page.getByRole("link", { name: "Server" }).first().click();
  const rs = page.getByTestId("redis-server");
  await rs.getByLabel("Memory for Redis (MB)").fill("64");
  await rs.getByRole("button", { name: "Set up Redis" }).click();
  await expect(page.getByText("Redis is ready.")).toBeVisible();
  let server: ChildProcess | null = null;
  try {
    server = spawn("redis-server", [`${SYS}/etc/redis/redis.conf`], { stdio: "ignore" });
    await page.waitForTimeout(800);
    await page.reload();
    await expect(page.getByTestId("redis-server")).toContainText("Version");

    await page.goto("/projects/shoplive");
    await page.getByRole("tab", { name: "Settings" }).click();
    const r = page.getByTestId("redis");
    await r.getByRole("button", { name: "Turn on Redis" }).click();
    await expect(r.getByTestId("redis-password")).toBeVisible();
    const pw = (await r.getByTestId("redis-password").textContent())!;
    await expect(r).toContainText("np_shoplive:");
    const cli = (args: string[]) => execFileSync("redis-cli", ["-p", "6379", "--user", "np_shoplive", "--no-auth-warning", ...args], { env: { ...process.env, REDISCLI_AUTH: pw } }).toString().trim();
    expect(cli(["SET", "np_shoplive:x", "1"])).toBe("OK");
    expect(cli(["SET", "other:x", "1"])).toContain("NOPERM");
    await r.getByRole("button", { name: "Turn off Redis" }).click();
    await expect(r.getByRole("button", { name: "Turn on Redis" })).toBeVisible();
  } finally {
    server?.kill();
  }

  // staging copy, change it, push to live
  const copy = page.getByTestId("copy");
  await copy.getByRole("button", { name: "Create staging copy" }).click();
  await expect(page.getByRole("heading", { name: "shoplivestg" })).toBeVisible();
  await expect(page.getByTestId("staging-banner")).toContainText("Staging copy of shoplive");
  expect(readFileSync(`${SYS}/home/np_shoplivestg/public/index.html`, "utf8")).toBe("live v1");
  writeFileSync(`${SYS}/home/np_shoplivestg/public/index.html`, "staged v2");
  await page.getByRole("button", { name: "Push to live" }).click();
  const dlg = page.getByRole("dialog");
  await dlg.getByLabel("Type shoplive to confirm").fill("shoplive");
  await dlg.getByRole("button", { name: "Push to live" }).click();
  await expect(page.getByText(/now has the files/)).toBeVisible();
  expect(readFileSync(`${SYS}/home/np_shoplive/public/index.html`, "utf8")).toBe("staged v2");

  // the live project links to its staging copy; clean up both
  await page.getByTestId("staging-banner").getByRole("link", { name: "shoplive" }).click();
  await page.getByRole("tab", { name: "Settings" }).click();
  await expect(page.getByTestId("copy")).toContainText("shoplivestg");
  for (const n of ["shoplivestg", "shoplive"]) {
    await page.goto(`/projects/${n}`);
    await page.getByRole("tab", { name: "Settings" }).click();
    await page.getByRole("button", { name: `Delete ${n}` }).click();
    await page.getByRole("dialog").getByLabel(`Type ${n} to confirm`).fill(n);
    await page.getByRole("dialog").getByRole("button", { name: "Delete project" }).click();
    await expect(page.getByRole("heading", { name: "Projects" })).toBeVisible();
  }
  expect(errors).toEqual([]);
});
