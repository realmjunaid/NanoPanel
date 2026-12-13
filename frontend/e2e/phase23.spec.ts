// Laravel deploys: the Deploy tab of a Laravel site takes a zip (or GitHub),
// keeps .env, shows the Laravel steps, keeps the old code for Restore.
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { expect, test } from "@playwright/test";
import { E2E_DIR } from "../playwright.config";
import { signIn, watchErrors } from "./helpers";

const SYS = `${E2E_DIR}/sys`;
function fakeOls(on: boolean) {
  if (!on) return rmSync(`${SYS}/lsws/conf/httpd_config.conf`, { force: true });
  mkdirSync(`${SYS}/lsws/conf`, { recursive: true });
  mkdirSync(`${SYS}/lsws/lsphp83/bin`, { recursive: true });
  writeFileSync(`${SYS}/lsws/conf/httpd_config.conf`, "serverName e2e\n");
  writeFileSync(`${SYS}/lsws/lsphp83/bin/lsphp`, "");
  // Composer counts as installed (the sandbox has no network)
  mkdirSync(`${SYS}/runtimes/composer`, { recursive: true });
  writeFileSync(`${SYS}/runtimes/composer/composer-2.11.4.phar`, "<?php");
}
test.afterAll(() => fakeOls(false));

function makeZip(name: string, files: Record<string, string>) {
  const out = `${E2E_DIR}/${name}`;
  const py = "import sys, json, zipfile\nz = zipfile.ZipFile(sys.argv[1], 'w')\nfor k, v in json.loads(sys.argv[2]).items():\n    z.writestr(k, v)\nz.close()\n";
  execFileSync("python3", ["-c", py, out, JSON.stringify(files)]);
  return out;
}

test("laravel: zip deploy keeps .env, restore, refuses non-Laravel code", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(180_000);
  fakeOls(true);
  const errors = watchErrors(page);
  await signIn(page);

  await page.goto("/projects/new");
  await page.getByRole("tab", { name: "PHP" }).click();
  await page.getByRole("radio", { name: /Laravel/ }).click();
  await page.getByLabel("Domain", { exact: true }).fill("store.example.com");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "store" })).toBeVisible();

  // without a .env the deploy stops before touching the site
  await page.getByRole("tab", { name: "Deploy" }).click();
  await expect(page.getByTestId("laravel-deploy-help")).toContainText("composer install");
  await expect(page.getByText("Connect GitHub in")).toBeVisible();
  const code = { "artisan": "<?php", "composer.json": "{}", "public/index.php": "<?php echo 'v1';" };
  await page.getByTestId("zip-input").setInputFiles(makeZip("lara1.zip", code));
  await page.getByRole("button", { name: "Deploy", exact: true }).click();
  await expect(page.getByTestId("deploy-log")).toContainText("Create it in the Environment tab", { timeout: 60_000 });

  await page.getByRole("tab", { name: "Environment" }).click();
  await page.getByRole("button", { name: "Create .env" }).click();
  await page.getByLabel("File content").fill("APP_KEY=base64:e2e\nDB_CONNECTION=sqlite\n");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText("Saved.")).toBeVisible();

  await page.getByRole("tab", { name: "Deploy" }).click();
  await page.getByTestId("zip-input").setInputFiles(makeZip("lara2.zip", code));
  await page.getByRole("button", { name: "Deploy", exact: true }).click();
  await expect(page.getByTestId("deploy-log")).toContainText("Deploy finished.", { timeout: 90_000 });
  await expect(page.getByTestId("deploy-log")).toContainText("composer install --no-dev");
  await expect(page.getByTestId("deploy-log")).toContainText("php artisan migrate --force");
  const steps = page.getByTestId("deploy-steps").locator("li");
  await expect(steps).toHaveText(["Unpack", "Runtime", "Install", "Backup", "Migrate", "Switch", "Optimize"]);
  await expect(page.locator('[data-testid="deploy-steps"] li[data-state="done"]')).toHaveCount(7);
  // the failed try, the new live release and the code from before
  const releases = page.getByTestId("releases");
  await expect(releases).toContainText("Code before the first deploy");
  await expect(releases.locator("li").filter({ hasText: "Live" })).toHaveCount(1);

  // the .env kept its content
  await page.getByRole("tab", { name: "Environment" }).click();
  await expect(page.getByLabel("File content")).toHaveValue(/APP_KEY=base64:e2e/);

  // with Laravel's settings cached (as after a deploy), saving the .env refreshes the cache
  mkdirSync(`${SYS}/home/np_store/app/bootstrap/cache`, { recursive: true });
  writeFileSync(`${SYS}/home/np_store/app/bootstrap/cache/config.php`, "<?php return [];");
  await page.getByLabel("File content").fill("APP_KEY=base64:e2e\nDB_CONNECTION=sqlite\nAPP_DEBUG=false\n");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText("cached settings were refreshed")).toBeVisible();

  // a zip that is not Laravel fails and the live code stays
  await page.getByRole("tab", { name: "Deploy" }).click();
  await page.getByTestId("zip-input").setInputFiles(makeZip("notlara.zip", { "index.html": "hi" }));
  await page.getByRole("button", { name: "Deploy", exact: true }).click();
  await expect(page.getByTestId("deploy-log")).toContainText("no `artisan` file", { timeout: 60_000 });
  await expect(page.getByText("The previous version keeps running.")).toBeVisible();

  // clear cache & reload on the Overview tab
  await page.getByRole("tab", { name: "Overview" }).click();
  await page.getByTestId("clear-cache").getByRole("button", { name: "Clear cache & reload" }).click();
  await expect(page.getByText("Laravel's caches were cleared and built again, and PHP was reloaded.")).toBeVisible({ timeout: 60_000 });
  await page.getByRole("tab", { name: "Deploy" }).click();

  // restore the code from before the first deploy
  await releases.locator("li").filter({ hasText: "Code before the first deploy" }).getByRole("button", { name: "Restore" }).click();
  await expect(page.getByRole("dialog")).toContainText("the database is not rolled back");
  await page.getByLabel("Type store to confirm").fill("store");
  await page.getByRole("dialog").getByRole("button", { name: "Restore" }).click();
  await expect(page.getByText("is live again")).toBeVisible();
  await expect(releases.locator("li").filter({ hasText: "Code before the first deploy" })).toContainText("Live");

  expect(errors).toEqual([]);
});
