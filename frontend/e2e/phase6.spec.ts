import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { expect, test } from "@playwright/test";
import { signIn, watchErrors } from "./helpers";

// the e2e agent counts OpenLiteSpeed as installed while this file exists
const OLS = `${process.env.NANOPANEL_E2E_DIR ?? "/tmp/nanopanel-e2e"}/sys/lsws`;
function fakeOls(on: boolean) {
  if (!on) return rmSync(`${OLS}/conf/httpd_config.conf`, { force: true });
  mkdirSync(`${OLS}/conf`, { recursive: true });
  mkdirSync(`${OLS}/lsphp83/bin`, { recursive: true });
  writeFileSync(`${OLS}/conf/httpd_config.conf`, "serverName e2e\n");
  writeFileSync(`${OLS}/lsphp83/bin/lsphp`, "");
}

function mariadb(sql: string) {
  try {
    return execFileSync("mariadb", ["-uroot", "-N", "-e", sql]).toString().trim();
  } catch {
    return null;
  }
}

test("databases: create, tables, import, export, password, delete; WordPress tab", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.skip(mariadb("SELECT 1") === null, "no MariaDB running");
  test.setTimeout(120_000);
  // left over from an earlier run (the panel's data dir is fresh each run)
  mariadb("DROP DATABASE IF EXISTS shopdb_main; DROP USER IF EXISTS 'shopdb_main'@'localhost'; DROP DATABASE IF EXISTS wpdb_wp; DROP USER IF EXISTS 'wpdb_wp'@'localhost';");
  fakeOls(true);
  const errors = watchErrors(page);
  await signIn(page);

  await page.goto("/databases");
  await expect(page.getByTestId("db-server")).toContainText("Running");

  await page.goto("/projects/new");
  await page.getByRole("tab", { name: "PHP" }).click();
  await page.getByLabel("Project name").fill("shopdb");
  await page.getByLabel("Domain", { exact: true }).fill("shopdb.example.com");
  // one-click WordPress form: checks before anything is created
  await expect(page.getByRole("button", { name: "Create and install WordPress" })).toBeDisabled();
  await expect(page.getByText("Enter the admin email.")).toBeVisible();
  await page.getByLabel("Admin email").fill("me@example.com");
  await page.getByLabel("Admin password").fill("short");
  await expect(page.getByText("at least 12 characters", { exact: false }).first()).toBeVisible();
  await page.getByLabel("Admin user").fill("admin");
  await expect(page.getByText(/first name attackers try/)).toBeVisible();
  await page.getByRole("button", { name: "Generate" }).click();
  await expect(page.getByRole("button", { name: "Create and install WordPress" })).toBeEnabled();
  // this test only needs the project
  await page.getByRole("switch", { name: /Install WordPress now/ }).click();
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "shopdb" })).toBeVisible();

  await page.getByRole("tab", { name: "Database" }).click();
  await page.getByLabel("Name").fill("Bad-Name");
  await page.getByRole("button", { name: "Create database" }).click();
  await expect(page.getByRole("alert").first()).toContainText("database names look like");
  await page.getByLabel("Name").fill("main");
  await page.getByRole("button", { name: "Create database" }).click();
  await expect(page.getByTestId("db-created")).toContainText("shopdb_main");
  const row = page.getByTestId("db-shopdb_main");
  await expect(row).toBeVisible();

  await row.getByRole("button", { name: "Tables" }).click();
  await expect(row).toContainText("No tables yet.");

  await page.getByTestId("import-shopdb_main").setInputFiles({
    name: "dump.sql", mimeType: "application/sql",
    buffer: Buffer.from("CREATE TABLE products (id INT PRIMARY KEY, name TEXT);\nINSERT INTO products VALUES (1,'a'),(2,'b');\n"),
  });
  await expect(page.getByText("Import finished.")).toBeVisible();
  await expect(page.getByTestId("tables-shopdb_main")).toContainText("products");

  // export is a gzip download
  const [dl] = await Promise.all([page.waitForEvent("download"), row.getByRole("link", { name: "Export" }).click()]);
  expect(dl.suggestedFilename()).toMatch(/^shopdb_main-\d+\.sql\.gz$/);
  const body = readFileSync((await dl.path())!);
  expect([body[0], body[1]]).toEqual([0x1f, 0x8b]);

  // password: show, then a new one
  await row.getByRole("button", { name: "Show" }).click();
  const pw1 = await row.getByTestId("db-password").textContent();
  expect(pw1).toHaveLength(24);
  await row.getByRole("button", { name: "New password" }).click();
  await expect(row.getByTestId("db-password")).not.toHaveText(pw1!);

  await page.goto("/databases");
  await expect(page.getByTestId("all-dbs")).toContainText("shopdb_main");

  await page.goto("/projects/shopdb");
  await page.getByRole("tab", { name: "Database" }).click();
  await page.getByTestId("db-shopdb_main").getByRole("button", { name: "Delete" }).click();
  await page.getByLabel("Type shopdb_main to confirm").fill("shopdb_main");
  await page.getByRole("button", { name: "Delete database" }).click();
  await expect(page.getByText("No databases")).toBeVisible();
  expect(mariadb("SHOW DATABASES LIKE 'shopdb_main'")).toBe("");

  // WordPress project: install form (the download itself needs a real server)
  await page.goto("/projects/new");
  await page.getByRole("tab", { name: "PHP" }).click();
  await page.getByLabel("Project name").fill("wpdb");
  await page.getByLabel("Domain", { exact: true }).fill("wpdb.example.com");
  await page.getByRole("switch", { name: /Install WordPress now/ }).click();
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "wpdb" })).toBeVisible();
  await page.getByRole("tab", { name: "WordPress" }).click();
  await expect(page.getByRole("button", { name: "Install WordPress" })).toBeVisible();
  await expect(page.getByLabel("Admin password")).toHaveValue(/.{20}/);
  await page.getByLabel("Admin email").fill("me@example.com");
  await page.getByLabel("Admin password").fill("short");
  await page.getByRole("button", { name: "Install WordPress" }).click();
  await expect(page.getByRole("alert").first()).toContainText("12-200");

  expect(errors).toEqual([]);
});

test.afterAll(() => fakeOls(false));
