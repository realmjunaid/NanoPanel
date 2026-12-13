import { test, expect } from "@playwright/test";
import { deleteProject, signIn, watchErrors } from "./helpers";

const H = { "x-nanopanel": "1" };

test("bandwidth: home tile, monitoring card, server quota, project limit", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(120_000);
  const errors = watchErrors(page);
  await signIn(page);
  const r = await page.request.post("/api/sites", { data: { name: "bwsite", kind: "static", domain: "bw.example.com" }, headers: H });
  expect(r.ok(), await r.text()).toBeTruthy();

  // Home: the Load tile is now bandwidth
  await page.goto("/");
  const tile = page.getByTestId("stat-bandwidth");
  await expect(tile).toContainText("Bandwidth this month");
  await expect(tile).toContainText("resets");
  await expect(page.getByTestId("stats")).not.toContainText("Load");

  // Monitoring: card next to the Load chart, set the server quota
  await page.goto("/monitoring");
  await expect(page.getByTestId("chart-load")).toBeVisible();
  const card = page.getByTestId("server-bandwidth");
  await expect(card).toContainText("no quota set");
  await card.getByRole("button", { name: "Set the server's monthly bandwidth" }).click();
  await page.getByLabel("Monthly bandwidth (TB)").fill("16");
  await page.getByLabel("Count starts again on day").selectOption("5");
  await page.getByTestId("save-bandwidth-plan").click();
  await expect(card).toContainText("of 16.0 TB");
  await expect(page.getByTestId("bandwidth-projects")).toContainText("bwsite");
  await page.goto("/");
  await expect(page.getByTestId("stat-bandwidth")).toContainText("of 16.0 TB");

  // project: Resources tab has the bandwidth card and the limit
  await page.goto("/projects/bwsite");
  await page.getByRole("tab", { name: "Resources" }).click();
  const pb = page.getByTestId("project-bandwidth");
  await expect(pb).toContainText("sent this month");
  await pb.getByTestId("bandwidth-limit").selectOption("100");
  await pb.getByLabel(/Pause the project when the limit is reached/).check();
  await pb.getByTestId("save-bandwidth-limit").click();
  await expect(pb).toContainText("of 100 GB this month");
  const v = await (await page.request.get("/api/sites/bwsite/bandwidth", { headers: H })).json();
  expect(v.limit).toEqual({ monthly_gb: 100, stop: true });
  expect(v.paused).toBe(false);
  // a custom value
  await pb.getByTestId("bandwidth-limit").selectOption("custom");
  await pb.getByLabel("Limit in GB").fill("75");
  await pb.getByTestId("save-bandwidth-limit").click();
  await expect(pb).toContainText("of 75.0 GB this month");

  // reset the quota so other tests see the default
  await page.request.put("/api/settings/bandwidth", { data: { quota_gb: 0, reset_day: 1 }, headers: H });
  await deleteProject(page, "bwsite");
  expect(errors).toEqual([]);
});

test("theme colour: picked in Settings, kept after reload", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  await signIn(page);
  await page.goto("/settings");
  const picker = page.getByTestId("accent-picker");
  await expect(picker.getByRole("radio", { name: "Blue" })).toHaveAttribute("aria-checked", "true");
  await picker.getByRole("radio", { name: "Violet" }).click();
  await expect(page.locator("html")).toHaveAttribute("data-accent", "violet");
  const accent = () => page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--accent").trim());
  expect(await accent()).toBe("#7c3aed");
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("data-accent", "violet");
  await expect(page.getByTestId("accent-picker").getByRole("radio", { name: "Violet" })).toHaveAttribute("aria-checked", "true");
  await page.getByTestId("accent-picker").getByRole("radio", { name: "Blue" }).click();
  await expect(page.locator("html")).not.toHaveAttribute("data-accent", /.+/);
  expect(await accent()).toBe("#2563eb");
});
