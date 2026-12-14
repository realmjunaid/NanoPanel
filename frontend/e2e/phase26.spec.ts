import { mkdirSync, writeFileSync } from "node:fs";
import { expect, test } from "@playwright/test";
import { E2E_DIR } from "../playwright.config";
import { deleteProject, signIn, watchErrors } from "./helpers";

const H = { "x-nanopanel": "1" };
// the standard antivirus test file (harmless)
const EICAR = "X5O!P%@AP[4\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*";

test("ClamAV: install, off and on, scans, schedules, uninstall", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(120_000);
  const errors = watchErrors(page);
  await signIn(page);
  const r = await page.request.post("/api/sites", { data: { name: "avsite", kind: "static", domain: "av.example.com" }, headers: H });
  expect(r.ok(), await r.text()).toBeTruthy();
  const pub = `${E2E_DIR}/sys/home/np_avsite/public`;
  mkdirSync(pub, { recursive: true });
  writeFileSync(`${pub}/eicar.com`, EICAR);

  await page.goto("/services");
  const card = page.getByTestId("svc-clamav");
  await expect(card).toContainText("Not installed");
  await card.getByRole("button", { name: "Install" }).click();
  const dlg = page.getByRole("dialog");
  await expect(dlg).toContainText("about 1 GB of RAM");
  await dlg.getByRole("button", { name: "Install" }).click();
  await expect(page.getByText(/ClamAV is installed and running/)).toBeVisible();
  await expect(card).toContainText("Running");
  await expect(page.getByTestId("clamav-info")).toContainText("14 Dec 2026");
  await expect(page.getByTestId("clamav-info")).toContainText("Memory use");

  // off (asks first), then on again (RAM warning first)
  await card.getByRole("switch", { name: /ClamAV is running/ }).click();
  await dlg.getByRole("button", { name: "Turn off" }).click();
  await expect(page.getByText(/ClamAV is off/)).toBeVisible();
  await expect(card).toContainText("Not running");
  await expect(page.getByTestId("clamav-info")).toContainText("Needs about 1 GB of RAM");
  await card.getByRole("switch", { name: /ClamAV is stopped/ }).click();
  await expect(dlg).toContainText("about 1 GB of RAM");
  await dlg.getByRole("button", { name: "Turn on" }).click();
  await expect(page.getByText(/ClamAV is on\./)).toBeVisible();
  await expect(card).toContainText("Running");

  // manual scan from the Services page finds the test file
  const panel = page.getByTestId("clamav-scan");
  await panel.getByLabel("Scan a project now").selectOption("avsite");
  await panel.getByRole("button", { name: "Scan now" }).click();
  await expect(page.getByText(/Scan started/)).toBeVisible();
  await expect(panel.getByTestId("clamav-last-scan")).toContainText("1 infected: public/eicar.com (Eicar-Signature)", { timeout: 20_000 });
  await panel.getByLabel("Automatic scans").selectOption("24");
  await expect(page.getByText("Every project is scanned every day.")).toBeVisible();

  // the project's own settings: scan now and its own schedule
  await page.goto("/projects/avsite");
  await page.getByRole("tab", { name: "Settings" }).click();
  const pc = page.getByTestId("clamav-project");
  await expect(pc).toContainText("The server setting is: every day.");
  await pc.getByLabel("Automatic scans").selectOption("6");
  await expect(page.getByText("Scan schedule saved.")).toBeVisible();
  writeFileSync(`${pub}/eicar.com`, "clean now");
  await pc.getByRole("button", { name: "Scan now" }).click();
  await expect(pc.getByTestId("clamav-last-scan")).toContainText("clean", { timeout: 20_000 });
  await page.reload();
  await page.getByRole("tab", { name: "Settings" }).click();
  await expect(page.getByTestId("clamav-project").getByLabel("Automatic scans")).toHaveValue("6");

  // uninstall asks for the typed name
  await page.goto("/services");
  await card.getByRole("button", { name: "Uninstall" }).click();
  await dlg.getByRole("textbox").fill("clamav");
  await dlg.getByRole("button", { name: "Uninstall" }).click();
  await expect(page.getByText(/ClamAV was removed/)).toBeVisible();
  await expect(card).toContainText("Not installed");

  const audit = await (await page.request.get("/api/audit?limit=200", { headers: H })).text();
  for (const a of ["server.clamav", "server.clamav.scan", "site.clamav", "server.uninstall"]) expect(audit).toContain(a);
  await deleteProject(page, "avsite");
  expect(errors).toEqual([]);
});
