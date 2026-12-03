// Life plans (Plan view): a profile (salary, pension, home, events) and
// phases on a timeline, each holding a mix, today's weights or a saved
// strategy, on futures resampled from the loaded data, after German tax;
// optionally a goal and open numbers the search fills. The Rust core builds
// the futures and runs the plans (`plan.rs`); the paths are split across the
// worker pool. This module keeps its own store and does not import app.ts
// (app.ts routes the tools to it).
import { z } from "zod";
import { createStore } from "zustand/vanilla";
import type { StartLot } from "./app";
import type { Strategy } from "./tree";

export type Crisis = { name: string | null; asset: string; peak: string; trough: string; recovery: string | null; depth: number };
export type PlanInfo = { start_value: number; years: number; n_paths: number; sample: string; first: string; last: string; cash_rate: number; window_starts: string[] | null; curve_dates: string[]; crises?: Crisis[] };
export type PlanIncomeRow = { years_to_switch: number | null; switch_value: number | null; switch_tax: number | null; shortfall: number | null; years_to_shortfall: number | null; real_end_value: number | null; lasted: boolean };
export type PhaseRow = { name: string; years_to_start: number | null; value_at_start: number | null; tax_at_start: number | null };
export type PlanRow = {
  path: number;
  plan: string;
  liquidation_value: number | null;
  paid_in: number | null;
  tax_paid: number | null;
  n_trades: number;
  n_rebalances: number;
  max_drawdown: number | null;
  income: PlanIncomeRow | null;
  curve: (number | null)[] | null;
  home_value: number | null;
  years_to: (number | null)[];
  phases: PhaseRow[];
};
type Q<T> = { p10: T; p25: T; p50: T; p75: T; p90: T };
export type PhaseStart = { name: string; started: number; years_p10: number | null; years_p50: number | null; years_p90: number | null };
export type PlanSummaryRow = {
  plan: string;
  wealth_p5: number | null;
  wealth_p50: number | null;
  wealth_p95: number | null;
  real_wealth_p5: number | null;
  real_wealth_p50: number | null;
  real_wealth_p95: number | null;
  cagr_p50: number | null;
  max_dd_p50: number | null;
  tax_paid_p50: number | null;
  /** Share of paths on which the income started and was paid to the horizon. */
  p_lasts: number | null;
  curve: Q<(number | null)[]> | null;
  phases: PhaseStart[];
};
export type PlanSummary = { summary: PlanSummaryRow[]; survival: { plan: string; lasts_to: (number | null)[]; median_depletion_age: number | null }[] };
export type SearchBest = { values: number[] | null; value: number | null; told: number };

/** The worker pool's plan calls (engine.ts). */
export type PlanEngine = {
  planFutures(spec: object, signal?: AbortSignal): Promise<PlanInfo>;
  /** Rows of `plans` on all `n` paths, split across the workers; `signal` stops them. */
  runPlans(spec: object, plans: [string, object][], opts: object, n: number, signal?: AbortSignal): Promise<PlanRow[]>;
  planSummary(rows: PlanRow[], spec: object): Promise<PlanSummary>;
  /** The TPE search over open numbers (ask/tell, on one worker). */
  searchStart(open: Open[], budget: number, seed: number): Promise<void>;
  searchAsk(): Promise<number[][]>;
  searchTell(values: (number | null)[]): Promise<void>;
  searchBest(): Promise<SearchBest>;
  /** `target` with each open number set (a month open: months after `start`). */
  applyOpen(target: object, open: Open[], values: number[], start: string): Promise<object>;
  /** The goal on one plan's rows; null: not reached. */
  goalValue(goal: Goal, rows: PlanRow[], plan: object, age: number, horizon: number): Promise<number | null>;
};

/** A leveraged asset's 1x index (a loaded asset) and its annual financing rate by ISO date. */
export type PlanLever = { index: string; factor: number; financing: Map<string, number> };

/** What a plan needs from the app: the loaded data, the tax and cost settings, the saved strategies. */
export type PlanContext = {
  last: string;
  assets: string[];
  tax: { assets: Record<string, string>; basiszins: Record<string, number>; allowance: number; church?: number; personal_rate?: number };
  cost_bps: number;
  order_fee: number;
  strategies: Record<string, { strategy: Strategy; assets: string[] }>;
  /** The imported depot's lots on the loaded assets; null: none imported. */
  lots: StartLot[] | null;
  levered?: Record<string, PlanLever>;
};

const share = z.number().min(0).max(1);
const month = z.string().regex(/^\d{4}-\d{2}$/, "a month as YYYY-MM");
const trigger = z.union([
  z.object({ date: month }).strict(),
  z.object({ capital: z.number().min(0).describe("value after tax in today's money") }).strict(),
  z.object({ event: z.string().describe("salary_end, pension_start, home_sale or one of `events`") }).strict(),
]);
const shift = z.union([z.enum(["now", "contributions"]), z.object({ gradual: z.object({ months: z.number().int().min(1).max(120) }) })]);
// The core's "today's weights" is not offered: from cash it would hold nothing, and from_depot starts from the lots anyway.
const holding = z.union([
  z.object({ mix: z.record(z.string(), share).describe("weights of loaded assets, summing to at most 1 (the rest stays cash); empty: 100% of the first asset") }).strict(),
  z.object({ strategy: z.string().describe("a saved strategy's name (save_strategy)") }).strict(),
]);
export const phaseSchema = z.object({
  name: z.string().min(1).max(40),
  start: trigger.nullable().describe("null for the first phase; later ones start at a month, a capital or an event, after the one before"),
  holding,
  shift: shift.describe("now: rebalance at once; gradual: in monthly steps; contributions: never sell, new money buys what is below target"),
  withdraw: z.number().min(0).nullable().describe("monthly need in today's money paid from the depot from here on (the pension deducted); saving stops"),
  savings: z.number().min(0).nullable().describe("monthly saving from here on; null: unchanged"),
});
export type Phase = z.infer<typeof phaseSchema>;
const goalSchema = z.union([
  z.object({ monthly_income: z.object({ net: z.number().min(0), confidence: share, to_age: z.number().min(0).max(120) }) }).describe("earliest that `net` a month (the withdrawing phase's need) lasts to `to_age` on `confidence` of the futures"),
  z.object({ amount: z.object({ value: z.number().min(0), confidence: share }) }).describe("earliest the depot's value before tax reaches `value` (money of the day) on `confidence` of the futures"),
  z.object({ wealth: z.object({ years: z.number().min(1), quantile: share }) }).describe("most wealth after tax (with the home) at the horizon, at the quantile"),
  z.object({ withdrawal: z.object({ confidence: share, to_age: z.number().min(0).max(120) }) }).describe("the highest need of the withdrawing phase lasting to `to_age`"),
]);
export type Goal = z.infer<typeof goalSchema>;
export const openSchema = z.object({
  path: z.string().startsWith("/").describe("JSON pointer into the plan settings, e.g. /phases/1/start/capital, /monthly_savings, /phases/0/holding/mix/world"),
  lo: z.number(),
  hi: z.number(),
  integer: z.boolean().optional(),
  month: z.boolean().optional().describe("the number is months after the start, written as YYYY-MM (for a phase's start date)"),
});
export type Open = z.infer<typeof openSchema>;

export const planForm = z.object({
  capital: z.number().min(0).describe("start capital (cash) today; with from_depot the cash beside the depot"),
  from_depot: z.boolean().describe("start from the imported depot (Depot view): its lots with their cost, so selling them pays the tax on their gains"),
  years: z.number().int().min(1).max(70).describe("horizon in years"),
  born: month.describe("birth month, for ages"),
  life_expectancy: z.number().min(50).max(120),
  reserve: z.number().min(0).describe("Notgroschen: part of the capital kept in cash outside the depot, never spent"),
  monthly_savings: z.number().min(0).describe("saved each month (without a salary)"),
  inflation: z.number().min(-0.05).max(0.2).describe("grows needs, capitals and spending"),
  salary: z
    .object({ net_monthly: z.number().min(0), spending_monthly: z.number().min(0), until: month, growth: z.number().min(-0.1).max(0.2) })
    .nullable()
    .describe("net salary until `until`; what is left after spending is saved; afterwards the depot pays the spending less the pension"),
  pension: z
    .object({
      net_monthly: z.number().min(0).nullable().describe("the net pension if known; null: from the points"),
      points: z.number().min(0).describe("Entgeltpunkte so far"),
      points_per_year: z.number().min(0).max(3),
      start: month,
      regular_start: month.nullable().describe("the start without Abschlag; null: `start`"),
      growth: z.number().min(-0.05).max(0.1).describe("Rentenanpassung every 1 July"),
    })
    .nullable(),
  home: z.object({ value: z.number().min(0), growth: z.number().min(-0.1).max(0.2), sale: month.nullable(), sale_cost: share }).nullable(),
  events: z.record(z.string(), month).describe("named months phases can start at"),
  phases: z.array(phaseSchema).min(1).max(8),
  goal: goalSchema.nullable(),
  open: z.array(openSchema).max(12).describe("numbers the search fills"),
  scenario: z
    .union([
      z.enum(["historical", "neutral", "rolling"]),
      z.record(z.string(), z.number().min(-0.5).max(0.5)),
      z.object({ mu: z.record(z.string(), z.number().min(-0.5).max(0.5)), sigma: z.record(z.string(), z.number().gt(0).max(2)) }).strict(),
    ])
    .describe(
      "historical: resampled returns as they were; neutral: equity 5.5%, gold and crypto 2.5% a year (log); rolling: every window of the real history; {asset: annual log return}; or {mu: {asset: annual log return}, sigma: {asset: annual volatility}}: the same swings scaled to sigma, shifted to mu",
    ),
  crisis: z
    .object({ peak: z.string().regex(/^\d{4}-\d{2}-\d{2}$/).describe("a crisis's peak date from the futures' crises"), at: month.nullable().describe("the month it strikes; null: at the start") })
    .nullable()
    .describe("a historical crash put into every future at a bad moment (stress test); not with rolling windows"),
  paths: z.number().int().min(10).max(2000),
  seed: z.number().int().min(0),
});
export type PlanForm = z.infer<typeof planForm>;

export const DEFAULT_PLAN: PlanForm = {
  capital: 100_000,
  from_depot: false,
  years: 30,
  born: "1985-01",
  life_expectancy: 90,
  reserve: 10_000,
  monthly_savings: 500,
  inflation: 0.02,
  salary: null,
  pension: null,
  home: null,
  events: {},
  phases: [
    { name: "Build", start: null, holding: { mix: {} }, shift: "now", withdraw: null, savings: null },
    { name: "Live off it", start: { capital: 600_000 }, holding: { mix: {} }, shift: "now", withdraw: 2_000, savings: null },
  ],
  goal: null,
  open: [],
  scenario: "historical",
  crisis: null,
  paths: 200,
  seed: 0,
};

export type PlanResult = { key: string; info: PlanInfo; summary: PlanSummary; ages: number[]; inflation: number; age: number };
export type PlanSearchResult = {
  key: string;
  goal: Goal;
  open: Open[];
  values: number[];
  /** The plan settings with the found numbers. */
  form: PlanForm;
  value_search: number | null;
  value_fresh: number | null;
  told: number;
};
export type PlanState = {
  form: PlanForm;
  result: PlanResult | null;
  withdrawal: { key: string; confidence: number; monthly_net: number } | null;
  search: PlanSearchResult | null;
  busy: string | null;
  progress?: { done: number; of: number } | null;
};

// The plan form survives a reload (this browser only); a stored form that no longer parses is dropped.
const PLAN_KEY = "quantifynance.plan";
function storedForm(): PlanForm {
  try {
    const f = planForm.safeParse(JSON.parse(localStorage.getItem(PLAN_KEY) ?? "null"));
    return f.success ? f.data : DEFAULT_PLAN;
  } catch {
    return DEFAULT_PLAN;
  }
}
export const planStore = createStore<PlanState>(() => ({ form: storedForm(), result: null, withdrawal: null, search: null, busy: null }));
planStore.subscribe((st, prev) => {
  if (st.form === prev.form) return;
  try {
    localStorage.setItem(PLAN_KEY, JSON.stringify(st.form));
  } catch {
    /* not kept */
  }
});

let engine: PlanEngine | null = null;
export function setPlanEngine(e: PlanEngine) {
  engine = e;
}
function needEngine() {
  if (!engine) throw new Error("The calculation engine is still loading.");
  return engine;
}

/** Years (fractional) between two "YYYY-MM[-DD]" dates. */
function yearsBetween(a: string, b: string) {
  const m = (d: string) => Number(d.slice(0, 4)) * 12 + Number(d.slice(5, 7)) - 1 + (Number(d.slice(8, 10) || 1) - 1) / 31;
  return (m(b) - m(a)) / 12;
}

/** Age at the data's last day (the futures start), to a tenth of a year. */
export const ageToday = (f: PlanForm, ctx: Pick<PlanContext, "last">) => Math.floor(yearsBetween(f.born, ctx.last) * 10) / 10;

function mixOf(mix: Record<string, number>, name: string, ctx: PlanContext): Record<string, number> {
  const w = Object.fromEntries(Object.entries(mix).filter(([, x]) => x > 0));
  const unknown = Object.keys(w).filter((a) => !ctx.assets.includes(a));
  if (unknown.length) throw new Error(`Phase ${name}: not in the loaded data: ${unknown.join(", ")}`);
  const sum = Object.values(w).reduce((a, b) => a + b, 0);
  if (sum > 1 + 1e-9) throw new Error(`Phase ${name}: the weights add up to ${Math.round(sum * 100)}%; at most 100%.`);
  return Object.keys(w).length ? w : { [ctx.assets[0]]: 1 };
}

function savedStrategy(name: string, phase: string, ctx: PlanContext) {
  const s = ctx.strategies[name];
  if (!s) throw new Error(`Phase ${phase}: no saved strategy named "${name}"; saved: ${Object.keys(ctx.strategies).join("; ") || "none"}`);
  const missing = s.assets.filter((a) => !ctx.assets.includes(a));
  if (missing.length) throw new Error(`Phase ${phase}: strategy ${name} holds ${missing.join(", ")}, not in the loaded data`);
  return s;
}

/** The assets a phase holds. */
function phaseAssets(p: Phase, ctx: PlanContext): string[] {
  if ("strategy" in p.holding) return savedStrategy(p.holding.strategy, p.name, ctx).assets;
  return Object.keys(mixOf(p.holding.mix, p.name, ctx));
}

function startLots(f: PlanForm, ctx: PlanContext) {
  if (!f.from_depot) return [];
  if (!ctx.lots?.length) throw new Error("Import a broker export first (Depot) to start the plan from it.");
  return ctx.lots;
}

export function planSpec(f: PlanForm, ctx: PlanContext) {
  const lots = startLots(f, ctx);
  const used = new Set([...f.phases.flatMap((p) => phaseAssets(p, ctx)), ...lots.map((l) => l.asset)]);
  const assets = ctx.assets.filter((a) => used.has(a));
  return {
    capital: f.capital,
    years: f.years,
    assets: assets.length ? assets : [ctx.assets[0]],
    paths: f.paths,
    seed: f.seed,
    scenario: f.scenario === "rolling" ? "historical" : f.scenario,
    ...(f.scenario === "rolling" ? { rolling_step: 21 } : {}),
    ...(f.crisis ? { crisis: f.crisis } : {}),
    ...(lots.length ? { lots } : {}),
    cost_bps: ctx.cost_bps,
    tax: ctx.tax,
    ...leverSpec(assets.length ? assets : [ctx.assets[0]], ctx.levered ?? {}),
  };
}

/** The core's `levered` and `financing` (PlanSpec) for the plan's leveraged assets. */
function leverSpec(assets: string[], levered: Record<string, PlanLever>) {
  const held = assets.filter((a) => levered[a]);
  if (!held.length) return {};
  return {
    levered: Object.fromEntries(held.map((a) => [a, { index: levered[a].index, factor: levered[a].factor }])),
    financing: Object.fromEntries(
      held.map((a) => {
        const rows = [...levered[a].financing].filter(([, r]) => Number.isFinite(r)).sort((x, y) => (x[0] < y[0] ? -1 : 1));
        return [a, { dates: rows.map(([d]) => d), rate: rows.map(([, r]) => r) }];
      }),
    ),
  };
}

/** The core `Plan` (plan.rs) of the form. */
export function planOf(f: PlanForm, ctx: PlanContext) {
  if (f.reserve > f.capital) throw new Error(`The Notgroschen (${f.reserve}) is more than the start capital (${f.capital}).`);
  const phases = f.phases.map((p, k) => {
    if (k === 0 && p.start) throw new Error(`The first phase (${p.name}) starts at once: clear its start.`);
    if (k > 0 && !p.start) throw new Error(`Phase ${p.name}: set when it starts (a month, a capital or an event).`);
    const holding = "strategy" in p.holding ? { rule: { tree: savedStrategy(p.holding.strategy, p.name, ctx).strategy } } : { mix: mixOf(p.holding.mix, p.name, ctx) };
    return {
      name: p.name,
      ...(p.start ? { start: p.start } : {}),
      holding,
      shift: p.shift,
      ...(p.withdraw !== null ? { withdraw: p.withdraw } : {}),
      ...(p.savings !== null ? { savings: p.savings } : {}),
    };
  });
  const pension = f.pension && {
    points: f.pension.points,
    points_per_year: f.pension.points_per_year,
    start: f.pension.start,
    growth: f.pension.growth,
    ...(f.pension.regular_start ? { regular_start: f.pension.regular_start } : {}),
    ...(f.pension.net_monthly !== null ? { net_monthly: f.pension.net_monthly } : {}),
  };
  const home = f.home && { value: f.home.value, growth: f.home.growth, sale_cost: f.home.sale_cost, ...(f.home.sale ? { sale: f.home.sale } : {}) };
  return {
    ...(f.salary ? {} : { monthly_savings: f.monthly_savings }),
    reserve: f.reserve,
    inflation: f.inflation,
    phases,
    profile: { born: f.born, life_expectancy: f.life_expectancy, events: f.events, ...(f.salary ? { salary: f.salary } : {}), ...(pension ? { pension } : {}), ...(home ? { home } : {}) },
  };
}

/** Whether the plan pays out of the depot at some point (the survival figures). */
const hasIncome = (f: PlanForm) => !!f.salary || f.phases.some((p) => p.withdraw !== null);

/** Ages to report survival for: every five years up to the horizon, and the horizon. */
export function survivalAges(age: number, years: number): number[] {
  const end = Math.floor(age + years);
  const out = [];
  for (let a = Math.ceil((age + 1) / 5) * 5; a < end; a += 5) out.push(a);
  return [...out, end];
}

export const planKey = (f: PlanForm, ctx: PlanContext) => JSON.stringify([{ ...f, goal: null, open: [] }, ctx]);
/** A found withdrawal holds for everything but the need it replaces. */
export const withdrawalKey = (f: PlanForm, ctx: PlanContext) => planKey({ ...f, phases: f.phases.map((p) => (p.withdraw !== null ? { ...p, withdraw: 0 } : p)) }, ctx);
export const searchKey = (f: PlanForm, ctx: PlanContext) => JSON.stringify([f, ctx]);

export function setPlan(patch: Partial<PlanForm>) {
  planStore.setState((s) => ({ form: { ...s.form, ...patch } }));
  return describeForm(planStore.getState().form);
}

const eur = (x: number | null | undefined) => (x === null || x === undefined ? "n/a" : `${Math.round(x).toLocaleString("en-GB")}`);
const pc = (x: number | null | undefined) => (x === null || x === undefined ? "n/a" : `${Math.round(x * 100)}%`);

export function describeHolding(h: Phase["holding"]) {
  if ("strategy" in h) return `strategy ${h.strategy}`;
  const w = Object.entries(h.mix).filter(([, x]) => x > 0);
  return w.length ? w.map(([a, x]) => `${a} ${Math.round(x * 100)}%`).join(", ") : "100% of the first asset";
}

export function describeStart(s: Phase["start"]) {
  if (!s) return "at once";
  if ("date" in s) return `from ${s.date}`;
  if ("capital" in s) return `once ${eur(s.capital)} after tax is reached`;
  return `at ${s.event.replace(/_/g, " ")}`;
}

export function describeForm(f: PlanForm) {
  const phases = f.phases
    .map((p) => `${p.name} (${describeStart(p.start)}: ${describeHolding(p.holding)}${p.withdraw !== null ? `, ${eur(p.withdraw)} a month out` : ""}${p.savings !== null ? `, saving ${eur(p.savings)}` : ""})`)
    .join(" → ");
  const salary = f.salary ? `, salary ${eur(f.salary.net_monthly)} net until ${f.salary.until} spending ${eur(f.salary.spending_monthly)}` : `, saving ${eur(f.monthly_savings)} a month`;
  const pen = f.pension ? `, pension from ${f.pension.start} (${f.pension.net_monthly !== null ? `${eur(f.pension.net_monthly)} net` : `${f.pension.points} points`})` : "";
  const home = f.home ? `, home ${eur(f.home.value)}${f.home.sale ? ` sold ${f.home.sale}` : ""}` : "";
  const crash = f.crisis ? `, the crash from ${f.crisis.peak} ${f.crisis.at ? `in ${f.crisis.at}` : "at the start"}` : "";
  return `Plan: ${eur(f.capital)}${f.from_depot ? " cash and the imported depot" : ""} (born ${f.born})${f.reserve ? `, ${eur(f.reserve)} kept as Notgroschen` : ""}${salary}${pen}${home}; ${phases}; ${f.years} years, scenario ${typeof f.scenario === "string" ? f.scenario : JSON.stringify(f.scenario)}${crash}, ${f.paths} paths`;
}

function runOptions(f: PlanForm, ctx: PlanContext, curves = false) {
  const amount = f.goal && "amount" in f.goal ? [f.goal.amount.value] : [];
  return { order_fee: ctx.order_fee, curves, hit_levels: amount };
}

/** Runs the plan on its futures and keeps the summary. */
export async function runPlan(ctx: PlanContext, signal?: AbortSignal): Promise<string> {
  const f = planStore.getState().form;
  const spec = planSpec(f, ctx);
  const plan = planOf(f, ctx);
  planStore.setState({ busy: "run" });
  try {
    const e = needEngine();
    const info = await e.planFutures(spec, signal);
    const rows = await e.runPlans(spec, [["plan", plan]], runOptions(f, ctx, true), info.n_paths, signal);
    const age = ageToday(f, ctx);
    const ages = hasIncome(f) ? survivalAges(age, f.years) : [];
    const summary = await e.planSummary(rows, { start_value: info.start_value, years: info.years, benchmark: "", inflation: f.inflation, ...(ages.length ? { age, ages } : {}) });
    planStore.setState({ result: { key: planKey(f, ctx), info, summary, ages, inflation: f.inflation, age } });
    return describeResult(planStore.getState().result!);
  } finally {
    planStore.setState({ busy: null });
  }
}

export function describeResult(r: PlanResult) {
  const s = r.summary.summary[0];
  const sv = r.summary.survival[0];
  const lasts = sv ? `; money lasts to age ${r.ages.at(-1)} in ${pc(sv.lasts_to.at(-1))} of the futures, median age it runs out ${sv.median_depletion_age === null ? `after ${r.ages.at(-1)}` : sv.median_depletion_age.toFixed(1)}` : "";
  const phases = (s.phases ?? [])
    .slice(1)
    .map((p) => `${p.name} starts in ${pc(p.started)} of the futures${p.years_p50 !== null ? `, median after ${p.years_p50.toFixed(1)} years` : ""}`)
    .join("; ");
  return `${r.info.n_paths} futures of ${r.info.years} years (sample ${r.info.sample}): value after tax at the end P5 ${eur(s.wealth_p5)}, median ${eur(s.wealth_p50)}, P95 ${eur(s.wealth_p95)}; in today's money median ${eur(s.real_wealth_p50)}${s.p_lasts !== null ? `; the income lasted in ${pc(s.p_lasts)}` : ""}${lasts}${phases ? `; ${phases}` : ""}`;
}

/** The share of paths on which the income starts and is paid to the horizon (the core's `IncomeRow::lasted`). */
export function lastingShare(rows: PlanRow[]) {
  return rows.filter((r) => r.income?.lasted).length / rows.length;
}

const withdrawingPhase = (f: PlanForm) => f.phases.findIndex((p) => p.withdraw !== null);

/** The form's phases with the withdrawing phase's need set to `m`. */
export const withWithdrawal = (f: PlanForm, m: number): Pick<PlanForm, "phases"> => ({ phases: f.phases.map((p, i) => (i === withdrawingPhase(f) ? { ...p, withdraw: m } : p)) });

/**
 * The highest monthly need (today's money) of the first withdrawing phase
 * that `confidence` of the futures pay: the bisection of the core's
 * `sustainable_withdrawal` (0, then an upper bound doubled from start / 12,
 * to 10 EUR), with each step's paths split across the workers.
 */
export async function findWithdrawal(ctx: PlanContext, confidence: number, onStep?: (lo: number, hi: number) => void): Promise<number> {
  const f = planStore.getState().form;
  if (withdrawingPhase(f) < 0) throw new Error("Give a phase a monthly need first: the withdrawal is searched for it.");
  const spec = planSpec(f, ctx);
  const e = needEngine();
  planStore.setState({ busy: "withdrawal" });
  try {
    const info = await e.planFutures(spec);
    const lasts = async (m: number) => {
      const plan = planOf({ ...f, ...withWithdrawal(f, m) }, ctx);
      return lastingShare(await e.runPlans(spec, [["p", plan]], { order_fee: ctx.order_fee }, info.n_paths)) >= confidence;
    };
    let [lo, hi] = [0, Math.max(info.start_value, 1) / 12];
    if (!(await lasts(lo))) return 0;
    for (let i = 0; i < 60 && (await lasts(hi)); i++) [lo, hi] = [hi, 2 * hi];
    while (hi - lo > 10) {
      onStep?.(lo, hi);
      const mid = (lo + hi) / 2;
      if (await lasts(mid)) lo = mid;
      else hi = mid;
    }
    const m = Math.floor(lo / 10) * 10;
    planStore.setState({ withdrawal: { key: withdrawalKey(f, ctx), confidence, monthly_net: m } });
    return m;
  } finally {
    planStore.setState({ busy: null });
  }
}

/** A goal value in words: years for the "earliest" goals, EUR otherwise. */
export function describeGoalValue(goal: Goal, v: number | null) {
  if (v === null) return "not reached";
  if ("monthly_income" in goal || "amount" in goal) return `after ${(-v).toFixed(1)} years`;
  if ("withdrawal" in goal) return `${eur(v)} a month`;
  return eur(v);
}

/**
 * Searches the form's open numbers for its goal: the TPE study asks batches,
 * each candidate runs on the futures of the plan's seed; the best is then run
 * on fresh futures (seed + 1), and both figures are kept. `apply` writes the
 * found numbers into the form.
 */
export async function searchPlan(ctx: PlanContext, budget: number, apply: boolean, signal?: AbortSignal): Promise<string> {
  const f = planStore.getState().form;
  const goal = f.goal;
  if (!goal) throw new Error("Set a goal first (set_plan goal).");
  if (!f.open.length) throw new Error("Mark at least one open number for the search (set_plan open).");
  if ("wealth" in goal && goal.wealth.years !== f.years) throw new Error(`The wealth goal is at ${goal.wealth.years} years: set the horizon to that.`);
  if (("monthly_income" in goal || "withdrawal" in goal) && withdrawingPhase(f) < 0) throw new Error("This goal needs a phase that withdraws.");
  // Fresh futures are a new seed: rolling windows are the same whatever the seed.
  if (f.scenario === "rolling") throw new Error("The search checks its best on fresh resampled futures; rolling windows are the same every time. Pick another scenario for the search.");
  const toAge = "monthly_income" in goal ? goal.monthly_income.to_age : "withdrawal" in goal ? goal.withdrawal.to_age : null;
  const need = toAge === null ? 0 : Math.ceil(toAge - ageToday(f, ctx));
  if (need > f.years) throw new Error(`The goal lasts to age ${toAge}: set the horizon to at least ${need} years (now ${f.years}).`);
  const target = "monthly_income" in goal ? { ...f, ...withWithdrawal(f, goal.monthly_income.net) } : f;
  const e = needEngine();
  const spec = planSpec(f, ctx);
  const age = ageToday(f, ctx);
  const opts = runOptions(f, ctx);
  planStore.setState({ busy: "search", progress: { done: 0, of: budget } });
  try {
    const info = await e.planFutures(spec, signal);
    // One candidate's goal on the given futures; settings the core rejects fail.
    const value = async (form: PlanForm, s: typeof spec) => {
      try {
        const plan = planOf(form, ctx);
        const rows = await e.runPlans(s, [["p", plan]], opts, info.n_paths, signal);
        return await e.goalValue(goal, rows, plan, age, f.years);
      } catch (err) {
        if (signal?.aborted) throw err;
        return null;
      }
    };
    await e.searchStart(f.open, budget, f.seed);
    for (let done = 0; ; ) {
      signal?.throwIfAborted();
      const batch = await e.searchAsk();
      if (!batch.length) break;
      const values: (number | null)[] = [];
      for (const x of batch) {
        const form = planForm.parse(await e.applyOpen(target, f.open, x, info.first));
        values.push(await value(form, spec));
        planStore.setState({ progress: { done: ++done, of: budget } });
      }
      await e.searchTell(values);
    }
    const best = await e.searchBest();
    if (!best.values) throw new Error(`No candidate reached the goal (${best.told} tried). Widen the ranges or the goal.`);
    const form = planForm.parse(await e.applyOpen(target, f.open, best.values, info.first));
    const fresh = await value(form, { ...spec, seed: f.seed + 1 });
    planStore.setState({ search: { key: searchKey(f, ctx), goal, open: f.open, values: best.values, form, value_search: best.value, value_fresh: fresh, told: best.told } });
    if (apply) applySearch();
    const numbers = f.open.map((o, i) => `${o.path} = ${o.month ? `${best.values![i]} months on` : Math.round(best.values![i] * 1000) / 1000}`).join(", ");
    return `Searched ${best.told} candidates: ${numbers}; goal ${describeGoalValue(goal, best.value)} on the search's futures, ${describeGoalValue(goal, fresh)} on fresh ones${apply ? "; applied to the plan" : ""}`;
  } finally {
    planStore.setState({ busy: null, progress: null });
  }
}

/** Writes the last search's numbers into the form (its goal and open numbers stay). */
export function applySearch() {
  const r = planStore.getState().search;
  if (!r) throw new Error("No plan search to apply.");
  planStore.setState((s) => ({ form: { ...r.form, goal: s.form.goal, open: s.form.open } }));
}
