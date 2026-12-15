import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { expect, test } from "@playwright/test";
import { E2E_DIR } from "../playwright.config";
import { signIn, watchErrors } from "./helpers";

const H = { "x-nanopanel": "1" };
// runs psql in the test server; the agent of the sandbox uses the same script
const PG = process.env.NANOPANEL_TEST_PG;
const pg = (sql: string) => execFileSync(PG!, ["psql", "-X", "-At", "-d", "postgres", "-c", sql]).toString().trim();

test("PostgreSQL page: opens from the cards, settings, restart, limits, stop a query", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.skip(!PG, "no PostgreSQL test server");
  test.setTimeout(240_000);
  // the config an older panel wrote
  const c = `${E2E_DIR}/sys/postgresql/16/main`;
  mkdirSync(`${c}/conf.d`, { recursive: true });
  writeFileSync(`${c}/postgresql.conf`, "");
  writeFileSync(`${c}/conf.d/90-nanopanel.conf`, "# Managed by NanoPanel\nlisten_addresses = '127.0.0.1'\nshared_buffers = 128MB\nmax_connections = 50\nwork_mem = 4MB\nlog_min_messages = warning\n");
  execFileSync(PG!, ["restart", `${c}/conf.d/90-nanopanel.conf`]);
  pg("DROP DATABASE IF EXISTS sa_pgshop WITH (FORCE)");
  pg("DROP ROLE IF EXISTS sa_pgshop");

  const errors = watchErrors(page);
  await signIn(page);
  const r = await page.request.post("/api/databases", { data: { name: "pgshop", engine: "postgres" }, headers: H });
  expect(r.ok(), await r.text()).toBeTruthy();

  // a click on the card opens the page; its switch and buttons still work
  await page.goto("/services");
  const card = page.getByTestId("svc-postgresql");
  await expect(card).toContainText("Running");
  await card.getByRole("switch").click();
  const dlg = page.getByRole("dialog");
  await expect(dlg).toContainText("Stop PostgreSQL?");
  await dlg.getByRole("button", { name: "Cancel" }).click();
  await card.getByText("For apps that need PostgreSQL").click({ force: true });
  await expect(page).toHaveURL(/\/databases\/postgresql$/);
  await page.goto("/databases");
  await page.getByTestId("pg-card").click();
  await expect(page).toHaveURL(/\/databases\/postgresql$/);

  const status = page.getByTestId("pg-status");
  const row = page.getByTestId("pg-databases").getByRole("row", { name: /sa_pgshop/ });
  await expect(status).toContainText("/ 50");
  await expect(status).toContainText("Cache hit rate");
  await expect(row).toContainText("/ 10");
  await expect(page.getByTestId("not-saved-yet")).toBeVisible();

  const form = page.getByTestId("pg-settings");
  const save = form.getByRole("button", { name: "Save" });
  const max = form.getByLabel("Max connections");
  await expect(form.getByLabel("Listens on")).toBeDisabled();
  for (const bad of ["201", "5", "abc", "", "50'; DROP"]) {
    await max.fill(bad);
    await expect(form.getByText("Enter a number from 20 to 200.")).toBeVisible();
    await expect(save).toBeDisabled();
  }
  await form.getByRole("button", { name: "Reset to recommended" }).click();
  await max.fill("60");
  await form.getByLabel("Shared buffers (MB)").fill("192");
  await form.getByLabel("Work memory (MB)").fill("32");
  await expect(page.getByTestId("warn-workmem")).toBeVisible();
  await form.getByLabel("Work memory (MB)").fill("8");
  await form.getByRole("button", { name: /Safety timeouts/ }).click();
  await expect(form.getByLabel("Statement timeout (seconds)")).toHaveValue("30");
  await form.getByLabel("Statement timeout (seconds)").fill("0");
  await expect(page.getByTestId("warn-no-timeout")).toBeVisible();

  // turning the timeout off needs one more yes
  await save.click();
  await expect(dlg).toContainText("only change after a restart");
  await expect(dlg.getByRole("button", { name: "Apply now" })).toBeDisabled();
  await dlg.getByRole("switch", { name: /turn the statement timeout off/ }).click();
  await expect(dlg.getByRole("button", { name: "Apply now" })).toBeEnabled();
  await dlg.getByRole("button", { name: "Cancel" }).click();
  await form.getByLabel("Statement timeout (seconds)").fill("120");
  await save.click();
  await dlg.getByRole("button", { name: "Apply now" }).click();
  await expect(page.getByText(/need a PostgreSQL restart: max_connections, shared_buffers/)).toBeVisible({ timeout: 20_000 });
  expect([pg("SHOW work_mem"), pg("SHOW statement_timeout"), pg("SHOW max_connections")]).toEqual(["8MB", "2min", "50"]);

  await expect(page.getByTestId("restart-needed")).toContainText("max_connections, shared_buffers", { timeout: 20_000 });
  await page.getByRole("button", { name: "Restart now" }).click();
  await expect(dlg).toContainText("loses its database connection");
  await dlg.getByRole("button", { name: "Restart", exact: true }).click();
  await expect(page.getByText("PostgreSQL restarted.")).toBeVisible({ timeout: 90_000 });
  await expect(page.getByTestId("restart-needed")).toHaveCount(0, { timeout: 20_000 });
  await expect(status).toContainText("/ 60", { timeout: 20_000 });

  // connections per database
  const limit = page.getByTestId("pg-limit");
  await limit.getByLabel("Limit per database").fill("30");
  await limit.getByRole("button", { name: "Apply to all databases" }).click();
  await dlg.getByRole("button", { name: "Apply limit" }).click();
  // every query goes through a container here, so the refresh takes a few seconds
  await expect(page.getByText(/can now open 30 connections. Set on 1 existing/)).toBeVisible({ timeout: 20_000 });
  await expect(row).toContainText("/ 30", { timeout: 20_000 });
  expect(pg("SELECT rolconnlimit FROM pg_roles WHERE rolname = 'sa_pgshop'")).toBe("30");
  await max.fill("20");
  await expect(page.getByTestId("warn-shops")).toBeVisible();
  await max.fill("60");

  // a long query of a shop can be stopped
  const long = spawn(PG!, ["psql", "-X", "-U", "sa_pgshop", "-d", "sa_pgshop", "-c", "SELECT pg_sleep(100)"], { stdio: "ignore" });
  const longest = page.getByTestId("pg-longest");
  await expect(longest).toContainText("pg_sleep(100)", { timeout: 30_000 });
  if (process.env.NP_SHOT_PG) await page.screenshot({ path: process.env.NP_SHOT_PG, fullPage: true });
  await longest.getByRole("button", { name: "Stop query" }).click();
  await dlg.getByRole("button", { name: "Stop query" }).click();
  await expect(page.getByText("The query in sa_pgshop was stopped.")).toBeVisible({ timeout: 20_000 });
  expect(pg("SELECT count(*) FROM pg_stat_activity WHERE usename = 'sa_pgshop'")).toBe("0");
  long.kill();

  await page.getByRole("button", { name: "View slow query log" }).click();
  await expect(page.getByTestId("slow-log")).toContainText("Nothing logged yet");
  await dlg.getByRole("button", { name: "Close" }).click();

  await page.setViewportSize({ width: 375, height: 812 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBeTruthy();
  const del = await page.request.delete("/api/databases/standalone/sa_pgshop", { data: { confirm: "sa_pgshop" }, headers: H });
  expect(del.ok(), await del.text()).toBeTruthy();
  expect(errors).toEqual([]);
});
