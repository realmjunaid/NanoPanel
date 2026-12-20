// Static site deploys: the Deploy tab of a static site takes a zip (or GitHub),
// shows the three static steps, keeps the old files for Restore, and a zip
// without an index.html fails and leaves the live site alone.
import { execFileSync } from "node:child_process";
import { expect, test } from "@playwright/test";
import { E2E_DIR } from "../playwright.config";
import { deleteProject, signIn, watchErrors } from "./helpers";

const H = { "x-nanopanel": "1" };

function makeZip(name: string, files: Record<string, string>) {
  const out = `${E2E_DIR}/${name}`;
  const py = "import sys, json, zipfile\nz = zipfile.ZipFile(sys.argv[1], 'w')\nfor k, v in json.loads(sys.argv[2]).items():\n    z.writestr(k, v)\nz.close()\n";
  execFileSync("python3", ["-c", py, out, JSON.stringify(files)]);
  return out;
}

test("static: the Deploy tab deploys a zip, refuses one without index.html, restores the old files", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(120_000);
  const errors = watchErrors(page);
  await signIn(page);
  const r = await page.request.post("/api/sites", { data: { name: "flatdep", kind: "static", domain: "flatdep.example.com" }, headers: H });
  expect(r.ok(), await r.text()).toBeTruthy();

  await page.goto("/projects/flatdep");
  await page.getByRole("tab", { name: "Deploy" }).click();
  await expect(page.getByTestId("static-deploy-help")).toContainText("index.html");
  // GitHub is offered like on the other projects (connect it in Settings first)
  await expect(page.getByRole("heading", { name: "Deploy from GitHub" })).toBeVisible();

  // a zip with a site at the top
  await page.getByTestId("zip-input").setInputFiles(makeZip("flat1.zip", { "index.html": "<h1>one</h1>", "css/site.css": "body{}" }));
  await page.getByRole("button", { name: "Deploy", exact: true }).click();
  await expect(page.getByTestId("deploy-log")).toContainText("Deploy finished.", { timeout: 60_000 });
  await expect(page.getByTestId("deploy-steps").locator("li")).toHaveText(["Unpack", "Check", "Switch"]);
  await expect(page.locator('[data-testid="deploy-steps"] li[data-state="done"]')).toHaveCount(3);

  // a zip of a source repository: the dist/ folder is what gets published
  await page.getByTestId("zip-input").setInputFiles(makeZip("flat2.zip", { "repo-main/package.json": "{}", "repo-main/dist/index.html": "<h1>two</h1>" }));
  await page.getByRole("button", { name: "Deploy", exact: true }).click();
  await expect(page.getByTestId("deploy-log")).toContainText("Using the dist/ folder", { timeout: 60_000 });
  await expect(page.getByTestId("deploy-log")).toContainText("Deploy finished.");

  // a zip without an index.html fails and the live site stays
  await page.getByTestId("zip-input").setInputFiles(makeZip("flat3.zip", { "readme.txt": "no site here" }));
  await page.getByRole("button", { name: "Deploy", exact: true }).click();
  await expect(page.getByTestId("deploy-log")).toContainText("no index.html", { timeout: 60_000 });
  await expect(page.getByText("The previous version keeps running.")).toBeVisible();

  // the files from before the first deploy come back with Restore
  const releases = page.getByTestId("releases");
  await expect(releases).toContainText("Code before the first deploy");
  await releases.locator("li").filter({ hasText: "Code before the first deploy" }).getByRole("button", { name: "Restore" }).click();
  await expect(page.getByRole("dialog")).toContainText("The files that are live now are kept");
  await page.getByLabel("Type flatdep to confirm").fill("flatdep");
  await page.getByRole("dialog").getByRole("button", { name: "Restore" }).click();
  await expect(page.getByText("is live again")).toBeVisible();
  await expect(releases.locator("li").filter({ hasText: "Code before the first deploy" }).getByText("Live")).toBeVisible({ timeout: 30_000 });

  expect(errors).toEqual([]);
  await deleteProject(page, "flatdep");
});
