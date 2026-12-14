// Temporary domains: a project can start on <name>.<server-ip>.sslip.io
// (made from its path name), get its own domain later, drop either one, and
// a project made with its own domain can still get a temporary one.
import { expect, test } from "@playwright/test";
import { signIn, watchErrors } from "./helpers";

// the e2e server is set up with public_ips = ["203.0.113.7"]
const IP = "203-0-113-7";

test("temporary domain: create with one, add own, remove, generate again", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(120_000);
  const errors = watchErrors(page);
  await signIn(page);

  await page.goto("/projects/new");
  await page.getByRole("tab", { name: "Static" }).click();
  await page.getByRole("radio", { name: /Temporary domain/ }).click();
  await expect(page.getByLabel("Domain", { exact: true })).toHaveCount(0);
  await page.getByLabel("Project name").fill("Temp Demo");
  // the address follows the project's path name
  await expect(page.getByTestId("temp-domain")).toContainText(`tempdemo.${IP}.sslip.io`);
  await expect(page.getByTestId("summary")).toContainText(`tempdemo.${IP}.sslip.io`);
  await page.getByRole("button", { name: "Create project" }).click();

  await expect(page.getByRole("heading", { name: "Temp Demo" })).toBeVisible();
  await page.getByRole("tab", { name: "Domains" }).click();
  const doms = page.getByTestId("domains");
  await expect(doms).toContainText(`tempdemo.${IP}.sslip.io`);
  await expect(doms).toContainText("Temporary");
  // it already has one, so no button to make another; the only domain cannot go
  await expect(page.getByRole("button", { name: "Get temporary domain" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: `Remove tempdemo.${IP}.sslip.io` })).toBeDisabled();

  // own domain later, then drop the temporary one (the own one becomes primary)
  await page.getByLabel("New domain").fill("tempdemo.example.com");
  await page.getByRole("button", { name: "Add", exact: true }).click();
  await expect(doms).toContainText("tempdemo.example.com");
  await page.getByRole("button", { name: `Remove tempdemo.${IP}.sslip.io` }).click();
  await expect(page.getByText("Domain removed.")).toBeVisible();
  await expect(doms).not.toContainText("sslip.io");
  await expect(doms.locator("li").first()).toContainText("Primary");

  // and generate it again
  await page.getByRole("button", { name: "Get temporary domain" }).click();
  await expect(page.getByText("Temporary domain added.")).toBeVisible();
  await expect(doms).toContainText(`tempdemo.${IP}.sslip.io`);
  await expect(page.getByRole("button", { name: "Get temporary domain" })).toHaveCount(0);

  // the own domain can be removed too, leaving the temporary one
  await page.getByRole("button", { name: "Remove tempdemo.example.com" }).click();
  await expect(doms).not.toContainText("tempdemo.example.com");
  await expect(doms.locator("li").first()).toContainText("Primary");

  expect(errors).toEqual([]);
});
