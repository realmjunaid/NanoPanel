import { mkdirSync, writeFileSync } from "node:fs";
import { expect, test } from "@playwright/test";
import { signIn, watchErrors } from "./helpers";

const SYS = `${process.env.NANOPANEL_E2E_DIR ?? "/tmp/nanopanel-e2e"}/sys`;

test("server page: firewall, fail2ban, swap, updates, logs, services", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(90_000);
  mkdirSync(`${SYS}/etc`, { recursive: true });
  writeFileSync(`${SYS}/etc/fstab`, "UUID=e2e / ext4 defaults 0 1\n");
  const errors = watchErrors(page);
  await signIn(page);

  await page.getByRole("link", { name: "Server" }).first().click();
  await expect(page.getByRole("heading", { name: "Server", exact: true })).toBeVisible();

  // firewall and fail2ban moved to the Security page
  await page.goto("/security");
  // firewall: allow my IP plus one extra port
  const fw = page.getByTestId("firewall");
  await fw.getByRole("button", { name: "Add my IP" }).click();
  await expect(fw.getByLabel(/Who can open the panel/)).toHaveValue("127.0.0.1");
  await fw.getByRole("button", { name: "Add port" }).click();
  await fw.getByLabel("Port", { exact: true }).fill("25565");
  await fw.getByLabel("Note").fill("game");
  await fw.getByRole("button", { name: "Apply firewall" }).click();
  await expect(page.getByText("Firewall rules applied.")).toBeVisible();
  await page.reload();
  await expect(page.getByTestId("firewall").getByLabel("Port", { exact: true })).toHaveValue("25565");

  // fail2ban
  await page.getByTestId("brute-force").getByRole("button", { name: /Turn on|Save/ }).click();
  await expect(page.getByText("Brute-force protection saved.")).toBeVisible();
  await page.goto("/server");

  // swap: 1 GB
  const swap = page.getByTestId("swap");
  await swap.getByLabel("Swap file size").selectOption("1024");
  await swap.getByRole("button", { name: "Save swap" }).click();
  await expect(page.getByText("Swap updated.")).toBeVisible();

  // automatic security updates
  await page.getByTestId("updates").getByLabel("Install security updates automatically").click();
  await expect(page.getByText("Security updates install by themselves now.")).toBeVisible();

  // journal limit
  const j = page.getByTestId("journal");
  await j.getByLabel("Journal limit (MB)").fill("300");
  await j.getByRole("button", { name: "Save limit" }).click();
  await expect(j.getByText("Limit: 300 MB.")).toBeVisible();

  // the audit log has every change
  await page.goto("/security");
  for (const a of ["server.firewall", "security.brute_force", "server.swap", "server.auto_updates", "server.journal"]) {
    await expect(page.getByText(a).first()).toBeVisible();
  }
  expect(errors).toEqual([]);
});
