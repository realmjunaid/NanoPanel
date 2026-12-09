import { execFileSync } from "node:child_process";
import { expect, test } from "@playwright/test";
import { deleteProject, signIn, watchErrors } from "./helpers";

function mariadb(sql: string) {
  try {
    return execFileSync("mariadb", ["-uroot", "-N", "-e", sql]).toString().trim();
  } catch {
    return null;
  }
}

test("your own databases: create, connect to a project, disconnect, delete", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.skip(mariadb("SELECT 1") === null, "no MariaDB running");
  test.setTimeout(120_000);
  mariadb("DROP DATABASE IF EXISTS sa_e2edb; DROP USER IF EXISTS 'sa_e2edb'@'localhost'; DROP USER IF EXISTS 'sa_e2edb'@'127.0.0.1';");
  const errors = watchErrors(page);
  await signIn(page);

  // a Node.js project to connect to
  const made = await page.evaluate(async () => {
    const r = await fetch("/api/sites", { method: "POST", headers: { "content-type": "application/json", "x-nanopanel": "1" },
      body: JSON.stringify({ name: "dbapp", kind: "node", domain: "dbapp.example.com", www_redirect: false, app: { node: "22", start_cmd: "node a.js" } }) });
    return r.status;
  });
  expect(made).toBe(200);

  await page.goto("/databases");
  await expect(page.getByTestId("db-server")).toContainText("Running");
  await page.getByLabel("Name", { exact: true }).fill("Bad-Name");
  await page.getByRole("button", { name: "Create database" }).click();
  await expect(page.getByRole("alert").first()).toContainText("database names look like");
  await page.getByLabel("Name", { exact: true }).fill("e2edb");
  await page.getByRole("button", { name: "Create database" }).click();
  const made2 = page.getByTestId("db-created");
  await expect(made2).toContainText("sa_e2edb");
  await expect(made2).toContainText("mysql://sa_e2edb:");
  await expect(made2).toContainText("3306");
  expect(mariadb("SELECT COUNT(*) FROM mysql.user WHERE User='sa_e2edb'")).toBe("2");

  const row = page.getByTestId("db-sa_e2edb");
  await expect(row).toBeVisible();
  await row.getByRole("button", { name: "Show" }).click();
  await expect(row.getByTestId("db-url")).toContainText("@127.0.0.1:3306/sa_e2edb");

  // connect to the project
  await row.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(row.getByTestId("connect-sa_e2edb")).toContainText("Connected to dbapp");
  await page.goto("/projects/dbapp");
  await page.getByRole("tab", { name: "Environment" }).click();
  await page.getByRole("button", { name: "Show values" }).click();
  await expect(page.getByLabel("Environment variables")).toHaveValue(/DATABASE_URL=mysql:\/\/sa_e2edb:/);
  await expect(page.getByLabel("Environment variables")).toHaveValue(/DB_NAME=sa_e2edb/);

  // cannot delete while connected, then disconnect and delete
  await page.goto("/databases");
  await row.getByRole("button", { name: "Delete" }).click();
  await page.getByRole("dialog").getByRole("textbox").fill("sa_e2edb");
  await page.getByRole("dialog").getByRole("button", { name: "Delete database" }).click();
  await expect(page.getByRole("dialog")).toContainText("connected to dbapp");
  await page.keyboard.press("Escape");
  await row.getByRole("button", { name: "Disconnect" }).click();
  await expect(row.getByTestId("connect-sa_e2edb")).not.toContainText("Connected to");
  await row.getByRole("button", { name: "Delete" }).click();
  await page.getByRole("dialog").getByRole("textbox").fill("sa_e2edb");
  await page.getByRole("dialog").getByRole("button", { name: "Delete database" }).click();
  await expect(page.getByTestId("db-sa_e2edb")).toHaveCount(0);
  expect(mariadb("SELECT COUNT(*) FROM mysql.user WHERE User='sa_e2edb'")).toBe("0");

  await deleteProject(page, "dbapp");
  expect(errors).toEqual([]);
});
