import { expect, test, type Page } from "@playwright/test";

const go = (page: Page, name: string) => page.getByRole("navigation", { name: "Sections" }).getByRole("button", { name, exact: true }).click();

async function demo(page: Page) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto("/");
  await expect(page.getByText("Loading the calculation engine")).toHaveCount(0, { timeout: 30_000 });
  await page.getByRole("button", { name: "Use demo data" }).click();
  await expect(page.getByRole("heading", { name: "Demo data (synthetic)" })).toBeVisible();
  return errors;
}

test("the Plan tab runs a withdrawal plan with a pension and finds the highest spending", async ({ page }) => {
  const errors = await demo(page);
  await go(page, "Plan");
  await page.getByLabel("Start with").fill("400000");
  await page.getByLabel("Born").fill("1962-06");
  await page.getByLabel("Over").fill("20");
  await page.getByRole("button", { name: "Remove phase 2" }).click();
  const first = page.getByRole("group", { name: "Phase 1" });
  await first.getByLabel("world").fill("60");
  await first.getByLabel("bonds").fill("40");
  await first.getByLabel("pays out").check();
  await first.getByLabel("Need a month").fill("2500");
  await page.getByLabel("a statutory pension").check();
  await page.getByLabel("Pension a month").fill("900");
  await page.getByLabel("Futures", { exact: true }).fill("40");
  await page.getByRole("button", { name: "Run the plan" }).click();
  const stage = page.getByRole("main", { name: "Plan" });
  await expect(stage.getByText("Value after tax at the end, median")).toBeVisible({ timeout: 60_000 });
  await expect(stage.getByText(/Money lasts to age \d+/)).toBeVisible();
  await expect(stage.getByText("In today's money")).toBeVisible();
  await expect(stage.getByRole("list", { name: "Survival by age" }).getByRole("listitem")).not.toHaveCount(0);

  await page.getByRole("button", { name: "Find the highest spending" }).click();
  await expect(page.getByText(/a month in today's money is paid in 90% of the futures/)).toBeVisible({ timeout: 90_000 });
  await page.getByRole("button", { name: "Use it" }).click();
  await expect(stage.getByText("The settings changed since this run")).toBeVisible();
  expect(errors).toEqual([]);
});

test("a saved strategy runs as a phase on the timeline, and the search fills an open number", async ({ page }) => {
  const errors = await demo(page);
  await go(page, "Strategy");
  await page.getByLabel("Name to save the rule as").fill("Trend");
  await page.getByRole("button", { name: "Save rule" }).click();
  await go(page, "Plan");
  const second = page.getByRole("group", { name: "Phase 2" });
  await second.getByLabel("What phase 2 holds").selectOption("s:Trend");
  await expect(second.getByText(/Not tested on a holdout yet|Holdout CAGR/)).toBeVisible();
  await second.getByLabel("When phase 2 starts").selectOption("date");
  await page.getByLabel("Futures", { exact: true }).fill("20");
  await page.getByRole("button", { name: "Run the plan" }).click();
  const stage = page.getByRole("main", { name: "Plan" });
  const timeline = stage.getByRole("group", { name: "Timeline" });
  await expect(timeline).toBeVisible({ timeout: 60_000 });
  await expect(timeline.getByText("Build").first()).toBeVisible();
  await expect(timeline.getByRole("list", { name: "Phase starts" })).toContainText("Live off it");
  await page.screenshot({ path: "test-results/plan-timeline.png" });

  await page.getByLabel("Goal", { exact: true }).selectOption("wealth");
  await page.getByLabel("Leave open").selectOption({ label: "Live off it: start month" });
  await page.getByLabel("Candidates").fill("8");
  await page.getByRole("button", { name: "Search the open numbers" }).click();
  const result = stage.getByRole("region", { name: "Plan search" });
  await expect(result.getByText("On fresh futures")).toBeVisible({ timeout: 120_000 });
  await expect(result.getByText(/Live off it: start month: \d{4}-\d{2}/)).toBeVisible();
  await page.screenshot({ path: "test-results/plan-search.png", fullPage: true });
  await result.getByRole("button", { name: "Use these numbers" }).click();
  await expect(result.getByRole("button", { name: "Use these numbers" })).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("a crash of the history strikes when the second phase starts", async ({ page }) => {
  const errors = await demo(page);
  await go(page, "Plan");
  await page.getByLabel("Futures", { exact: true }).fill("20");
  await page.getByRole("button", { name: "Run the plan" }).click();
  const stage = page.getByRole("main", { name: "Plan" });
  await expect(stage.getByText("Value after tax at the end, median")).toBeVisible({ timeout: 60_000 });
  const median = await stage.locator(".kpi .v").first().textContent();
  const crash = page.getByLabel("Crash");
  await expect(crash.locator("option")).not.toHaveCount(1);
  await crash.selectOption({ index: 1 });
  await page.getByLabel("Strikes").selectOption({ label: "when Live off it starts (median)" });
  await page.getByRole("button", { name: "Run the plan" }).click();
  await expect(stage.getByText("The settings changed since this run")).toHaveCount(0, { timeout: 60_000 });
  await expect(stage.locator(".kpi .v").first()).not.toHaveText(median ?? "");
  expect(errors).toEqual([]);
});

test("the evaluation shows today's money and risk against buy and hold", async ({ page }) => {
  const errors = await demo(page);
  await go(page, "Strategy");
  const card = page.locator(".card", { has: page.getByRole("heading", { name: "In today's money and risk" }) });
  await expect(card).toBeVisible({ timeout: 30_000 });
  for (const row of ["Real return a year", "Worst day in 20 (VaR 95%)", "Beta", "Tracking error", "Information ratio"]) await expect(card.getByText(row)).toBeVisible();
  await expect(card.getByText("Volatility over the year before")).toBeVisible();
  expect(errors).toEqual([]);
});

/** A registry export: 1x, 2x and, optionally, the 2x's financing (4 %, 0 % in the last month). */
function exportCsv(financing: boolean) {
  let a = 100;
  let l = 100;
  let s = 11;
  const u = () => ((s = (s * 16807) % 2147483647) / 2147483647) - 0.5;
  const days: string[] = [];
  const d = new Date(Date.UTC(2014, 0, 2));
  for (; days.length < 2600; d.setUTCDate(d.getUTCDate() + 1)) if (d.getUTCDay() !== 0 && d.getUTCDay() !== 6) days.push(d.toISOString().slice(0, 10));
  const lines = [`date,msci_world_1x,msci_world_2x,cash_rate${financing ? ",financing_msci_world_2x" : ""}`];
  days.forEach((day, t) => {
    const rate = t >= days.length - 21 ? 0 : 0.04;
    const r = 0.0004 + 0.02 * u();
    if (t) {
      a *= 1 + r;
      l *= 1 + 2 * r - rate / 252;
    }
    lines.push(`${day},${a.toFixed(4)},${l.toFixed(4)},0.01${financing ? `,${rate}` : ""}`);
  });
  return lines.join("\n");
}

test("a neutral plan of an exported 2x borrows at today's rate when the export carries it", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto("/");
  await expect(page.getByText("Loading the calculation engine")).toHaveCount(0, { timeout: 30_000 });
  const median = async (financing: boolean) => {
    await go(page, "Data");
    await page.getByLabel("Choose a price CSV").setInputFiles({ name: "export.csv", mimeType: "text/csv", buffer: Buffer.from(exportCsv(financing)) });
    await expect(page.getByRole("heading", { name: "msci_world_1x, msci_world_2x in EUR" })).toBeVisible();
    await go(page, "Plan");
    const remove = page.getByRole("button", { name: "Remove Live off it" });
    if (await remove.count()) await remove.click();
    const phase = page.getByRole("group", { name: "Phase 1" });
    await phase.getByLabel("msci_world_2x").fill("100");
    await phase.getByLabel("msci_world_1x").fill("0");
    await expect(phase.getByLabel("msci_world_1x")).toHaveValue("0");
    await page.getByLabel("Over", { exact: true }).fill("5");
    const returns = page.getByLabel(/^Returns/);
    if (!(await returns.isVisible())) await page.getByText("Scenario", { exact: true }).click();
    await returns.selectOption("neutral");
    await page.getByLabel("Futures", { exact: true }).fill("40");
    await page.getByRole("button", { name: "Run the plan" }).click();
    const stage = page.getByRole("main", { name: "Plan" });
    await expect(stage.getByText("Value after tax at the end, median")).toBeVisible({ timeout: 60_000 });
    await expect(stage.getByText("The settings changed since this run")).toHaveCount(0);
    const text = await stage.innerText();
    return Number(/Value after tax at the end, median\s+\D*([\d.,]+)/.exec(text)![1].replace(/[.,]/g, ""));
  };
  const sampled = await median(false);
  const today = await median(true);
  // 4 % less interest on the borrowed half for 5 years: about 20 % more.
  expect(today / sampled).toBeGreaterThan(1.1);
  expect(errors).toEqual([]);
});

test("the Plan tab opens before any data is loaded", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto("/");
  await expect(page.getByText("Loading the calculation engine")).toHaveCount(0, { timeout: 30_000 });
  await go(page, "Plan");
  await expect(page.getByRole("group", { name: "Phase 1" })).toBeVisible();
  expect(errors).toEqual([]);
});

test("a plan starts from the imported depot", async ({ page }) => {
  const errors = await demo(page);
  await go(page, "Depot");
  const csv = "date,kind,security,shares,price\n2021-01-04,buy,IE00B4L5Y983,100,60\n";
  await page.getByLabel("Choose a broker export").setInputFiles({ name: "depot.csv", mimeType: "text/csv", buffer: Buffer.from(csv) });
  await expect(page.getByText(/Your depot on \d{4}-\d{2}-\d{2}/)).toBeVisible();
  await go(page, "Plan");
  await page.getByLabel(/start from my depot/).check();
  await page.getByLabel("Cash beside it").fill("14000");
  await page.getByLabel("Futures", { exact: true }).fill("40");
  await page.getByRole("button", { name: "Run the plan" }).click();
  await expect(page.getByRole("main", { name: "Plan" }).getByText("Value after tax at the end, median")).toBeVisible({ timeout: 60_000 });
  expect(errors).toEqual([]);
});
