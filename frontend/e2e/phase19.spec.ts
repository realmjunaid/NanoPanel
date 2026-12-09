import { execFileSync } from "node:child_process";
import { expect, test } from "@playwright/test";
import { signIn, watchErrors } from "./helpers";

function pg(sql: string) {
  try {
    return execFileSync("setpriv", ["--reuid=postgres", "--regid=postgres", "--init-groups", "/usr/bin/psql", "-X", "-At", "-d", "postgres", "-c", sql]).toString().trim();
  } catch {
    return null;
  }
}

test("PostgreSQL: Services page, create a PostgreSQL database, delete it", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.skip(pg("SELECT 1") === null, "no PostgreSQL running");
  test.setTimeout(120_000);
  pg("DROP DATABASE IF EXISTS sa_e2epg");
  pg("DROP ROLE IF EXISTS sa_e2epg");
  const errors = watchErrors(page);
  await signIn(page);

  await page.goto("/services");
  const row = page.getByTestId("svc-data").getByText("PostgreSQL", { exact: true });
  await expect(row).toBeVisible();
  await expect(page.getByTestId("svc-data")).toContainText("Running");

  await page.goto("/databases");
  await page.getByLabel("Type").selectOption("postgres");
  await page.getByLabel("Name", { exact: true }).fill("e2epg");
  await page.getByRole("button", { name: "Create database" }).click();
  const made = page.getByTestId("db-created");
  await expect(made).toContainText("sa_e2epg");
  await expect(made).toContainText("postgresql://sa_e2epg:");
  await expect(made).toContainText("5432");
  expect(pg("SELECT count(*) FROM pg_database WHERE datname='sa_e2epg'")).toBe("1");

  const dbrow = page.getByTestId("db-sa_e2epg");
  await expect(dbrow).toContainText("PostgreSQL");
  await dbrow.getByRole("button", { name: "Show" }).click();
  await expect(dbrow.getByTestId("db-url")).toContainText("postgresql://sa_e2epg:");
  await dbrow.getByRole("button", { name: "Delete" }).click();
  await page.getByRole("dialog").getByRole("textbox").fill("sa_e2epg");
  await page.getByRole("dialog").getByRole("button", { name: "Delete database" }).click();
  await expect(page.getByTestId("db-sa_e2epg")).toHaveCount(0);
  expect(pg("SELECT count(*) FROM pg_database WHERE datname='sa_e2epg'")).toBe("0");
  expect(errors).toEqual([]);
});
