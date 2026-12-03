// The Rust core runs only in a pool of workers, each with its own wasm
// instance and copy of the series; the main thread just routes messages and
// renders. Worker 0 holds the GP state; every worker evaluates trees.
import type { Engine, GpResult, Tell } from "./app";
import type { PlanEngine, PlanRow } from "./plan";

type Pending = { resolve: (v: unknown) => void; reject: (e: Error) => void; worker: number; msg: object; signal?: AbortSignal };

// wasm cannot be interrupted: a call whose signal aborts ends its worker,
// which is started again with the series and the other calls it held.
class Pool {
  private workers: Worker[];
  private pending = new Map<number, Pending>();
  private next = 0;
  private turn = 0;
  /** Calls in flight per worker. */
  private busy: number[];
  /** The last series message, loaded into a restarted worker first. */
  init: object | null = null;

  constructor(n: number) {
    this.busy = Array(n).fill(0);
    this.workers = Array.from({ length: n }, (_, i) => this.spawn(i));
  }

  private spawn(i: number) {
    const w = new Worker(new URL("./worker.ts", import.meta.url), { type: "module" });
    w.onmessage = (e) => {
      this.busy[i]--;
      const p = this.pending.get(e.data.id);
      this.pending.delete(e.data.id);
      if (e.data.ok) p?.resolve(e.data.value);
      else p?.reject(new Error(e.data.error));
    };
    return w;
  }

  private restart(i: number) {
    this.workers[i].terminate();
    this.workers[i] = this.spawn(i);
    this.busy[i] = 0;
    const post = (msg: object, id: number) => {
      this.busy[i]++;
      this.workers[i].postMessage({ ...msg, id });
    };
    if (this.init) post(this.init, this.next++);
    for (const [id, p] of this.pending) {
      if (p.worker !== i) continue;
      if (p.signal?.aborted) {
        this.pending.delete(id);
        p.reject(new Error("stopped"));
      } else post(p.msg, id);
    }
  }

  get size() {
    return this.workers.length;
  }

  send<T = string>(i: number, msg: object, signal?: AbortSignal): Promise<T> {
    if (signal?.aborted) return Promise.reject(new Error("stopped"));
    const id = this.next++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve: resolve as (v: unknown) => void, reject, worker: i, msg, signal });
      this.busy[i]++;
      this.workers[i].postMessage({ ...msg, id });
      signal?.addEventListener("abort", () => this.pending.has(id) && this.restart(this.pending.get(id)!.worker), { once: true });
    });
  }

  /** Workers a call with a signal may use: not worker 0 (it holds the GP state a restart would lose) unless it is the only one. */
  spare(signal?: AbortSignal) {
    const all = this.workers.map((_, i) => i);
    return signal && all.length > 1 ? all.slice(1) : all;
  }

  /** The least busy worker, the next in turn among equals, so a long call does not hold up the ones after it. */
  any<T = string>(msg: object, signal?: AbortSignal): Promise<T> {
    const ok = this.spare(signal);
    const n = this.workers.length;
    let pick = -1;
    for (let k = 1; k <= n; k++) {
      const i = (this.turn + k) % n;
      if (ok.includes(i) && (pick < 0 || this.busy[i] < this.busy[pick])) pick = i;
    }
    this.turn = pick;
    return this.send<T>(pick, msg, signal);
  }

  all(msg: object) {
    return Promise.all(this.workers.map((_, i) => this.send(i, msg)));
  }
}

export async function createEngine(): Promise<Engine & PlanEngine> {
  const pool = new Pool(Math.max(1, Math.min(8, (navigator.hardwareConcurrency || 2) - 1)));
  // Wait until every worker answers, so a wasm load failure shows at start.
  await pool.all({ type: "gp_free" });
  let loaded: Promise<unknown> | null = null;
  const need = async () => {
    if (!loaded) throw new Error("Load price data first (Data panel).");
    await loaded;
  };

  return {
    async loadSeries(csv, signals = {}) {
      const msg = { type: "data", csv, signals: JSON.stringify(signals) };
      const all = pool.all(msg);
      loaded = all;
      try {
        const info = JSON.parse((await all)[0] as string);
        pool.init = msg;
        return info;
      } catch (e) {
        loaded = null;
        throw e;
      }
    },
    async leverage(input) {
      return JSON.parse(await pool.any({ type: "leverage", input: JSON.stringify(input) }));
    },
    async check(strategy) {
      if (!loaded) return;
      await loaded;
      await pool.any({ type: "check", strategy: JSON.stringify(strategy) });
    },
    async backtest(strategy, run) {
      await need();
      return JSON.parse(await pool.any({ type: "backtest", strategy: JSON.stringify(strategy), run: JSON.stringify(run) }));
    },
    async evaluate(strategy, run, spec) {
      await need();
      return JSON.parse(await pool.any({ type: "evaluate_full", strategy: JSON.stringify(strategy), run: JSON.stringify(run), spec: JSON.stringify(spec) }));
    },
    async optimise(spec, onGeneration: (s: Tell) => void, signal: AbortSignal): Promise<GpResult> {
      await need();
      const specJson = JSON.stringify(spec);
      let done = await pool.send<boolean>(0, { type: "gp_new", spec: specJson });
      try {
        while (!done) {
          if (signal.aborted) throw new Error("stopped");
          const trees: unknown[] = JSON.parse(await pool.send(0, { type: "gp_pending" }));
          const size = Math.ceil(trees.length / pool.size) || 1;
          const parts = await Promise.all(
            Array.from({ length: pool.size }, (_, i) => trees.slice(i * size, (i + 1) * size))
              .filter((part) => part.length)
              .map((part, i) => pool.send(i, { type: "evaluate", spec: specJson, strategies: JSON.stringify(part) })),
          );
          const fitness = parts.flatMap((p) => JSON.parse(p));
          const told = await pool.send<{ stats: string; done: boolean }>(0, { type: "gp_tell", fitness: JSON.stringify(fitness) });
          onGeneration(JSON.parse(told.stats));
          done = told.done;
        }
        return JSON.parse(await pool.send(0, { type: "gp_result", spec: specJson }));
      } catch (e) {
        // a stopped search keeps its state for gpLocate; a failed one is freed
        if (!signal.aborted) await pool.send(0, { type: "gp_free" }).catch(() => {});
        throw e;
      }
    },
    async gpSweep(strategy, steps, spec) {
      await need();
      const plan = JSON.parse(await pool.send(0, { type: "gp_sweep", strategy: JSON.stringify(strategy), steps: String(steps) }));
      if (!plan) return null;
      const specJson = JSON.stringify(spec);
      const trees = plan.trials.map((t: { strategy: unknown }) => t.strategy);
      const size = Math.ceil(trees.length / pool.size) || 1;
      const parts = await Promise.all(
        Array.from({ length: pool.size }, (_, i) => trees.slice(i * size, (i + 1) * size))
          .filter((part) => part.length)
          .map((part) => pool.any({ type: "evaluate", spec: specJson, strategies: JSON.stringify(part) })),
      );
      const fit: { objectives: (number | null)[]; members: (number | null)[] }[] = parts.flatMap((p) => JSON.parse(p as string));
      const ok = (v: number | null | undefined) => (v === null || v === undefined || v < -1e6 ? null : v);
      return {
        shape: plan.shape,
        numbers: plan.numbers,
        values: plan.values,
        trials: plan.trials.map((t: { number: number; value: number }, i: number) => ({
          number: t.number,
          value: t.value,
          score: ok(fit[i]?.objectives[0]),
          dd: ok(fit[i]?.objectives[1]),
          members: fit[i]?.members ?? [],
        })),
      };
    },
    async gpLocate(strategy) {
      return JSON.parse(await pool.send(0, { type: "gp_locate", strategy: JSON.stringify(strategy) }));
    },
    async gpTraining(spec) {
      await need();
      return JSON.parse(await pool.any({ type: "gp_training", spec: JSON.stringify(spec) }));
    },
    async holdout(run, spec = {}) {
      await need();
      return pool.any({ type: "holdout", run: JSON.stringify(run), spec: JSON.stringify(spec) });
    },
    async bench(strategy, run, spec, signal) {
      await need();
      return JSON.parse(await pool.any({ type: "bench", strategy: JSON.stringify(strategy), run: JSON.stringify(run), spec: JSON.stringify(spec) }, signal));
    },
    async cpcvSplit(spec, cpcv, only, signal) {
      await need();
      return pool.any({ type: "cpcv_split", spec: JSON.stringify(spec), cpcv: JSON.stringify(cpcv), only: String(only) }, signal);
    },
    async cpcvPaths(spec, cpcv, splits, extra) {
      await need();
      return JSON.parse(await pool.any({ type: "cpcv_paths", spec: JSON.stringify(spec), cpcv: JSON.stringify(cpcv), splits: `[${splits.join(",")}]`, extra: JSON.stringify(extra) }));
    },
    // Every worker draws the same futures from the spec (seeded) and builds and runs only its share of the paths.
    async planFutures(spec, signal) {
      await need();
      return JSON.parse(await pool.any({ type: "plan_futures", spec: JSON.stringify(spec) }, signal));
    },
    async runPlans(spec, plans, opts, n, signal) {
      await need();
      const workers = pool.spare(signal);
      const size = Math.ceil(n / workers.length);
      const msg = { type: "run_plans", spec: JSON.stringify(spec), plans: JSON.stringify(plans), opts: JSON.stringify(opts) };
      const parts = await Promise.all(
        Array.from({ length: Math.ceil(n / size) }, (_, k) => pool.send(workers[k], { ...msg, from: k * size, to: Math.min(n, (k + 1) * size) }, signal)),
      );
      return parts.flatMap((p) => JSON.parse(p) as PlanRow[]);
    },
    async planSummary(rows, spec) {
      return JSON.parse(await pool.any({ type: "plan_summary", rows: JSON.stringify(rows), spec: JSON.stringify(spec) }));
    },
    // The plan search's state lives on worker 0, which runs with a signal never use (`spare`).
    async searchStart(open, budget, seed) {
      await need();
      await pool.send(0, { type: "ps_new", open: JSON.stringify(open), budget: String(budget), seed: String(seed) });
    },
    async searchAsk() {
      return JSON.parse(await pool.send(0, { type: "ps_ask" }));
    },
    async searchTell(values) {
      await pool.send(0, { type: "ps_tell", values: JSON.stringify(values) });
    },
    async searchBest() {
      return JSON.parse(await pool.send(0, { type: "ps_best" }));
    },
    async applyOpen(target, open, values, start) {
      return JSON.parse(await pool.any({ type: "plan_apply", plan: JSON.stringify(target), open: JSON.stringify(open), values: JSON.stringify(values), start }));
    },
    async goalValue(goal, rows, plan, age, horizon) {
      const v: number = await pool.any({ type: "goal_value", goal: JSON.stringify(goal), rows: JSON.stringify(rows), plan: JSON.stringify(plan), age: String(age), horizon: String(horizon) });
      return Number.isFinite(v) ? v : null;
    },
    async depot(csv, format, asOf, basiszins, allowance, taxTypes, prices = {}) {
      return JSON.parse(
        await pool.any({ type: "depot", csv, format, asOf, basiszins: JSON.stringify(basiszins), allowance: String(allowance), taxTypes: JSON.stringify(taxTypes), prices: JSON.stringify(prices) }),
      );
    },
  };
}
