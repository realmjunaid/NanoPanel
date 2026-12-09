import { test, expect } from "@playwright/test";
import { deleteProject, signIn, watchErrors } from "./helpers";

test("services page and app admin tab", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(150_000);
  const errors = watchErrors(page);
  await signIn(page);

  // Services: sidebar entry, sections, one-click install with a confirm step
  await page.getByRole("navigation").first().getByRole("link", { name: "Services" }).click();
  await expect(page.getByRole("heading", { name: "Services" })).toBeVisible();
  await expect(page.getByTestId("svc-web")).toContainText("Nginx");
  await expect(page.getByTestId("svc-lang")).toContainText("Node.js");
  await expect(page.getByTestId("svc-data")).toContainText("MariaDB");
  await page.getByTestId("svc-web").getByRole("button", { name: "Install" }).click();
  await expect(page.getByRole("dialog")).toContainText("locks it to 127.0.0.1");
  await page.getByRole("dialog").getByRole("button", { name: "Install" }).click();
  // the sandbox may have no internet: either way the result is shown clearly
  await expect(page.getByText(/OpenLiteSpeed is installed|could not download the LiteSpeed repository script/)).toBeVisible({ timeout: 60_000 });
  if (await page.getByRole("dialog").isVisible()) await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();

  // Admin tab on a Node.js app
  await page.goto("/projects/new");
  await page.getByRole("tab", { name: "Node.js" }).click();
  await page.getByLabel("Domain", { exact: true }).fill("adminapp.example.com");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "adminapp" })).toBeVisible();
  await page.getByRole("tab", { name: "Admin" }).click();
  await expect(page.getByTestId("connector")).toContainText("/_nanopanel/login");
  // the reset command runs without a shell
  await page.getByLabel("Reset command").fill("node reset.js && rm -rf /");
  await page.getByRole("button", { name: "Save command" }).click();
  await expect(page.getByRole("alert").first()).toContainText("not allowed");
  await page.getByLabel("Reset command").fill("node scripts/reset-password.js");
  await page.getByRole("button", { name: "Save command" }).click();
  await expect(page.getByText("Saved.")).toBeVisible();
  await deleteProject(page, "adminapp");
  expect(errors).toEqual([]);
});
