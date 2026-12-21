import { expect, test } from "@playwright/test";
import { signIn, watchErrors } from "./helpers";

// The sandbox has no apt, so the server status is answered here; the requests
// the buttons send are checked. The install itself has Rust tests.
test("PostgreSQL: choose a version to install, and add the newer import tools", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  const errors = watchErrors(page);
  await signIn(page);

  const sent: unknown[] = [];
  let installed = false;
  await page.route("**/api/databases/postgres", async (route) => {
    if (route.request().method() === "POST") {
      sent.push(route.request().postDataJSON());
      installed = true;
      return route.fulfill({ json: { ok: true, message: "PostgreSQL 18 is installed." } });
    }
    return route.fulfill({ json: installed ? { installed: true, running: true, version: "18.7", versions: [] } : { installed: false, running: false, version: null, versions: [16, 17, 18] } });
  });
  await page.goto("/services");
  const card = page.getByTestId("svc-postgresql");
  await expect(card.getByTestId("pg-install-16")).toContainText("16 (system)");
  await expect(card.getByTestId("pg-install-17")).toBeVisible();
  await card.scrollIntoViewIfNeeded();
  await page.screenshot({ path: info.outputPath("services-versions.png") });
  await card.getByTestId("pg-install-18").click();
  const dlg = page.getByRole("dialog");
  await expect(dlg).toContainText("Install PostgreSQL 18?");
  await expect(dlg).toContainText("apt.postgresql.org");
  await dlg.getByRole("button", { name: "Install" }).click();
  await expect(dlg).toBeHidden();
  expect(sent).toEqual([{ version: 18 }]);
  await expect(card.getByTestId("pg-install-18")).toBeHidden();

  let tools = 16;
  let posts = 0;
  await page.route("**/api/databases/postgresql", async (route) => {
    const r = await route.fetch();
    return route.fulfill({ json: { ...(await r.json()), installed: true, version: "16.16", restore_tools: tools } });
  });
  await page.route("**/api/databases/postgres/client", async (route) => {
    posts += 1;
    tools = 18;
    return route.fulfill({ json: { ok: true, message: "The PostgreSQL 18 client tools are installed." } });
  });
  await page.goto("/databases/postgresql");
  const imp = page.getByTestId("pg-import-tools");
  await expect(imp).toContainText("Tools on this server: PostgreSQL 16");
  await imp.scrollIntoViewIfNeeded();
  await page.screenshot({ path: info.outputPath("import-tools.png") });
  await imp.getByRole("button", { name: "Install PostgreSQL 18 client tools" }).click();
  await expect(dlg).toContainText("are not touched");
  await dlg.getByRole("button", { name: "Install" }).click();
  await expect(imp).toContainText("reads dumps up to PostgreSQL 18");
  await expect(imp.getByRole("button")).toHaveCount(0);
  expect(posts).toBe(1);
  expect(errors).toEqual([]);
});
