import { expect, test } from "@playwright/test";
import { signIn, watchErrors } from "./helpers";

test("projects: create static site, domains, backups, restore, delete", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(120_000);
  const errors = watchErrors(page);
  await signIn(page);
  const nav = page.getByRole("navigation", { name: "Main", exact: true });

  await nav.getByRole("link", { name: "Projects" }).click();
  await expect(page.getByText("No projects yet")).toBeVisible();
  await page.getByRole("link", { name: "New Project" }).first().click();

  // PHP needs OpenLiteSpeed, which the test server does not have
  await expect(page.getByRole("alert")).toContainText("OpenLiteSpeed and PHP are not installed");
  await expect(page.getByRole("button", { name: /^Create/ })).toBeDisabled();

  await page.getByRole("tab", { name: "Static" }).click();
  await page.getByLabel("Domain", { exact: true }).fill("e2e-site.example.com");
  await expect(page.getByLabel("Project name")).toHaveValue("e2esite");
  await page.getByRole("button", { name: "View records" }).click();
  await expect(page.getByRole("dialog")).toContainText("www.e2e-site.example.com");
  await page.getByRole("button", { name: "Close" }).click();
  await expect(page.getByTestId("summary")).toContainText("Nginx");
  await page.getByRole("button", { name: "Create project" }).click();

  // project page
  await expect(page.getByRole("heading", { name: "e2esite" })).toBeVisible();
  await expect(page.getByText("np_e2esite", { exact: true })).toBeVisible();
  await expect(page.getByTestId("dns")).toContainText("e2e-site.example.com");

  // domains
  await page.getByRole("tab", { name: "Domains" }).click();
  await page.getByLabel("New domain").fill("bad domain!");
  await page.getByRole("button", { name: "Add", exact: true }).click();
  await expect(page.getByRole("alert").first()).toBeVisible();
  await page.getByLabel("New domain").fill("alias.example.org");
  await page.getByRole("button", { name: "Add", exact: true }).click();
  await expect(page.getByTestId("domains")).toContainText("alias.example.org");
  await page.getByRole("button", { name: "Make primary" }).click();
  await expect(page.getByText("Primary domain changed.")).toBeVisible();
  await expect(page.getByTestId("domains").locator("li").first()).toContainText("alias.example.org");

  // backups
  await page.getByRole("tab", { name: "Backups" }).click();
  await expect(page.getByText("No backups yet")).toBeVisible();
  await page.getByRole("button", { name: "Backup now" }).click();
  await expect(page.getByTestId("backups").locator("li")).toHaveCount(1);
  await page.getByTestId("backups").getByRole("button", { name: "Restore" }).click();
  const dlg = page.getByRole("dialog");
  await expect(dlg.getByRole("button", { name: "Restore" })).toBeDisabled();
  await dlg.getByLabel("Type e2esite to confirm").fill("e2esite");
  await dlg.getByRole("button", { name: "Restore" }).click();
  await expect(page.getByText("Restored.")).toBeVisible();
  await expect(page.getByTestId("backups").locator("li")).toHaveCount(2);
  await expect(page.getByTestId("backups")).toContainText("Before restore");

  // settings: delete
  await page.getByRole("tab", { name: "Settings" }).click();
  await page.getByRole("switch").click();
  await page.locator("form").filter({ has: page.getByRole("switch") }).getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Settings saved.")).toBeVisible();
  await page.getByRole("button", { name: "Delete e2esite" }).click();
  await page.getByRole("dialog").getByLabel("Type e2esite to confirm").fill("e2esite");
  await page.getByRole("dialog").getByRole("button", { name: "Delete project" }).click();
  await expect(page.getByRole("heading", { name: "Projects" })).toBeVisible();
  await expect(page.getByText("No projects yet")).toBeVisible();

  // audit
  await nav.getByRole("link", { name: "Security" }).click();
  await expect(page.getByTestId("audit")).toContainText("site.delete");
  expect(errors).toEqual([]);
});
