import { beforeEach, describe, expect, it } from "vitest";
import { run } from "../src/agent";
import { answerNote, call, setAgent, setDataBackend, setEngine, store, toolManifest, undoAgent, type BenchReport, type Engine, type GpSpec, type RunSpec } from "../src/app";

const CSV = "date,world,bonds\n2020-01-01,1,1\n";
const info = { assets: ["world", "bonds"], bars: 3, first: "2020-01-01", last: "2020-01-03", cash_rate: false };
const K = { cagr: 0.05, all_tax: 0.04, sharpe: 0.5, max_drawdown: -0.2, calmar: 0.25 };
const D = { median: 0.05, p25: 0.03, p10: 0.01, worst: -0.02, share_losing: 0.1, n: 10 };
const BENCH: BenchReport = {
  from: "2020-01-01",
  to: "2020-01-03",
  split: "2020-01-03",
  benchmark: "world",
  objective: "cagr",
  horizon_years: 10,
  holdout: { strategy: K, benchmark: K },
  periods: [{ from: "2020-01-01", to: "2020-01-02", strategy: K, benchmark: K }],
  starts: D,
  fan: { years: [0, 1], worst: [100, 90], p25: [100, 100], median: [100, 105], p75: [100, 110], best: [100, 120], benchmark_median: [100, 104], n: 3 },
  boot: D,
  crises: [],
  synthetic: [["Student-t (5 df), 10 y", D]],
  sensitivity: [["as is", K]],
  deflated_sharpe: 0.5,
};

function fakeEngine(): Engine & { runs: unknown[] } {
  const runs: unknown[] = [];
  return {
    runs,
    loadSeries: async () => info,
    leverage: async () => {
      throw new Error("unused");
    },
    check: async () => {},
    backtest: async (strategy, run) => {
      runs.push({ strategy, run });
      return {
        dates: ["2020-01-01", "2020-01-02"],
        equity: [100, 110],
        liquidation_value: 108,
        total_tax: 2,
        n_trades: 1,
        n_rebalances: 0,
        metrics: { cagr: 0.1, sharpe: 1, sortino: 1, max_drawdown: -0.05, calmar: 2, irr: null },
      };
    },
    evaluate: async (strategy, run) => {
      runs.push({ strategy, run });
      const side = {
        equity: [100, 110],
        drawdown: [0, 0],
        exposure: [1, 1],
        liquidation_value: 108,
        total_tax: 2,
        n_trades: 1,
        n_rebalances: 0,
        metrics: { cagr: 0.1, sharpe: 1, sortino: 1, max_drawdown: -0.05, calmar: 2, irr: null },
        volatility: 0.1,
        time_in_market: 1,
        best_12m: null,
        worst_12m: null,
        years: [],
        rolling: [],
        trades: [],
        trades_total: 0,
      };
      return { bars: 2, dates: ["2020-01-01", "2020-01-02"], strategy: side, benchmark: side, fan: null };
    },
    gpTraining: async () => ({ labels: ["training 2018-2020", "era 2018-2018"], resampled: 2 }),
    gpSweep: async (strategy, steps) => {
      runs.push({ sweep: { strategy, steps } });
      const t = (value: number, score: number, era: number) => ({ number: 0, value, score, dd: -0.2, members: [score, era] });
      return {
        shape: 0, numbers: [{ path: ":0", name: "weight world", min: 0, max: 1, int: false }], values: [0.6],
        trials: [t(0, 0.02, 0.03), t(0.5, 0.048, 0.02), t(0.6, 0.05, 0.04), t(0.7, 0.047, 0.038), t(1, 0.03, 0.01)],
      };
    },
    gpLocate: async (strategy) => {
      runs.push({ locate: strategy });
      return {
        shape: 0, numbers: [{ path: ":0", name: "weight world", min: 0, max: 1, int: false }], values: [0.9], neighbours: 2, robust: 0.04,
        eras: [0.03], rank: 0.5, score: null, region: { index: 0, inside: false, outside: [":0"] },
      };
    },
    holdout: async (run) => {
      runs.push({ holdout: run });
      return "2020-01-03";
    },
    optimise: async (spec, onGeneration) => {
      runs.push({ optimise: spec });
      const centre = { root: { kind: "weights", mix: [["world", 0.6]] }, rebalance: {} };
      const numbers = [{ path: ":0", name: "weight world", min: 0, max: 1, int: false }];
      onGeneration({
        generation: 0, best: 0.1, front_size: 1, evaluated: 4, done: true, stage: 2, jittered: 0,
        stage2: [{ shape: 0, trials: 4, budget: 4, stable: true }],
        shapes_new: [{ id: 0, numbers }],
        archive_delta: [{ shape: 0, values: [0.6], norm: [0.6], score: 0.05, dd: -0.2, sharpe: 0.5, members: [0.05, 0.04], strategy: centre }],
        robust: [0.045],
        regions: [
          {
            shape: 0, numbers, trials: 4, best_robust: 0.045, tuned: true, stable: true,
            components: [{ intervals: [{ path: ":0", lo: 0.5, hi: 0.7 }], limits: [null], size: 3, centre, robust: 0.045, score: 0.05, dd: -0.2, eras: [0.03], every_era: false }],
            delta: 0.005, radius: 0.1, eras: [1], era_delta: [0.005], era_best: [0.04], every_era: [],
          },
        ],
      });
      const strategy = { root: { kind: "weights", mix: [["bonds", 1]] }, rebalance: {} };
      const split = spec.bench?.split ?? "2020-01-03";
      return { front: [{ strategy, objectives: [0.1, -0.2, -1], sharpe: 0.5 }], best: strategy, deflated_sharpe: 0.4, n_evaluated: 4, split, pbo: 0.3, spa_pvalue: 0.2, overfit_trials: 4, training_runs: 9, sharpes: [0.5, 0.2] };
    },
    bench: async (strategy, run, spec) => {
      runs.push({ bench: { strategy, run, spec } });
      return BENCH;
    },
    cpcvSplit: async (_spec, cpcv, only) => {
      runs.push({ cpcv: { cpcv, only } });
      return JSON.stringify({ split: only });
    },
    cpcvPaths: async (_spec, _cpcv, splits, extra) => {
      runs.push({ paths: splits, extra });
      const runs_ = [{ name: "chosen", cagr: 0.05, sharpe: 1, max_drawdown: -0.1 }, { name: "Buy and hold world", cagr: 0.04, sharpe: 0.8, max_drawdown: -0.3 }];
      return { from: "2020-01-01", to: "2020-01-02", paths: [{ path: 0, splits: [0, 0, 1, 2], runs: runs_ }], splits: [] };
    },
    depot: async (_csv, _f, _d, _b, _a, taxTypes) => {
      runs.push({ taxTypes });
      return { as_of: "2022-03-01", cash: 0, positions: [], lots: [], tax_check: [], securities: [], transactions: [] };
    },
  };
}


describe("tools", () => {
  let engine: ReturnType<typeof fakeEngine>;
  beforeEach(() => {
    store.setState(store.getInitialState(), true);
    engine = fakeEngine();
    setEngine(engine);
    setDataBackend(async () => {
      throw new Error("no network in this test");
    }, null);
  });

  it("a button and the agent share one path, and both are logged", async () => {
    await call("load_series", { csv: CSV, name: "mine.csv" }, "ui");
    await call("backtest", {}, "agent");
    const s = store.getState();
    expect(s.series?.info.assets).toEqual(["world", "bonds"]);
    expect(s.evaluation?.strategy.liquidation_value).toBe(108);
    expect(s.log.map((e) => [e.tool, e.source, e.ok])).toEqual([
      ["load_series", "ui", true],
      ["backtest", "agent", true],
    ]);
  });

  it("rejects invalid arguments with a message and changes nothing", async () => {
    await call("set_run", { cost_bps: -3 }, "agent");
    const s = store.getState();
    expect(s.run.cost_bps).toBe(8);
    expect(s.log[0].ok).toBe(false);
    expect(s.log[0].message).toMatch(/cost_bps/);
  });

  it("edits the selected node and backtests the edited tree", async () => {
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    await call("set_field", { path: ["cond", "right"], field: "period", value: 120 }, "ui");
    await call("backtest", {}, "ui");
    const run = engine.runs[0] as { strategy: { root: { cond: { right: { period: number } } } } };
    expect(run.strategy.root.cond.right.period).toBe(120);
  });

  it("an optimisation fills the candidates and opening one replaces the strategy", async () => {
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    await call("optimise", { population: 4, generations: 1, split: "2020-01-02" }, "ui");
    const s = store.getState();
    expect(s.gp.status).toBe("done");
    expect(s.gp.candidates).toHaveLength(1);
    expect(s.gp.candidates[0].holdout?.cagr).toBeCloseTo(0.1);
    // The front's benches skip what the results table does not show.
    const benches = engine.runs.filter((r) => "bench" in (r as object)) as { bench: { spec: Record<string, unknown> } }[];
    expect(benches.map((b) => b.bench.spec)).toEqual([expect.objectContaining({ folds: 0, synthetic: [], crisis_threshold: 1 })]);
    expect(s.gp.candidates[0]).toMatchObject({ starts_p25: D.p25, resampled_p25: D.p25 });
    await call("open_candidate", { index: 0 }, "ui");
    expect(store.getState().strategy.root).toEqual({ kind: "weights", mix: [["bonds", 1]] });
  });

  it("a search's regions reach the agent as text and its centres pin into the comparison", async () => {
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    await call("optimise", { population: 4, generations: 1, split: "2020-01-02", shapes: 1, stage2_budget: 4 }, "ui");
    const gp = store.getState().gp;
    expect(gp.archive.points).toHaveLength(1);
    expect(gp.labels).toEqual(["training 2018-2020", "era 2018-2018"]);
    const spec = (engine.runs.find((r) => "optimise" in (r as object)) as { optimise: GpSpec }).optimise;
    expect([spec.shapes, spec.stage2_budget]).toEqual([1, 4]);
    await call("search_regions", {});
    const text = store.getState().log.at(-1)?.message ?? "";
    expect(text).toContain("weight world 50.0%..70.0%");
    expect(text).toContain("region stable");
    expect(text).toContain("not in every era: era 2018-2018 1.0% behind");
    expect(text).toContain("no setting is within reach of the best in each era");
    await call("search_sensitivity", {});
    expect(store.getState().log.at(-1)?.message).toContain("weight world: importance");
    await call("locate_rule", { strategy: { root: { kind: "weights", mix: [["world", 0.9]] }, rebalance: {} } });
    expect(store.getState().log.at(-1)?.message).toContain("outside the regions; nearest region 1 of shape 1, numbers outside its intervals: weight world");
    await call("sweep_rule", { centre: true, steps: 5 });
    const sweep = store.getState().log.at(-1)?.message ?? "";
    expect(sweep).toContain("weight world: stable 50.0%..70.0%, in every era 60.0%..70.0%; best along the line 60.0% 5.0%");
    expect((engine.runs.find((r) => "sweep" in (r as object)) as { sweep: { steps: number } }).sweep.steps).toBe(5);
    await call("pin_region", { shape: 0, region: 0 });
    expect(store.getState().compare.at(-1)?.strategy.root).toEqual({ kind: "weights", mix: [["world", 0.6]] });
    await call("show_view", { view: "strategy", tab: "regions" }, "ui");
    expect(store.getState().tab).toBe("regions");
  });

  it("optimise without a split holds out what the bench says: the last 20 %, at least 3 years", async () => {
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    await call("optimise", { population: 4, generations: 1 }, "ui");
    const spec = (engine.runs.find((r) => "optimise" in (r as object)) as { optimise: GpSpec }).optimise;
    // The whole window goes to the engine, which keeps the holdout out of the training set.
    expect(spec.run.end).toBeUndefined();
    expect(spec.bench?.split).toBeUndefined();
    expect(spec.aggregate).toBe("p25");
    expect(store.getState().gp.split).toBe("2020-01-03");
    const tests = engine.runs.filter((r) => (r as { run?: RunSpec }).run?.start === "2020-01-03");
    expect(tests.length).toBeGreaterThan(0);
    expect(store.getState().gp.pbo).toBe(0.3);
  });

  it("an advanced split overrides the holdout", async () => {
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    await call("optimise", { population: 4, generations: 1, split: "2020-01-02", aggregate: "worst" }, "ui");
    const spec = (engine.runs.find((r) => "optimise" in (r as object)) as { optimise: GpSpec }).optimise;
    expect(spec.bench?.split).toBe("2020-01-02");
    expect(spec.aggregate).toBe("worst");
    expect(store.getState().gp.split).toBe("2020-01-02");
  });

  it("set_run switches the tax mode and says so", async () => {
    await call("load_series", { csv: CSV, name: "mine.csv" }, "ui");
    expect(await call("set_run", { tax_mode: "flat", flat_rate: 0.2 }, "agent")).toBe(true);
    expect(store.getState().run.tax).toMatchObject({ mode: "flat", flat_rate: 0.2 });
    expect(store.getState().log.at(-1)?.message).toContain("20% flat tax");
    expect(await call("set_run", { tax_mode: "elsewhere" }, "agent")).toBe(false);
  });

  it("set_run takes a date window only under advanced", async () => {
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    expect(await call("set_run", { start: "2020-01-02" }, "agent")).toBe(false);
    expect(store.getState().log.at(-1)?.message).toMatch(/advanced/);
    expect(store.getState().run.start).toBeUndefined();
    expect(await call("set_run", { advanced: { start: "2020-01-02" } }, "agent")).toBe(true);
    expect(store.getState().run.start).toBe("2020-01-02");
    expect(await call("set_run", { advanced: null }, "agent")).toBe(true);
    expect(store.getState().run.start).toBeUndefined();
  });

  it("bench runs the current rule on the run's window and keeps the report", async () => {
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    expect(await call("bench", {}, "agent")).toBe(true);
    const b = engine.runs.find((r) => "bench" in (r as object)) as { bench: { strategy: unknown; spec: { benchmark: string; objective: string } } };
    expect(b.bench.strategy).toEqual(store.getState().strategy);
    expect(b.bench.spec).toMatchObject({ benchmark: "world", objective: "cagr" });
    expect(store.getState().bench?.report).toEqual(BENCH);
    expect(store.getState().log.at(-1)?.message).toMatch(/holdout/i);
  });

  it("a saved strategy keeps the bench's holdout and loads back by name", async () => {
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    await call("bench", {}, "ui");
    const mine = store.getState().strategy;
    expect(await call("save_strategy", { name: "Mine" }, "agent")).toBe(true);
    const saved = store.getState().library.find((s) => s.name === "Mine");
    expect(saved?.strategy).toEqual(mine);
    expect(saved?.checks.holdout).toEqual({ all_tax: 0.04, benchmark: "world", benchmark_all_tax: 0.04 });
    await call("set_strategy", { strategy: { root: { kind: "weights", mix: [["bonds", 1]] }, rebalance: { band: 0.05 } } }, "ui");
    await call("load_strategy", { name: "Mine" }, "agent");
    expect(store.getState().strategy).toEqual(mine);
    expect(await call("load_strategy", { name: "Nope" }, "agent")).toBe(false);
    expect(store.getState().log.at(-1)?.message).toMatch(/Mine/);
    await call("delete_strategy", { name: "Mine" }, "agent");
    expect(store.getState().library.some((s) => s.name === "Mine")).toBe(false);
  });

  it("test_search reruns the last search on every split and joins them into paths", async () => {
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    expect(await call("test_search", { groups: 4 }, "agent")).toBe(false);
    await call("optimise", { population: 4, generations: 1 }, "ui");
    expect(await call("test_search", { groups: 4 }, "agent")).toBe(true);
    const splits = engine.runs.filter((r) => "cpcv" in (r as object)) as { cpcv: { cpcv: unknown; only: number } }[];
    expect(splits.map((r) => r.cpcv.only)).toEqual([0, 1, 2, 3, 4, 5]);
    expect(splits[0].cpcv.cpcv).toEqual({ groups: 4, test_groups: 2 });
    expect(engine.runs.find((r) => "paths" in (r as object))).toEqual({ paths: [0, 1, 2, 3, 4, 5].map((k) => JSON.stringify({ split: k })), extra: [] });
    expect(store.getState().searchTest).toMatchObject({ groups: 4, paths: [{ path: 0 }] });
    expect(store.getState().log.at(-1)?.message).toMatch(/beat every comparison .* on 1 of 1/);
  });

  it("test_search compares with the pinned rules, and tuning numbers with the rule's own assets", async () => {
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    const mix = { root: { kind: "weights", mix: [["bonds", { min: 0.2, max: 0.8 }]] }, rebalance: { band: 0.05 } };
    await call("set_strategy", { strategy: mix }, "ui");
    store.setState({ compare: [{ name: "half bonds", strategy: { root: { kind: "weights", mix: [["bonds", 0.5]] }, rebalance: {} } }] });
    await call("optimise", { population: 4, generations: 1 }, "ui");
    const spec = (engine.runs.find((r) => "optimise" in (r as object)) as { optimise: GpSpec }).optimise;
    expect(spec.grammar.assets).toEqual(["bonds"]);
    await call("test_search", { groups: 4 }, "agent");
    expect((engine.runs.find((r) => "paths" in (r as object)) as { extra: unknown }).extra).toEqual([{ name: "half bonds", strategy: { root: { kind: "weights", mix: [["bonds", 0.5]] }, rebalance: {} } }]);
  });

  it("a corrected tax type recomputes the depot with it", async () => {
    await call("import_depot", { csv: "date,kind,security,shares,price\n" }, "ui");
    await call("set_depot_tax", { security: "BTC", tax_type: "crypto" }, "ui");
    expect(engine.runs).toEqual([{ taxTypes: {} }, { taxTypes: { BTC: "crypto" } }]);
    expect(store.getState().depotInput?.format).toBe("generic");
  });

  it("refuses an empty asset list for the search", async () => {
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    await call("optimise", { population: 4, generations: 1, split: "2020-01-02", assets: [] }, "ui");
    expect(store.getState().log.at(-1)?.ok).toBe(false);
    expect(store.getState().gp.status).toBe("idle");
  });

  it("publishes a manifest with a JSON schema per tool", () => {
    const m = toolManifest();
    expect(m.map((t) => t.name)).toContain("optimise");
    for (const t of m) expect(t.input_schema).toHaveProperty("type", "object");
  });
});

describe("agent", () => {
  beforeEach(() => {
    store.setState(store.getInitialState(), true);
    setEngine(fakeEngine());
    setDataBackend(async () => {
      throw new Error("no network in this test");
    }, null);
  });

  it("Undo puts back the strategy, run and evaluation from before the agent's first call", async () => {
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    await call("backtest", {}, "ui");
    const before = store.getState();
    await run("set_run", { cost_bps: 50 });
    await run("set_strategy", { strategy: { root: { kind: "weights", mix: [["bonds", 1]] }, rebalance: {} } });
    await run("backtest", {});
    await run("annotate", { date: "2020-01-02", label: "exit" });
    await call("show_view", { view: "log" }, "ui");
    expect(store.getState().agent.before?.strategy).toBe(before.strategy);
    undoAgent();
    const s = store.getState();
    expect(s.strategy).toBe(before.strategy);
    expect(s.run.cost_bps).toBe(8);
    expect(s.evaluation).toBe(before.evaluation);
    expect(s.agent.before).toBeNull();
    expect(s.log.at(-1)?.tool).toBe("undo_agent");
  });

  it("a change by the user ends the agent's run: Undo then keeps the user's change", async () => {
    await run("set_run", { cost_bps: 50 });
    await call("set_run", { cost_bps: 20 }, "ui");
    expect(store.getState().agent.before).toBeNull();
    await run("set_run", { cost_bps: 30 });
    undoAgent();
    expect(store.getState().run.cost_bps).toBe(20);
  });

  it("drops the old evaluation on Undo when the agent loaded other data", async () => {
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    await call("backtest", {}, "ui");
    await run("load_series", { csv: CSV, name: "other" });
    undoAgent();
    expect(store.getState().evaluation).toBeNull();
  });

  it("show_view from the agent switches the screen only while the user follows", async () => {
    await run("show_view", { view: "strategy", tab: "results" });
    expect(store.getState()).toMatchObject({ view: "agent", tab: "results", agent: { view: { view: "strategy", tab: "results" } } });
    await call("show_view", { view: "data" }, "ui");
    setAgent({ follow: false });
    const r = await run("show_view", { view: "depot" });
    expect(r).toMatchObject({ result: expect.stringMatching(/not following/) });
    expect(store.getState().view).toBe("data");
    expect(store.getState().agent.view?.view).toBe("depot");
  });

  it("a note with choices waits for the user's click", async () => {
    const pending = run("note", { text: "Check it on the holdout?", choices: ["Yes", "No"] });
    await Promise.resolve();
    expect(store.getState().agent.note?.text).toBe("Check it on the holdout?");
    answerNote("Yes");
    expect(await pending).toEqual({ result: "The user chose: Yes" });
  });

  it("markers sit on their date and go with a new evaluation", async () => {
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    expect(await run("annotate", { date: "2020-01-02", label: "x" })).toHaveProperty("error");
    await call("backtest", {}, "ui");
    expect(await run("annotate", { date: "2019-06-01", label: "x" })).toHaveProperty("error");
    await run("annotate", { date: "2020-01-02", label: "exit" });
    expect(store.getState().evaluation?.marks).toEqual([{ date: "2020-01-02", label: "exit" }]);
    await call("backtest", {}, "ui");
    expect(store.getState().evaluation?.marks).toHaveLength(1);
    await call("set_run", { cost_bps: 20 }, "ui");
    await call("backtest", {}, "ui");
    expect(store.getState().evaluation?.marks).toBeUndefined();
  });

  it("an unknown tool returns the tool list", async () => {
    expect(await run("rm_rf", {})).toMatchObject({ error: expect.stringMatching(/No tool "rm_rf".*get_state/) });
  });

  it("pins rules for comparison and reports the change of the last edit", async () => {
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    await call("backtest", {}, "ui");
    expect(await run("compare_add", { asset: "bonds" })).toEqual({ result: "Pinned Buy and hold bonds" });
    await call("set_run", { monthly: -500, initial: 50_000 }, "ui");
    await call("backtest", {}, "ui");
    const ev = store.getState().evaluation!;
    expect(ev.compared?.map((c) => c.name)).toEqual(["Buy and hold bonds"]);
    expect(ev.previous).toBeNull();
    expect(store.getState().run.flows).toEqual({ initial: 50_000, monthly: -500, growth: 0 });
    await call("set_run", { cost_bps: 30 }, "ui");
    await call("backtest", {}, "ui");
    expect(store.getState().evaluation!.previous?.metrics.cagr).toBe(0.1);
    await call("compare_remove", {}, "ui");
    expect(store.getState().compare).toEqual([]);
  });

  it("a long call from the agent returns a job at once; job_status shows progress, job_result the answer", async () => {
    let release = () => {};
    const engine = fakeEngine();
    const optimise = engine.optimise;
    engine.optimise = async (spec, onGeneration, signal) => {
      onGeneration({ generation: 0, best: 0.1, front_size: 1, evaluated: 4, done: false });
      await new Promise<void>((ok) => (release = ok));
      return optimise(spec, () => {}, signal);
    };
    setEngine(engine);
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    const started = await run("optimise", { population: 4, generations: 2 });
    const id = Number(("result" in started ? started.result : "").match(/job (\d+)/)?.[1]);
    expect(id).toBeGreaterThan(0);
    expect(await run("job_status", { id })).toEqual({ result: expect.stringMatching(/running.*generation 1 of 2/) });
    expect(await run("job_result", { id })).toEqual({ error: expect.stringMatching(/still running/) });
    release();
    await expect.poll(async () => Object.values(await run("job_status", { id }))[0]).toMatch(/done/);
    expect(await run("job_result", { id })).toEqual({ result: expect.stringMatching(/trees evaluated/) });
    expect(await run("job_status", { id: 999_999 })).toHaveProperty("error");
  });

  it("searches judged by the same test years count together in the deflated Sharpe", async () => {
    const engine = fakeEngine();
    setEngine(engine);
    await call("load_series", { csv: CSV, name: "counted" }, "ui");
    const earlier = () => ([...engine.runs].reverse().find((r) => "optimise" in (r as object)) as { optimise: { earlier_sharpes: number[] } }).optimise.earlier_sharpes;
    await call("optimise", { population: 4, generations: 1, split: "2020-01-05" }, "ui");
    expect(earlier()).toEqual([]);
    await call("optimise", { population: 4, generations: 1, split: "2020-01-05" }, "ui");
    expect(earlier()).toEqual([0.5, 0.2]);
    expect(store.getState().gp).toMatchObject({ searches: 2, trials: 4 });
    await call("optimise", { population: 4, generations: 1, split: "2020-01-06" }, "ui");
    expect(earlier()).toEqual([]);
    expect(store.getState().gp.searches).toBe(1);
  });

  it("job_cancel stops a running search through its abort path", async () => {
    const engine = fakeEngine();
    engine.optimise = (_spec, _g, signal) => new Promise((_ok, fail) => signal.addEventListener("abort", () => fail(new Error("stopped"))));
    setEngine(engine);
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    const started = await run("optimise", {});
    const id = Number(("result" in started ? started.result : "").match(/job (\d+)/)?.[1]);
    expect(await run("job_cancel", { id })).toHaveProperty("result");
    await expect.poll(async () => Object.values(await run("job_status", { id }))[0]).toMatch(/stopped/);
    expect(store.getState().gp.status).toBe("stopped");
  });

  it("job_cancel stops a bench through its signal", async () => {
    const engine = fakeEngine();
    engine.bench = (_s, _r, _b, signal) => new Promise((_ok, fail) => signal?.addEventListener("abort", () => fail(new Error("stopped"))));
    setEngine(engine);
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    const started = await run("bench", {});
    const id = Number(("result" in started ? started.result : "").match(/job (\d+)/)?.[1]);
    expect(await run("job_cancel", { id })).toEqual({ result: `Stopping job ${id}` });
    await expect.poll(async () => Object.values(await run("job_status", { id }))[0]).toMatch(/stopped/);
    expect(await run("job_result", { id })).toEqual({ result: expect.stringMatching(/^Job \d+ was stopped/) });
  });

  it("one bench at a time: requests made meanwhile collapse into the newest", async () => {
    const pending: (() => void)[] = [];
    const engine = fakeEngine();
    engine.bench = () => new Promise((ok) => pending.push(() => ok(BENCH)));
    setEngine(engine);
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    const tick = () => new Promise((ok) => setTimeout(ok, 0));
    const calls = [call("bench", {}, "ui")];
    await tick();
    calls.push(call("bench", {}, "ui"), call("bench", {}, "ui"));
    await tick();
    expect(pending).toHaveLength(1);
    pending[0]();
    await tick();
    expect(pending).toHaveLength(2);
    pending[1]();
    await Promise.all(calls);
    expect(pending).toHaveLength(2);
    expect(store.getState().bench?.report).toEqual(BENCH);
  });

  it("get_depot answers only while the user lets the agent read the depot", async () => {
    await call("import_depot", { csv: "date,kind\n" }, "ui");
    expect(await run("get_depot", {})).toEqual({ error: expect.stringMatching(/not let you read the depot. Ask/) });
    setAgent({ depot: true });
    const r = await run("get_depot", {});
    expect(JSON.parse("result" in r ? r.result : "null")).toMatchObject({ as_of: "2022-03-01", positions: [], tax_per_year: [] });
  });

  it("drops a condition on the root allocation and removes it again", async () => {
    await call("load_series", { csv: CSV, name: "x" }, "ui");
    await call("set_strategy", { strategy: { root: { kind: "weights", mix: [["world", 1]] }, rebalance: {} } }, "ui");
    const cond = { kind: "compare", op: "gt", left: { kind: "price", asset: "world" }, right: { kind: "signal", signal: "sma", asset: "world", period: 200 } };
    await call("add_block", { path: [], node: cond }, "ui");
    expect(store.getState().strategy.root.kind).toBe("if");
    await call("remove_node", { path: [] }, "ui");
    expect(store.getState().strategy.root).toEqual({ kind: "weights", mix: [["world", 1]] });
  });
});

describe("returnIfSold", () => {
  it("is the CAGR of the value if sold without flows, and money-weighted with them", async () => {
    const { returnIfSold } = await import("../src/app");
    expect(returnIfSold(["2020-01-01", "2022-01-01"], { initial: 100, monthly: 0, growth: 0 }, 121)).toBeCloseTo(0.1, 2);
    const dates = ["2020-01-01", "2020-02-03", "2021-01-01"];
    expect(returnIfSold(dates, { initial: 100, monthly: 10, growth: 0 }, 120)).toBeCloseTo(0, 1);
    expect(returnIfSold(dates, NO, null)).toBeNull();
  });
});
const NO = { initial: 100, monthly: 0, growth: 0 };

describe("renameAsset", () => {
  it("renames assets in leaves, universes and mixes, not other strings", async () => {
    const { renameAsset } = await import("../src/app");
    const s = {
      root: {
        kind: "if",
        cond: { kind: "compare", op: "gt", left: { kind: "price", asset: "x" }, right: { kind: "signal", signal: "sma", asset: "x", period: 200 } },
        then: { kind: "dual_momentum", universe: ["x", "y"] },
        otherwise: { kind: "weights", mix: [["x", 0.5], ["y", 0.5]] },
      },
      rebalance: {},
    };
    const r = renameAsset(s, "x", "world");
    expect(JSON.stringify(r)).not.toContain('"x"');
    expect(r.root.otherwise.mix).toEqual([["world", 0.5], ["y", 0.5]]);
    expect(r.root.then.universe).toEqual(["world", "y"]);
  });
});
