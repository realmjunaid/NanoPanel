import { expect, test, type Page } from "@playwright/test";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { E2E_DIR } from "../playwright.config";
import { nextStep, totp } from "./totp";

const USER = "admin";
const PASS = "e2e test password long";
const SECRET_FILE = `${E2E_DIR}/totp-secret`;
let secret = existsSync(SECRET_FILE) ? readFileSync(SECRET_FILE, "utf8") : "";

function watchErrors(page: Page) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => {
    // 4xx answers are expected here (the tests send bad input on purpose);
    // anything else in the console is a bug
    if (m.type() === "error" && !/status of 4\d\d/.test(m.text())) errors.push(m.text());
  });
  return errors;
}

test.describe.configure({ mode: "serial" });

test("first-run setup, home, 2FA, sign out, sign in with 2FA", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(120_000);
  const errors = watchErrors(page);
  await page.goto("/");
  await expect(page.getByRole("heading", { name: /Welcome to NanoPanel/ })).toBeVisible();

  // wrong token shows a clear error
  await page.getByLabel("Setup token").fill("wrong");
  await page.getByLabel("Password", { exact: true }).fill(PASS);
  await page.getByLabel("Repeat password").fill(PASS);
  await page.getByRole("button", { name: "Create admin account" }).click();
  await expect(page.getByRole("alert")).toContainText("setup token is wrong");

  const token = readFileSync(`${E2E_DIR}/data/setup-token`, "utf8").trim();
  await page.getByLabel("Setup token").fill(token);
  await page.getByRole("button", { name: "Create admin account" }).click();

  // home with real stats
  await expect(page.getByRole("heading", { name: "Home" })).toBeVisible();
  await expect(page.getByTestId("stats")).toContainText("Memory");
  await expect(page.getByTestId("services")).toContainText("Nginx");
  await expect(page.getByTestId("services")).toContainText("ClamAV");
  await expect(page.getByTestId("services").locator('img[src="/logos/clamav.png"]')).toHaveCount(1);
  await expect(page.getByTestId("services").locator('img[src="/logos/fail2ban.svg"]')).toHaveCount(1);
  await expect(page.getByText("Turn on two-factor sign-in")).toBeVisible();

  // enable 2FA
  await page.getByRole("link", { name: "Set up 2FA" }).click();
  await page.getByRole("button", { name: "Set up 2FA" }).click();
  await expect(page.getByAltText("2FA QR code")).toBeVisible();
  secret = (await page.getByTestId("totp-secret").textContent())!.trim();
  writeFileSync(SECRET_FILE, secret);
  await page.getByLabel("2. Enter the 6-digit code").fill("000000");
  await page.getByRole("button", { name: "Turn on 2FA" }).click();
  await expect(page.getByRole("alert")).toContainText("not valid");
  await page.getByLabel("2. Enter the 6-digit code").fill(totp(secret));
  await page.getByRole("button", { name: "Turn on 2FA" }).click();
  await expect(page.getByText("Two-factor sign-in is on.")).toBeVisible();

  // sign out
  await page.getByRole("button", { name: "Sign out" }).first().click();
  await expect(page.getByRole("heading", { name: /Sign in to NanoPanel/ })).toBeVisible();

  // wrong password
  await page.getByLabel("Username").fill(USER);
  await page.getByLabel("Password").fill("not the password");
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("alert")).toContainText("Wrong username or password");

  // right password -> 2FA step
  await page.getByLabel("Password").fill(PASS);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: "Two-factor code" })).toBeVisible();
  await nextStep(); // the enable code cannot be reused
  await page.getByLabel("Code").fill(totp(secret));
  await page.getByRole("button", { name: "Verify" }).click();
  // returns to the page we signed out from
  await expect(page.getByRole("heading", { name: "Settings" })).toBeVisible();
  await page.getByRole("navigation", { name: "Main", exact: true }).getByRole("link", { name: "Home" }).click();
  await expect(page.getByRole("heading", { name: "Home" })).toBeVisible();
  await expect(page.getByText("Turn on two-factor sign-in")).toHaveCount(0);

  expect(errors).toEqual([]);
});

async function signIn(page: Page) {
  await page.goto("/");
  await page.getByLabel("Username").fill(USER);
  await page.getByLabel("Password").fill(PASS);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: "Two-factor code" })).toBeVisible();
  await nextStep();
  await page.getByLabel("Code").fill(totp(secret));
  await page.getByRole("button", { name: "Verify" }).click();
  await expect(page.getByRole("heading", { name: "Home" })).toBeVisible();
}

test("security page, telegram validation, theme, mobile layout", async ({ page }, info) => {
  test.setTimeout(120_000);
  const errors = watchErrors(page);
  if (!secret && existsSync(SECRET_FILE)) secret = readFileSync(SECRET_FILE, "utf8");
  expect(secret, "needs the desktop flow first").not.toBe("");
  await signIn(page);

  const nav = info.project.name === "phone" ? page.getByRole("navigation", { name: "Main mobile" }) : page.getByRole("navigation", { name: "Main", exact: true });
  await expect(nav).toBeVisible();

  await nav.getByRole("link", { name: "Security" }).click();
  await expect(page.getByTestId("sessions")).toContainText("This device");
  // the full list shows the newest 100 entries; by now earlier phases fill it
  await page.getByRole("tab", { name: "Sign-in" }).click();
  await expect(page.getByTestId("audit")).toContainText("auth.2fa_enabled");
  await expect(page.getByTestId("audit")).toContainText("auth.login_failed");

  await nav.getByRole("link", { name: "Settings" }).click();
  await page.getByLabel("Bot token").fill("not a token");
  await page.getByLabel("Chat id").fill("12345");
  await page.locator("form").filter({ has: page.getByLabel("Chat id") }).getByRole("button", { name: "Save" }).click();
  await expect(page.getByRole("alert")).toContainText("bot token");

  await page.getByRole("radio", { name: "Dark" }).click();
  await expect(page.locator("html")).toHaveClass(/dark/);
  await page.getByRole("radio", { name: "Light" }).click();
  await expect(page.locator("html")).not.toHaveClass(/dark/);

  // every visible button is at least 44px tall on phones
  if (info.project.name === "phone") {
    const small = await page.locator("main button:visible").evaluateAll((els) =>
      els.filter((e) => e.getBoundingClientRect().height < 43.5).map((e) => e.textContent));
    expect(small).toEqual([]);
  }
  expect(errors).toEqual([]);
});
