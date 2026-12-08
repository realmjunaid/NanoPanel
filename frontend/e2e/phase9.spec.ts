import { appendFileSync, mkdirSync } from "node:fs";
import { expect, test } from "@playwright/test";
import { signIn, watchErrors } from "./helpers";

const LOGS = `${process.env.NANOPANEL_E2E_DIR ?? "/tmp/nanopanel-e2e"}/sys/log/nginx`;
const hit = (n: number, status = 200) => {
  mkdirSync(LOGS, { recursive: true });
  appendFileSync(`${LOGS}/np-monsite.access.log`, `10.0.0.1 - - [08/Dec/2026:10:00:00 +0000] "GET / HTTP/1.1" ${status} 2048 "-" "e2e"\n`.repeat(n));
};

test("monitoring: server charts, projects table, project history", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(120_000);
  const errors = watchErrors(page);
  await signIn(page);

  await page.goto("/projects/new");
  await page.getByRole("tab", { name: "Static" }).click();
  await page.getByLabel("Domain", { exact: true }).fill("mon-site.example.com");
  await expect(page.getByLabel("Project name")).toHaveValue("monsite");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "monsite" })).toBeVisible();

  // the first sample only notes where the log ends; later lines count
  hit(1);
  await page.waitForTimeout(2500);
  hit(20);
  hit(5, 502);

  await page.getByRole("link", { name: "Monitoring" }).first().click();
  await expect(page.getByRole("heading", { name: "Monitoring" })).toBeVisible();
  const table = page.getByTestId("monitoring-sites");
  await expect(async () => {
    await page.reload();
    await expect(table.getByRole("row", { name: /monsite/ })).toContainText("25", { timeout: 2000 });
  }).toPass({ timeout: 30_000 });
  await expect(table.getByRole("row", { name: /monsite/ })).toContainText("50 KB");

  // server charts draw lines; the crosshair shows one tooltip for both series
  const net = page.getByTestId("chart-net");
  await expect(net.locator("svg[role=img] path")).toHaveCount(2);
  await expect(net.getByText("In", { exact: true })).toBeVisible();
  const svg = net.locator("svg[role=img]");
  const box = (await svg.boundingBox())!;
  await page.mouse.move(box.x + box.width - 20, box.y + box.height / 2);
  const tip = net.getByRole("status");
  await expect(tip).toContainText("In");
  await expect(tip).toContainText("Out");
  // table view of the same data
  await page.getByRole("button", { name: "Show CPU as a table" }).click();
  await expect(page.getByTestId("chart-cpu").getByRole("table")).toContainText("%");
  await page.getByRole("button", { name: "Show CPU as a chart" }).click();
  await page.getByRole("radio", { name: "24h" }).click();
  await expect(page.getByRole("radio", { name: "24h" })).toHaveAttribute("aria-checked", "true");
  await expect(page.getByTestId("chart-ram").locator("svg[role=img] path")).toHaveCount(1);

  // the project's own history on its Resources tab
  await table.getByRole("link", { name: "monsite" }).click();
  await page.getByRole("tab", { name: "Resources" }).click();
  const req = page.getByTestId("site-chart-requests");
  await expect(req.locator("svg[role=img] path")).toHaveCount(2);
  await page.getByRole("button", { name: "Show Requests as a table" }).click();
  await expect(req.getByRole("table")).toContainText("/min");
  await expect(page.getByTestId("site-chart-disk")).toContainText("Quota");

  expect(errors).toEqual([]);
});
