import { expect, test, type Page } from "@playwright/test";
import { deleteProject, signIn, watchErrors } from "./helpers";

// The redesign's own features: the Ctrl K command palette, the system status pill,
// and nothing hidden when the user asks for reduced motion.

async function createStatic(page: Page, name: string) {
  const status = await page.evaluate(async (n) => {
    const h = { "content-type": "application/json", "x-nanopanel": "1" };
    // left over from an interrupted run
    await fetch(`/api/sites/${n}`, { method: "DELETE", headers: h, body: JSON.stringify({ confirm: n }) });
    const res = await fetch("/api/sites", {
      method: "POST",
      headers: { "content-type": "application/json", "x-nanopanel": "1" },
      body: JSON.stringify({ name: n, kind: "static", domain: `${n}.example.com` }),
    });
    return res.status;
  }, name);
  expect(status).toBe(200);
}

test("command palette finds a project and a page", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  const errors = watchErrors(page);
  await signIn(page);
  await createStatic(page, "palette1");
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "Home" })).toBeVisible();

  await page.keyboard.press("Control+k");
  const dlg = page.getByRole("dialog", { name: "Search" });
  await expect(dlg).toBeVisible();
  await dlg.getByRole("combobox", { name: "Search pages and projects" }).fill("palette1");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { name: "palette1" })).toBeVisible();
  await expect(dlg).toHaveCount(0);

  await page.keyboard.press("Control+k");
  await page.getByRole("combobox", { name: "Search pages and projects" }).fill("databases");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/\/databases$/);

  await page.keyboard.press("Control+k");
  await expect(page.getByRole("dialog", { name: "Search" })).toBeVisible();
  // ArrowUp from the first entry wraps to the last; the list scrolls so it stays in sight
  await page.keyboard.press("ArrowUp");
  await expect(page.locator('[role="option"][aria-selected="true"]')).toBeInViewport({ ratio: 1 });
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog", { name: "Search" })).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("status pill and reduced motion", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  await page.emulateMedia({ reducedMotion: "reduce" });
  await signIn(page);
  await page.goto("/projects");
  const pill = page.getByRole("link", { name: /All systems normal|Attention needed/ }).first();
  await expect(pill).toHaveAttribute("href", "/services");
  // with motion off, rows are visible at once (no element left at opacity 0)
  const row = page.getByText("palette1").first();
  await expect(row).toBeVisible();
  const opacity = await row.evaluate((el) => {
    let e: Element | null = el;
    let o = 1;
    while (e) { o *= Number(getComputedStyle(e).opacity); e = e.parentElement; }
    return o;
  });
  expect(opacity).toBe(1);
});

test("search button opens the palette on a phone", async ({ page }, info) => {
  test.skip(info.project.name !== "phone");
  await signIn(page);
  await createStatic(page, "palette1");
  await page.goto("/");
  await page.getByRole("button", { name: "Search" }).first().click();
  const dlg = page.getByRole("dialog", { name: "Search" });
  await expect(dlg).toBeVisible();
  await dlg.getByRole("combobox", { name: "Search pages and projects" }).fill("palette1");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { name: "palette1" })).toBeVisible();
  await deleteProject(page, "palette1");
});

test("a dialog covers the whole window, even far down a page", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  await page.setViewportSize({ width: 1440, height: 900 });
  await signIn(page);
  await page.goto("/server");
  const restart = page.getByTestId("services").getByRole("button", { name: "Restart" }).first();
  await restart.scrollIntoViewIfNeeded();
  await page.waitForTimeout(500);
  await restart.click();
  const dlg = page.getByRole("dialog");
  await expect(dlg).toBeVisible();
  // the dark layer fills the window and the dialog sits in the middle of it
  const layer = await dlg.evaluate((d) => d.parentElement!.getBoundingClientRect().toJSON());
  expect(layer).toMatchObject({ x: 0, y: 0, width: 1440, height: 900 });
  const box = (await dlg.boundingBox())!;
  expect(Math.abs(box.x + box.width / 2 - 720)).toBeLessThan(2);
  expect(Math.abs(box.y + box.height / 2 - 450)).toBeLessThan(2);
  await page.keyboard.press("Escape");
  await expect(dlg).toHaveCount(0);
});
