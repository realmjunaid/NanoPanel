import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import http from "node:http";
import { expect, test } from "@playwright/test";
import { E2E_DIR } from "../playwright.config";
import { signIn, watchErrors } from "./helpers";

// A stand-in for the GitHub REST API on the port the e2e panel is configured with.
const TOKEN = "github_pat_E2ETOKEN0123456789abcdef";
const SHA1 = "1".repeat(40);
const SHA2 = "2".repeat(40);
let server: http.Server;

function zipFor(sha: string) {
  const out = `${E2E_DIR}/gh-${sha.slice(0, 7)}.zip`;
  const app = `require('http').createServer((q, r) => r.end('from github ${sha.slice(0, 7)}')).listen(+process.env.PORT, '127.0.0.1'); console.log('gh build ${sha.slice(0, 7)}');`;
  const py = "import sys, zipfile\nz = zipfile.ZipFile(sys.argv[1], 'w')\nz.writestr(sys.argv[2] + '/server.js', sys.argv[3])\nz.close()\n";
  execFileSync("python3", ["-c", py, out, `octocat-shop-${sha.slice(0, 7)}`, app]);
  return readFileSync(out);
}

const commit = (sha: string, msg: string) => ({ sha, commit: { message: msg, author: { name: "Octo", date: "2026-12-01T10:00:00Z" } } });

test.beforeAll(async () => {
  server = http.createServer((req, res) => {
    const url = new URL(req.url!, "http://x");
    const json = (code: number, body: unknown) => { res.writeHead(code, { "content-type": "application/json" }); res.end(JSON.stringify(body)); };
    if (req.headers.authorization !== `Bearer ${TOKEN}` && !url.pathname.startsWith("/codeload/")) return json(401, { message: "Bad credentials" });
    const p = url.pathname;
    if (p === "/user") return json(200, { login: "octocat" });
    if (p === "/user/repos") return json(200, [{ full_name: "octocat/shop", private: true, default_branch: "main" }]);
    if (p === "/repos/octocat/shop/branches") return json(200, [{ name: "main" }, { name: "dev" }]);
    if (p.startsWith("/repos/octocat/shop/branches/")) return json(200, { name: "main" });
    if (p === "/repos/octocat/shop/commits") return json(200, [commit(SHA2, "Add checkout"), commit(SHA1, "Initial shop")]);
    if (p === "/repos/octocat/shop/commits/main" || p === `/repos/octocat/shop/commits/${SHA2}`) return json(200, commit(SHA2, "Add checkout"));
    if (p === `/repos/octocat/shop/commits/${SHA1}`) return json(200, commit(SHA1, "Initial shop"));
    const zb = p.match(/^\/repos\/octocat\/shop\/zipball\/([0-9a-f]{40})$/);
    if (zb) { res.writeHead(302, { location: `/codeload/${zb[1]}` }); return res.end(); }
    const cl = p.match(/^\/codeload\/([0-9a-f]{40})$/);
    if (cl) { res.writeHead(200, { "content-type": "application/zip" }); return res.end(zipFor(cl[1])); }
    json(404, { message: "Not Found" });
  });
  await new Promise<void>((r) => server.listen(18555, "127.0.0.1", r));
});
test.afterAll(() => server?.close());

test("github: connect token, pick repo, deploy newest and an older commit", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(240_000);
  const errors = watchErrors(page);
  await signIn(page);

  await page.goto("/settings");
  await page.getByLabel("Access token").fill("github_pat_WRONG0123456789abcdefgh");
  await page.getByRole("button", { name: "Save and check" }).click();
  await expect(page.getByRole("alert").first()).toContainText("rejected the token");
  await page.getByLabel("Access token").fill(TOKEN);
  await page.getByRole("button", { name: "Save and check" }).click();
  await expect(page.getByText("Connected as octocat.")).toBeVisible();

  await page.goto("/projects/new");
  await page.getByRole("tab", { name: "Node.js" }).click();
  await page.getByLabel("Domain", { exact: true }).fill("shop.example.com");
  await page.getByLabel("Install command").fill("");
  await page.getByLabel("Start command").fill("node server.js");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "shop" })).toBeVisible();

  await page.getByRole("tab", { name: "Deploy" }).click();
  await page.getByLabel("Repository").selectOption("octocat/shop");
  await expect(page.getByLabel("Branch")).toHaveValue("main");
  await page.getByRole("button", { name: "Use this repository" }).click();
  const src = page.getByTestId("git-source");
  await expect(src).toContainText("octocat/shop");
  await expect(page.getByText("Update available")).toBeVisible();

  await src.getByRole("button", { name: "Deploy", exact: true }).click();
  await expect(page.getByTestId("deploy-log")).toContainText("Deploy finished.", { timeout: 90_000 });
  await expect(page.getByTestId("releases")).toContainText("2222222 Add checkout");
  await page.reload();
  await page.getByRole("tab", { name: "Deploy" }).click();
  await expect(page.getByTestId("git-source")).toBeVisible();
  await expect(page.getByText("Update available")).toHaveCount(0);

  // an older commit
  await page.getByLabel("Commit").selectOption(SHA1);
  await page.getByTestId("git-source").getByRole("button", { name: "Deploy", exact: true }).click();
  await expect(page.getByTestId("releases").locator("li").first()).toContainText("1111111 Initial shop", { timeout: 90_000 });
  await expect(page.getByTestId("releases").locator("li").first()).toContainText("Live", { timeout: 90_000 });

  await page.getByRole("tab", { name: "Overview" }).click();
  await page.getByRole("tab", { name: "Logs" }).click();
  await expect(page.getByTestId("app-logs")).toContainText("gh build 1111111");

  // disconnect: the Deploy tab asks to connect again
  await page.goto("/settings");
  await page.getByRole("button", { name: "Disconnect" }).click();
  await expect(page.getByText("GitHub disconnected.")).toBeVisible();
  expect(errors).toEqual([]);
});
