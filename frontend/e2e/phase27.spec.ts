import { execFileSync } from "node:child_process";
import { expect, test } from "@playwright/test";
import { signIn, watchErrors } from "./helpers";

const H = { "x-nanopanel": "1" };

function mariadb(sql: string) {
  try {
    return execFileSync("mariadb", ["-uroot", "-N", "-e", sql]).toString().trim();
  } catch {
    return null;
  }
}

test("MariaDB page: opens from the cards, settings apply live, limits, restart", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.skip(mariadb("SELECT 1") === null, "no MariaDB running");
  test.setTimeout(180_000);
  mariadb("SET GLOBAL max_connections = 151; SET GLOBAL wait_timeout = 28800; DROP DATABASE IF EXISTS sa_shopone; DROP USER IF EXISTS 'sa_shopone'@'localhost'; DROP USER IF EXISTS 'sa_shopone'@'127.0.0.1';");
  const errors = watchErrors(page);
  await signIn(page);
  const r = await page.request.post("/api/databases", { data: { name: "shopone", engine: "mysql" }, headers: H });
  expect(r.ok(), await r.text()).toBeTruthy();

  // a click on the card itself opens the page, from Services and from Databases
  await page.goto("/services");
  await expect(page.getByTestId("svc-mariadb")).toContainText("Running");
  await page.getByTestId("svc-mariadb").click();
  await expect(page).toHaveURL(/\/databases\/mariadb$/);
  await page.goto("/databases");
  await expect(page.getByTestId("mariadb-card")).toContainText("Running");
  await page.getByTestId("mariadb-card").click();
  await expect(page).toHaveURL(/\/databases\/mariadb$/);

  const status = page.getByTestId("mariadb-status");
  const row = page.getByTestId("mariadb-databases").getByRole("row", { name: /sa_shopone/ });
  await expect(status).toContainText("Running");
  await expect(status).toContainText("/ 151");
  await expect(status).toContainText("Buffer pool hit rate");
  await expect(row).toContainText("/ 10");
  await expect(page.getByTestId("not-saved-yet")).toBeVisible();

  const form = page.getByTestId("mariadb-settings");
  await expect(form.getByLabel("Listens on")).toBeDisabled();
  const save = form.getByRole("button", { name: "Save" });
  const max = form.getByLabel("Max connections");
  for (const bad of ["501", "5", "abc", "", "100; DROP", "1e2"]) {
    await max.fill(bad);
    await expect(form.getByText("Enter a number from 20 to 500.")).toBeVisible();
    await expect(save).toBeDisabled();
  }
  // the memory warning follows this machine's RAM
  await max.fill("500");
  await form.getByLabel("Buffer pool (MB)").fill("2048");
  const ram = (await (await page.request.get("/api/databases/mariadb")).json()).ram_mb as number;
  await expect(page.getByTestId("warn-ram")).toHaveCount(3048 > ram * 0.7 ? 1 : 0);
  await form.getByRole("button", { name: "Reset to recommended" }).click();
  await expect(form.getByLabel("Wait timeout (seconds)")).toHaveValue("300");

  await max.fill("180");
  await form.getByRole("button", { name: /Advanced/ }).click();
  await form.getByRole("switch", { name: "Slow query log" }).click();
  await form.getByLabel("Slow query time (seconds)").fill("0.5");
  await form.getByLabel("Write to disk").selectOption("faster");
  await expect(form.getByText(/lose up to 1 second/)).toBeVisible();
  await form.getByRole("switch", { name: "Performance schema" }).click();
  await expect(form.getByText(/only changes after you restart/)).toBeVisible();
  await form.getByRole("switch", { name: "Performance schema" }).click();
  await save.click();
  const dlg = page.getByRole("dialog");
  await expect(dlg).toContainText("live MariaDB");
  expect(mariadb("SELECT @@global.max_connections")).toBe("151");
  await dlg.getByRole("button", { name: "Apply now" }).click();
  await expect(page.getByText(/using the new settings now/)).toBeVisible();
  await expect(status).toContainText("/ 180");
  expect(mariadb("SELECT @@global.max_connections, @@global.wait_timeout, @@global.slow_query_log, @@global.innodb_flush_log_at_trx_commit")).toBe("180\t300\t1\t2");
  await expect(page.getByTestId("not-saved-yet")).toHaveCount(0);

  // connections per database
  const limit = page.getByTestId("mariadb-limit");
  await limit.getByLabel("Limit per database").fill("51");
  await expect(limit.getByRole("button", { name: "Apply to all databases" })).toBeDisabled();
  await limit.getByLabel("Limit per database").fill("25");
  await limit.getByRole("button", { name: "Apply to all databases" }).click();
  await dlg.getByRole("button", { name: "Apply limit" }).click();
  await expect(row).toContainText("/ 25");
  await max.fill("20");
  await expect(page.getByTestId("warn-shops")).toContainText("but max connections is 20");
  await max.fill("180");

  await page.getByRole("button", { name: "View slow query log" }).click();
  await expect(page.getByTestId("slow-log")).toContainText("Nothing logged yet");
  await dlg.getByRole("button", { name: "Close" }).click();

  await page.getByRole("button", { name: "Restart MariaDB" }).click();
  await expect(dlg).toContainText("loses its database connection");
  await dlg.getByRole("button", { name: "Restart", exact: true }).click();
  await expect(page.getByText("MariaDB restarted.")).toBeVisible({ timeout: 60_000 });
  // a fresh start has more disk reads than requests: no negative percentage
  await expect(status).toContainText(/Warming up|Buffer pool hit rate\d/);

  if (process.env.NP_SHOT) await page.screenshot({ path: process.env.NP_SHOT, fullPage: true });
  await page.setViewportSize({ width: 375, height: 812 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBeTruthy();
  await page.request.delete("/api/databases/standalone/sa_shopone", { data: { confirm: "sa_shopone" }, headers: H });
  expect(errors).toEqual([]);
});
