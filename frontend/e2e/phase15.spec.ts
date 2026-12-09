import { test, expect } from "@playwright/test";
import { deleteProject, signIn, watchErrors } from "./helpers";

test("folders: create, add a project inside, move, rename, delete", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(120_000);
  const errors = watchErrors(page);
  await signIn(page);
  await page.goto("/projects");
  await page.getByRole("button", { name: "New folder" }).click();
  await page.getByLabel("Folder name").fill("Client A");
  await page.getByLabel("Description (optional)").fill("shop and blog");
  await page.getByRole("button", { name: "Create folder" }).click();
  const section = page.getByTestId("folder-Client A");
  await expect(section).toContainText("0 projects");

  // New Project from inside the folder keeps the folder
  await section.getByRole("link", { name: "New Project" }).click();
  await page.getByRole("tab", { name: "Static" }).click();
  await expect(page.getByLabel("Folder")).toHaveValue("Client A");
  await page.getByLabel("Domain", { exact: true }).fill("folder-site.example.com");
  await expect(page.getByTestId("summary")).toContainText("Client A");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "foldersite" })).toBeVisible();

  await page.goto("/projects");
  await expect(section).toContainText("1 project");
  await expect(section).toContainText("foldersite");

  // rename
  await page.getByRole("button", { name: "Edit folder Client A" }).click();
  await page.getByLabel("Folder name").fill("Client B");
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByTestId("folder-Client B")).toContainText("foldersite");

  // move out from the project's settings
  await page.getByTestId("folder-Client B").getByText("foldersite").click();
  await page.getByRole("tab", { name: "Settings" }).click();
  await expect(page.getByLabel("Folder on the Projects page")).toHaveValue("Client B");
  await page.getByLabel("Folder on the Projects page").selectOption("");
  await page.getByRole("button", { name: "Move" }).click();
  await expect(page.getByText("Moved out of its folder.")).toBeVisible();

  // deleting a folder keeps its projects
  await page.goto("/projects");
  await expect(page.getByTestId("folder-Client B")).toContainText("0 projects");
  await page.getByRole("button", { name: "Delete folder Client B" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Delete folder" }).click();
  await expect(page.getByTestId("folder-Client B")).toHaveCount(0);
  await expect(page.getByTestId("projects")).toContainText("foldersite");
  await deleteProject(page, "foldersite");
  expect(errors).toEqual([]);
});
