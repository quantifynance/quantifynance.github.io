import { beforeAll, beforeEach, describe, expect, it } from "vitest";
import { call, setDataBackend, setEngine, store, type Engine } from "../src/app";
import type { Files } from "../src/storage";
import init, { leverage } from "../src/wasm/quantifynance_wasm.js";

const DAY = 86_400_000;
const today = Date.UTC(new Date().getUTCFullYear(), new Date().getUTCMonth(), new Date().getUTCDate());

function memoryFiles(): Files & { data: Map<string, string> } {
  const data = new Map<string, string>();
  return {
    data,
    kind: "browser",
    name: "this browser",
    read: async (f) => data.get(f) ?? null,
    write: async (f, t) => void data.set(f, t),
    list: async () => [...data.keys()],
  };
}

/** Coinbase lists BTC-EUR and ETH-EUR with 10 days of candles; ECB answers the deposit rate. */
function fakeNet() {
  const urls: string[] = [];
  const json = (v: unknown) => new Response(JSON.stringify(v));
  const f = async (url: string) => {
    urls.push(url);
    if (url.includes("exchangeInfo")) return json({ symbols: [] });
    if (url.endsWith("/products"))
      return json(["BTC", "ETH"].map((b) => ({ base_currency: b, quote_currency: "EUR", status: "online" })));
    if (url.includes("/candles")) {
      const q = new URL(url).searchParams;
      const [start, end] = [Date.parse(q.get("start")!), Date.parse(q.get("end")!)];
      const rows = [];
      for (let t = today - 10 * DAY; t <= today; t += DAY) if (t >= start && t <= end) rows.push([t / 1000, 0, 0, 0, 100 + (t - today) / DAY]);
      return json(rows.reverse());
    }
    if (url.includes("DFR")) return new Response("KEY,TIME_PERIOD,OBS_VALUE\nx,2019-09-18,2\n");
    if (url.includes("EXR")) return new Response("KEY,TIME_PERIOD,OBS_VALUE\nx,2019-09-18,1.1\n");
    if (url.includes("effr")) return json({ refRates: [{ effectiveDate: "2019-09-18", percentRate: 2 }] });
    throw new Error(`unexpected ${url}`);
  };
  return { f, urls };
}

const loaded: { csv: string; signals?: Record<string, string> }[] = [];
const engine: Engine = {
  check: async () => {},
  leverage: async (input) => JSON.parse(leverage(JSON.stringify(input))),
  loadSeries: async (csv, signals) => {
    loaded.push({ csv, signals });
    const lines = csv.trim().split("\n");
    return { assets: lines[0].split(",").slice(1, -1), bars: lines.length - 1, first: lines[1].slice(0, 10), last: lines.at(-1)!.slice(0, 10), cash_rate: true };
  },
  backtest: async () => ({ dates: [], equity: [], liquidation_value: 1, total_tax: 0, n_trades: 0, n_rebalances: 0, metrics: { cagr: 0, sharpe: 0, sortino: 0, max_drawdown: 0, calmar: 0, irr: null } }),
  evaluate: async () => {
    const side = { equity: [], drawdown: [], exposure: [], liquidation_value: 1, total_tax: 0, n_trades: 0, n_rebalances: 0, metrics: { cagr: 0, sharpe: 0, sortino: 0, max_drawdown: 0, calmar: 0, irr: null }, volatility: null, time_in_market: null, best_12m: null, worst_12m: null, years: [], rolling: [], trades: [], trades_total: 0 };
    return { bars: 0, dates: [], strategy: side, benchmark: side, fan: null };
  },
  optimise: async () => {
    throw new Error("unused");
  },
  gpLocate: async () => null,
  gpSweep: async () => null,
  gpTraining: async () => {
    throw new Error("unused");
  },
  holdout: async () => {
    throw new Error("unused");
  },
  bench: async () => {
    throw new Error("unused");
  },
  cpcvSplit: async () => {
    throw new Error("unused");
  },
  cpcvPaths: async () => {
    throw new Error("unused");
  },
  depot: async () => {
    throw new Error("unused");
  },
};

describe("automatic data", () => {
  let files: ReturnType<typeof memoryFiles>;
  let net: ReturnType<typeof fakeNet>;
  beforeEach(() => {
    store.setState(store.getInitialState(), true);
    setEngine(engine);
    files = memoryFiles();
    net = fakeNet();
    setDataBackend(net.f, files);
  });

  it("fetches nothing before consent, then Bitcoin, kept as a file", async () => {
    expect(await call("add_asset", { coin: "ETH" })).toBe(false);
    expect(net.urls).toHaveLength(0);
    expect(await call("accept_data_terms", {})).toBe(true);
    const s = store.getState();
    expect(s.series?.info.assets).toEqual(["btc"]);
    expect(s.series?.info.bars).toBe(10);
    expect(s.run.tax.assets.btc).toBe("crypto");
    expect(files.data.get("coinbase_BTC-EUR_1d.csv")?.split("\n")).toHaveLength(12);
    expect(s.data.coins).toEqual(["BTC", "ETH"]);
  });

  it("reads stored days back instead of fetching them again", async () => {
    await call("accept_data_terms", {});
    setDataBackend(net.f, files);
    net.urls.length = 0;
    await call("set_currency", { currency: "EUR" });
    expect(net.urls.filter((u) => u.includes("candles"))).toHaveLength(0);
  });

  it("a backtest fetches a coin the strategy needs, and explains what it cannot fetch", async () => {
    await call("accept_data_terms", {});
    await call("set_strategy", { strategy: { root: { kind: "weights", mix: [["eth", 0.5], ["btc", 0.5]] }, rebalance: {} } });
    expect(await call("backtest", {})).toBe(true);
    expect(store.getState().series?.info.assets).toEqual(["btc", "eth"]);
    await call("set_strategy", { strategy: { root: { kind: "weights", mix: [["world", 1]] }, rebalance: {} } });
    expect(await call("backtest", {})).toBe(false);
    expect(store.getState().log.at(-1)?.message).toMatch(/"world" cannot be fetched automatically.*load_series/);
  });

  it("a CSV the user brings joins the fetched coins", async () => {
    await call("accept_data_terms", {});
    const d = (k: number) => new Date(today - k * DAY).toISOString().slice(0, 10);
    await call("load_series", { csv: `date,world\n${d(3)},50\n${d(2)},51\n`, name: "world.csv" });
    expect(store.getState().series?.info.assets).toEqual(["btc", "world"]);
    expect(files.data.has("user_world.csv")).toBe(true);
  });
});

const weekdays = (from: string, n: number) => {
  const out: string[] = [];
  for (let t = Date.parse(`${from}T00:00:00Z`); out.length < n; t += DAY) if (new Date(t).getUTCDay() % 6) out.push(new Date(t).toISOString().slice(0, 10));
  return out;
};
const column = (csv: string, name: string) => {
  const [head, ...rows] = csv.trim().split("\n");
  const i = head.split(",").indexOf(name);
  return rows.map((r) => r.split(",")).filter((c) => c[i] !== "").map((c) => [c[0], Number(c[i])] as const);
};

describe("leveraged from a 1x index", () => {
  let files: ReturnType<typeof memoryFiles>;
  beforeAll(async () => {
    // The real core, from the file `npm run wasm` built (node:fs: the tsconfig has no Node types).
    const fsModule = "node:fs";
    const fs: { readFileSync(p: URL): Uint8Array } = await import(/* @vite-ignore */ fsModule);
    await init({ module_or_path: fs.readFileSync(new URL("../src/wasm/quantifynance_wasm_bg.wasm", import.meta.url)) });
  });
  beforeEach(async () => {
    store.setState(store.getInitialState(), true);
    setEngine(engine);
    files = memoryFiles();
    setDataBackend(fakeNet().f, files);
    await call("accept_data_terms", {});
    await call("remove_asset", { name: "btc" });
    loaded.length = 0;
  });
  const days = weekdays("2020-01-06", 300);
  const flat = (d: string[], p = 100) => `date,world\n${d.map((x) => `${x},${p}`).join("\n")}\n`;

  it("projects the fund from the index, financed at the cash rate, and reads signals from the index", async () => {
    await call("load_series", { csv: flat(days), name: "world.csv" });
    expect(await call("add_leveraged", { index: "world", factor: 2, currency: "EUR", ter: 0.006, name: "world_2x" })).toBe(true);
    const last = loaded.at(-1)!;
    expect(last.signals).toEqual({ world_2x: "world" });
    const x = column(last.csv, "world_2x");
    expect(x[0]).toEqual([days[0], 100]);
    // A flat index: the fund loses the financing (2%, ECB) and TER on every calendar day.
    const years = (Date.parse(days.at(-1)!) - Date.parse(days[0])) / (365.25 * DAY);
    expect(x.at(-1)![1] / (100 * Math.exp(-0.026 * years))).toBeCloseTo(1, 3);
    expect(store.getState().data.assets.map((a) => a.name)).toEqual(["world", "world_2x"]);
  });

  it("credits every reference series the fund needs: a USD lever in an EUR depot", async () => {
    await call("load_series", { csv: flat(days), name: "world.csv" });
    expect(await call("add_leveraged", { index: "world", factor: 2, currency: "USD", ter: 0, name: "world_2x" })).toBe(true);
    const f = store.getState().series!.fetched!;
    expect(f.sources.map((s) => s.name).sort()).toEqual(["European Central Bank", "Federal Reserve Bank of New York"]);
    expect(f.attribution).toMatch(/EUR\/USD: ECB reference rate/);
    expect(f.attribution).toMatch(/New York Fed/);
  });

  it("recomputes when the index tops up, and after a reload", async () => {
    await call("load_series", { csv: flat(days.slice(0, 200)), name: "world.csv" });
    await call("add_leveraged", { index: "world", factor: 2, currency: "EUR", ter: 0, name: "world_2x" });
    expect(column(loaded.at(-1)!.csv, "world_2x").at(-1)![0]).toBe(days[199]);
    await call("load_series", { csv: flat(days), name: "world.csv" });
    expect(column(loaded.at(-1)!.csv, "world_2x").at(-1)![0]).toBe(days[299]);
    setDataBackend(fakeNet().f, files);
    await call("set_currency", { currency: "EUR" });
    expect(column(loaded.at(-1)!.csv, "world_2x")).toHaveLength(300);
  });

  it("fits the gap on the real ETF, splices onto it and keeps the check", async () => {
    await call("load_series", { csv: flat(days), name: "world.csv" });
    const real = days.slice(100).map((d, i) => `${d},${(20 * Math.exp((-0.03 * i * 7) / 5 / 365.25)).toFixed(6)}`);
    await call("load_series", { csv: `date,etf\n${real.join("\n")}\n`, name: "etf.csv" });
    expect(await call("add_leveraged", { index: "world", real: "etf", factor: 2, currency: "EUR", ter: 0.006, name: "world_2x" })).toBe(true);
    const x = column(loaded.at(-1)!.csv, "world_2x");
    expect(x.at(-1)![1]).toBeCloseTo(Number(real.at(-1)!.split(",")[1]), 6);
    const check = store.getState().leverage.world_2x;
    expect(check.fit!.gap).toBeGreaterThan(0);
    expect(check.real_prices.filter((v) => v !== null).length).toBeGreaterThan(100);
    expect(store.getState().data.assets.map((a) => a.name)).toEqual(["world", "world_2x"]);
  });

  it("rejects a factor outside 1.5 to 3 and a monthly index", async () => {
    await call("load_series", { csv: flat(days), name: "world.csv" });
    expect(await call("add_leveraged", { index: "world", factor: 4, currency: "EUR", ter: 0, name: "w4" })).toBe(false);
    expect(store.getState().errors.add_leveraged).toMatch(/3/);
    const months = Array.from({ length: 36 }, (_, i) => `${2020 + Math.floor(i / 12)}-${String((i % 12) + 1).padStart(2, "0")}-01`);
    await call("load_series", { csv: `date,msci\n${months.map((d, i) => `${d},${100 + i}`).join("\n")}\n`, name: "msci.csv" });
    expect(await call("add_leveraged", { index: "msci", factor: 2, currency: "EUR", ter: 0, name: "m2" })).toBe(false);
    expect(store.getState().errors.add_leveraged).toMatch(/daily/);
    expect(store.getState().data.assets.map((a) => a.name)).not.toContain("m2");
  });
});
