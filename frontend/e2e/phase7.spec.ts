import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { expect, test } from "@playwright/test";
import { signIn, watchErrors } from "./helpers";

const SYS = `${process.env.NANOPANEL_E2E_DIR ?? "/tmp/nanopanel-e2e"}/sys`;
function fakeOls(on: boolean) {
  if (!on) return rmSync(`${SYS}/lsws/conf/httpd_config.conf`, { force: true });
  mkdirSync(`${SYS}/lsws/conf`, { recursive: true });
  mkdirSync(`${SYS}/lsws/lsphp83/bin`, { recursive: true });
  writeFileSync(`${SYS}/lsws/conf/httpd_config.conf`, "serverName e2e\n");
  writeFileSync(`${SYS}/lsws/lsphp83/bin/lsphp`, "");
}
test.afterAll(() => fakeOls(false));

test("files, .env, cron and logs", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(120_000);
  fakeOls(true);
  const errors = watchErrors(page);
  await signIn(page);

  await page.goto("/projects/new");
  await page.getByRole("tab", { name: "PHP" }).click();
  await page.getByRole("radio", { name: /Laravel/ }).click();
  await page.getByLabel("Domain", { exact: true }).fill("lara.example.com");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "lara" })).toBeVisible();

  // ---- files ----
  await page.getByRole("tab", { name: "Files" }).click();
  const list = page.getByTestId("file-list");
  await expect(list).toContainText("app");
  await page.getByRole("button", { name: "New folder" }).click();
  await page.getByRole("dialog").getByLabel("Name").fill("notes");
  await page.getByRole("button", { name: "OK" }).click();
  await list.getByRole("button", { name: "notes", exact: true }).click();
  await expect(list).toContainText("Empty folder");
  await page.getByTestId("file-upload").setInputFiles({ name: "hello.txt", mimeType: "text/plain", buffer: Buffer.from("first line\n") });
  await expect(page.getByText("Uploaded.")).toBeVisible();
  await expect(page.getByTestId("file-hello.txt")).toBeVisible();

  // edit and save
  await list.getByRole("button", { name: "hello.txt", exact: true }).click();
  const editor = page.getByLabel("File content");
  await expect(editor).toHaveValue("first line\n");
  await editor.fill("edited by e2e\n");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText("Saved.")).toBeVisible();
  await page.getByRole("button", { name: "Close editor" }).click();

  // download
  const [dl] = await Promise.all([page.waitForEvent("download"), page.getByRole("link", { name: "Download hello.txt" }).click()]);
  expect(readFileSync((await dl.path())!, "utf8")).toBe("edited by e2e\n");

  // rename, zip, extract, delete
  await page.getByRole("button", { name: "Rename hello.txt" }).click();
  await page.getByRole("dialog").getByLabel("Name").fill("readme.txt");
  await page.getByRole("button", { name: "OK" }).click();
  await expect(page.getByTestId("file-readme.txt")).toBeVisible();
  await page.getByLabel("Select readme.txt").check();
  await page.getByRole("button", { name: "Zip", exact: true }).click();
  await page.getByRole("dialog").getByLabel("Name").fill("pack.zip");
  await page.getByRole("button", { name: "OK" }).click();
  await expect(page.getByTestId("file-pack.zip")).toBeVisible();
  await page.getByRole("button", { name: "Extract pack.zip" }).click();
  await page.getByLabel("Folder (empty = here)").fill("unpacked");
  await page.getByRole("button", { name: "OK" }).click();
  await list.getByRole("button", { name: "unpacked", exact: true }).click();
  await expect(page.getByTestId("file-readme.txt")).toBeVisible();
  await page.getByRole("button", { name: "Up", exact: true }).click();
  await page.getByRole("button", { name: "Permissions of readme.txt" }).click();
  await page.getByLabel("Permissions (octal, e.g. 644)").fill("600");
  await page.getByRole("button", { name: "OK" }).click();
  await expect(page.getByTestId("file-readme.txt")).toContainText("600");
  await page.getByRole("button", { name: "Delete unpacked" }).click();
  await page.getByLabel("Type delete to confirm").fill("delete");
  await page.getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByTestId("file-unpacked")).toHaveCount(0);

  // ---- Laravel .env ----
  await page.getByRole("tab", { name: "Environment" }).click();
  await page.getByRole("button", { name: "Create .env" }).click();
  await page.getByLabel("File content").fill("APP_ENV=production\n");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText("Saved.")).toBeVisible();

  // ---- cron ----
  await page.getByRole("tab", { name: "Cron" }).click();
  await expect(page.getByText("No cron jobs")).toBeVisible();
  await expect(page.getByLabel("Command")).toHaveValue("php artisan schedule:run");
  await page.getByLabel("Command").fill("echo ok; rm -rf /");
  await page.getByRole("button", { name: "Add job" }).click();
  await expect(page.getByRole("alert").first()).toContainText("command");
  await page.getByLabel("Command").fill("echo e2e-cron-output");
  await page.getByLabel("Common schedules").selectOption({ label: "Hourly" });
  await expect(page.getByRole("textbox", { name: "Schedule" })).toHaveValue("0 * * * *");
  await page.getByRole("button", { name: "Add job" }).click();
  await expect(page.getByText("Cron job added.")).toBeVisible();
  const job = page.getByTestId("cron-1");
  await expect(job).toContainText("echo e2e-cron-output");
  await job.getByRole("button", { name: "Run now" }).click();
  await expect(page.getByText("Job started.")).toBeVisible();
  await job.getByRole("button", { name: "Log" }).click();
  await expect(page.getByTestId("app-logs")).toContainText("e2e-cron-output");

  // ---- logs ----
  await page.getByLabel("Log", { exact: true }).selectOption({ label: "Nginx access" });
  await expect(page.getByTestId("app-logs")).toContainText("No output yet.");
  await expect(page.getByLabel("Log", { exact: true }).locator("option")).toContainText(["Nginx access", "Nginx errors", "PHP / OpenLiteSpeed errors", "OpenLiteSpeed access", "Cron: echo e2e-cron-output"]);

  // pause and delete the job
  await page.getByRole("tab", { name: "Cron" }).click();
  await job.getByRole("switch", { name: "On" }).click();
  await expect(job).toContainText("Paused");
  await page.getByRole("button", { name: "Delete job 1" }).click();
  await page.getByLabel("Type delete to confirm").fill("delete");
  await page.getByRole("button", { name: "Delete job", exact: true }).click();
  await expect(page.getByText("No cron jobs")).toBeVisible();

  expect(errors).toEqual([]);
});
