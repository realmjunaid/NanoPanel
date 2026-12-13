import { expect, test } from "@playwright/test";
import { deleteProject, signIn, watchErrors } from "./helpers";

const H = { "x-nanopanel": "1" };
const KEY = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGyL9BjEn8bXHQ7c3EzTxkRZ8L8o4YvZ0sP4m1Yq2J9k owner@laptop";

test("security page: brute force, web protection, SSH port and keys, WAF, alerts", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(150_000);
  const errors = watchErrors(page);
  await signIn(page);
  const r = await page.request.post("/api/sites", { data: { name: "secsite", kind: "static", domain: "sec.example.com" }, headers: H });
  expect(r.ok(), await r.text()).toBeTruthy();

  await page.getByRole("link", { name: "Security" }).first().click();
  await expect(page.getByRole("heading", { name: "Security", exact: true })).toBeVisible();
  await expect(page.getByTestId("security-overview")).toContainText("SSH accepts keys only");

  // brute force: never ban my IP, ban a day after 3 tries
  const bf = page.getByTestId("brute-force");
  await bf.getByLabel("Failed tries before a ban").fill("3");
  await bf.getByLabel("Ban for").selectOption("1440");
  await bf.getByRole("button", { name: /Add my IP/ }).click();
  await expect(bf.getByLabel("Never ban these IPs")).toHaveValue("127.0.0.1");
  await bf.getByRole("button", { name: /Turn on|Save/ }).click();
  await expect(page.getByText("Brute-force protection saved.")).toBeVisible();
  await expect(bf.getByText("Nobody is banned right now.")).toBeVisible();

  // web protection: rate limits and bad bots
  const ws = page.getByTestId("web-shield");
  await ws.getByRole("switch", { name: /Rate limits/ }).click();
  await ws.getByLabel("Pages per second", { exact: true }).fill("15");
  await ws.getByRole("switch", { name: /Block attack tools/ }).click();
  await ws.getByRole("button", { name: "Save web protection" }).click();
  await expect(page.getByText("Web protection saved.")).toBeVisible();
  await expect(page.getByTestId("security-overview")).not.toContainText("Turn on rate limits");

  // SSH: move the port, then confirm
  const ssh = page.getByTestId("ssh");
  await expect(ssh).toContainText("port 22");
  await ssh.getByLabel("Move SSH to port").fill("2222");
  await ssh.getByRole("button", { name: "Change port" }).click();
  const pending = page.getByTestId("ssh-pending");
  await expect(pending).toContainText("ssh -p 2222 root@");
  await expect(ssh).toContainText("port 22 and 2222");
  await pending.getByRole("button", { name: "It works, confirm" }).click();
  await expect(page.getByText("SSH port changed.")).toBeVisible();
  await expect(ssh).toContainText("port 2222");
  await expect(pending).toHaveCount(0);

  // keys: a private key is refused, a public key is added, then keys only
  await ssh.getByLabel("Public key").fill("-----BEGIN OPENSSH PRIVATE KEY-----");
  await ssh.getByRole("button", { name: "Add key" }).click();
  await expect(ssh.getByText(/ssh-ed25519 or ssh-rsa/)).toBeVisible();
  await ssh.getByLabel("Public key").fill(KEY);
  await ssh.getByRole("button", { name: "Add key" }).click();
  await expect(page.getByTestId("ssh-keys")).toContainText("owner@laptop");
  await ssh.getByRole("switch", { name: "Allow password login" }).click();
  await page.getByLabel("Type keys to confirm").fill("keys");
  await page.getByRole("dialog").getByRole("button", { name: "Keys only" }).click();
  await expect(ssh.getByRole("switch", { name: "Allow password login" })).toHaveAttribute("aria-checked", "false");
  await expect(page.getByTestId("security-overview")).not.toContainText("Add your SSH key, then turn off password login");
  // back to passwords so the key can go
  await ssh.getByRole("switch", { name: "Allow password login" }).click();
  await expect(ssh.getByRole("switch", { name: "Allow password login" })).toHaveAttribute("aria-checked", "true");
  await ssh.getByRole("button", { name: "Remove key owner@laptop" }).click();
  await page.getByLabel("Type remove to confirm").fill("remove");
  await page.getByRole("dialog").getByRole("button", { name: "Remove key" }).click();
  await expect(page.getByTestId("ssh-keys")).not.toContainText("owner@laptop");

  // WAF: watch mode for the site
  const waf = page.getByTestId("waf");
  await waf.getByLabel("WAF for secsite").selectOption("detect");
  await expect(page.getByText("WAF for secsite: Watch (log only).")).toBeVisible();
  await expect(waf.getByLabel("WAF for secsite")).toHaveValue("detect");
  await page.reload();
  await expect(page.getByTestId("waf").getByLabel("WAF for secsite")).toHaveValue("detect");

  // alerts
  await page.getByTestId("security-alerts").getByRole("switch", { name: /IPs get banned/ }).click();
  await expect(page.getByText("Alert settings saved.")).toBeVisible();
  await page.reload();
  await page.getByRole("tab", { name: "Security", exact: true }).click();

  for (const a of ["security.brute_force", "security.web", "security.ssh_port", "security.ssh_key_add", "security.ssh_password", "security.waf", "security.alerts"]) {
    await expect(page.getByText(a).first()).toBeVisible();
  }

  // put things back for other tests
  await page.request.post("/api/security/ssh/port", { data: { port: 22 }, headers: H });
  await page.request.post("/api/security/ssh/confirm", { headers: H });
  await page.request.put("/api/security/web", { data: { cloudflare_real_ip: false, rate_limit: false, requests_per_second: 10, burst: 50, logins_per_minute: 10, block_bad_bots: false }, headers: H });
  await deleteProject(page, "secsite");
  expect(errors).toEqual([]);
});
