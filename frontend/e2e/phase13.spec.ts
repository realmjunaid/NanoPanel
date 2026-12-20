import { createServer } from "node:http";
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import type { AddressInfo } from "node:net";
import { expect, test } from "@playwright/test";
import { PASS, signIn, watchErrors } from "./helpers";

const SYS = `${process.env.NANOPANEL_E2E_DIR ?? "/tmp/nanopanel-e2e"}/sys`;

test("self-update: check, checksum, install, go back", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(90_000);
  // what is "installed" in the sandbox
  mkdirSync(`${SYS}/bin`, { recursive: true });
  writeFileSync(`${SYS}/bin/nanopanel`, "\x7fELF old panel");
  writeFileSync(`${SYS}/bin/nanopanel-agent`, "\x7fELF old agent");
  // a release
  const dir = mkdtempSync(`${tmpdir()}/np-rel-`);
  writeFileSync(`${dir}/nanopanel`, "\x7fELF new panel");
  writeFileSync(`${dir}/nanopanel-agent`, "\x7fELF new agent");
  writeFileSync(`${dir}/VERSION`, "9.9.9\n");
  execFileSync("tar", ["-czf", `${dir}/np.tar.gz`, "-C", dir, "nanopanel", "nanopanel-agent", "VERSION"]);
  const archive = readFileSync(`${dir}/np.tar.gz`);
  let sha = createHash("sha256").update("not the archive").digest("hex");
  const server = createServer((req, res) => {
    if (req.url === "/latest.json") {
      res.setHeader("content-type", "application/json");
      res.end(JSON.stringify({ version: "9.9.9", url: "np.tar.gz", sha256: sha, notes: "Faster pages." }));
    } else if (req.url === "/np.tar.gz") res.end(archive);
    else { res.statusCode = 404; res.end(); }
  });
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", () => r()));
  const port = (server.address() as AddressInfo).port;
  try {
    const errors = watchErrors(page);
    await signIn(page);
    await page.getByRole("link", { name: "Settings" }).first().click();
    const card = page.getByTestId("update");
    // the card has no address field: the release address is set through the API
    await expect(card).toBeVisible();
    await expect(card.getByLabel("Release address (latest.json)")).toHaveCount(0);
    const r = await page.request.put("/api/update/source", { data: { url: `http://127.0.0.1:${port}/latest.json` }, headers: { "x-nanopanel": "1" } });
    expect(r.ok()).toBeTruthy();
    await page.reload();
    await card.getByRole("button", { name: "Check now" }).click();
    await expect(card).toContainText("Faster pages.");

    // Home shows "Update available" next to the panel version; it opens the update card
    await page.getByRole("navigation", { name: "Main", exact: true }).getByRole("link", { name: "Home" }).click();
    const badge = page.getByTestId("update-available");
    await expect(badge).toHaveText("Update available");
    await badge.click();
    await expect(page).toHaveURL(/\/settings#settings-update$/);
    await expect(card).toBeInViewport();

    // the checksum does not match: nothing is installed
    await card.getByRole("button", { name: "Update to 9.9.9" }).click();
    let dlg = page.getByRole("dialog");
    await expect(dlg.getByLabel("Your password")).toHaveCount(0);
    await dlg.getByRole("button", { name: "Update now" }).click();
    await expect(dlg.getByRole("alert")).toContainText("checksum mismatch");
    await dlg.getByRole("button", { name: "Cancel" }).click();
    expect(readFileSync(`${SYS}/bin/nanopanel`, "utf8")).toContain("old panel");

    // the right checksum
    sha = createHash("sha256").update(archive).digest("hex");
    await card.getByRole("button", { name: "Update to 9.9.9" }).click();
    dlg = page.getByRole("dialog");
    await expect(dlg.getByLabel("Your password")).toHaveCount(0);
    await dlg.getByRole("button", { name: "Update now" }).click();
    await expect(page.getByText(/Installed 9\.9\.9/)).toBeVisible();
    expect(readFileSync(`${SYS}/bin/nanopanel`, "utf8")).toContain("new panel");
    await expect(card).toContainText("Updating to 9.9.9");

    // go back
    await card.getByRole("button", { name: /Go back to/ }).click();
    dlg = page.getByRole("dialog");
    await expect(dlg.getByLabel("Your password")).toHaveCount(0);
    await dlg.getByRole("button", { name: "Go back" }).click();
    await expect(card).toContainText("as asked");
    expect(readFileSync(`${SYS}/bin/nanopanel`, "utf8")).toContain("old panel");
    expect(errors).toEqual([]);
  } finally {
    server.close();
  }
});
