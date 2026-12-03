import { expect, test, type Page } from "@playwright/test";

const go = (page: Page, name: string) => page.getByRole("navigation", { name: "Sections" }).getByRole("button", { name, exact: true }).click();
const shot = (page: Page, name: string) => page.screenshot({ path: `test-results/walk/${name}.png` });

function watchConsole(page: Page) {
  const errors: string[] = [];
  page.on("console", (m) => m.type() === "error" && errors.push(m.text()));
  page.on("pageerror", (e) => errors.push(String(e)));
  return errors;
}

async function ready(page: Page) {
  await page.goto("/");
  await expect(page.getByText("Loading the calculation engine")).toHaveCount(0, { timeout: 30_000 });
}

test("edit the tree by clicking: select, change fields, replace, weights, branches", async ({ page }) => {
  const errors = watchConsole(page);
  await ready(page);
  await page.getByRole("button", { name: "Use demo data" }).click();
  await expect(page.getByRole("heading", { name: "Demo data (synthetic)" })).toBeVisible();
  await shot(page, "01-demo-loaded");
  await go(page, "Strategy");

  const tree = page.getByRole("tree", { name: "Strategy tree" });
  await tree.getByRole("treeitem", { name: /signal: SMA 200 of world/ }).click();
  await expect(page.getByLabel("Period (days)")).toHaveValue("200");
  await page.getByLabel("Period (days)").fill("150");
  await expect(tree.getByRole("treeitem", { name: /SMA 150 of world/ })).toBeVisible();
  await page.getByLabel("Signal", { exact: true }).selectOption("ema");
  await expect(tree.getByRole("treeitem", { name: /EMA 150 of world/ })).toBeVisible();
  await shot(page, "02-signal-edited");

  await tree.getByRole("treeitem", { name: /weights: 100% world/ }).click();
  await page.getByRole("button", { name: "Add bonds" }).click();
  await page.getByLabel("Weight of bonds in percent").fill("40");
  await page.getByLabel("Weight of world in percent").fill("60");
  await expect(tree.getByRole("treeitem", { name: /60% world, 40% bonds/ })).toBeVisible();
  await expect(page.getByText("100% invested, 0% cash")).toBeVisible();
  await page.getByLabel("Weight of bonds in percent").fill("60");
  await expect(page.getByText(/more than 100% is not allowed/)).toBeVisible();
  await page.getByLabel("Weight of bonds in percent").fill("40");
  await shot(page, "03-weights");

  await tree.getByRole("treeitem", { name: /compare/ }).click();
  await page.getByLabel("Replace with").selectOption({ label: "All of" });
  await expect(tree.getByRole("treeitem", { name: /and: all of/ })).toBeVisible();
  await page.getByRole("button", { name: "Add a branch" }).click();
  await expect(tree.getByRole("treeitem", { name: /compare/ })).toHaveCount(3);
  await page.getByRole("button", { name: "Remove the last branch" }).click();
  await expect(tree.getByRole("treeitem", { name: /compare/ })).toHaveCount(2);
  await shot(page, "04-and-branches");

  // a ranking leaf: skip can go back to 0
  await tree.getByRole("treeitem", { name: /weights: 60% world/ }).click();
  await page.getByLabel("Replace with").selectOption({ label: "Momentum ranking" });
  await page.getByLabel("Skip recent (days)").fill("21");
  await page.getByLabel("Skip recent (days)").fill("0");
  await expect(page.getByLabel("Skip recent (days)")).toHaveValue("0");
  await page.getByLabel("Replace with").selectOption({ label: "Dual momentum" });
  await expect(page.getByLabel("Only if beating cash")).toBeChecked();

  // keyboard: Tab to a node and select it with Enter
  await tree.getByRole("treeitem").first().focus();
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  await expect(tree.getByRole("treeitem", { selected: true })).toHaveCount(1);

  await expect(page.getByText("CAGR after tax")).toBeVisible();
  await shot(page, "05-backtest");
  expect(errors).toEqual([]);
});

test("an invalid tree shows what is wrong in the log", async ({ page }) => {
  await ready(page);
  await page.getByRole("button", { name: "Use demo data" }).click();
  await go(page, "Strategy");
  const tree = page.getByRole("tree", { name: "Strategy tree" });
  await tree.getByRole("treeitem", { name: /weights: 100% world/ }).click();
  await page.getByRole("button", { name: "Add bonds" }).click();
  await page.getByLabel("Weight of bonds in percent").fill("50");
  await expect(page.getByRole("alert").filter({ hasText: "The weights add up to more than 100%" }).first()).toBeVisible();
  await shot(page, "06-error");
});

test("search: start, stop, start again, open candidates, holdout table", async ({ page }) => {
  const errors = watchConsole(page);
  await ready(page);
  await page.getByRole("button", { name: "Use demo data" }).click();
  await go(page, "Strategy");
  await page.getByText("Building blocks and budget").click();
  // A small population keeps the front small: its circles do not cover each other.
  await page.getByLabel("Trees per generation").fill("12");
  await page.getByLabel("Generations").fill("200");
  await page.getByLabel("Shapes to tune after").fill("2");
  await page.getByLabel("Trials per shape").fill("24");
  await page.getByRole("button", { name: "Find new rules" }).click();
  await expect(page.getByText(/Generation \d+ of 200/)).toBeVisible({ timeout: 30_000 });
  await go(page, "Data");
  await page.getByRole("button", { name: "Use demo data" }).click();
  await expect(page.getByRole("alert").filter({ hasText: "Stop the search before loading other data." })).toBeVisible();
  await go(page, "Strategy");
  await page.getByRole("button", { name: "Stop" }).click();
  await expect(page.getByRole("button", { name: "Find new rules" })).toBeVisible({ timeout: 30_000 });
  await shot(page, "07-stopped");

  await page.getByLabel("Generations").fill("5");
  await page.getByRole("button", { name: "Find new rules" }).click();
  await expect(page.getByRole("heading", { name: "Best trade-offs found" })).toBeVisible({ timeout: 120_000 });
  await expect(page.getByRole("row", { name: /Buy and hold world/ })).toBeVisible();
  await shot(page, "08-front");
  const circles = page.getByRole("group", { name: "Pareto front" }).getByRole("button");
  await circles.first().click();
  await expect(page.getByText("CAGR after tax")).toBeVisible();
  await expect(page.getByRole("tree", { name: "Strategy tree" })).toBeVisible();
  await shot(page, "09-candidate-tree");
  expect(errors).toEqual([]);
});

test("depot: generic CSV gives positions and tax", async ({ page }) => {
  await ready(page);
  await go(page, "Depot");
  const csv = "date,kind,security,shares,price\n2021-01-04,buy,IE00B4L5Y983,10,60\n2023-06-01,buy,BTC,0.1,25000\n2024-02-01,sell,IE00B4L5Y983,4,80\n";
  await page.getByLabel("Choose a broker export").setInputFiles({ name: "depot.csv", mimeType: "text/csv", buffer: Buffer.from(csv) });
  await expect(page.getByText(/Your depot on \d{4}-\d{2}-\d{2}/)).toBeVisible();
  await expect(page.getByText(/Cash is negative because the export has no deposits/)).toBeVisible();
  const btc = page.getByLabel("Tax treatment of BTC");
  await btc.selectOption("crypto");
  await expect(btc).toHaveValue("crypto");
  await expect(page.getByText("set by you")).toBeVisible();
  await shot(page, "10-depot");
});

test("narrow screen stacks the panels", async ({ browser }) => {
  const page = await browser.newPage({ viewport: { width: 375, height: 800 } });
  await ready(page);
  // A phone's first screen is the ways to prices, not the settings.
  await expect(page.getByRole("heading", { name: "Bring your prices" })).toBeVisible();
  await page.getByRole("button", { name: "Try demo data" }).click();
  await go(page, "Strategy");
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(overflow).toBeLessThanOrEqual(0);
  await expect(page.getByText("1 Build your rule")).toBeVisible();
  await expect(page.getByText("CAGR after tax")).toBeHidden();
  await page.getByRole("tab", { name: "Results" }).click();
  await expect(page.getByText("CAGR after tax")).toBeVisible();
  await expect(page.getByText("1 Build your rule")).toBeHidden();
  // The choice is kept per view: Plan opens on its settings.
  await go(page, "Plan");
  await expect(page.getByRole("button", { name: "Run the plan" })).toBeVisible();
  await page.screenshot({ path: "test-results/walk/11-mobile.png", fullPage: true });
  await page.close();
});

test("first visit: the consent card fills the stage", async ({ browser }) => {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  await ready(page);
  await expect(page.getByRole("button", { name: "Allow and load Bitcoin" })).toBeVisible();
  await shot(page, "00-first-visit");
  await page.getByRole("button", { name: "Try demo data" }).click();
  await expect(page.getByRole("heading", { name: "Demo data (synthetic)" })).toBeVisible();
  await page.getByRole("button", { name: /Trend: 200-day average/ }).click();
  await expect(page.getByText("CAGR after tax")).toBeVisible();
  await expect(page.getByText(/B&H/).first()).toBeVisible();
  await shot(page, "12-template-backtest");
  await expect(page.getByText("Every window of N years")).toBeVisible();
  await page.getByRole("button", { name: "Simulate possible futures" }).click();
  await expect(page.getByText("Value if sold at the end")).toBeVisible({ timeout: 60_000 });
  await page.getByRole("main").evaluate((m) => m.scrollTo(0, m.scrollHeight));
  await shot(page, "13-futures");
  await page.close();
});

test("open parts: build half a rule, let the search fill the rest", async ({ page }) => {
  const errors = watchConsole(page);
  await ready(page);
  await page.getByRole("button", { name: "Use demo data" }).click();
  await go(page, "Strategy");
  const tree = page.getByRole("tree", { name: "Strategy tree" });
  await tree.getByRole("treeitem", { name: /signal: SMA 200 of world/ }).click();
  await page.getByRole("button", { name: "Open this number for the search" }).click();
  await expect(tree.getByRole("treeitem", { name: /SMA 100–300 of world/ })).toBeVisible();
  await page.getByLabel("Period (days): from").fill("150");
  await expect(tree.getByRole("treeitem", { name: /SMA 150–300 of world/ })).toBeVisible();
  await tree.getByRole("treeitem", { name: /weights: all cash/ }).click();
  await page.getByLabel("Replace with").selectOption({ label: "Open: let the search fill this" });
  await expect(tree.getByRole("treeitem", { name: /open: the search fills this/ })).toBeVisible();
  await expect(page.getByText("CAGR after tax")).toBeVisible();
  await shot(page, "14-open-parts");

  await page.getByText("Building blocks and budget").click();
  await page.getByLabel("Trees per generation").fill("12");
  await page.getByLabel("Generations").fill("3");
  await page.getByLabel("Shapes to tune after").fill("2");
  await page.getByLabel("Trials per shape").fill("24");
  await page.getByRole("button", { name: "Tune my rule" }).click();
  await expect(page.getByRole("heading", { name: "Best trade-offs found" })).toBeVisible({ timeout: 120_000 });
  await page.getByRole("row", { name: /^Rule 1\b/ }).click();
  await expect(page.getByText("CAGR after tax")).toBeVisible();
  const root = tree.getByRole("treeitem").first();
  await expect(root).toHaveAccessibleName(/^if:/);
  await expect(tree.getByRole("treeitem", { name: /signal: SMA (1[5-9]\d|2\d\d|300) of world/ })).toBeVisible();
  await expect(tree.getByRole("treeitem", { name: /open:/ })).toHaveCount(0);
  await shot(page, "15-open-parts-result");
  await page.getByRole("button", { name: "Back to your rule with open parts" }).click();
  await expect(tree.getByRole("treeitem", { name: /open: the search fills this/ })).toBeVisible();
  expect(errors).toEqual([]);
});

test("the side panel resizes by dragging its edge and keeps the width per view", async ({ page }) => {
  await ready(page);
  await go(page, "Strategy");
  const side = page.getByRole("complementary", { name: "Strategy settings" });
  const edge = page.getByRole("separator", { name: "Resize the side panel" });
  const w0 = (await side.boundingBox())!.width;
  const b = (await edge.boundingBox())!;
  await page.mouse.move(b.x + b.width / 2, b.y + 100);
  await page.mouse.down();
  await page.mouse.move(b.x + b.width / 2 + 150, b.y + 100, { steps: 5 });
  await page.mouse.up();
  expect((await side.boundingBox())!.width).toBeCloseTo(w0 + 150, -1);
  await page.reload();
  await expect(page.getByText("Loading the calculation engine")).toHaveCount(0, { timeout: 30_000 });
  await go(page, "Strategy");
  expect((await side.boundingBox())!.width).toBeCloseTo(w0 + 150, -1);
  await edge.dblclick();
  expect((await side.boundingBox())!.width).toBeCloseTo(w0, -1);
});

test("depot: the example shows holdings without a file", async ({ page }) => {
  await ready(page);
  await go(page, "Depot");
  await page.getByRole("button", { name: "Try this example" }).click();
  await expect(page.getByText(/Your depot on \d{4}-\d{2}-\d{2}/)).toBeVisible();
  await expect(page.getByLabel("Tax treatment of BTC")).toHaveValue("crypto");
});

test("building blocks: drag one onto the rule, see what it did, pin and compare, withdraw", async ({ page }) => {
  const errors = watchConsole(page);
  await ready(page);
  await page.getByRole("button", { name: "Use demo data" }).click();
  await go(page, "Strategy");
  const tree = page.getByRole("tree", { name: "Strategy tree" });
  await expect(page.getByText("CAGR after tax")).toBeVisible();
  await page.getByRole("button", { name: "Pin this rule" }).click();
  await page.getByRole("button", { name: "+ 60/40 world/bonds" }).dragTo(tree.getByRole("treeitem", { name: /weights: 100% world/ }));
  await expect(tree.getByRole("treeitem", { name: /60% world, 40% bonds/ })).toBeVisible();
  await expect(page.getByText(/Last change: .*replaced by 60% world, 40% bonds/)).toBeVisible();
  await expect(page.locator(".delta").first()).toBeVisible();
  await expect(page.getByRole("row", { name: /100% world while world > SMA 200, else all cash/ })).toBeVisible();
  await page.getByLabel("Save or withdraw").selectOption("withdraw");
  await page.getByRole("button", { name: "Find the highest withdrawal" }).click();
  await expect(page.getByText(/Last change: Highest monthly withdrawal over the window: \d+/)).toBeVisible({ timeout: 30_000 });
  await expect(page.getByText(/withdrawn, 2000-01-03/)).toBeVisible();
  await shot(page, "16-blocks-compare-withdraw");
  expect(errors).toEqual([]);
});

test("depot: the example shows totals, tax per year and the same money elsewhere", async ({ page }) => {
  await ready(page);
  await page.getByRole("button", { name: "Use demo data" }).click();
  await go(page, "Depot");
  await page.getByRole("button", { name: "Try this example" }).click();
  await expect(page.getByRole("row", { name: /^Total/ })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Tax per year" })).toBeVisible();
  await page.getByRole("button", { name: "Same money in world" }).click();
  await expect(page.getByRole("row", { name: /Same money in world/ })).toBeVisible();
  await page.getByRole("button", { name: "Test it in Strategy" }).click();
  await expect(page.getByRole("tree", { name: "Strategy tree" }).getByRole("treeitem", { name: /weights: .*world/ })).toBeVisible();
  await expect(page.getByText(/Starts from your depot: \d+ lots/)).toBeVisible();
  await expect(page.getByText("your depot's lots, their untaxed gains taxed when sold")).toBeVisible();
  await shot(page, "17-depot");
});

test("retirement: pension later, would it have lasted, tax per year and trades", async ({ page }) => {
  await ready(page);
  await page.getByRole("button", { name: "Use demo data" }).click();
  await go(page, "Strategy");
  await expect(page.getByText("Return a year, all tax paid").first()).toBeVisible();
  await page.getByLabel("Save or withdraw").selectOption("withdraw");
  await page.locator("#monthly").fill("400");
  await page.locator("#pension-from").fill("2010-01-01");
  await page.getByLabel("Pension a month").fill("150");
  await page.getByRole("button", { name: "Would it have lasted?" }).click();
  await expect(page.getByText(/Lasted 25 years in \d+ of \d+ start years/)).toBeVisible();
  await expect(page.getByRole("listitem").filter({ hasText: "2000" }).first()).toBeVisible();
  await page.getByText("Money and tax per year").click();
  await expect(page.getByRole("columnheader", { name: "Loss pot" })).toBeVisible();
  await page.locator("summary").filter({ hasText: /^Trades/ }).click();
  await expect(page.getByRole("columnheader", { name: "Gain", exact: true })).toBeVisible();
  await page.getByLabel("in today’s money").check();
  await expect(page.getByText(/in 2000 money/)).toBeVisible();
  await page.getByRole("button", { name: "Settings on the right" }).click();
  await shot(page, "18-retirement");
});
