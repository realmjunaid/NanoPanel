import { test, expect } from "@playwright/test";
import { deleteProject, signIn, watchErrors } from "./helpers";

test("project names: free text with spaces, path name made automatically, rename later", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(120_000);
  const errors = watchErrors(page);
  await signIn(page);

  await page.goto("/projects/new");
  await page.getByRole("tab", { name: "Static" }).click();
  await page.getByLabel("Domain", { exact: true }).fill("hadi-one.example.com");
  await page.getByLabel("Project name").fill("Al Hadi Shop");
  await expect(page.getByTestId("path-name")).toHaveText("alhadishop");
  await expect(page.getByTestId("summary")).toContainText("Al Hadi Shop");
  await expect(page.getByTestId("summary")).toContainText("alhadishop");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "Al Hadi Shop" })).toBeVisible();
  await expect(page.getByText("alhadishop · hadi-one.example.com")).toBeVisible();

  // the same title again: the path name gets a number
  await page.goto("/projects/new");
  await page.getByRole("tab", { name: "Static" }).click();
  await page.getByLabel("Domain", { exact: true }).fill("hadi-two.example.com");
  await page.getByLabel("Project name").fill("Al Hadi Shop");
  await expect(page.getByTestId("path-name")).toHaveText("alhadishop2");
  // the path name can be edited, and is checked
  await page.getByRole("button", { name: "edit" }).click();
  await page.getByLabel("Path name").fill("x");
  await expect(page.getByText("Use 3-20 lowercase letters or digits")).toBeVisible();
  await expect(page.getByRole("button", { name: "Create project" })).toBeDisabled();
  await page.getByLabel("Path name").fill("alhadishop");
  await expect(page.getByText("already exists")).toBeVisible();
  await page.getByLabel("Path name").fill("hadishoptwo");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "Al Hadi Shop" })).toBeVisible();
  await expect(page.getByText("hadishoptwo · hadi-two.example.com")).toBeVisible();

  // rename the title; the path name stays
  await page.getByRole("tab", { name: "Settings" }).click();
  await page.getByLabel("Name shown in the panel").fill("Hadi Store (BD)");
  await page.getByRole("button", { name: "Save" }).first().click();
  await expect(page.getByText("Project name saved.")).toBeVisible();
  await expect(page.getByRole("heading", { name: "Hadi Store (BD)" })).toBeVisible();
  await expect(page.getByText("hadishoptwo · hadi-two.example.com")).toBeVisible();

  await page.goto("/projects");
  await expect(page.getByTestId("projects")).toContainText("Al Hadi Shop");
  await expect(page.getByTestId("projects")).toContainText("Hadi Store (BD)");
  await expect(page.getByTestId("projects")).toContainText("alhadishop");

  await deleteProject(page, "alhadishop");
  await deleteProject(page, "hadishoptwo");
  expect(errors).toEqual([]);
});
