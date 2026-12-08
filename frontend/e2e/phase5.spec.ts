import { expect, test } from "@playwright/test";
import { signIn, watchErrors } from "./helpers";

test("resources: presets, custom limits, live usage", async ({ page }, info) => {
  test.skip(info.project.name !== "desktop");
  test.setTimeout(120_000);
  const errors = watchErrors(page);
  await signIn(page);

  await page.goto("/projects/new");
  await page.getByRole("tab", { name: "Node.js" }).click();
  await page.getByLabel("Domain", { exact: true }).fill("lim.example.com");
  await page.getByLabel("Start command").fill("node a.js");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "lim" })).toBeVisible();

  await page.getByRole("tab", { name: "Resources" }).click();
  await expect(page.getByTestId("usage")).toContainText("RAM");
  await expect(page.getByTestId("usage")).toContainText("of 512 MB");
  await expect(page.getByTestId("capacity")).toContainText("kept for the system");
  await expect(page.getByRole("radio", { name: /Small \(default\)/ })).toHaveAttribute("aria-checked", "true");

  await page.getByRole("radio", { name: /Tiny/ }).click();
  await expect(page.getByLabel("RAM (MB)", { exact: true })).toHaveValue("256");
  await page.getByRole("button", { name: "Save and apply" }).click();
  await expect(page.getByText("Limits saved and applied.")).toBeVisible();
  await expect(page.getByTestId("usage")).toContainText("of 256 MB");

  // custom values are range-checked
  await page.getByLabel("RAM (MB)", { exact: true }).fill("10");
  await page.getByRole("button", { name: "Save and apply" }).click();
  await expect(page.getByRole("alert").first()).toContainText("32 MB");
  await page.getByLabel("RAM (MB)", { exact: true }).fill("300");
  await page.getByLabel("CPU (%)", { exact: true }).fill("30");
  await page.getByRole("button", { name: "Save and apply" }).click();
  await expect(page.getByRole("button", { name: "Save and apply" })).toBeDisabled();
  await expect(page.getByTestId("usage")).toContainText("of 300 MB");

  // a static site has only a disk quota
  await page.goto("/projects/new");
  await page.getByRole("tab", { name: "Static" }).click();
  await page.getByLabel("Domain", { exact: true }).fill("files.example.com");
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByRole("heading", { name: "files" })).toBeVisible();
  await page.getByRole("tab", { name: "Resources" }).click();
  await expect(page.getByText("only the disk quota applies")).toBeVisible();

  for (const n of ["files", "lim"]) {
    await page.goto(`/projects/${n}`);
    await page.getByRole("tab", { name: "Settings" }).click();
    await page.getByRole("button", { name: `Delete ${n}` }).click();
    await page.getByRole("dialog").getByLabel(`Type ${n} to confirm`).fill(n);
    await page.getByRole("dialog").getByRole("button", { name: "Delete project" }).click();
    await expect(page.getByRole("heading", { name: "Projects" })).toBeVisible();
  }
  expect(errors).toEqual([]);
});
