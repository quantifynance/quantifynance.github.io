import { expect, test, type Page } from "@playwright/test";

const go = (page: Page, name: string) => page.getByRole("navigation", { name: "Sections" }).getByRole("button", { name, exact: true }).click();

async function demo(page: Page) {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto("/");
  await expect(page.getByText("Loading the calculation engine")).toHaveCount(0, { timeout: 30_000 });
  await page.getByRole("button", { name: "Try demo data" }).click();
  return errors;
}

test("the user puts app figures and a note on the canvas, edits, reorders and exports it", async ({ page }) => {
  const errors = await demo(page);
  await go(page, "Strategy");
  await expect(page.getByText("CAGR after tax").first()).toBeVisible({ timeout: 30_000 });
  await go(page, "Canvas");
  await expect(page.getByText(/Empty\. Connect your agent/)).toBeVisible();
  await page.getByLabel("Figure from the app").selectOption("evaluation.kpis");
  await page.getByRole("button", { name: "Add figure" }).click();
  await page.getByLabel("Figure from the app").selectOption("evaluation.value");
  await page.getByRole("button", { name: "Add figure" }).click();
  const stage = page.getByRole("main", { name: "Canvas" });
  await expect(stage.getByText("Growth a year after tax")).toBeVisible();
  await expect(stage.getByRole("img", { name: /^Value after German tax/ })).toBeVisible();
  await page.getByRole("button", { name: "Text", exact: true }).click();
  await stage.getByRole("button", { name: "Edit text1" }).click();
  await stage.getByLabel("Text of text1").fill("## My check\nThe rule fell **less** than holding.");
  await stage.getByRole("button", { name: "Save" }).click();
  await expect(stage.getByRole("heading", { name: "My check" })).toBeVisible();
  await stage.getByRole("button", { name: "Move text1 up" }).click();
  await stage.getByRole("button", { name: "Move text1 up" }).click();
  await expect(stage.locator("section.cv-block").first()).toHaveAttribute("aria-label", "Block text1");
  const download = page.waitForEvent("download");
  await page.getByRole("button", { name: "Export HTML" }).click();
  const html = await (await download).createReadStream().then(async (s) => {
    let t = "";
    for await (const c of s) t += c;
    return t;
  });
  expect(html).toContain("My check");
  expect(html).toContain("<svg");
  expect(html).not.toContain("<script");
  // The boards survive a reload.
  await page.reload();
  await expect(page.getByText("Loading the calculation engine")).toHaveCount(0, { timeout: 30_000 });
  await go(page, "Canvas");
  await expect(page.getByRole("main", { name: "Canvas" }).getByRole("heading", { name: "My check" })).toBeVisible();
  expect(errors).toEqual([]);
});

test("a board with figures an agent defined itself renders: bands, bars, rules, heatmap, table, image", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto("/");
  await expect(page.getByText("Loading the calculation engine")).toHaveCount(0, { timeout: 30_000 });
  await go(page, "Canvas");
  const days = Array.from({ length: 40 }, (_, i) => new Date(Date.UTC(2024, 0, 1 + i * 7)).toISOString().slice(0, 10));
  const svg = Buffer.from('<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="teal"/><script>alert(1)</script></svg>').toString("base64");
  const board = {
    version: 1,
    title: "Agent report",
    blocks: [
      { kind: "text", id: "intro", text: "# Findings\nA *custom* figure set." },
      { kind: "metrics", items: [{ label: "Return", value: "6.1%", tone: "good" }, { label: "Drawdown", value: "-31%", tone: "bad" }] },
      {
        kind: "figure",
        id: "fan",
        width: "half",
        figure: {
          type: "chart",
          title: "Fan",
          y: { format: "money" },
          layers: [
            { mark: "band", name: "P10–P90", data: days.map((d, i) => [d, 90 + i, 110 + 2 * i]) },
            { mark: "line", name: "Median", data: days.map((d, i) => [d, 100 + 1.5 * i]) },
            { mark: "rule", y: 120, label: "goal" },
          ],
        },
      },
      { kind: "figure", id: "bars", width: "half", figure: { type: "chart", title: "Years", y: { format: "percent" }, layers: [{ mark: "bar", name: "A", data: [["2022", -0.1], ["2023", 0.2]] }, { mark: "bar", name: "B", data: [["2022", -0.3], ["2023", 0.25]] }] } },
      { kind: "figure", id: "heat", figure: { type: "heatmap", title: "Grid", x: ["100", "200"], y: ["0%", "2%"], values: [[0.05, 0.06], [0.04, null]], format: "percent" } },
      { kind: "table", id: "t", columns: ["Year", "Rule"], rows: [["2022", -0.1]] },
      { kind: "figure", id: "own", width: "third", figure: { type: "image", title: "Own", src: `data:image/svg+xml;base64,${svg}`, alt: "a teal box" } },
    ],
  };
  await page.getByLabel("Import a board").setInputFiles({ name: "board.json", mimeType: "application/json", buffer: Buffer.from(JSON.stringify(board)) });
  const stage = page.getByRole("main", { name: "Canvas" });
  await expect(stage.getByRole("heading", { name: "Agent report" })).toBeVisible();
  await expect(stage.getByRole("heading", { name: "Findings" })).toBeVisible();
  for (const n of ["Fan", "Years", "Grid"]) await expect(stage.getByRole("img", { name: n })).toBeVisible();
  await expect(stage.getByRole("img", { name: "a teal box" })).toBeVisible();
  await expect(stage.getByRole("cell", { name: "2022" })).toBeVisible();
  await stage.getByRole("img", { name: "Fan" }).hover();
  await expect(stage.locator(".cv-tip")).toBeVisible();
  await page.screenshot({ path: "test-results/canvas-agent.png", fullPage: true });
  expect(errors).toEqual([]);
});
