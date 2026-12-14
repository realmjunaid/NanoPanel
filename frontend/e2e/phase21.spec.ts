import { expect, test, type APIRequestContext } from "@playwright/test";
import { signIn, watchErrors } from "./helpers";

async function mcp(request: APIRequestContext, key: string, method: string, params: unknown = {}) {
  return request.post("/mcp", {
    headers: { authorization: `Bearer ${key}`, accept: "application/json, text/event-stream", "mcp-protocol-version": "2025-06-18" },
    data: { jsonrpc: "2.0", id: 1, method, params },
  });
}

test("AI access (MCP): create a key, connect with it, scopes hold, revoke it", async ({ page, request }, info) => {
  test.skip(info.project.name !== "desktop");
  const errors = watchErrors(page);
  await signIn(page);

  // reachable from the sidebar and from Settings
  await page.goto("/settings");
  await page.getByRole("link", { name: "Manage AI keys →" }).click();
  await expect(page.getByRole("heading", { name: "AI access (MCP)" })).toBeVisible();
  await page.goto("/");
  await page.getByRole("navigation", { name: "Main", exact: true }).getByRole("link", { name: "AI access" }).click();
  await expect(page.getByRole("heading", { name: "AI access (MCP)" })).toBeVisible();
  await expect(page.getByTestId("ai-warning")).toContainText("keep the panel port private");
  await expect(page.getByText("No AI keys yet")).toBeVisible();

  // a bad name is refused with a plain message
  await page.getByLabel("Key name").fill("x; rm -rf /");
  await page.getByTestId("create-ai-key").click();
  await expect(page.getByRole("alert").filter({ hasText: "key name" })).toBeVisible();

  // a read key, shown once
  await page.getByLabel("Key name").fill("e2e reader");
  await page.getByLabel("Scope").selectOption("read");
  await expect(page.getByTestId("scope-help")).toContainText("Look only");
  await page.getByTestId("create-ai-key").click();
  const dialog = page.getByRole("dialog", { name: "Copy your new AI key" });
  await expect(dialog).toBeVisible();
  const key = (await dialog.getByTestId("new-ai-key").innerText()).trim();
  expect(key).toMatch(/^npk_[0-9a-f]{40}$/);
  await dialog.getByRole("button", { name: "Done" }).click();

  // the list shows the key's prefix and scope, never the key
  const row = page.getByTestId("ai-key-row").filter({ hasText: "e2e reader" });
  await expect(row).toContainText("read");
  await expect(row).toContainText(key.slice(0, 10));
  await expect(page.getByRole("list", { name: "AI keys" })).not.toContainText(key.slice(10));

  // ready setup snippets, with the URL and the new key
  const url = new URL("/mcp", page.url()).toString();
  await expect(page.getByLabel("MCP URL")).toHaveValue(url);
  await expect(page.getByTestId("client-snippet")).toContainText(`claude mcp add --transport http nanopanel ${url}`);
  await expect(page.getByTestId("client-snippet")).toContainText(`Bearer ${key}`);
  // step 1: install the NanoPanel skill first, with its repo links
  const skill = page.getByTestId("skill-step");
  await expect(skill.getByRole("heading", { name: /Step 1: First install the NanoPanel skill/ })).toBeVisible();
  await expect(skill.getByRole("link", { name: /NanoPanel skill on GitHub/ })).toHaveAttribute("href", "https://github.com/realmjunaid/NanoPanel-Skill");
  await expect(skill.getByRole("link", { name: /GitLab mirror/ })).toHaveAttribute("href", "https://gitlab.com/realmjunaid/NanoPanel-Skill");
  await expect(page.getByTestId("skill-command")).toHaveText("npx skills add realmjunaid/NanoPanel-Skill -g -a claude-code");
  await expect(page.getByTestId("skill-clone")).toHaveText("git clone https://github.com/realmjunaid/NanoPanel-Skill ~/.claude/skills/nanopanel");
  await expect(page.getByRole("heading", { name: /Step 2: Add the panel's MCP server/ })).toBeVisible();
  for (const [tab, text, agent] of [["Cursor", "mcpServers", "cursor"], ["Codex", "[mcp_servers.nanopanel]", "codex"], ["Antigravity", "\"serverUrl\"", "antigravity"], ["OpenCode", "\"type\": \"remote\"", "opencode"], ["Hermes Agent", "mcp_servers:", "hermes-agent"]] as const) {
    await page.getByRole("tab", { name: tab }).click();
    await expect(page.getByTestId("client-snippet")).toContainText(text);
    await expect(page.getByTestId("client-snippet")).toContainText(url);
    await expect(page.getByTestId("skill-command")).toHaveText(`npx skills add realmjunaid/NanoPanel-Skill -g -a ${agent}`);
  }
  await page.getByRole("tab", { name: "Other" }).click();
  await expect(page.getByTestId("skill-command")).toHaveText("npx skills add realmjunaid/NanoPanel-Skill -g");
  await expect(page.getByTestId("skill-clone")).toHaveCount(0);

  // the key works on /mcp, and its scope holds
  let r = await mcp(request, key, "initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "e2e", version: "1" } });
  expect(r.status()).toBe(200);
  expect((await r.json()).result.serverInfo.name).toBe("nanopanel");
  r = await mcp(request, key, "tools/list");
  const names = (await r.json()).result.tools.map((t: { name: string }) => t.name);
  expect(names).toContain("list_projects");
  expect(names).not.toContain("delete_project");
  r = await mcp(request, key, "tools/call", { name: "list_projects", arguments: {} });
  expect((await r.json()).result.isError).toBe(false);
  r = await mcp(request, key, "tools/call", { name: "delete_project", arguments: { name: "x", confirm: "x" } });
  const refused = (await r.json()).result;
  expect(refused.isError).toBe(true);
  expect(refused.content[0].text).toContain("Refused");

  // last used shows up after a reload
  await page.reload();
  await expect(page.getByTestId("ai-key-row").filter({ hasText: "e2e reader" })).toContainText("last used");
  // after a reload the key is gone from the page for good
  await expect(page.locator("body")).not.toContainText(key.slice(10));
  await expect(page.getByTestId("client-snippet")).toContainText("YOUR_AI_KEY");

  // the audit log names the key
  await page.goto("/security");
  await expect(page.getByText("ai:e2e reader").first()).toBeVisible();

  // revoke: typed confirm, then the key stops working
  await page.goto("/ai-access");
  await page.getByRole("button", { name: "Revoke e2e reader" }).click();
  const confirm = page.getByRole("dialog", { name: "Revoke AI key" });
  await confirm.getByRole("textbox").fill("e2e reader");
  await confirm.getByRole("button", { name: "Revoke" }).click();
  await expect(page.getByText("No AI keys yet")).toBeVisible();
  r = await mcp(request, key, "ping");
  expect(r.status()).toBe(401);

  expect(errors).toEqual([]);
});
