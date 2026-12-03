import { beforeEach, describe, expect, it } from "vitest";
import { run } from "../src/agent";
import { call, guessAsset, setDataBackend, setEngine, store, type DepotReport, type Engine } from "../src/app";
import { DEFAULT_PLAN, planSpec, planStore, setPlanEngine, type PlanEngine, type PlanRow } from "../src/plan";

const info = { assets: ["world", "bonds"], bars: 3, first: "2020-01-01", last: "2024-12-31", cash_rate: false };
const data = { loadSeries: async () => info, check: async () => {}, evaluate: async () => Promise.reject(new Error("not in this test")) } as unknown as Engine;

const row = (path: number, lasted: boolean, liq = 1): PlanRow => ({
  path,
  plan: "p",
  liquidation_value: liq,
  paid_in: 0,
  tax_paid: 0,
  n_trades: 0,
  n_rebalances: 0,
  max_drawdown: 0,
  curve: null,
  home_value: 0,
  years_to: [],
  phases: [],
  income: { years_to_switch: 0, switch_value: 1, switch_tax: 0, shortfall: lasted ? 0 : 1, years_to_shortfall: null, real_end_value: 1, lasted },
});

type Call = { spec: Record<string, unknown>; plans: [string, Record<string, unknown>][] };
type Phase = { withdraw?: number | null; start?: { capital?: number } | null };

/**
 * Path k pays every withdrawal up to 1000 + 1000 k; a row's liquidation value
 * is its futures' seed. The search's goal is the second phase's start capital
 * in thousands, not reached above 500 000, and 10 lower on fresh futures.
 */
function fakePlans(n: number) {
  const calls: Call[] = [];
  const told: (number | null)[][] = [];
  const candidates = [[100_000], [300_000], [450_000], [700_000]];
  let asked = 0;
  const withdraw = (plan: Record<string, unknown>) => (plan.phases as Phase[]).find((p) => typeof p.withdraw === "number")?.withdraw ?? 0;
  const e: PlanEngine = {
    planFutures: async () => ({ start_value: 120_000, years: 30, n_paths: n, sample: "", first: "2025-01-01", last: "2055-01-01", cash_rate: 0, window_starts: null, curve_dates: [] }),
    runPlans: async (spec, plans) => {
      calls.push({ spec: spec as Record<string, unknown>, plans: plans as [string, Record<string, unknown>][] });
      const m = withdraw(plans[0][1] as Record<string, unknown>);
      return Array.from({ length: n }, (_, k) => row(k, m <= 1000 + 1000 * k, (spec as { seed: number }).seed));
    },
    planSummary: async () => ({
      summary: [{ plan: "plan", wealth_p5: 1, wealth_p50: 2, wealth_p95: 3, real_wealth_p5: 1, real_wealth_p50: 1, real_wealth_p95: 2, cagr_p50: 0, max_dd_p50: 0, tax_paid_p50: 0, p_lasts: 1, curve: null, phases: [] }],
      survival: [],
    }),
    searchStart: async () => {
      asked = 0;
      told.length = 0;
    },
    searchAsk: async () => (asked < candidates.length ? candidates.slice(asked, (asked += 2)) : []),
    searchTell: async (v) => void told.push(v),
    searchBest: async () => {
      const all = told.flat();
      const k = all.reduce<number>((b, v, i) => ((v ?? -Infinity) > (all[b] ?? -Infinity) ? i : b), 0);
      return { values: candidates[k], value: all[k], told: all.length };
    },
    applyOpen: async (target, _open, values) => {
      const t = structuredClone(target) as { phases: Phase[] };
      t.phases[1].start = { capital: values[0] };
      return t;
    },
    goalValue: async (_goal, rows, plan) => {
      const c = ((plan as { phases: Phase[] }).phases[1].start?.capital ?? 0) / 1000;
      return c > 500 ? null : c - 10 * (rows[0].liquidation_value ?? 0);
    },
  };
  return { e, calls, told };
}

describe("plan tools", () => {
  beforeEach(async () => {
    store.setState(store.getInitialState(), true);
    planStore.setState({ form: DEFAULT_PLAN, result: null, withdrawal: null, search: null, busy: null });
    setEngine(data);
    setDataBackend(async () => {
      throw new Error("no network in this test");
    }, null);
    await call("load_series", { csv: "date,world,bonds\n2020-01-01,1,1\n", name: "x" }, "ui");
  });

  it("runs the form as the core's phase plan: profile, phases, the Notgroschen", async () => {
    const { e, calls } = fakePlans(4);
    setPlanEngine(e);
    await call(
      "set_plan",
      {
        born: "1964-06",
        reserve: 5000,
        pension: { net_monthly: 1100, points: 0, points_per_year: 0, start: "2031-07", regular_start: null, growth: 0.025 },
        phases: [
          { name: "now", start: null, holding: { mix: { world: 0.7, bonds: 0.3 } }, shift: "now", withdraw: 2500, savings: null },
          { name: "later", start: { date: "2034-01" }, holding: { mix: { bonds: 1 } }, shift: { gradual: { months: 12 } }, withdraw: 2500, savings: null },
        ],
      },
      "agent",
    );
    expect(await call("run_plan", {}, "agent")).toBe(true);
    const { spec, plans } = calls[0];
    expect(spec.assets).toEqual(["world", "bonds"]);
    expect(plans[0][1]).toMatchObject({
      reserve: 5000,
      profile: { born: "1964-06", pension: { net_monthly: 1100, start: "2031-07", growth: 0.025 } },
      phases: [
        { name: "now", holding: { mix: { world: 0.7, bonds: 0.3 } }, shift: "now", withdraw: 2500 },
        { name: "later", start: { date: "2034-01" }, holding: { mix: { bonds: 1 } }, shift: { gradual: { months: 12 } } },
      ],
    });
    expect((plans[0][1].phases as object[])[0]).not.toHaveProperty("start");
    // 60 at the end of 2024: every five years to the horizon (30 years)
    expect(planStore.getState().result?.ages).toEqual([65, 70, 75, 80, 85, 90]);
    await call("set_plan", { phases: [{ name: "x", start: null, holding: { mix: { world: 0.8, bonds: 0.3 } }, shift: "now", withdraw: null, savings: null }] }, "agent");
    expect(await call("run_plan", {}, "agent")).toBe(false);
    expect(store.getState().errors.run_plan).toMatch(/110%/);
  });

  it("your own returns and a crash at a bad moment go to the futures", async () => {
    const { e, calls } = fakePlans(2);
    setPlanEngine(e);
    const scenario = { mu: { world: 0.03 }, sigma: { world: 0.2 } };
    await call("set_plan", { scenario, crisis: { peak: "2008-05-19", at: "2040-01" } }, "agent");
    expect(await call("run_plan", {}, "agent")).toBe(true);
    expect(calls[0].spec).toMatchObject({ scenario, crisis: { peak: "2008-05-19", at: "2040-01" } });
    expect(await call("set_plan", { scenario: { mu: { world: 0.03 }, sigma: { world: 0 } } }, "agent")).toBe(false);
  });

  it("a phase holds a saved strategy from the library", async () => {
    const { e, calls } = fakePlans(2);
    setPlanEngine(e);
    await call("set_strategy", { strategy: { root: { kind: "weights", mix: [["bonds", 1]] }, rebalance: { band: 0.05 } } }, "ui");
    await call("save_strategy", { name: "Calm" }, "ui");
    await call("set_plan", { phases: [{ name: "a", start: null, holding: { strategy: "Calm" }, shift: "now", withdraw: null, savings: null }] }, "agent");
    expect(await call("run_plan", {}, "agent")).toBe(true);
    expect(calls[0].spec.assets).toEqual(["bonds"]);
    expect((calls[0].plans[0][1].phases as { holding: unknown }[])[0].holding).toEqual({ rule: { tree: { root: { kind: "weights", mix: [["bonds", 1]] }, rebalance: { band: 0.05 } } } });
    await call("set_plan", { phases: [{ name: "a", start: null, holding: { strategy: "Gone" }, shift: "now", withdraw: null, savings: null }] }, "agent");
    expect(await call("run_plan", {}, "agent")).toBe(false);
    expect(store.getState().errors.run_plan).toMatch(/Gone/);
    await call("delete_strategy", { name: "Calm" }, "ui");
  });

  it("finds the highest withdrawal a share of the futures pays and applies it to the withdrawing phase", async () => {
    setPlanEngine(fakePlans(4).e);
    await call("plan_withdrawal", { confidence: 0.75, apply: true }, "agent");
    // Three of four paths (k = 1, 2, 3) pay up to 2000 a month; rounded down to 10.
    const m = planStore.getState().withdrawal?.monthly_net ?? 0;
    expect(m).toBeGreaterThanOrEqual(1990);
    expect(m).toBeLessThanOrEqual(2000);
    expect(planStore.getState().form.phases[1].withdraw).toBe(m);
    await call("set_plan", { phases: [{ name: "x", start: null, holding: { mix: {} }, shift: "now", withdraw: null, savings: null }] }, "agent");
    expect(await call("plan_withdrawal", {}, "agent")).toBe(false);
  });

  it("search_plan searches the open numbers on one set of futures and reports on fresh ones", async () => {
    const { e, calls, told } = fakePlans(2);
    setPlanEngine(e);
    await call("set_plan", { goal: { wealth: { years: 30, quantile: 0.5 } }, open: [{ path: "/phases/1/start/capital", lo: 0, hi: 1e6 }] }, "agent");
    expect(await call("search_plan", { budget: 4 }, "agent")).toBe(true);
    expect(told).toEqual([
      [100, 300],
      [450, null],
    ]);
    const seeds = calls.map((c) => c.spec.seed);
    expect(seeds.slice(0, 4)).toEqual([0, 0, 0, 0]);
    expect(seeds.at(-1)).toBe(1);
    expect(planStore.getState().search).toMatchObject({ values: [450_000], value_search: 450, value_fresh: 440 });
    expect(planStore.getState().form.phases[1].start).toEqual({ capital: 600_000 });
    await call("search_plan", { budget: 4, apply: true }, "agent");
    expect(planStore.getState().form.phases[1].start).toEqual({ capital: 450_000 });
  });

  it("search_plan refuses what it cannot judge: a horizon short of the goal's age, rolling windows", async () => {
    const { e, calls } = fakePlans(2);
    setPlanEngine(e);
    const open = [{ path: "/phases/1/start/capital", lo: 0, hi: 1e6 }];
    // born 1985-01, 39.9 at the end of 2024: to 90 needs 51 years
    await call("set_plan", { goal: { monthly_income: { net: 2000, confidence: 0.9, to_age: 90 } }, open }, "agent");
    expect(await call("search_plan", {}, "agent")).toBe(false);
    expect(store.getState().errors.search_plan).toMatch(/horizon.*5[01] years/);
    await call("set_plan", { goal: { wealth: { years: 30, quantile: 0.5 } }, scenario: "rolling" }, "agent");
    expect(await call("search_plan", {}, "agent")).toBe(false);
    expect(store.getState().errors.search_plan).toMatch(/rolling/);
    expect(calls).toEqual([]);
  });

  it("search_plan needs a goal and an open number", async () => {
    setPlanEngine(fakePlans(2).e);
    expect(await call("search_plan", {}, "agent")).toBe(false);
    expect(store.getState().errors.search_plan).toMatch(/goal/);
    await call("set_plan", { goal: { wealth: { years: 30, quantile: 0.5 } } }, "agent");
    expect(await call("search_plan", {}, "agent")).toBe(false);
    expect(store.getState().errors.search_plan).toMatch(/open/);
  });

  it("job_cancel stops a plan search", async () => {
    const { e } = fakePlans(2);
    e.runPlans = (_s, _p, _o, _n, signal) => new Promise((_ok, fail) => signal?.addEventListener("abort", () => fail(new Error("stopped"))));
    setPlanEngine(e);
    await call("set_plan", { goal: { wealth: { years: 30, quantile: 0.5 } }, open: [{ path: "/phases/1/start/capital", lo: 0, hi: 1e6 }] }, "agent");
    const started = await run("search_plan", {});
    const id = Number(("result" in started ? started.result : "").match(/job (\d+)/)?.[1]);
    expect(await run("job_cancel", { id })).toEqual({ result: `Stopping job ${id}` });
    await expect.poll(async () => Object.values(await run("job_status", { id }))[0]).toMatch(/stopped/);
    expect(planStore.getState().busy).toBeNull();
  });
});

describe("guessAsset", () => {
  const assets = ["bund_10y_tr", "gold_eur", "msci_acwi_1x", "msci_emerging_1x", "msci_world_1x", "msci_world_2x", "msci_world_2x_usd", "msci_north_america_3x"];
  const d = (name: string, tax_type = "equity_fund") => ({ securities: [{ security: "X", name, tax_type }] }) as unknown as DepotReport;
  it("matches region, leverage and the financing currency", () => {
    expect(guessAsset("X", d("MSCI World (2X) Leveraged USD (Acc)"), assets)).toBe("msci_world_2x_usd");
    expect(guessAsset("X", d("Lev MSCI World 2x EUR"), assets)).toBe("msci_world_2x");
    expect(guessAsset("X", d("MSCI World Momentum USD (Acc)"), assets)).toBe("msci_world_1x");
    expect(guessAsset("X", d("MSCI Emerging Markets EUR (Acc)"), assets)).toBe("msci_emerging_1x");
    expect(guessAsset("X", d("Semiconductor USD (Acc)"), assets)).toBe("msci_world_1x");
    expect(guessAsset("X", d("Xetra-Gold", "gold_etc"), assets)).toBe("gold_eur");
  });
});

describe("plan spec", () => {
  it("passes a held leveraged asset's index and financing rate, sorted, and nothing for the others", () => {
    const ctx = {
      last: "2024-12-31",
      assets: ["w1", "w2", "bonds"],
      tax: { assets: {}, basiszins: {}, allowance: 1000 },
      cost_bps: 5,
      order_fee: 1,
      levered: { w2: { index: "w1", factor: 2, financing: new Map([["2024-12-02", 0.03], ["2024-12-01", 0.04], ["2024-12-03", NaN]]) } },
      strategies: {},
      lots: null,
    };
    const holding = (mix: Record<string, number>) => ({ ...DEFAULT_PLAN, phases: [{ ...DEFAULT_PLAN.phases[0], holding: { mix } }] });
    const spec = planSpec(holding({ w2: 0.5, bonds: 0.5 }), ctx);
    expect(spec.levered).toEqual({ w2: { index: "w1", factor: 2 } });
    expect(spec.financing).toEqual({ w2: { dates: ["2024-12-01", "2024-12-02"], rate: [0.04, 0.03] } });
    const none = planSpec(holding({ bonds: 1 }), ctx);
    expect("levered" in none || "financing" in none).toBe(false);
  });
});
