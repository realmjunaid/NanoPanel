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
  const card = page.getByTestId("folder-Client A");
  await expect(card).toContainText("0 projects");
  await expect(card).toContainText("shop and blog");
  await expect(card).toContainText("Created");

  // open the folder; New Project from inside it keeps the folder
  await card.getByRole("link", { name: "Open folder Client A" }).click();
  await expect(page).toHaveURL(/folder=Client(\+|%20)A/);
  await expect(page.getByRole("heading", { name: "Client A" })).toBeVisible();
  await expect(page.getByText("Empty folder")).toBeVisible();
  await page.getByRole("main").getByRole("link", { name: "New Project" }).click();
  await page.getByRole("tab", { name: "Static" }).click();
  await expect(page.getByLabel("Folder")).toHaveValue("Client A");
  await page.getByLabel("Domain", { exact: true }).fill("folder-site.example.com");
  await expect(page.getByTestId("summary")).toContainText("Client A");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "foldersite" })).toBeVisible();

  // the card counts it; inside the folder it is listed, outside it is not
  await page.goto("/projects");
  await expect(card).toContainText("1 project");
  await expect(page.getByTestId("projects")).toHaveCount(0);
  await card.getByRole("link", { name: "Open folder Client A" }).click();
  await expect(page.getByTestId("folder-projects")).toContainText("foldersite");

  // rename from the card's menu
  await page.getByRole("link", { name: "Projects" }).first().click();
  await page.getByRole("button", { name: "Folder actions Client A" }).click();
  await page.getByRole("menuitem", { name: "Edit folder Client A" }).click();
  await page.getByLabel("Folder name").fill("Client B");
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByTestId("folder-Client B")).toContainText("1 project");

  // move out from the project's settings
  await page.getByRole("link", { name: "Open folder Client B" }).click();
  await page.getByTestId("folder-projects").getByText("foldersite").click();
  await page.getByRole("tab", { name: "Settings" }).click();
  await expect(page.getByLabel("Folder on the Projects page")).toHaveValue("Client B");
  await page.getByLabel("Folder on the Projects page").selectOption("");
  await page.getByRole("button", { name: "Move" }).click();
  await expect(page.getByText("Moved out of its folder.")).toBeVisible();

  // deleting a folder keeps its projects
  await page.goto("/projects");
  await expect(page.getByTestId("folder-Client B")).toContainText("0 projects");
  await page.getByRole("button", { name: "Folder actions Client B" }).click();
  await page.getByRole("menuitem", { name: "Delete folder Client B" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Delete folder" }).click();
  await expect(page.getByTestId("folder-Client B")).toHaveCount(0);
  await expect(page.getByTestId("projects")).toContainText("foldersite");
  // an unknown folder in the address says so
  await page.goto("/projects?folder=Nope");
  await expect(page.getByRole("heading", { name: "Folder not found" })).toBeVisible();
  await deleteProject(page, "foldersite");
  expect(errors).toEqual([]);
});
