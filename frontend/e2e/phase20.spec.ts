import { expect, test } from "@playwright/test";
import { signIn, watchErrors } from "./helpers";

async function del(page: import("@playwright/test").Page, name: string) {
  await page.goto(`/containers/${name}`);
  await page.getByRole("tab", { name: "Danger zone" }).click();
  await page.getByTestId("delete-container").click();
  await page.getByRole("dialog").getByRole("textbox").fill(name);
  await page.getByRole("dialog").getByRole("button", { name: "Delete" }).click();
  await expect(page).toHaveURL(/\/containers$/);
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
  await page.getByLabel("Domain (optional)").fill("shop.example.com");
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

  // files: the project's own folder, same file manager as other projects
  await page.getByRole("tab", { name: "Files" }).click();
  const files = page.getByTestId("file-list");
  await page.getByRole("button", { name: "New folder" }).click();
  await page.getByRole("dialog").getByLabel("Name").fill("notes");
  await page.getByRole("button", { name: "OK" }).click();
  await expect(files.getByRole("button", { name: "notes", exact: true })).toBeVisible();
  await page.getByTestId("file-upload").setInputFiles({ name: "hello.txt", mimeType: "text/plain", buffer: Buffer.from("hi\n") });
  await expect(page.getByText("Uploaded.")).toBeVisible();
  await expect(page.getByTestId("file-hello.txt")).toBeVisible();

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
  await page.getByLabel("Domain (optional)").fill("flow.example.com");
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
  await expect(page.getByText("No container projects yet")).toBeVisible();
  expect(errors).toEqual([]);
});

test("Containers: sidebar page, a template shown as editable compose, the domain added later", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(120_000);
  const errors = watchErrors(page);
  await signIn(page);

  // Containers has its own page in the sidebar
  await page.goto("/");
  await page.getByRole("link", { name: "Containers" }).first().click();
  await expect(page).toHaveURL(/\/containers$/);
  await expect(page.getByRole("heading", { name: "Containers" })).toBeVisible();
  await page.getByTestId("new-container").click();
  await expect(page.getByRole("heading", { name: "New container project" })).toBeVisible();
  if (await page.getByTestId("install-podman").isVisible()) {
    await page.getByTestId("install-podman").click();
    await expect(page.getByTestId("runtime-ready")).toBeVisible({ timeout: 60_000 });
  }

  // an AI agent template: hardened form, its compose can be viewed, then edited
  await page.getByTestId("pick-hermes").click();
  await page.getByTestId("show-agent-compose").click();
  const view = page.getByRole("textbox", { name: "Template compose" });
  await expect(view).toHaveValue(/read_only: true/);
  await expect(view).toHaveValue(/\$\{OPENAI_API_KEY\}/);
  await page.getByTestId("edit-agent-compose").click();
  await expect(page.getByTestId("agent-as-compose")).toBeVisible();
  await expect(page.getByRole("textbox", { name: "compose.yml" })).toHaveValue(/nousresearch|hermes/i);
  await expect(page.getByRole("textbox", { name: ".env" })).toHaveValue(/HERMES_DASHBOARD_BASIC_AUTH_PASSWORD=\S+/);

  // a ready-made compose app: its compose is filled in and can be edited
  const yml = page.getByRole("textbox", { name: "compose.yml" });
  // nanobot and the two LLM gateways (with their own PostgreSQL)
  await page.getByTestId("pick-tpl-nanobot").click();
  await expect(yml).toHaveValue(/nanobot-ai@latest/);
  await expect(page.getByRole("textbox", { name: ".env" })).toHaveValue(/NANOBOT_WEB_PASSWORD=\S+/);
  await expect(page.getByTestId("pick-tpl-nanobot").locator("img")).toHaveAttribute("src", "/logos/nanobot.svg");
  await page.getByTestId("pick-tpl-manifest").click();
  await expect(yml).toHaveValue(/manifestdotbuild\/manifest:latest[\s\S]*postgres:16-alpine|postgres:16-alpine[\s\S]*manifestdotbuild\/manifest:latest/);
  await expect(page.getByTestId("pick-tpl-manifest").locator("img")).toHaveAttribute("src", "/logos/manifest.webp");
  await expect(page.getByTestId("pick-tpl-tiergates").locator("img")).toHaveAttribute("src", "/logos/tiergates.svg");
  await page.getByTestId("pick-tpl-tiergates").click();
  await expect(yml).toHaveValue(/faisalahammad\/tiergates:latest/);
  await page.getByTestId("pick-tpl-uptime-kuma").click();
  await expect(yml).toHaveValue(/louislam\/uptime-kuma:2/);
  // Nod: built from the pinned release, with its own PostgreSQL
  await expect(page.getByTestId("pick-tpl-nod").locator("img")).toHaveAttribute("src", "/logos/nod.png");
  await page.getByTestId("pick-tpl-nod").click();
  await expect(yml).toHaveValue(/refs\/tags\/nod-v0\.11\.1/);
  await expect(yml).toHaveValue(/postgres:17-alpine/);
  await expect(page.getByRole("textbox", { name: ".env" })).toHaveValue(/NOD_POSTGRES_PASSWORD=\S+[\s\S]*NOD_AUTH_TOKEN=\S+[\s\S]*NOD_VAULT_KEY=/);
  await page.getByTestId("pick-tpl-uptime-kuma").click();
  await expect(yml).toHaveValue(/louislam\/uptime-kuma:2/);
  await expect(page.getByTestId("pick-tpl-gitea").locator("[data-logo=gitea] svg")).toBeVisible();
  await expect(page.getByTestId("pick-hermes").locator("img")).toHaveAttribute("src", "/logos/hermes.svg");
  await expect(page.getByTestId("pick-tpl-rakazo").locator("img")).toHaveAttribute("src", "/logos/rakazo.webp");
  await expect(yml).toHaveValue(/127\.0\.0\.1:\d+:3001/);
  await expect(page.getByLabel("Port the domain goes to")).not.toHaveValue("");
  // an edit that asks for root access is refused, a normal edit is deployed
  const good = await yml.inputValue();
  await yml.fill(good.replace("    restart: unless-stopped\n", "    restart: unless-stopped\n    network_mode: host\n"));
  await page.getByRole("switch", { name: "Start right after creating" }).click();
  await page.getByTestId("create-container").click();
  await expect(page.getByRole("alert").filter({ hasText: "network_mode" })).toBeVisible();
  await yml.fill(good.replace("restart: unless-stopped", "restart: always"));
  await expect(page.getByLabel("Title")).toHaveAttribute("placeholder", "Uptime Kuma");
  await page.getByTestId("create-container").click();

  // no domain yet: the project says so and the domain is added later
  await expect(page).toHaveURL(/\/containers\/uptimekuma$/);
  await expect(page.getByText("no domain yet")).toBeVisible();
  await page.getByTestId("add-domain").click();
  await expect(page.getByTestId("container-ssl")).toBeDisabled();
  await page.getByRole("textbox", { name: "Domains" }).fill("status.example.com");
  await page.getByRole("button", { name: "Save domains" }).click();
  await expect(page.getByText("Domains saved.")).toBeVisible();
  await expect(page.getByRole("link", { name: "Open" })).toHaveAttribute("href", "http://status.example.com");
  await expect(page.getByTestId("container-ssl")).toBeEnabled();
  // a temporary domain next to it (the e2e server's IP is 203.0.113.7)
  await page.getByRole("button", { name: "Get temporary domain" }).click();
  await expect(page.getByText("Temporary domain added.")).toBeVisible();
  await expect(page.getByRole("textbox", { name: "Domains" })).toHaveValue("status.example.com\nuptimekuma.203-0-113-7.sslip.io");
  await expect(page.getByRole("button", { name: "Get temporary domain" })).toHaveCount(0);

  // the new project form shows the temporary domain made from the name
  await page.goto("/projects/new");
  await page.getByTestId("tab-containers").click();
  await page.getByRole("switch", { name: /temporary domain/ }).click();
  await expect(page.getByLabel("Domain (optional)")).toHaveCount(0);
  await page.getByLabel("Title").fill("Status Two");
  await expect(page.getByTestId("c-temp-domain")).toContainText("statustwo.203-0-113-7.sslip.io");

  await page.goto("/containers");
  await expect(page.getByTestId("container-projects")).toContainText("Uptime Kuma");
  await del(page, "uptimekuma");
  expect(errors).toEqual([]);
});
