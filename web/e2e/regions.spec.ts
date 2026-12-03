import { expect, test, type Page } from "@playwright/test";

const go = (page: Page, name: string) => page.getByRole("navigation", { name: "Sections" }).getByRole("button", { name, exact: true }).click();

test("regions appear while the search runs, stop keeps them, a region's centre pins into the comparison", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto("/");
  await expect(page.getByText("Loading the calculation engine")).toHaveCount(0, { timeout: 30_000 });
  await page.getByRole("button", { name: "Use demo data" }).click();
  await go(page, "Strategy");
  await page.getByText("Building blocks and budget").click();
  await page.getByLabel("Trees per generation").fill("12");
  await page.getByLabel("Generations").fill("4");
  await page.getByLabel("Shapes to tune after").fill("2");
  await page.getByLabel("Trials per shape").fill("5000");
  await page.getByRole("button", { name: "Find new rules" }).click();
  await page.getByRole("group", { name: "Strategy view" }).getByRole("button", { name: /^Regions/ }).click();
  const table = page.getByRole("table", { name: "Shapes and their regions" });
  // Stage 2 has 10 000 trials to go: the regions are there long before the end.
  await expect(page.getByText(/tuning the numbers of 2 shapes/)).toBeVisible({ timeout: 90_000 });
  await expect(table.getByRole("row").nth(1)).toBeVisible();
  await expect(page.getByRole("img", { name: /Score by .*one line per era/ })).toBeVisible();
  await expect(page.getByRole("group", { name: "Archive" })).toBeVisible();
  await expect(page.getByRole("table", { name: "What drives the result" }).getByRole("row").nth(1)).toBeVisible();
  await page.waitForTimeout(3000);
  await page.screenshot({ path: "test-results/walk/16-regions.png", fullPage: true });
  await page.getByRole("button", { name: "Stop", exact: true }).first().click();
  await expect(page.getByText(/stopped, everything found so far is kept/)).toBeVisible({ timeout: 30_000 });
  await expect(table.getByRole("row").nth(1)).toBeVisible();
  // the stopped search keeps its state: a sweep around the centre adds the local columns
  await page.getByRole("button", { name: "Sweep around the centre" }).click();
  await expect(page.getByRole("columnheader", { name: "Around the rule" })).toBeVisible({ timeout: 60_000 });
  await table.getByRole("row").nth(1).getByRole("button", { name: "Pin" }).click();
  await page.getByRole("group", { name: "Strategy view" }).getByRole("button", { name: "Evaluation" }).click();
  await expect(page.getByRole("cell", { name: /^Region 1\.1:/ })).toBeVisible({ timeout: 30_000 });
  expect(errors).toEqual([]);
});
