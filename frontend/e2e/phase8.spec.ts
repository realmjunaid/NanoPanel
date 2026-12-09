import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { generateKeyPairSync, verify } from "node:crypto";
import http from "node:http";
import { expect, test } from "@playwright/test";
import { E2E_DIR } from "../playwright.config";
import { signIn, watchErrors } from "./helpers";

// A stand-in for the GitHub REST API on the port the e2e panel is configured with.
const TOKEN = "github_pat_E2ETOKEN0123456789abcdef";
// Stateless 2026 shape (ghs_APPID_JWT): longer than 255 chars, with `.` and `-`.
const INSTALL_TOKEN = "ghs_4242_eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJpbnN0YWxsYXRpb25faWQiOjc3N30.signature-padding_abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789ABCDEF";
// the "GitHub App" the stand-in hands out; the panel signs with its key
const { publicKey, privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048, publicKeyEncoding: { type: "spki", format: "pem" }, privateKeyEncoding: { type: "pkcs1", format: "pem" } });
function appJwtOk(header?: string) {
  const [a, b, c] = (header ?? "").replace(/^Bearer /, "").split(".");
  if (!c) return false;
  const claims = JSON.parse(Buffer.from(b, "base64url").toString());
  return verify("RSA-SHA256", Buffer.from(`${a}.${b}`), publicKey, Buffer.from(c, "base64url")) && claims.iss === "4242" && claims.exp * 1000 > Date.now();
}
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
    const p = url.pathname;
    // GitHub App endpoints: the manifest code, and calls signed with the app key
    if (req.method === "POST" && p === "/app-manifests/E2ECODE/conversions") return json(201, { id: 4242, slug: "e2e-panel", pem: privateKey, client_secret: "unused", webhook_secret: null });
    if (p === "/app/installations/777") return appJwtOk(req.headers.authorization) ? json(200, { id: 777, account: { login: "octocat" } }) : json(401, { message: "Bad JWT" });
    if (req.method === "POST" && p === "/app/installations/777/access_tokens") return appJwtOk(req.headers.authorization) ? json(201, { token: INSTALL_TOKEN, expires_at: "2099-01-01T00:00:00Z" }) : json(401, { message: "Bad JWT" });
    const bearer = req.headers.authorization;
    if (bearer !== `Bearer ${TOKEN}` && bearer !== `Bearer ${INSTALL_TOKEN}` && !p.startsWith("/codeload/")) return json(401, { message: "Bad credentials" });
    if (p === "/installation/repositories") return bearer === `Bearer ${INSTALL_TOKEN}` ? json(200, { total_count: 1, repositories: [{ full_name: "octocat/shop", private: true, default_branch: "main" }] }) : json(403, { message: "installation token only" });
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

test("github: an access token still works as a fallback", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  const errors = watchErrors(page);
  await signIn(page);
  await page.goto("/settings");
  await page.getByText("Use an access token instead").click();
  await page.getByLabel("Access token").fill("github_pat_WRONG0123456789abcdefgh");
  await page.getByRole("button", { name: "Save and check" }).click();
  await expect(page.getByRole("alert").first()).toContainText("rejected the token");
  await page.getByLabel("Access token").fill(TOKEN);
  await page.getByRole("button", { name: "Save and check" }).click();
  await expect(page.getByText("Connected as octocat.")).toBeVisible();
  await expect(page.getByText("Connected with an access token")).toBeVisible();
  await page.getByRole("button", { name: "Disconnect" }).click();
  await expect(page.getByText("GitHub disconnected.")).toBeVisible();
  expect(errors).toEqual([]);
});

test("github: connect the GitHub App like Dokploy, pick repo, deploy newest and an older commit", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(240_000);
  const errors = watchErrors(page);
  await signIn(page);

  // github.com must not be used by the test: stand in for its two pages. Each answers with a page that sends the
  // browser on (a fresh navigation, like GitHub's own "Redirecting" step), because redirect hops cannot be intercepted.
  const hop = (to: string) => ({ status: 200, contentType: "text/html", body: `<!doctype html><meta http-equiv="refresh" content="0;url=${to}">` });
  // 1) "Create GitHub App": the form POST goes to github.com, which answers with the code
  const origin = new URL(page.url()).origin;
  let manifest: { default_permissions: Record<string, string>; hook_attributes?: unknown; redirect_url: string } | null = null;
  await page.route("https://github.com/**", async (route) => {
    const u = new URL(route.request().url());
    if (route.request().method() === "POST" && u.pathname === "/settings/apps/new") {
      manifest = JSON.parse(new URLSearchParams(route.request().postData() ?? "").get("manifest") ?? "null");
      return route.fulfill(hop(`${origin}/api/github/app/callback?code=E2ECODE&state=${u.searchParams.get("state")}`));
    }
    return route.fulfill({ status: 404, body: "not found" });
  });
  // 2) "Install": the panel sends the browser to github.com/apps/<slug>/installations/new; GitHub comes back with the installation id
  let installUrl = "";
  await page.route(`${origin}/api/github/app/callback*`, async (route) => {
    const r = await route.fetch({ maxRedirects: 0 });
    installUrl = r.headers()["location"] ?? "";
    const state = new URL(installUrl, origin).searchParams.get("state");
    await route.fulfill(hop(`${origin}/api/github/app/installed?installation_id=777&amp;setup_action=install&amp;state=${state}`));
  });

  await page.goto("/settings");
  await page.getByRole("button", { name: "Connect GitHub" }).click();
  await expect(page.getByText("GitHub is connected.")).toBeVisible();
  await expect(page.getByText("Connected through your GitHub App")).toBeVisible();
  await expect(page).toHaveURL(/\/settings$/);
  // read-only, no webhook, comes back to this panel
  expect(manifest!.default_permissions).toEqual({ contents: "read", metadata: "read" });
  expect(manifest!.hook_attributes).toBeUndefined();
  expect(manifest!.redirect_url).toBe(`${origin}/api/github/app/callback`);
  expect(installUrl).toMatch(/^https:\/\/github\.com\/apps\/e2e-panel\/installations\/new\?state=[0-9a-f]+$/);
  // the settings stay after a reload
  await page.reload();
  await expect(page.getByText("Connected through your GitHub App")).toBeVisible();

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
  await page.getByRole("button", { name: "Save", exact: true }).click();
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

  // Overview: Redeploy fetches the newest commit of the saved branch (manual) and shows the deploy
  await page.getByRole("tab", { name: "Overview" }).click();
  await page.getByRole("button", { name: "Redeploy" }).click();
  await expect(page.getByTestId("deploy-log")).toContainText("Deploy finished.", { timeout: 90_000 });
  await expect(page.getByTestId("releases").locator("li").first()).toContainText("2222222 Add checkout", { timeout: 90_000 });
  // Reload restarts the process, Stop and Start switch it off and on
  await page.getByRole("tab", { name: "Overview" }).click();
  await page.getByRole("button", { name: "Reload" }).click();
  await expect(page.getByText(/restarted/i).first()).toBeVisible();
  await page.getByRole("button", { name: "Stop", exact: true }).click();
  await expect(page.getByRole("button", { name: "Start", exact: true })).toBeVisible({ timeout: 30_000 });
  await page.getByRole("button", { name: "Start", exact: true }).click();
  await expect(page.getByRole("button", { name: "Stop", exact: true })).toBeVisible({ timeout: 30_000 });

  // disconnect: the Deploy tab asks to connect again
  await page.goto("/settings");
  await page.getByRole("button", { name: "Disconnect" }).click();
  await expect(page.getByText("GitHub disconnected.")).toBeVisible();
  expect(errors).toEqual([]);
});
