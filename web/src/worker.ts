// One wasm instance per worker with its own copy of the series. Workers do
// all the computing; worker 0 also holds the GP state (ask/tell).
import init, { Data, Gp, PlanSearch, depot_report, goal_value, leverage, plan_apply, plan_summary } from "./wasm/quantifynance_wasm.js";

let data: Data | null = null;
let gp: Gp | null = null;
let search: PlanSearch | null = null;
let csv = "";
let signals = "{}";
const ready = init();

function need() {
  if (!data) throw new Error("Load price data first (Data panel).");
  return data;
}

function needGp() {
  if (!gp) throw new Error("No search is running.");
  return gp;
}

// A Rust panic leaves the object it ran on borrowed: every later call, even
// free(), fails with "recursive use of an object". Such objects are dropped
// (leaked) and the series is loaded again.
const POISONED = /recursive use of an object|unreachable|RuntimeError|already borrowed/i;

function freeGp() {
  try {
    gp?.free();
  } catch {
    /* poisoned: leak it */
  }
  gp = null;
}

function recover() {
  gp = null;
  data = null;
  if (csv) {
    data = new Data(csv);
    data.set_signals(signals);
  }
}

const handlers: Record<string, (m: Record<string, string>) => unknown> = {
  data: (m) => {
    const d = new Data(m.csv);
    d.set_signals(m.signals ?? "{}");
    try {
      data?.free();
    } catch {
      /* poisoned: leak it */
    }
    data = d;
    csv = m.csv;
    signals = m.signals ?? "{}";
    return d.info();
  },
  check: (m) => need().check(m.strategy),
  evaluate: (m) => need().gp_evaluate(m.spec, m.strategies),
  backtest: (m) => need().backtest(m.strategy, m.run),
  evaluate_full: (m) => need().evaluate(m.strategy, m.run, m.spec),
  leverage: (m) => leverage(m.input),
  holdout: (m) => need().holdout(m.run, m.spec),
  bench: (m) => need().bench(m.strategy, m.run, m.spec),
  cpcv_split: (m) => need().gp_cpcv_split(m.spec, m.cpcv, Number(m.only)),
  cpcv_paths: (m) => need().gp_cpcv_paths(m.spec, m.cpcv, m.splits, m.extra ?? "[]"),
  depot: (m) => depot_report(m.csv, m.format, m.asOf, m.basiszins, Number(m.allowance), m.taxTypes, m.prices ?? ""),
  gp_new: (m) => {
    freeGp();
    gp = new Gp(m.spec);
    return gp.done();
  },
  gp_pending: () => needGp().pending(),
  gp_training: (m) => need().gp_training(m.spec),
  gp_tell: (m) => {
    const stats = needGp().tell(m.fitness);
    return { stats, done: needGp().done() };
  },
  // The state stays after the result (and after a stop) for gp_locate; the next search frees it.
  gp_result: (m) => needGp().result(need(), m.spec),
  gp_sweep: (m) => {
    if (!gp) throw new Error("The search's archive is gone (the page was reloaded or the worker restarted): run the search again.");
    return gp.sweep(m.strategy, Number(m.steps));
  },
  gp_locate: (m) => {
    if (!gp) throw new Error("The search's archive is gone (the page was reloaded or the worker restarted): run the search again.");
    return gp.locate(m.strategy);
  },
  gp_free: () => freeGp(),
  plan_futures: (m) => need().plan_futures(m.spec),
  run_plans: (m) => need().run_plans(m.spec, m.plans, m.opts, Number(m.from), Number(m.to)),
  plan_summary: (m) => plan_summary(m.rows, m.spec),
  ps_new: (m) => {
    try {
      search?.free();
    } catch {
      /* poisoned: leak it */
    }
    search = new PlanSearch(m.open, Number(m.budget), BigInt(m.seed));
  },
  ps_ask: () => {
    if (!search) throw new Error("No plan search is running.");
    return search.ask();
  },
  ps_tell: (m) => search?.tell(m.values),
  ps_best: () => search?.best() ?? "null",
  plan_apply: (m) => plan_apply(m.plan, m.open, m.values, m.start),
  goal_value: (m) => goal_value(m.goal, m.rows, m.plan, Number(m.age), Number(m.horizon)),
};

self.onmessage = async (e: MessageEvent) => {
  await ready;
  const { id, type } = e.data;
  try {
    const h = handlers[type];
    if (!h) throw new Error(`unknown message ${type}`);
    self.postMessage({ id, ok: true, value: h(e.data) });
  } catch (err) {
    const error = String((err as Error).message ?? err);
    if (POISONED.test(error)) {
      try {
        recover();
      } catch {
        /* the next data message loads it */
      }
    }
    self.postMessage({ id, ok: false, error: POISONED.test(error) ? `The calculation failed inside the engine (${error}); it was restarted, try again.` : error });
  }
};
