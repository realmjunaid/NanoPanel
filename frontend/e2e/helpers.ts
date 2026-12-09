import { expect, type Page } from "@playwright/test";
import { existsSync, readFileSync } from "node:fs";
import { E2E_DIR } from "../playwright.config";
import { nextStep, totp } from "./totp";

export const USER = "admin";
export const PASS = "e2e test password long";
export const SECRET_FILE = `${E2E_DIR}/totp-secret`;

export function watchErrors(page: Page) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => {
    // 4xx answers are expected (tests send bad input on purpose); anything else is a bug
    if (m.type() === "error" && !/status of 4\d\d/.test(m.text())) errors.push(m.text());
  });
  return errors;
}

export async function signIn(page: Page) {
  const secret = existsSync(SECRET_FILE) ? readFileSync(SECRET_FILE, "utf8") : "";
  expect(secret, "needs the phase 1 flow first").not.toBe("");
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

/** Delete a project through the API (cleanup, so later specs start empty). */
export async function deleteProject(page: Page, name: string) {
  const r = await page.evaluate(async (n) => {
    const res = await fetch(`/api/sites/${n}`, { method: "DELETE", headers: { "content-type": "application/json", "x-nanopanel": "1" }, body: JSON.stringify({ confirm: n }) });
    return res.status;
  }, name);
  expect(r).toBe(200);
}
