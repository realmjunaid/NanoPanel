import { expect, test } from "@playwright/test";
import { signIn, watchErrors } from "./helpers";

test("ssl: settings, DNS check, issue certificate, turn off", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(120_000);
  const errors = watchErrors(page);
  await signIn(page);
  const nav = page.getByRole("navigation", { name: "Main", exact: true });

  // certificate settings
  await nav.getByRole("link", { name: "Settings" }).click();
  await page.getByLabel("Email for Let's Encrypt").fill("not-an-email");
  await page.getByLabel("Email for Let's Encrypt").evaluate((e: HTMLInputElement) => (e.type = "text"));
  await page.locator("form").filter({ has: page.getByLabel("Email for Let's Encrypt") }).getByRole("button", { name: "Save" }).click();
  await expect(page.getByRole("alert")).toContainText("email");
  await page.getByLabel("Email for Let's Encrypt").fill("me@example.com");
  await page.locator("form").filter({ has: page.getByLabel("Email for Let's Encrypt") }).getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Certificate settings saved.")).toBeVisible();

  // a site
  await page.goto("/projects/new");
  await page.getByRole("tab", { name: "Static" }).click();
  await page.getByLabel("Domain", { exact: true }).fill("ssl-test.invalid");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "ssltest" })).toBeVisible();

  await page.getByRole("tab", { name: "Domains" }).click();
  const ssl = page.getByTestId("ssl");
  await expect(page.getByText("HTTP only")).toBeVisible();
  // DNS check stops it
  await ssl.getByRole("button", { name: "Issue certificate" }).click();
  await expect(ssl.getByRole("alert")).toContainText("DNS does not point to this server");
  // skip the check (the test server fakes Let's Encrypt)
  await page.getByRole("switch", { name: /Skip the DNS check/ }).click();
  await ssl.getByRole("button", { name: "Issue certificate" }).click();
  await expect(page.getByText("HTTPS is on.")).toBeVisible();
  await expect(page.getByText("HTTPS on", { exact: true })).toBeVisible();
  await expect(ssl).toContainText("www.ssl-test.invalid");
  await expect(ssl).toContainText("days");

  await page.getByRole("button", { name: "Turn HTTPS off" }).click();
  await expect(page.getByText("HTTP only")).toBeVisible();

  // clean up
  await page.getByRole("tab", { name: "Settings" }).click();
  await page.getByRole("button", { name: "Delete ssltest" }).click();
  await page.getByRole("dialog").getByLabel("Type ssltest to confirm").fill("ssltest");
  await page.getByRole("dialog").getByRole("button", { name: "Delete project" }).click();
  await expect(page.getByText("No projects yet")).toBeVisible();
  expect(errors).toEqual([]);
});
