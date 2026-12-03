import { expect, test, type Page, type Route } from "@playwright/test";

const go = (page: Page, name: string) => page.getByRole("navigation", { name: "Sections" }).getByRole("button", { name, exact: true }).click();

/** Stands in for bridge.py and an agent that waits for each answer: hands the tab the next queued call once the previous one is answered. */
function fakeBridge(page: Page, origin: string) {
  const queue: { tool: string; args: unknown; why?: string }[] = [];
  const replies: Record<number, { result?: string; error?: string }> = {};
  const seen = { tools: [] as { name: string }[], token: "", bye: false };
  let id = 0;
  const json = (r: Route, body: unknown) => r.fulfill({ json: body, headers: { "Access-Control-Allow-Origin": origin } });
  page.route("http://127.0.0.1:8777/**", async (r) => {
    const url = new URL(r.request().url());
    seen.token = url.searchParams.get("token") ?? "";
    if (url.pathname === "/ping") return json(r, { ok: true });
    if (url.pathname === "/tab/tools") {
      seen.tools = r.request().postDataJSON();
      return json(r, { ok: true });
    }
    if (url.pathname === "/tab/next") {
      const c = Object.keys(replies).length === id ? queue.shift() : undefined;
      if (!c) {
        await new Promise((ok) => setTimeout(ok, 300));
        return json(r, { idle: true }).catch(() => {});
      }
      return json(r, { id: ++id, ...c });
    }
    if (url.pathname.startsWith("/tab/reply/")) {
      replies[Number(url.pathname.split("/").at(-1))] = r.request().postDataJSON();
      return json(r, { ok: true });
    }
    if (url.pathname === "/tab/bye") {
      seen.bye = true;
      return json(r, { ok: true });
    }
    return json(r, { error: "unknown path" });
  });
  return { queue, replies, seen };
}

test("an agent connects, drives the page through the bridge, and the user follows, stops and undoes", async ({ page, baseURL }) => {
  const origin = new URL(baseURL!).origin;
  const bridge = fakeBridge(page, origin);
  await page.goto("/");
  await expect(page.getByText("Loading the calculation engine")).toHaveCount(0, { timeout: 30_000 });
  await page.getByRole("button", { name: "Try demo data" }).click();
  await expect(page.getByRole("heading", { name: "Demo data (synthetic)" })).toBeVisible();

  await go(page, "Agent");
  await expect(page.getByRole("button", { name: /Agent: not connected/ })).toBeVisible();
  await page.getByRole("button", { name: "Connect Agent" }).click();
  await expect(page.getByRole("button", { name: /^Agent connected/ })).toBeVisible();
  expect(bridge.seen.token).toMatch(/^[0-9a-f]{32}$/);
  await expect(page.getByText("Paste this into your agent")).toHaveCount(0);
  expect(bridge.seen.tools.map((t) => t.name)).toEqual(expect.arrayContaining(["get_state", "note", "annotate", "show_view"]));

  bridge.queue.push(
    { tool: "set_run", args: { advanced: { start: "2005-01-03" }, cost_bps: 20 }, why: "a window with two crashes" },
    { tool: "backtest", args: {} },
    { tool: "show_view", args: { view: "strategy", tab: "evaluation" }, why: "show you the result" },
    { tool: "annotate", args: { date: "2008-10-01", label: "Agent: out of stocks before the 2008 low" } },
    { tool: "note", args: { text: "The trend rule keeps most of the return with a smaller drawdown. Check it on another window?", choices: ["Yes, check it", "No"] } },
  );
  await expect(page.getByText("Your agent opened this view:")).toBeVisible();
  await expect(page.getByText("CAGR after tax")).toBeVisible();
  await expect(page.getByRole("img", { name: /Agent markers: 2008-10-0\d Agent: out of stocks/ })).toBeVisible();
  const feed = page.getByRole("list", { name: "Agent calls, newest first" });
  await expect(feed.getByText("show_view")).toBeVisible();
  await expect(feed.getByText("show you the result")).toBeVisible();
  await page.screenshot({ path: "test-results/agent-following.png" });

  await page.getByRole("button", { name: "Yes, check it" }).click();
  await expect.poll(() => bridge.replies[5]).toEqual({ result: "The user chose: Yes, check it" });
  expect(bridge.replies[2].result).toMatch(/^CAGR after the tax paid on the way/);

  await page.getByLabel("Follow the agent's view").uncheck();
  bridge.queue.push({ tool: "show_view", args: { view: "log" } });
  await expect.poll(() => bridge.replies[6]?.result).toMatch(/not following/);
  await expect(page.getByText("Your agent wants to show you Log")).toBeVisible();
  await expect(page.getByRole("main")).not.toHaveAccessibleName("Log");

  await page.getByRole("button", { name: "Stop agent" }).first().click();
  await expect(page.getByRole("button", { name: /Agent: not connected/ })).toBeVisible();
  expect(bridge.seen.bye).toBe(true);

  await page.getByRole("button", { name: "Undo its changes" }).click();
  await go(page, "Strategy");
  await expect(page.getByText(/at the start, 2000-01-03/)).toBeVisible();
  await page.screenshot({ path: "test-results/agent-undone.png" });
  await go(page, "Log");
  await expect(page.getByText("Undid the agent's changes")).toBeVisible();
});

test("the Agent panel shows the instruction to paste while it waits for the bridge", async ({ page, baseURL }) => {
  await page.route("http://127.0.0.1:8777/**", (r) => r.abort());
  await page.goto("/");
  await go(page, "Agent");
  await page.getByRole("button", { name: "Connect Agent" }).click();
  await expect(page.getByText("Waiting for your agent to start the bridge")).toBeVisible();
  const text = await page.locator(".instruction").innerText();
  expect(text).toContain(`${new URL(baseURL!).origin}/bridge.py`);
  expect(text).toMatch(/--token [0-9a-f]{32} --origin/);
  await page.screenshot({ path: "test-results/agent-connect.png" });
  const py = await page.request.get("/bridge.py");
  expect(await py.text()).toContain("ThreadingHTTPServer");
});

test("an agent's optimise returns a job id, see_page reads the stage, get_depot waits for the switch", async ({ page, baseURL }) => {
  const bridge = fakeBridge(page, new URL(baseURL!).origin);
  let n = 0;
  const ask = async (tool: string, args: unknown = {}) => {
    const id = ++n;
    bridge.queue.push({ tool, args });
    await expect.poll(() => bridge.replies[id], { timeout: 60_000 }).toBeDefined();
    return bridge.replies[id];
  };
  await page.goto("/");
  await expect(page.getByText("Loading the calculation engine")).toHaveCount(0, { timeout: 30_000 });
  await page.getByRole("button", { name: "Try demo data" }).click();
  await go(page, "Agent");
  await page.getByRole("button", { name: "Connect Agent" }).click();
  await expect(page.getByRole("button", { name: /^Agent connected/ })).toBeVisible();

  const started = await ask("optimise", { population: 4, generations: 2, shapes: 1, stage2_budget: 8 });
  const job = Number(started.result?.match(/^Started job (\d+)/)?.[1]);
  expect(job).toBeGreaterThan(0);
  await expect.poll(async () => (await ask("job_status", { id: job })).result, { timeout: 90_000 }).toMatch(/: done/);
  expect((await ask("job_result", { id: job })).result).toMatch(/trees evaluated/);

  await ask("show_view", { view: "strategy", tab: "evaluation" });
  const seen = (await ask("see_page")).result ?? "";
  expect(seen).toMatch(/^View: Agent \(showing the agent's strategy\), evaluation/);
  expect(seen).toMatch(/^- CAGR after tax · -?\d+\.\d% · .*B&H -?\d+\.\d%$/m);
  expect(seen).toMatch(/^### Held-out years/m);

  expect((await ask("get_depot")).error).toMatch(/not let you read the depot/);
  await page.getByLabel("Let the agent read my depot").check();
  expect((await ask("get_depot")).error).toMatch(/No depot imported/);
});
