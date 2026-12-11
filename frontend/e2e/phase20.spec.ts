import { expect, test } from "@playwright/test";
import { signIn, watchErrors } from "./helpers";

async function del(page: import("@playwright/test").Page, name: string) {
  await page.goto(`/containers/${name}`);
  await page.getByRole("tab", { name: "Danger zone" }).click();
  await page.getByTestId("delete-container").click();
  await page.getByRole("dialog").getByRole("textbox").fill(name);
  await page.getByRole("dialog").getByRole("button", { name: "Delete" }).click();
  await expect(page).toHaveURL(/\/projects$/);
}

test("Containers: install Podman, refuse a malicious compose file, run a Compose app and an AI agent", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(180_000);
  const errors = watchErrors(page);
  await signIn(page);

  // New Project has a Containers tab
  await page.goto("/projects/new");
  await page.getByTestId("tab-containers").click();
  await expect(page.getByRole("heading", { name: "New container project" })).toBeVisible();

  // Podman is installed on demand
  await expect(page.getByTestId("runtime-card")).toBeVisible();
  await page.getByTestId("install-podman").click();
  await expect(page.getByTestId("runtime-ready")).toBeVisible({ timeout: 60_000 });

  // a compose file asking for root access is refused, with the reason
  await page.getByLabel("Domain", { exact: true }).fill("shop.example.com");
  await page.getByRole("switch", { name: "Start right after creating" }).click();
  const yml = page.getByRole("textbox", { name: "compose.yml" });
  const good = await yml.inputValue();
  await yml.fill(good.replace("    image: docker.io/library/nginx:1.27\n", "    image: docker.io/library/nginx:1.27\n    privileged: true\n    cap_add: [SYS_ADMIN]\n"));
  await page.getByTestId("create-container").click();
  const err = page.getByRole("alert").filter({ hasText: "privileged" });
  await expect(err).toBeVisible();
  await expect(err).toContainText("cap_add");

  // the sample file is accepted and the project page opens
  await yml.fill(good);
  await page.getByRole("textbox", { name: ".env" }).fill("PASSWORD=very-secret-value\n");
  await page.getByTestId("create-container").click();
  await expect(page).toHaveURL(/\/containers\/shop$/);
  await expect(page.getByRole("heading", { name: "shop" })).toBeVisible();

  // buttons
  await page.getByTestId("action-down").click();
  await expect(page.getByText("is stopped")).toBeVisible();
  await page.getByTestId("action-restart").click();
  await expect(page.getByRole("alert").filter({ hasText: "press Up" })).toBeVisible();
  await page.getByTestId("action-up").click();
  await expect(page.getByText(/^Started\./)).toBeVisible();
  await expect(page.getByTestId("container-services")).toContainText("web");
  await expect(page.getByTestId("container-services")).toContainText("active", { timeout: 20_000 });

  // logs
  await page.getByRole("tab", { name: "Logs" }).click();
  await expect(page.getByTestId("container-logs")).not.toHaveText("Loading...");

  // compose editor: shown on request, checked again on save
  await page.getByRole("tab", { name: "Settings" }).click();
  await page.getByTestId("open-compose").click();
  const ed = page.getByRole("textbox", { name: "compose.yml" });
  await expect(ed).toHaveValue(/nginx:1.27/);
  await expect(page.getByRole("textbox", { name: ".env" })).toHaveValue(/very-secret-value/);
  await ed.fill((await ed.inputValue()) + "    cap_add: [SYS_ADMIN]\n");
  await page.getByTestId("save-compose").click();
  await expect(page.getByRole("alert").filter({ hasText: "cap_add" })).toBeVisible();

  // limits
  await page.getByRole("tab", { name: "Resources" }).click();
  await page.getByLabel("RAM (MB)").fill("0");
  await page.getByTestId("save-limits").click();
  await expect(page.getByRole("alert").filter({ hasText: "RAM, CPU and process limit" })).toBeVisible();
  await page.getByLabel("RAM (MB)").fill("768");
  await page.getByTestId("save-limits").click();
  await expect(page.getByText("Limits saved.")).toBeVisible();

  // backups: made and restored like any project's
  await page.getByRole("tab", { name: "Backups" }).click();
  await page.getByRole("button", { name: "Backup now" }).click();
  await expect(page.getByText("Backup created.")).toBeVisible();
  await expect(page.getByTestId("backups").locator("li")).toHaveCount(1);
  await page.getByTestId("backups").getByRole("button", { name: "Restore" }).click();
  await page.getByRole("dialog").getByRole("textbox").fill("shop");
  await page.getByRole("dialog").getByRole("button", { name: "Restore" }).click();
  await expect(page.getByText("Restored. The previous state was saved as a backup.")).toBeVisible({ timeout: 30_000 });
  await expect(page.getByTestId("backups").locator("li")).toHaveCount(2);

  // an AI agent: no YAML, a dashboard password, secrets stay hidden
  await page.goto("/containers/new");
  await page.getByTestId("pick-n8n").click();
  await expect(page.getByRole("textbox", { name: "compose.yml" })).toHaveCount(0);
  await page.getByLabel("Domain", { exact: true }).fill("flow.example.com");
  await page.getByTestId("create-container").click();
  await expect(page).toHaveURL(/\/containers\/flow$/);
  await page.getByRole("tab", { name: "Settings" }).click();
  await expect(page.getByText("Encryption key for saved credentials (saved)")).toBeVisible();
  const key = page.getByLabel(/Encryption key/);
  await expect(key).toHaveValue("");
  await expect(page.getByText("/webhook/")).toBeVisible();
  await page.getByLabel("Timezone").fill("../../etc");
  await page.getByTestId("save-agent").click();
  await expect(page.getByRole("alert").filter({ hasText: "timezone" })).toBeVisible();

  // both are on the Projects page
  await page.goto("/projects");
  const list = page.getByTestId("container-projects");
  await expect(list).toContainText("shop");
  await expect(list).toContainText("n8n");

  await del(page, "shop");
  await del(page, "flow");
  await expect(page.getByTestId("container-projects")).toHaveCount(0);
  expect(errors).toEqual([]);
});
