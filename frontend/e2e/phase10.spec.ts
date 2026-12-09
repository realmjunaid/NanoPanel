import { mkdirSync, rmSync } from "node:fs";
import { expect, test } from "@playwright/test";
import { PASS, signIn, watchErrors } from "./helpers";

const REMOTE = "/mnt/np-e2e-remote";

test("backups: storage, recovery key, panel backup, schedule, restore from remote", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(150_000);
  rmSync(REMOTE, { recursive: true, force: true });
  mkdirSync(REMOTE, { recursive: true });
  const errors = watchErrors(page);
  await signIn(page);

  await page.getByRole("link", { name: "Backups" }).first().click();
  await expect(page.getByText("A backup kept only on the same server is lost")).toBeVisible();
  await page.getByRole("tab", { name: "Mounted disk" }).click();
  await page.getByLabel("Folder", { exact: true }).fill("/etc");
  await page.getByRole("button", { name: "Save and test" }).click();
  await expect(page.getByRole("alert")).toContainText("/mnt");
  await page.getByLabel("Folder", { exact: true }).fill(REMOTE);
  await page.getByLabel("Folder inside the storage").fill("e2e");
  await page.getByRole("button", { name: "Save and test" }).click();

  // the key is shown once and must be confirmed
  const dlg = page.getByRole("dialog", { name: "Save your recovery key" });
  await expect(dlg.getByTestId("recovery-key")).toContainText("AGE-SECRET-KEY-1");
  const key = (await dlg.getByTestId("recovery-key").textContent())!;
  await expect(dlg.getByRole("button", { name: "Done" })).toBeDisabled();
  await dlg.getByLabel("I saved the key somewhere safe").check();
  await dlg.getByRole("button", { name: "Done" }).click();
  await expect(page.getByTestId("storage-describe")).toHaveText(`${REMOTE}/e2e`);
  await page.getByRole("button", { name: "Test", exact: true }).click();
  await expect(page.getByText(/Connected\. NanoPanel can write/)).toBeVisible();

  // shown again only with the password
  await page.getByRole("button", { name: "Show recovery key" }).click();
  await page.getByLabel("Your password").fill("wrong password");
  await page.getByRole("button", { name: "Show", exact: true }).click();
  await expect(page.getByRole("dialog").getByRole("alert")).toContainText("Wrong password");
  await page.getByLabel("Your password").fill(PASS);
  await page.getByRole("button", { name: "Show", exact: true }).click();
  await expect(page.getByRole("dialog", { name: "Save your recovery key" }).getByTestId("recovery-key")).toHaveText(key);
  await page.getByLabel("I saved the key somewhere safe").check();
  await page.getByRole("button", { name: "Done" }).click();

  // the panel's own backup, copied off the server, then a restore test
  await page.getByRole("button", { name: "Backup now" }).click();
  await expect(page.getByText(/copied off the server/)).toBeVisible({ timeout: 30_000 });
  // the daily panel backup may also have run by itself
  await expect(page.getByTestId("panel-local").locator("li").first()).toContainText("_panel-");
  await expect(page.getByTestId("panel-remote").locator("li").first()).toContainText("_panel-");
  await page.getByRole("button", { name: "Restore test" }).click();
  await expect(page.getByText(/Restore test passed/).first()).toBeVisible({ timeout: 30_000 });
  await expect(page.getByTestId("panel-status")).toContainText("Restore test OK");

  // a project: schedule, run, restore from the off-server copy
  await page.goto("/projects/new");
  await page.getByRole("tab", { name: "Static" }).click();
  await page.getByLabel("Domain", { exact: true }).fill("bk-site.example.com");
  await expect(page.getByLabel("Project name")).toHaveValue("bksite");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "bksite" })).toBeVisible();
  await page.getByRole("tab", { name: "Backups" }).click();
  await page.getByLabel("Automatic backup").selectOption("weekly");
  await page.getByLabel("Day").selectOption("1");
  await page.getByRole("button", { name: "Save schedule" }).click();
  await expect(page.getByText("Schedule saved.")).toBeVisible();
  await page.getByRole("button", { name: "Run schedule now" }).click();
  await expect(page.getByText(/copied off the server/)).toBeVisible({ timeout: 30_000 });
  const remote = page.getByTestId("remote-backups");
  await expect(remote.locator("li")).toHaveCount(1);
  await remote.getByRole("button", { name: "Restore" }).click();
  await page.getByLabel("Type bksite to confirm").fill("bksite");
  await page.getByRole("dialog").getByRole("button", { name: "Restore" }).click();
  await expect(page.getByText(/^Restored /)).toBeVisible({ timeout: 30_000 });
  await expect(page.getByTestId("backups")).toContainText("Before restore");

  // overview lists the project with its schedule
  await page.getByRole("link", { name: "Backups" }).first().click();
  await expect(page.getByTestId("backup-projects").getByRole("row", { name: /bksite/ })).toContainText("Mondays at 03:00 UTC");

  expect(errors).toEqual([]);
  // later specs expect no projects
  const del = await page.request.delete("/api/sites/bksite", { data: { confirm: "bksite" }, headers: { "x-nanopanel": "1" } });
  expect(del.ok()).toBeTruthy();
  rmSync(REMOTE, { recursive: true, force: true });
});
