import { expect, test, type Page } from "@playwright/test";

const go = (page: Page, name: string) => page.getByRole("navigation", { name: "Sections" }).getByRole("button", { name, exact: true }).click();


function sampleCsv() {
  let a = 100;
  let b = 100;
  let s = 7;
  const u = () => ((s = (s * 16807) % 2147483647) / 2147483647) - 0.5;
  const lines = ["date,world,bonds,cash_rate"];
  const d = new Date(Date.UTC(2010, 0, 4));
  for (let t = 0; t < 2600; d.setUTCDate(d.getUTCDate() + 1)) {
    if (d.getUTCDay() === 0 || d.getUTCDay() === 6) continue;
    a *= 1 + 0.0004 + 0.02 * u();
    b *= 1 + 0.0001 + 0.005 * u();
    lines.push(`${d.toISOString().slice(0, 10)},${a.toFixed(4)},${b.toFixed(4)},0.01`);
    t++;
  }
  return lines.join("\n");
}

test("load a CSV, backtest, search, open a Pareto tree", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByText("Loading the calculation engine")).toHaveCount(0, { timeout: 30_000 });

  await page.getByLabel("Choose a price CSV").setInputFiles({ name: "sample.csv", mimeType: "text/csv", buffer: Buffer.from(sampleCsv()) });
  await expect(page.getByRole("heading", { name: "world, bonds in EUR" })).toBeVisible();

  await page.screenshot({ path: "test-results/data.png" });
  await go(page, "Strategy");
  await expect(page.getByText("CAGR after tax")).toBeVisible();
  await page.screenshot({ path: "test-results/backtest.png" });

  await page.getByText("Building blocks and budget").click();
  await page.getByLabel("Trees per generation").fill("8");
  await page.getByLabel("Generations").fill("3");
  await page.getByLabel("Shapes to tune after").fill("1");
  await page.getByLabel("Trials per shape").fill("16");
  await page.getByRole("button", { name: "Find new rules" }).click();
  await expect(page.getByRole("heading", { name: "Best trade-offs found" })).toBeVisible({ timeout: 90_000 });
  await page.screenshot({ path: "test-results/search.png" });

  const first = page.getByRole("row", { name: /^Rule 1\b/ });
  await first.click();
  const tree = page.getByRole("tree", { name: "Strategy tree" });
  await expect(tree).toBeVisible();
  const items = await tree.getByRole("treeitem").count();
  expect(items).toBeGreaterThan(0);
  await page.screenshot({ path: "test-results/tree.png" });
});

test("after one consent the app fetches Bitcoin itself, adds coins on a click and keeps them", async ({ page }) => {
  const day = 86_400_000;
  const now = Date.now();
  const first = Date.UTC(2015, 3, 23);
  const candles: string[] = [];
  await page.route("https://data-api.binance.vision/api/v3/exchangeInfo?symbolStatus=TRADING", (r) => r.fulfill({ json: { symbols: [] } }));
  await page.route("https://api.exchange.coinbase.com/products", (r) =>
    r.fulfill({ json: ["BTC", "ETH", "SOL"].map((b) => ({ base_currency: b, quote_currency: "EUR", status: "online" })) }),
  );
  await page.route(/api\.exchange\.coinbase\.com\/products\/.*\/candles/, (r) => {
    const q = new URL(r.request().url()).searchParams;
    candles.push(r.request().url());
    const [start, end] = [Date.parse(q.get("start")!), Date.parse(q.get("end")!)];
    const rows = [];
    for (let t = Math.ceil(Math.max(start, first) / day) * day; t <= end && t <= now; t += day) rows.push([t / 1000, 0, 0, 0, 200 * Math.exp((t - first) / day / 1200)]);
    r.fulfill({ json: rows.reverse() });
  });
  await page.route(/data-api\.ecb\.europa\.eu/, (r) => r.fulfill({ body: "KEY,TIME_PERIOD,OBS_VALUE\nx,2014-06-11,-0.1\nx,2023-09-20,4\n" }));

  await page.goto("/");
  await expect(page.getByText("Loading the calculation engine")).toHaveCount(0, { timeout: 30_000 });
  expect(candles).toHaveLength(0);
  await page.getByRole("button", { name: "Allow and load Bitcoin" }).click();
  await expect(page.getByRole("heading", { name: "btc in EUR" })).toBeVisible();
  await expect(page.getByText(/^[0-9,]+ days from 2015-04-23/)).toBeVisible();
  await expect(page.getByLabel("btc", { exact: true })).toHaveValue("crypto");

  await page.getByLabel("Find a coin").fill("et");
  await page.getByRole("button", { name: "+ ETH" }).click();
  await expect(page.getByRole("heading", { name: "btc, eth in EUR" })).toBeVisible();
  await page.screenshot({ path: "test-results/crypto-data.png" });
  await go(page, "Strategy");
  await expect(page.getByText("CAGR after tax")).toBeVisible();
  await page.screenshot({ path: "test-results/crypto.png" });

  const fetched = candles.length;
  await page.reload();
  await expect(page.getByRole("heading", { name: "btc, eth in EUR" })).toBeVisible({ timeout: 30_000 });
  expect(candles.length).toBe(fetched);
});

test("a leveraged fund from a 1x index, checked against the real ETF", async ({ page }) => {
  const world = sampleCsv()
    .split("\n")
    .map((l) => l.split(",").filter((_, i) => i !== 2).join(","))
    .join("\n");
  // The real ETF from bar 2000: the 2x of the same days, trailing a little.
  const rows = world.split("\n").slice(1).map((l) => l.split(","));
  const etf = ["Date,Close"];
  let p = 30;
  for (let t = 2001; t < rows.length; t++) {
    p *= 1 + 2 * (Number(rows[t][1]) / Number(rows[t - 1][1]) - 1) - 0.0001;
    etf.push(`${rows[t][0]},${p.toFixed(4)}`);
  }
  await page.goto("/");
  await expect(page.getByText("Loading the calculation engine")).toHaveCount(0, { timeout: 30_000 });
  await page.getByLabel("Choose a price CSV").setInputFiles({ name: "world.csv", mimeType: "text/csv", buffer: Buffer.from(world) });
  await expect(page.getByRole("heading", { name: "world in EUR" })).toBeVisible();
  await page.getByLabel("Choose a price CSV").setInputFiles({ name: "etf.csv", mimeType: "text/csv", buffer: Buffer.from(etf.join("\n")) });
  await expect(page.getByRole("heading", { name: "world, etf in EUR" })).toBeVisible();

  await page.getByText("Leveraged from a 1x index").click();
  await page.getByLabel("Real ETF").selectOption("etf");
  await page.getByRole("button", { name: "Add leveraged fund" }).click();
  await expect(page.getByRole("heading", { name: "world, world_2x in EUR" })).toBeVisible();
  const card = page.getByLabel("Check of world_2x");
  await expect(card.getByRole("heading", { name: "world_2x: projection against etf" })).toBeVisible();
  await expect(card.getByText("Gap a year")).toBeVisible();
  await expect(card.getByText("Tracking error")).toBeVisible();
  await page.screenshot({ path: "test-results/leveraged.png" });
});

test("every rule runs through the test bench; a date window confines it and says so", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByText("Loading the calculation engine")).toHaveCount(0, { timeout: 30_000 });
  await page.getByRole("button", { name: "Try demo data" }).click();
  await go(page, "Strategy");
  await expect(page.getByText("CAGR after tax")).toBeVisible();
  const t0 = Date.now();
  const bench = page.getByRole("region", { name: "Test bench" });
  await expect(bench.getByRole("heading", { name: /^Held-out years \(from 20\d\d-/ })).toBeVisible({ timeout: 60_000 });
  console.log(`bench on demo data shown ${Date.now() - t0} ms after the evaluation`);
  for (const h of [/^The training years period by period/, /over many runs$/, /^Crises of world/, /^Sensitivity/]) await expect(bench.getByRole("heading", { name: h })).toBeVisible();
  await expect(bench.getByRole("cell", { name: /^Every start date, 10 years each$/ })).toBeVisible();
  await expect(bench.getByRole("cell", { name: /^Synthetic: Student-t/ })).toBeVisible();
  await expect(bench.getByRole("cell", { name: "one bar late" })).toBeVisible();
  expect(await bench.getByRole("row").count()).toBeGreaterThan(15);
  await expect(page.getByText(/periods outside not tested/)).toHaveCount(0);
  await expect(page.getByRole("region", { name: "From every start date" }).getByText("Worst start", { exact: true })).toBeVisible();
  await expect(page.getByLabel(/^Training years 20\d\d-/)).toBeVisible();
  await bench.screenshot({ path: "test-results/bench.png" });

  await page.getByText("Advanced: restrict to dates").click();
  await page.locator("#from").fill("2008-01-02");
  await expect(page.getByText(/^Restricted to 2008-01-02 – 2025-12-31; periods outside not tested/)).toBeVisible();
  await expect(bench.getByText(/^2008-01-02 to 2025-12-31, after tax/)).toBeVisible({ timeout: 60_000 });
  await page.getByRole("button", { name: "Use all data" }).first().click();
  await expect(page.getByText(/periods outside not tested/)).toHaveCount(0);
});

test("a saved strategy survives a reload and opens again", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByText("Loading the calculation engine")).toHaveCount(0, { timeout: 30_000 });
  await page.getByLabel("Choose a price CSV").setInputFiles({ name: "sample.csv", mimeType: "text/csv", buffer: Buffer.from(sampleCsv()) });
  await go(page, "Strategy");
  await page.getByLabel("Name to save the rule as").fill("Trend world");
  await page.getByRole("button", { name: "Save rule" }).click();
  await page.screenshot({ path: "test-results/library.png" });
  await page.reload();
  await expect(page.getByText("Loading the calculation engine")).toHaveCount(0, { timeout: 30_000 });
  await go(page, "Strategy");
  await expect(page.getByRole("button", { name: "Delete Trend world" })).toBeVisible();
});
