// App state and the tool registry: every user action is a tool with a zod
// schema, called the same way by the buttons and (later) by an agent, and
// logged. React only renders the store.
import { z } from "zod";
import { createStore } from "zustand/vanilla";
import { demoCsv, DEMO_TAX } from "./demo";
import {
  asOf,
  buildCsv,
  catalog,
  coins,
  fetchPair,
  fromCsv,
  iso,
  pairFile,
  pairLabel,
  pickPair,
  rateFile,
  readPriceFile,
  REFERENCE,
  splitCsv,
  TERMS,
  toCsv,
  type Column,
  type Currency,
  type Fetch,
  type Series,
} from "./sources";
import { applySearch, describeForm, findWithdrawal, planForm, planStore, runPlan, searchPlan, setPlan, withWithdrawal, type PlanContext, type PlanLever } from "./plan";
import { openLibrary, type SavedStrategy } from "./library";
import { appendArchive, EMPTY_ARCHIVE, locatedText, sweepText, noWinner, regionsText, sensitivity, sensitivityText, type Archive, type Located, type RegionComponent, type Sweep, type ShapeRegion, type Stage2, type TellArchive } from "./regions";
import { browserFiles, rememberedFolder, type Files } from "./storage";
import { addBlock, blockSchema, board as canvasBoard, boardSchema, canvasStore, deleteBoard, importBoard, newBoard, openBoard, outline, removeBlock, renameBoard, setBoard, updateBlock, type BlockInput } from "./canvas";
import CANVAS_DOC from "../public/canvas.md?raw";

/** The app's own figures that canvas_figure copies onto a board. */
export const FIGURE_SOURCES: Record<string, string> = {
  "evaluation.value": "Value over time: rule vs buy and hold",
  "evaluation.drawdown": "Drawdown: rule vs buy and hold",
  "evaluation.years": "Calendar-year returns",
  "evaluation.kpis": "Key figures of the evaluation",
  "plan.fan": "Plan: value over the futures (P10–P90)",
  "search.front": "Search: best trade-offs found",
  "data.prices": "Loaded prices, indexed to 100",
};

import { describe as describeRule, dropOn, getAt, hasOpen, hasOpenBranch, label as nodeLabel, removeAt, replaceAt, setField, templates, typeOf, type Node, type Path, type Strategy } from "./tree";

export type SeriesInfo = { assets: string[]; bars: number; first: string; last: string; cash_rate: boolean };
export type Metrics = { cagr: number | null; sharpe: number | null; sortino: number | null; max_drawdown: number | null; calmar: number | null; irr: number | null };
export type BacktestResult = {
  dates: string[];
  equity: (number | null)[];
  liquidation_value: number | null;
  total_tax: number | null;
  n_trades: number;
  n_rebalances: number;
  metrics: Metrics;
};
/**
 * `mode`: german (default), none, or flat (`flat_rate` on every realised gain and income, no German rules).
 * `church`: Kirchensteuer 0.08 or 0.09; `personal_rate`: income tax incl. Soli on private sales (default 0.42 × 1.055).
 */
export type TaxSpec = { assets: Record<string, string>; basiszins: Record<string, number>; allowance: number; church?: number; personal_rate?: number; mode?: TaxMode; flat_rate?: number };
export type TaxMode = "german" | "none" | "flat";
export const TAX_MODES: Record<TaxMode, string> = { german: "German private investor", none: "No tax", flat: "Flat rate on gains and income" };

/** The run's tax in a few words, e.g. "German tax", "no tax", "20% flat tax". */
export function taxLabel(t: TaxSpec): string {
  return t.mode === "none" ? "no tax" : t.mode === "flat" ? `${+((t.flat_rate ?? 0) * 100).toFixed(1)}% flat tax` : "German tax";
}
/** Start capital, then a monthly amount (> 0 saved, < 0 withdrawn) growing yearly by `growth`; `dated`: [date, amount] (a depot's purchases). */
/** A depot lot to start from: its value at the window start and what it cost (Rust `StartLot`). */
export type StartLot = { asset: string; bought: string; value: number; cost: number };
/** `initial` is the cash when `lots` are given. */
/** `steps`: from each date on, the monthly amount changes by this much (a pension starting later). */
export type Flows = { initial: number; monthly: number; growth: number; dated?: [string, number][]; steps?: [string, number][]; lots?: StartLot[] };
/** Cash plus the value of the start lots. */
export const startCapital = (f: Flows) => f.initial + (f.lots ?? []).reduce((t, l) => t + l.value, 0);
export const NO_FLOWS: Flows = { initial: 100_000, monthly: 0, growth: 0 };
export type RunSpec = { start?: string; end?: string; cost_bps: number; order_fee: number; tax: TaxSpec; flows?: Flows };
/** How the objective over the training set becomes one score per rule. */
export type Aggregate = "median" | "p25" | "p10" | "worst";
/** Rust `bench::BenchSpec`; omitted fields take its defaults. `split` overrides the automatic holdout. */
export type BenchSpec = { split?: string; benchmark?: string; objective?: Objective; train_boot?: number; n_boot?: number; n_synthetic?: number; folds?: number; synthetic?: unknown[]; crisis_threshold?: number };
export type GpSpec = {
  run: RunSpec;
  grammar: { assets: string[]; kinds?: string[]; max_depth: number };
  population: number;
  generations: number;
  objective: "cagr" | "sharpe" | "calmar";
  aggregate: Aggregate;
  bench?: BenchSpec;
  seed: number;
  /** A tree with open parts: the search fills and tunes only those. */
  template?: Strategy;
  /** Trial Sharpes of earlier searches against the same holdout, for the deflated Sharpe. */
  earlier_sharpes?: number[];
  /** Stage 2 after the generations: shapes tuned (0: none), trials each, how their numbers are drawn. */
  shapes?: number;
  stage2_budget?: number;
  sampling?: "adaptive" | "uniform";
  step?: number | Record<string, number> | null;
  robust?: { radius?: number; neighbours?: number; delta?: number | null };
};
export type GenStats = { generation: number; best: number | null; front_size: number; evaluated: number; done: boolean; stage?: 1 | 2; jittered?: number };
/** One round's `tell`: its stats plus what the archive and regions gained. */
export type Tell = GenStats & Partial<TellArchive>;
export type GpResult = {
  front: { strategy: Strategy; objectives: (number | null)[]; sharpe: number | null }[];
  best: Strategy;
  deflated_sharpe: number | null;
  n_evaluated: number;
  /** First holdout date. */
  split: string | null;
  /** Over the pick and up to 500 distinct rules of every generation on the training years (`overfit_trials` in all). */
  pbo: number | null;
  spa_pvalue: number | null;
  overfit_trials: number;
  /** Runs per rule in the training set. */
  training_runs: number;
  regions?: ShapeRegion[];
  /** Net Sharpe of every valid tree of this search. */
  sharpes: number[];
};
export type BenchKpis = { cagr: number | null; all_tax: number | null; sharpe: number | null; max_drawdown: number | null; calmar: number | null };
export type Dist = { median: number | null; p25: number | null; p10: number | null; worst: number | null; share_losing: number | null; n: number };
/** Rust `bench::BenchReport`: the rule over every part of the test bench. */
export type BenchReport = {
  from: string;
  to: string;
  split: string;
  benchmark: string;
  objective: Objective;
  horizon_years: number;
  holdout: { strategy: BenchKpis; benchmark: BenchKpis };
  periods: { from: string; to: string; strategy: BenchKpis; benchmark: BenchKpis }[];
  starts: Dist;
  /** Growth of 100 month by month after each rolling start: quantiles over the starts, buy and hold's median. */
  fan: { years: number[]; worst: number[]; p25: number[]; median: number[]; p75: number[]; best: number[]; benchmark_median: number[]; n: number };
  boot: Dist;
  crises: {
    name: string | null;
    peak: string;
    trough: string;
    recovery: string | null;
    depth: number | null;
    strategy_drawdown: number | null;
    strategy_return: number | null;
    benchmark_drawdown: number | null;
    benchmark_return: number | null;
  }[];
  synthetic: [string, Dist][];
  sensitivity: [string, BenchKpis][];
  deflated_sharpe: number | null;
};
export type TestRun = { name: string; cagr: number | null; sharpe: number | null; max_drawdown: number | null };
/** Combinatorial purged cross-validation of the search over the training years (groups blocks, 2 tested per split). */
export type Cpcv = { groups: number; test_groups: number };
/**
 * "Test the search": per split the search rerun on the other blocks and its pick on the tested ones; the
 * paths join the tested blocks into complete histories ("chosen" first, then buy and hold of each asset).
 */
export type CpcvResult = {
  from: string;
  to: string;
  groups: number;
  paths: { path: number; splits: number[]; runs: TestRun[] }[];
  splits: { split: number; test: number[]; best: Strategy; train_score: number | null; n_evaluated: number }[];
};
export type Position = { security: string; shares: number; price: number; value: number; cost: number; taxable_gain: number; tax_if_sold_now: number; weight: number };
export type DepotLot = { security: string; bought: string; shares: number; cost_ps: number; vorab_ps: number; price: number; value: number; taxable_gain: number };
export type DepotReport = {
  as_of: string;
  cash: number;
  positions: Position[];
  lots: DepotLot[];
  tax_check: { year: number; broker: number; ledger: number; difference: number }[];
  securities: { security: string; name: string; tax_type: string; note: string }[];
  /** Securities valued at market prices from loaded files, the rest at their last trade price. */
  priced?: string[];
  transactions: { date: string; kind: string; security: string; name: string; shares: number; price: number; gross: number; fee: number; tax: number; cash: number }[];
};

export type Year = {
  year: number;
  return: number | null;
  tax?: number | null;
  paid_in?: number | null;
  withdrawn?: number | null;
  realized_gain?: number | null;
  vorabpauschale?: number | null;
  allowance_used?: number | null;
  loss_pot?: number | null;
};
/** A trade of the run; sales carry the gain and tax the ledger booked. */
export type Trade = { date: string; asset: string; shares: number; price: number; fee: number; gain: number | null; tax: number | null };
/** Every start year of the data: did the money last `years` with this rule and these withdrawals? */
export type Survival = { years: number; key: string; rows: { start: string; end: string; lasted: boolean; ran_out: string | null; value: number | null }[] };
export type Rolling = { years: number; windows: number; worst: number | null; median: number | null; best: number | null; share_losing: number | null };
export type EvalSide = BacktestResult & {
  drawdown: (number | null)[];
  exposure: (number | null)[];
  volatility: number | null;
  time_in_market: number | null;
  best_12m: number | null;
  worst_12m: number | null;
  years: Year[];
  trades: Trade[];
  trades_total: number;
  rolling: Rolling[];
  /** One bar's historical value at risk and expected shortfall at 95 %, as positive losses. */
  var_95?: number | null;
  cvar_95?: number | null;
  /** Volatility over the year before each charted day. */
  rolling_vol?: (number | null)[];
  /** In money of the first day, at the evaluation's `inflation`. */
  real?: { liquidation_value: number | null; cagr: number | null };
};
export type Quantiles<T> = { p10: T; p25: T; p50: T; p75: T; p90: T };
export type FanSide = { equity: Quantiles<(number | null)[]>; liquidation_value: Quantiles<number | null> };
export type Fan = { paths: number; dates: string[]; years: number[]; strategy: FanSide; benchmark: FanSide };
/** `evaluate` of the wasm core: the strategy and buy and hold of one asset on shared (downsampled) dates. */
export type Relative = { beta: number | null; alpha: number | null; tracking_error: number | null; information_ratio: number | null };
export type Evaluation = { bars: number; dates: string[]; strategy: Omit<EvalSide, "dates">; benchmark: Omit<EvalSide, "dates">; fan: Fan | null; relative?: Relative | null; inflation?: number };
/** Key figures of a run, to show what the last change did. */
export type Figures = { metrics: Metrics; liquidation_value: number | null; total_tax: number | null };
/** A pinned rule, run again on every change of the window or the money flows, on the evaluation's dates. */
/** A pinned rule keeps the money settings it was pinned with, so 1,100 vs 1,000 a month can sit side by side; the window is shared. */
export type Compared = { name: string; strategy: Strategy; flows?: Flows };
export type ComparedLine = Figures & { name: string; equity: (number | null)[]; flows: Flows; error?: string };
export type EvalSpec = { benchmark: string; rolling_years?: number[]; max_points?: number; fan?: { years?: number; paths?: number; mean_block?: number; seed?: number }; inflation?: number };

export type GapFit = { gap: number; tracking_error: number; max_deviation: number; years: number };
export type LeverInput = {
  dates: string[];
  index: (number | null)[];
  rate: number[];
  real?: (number | null)[];
  spec: { factor: number; currency: "eur" | "usd"; ter: number; gap?: number };
};
export type LeverResult = { prices: (number | null)[]; projected: (number | null)[]; fit: GapFit | null };
/** The projection next to the real ETF over their overlap (thinned), for the validation card. */
export type LeverCheck = { index: string; real: string; factor: number; currency: Currency; fit: GapFit | null; dates: string[]; projected: (number | null)[]; real_prices: (number | null)[] };

export interface Engine {
  evaluate(strategy: Strategy, run: RunSpec, spec: EvalSpec): Promise<Evaluation>;
  /** `signals`: asset -> the asset whose prices its rules read (a leveraged fund -> its 1x index). */
  loadSeries(csv: string, signals?: Record<string, string>): Promise<SeriesInfo>;
  leverage(input: LeverInput): Promise<LeverResult>;
  backtest(strategy: Strategy, run: RunSpec): Promise<BacktestResult>;
  /** Rejects a tree the core would not run (unknown kinds or fields, numbers out of range); resolves without data loaded. */
  check(strategy: Strategy): Promise<void>;
  optimise(spec: GpSpec, onGeneration: (s: Tell) => void, signal: AbortSignal): Promise<GpResult>;
  /** Names of the training set's historical members and the count of resampled ones. */
  gpTraining(spec: GpSpec): Promise<{ labels: string[]; resampled: number }>;
  /** Where a rule lies in the last search's archive; null when no tree of its shape was evaluated. */
  gpLocate(strategy: Strategy): Promise<Located | null>;
  /** One number of `strategy` at a time over `steps` values, each trial scored on the search's training set; null when no tree of its shape was evaluated. */
  gpSweep(strategy: Strategy, steps: number, spec: GpSpec): Promise<Sweep | null>;
  /** First holdout date of the run's window (the last 20 % of the bars, at least 3 years, or `spec.split`). */
  holdout(run: RunSpec, spec?: BenchSpec): Promise<string>;
  /** `signal` stops it (bench, the cross-validation and the plan calls end their worker, which restarts). */
  bench(strategy: Strategy, run: RunSpec, spec: BenchSpec, signal?: AbortSignal): Promise<BenchReport>;
  /** Split `only` of the cross-validation, as the JSON text `cpcvPaths` takes. */
  cpcvSplit(spec: GpSpec, cpcv: Cpcv, only: number, signal?: AbortSignal): Promise<string>;
  cpcvPaths(spec: GpSpec, cpcv: Cpcv, splits: string[], extra: { name: string; strategy: Strategy }[]): Promise<Omit<CpcvResult, "groups">>;
  depot(
    csv: string,
    format: string,
    asOf: string,
    basiszins: Record<string, number>,
    allowance: number,
    taxTypes: Record<string, string>,
    /** Market closes per security (ascending), to value holdings and compute the Vorabpauschale. */
    prices?: Record<string, [string, number][]>,
  ): Promise<DepotReport>;
}

/** Published Basiszins (BMF) by year; negative years count as 0. */
export const BASISZINS: Record<string, number> = {
  "2018": 0.0087,
  "2019": 0.0052,
  "2020": 0.0007,
  "2021": 0,
  "2022": 0,
  "2023": 0.0255,
  "2024": 0.0229,
  "2025": 0.0253,
  "2026": 0.032,
};

/**
 * The Basiszins a backtest applies: today's law in every year, so a run from 1999 shows what the rule would pay now.
 * 2009-2017: the published § 203 BewG rate; 1999-2008: the Bundesbank 15-year zero-coupon yield on the first trading
 * day times 0.955, its median ratio to the published rate in 2009-2018. Real depots use `BASISZINS` (from 2018).
 */
export const BACKTEST_BASISZINS: Record<string, number> = {
  "1999": 0.0423,
  "2000": 0.0552,
  "2001": 0.0492,
  "2002": 0.0507,
  "2003": 0.046,
  "2004": 0.0464,
  "2005": 0.0396,
  "2006": 0.0341,
  "2007": 0.0386,
  "2008": 0.0444,
  "2009": 0.0361,
  "2010": 0.0398,
  "2011": 0.0343,
  "2012": 0.0244,
  "2013": 0.0204,
  "2014": 0.0259,
  "2015": 0.0099,
  "2016": 0.011,
  "2017": 0.0059,
  ...BASISZINS,
};

export const TAX_TYPES = ["equity_fund", "mixed_fund", "bond_fund", "stock", "crypto", "gold_etc", "other"] as const;
/** What each tax type means (Rust `securities::TAX_TYPES`), for the selects. */
export const TAX_LABELS: Record<(typeof TAX_TYPES)[number], string> = {
  equity_fund: "equity fund (30% tax-free, Vorabpauschale)",
  mixed_fund: "mixed fund (15% tax-free, Vorabpauschale)",
  bond_fund: "bond fund (Vorabpauschale)",
  stock: "share (own loss pot)",
  crypto: "crypto (tax-free after one year)",
  gold_etc: "physical gold, Xetra-Gold (tax-free after one year)",
  other: "other: a single bond, ETN, certificate",
};

export type Objective = "cagr" | "sharpe" | "calmar";
export type OptimiseArgs = {
  population: number;
  generations: number;
  /** Advanced: the first test date instead of the automatic holdout. */
  split?: string;
  objective: Objective;
  aggregate: Aggregate;
  assets: string[];
  kinds?: string[];
  max_depth: number;
  seed: number;
  shapes?: number;
  stage2_budget?: number;
  sampling?: "adaptive" | "uniform";
  step?: number | Record<string, number>;
  robust?: { radius?: number; neighbours?: number; delta?: number };
};

export type Candidate = {
  strategy: Strategy;
  objective: number | null;
  max_drawdown: number | null;
  nodes: number;
  /** On the test years; `all_tax`: the yearly return of the value if sold at the end, all tax paid. */
  holdout: { all_tax: number | null; cagr: number | null; sharpe: number | null; max_drawdown: number | null } | null;
  /** The bench's objective over every start date and over resampled histories, P25 (null: it failed). */
  starts_p25: number | null;
  resampled_p25: number | null;
};

export type Source = "ui" | "agent";
export type LogEntry = { time: string; tool: string; source: Source; args: unknown; ok: boolean; message: string; why?: string };
/** A labelled marker the agent put on the evaluation chart. */
export type Mark = { date: string; label: string };
export type Note = { text: string; choices: string[]; time: string; answer: string | null };
/** What Undo puts back (see `undoAgent`). */
export type Snapshot = Pick<State, "strategy" | "selected" | "run" | "evaluation" | "fan" | "candidate" | "gp" | "series" | "compare">;
export type AgentState = {
  status: "off" | "waiting" | "connected" | "lost";
  token: string | null;
  message: string;
  since: string | null;
  /** A call from the agent is running. */
  working: boolean;
  /** When on, the agent's show_view switches what the user sees; when off it is only recorded. */
  follow: boolean;
  /** The view the agent last asked for. */
  view: { view: View; tab: State["tab"] } | null;
  note: Note | null;
  /** The user lets the agent read the depot (get_depot, see_page on the Depot view); off on every load. */
  depot: boolean;
  /** State before the agent's first call since the user last connected, acted or undid. */
  before: Snapshot | null;
};

/** A loaded asset: a coin fetched automatically, a column of a CSV the user brought (kept in storage), or a leveraged fund computed from one (recomputed on every load). */
export type Leveraged = { name: string; kind: "leveraged"; index: string; real?: string; realCurrency?: Currency; factor: number; currency: Currency; ter: number; gap?: number };
export type AssetRef = { name: string; kind: "coin" } | { name: string; kind: "file"; currency: Currency } | Leveraged;
export type DataState = {
  consent: boolean;
  currency: Currency;
  convert: boolean;
  assets: AssetRef[];
  /** Coins the exchanges list, once the catalog is fetched. */
  coins: string[];
  storage: { kind: Files["kind"]; name: string } | null;
  /** A remembered folder that needs a click to grant access again. */
  needsGrant: string | null;
};

/** Fetched data keeps its CSV (to save), provenance and warnings. */
export type Fetched = { csv: string; attribution: string; notes: string[]; sources: { name: string; url: string }[] };

export type View = "data" | "strategy" | "plan" | "depot" | "canvas" | "agent" | "log";
/** Downsampled closes for the Data chart (one row per kept date). */
export type Prices = { dates: string[]; columns: { name: string; values: (number | null)[]; stats: PriceStats | null }[] };
/** On the full daily series, not the thinned one drawn. */
export type PriceStats = { since: string; cagr: number; dd: number; last: number };

function priceStats(c: Map<string, number>): PriceStats | null {
  const days = [...c].filter(([, v]) => Number.isFinite(v)).sort((a, b) => (a[0] < b[0] ? -1 : 1));
  if (days.length < 2) return null;
  let peak = days[0][1];
  let dd = 0;
  for (const [, v] of days) {
    peak = Math.max(peak, v);
    dd = Math.min(dd, v / peak - 1);
  }
  const years = (Date.parse(days.at(-1)![0]) - Date.parse(days[0][0])) / (365.25 * 86_400_000);
  return { since: days[0][0], cagr: (days.at(-1)![1] / days[0][1]) ** (1 / years) - 1, dd, last: days.at(-1)![1] };
}

export type State = {
  view: View;
  /** What the Strategy stage shows: the current strategy or the search results. */
  tab: "evaluation" | "results" | "regions";
  prices: Prices | null;
  series: { name: string; info: SeriesInfo; currency: Currency; fetched?: Fetched } | null;
  data: DataState;
  progress: string;
  run: RunSpec;
  strategy: Strategy;
  selected: Path;
  /** The current strategy next to buy and hold of its first asset (`benchmark`). */
  evaluation: (Evaluation & { benchmark_asset: string; marks?: Mark[]; previous?: Figures | null; compared?: ComparedLine[] }) | null;
  /** Rules pinned for comparison (at most six). */
  compare: Compared[];
  /** Possible futures, computed after the evaluation (it takes seconds). */
  fan: Fan | "running" | null;
  /** The Pareto-front tree last opened. */
  candidate: number | null;
  busy: string | null;
  gp: {
    status: "idle" | "running" | "done" | "stopped" | "error";
    history: GenStats[];
    candidates: Candidate[];
    benchmarks: { name: string; all_tax: number | null; cagr: number | null; sharpe: number | null; max_drawdown: number | null }[];
    deflated_sharpe: number | null;
    n_evaluated: number;
    split: string | null;
    pbo: number | null;
    spa_pvalue: number | null;
    overfit_trials: number;
    training_runs: number;
    /** Finished searches against this holdout, this one included, and the rules the deflated Sharpe counts over them. */
    searches: number;
    trials: number;
    /** The tree with open parts the search filled, to go back to. */
    template: Strategy | null;
    /** The settings of the last search started (by a button or the agent); the form shows them. */
    args: OptimiseArgs | null;
    message: string;
    /** Every evaluated tree (stop keeps it), the regions of the best shapes, and where the search is. */
    archive: Archive;
    regions: ShapeRegion[];
    stage: 1 | 2;
    stage2: Stage2[];
    /** Names of the training set's historical members (the order of a point's `members`). */
    labels: string[];
    /** Test years of region centres (by the centre's JSON): run once a region is stable, and for all at the end. */
    holdouts: Record<string, RegionHoldout>;
    /** The spec the search ran with (sweeps score on the same training set). */
    spec: GpSpec | null;
    /** The last one-at-a-time sweep around a rule ("running" while it runs). */
    sweep: Sweep | "running" | null;
  };
  /** The test bench of the current rule; `key` says what it was run on. */
  bench: { key: string; report: BenchReport | null; running: boolean; error?: string } | null;
  /** The last search tested by cross-validation ("test the search"), or its progress. */
  searchTest: CpcvResult | { done: number; of: number } | null;
  depot: DepotReport | null;
  /** Which loaded asset stands for a depot security (set by the user; else guessed). */
  depotMap: Record<string, string>;
  /** Named strategies the plan's phases pick from (this browser). */
  library: SavedStrategy[];
  /** Leveraged assets checked against their real ETF, by name. */
  leverage: Record<string, LeverCheck>;
  /** Leveraged assets' index and financing rate, by name: plan scenarios move them with the index and borrow at today's rate. */
  levered: Record<string, PlanLever>;
  /** The depot's purchases run through other assets or the current rule (Depot view). */
  survival: Survival | null;
  depotRuns: { name: string; dates: string[]; equity: (number | null)[]; liquidation_value: number | null; total_tax: number | null }[];
  /** Last failure per tool, cleared by its next success; panels show it. */
  errors: Partial<Record<string, string>>;
  depotInput: { csv: string; format: "trade_republic" | "generic"; as_of: string; allowance: number; tax_types: Record<string, string> } | null;
  log: LogEntry[];
  agent: AgentState;
};

function defaultStrategy(asset: string): Strategy {
  const ifTree = templates("Allocation", [asset]).find((t) => t.node.kind === "if")!.node;
  return { root: ifTree, rebalance: { threshold: 0.02, band: 0.05 } };
}

const pageOnly = new Map<string, string>();
const library = openLibrary(
  typeof localStorage === "undefined" ? { getItem: (k) => pageOnly.get(k) ?? null, setItem: (k, v) => void pageOnly.set(k, v) } : localStorage,
);

/** The library as a file to keep or move to another browser. */
export const exportLibrary = () => library.export();

const initial: State = {
  view: "data",
  tab: "evaluation",
  prices: null,
  series: null,
  data: { consent: false, currency: "EUR", convert: true, assets: [], coins: [], storage: null, needsGrant: null },
  progress: "",
  run: { cost_bps: 8, order_fee: 0, tax: { assets: {}, basiszins: BACKTEST_BASISZINS, allowance: 1000 } },
  strategy: defaultStrategy("world"),
  selected: [],
  evaluation: null,
  compare: [],
  fan: null,
  candidate: null,
  busy: null,
  gp: { status: "idle", history: [], candidates: [], benchmarks: [], deflated_sharpe: null, n_evaluated: 0, split: null, pbo: null, spa_pvalue: null, overfit_trials: 0, training_runs: 0, searches: 0, trials: 0, template: null, args: null, message: "", archive: EMPTY_ARCHIVE, regions: [], stage: 1, stage2: [], labels: [], holdouts: {}, spec: null, sweep: null },
  bench: null,
  searchTest: null,
  depot: null,
  depotMap: {},
  library: library.list(),
  leverage: {},
  levered: {},
  depotRuns: [],
  survival: null,
  depotInput: null,
  errors: {},
  log: [],
  agent: { status: "off", token: null, message: "", since: null, working: false, follow: true, view: null, note: null, depot: false, before: null },
};

export const store = createStore<State>(() => initial);

const NO_ASSETS: string[] = [];
// One empty array, not a new one per call: a store selector must return the same value for the same state, or React re-renders without end.
export const loadedAssets = (s: State) => s.series?.info.assets ?? NO_ASSETS;

let engine: Engine | null = null;
let gpAbort: AbortController | null = null;
let planAbort: AbortController | null = null;

export function setEngine(e: Engine) {
  engine = e;
}

function needEngine(): Engine {
  if (!engine) throw new Error("The calculation engine is still loading.");
  return engine;
}

function needSeries() {
  const s = store.getState().series;
  if (!s) throw new Error("Load price data first (Data panel).");
  return s;
}

const set = (patch: Partial<State> | ((s: State) => Partial<State>)) => store.setState(patch);

/** Applies an edited tree only if the core accepts it; on an error the old tree stays. */
async function applyStrategy(strategy: Strategy, selected?: Path) {
  if (engine) await engine.check(strategy);
  set(selected ? { strategy, selected } : { strategy });
}

const date = z.string().regex(/^\d{4}-\d{2}-\d{2}$/, "a date as YYYY-MM-DD");
const path = z.array(z.union([z.string(), z.number().int().min(0)]));
const node = z.looseObject({ kind: z.string() });
const strategy = z.object({
  root: node,
  rebalance: z.looseObject({}),
});

export function assetsUsed(n: Node, out = new Set<string>()): Set<string> {
  for (const v of Object.values(n)) {
    if (typeof v === "object" && v !== null && "kind" in v) assetsUsed(v as Node, out);
  }
  if (Array.isArray(n.items)) (n.items as Node[]).forEach((c) => assetsUsed(c, out));
  if (typeof n.asset === "string") out.add(n.asset);
  if (Array.isArray(n.mix)) (n.mix as [string, number][]).forEach(([a]) => out.add(a));
  if (Array.isArray(n.universe)) (n.universe as string[]).forEach((a) => out.add(a));
  return out;
}

// The rule, pinned rules and run settings survive a reload (this browser only).
const WORK = "quantifynance.work";
let restore: { strategy: Strategy; compare: Compared[]; run: RunSpec } | null = (() => {
  try {
    return JSON.parse(localStorage.getItem(WORK) ?? "null");
  } catch {
    return null;
  }
})();
store.subscribe((st, prev) => {
  if (!st.series || (st.strategy === prev.strategy && st.compare === prev.compare && st.run === prev.run)) return;
  try {
    localStorage.setItem(WORK, JSON.stringify({ strategy: st.strategy, compare: st.compare, run: st.run }));
  } catch {
    /* not kept */
  }
});

async function loadSeries(csv: string, name: string, tax: Record<string, string> = {}, currency: Currency = "EUR", fetched?: Fetched, signals?: Record<string, string>) {
  if (store.getState().gp.status === "running") throw new Error("Stop the search before loading other data.");
  const info = await needEngine().loadSeries(csv, signals);
  const saved = restore;
  restore = null;
  if (saved) {
    const ok = (st: Strategy) => [...assetsUsed(st.root)].every((a) => info.assets.includes(a));
    if (ok(saved.strategy)) {
      set({ strategy: saved.strategy, compare: (saved.compare ?? []).filter((c) => ok(c.strategy)), run: { ...saved.run, start: undefined, end: undefined, tax: { ...saved.run.tax, basiszins: BACKTEST_BASISZINS } } });
      tax = { ...tax, ...Object.fromEntries(Object.entries(saved.run.tax?.assets ?? {}).filter(([a]) => info.assets.includes(a))) };
    }
  }
  set((s) => {
    const fits = [...assetsUsed(s.strategy.root)].every((a) => info.assets.includes(a));
    return {
      prices: chartPrices(csv),
      series: { name, info, currency, fetched },
      run: { ...s.run, start: undefined, end: undefined, tax: { ...s.run.tax, assets: tax } },
      strategy: fits ? s.strategy : defaultStrategy(info.assets[0]),
      compare: s.compare.filter((c) => [...assetsUsed(c.strategy.root)].every((a) => info.assets.includes(a))),
      selected: fits ? s.selected : [],
      evaluation: null,
      fan: null,
      candidate: null,
      gp: initial.gp,
      bench: null,
      searchTest: null,
    };
  });
  return `${info.assets.length} assets, ${info.bars} days from ${info.first} to ${info.last}`;
}

/** Closes of every asset column, thinned to at most ~1500 rows for drawing. */
export function chartPrices(csv: string): Prices {
  const { columns } = splitCsv(csv);
  const all = [...new Set([...columns.values()].flatMap((c) => [...c.keys()]))].sort();
  const step = Math.max(1, Math.ceil(all.length / 1500));
  const dates = all.filter((_, i) => i % step === 0 || i === all.length - 1);
  return { dates, columns: [...columns].map(([name, c]) => ({ name, values: dates.map((d) => c.get(d) ?? null), stats: priceStats(c) })) };
}

let evalRun = 0;
export const FAN = { years: 10, paths: 500 };
let lastRun = "";
let lastFlows = "";
let lastEdit = "";

const figures = (x: Figures): Figures => ({ metrics: x.metrics, liquidation_value: x.liquidation_value, total_tax: x.total_tax });

/** Values of a daily run on the (thinned) evaluation dates. */
function onDates(dates: string[], r: BacktestResult): (number | null)[] {
  const at = new Map(r.dates.map((d, i) => [d, r.equity[i]]));
  return dates.map((d) => at.get(d) ?? null);
}

/**
 * Full evaluation of the current strategy against buy and hold of its first
 * asset, plus every pinned rule on the same window and money flows. Runs on
 * every change (see `autoRun`); the same inputs twice run once.
 */
async function runBacktest(force = false) {
  await ensureAssets(assetsUsed(store.getState().strategy.root));
  const series = needSeries();
  const s = store.getState();
  const used = assetsUsed(s.strategy.root);
  const asset = series.info.assets.find((a) => used.has(a)) ?? series.info.assets[0];
  const key = JSON.stringify([s.strategy, s.run, series.name, series.info.last, s.compare]);
  if (!force && key === lastRun && s.evaluation) return describeRun(s.evaluation, asset, series.currency);
  lastRun = key;
  const run = ++evalRun;
  set({ busy: "backtest" });
  try {
    const [ev, others] = await Promise.all([
      needEngine().evaluate(s.strategy, s.run, { benchmark: asset, inflation: inflationOf(s.run) }),
      Promise.all(s.compare.map((c) => needEngine().backtest(c.strategy, { ...s.run, flows: c.flows ?? s.run.flows }).catch((e: Error) => friendly(e.message)))),
    ]);
    if (run !== evalRun) return "Superseded by a newer run";
    const old = store.getState().evaluation;
    const compared: ComparedLine[] = s.compare.map((c, i) => {
      const r = others[i];
      const flows = { ...NO_FLOWS, ...(c.flows ?? s.run.flows) };
      return typeof r === "string"
        ? { name: c.name, equity: [], flows, error: r, metrics: { cagr: null, sharpe: null, sortino: null, max_drawdown: null, calmar: null, irr: null }, liquidation_value: null, total_tax: null }
        : { name: c.name, equity: onDates(ev.dates, r), flows, ...figures(r) };
    });
    // Deltas only explain a change of the rule or the window: new money changes everything.
    const sameMoney = JSON.stringify(s.run.flows ?? null) === lastFlows;
    lastFlows = JSON.stringify(s.run.flows ?? null);
    // Only the pinned rules changed: the last edit and its deltas still hold.
    const edit = JSON.stringify([s.strategy, s.run, series.name]);
    const previous = edit === lastEdit ? (old?.previous ?? null) : old && sameMoney ? figures(old.strategy) : null;
    lastEdit = edit;
    const evaluation = { ...ev, benchmark_asset: asset, previous, compared };
    set({ evaluation, fan: null });
    return describeRun(evaluation, asset, series.currency);
  } catch (e) {
    lastRun = "";
    throw e;
  } finally {
    if (run === evalRun) set({ busy: null });
  }
}

/** For the figures in today's money: the yearly rise of the monthly amounts, else 2 %. */
export const inflationOf = (run: RunSpec) => (run.flows?.growth && run.flows.growth > 0 ? run.flows.growth : 0.02);

function describeRun(ev: NonNullable<State["evaluation"]>, asset: string, currency: string) {
  const m = ev.strategy.metrics;
  const out = ranOut(ev.dates, ev.strategy.equity);
  return `CAGR after the tax paid on the way ${fmt(m.cagr)} (buy and hold ${asset} ${fmt(ev.benchmark.metrics.cagr)}), max drawdown ${fmt(m.max_drawdown)}, value if sold ${Math.round(ev.strategy.liquidation_value ?? 0)} ${currency}, tax paid ${Math.round(ev.strategy.total_tax ?? 0)} ${currency}${out ? `; the money ran out on ${out}` : ""}`;
}

/** First date the value is gone (withdrawals took everything), else null. */
export function ranOut(dates: string[], equity: (number | null)[]): string | null {
  const i = equity.findIndex((v) => v !== null && v < 1);
  return i < 0 ? null : dates[i];
}

// New price data: value the depot again (a file may be one of its securities) and drop comparisons made on the old data.
store.subscribe((st, prev) => {
  if (st.series === prev.series || !st.depotInput || !engine) return;
  set({ depotRuns: [] });
  runDepot(st.depotInput).catch(() => {});
});

/** Runs again after every change of the rule, the window, the money flows or the pinned rules (debounced). */
let autoTimer: ReturnType<typeof setTimeout> | undefined;
store.subscribe((st, prev) => {
  if (!st.series || !engine) return;
  if (st.strategy === prev.strategy && st.run === prev.run && st.series === prev.series && st.compare === prev.compare) return;
  clearTimeout(autoTimer);
  autoTimer = setTimeout(() => {
    runBacktest()
      .then(() => {
        set((x) => ({ errors: { ...x.errors, backtest: undefined } }));
        return runBench().catch(() => {});
      })
      .catch((e) => set((x) => ({ errors: { ...x.errors, backtest: friendly(String((e as Error).message ?? e)) } })));
  }, 300);
});

async function runFutures(years: number = FAN.years) {
  const s = store.getState();
  const ev = s.evaluation;
  if (!ev) throw new Error("No evaluation yet: load data and build a rule first.");
  const inputs = [s.strategy, s.run];
  set({ fan: "running" });
  try {
    const f = await needEngine().evaluate(s.strategy, s.run, { benchmark: ev.benchmark_asset, max_points: 260, fan: { ...FAN, years } });
    const now = store.getState();
    if (now.strategy !== inputs[0] || now.run !== inputs[1]) {
      set({ fan: null });
      return "The rule or the money changed while the futures ran; run them again";
    }
    set({ fan: f.fan });
    const q = f.fan!.strategy.liquidation_value;
    return `${FAN.paths} futures of ${years} years: value if sold P10 ${Math.round(q.p10 ?? 0)}, median ${Math.round(q.p50 ?? 0)}, P90 ${Math.round(q.p90 ?? 0)}`;
  } catch (e) {
    set({ fan: null });
    throw e;
  }
}

/** Monthly amounts and the start capital paid over the evaluation's dates (positive in, negative out). */
export function paidFlows(flows: Flows, dates: string[]): { in: number; out: number } {
  let pin = startCapital(flows);
  let pout = 0;
  const t0 = Date.parse(dates[0] ?? "");
  for (let i = 1; i < dates.length; i++) {
    if (dates[i].slice(0, 7) === dates[i - 1].slice(0, 7)) continue;
    const x = flows.monthly * (1 + flows.growth) ** Math.floor((Date.parse(dates[i]) - t0) / (365.25 * 86_400_000));
    if (x > 0) pin += x;
    else pout -= x;
  }
  for (const [d, x] of flows.dated ?? []) if (d >= dates[0] && d <= dates.at(-1)!) x > 0 ? (pin += x) : (pout -= x);
  return { in: pin, out: pout };
}

/** The highest monthly withdrawal (growing yearly by `growth`) that still leaves `keep` of the start capital at the end of the window. */
async function maxWithdrawal(keep: number) {
  const s = store.getState();
  const flows = { ...NO_FLOWS, ...s.run.flows };
  const lasts = async (m: number) => {
    const r = await needEngine().backtest(s.strategy, { ...s.run, flows: { ...flows, monthly: -m } });
    const eq = r.equity.filter((v): v is number => v !== null);
    return eq.every((v) => v >= 1) && (r.liquidation_value ?? 0) >= keep * startCapital(flows);
  };
  let lo = 0;
  let hi = startCapital(flows) / 12;
  if (!(await lasts(lo))) throw new Error("Even without withdrawals the rule ends below what should be kept.");
  for (let i = 0; i < 16; i++) {
    const mid = (lo + hi) / 2;
    if (await lasts(mid)) lo = mid;
    else hi = mid;
  }
  return Math.floor(lo / 10) * 10;
}

/** The rule and money from each 1 January of the data (the first day for the first year) for `years` years. */
async function survival(years: number): Promise<Survival> {
  const s = store.getState();
  const info = needSeries().info;
  const rows: Survival["rows"] = [];
  for (let y = Number(info.first.slice(0, 4)); ; y++) {
    const start = y === Number(info.first.slice(0, 4)) ? info.first : `${y}-01-01`;
    const end = `${Number(start.slice(0, 4)) + years}${start.slice(4)}`;
    if (end > info.last) break;
    const r = await needEngine().backtest(s.strategy, { ...s.run, start, end });
    const out = ranOut(r.dates, r.equity);
    rows.push({ start, end, lasted: !out, ran_out: out, value: out ? 0 : r.liquidation_value });
  }
  if (!rows.length) throw new Error(`The data (${info.first} to ${info.last}) is shorter than ${years} years.`);
  return { years, key: survivalKey(s), rows };
}

/** What a survival result depends on: the rule and the money, not the window. */
export const survivalKey = (s: Pick<State, "strategy" | "run">) => JSON.stringify([s.strategy, { ...s.run, start: undefined, end: undefined }]);

/** The GP spec of a search over the whole run window; the engine holds out the end (or `args.split` on). */
export type RegionHoldout = { all_tax: number | null; max_drawdown: number | null } | "running" | null;

/** Runs each region centre not yet tested on the test years, in the background (stage 3: shown, never fed back). */
async function testRegions(all: boolean) {
  const s = store.getState();
  const split = s.gp.split;
  if (!split || !s.series) return;
  const test: RunSpec = { ...s.run, start: split };
  for (const r of s.gp.regions) {
    const c = r.components[0];
    if (!c || (!all && !r.stable)) continue;
    const key = JSON.stringify(c.centre);
    if (key in store.getState().gp.holdouts) continue;
    const put = (v: RegionHoldout) => set((st) => ({ gp: { ...st.gp, holdouts: { ...st.gp.holdouts, [key]: v } } }));
    put("running");
    const h = await needEngine()
      .backtest(c.centre, test)
      .catch(() => null);
    put(h && { all_tax: returnIfSold(h.dates, { ...NO_FLOWS, ...test.flows }, h.liquidation_value), max_drawdown: h.metrics.max_drawdown });
  }
}

/** The search slice after one round: history, archive, regions and stage. */
export function told(gp: State["gp"], g: Tell): State["gp"] {
  const { archive_delta, shapes_new, robust, regions, stage2, ...stats } = g;
  return {
    ...gp,
    history: [...gp.history, stats],
    archive: archive_delta ? appendArchive(gp.archive, { archive_delta, shapes_new: shapes_new ?? [], robust: robust ?? [] }) : gp.archive,
    regions: regions ?? gp.regions,
    stage: g.stage ?? gp.stage,
    stage2: stage2 ?? gp.stage2,
  };
}

function searchSpec(a: OptimiseArgs, run: RunSpec, template?: Strategy): GpSpec {
  return {
    run,
    grammar: { assets: a.assets, kinds: a.kinds, max_depth: a.max_depth },
    population: a.population,
    generations: a.generations,
    objective: a.objective,
    aggregate: a.aggregate,
    bench: a.split ? { split: a.split } : {},
    seed: a.seed,
    template,
    ...(a.shapes !== undefined ? { shapes: a.shapes } : {}),
    ...(a.stage2_budget !== undefined ? { stage2_budget: a.stage2_budget } : {}),
    ...(a.sampling ? { sampling: a.sampling } : {}),
    ...(a.step !== undefined ? { step: a.step } : {}),
    ...(a.robust ? { robust: a.robust } : {}),
  };
}

/**
 * Searches finished against one holdout (data, window and split) and their
 * trial Sharpes: every search judged by the same test years is one more try,
 * so the deflated Sharpe counts all of them. Kept for the page's lifetime.
 */
let holdoutTrials = { key: "", searches: 0, sharpes: [] as number[] };

let benchRun = 0;
let benchDone: Promise<unknown> = Promise.resolve();
/**
 * The test bench of the current rule on the run's window (skipped when
 * nothing it depends on changed). One runs at a time; a request superseded
 * while it waits never starts.
 */
async function runBench(force = false, signal?: AbortSignal) {
  const series = needSeries();
  const s = store.getState();
  const used = assetsUsed(s.strategy.root);
  const benchmark = s.evaluation?.benchmark_asset ?? series.info.assets.find((a) => used.has(a)) ?? series.info.assets[0];
  const objective = s.gp.args?.objective ?? "cagr";
  const key = JSON.stringify([s.strategy, s.run, series.name, series.info.last, benchmark, objective]);
  if (!force && s.bench?.key === key && s.bench.report) return describeBench(s.bench.report);
  const run = ++benchRun;
  set({ bench: { key, report: s.bench?.report ?? null, running: true } });
  await benchDone;
  if (run !== benchRun) return "Superseded by a newer run";
  try {
    const pending = needEngine().bench(s.strategy, s.run, { benchmark, objective }, signal);
    benchDone = pending.catch(() => {});
    const report = await pending;
    if (run !== benchRun) return "Superseded by a newer run";
    set({ bench: { key, report, running: false } });
    return describeBench(report);
  } catch (e) {
    if (run === benchRun) set({ bench: { key, report: null, running: false, error: friendly(String((e as Error).message ?? e)) } });
    throw e;
  }
}

/** The finished search the current rule was picked from: a bench's deflated Sharpe counts one rule, the search's counts all it tried. */
export function searchOrigin(s: State): { trials: number; deflated_sharpe: number | null } | null {
  const g = s.gp;
  const key = JSON.stringify(s.strategy);
  if (g.status !== "done" || !g.candidates.some((c) => JSON.stringify(c.strategy) === key)) return null;
  return { trials: g.trials || g.n_evaluated, deflated_sharpe: g.deflated_sharpe };
}

function describeBench(r: BenchReport) {
  const origin = searchOrigin(store.getState());
  const goal = (x: number | null) => (r.objective === "cagr" ? fmt(x) : x === null ? "n/a" : x.toFixed(2));
  const worstCrisis = r.crises.reduce<number | null>((w, c) => (c.strategy_drawdown === null ? w : Math.min(w ?? 0, c.strategy_drawdown)), null);
  return `Bench ${r.from} to ${r.to}: holdout from ${r.split} all-tax return ${fmt(r.holdout.strategy.all_tax)} (buy and hold ${r.benchmark} ${fmt(r.holdout.benchmark.all_tax)}); ${r.objective} over ${r.starts.n} start dates of ${r.horizon_years} years p25 ${goal(r.starts.p25)}, worst ${goal(r.starts.worst)}; over ${r.boot.n} resampled histories p25 ${goal(r.boot.p25)}; ${r.crises.length} crises${worstCrisis !== null ? `, deepest drawdown in one ${fmt(worstCrisis)}` : ""}; deflated Sharpe ${r.deflated_sharpe?.toFixed(2) ?? "n/a"}${origin ? ` for this rule alone; it was picked from ${origin.trials} rules, counting them ${origin.deflated_sharpe?.toFixed(2) ?? "n/a"} (the search's best)` : ""}`;
}

function fmt(x: number | null | undefined, digits = 1) {
  return x === null || x === undefined ? "n/a" : `${(x * 100).toFixed(digits)}%`;
}

function showView(view: View, tab: State["tab"] | undefined, source: Source): string {
  const s = store.getState();
  const label = tab ? `${view}: ${tab}` : view;
  if (source === "ui") {
    set({ view, tab: tab ?? s.tab });
    return `Showing ${label}`;
  }
  const agent = { ...s.agent, view: { view, tab: tab ?? s.tab } };
  if (!s.agent.follow) {
    set({ agent });
    return `Recorded ${label}; the user is not following your view, so their screen did not change`;
  }
  set({ view: "agent", tab: agent.view.tab, agent });
  return `Showing ${label}`;
}

type Tool<S extends z.ZodType> = { description: string; schema: S; run: (args: z.infer<S>, source: Source, signal?: AbortSignal) => Promise<string> | string };
const tool = <S extends z.ZodType>(t: Tool<S>) => t;

export const tools = {
  load_series: tool({
    description:
      "Load price series from CSV text: date,<asset>...[,cash_rate], or a download as it comes: an exchange's or data site's daily history with Date/Datum and Close/Schlusskurs columns (`;` and German decimals; one asset named after `name`), a Börse Frankfurt price history, or a Kenneth French data library CSV (percent returns become indices; a factor file gives `mkt` = Mkt-RF + RF and RF as the cash rate). The site fetches no ETF or index prices itself: an agent may download them with its own tools (e.g. an ISIN's history from boerse-frankfurt.de, a Ken French file) where the source's terms allow it, and pass the text here. Stays in the browser.",
    schema: z.object({
      csv: z.string(),
      name: z.string(),
      tax: z.record(z.string(), z.enum(TAX_TYPES)).optional(),
      currency: z.enum(["EUR", "USD"]).optional(),
    }),
    run: async ({ csv: raw, name, tax, currency }) => {
      const csv = readPriceFile(raw, name);
      const { columns, rate, financing } = splitCsv(csv);
      if (!columns.size) throw new Error("The CSV has no asset columns.");
      const cur = currency ?? store.getState().data.currency;
      for (const [name, prices] of columns) await keep(`user_${name}.csv`, prices);
      // A reload without the column drops the earlier rate.
      for (const name of columns.keys()) await keep(`user_financing_${name}.csv`, financing.get(name) ?? new Map());
      if (rate) await keep("user_cash_rate.csv", rate);
      const names = [...columns.keys()];
      const guessed = Object.fromEntries(names.map((n) => [n, guessTaxType(n)]));
      set((s) => ({ run: { ...s.run, tax: { ...s.run.tax, assets: { ...guessed, ...s.run.tax.assets } } } }));
      if (tax) set((s) => ({ run: { ...s.run, tax: { ...s.run.tax, assets: { ...s.run.tax.assets, ...tax } } } }));
      setData({
        assets: [...store.getState().data.assets.filter((a) => !names.includes(a.name)), ...names.map((name): AssetRef => ({ name, kind: "file", currency: cur }))],
      });
      return rebuild();
    },
  }),
  load_demo: tool({
    description: "Load the synthetic demo series (world, bonds, gold, 2000-2025).",
    schema: z.object({}),
    run: () => {
      // The demo replaces what was loaded; the asset list must not keep showing (and rebuilding) the old files.
      setData({ assets: [] });
      return loadSeries(demoCsv(), "Demo data (synthetic)", DEMO_TAX);
    },
  }),
  accept_data_terms: tool({
    description:
      "Record that the user agreed to fetch prices from Binance, Coinbase, the ECB and the New York Fed (their terms apply; the IP address goes to them). Only on the user's explicit request.",
    schema: z.object({}),
    run: async () => {
      setData({ consent: true, assets: store.getState().data.assets.length ? store.getState().data.assets : [{ name: "btc", kind: "coin" }] });
      return rebuild();
    },
  }),
  add_asset: tool({
    description: "Add a coin (e.g. ETH); its daily closes are fetched from the exchange with the longest usual history and kept in storage.",
    schema: z.object({ coin: z.string().regex(/^[A-Za-z0-9]{2,12}$/, "a coin symbol such as ETH") }),
    run: async ({ coin }) => {
      const name = coin.toLowerCase();
      if (store.getState().data.assets.some((a) => a.name === name)) return `${name} is already loaded`;
      await needCoin(coin.toUpperCase());
      setData({ assets: [...store.getState().data.assets, { name, kind: "coin" }] });
      return rebuild();
    },
  }),
  remove_asset: tool({
    description: "Remove an asset from the loaded data.",
    schema: z.object({ name: z.string() }),
    run: async ({ name }) => {
      setData({ assets: store.getState().data.assets.filter((a) => a.name !== name && !(a.kind === "leveraged" && a.index === name)) });
      return rebuild();
    },
  }),
  add_leveraged: tool({
    description:
      "Add a daily-reset leveraged fund computed from a loaded 1x index CSV (`index`), levered and financed in `currency` (EUR at the ECB deposit rate, USD at the Fed funds rate; an index quoted in the other currency is converted at the ECB rate first): each day factor x the index return minus (factor - 1) x the rate and the costs (`ter`, `gap`, annual decimals). With `real` (a loaded CSV of the real ETF) the fund gap is fitted on their overlap and the series continues as the real ETF from its first day; else `gap` (default 0) is charged on top of the TER. Rules on it read the 1x index. Needs daily prices; recomputed whenever the inputs change.",
    schema: z.object({
      index: z.string(),
      real: z.string().optional(),
      factor: z.number().min(1.5, "a factor from 1.5 to 3").max(3, "a factor from 1.5 to 3"),
      currency: z.enum(["EUR", "USD"]),
      ter: z.number().min(0).max(0.05),
      gap: z.number().min(-0.05).max(0.05).optional(),
      name: z.string().regex(/^[A-Za-z0-9][A-Za-z0-9_.-]{0,39}$/, "letters, digits, _ . - (up to 40)"),
    }),
    run: async (a) => {
      const before = store.getState().data.assets;
      const file = (n: string) => before.some((x) => x.name === n && x.kind === "file");
      if (!file(a.index)) throw new Error(`${a.index} is not a loaded price CSV; drop the 1x index first.`);
      if (a.real && !file(a.real) && !(await userFile(a.real)).size) throw new Error(`${a.real} is not a loaded price CSV; drop the real ETF's prices first.`);
      if (a.name === a.index || (a.name !== a.real && before.some((x) => x.name === a.name && x.kind !== "leveraged"))) throw new Error(`${a.name} is already loaded.`);
      const realCurrency = before.find((x): x is Extract<AssetRef, { kind: "file" }> => x.name === a.real && x.kind === "file")?.currency;
      const ref: Leveraged = { ...a, kind: "leveraged", ...(realCurrency ? { realCurrency } : {}) };
      setData({ assets: [...before.filter((x) => x.name !== a.name && x.name !== a.real), ref] });
      try {
        return await rebuild();
      } catch (e) {
        setData({ assets: before });
        throw e;
      }
    },
  }),
  rename_asset: tool({
    description: "Rename an asset you brought as a CSV; the rule, the pinned rules and the tax types follow.",
    schema: z.object({ name: z.string(), to: z.string().regex(/^[A-Za-z0-9][A-Za-z0-9_.-]{0,39}$/, "letters, digits, _ . - (up to 40)") }),
    run: async ({ name, to }) => {
      const a = store.getState().data.assets.find((x) => x.name === name);
      if (!a) throw new Error(`${name} is not in the loaded data.`);
      if (a.kind !== "file") throw new Error(`${name} is fetched and keeps its ticker; only your own CSVs can be renamed.`);
      if (store.getState().data.assets.some((x) => x.name === to) || store.getState().series?.info.assets.includes(to)) throw new Error(`${to} is already loaded.`);
      const prices = await userFile(name);
      await keep(`user_${to}.csv`, prices);
      memo.delete(`user_${name}.csv`);
      set((s) => {
        const assets = { ...s.run.tax.assets, [to]: s.run.tax.assets[name] ?? guessTaxType(to) };
        delete assets[name];
        return {
          strategy: renameAsset(s.strategy, name, to),
          compare: s.compare.map((c) => ({ ...c, strategy: renameAsset(c.strategy, name, to) })),
          run: { ...s.run, tax: { ...s.run.tax, assets } },
        };
      });
      setData({
        assets: store.getState().data.assets.map((x) =>
          x.name === name ? { ...x, name: to } : x.kind === "leveraged" ? { ...x, index: x.index === name ? to : x.index, real: x.real === name ? to : x.real } : x,
        ),
      });
      await rebuild();
      return `Renamed ${name} to ${to}`;
    },
  }),
  set_currency: tool({
    description: "Set the currency of all prices (EUR or USD) and whether coins without a pair in it are converted at the ECB rate.",
    schema: z.object({ currency: z.enum(["EUR", "USD"]), convert: z.boolean().optional() }),
    run: async ({ currency, convert }) => {
      setData({ currency, convert: convert ?? store.getState().data.convert });
      if (listed) setData({ coins: coins(listed, currency, store.getState().data.convert) });
      return rebuild();
    },
  }),
  set_tax_type: tool({
    description: "Set how German tax treats an asset of the series.",
    schema: z.object({ asset: z.string(), tax_type: z.enum(TAX_TYPES) }),
    run: ({ asset, tax_type }) => {
      set((s) => ({ run: { ...s.run, tax: { ...s.run.tax, assets: { ...s.run.tax.assets, [asset]: tax_type } } } }));
      return `${asset}: ${tax_type}`;
    },
  }),
  set_run: tool({
    description:
      "Set costs, allowance and the money: start capital (`initial`), a monthly amount (`monthly` > 0 saved, < 0 withdrawn, e.g. -1100 for a retiree's gap between pension and spending) and its yearly growth (`growth`, e.g. 0.02 for inflation). Every change re-runs the backtest. Advanced: `advanced: {start, end}` restricts everything, the test bench included, to a date window (periods outside are then not tested); `advanced: null` goes back to all data.",
    schema: z.strictObject(
      {
      advanced: z
        .object({ start: date.optional(), end: date.optional() })
        .nullable()
        .optional()
        .describe("a date window for everything, the bench included; null: all data"),
      cost_bps: z.number().min(0).max(500).optional(),
      order_fee: z.number().min(0).max(1000).optional(),
      allowance: z.number().min(0).optional(),
      initial: z.number().min(0).optional(),
      monthly: z.number().optional(),
      growth: z.number().min(-0.5).max(0.5).optional(),
      fresh: z.boolean().optional().describe("true: drop the depot lots set by depot_as_start and start from cash only"),
      pension: z
        .object({ from: date, monthly: z.number().min(0) })
        .nullable()
        .optional()
        .describe("a pension (or other income) from this date on, lowering the withdrawal by this much a month; null removes it"),
      church: z.union([z.literal(0), z.literal(0.08), z.literal(0.09)]).optional().describe("Kirchensteuer: 0.08 (Bavaria, Baden-Württemberg) or 0.09"),
      personal_rate: z.number().min(0).max(0.5).optional().describe("income tax rate incl. Soli on private sales (crypto, gold within a year)"),
      tax_mode: z.enum(["german", "none", "flat"]).optional().describe("german: German private investor (default; allowance, church tax, fund rules apply); none: no tax; flat: flat_rate on every realised gain and income"),
      flat_rate: z.number().min(0).max(0.99).optional().describe("the rate of tax_mode flat, e.g. 0.2"),
      },
      {
        error: (iss) =>
          iss.code === "unrecognized_keys" && iss.keys.some((k) => k === "start" || k === "end")
            ? "start and end are an advanced setting: {advanced: {start, end}}; without them every period is tested"
            : undefined,
      },
    ),
    run: ({ allowance, initial, monthly, growth, fresh, pension, church, personal_rate, tax_mode, flat_rate, advanced, ...rest }) => {
      const info = store.getState().series?.info;
      const s0 = store.getState().run;
      const window = advanced === null ? { start: undefined, end: undefined } : advanced === undefined ? {} : { start: advanced.start ?? s0.start, end: advanced.end ?? s0.end };
      const [start, end] = [("start" in window ? window.start : s0.start) ?? info?.first, ("end" in window ? window.end : s0.end) ?? info?.last];
      if (info && start && end && (start >= end || start > info.last || end < info.first))
        throw new Error(`The window must lie within the data (${info.first} to ${info.last}) and start before it ends; got ${start} to ${end}.`);
      set((s) => {
        const f = { ...NO_FLOWS, ...s.run.flows };
        const flows: Flows = { initial: initial ?? f.initial, monthly: monthly ?? f.monthly, growth: growth ?? f.growth };
        if (f.lots?.length && !fresh) flows.lots = f.lots;
        const steps = pension === undefined ? f.steps : pension && pension.monthly > 0 ? [[pension.from, pension.monthly] as [string, number]] : undefined;
        if (steps?.length) flows.steps = steps;
        const tax = { ...s.run.tax };
        if (allowance !== undefined) tax.allowance = allowance;
        if (church !== undefined) tax.church = church;
        if (personal_rate !== undefined) tax.personal_rate = personal_rate;
        if (tax_mode !== undefined) tax.mode = tax_mode;
        if (flat_rate !== undefined) tax.flat_rate = flat_rate;
        return { run: { ...s.run, ...rest, ...window, flows, tax }, survival: null };
      });
      const f = store.getState().run.flows!;
      const r = store.getState().run;
      return `Run settings: ${r.start || r.end ? `restricted to ${r.start ?? "first day"} to ${r.end ?? "last day"}` : "all data"}, start capital ${f.initial}${f.lots?.length ? ` cash plus ${f.lots.length} depot lots worth ${Math.round(startCapital(f) - f.initial)}` : ""}, monthly ${f.monthly}${f.growth ? ` rising ${(f.growth * 100).toFixed(1)}% a year` : ""}${f.steps?.length ? `, pension ${f.steps[0][1]} a month from ${f.steps[0][0]}` : ""}, costs ${r.cost_bps} bp + ${r.order_fee} per order, ${taxLabel(r.tax)}, allowance ${r.tax.allowance}${r.tax.church ? `, church tax ${r.tax.church * 100}%` : ""}${r.tax.personal_rate !== undefined ? `, personal rate ${(r.tax.personal_rate * 100).toFixed(1)}%` : ""}`;
    },
  }),
  set_strategy: tool({
    description: "Replace the whole strategy tree.",
    schema: z.object({ strategy }),
    run: async ({ strategy }) => {
      await applyStrategy(strategy as Strategy, []);
      return `Strategy: ${describeRule((strategy as Strategy).root)}`;
    },
  }),
  select_node: tool({
    description: "Select a node of the tree for editing.",
    schema: z.object({ path }),
    run: ({ path }) => {
      getAt(store.getState().strategy.root, path);
      set({ selected: path });
      return `Selected ${path.join(" / ") || "root"}`;
    },
  }),
  replace_node: tool({
    description: "Replace the node at `path` with another node of the same type.",
    schema: z.object({ path, node }),
    run: async ({ path, node }) => {
      const s = store.getState();
      const old = getAt(s.strategy.root, path);
      if (typeOf(node as Node) !== typeOf(old)) throw new Error(`A ${typeOf(old)} slot needs a ${typeOf(old)} node`);
      await applyStrategy({ ...s.strategy, root: replaceAt(s.strategy.root, path, node as Node) }, path);
      return `${nodeLabel(old)} replaced by ${nodeLabel(node as Node)}`;
    },
  }),
  set_field: tool({
    description:
      "Set one field of the node at `path` (e.g. a period or weights). A number field takes a number or a range {min, max} for the search to tune; weights are [[asset, weight 0..1 or range], ...].",
    schema: z.object({ path, field: z.string(), value: z.unknown() }),
    run: async ({ path, field, value }) => {
      const s = store.getState();
      const old = getAt(s.strategy.root, path)[field];
      const isNum = (v: unknown) => (typeof v === "number" && Number.isFinite(v)) || (typeof v === "object" && v !== null && "min" in v && "max" in v);
      if (isNum(old) && !isNum(value)) throw new Error(`${field} needs a number or a range {min, max}, not ${JSON.stringify(value)}`);
      const root = setField(s.strategy.root, path, field, value);
      await applyStrategy({ ...s.strategy, root });
      return `${FIELD_NAMES[field] ?? field.replace("_", " ")} set: now ${nodeLabel(getAt(root, path))}`;
    },
  }),
  set_rebalance: tool({
    description: "Set the drift band (fraction) and target-change threshold.",
    schema: z.object({ band: z.number().min(0).max(1).nullable(), threshold: z.number().min(0).max(1) }),
    run: ({ band, threshold }) => {
      set((s) => ({ strategy: { ...s.strategy, rebalance: { ...s.strategy.rebalance, band, threshold } } }));
      return "Rebalancing updated";
    },
  }),
  add_block: tool({
    description:
      "Put a building block on the node at `path` (what dragging a block onto a box does): a block of the same type replaces it; a condition on an allocation makes 'if condition then this else cash'; a volatility_target block wraps an allocation.",
    schema: z.object({ path, node }),
    run: async ({ path, node }) => {
      const s = store.getState();
      const r = dropOn(s.strategy.root, path, node as Node);
      await applyStrategy({ ...s.strategy, root: r.root }, r.selected);
      return r.what;
    },
  }),
  remove_node: tool({
    description: "Remove the node at `path`: a branch of a list goes, 'if' keeps its then branch, 'not' and a volatility target keep what they wrap.",
    schema: z.object({ path }),
    run: async ({ path }) => {
      const s = store.getState();
      const what = nodeLabel(getAt(s.strategy.root, path));
      const r = removeAt(s.strategy.root, path);
      await applyStrategy({ ...s.strategy, root: r.root }, r.selected);
      return `Removed ${what}`;
    },
  }),
  show_view: tool({
    description:
      "Show a section of the app (data, strategy, plan, depot, canvas, log); for strategy optionally the evaluation, the search results, or the search's regions. From an agent: while the user follows your view, their screen switches to the Agent panel with this section next to it; otherwise it is only recorded and offered to them.",
    schema: z.object({ view: z.enum(["data", "strategy", "plan", "depot", "canvas", "agent", "log"]), tab: z.enum(["evaluation", "results", "regions"]).optional() }),
    run: ({ view, tab }, source) => showView(view, tab, source),
  }),
  note: tool({
    description:
      "Show the user a short message (one to three sentences) in the Agent panel and as a banner over the current view; it replaces the previous note. With `choices` (button labels) the call waits up to 90 s for a click and returns the chosen label.",
    schema: z.object({ text: z.string().min(1).max(600), choices: z.array(z.string().min(1).max(40)).max(3).optional() }),
    run: async ({ text, choices = [] }) => {
      noteAnswer?.("");
      set((s) => ({ agent: { ...s.agent, note: { text, choices, time: new Date().toISOString(), answer: null } } }));
      if (!choices.length) return "Shown to the user";
      const answer = await new Promise<string>((resolve) => {
        const timer = setTimeout(() => resolve(""), NOTE_WAIT_MS);
        noteAnswer = (a) => {
          clearTimeout(timer);
          noteAnswer = null;
          resolve(a);
        };
      });
      return answer ? `The user chose: ${answer}` : "No answer yet; the note stays up";
    },
  }),
  annotate: tool({
    description:
      "Put a labelled marker at a date on the evaluation chart (Strategy view, evaluation). Markers belong to the current evaluation and go when it is recomputed. An empty label removes the marker at that date.",
    schema: z.object({ date, label: z.string().max(80) }),
    run: ({ date, label }) => {
      const ev = store.getState().evaluation;
      if (!ev) throw new Error("No evaluation on screen yet: call backtest first.");
      if (date < ev.dates[0] || date > ev.dates.at(-1)!) throw new Error(`The evaluation runs from ${ev.dates[0]} to ${ev.dates.at(-1)}.`);
      const marks = (ev.marks ?? []).filter((m) => m.date !== date);
      set({ evaluation: { ...ev, marks: label ? [...marks, { date, label }] : marks } });
      return label ? `Marked ${date}: ${label}` : `Removed the marker at ${date}`;
    },
  }),
  get_state: tool({
    description:
      "What the app holds now, as JSON: the view, the loaded data, run settings, the strategy tree, the evaluation's key figures and markers, the search status and front, and the note's answer. Not the depot (get_depot).",
    schema: z.object({}),
    run: async () => {
      // An edit runs after a short pause; answer with its result, not the one before.
      if (store.getState().series) await runBacktest().catch(() => {});
      return JSON.stringify(describe(store.getState()));
    },
  }),
  backtest: tool({
    description:
      "Run the current strategy after German tax on the run window, with buy and hold of its first asset as the benchmark and every pinned rule next to it. The app also does this by itself after every change.",
    schema: z.object({}),
    run: () => runBacktest(),
  }),
  compare_add: tool({
    description:
      "Pin a rule to the comparison: the current strategy (default), a given `strategy`, or buy and hold of `asset`, with the current money settings (start, monthly, growth), which it keeps. Pinned rules run on the current window, are drawn on the evaluation chart and listed with their figures. At most six.",
    schema: z.object({ name: z.string().min(1).max(80).optional(), asset: z.string().optional(), strategy: strategy.optional() }),
    run: ({ name, asset, strategy: given }) => {
      const s = store.getState();
      if (asset && !s.series?.info.assets.includes(asset)) throw new Error(`${asset} is not in the loaded data`);
      const strategy: Strategy = asset ? { root: { kind: "weights", mix: [[asset, 1]] }, rebalance: { band: 0.05 } } : ((given as Strategy | undefined) ?? s.strategy);
      const f = { ...NO_FLOWS, ...s.run.flows };
      const money = f.monthly ? ` · ${f.monthly > 0 ? "+" : "−"}${Math.abs(f.monthly)} a month` : "";
      const label = name ?? clipName(`${asset ? `Buy and hold ${asset}` : describeRule(strategy.root)}${money}`);
      if (s.compare.length >= 6) throw new Error("Six rules are pinned already; remove one first.");
      if (asset && asset === s.evaluation?.benchmark_asset && JSON.stringify(f) === JSON.stringify({ ...NO_FLOWS, ...s.run.flows }))
        throw new Error(`Buy and hold ${asset} is on the chart already as the benchmark.`);
      set({ compare: [...s.compare.filter((c) => c.name !== label), { name: label, strategy, flows: f }] });
      return `Pinned ${label}`;
    },
  }),
  compare_remove: tool({
    description: "Unpin a rule from the comparison by its name; without a name, unpin all.",
    schema: z.object({ name: z.string().optional() }),
    run: ({ name }) => {
      if (name && !store.getState().compare.some((c) => c.name === name))
        throw new Error(`No pinned rule named "${name}"; pinned: ${store.getState().compare.map((c) => c.name).join("; ") || "none"}`);
      set((s) => ({ compare: name ? s.compare.filter((c) => c.name !== name) : [] }));
      return name ? `Unpinned ${name}` : "Comparison cleared";
    },
  }),
  save_strategy: tool({
    description:
      "Save the current strategy in the library under `name` (the same name replaces it), with what its test bench showed (holdout) and, if it came from the last search, that search's cross-validation. The Plan's phases pick strategies from the library.",
    schema: z.object({ name: z.string().min(1).max(80) }),
    run: ({ name }) => {
      const s = store.getState();
      const series = needSeries();
      const benched = s.bench?.report && JSON.stringify(JSON.parse(s.bench.key)[0]) === JSON.stringify(s.strategy) ? s.bench.report : null;
      const fromSearch = s.gp.candidates.some((c) => JSON.stringify(c.strategy) === JSON.stringify(s.strategy));
      const t = s.searchTest && "paths" in s.searchTest && fromSearch ? s.searchTest : null;
      const beat = t?.paths.filter((p) => (p.runs[0]?.cagr ?? -Infinity) > Math.max(...p.runs.slice(1).map((x) => x.cagr ?? -Infinity))).length;
      library.save({
        name,
        strategy: s.strategy,
        assets: [...assetsUsed(s.strategy.root)],
        saved: new Date().toISOString(),
        data: `${series.name} · ${series.info.last}`,
        checks: {
          ...(benched && { holdout: { all_tax: benched.holdout.strategy.all_tax, benchmark: benched.benchmark, benchmark_all_tax: benched.holdout.benchmark.all_tax } }),
          ...(t && { cpcv: { beat: beat!, of: t.paths.length } }),
        },
      });
      set({ library: library.list() });
      return `Saved ${name}${benched ? `; holdout ${fmt(benched.holdout.strategy.all_tax)} a year all tax paid vs ${benched.benchmark} ${fmt(benched.holdout.benchmark.all_tax)}` : "; no test bench of it yet"}`;
    },
  }),
  load_strategy: tool({
    description: "Make a strategy from the library the current one.",
    schema: z.object({ name: z.string() }),
    run: async ({ name }) => {
      const e = library.get(name);
      if (!e) throw new Error(`No saved strategy named "${name}"; saved: ${library.list().map((x) => x.name).join("; ") || "none"}`);
      await applyStrategy(e.strategy, []);
      return `Loaded ${name}`;
    },
  }),
  delete_strategy: tool({
    description: "Remove a strategy from the library.",
    schema: z.object({ name: z.string() }),
    run: ({ name }) => {
      if (!library.get(name)) throw new Error(`No saved strategy named "${name}"`);
      library.remove(name);
      set({ library: library.list() });
      return `Deleted ${name}`;
    },
  }),
  import_strategies: tool({
    description: "Add the strategies of a library file (as exported) to the library; a name already there is replaced.",
    schema: z.object({ json: z.string() }),
    run: ({ json }) => {
      const { added, replaced } = library.import(json);
      set({ library: library.list() });
      return `Library: ${added} added, ${replaced} replaced`;
    },
  }),
  compare_open: tool({
    description: "Make a pinned rule the current strategy again.",
    schema: z.object({ name: z.string() }),
    run: ({ name }) => {
      const c = store.getState().compare.find((x) => x.name === name);
      if (!c) throw new Error(`No pinned rule named ${name}`);
      set({ strategy: c.strategy, selected: [] });
      return `Opened ${name}`;
    },
  }),
  futures: tool({
    description: `Run the current strategy on ${FAN.paths} resampled futures of \`years\` (default ${FAN.years}, up to 40) from the start capital with the run's monthly amounts (takes seconds) and show the fan.`,
    schema: z.object({ years: z.number().int().min(1).max(40).default(FAN.years) }),
    run: ({ years }) => runFutures(years),
  }),
  max_withdrawal: tool({
    description:
      "Find the highest monthly withdrawal (growing yearly by the run's growth) that the current rule could have paid over the whole window, from the start capital, leaving `keep` (fraction of the start capital, default 0) at the end after selling and tax, and set it as the monthly amount.",
    schema: z.object({ keep: z.number().min(0).max(2).default(0) }),
    run: async ({ keep }) => {
      needSeries();
      const was = store.getState().run.flows?.monthly ?? 0;
      const m = await maxWithdrawal(keep);
      set((s) => ({ run: { ...s.run, flows: { ...NO_FLOWS, ...s.run.flows, monthly: -m } } }));
      const f = store.getState().run.flows!;
      return `Highest monthly withdrawal over the window: ${m} (${((m * 12) / startCapital(f) * 100).toFixed(1)}% of the start a year)${keep ? `, keeping ${keep * 100}% of the start` : ""}; set as the monthly amount${was > 0 ? ` (replacing the saving of ${was} a month)` : ""}`;
    },
  }),
  survival: tool({
    description:
      "Run the current rule and money (start capital, monthly withdrawal, growth, pension) from every start year of the loaded data for `years` years and report in how many the money lasted: the historical chance that a withdrawal plan holds.",
    schema: z.object({ years: z.number().int().min(5).max(50).default(25) }),
    run: async ({ years }) => {
      set({ busy: "survival" });
      const r = await survival(years).finally(() => store.getState().busy === "survival" && set({ busy: null }));
      set({ survival: r });
      const ok = r.rows.filter((x) => x.lasted).length;
      const bad = r.rows.filter((x) => !x.lasted).map((x) => `${x.start.slice(0, 4)} (ran out ${x.ran_out})`);
      return `Lasted ${years} years in ${ok} of ${r.rows.length} start years${bad.length ? `; ran out when starting in ${bad.join(", ")}` : ""}`;
    },
  }),
  optimise: tool({
    description:
      "Search strategy trees after tax for regions that work (plateaus), not one tuned winner. Each rule is scored over the historical training set (the training years, its three eras, rolling start dates) and judged by `aggregate` of the objective over it (default p25: a bad case, not the average); a few regime-resampled histories give a separate robustness figure. The last 20 % of the window (at least 3 years) is held out automatically; `split` (advanced) sets the first test date instead. Stage 1 evolves tree shapes (mode new builds whole rules from `kinds`; open branches {kind:'open', type:'bool'|'allocation'} are filled); its robust score is the mean score of a tree's neighbours (numbers within `robust.radius` of their range). Stage 2 then tunes the numbers of the best `shapes` shapes, `stage2_budget` trials each: even coverage, then TPE (`sampling` adaptive), or a regular grid at `step` (uniform: a share of each range, or {path: step} by the numbers' paths). A rule with only number ranges {min, max} (mode tune) runs stage 2 alone. Regions: search_regions, or show_view tab regions.",
    schema: z.object({
      population: z.number().int().min(4).max(500).default(60),
      generations: z.number().int().min(1).max(500).default(40),
      split: date.optional().describe("advanced: the first test date instead of the automatic holdout"),
      objective: z.enum(["cagr", "sharpe", "calmar"]).default("cagr"),
      aggregate: z.enum(["median", "p25", "p10", "worst"]).default("p25"),
      mode: z.enum(["tune", "new"]).optional(),
      assets: z.array(z.string()).min(1).optional(),
      kinds: z.array(z.string()).optional(),
      max_depth: z.number().int().min(1).max(8).default(5),
      seed: z.number().int().min(0).default(0),
      shapes: z.number().int().min(0).max(20).optional().describe("shapes tuned in stage 2 (default 6, 0: none)"),
      stage2_budget: z.number().int().min(1).max(20000).optional().describe("trials per shape in stage 2 (default 1500)"),
      sampling: z.enum(["adaptive", "uniform"]).optional(),
      step: z.union([z.number().positive().max(1), z.record(z.string(), z.number().positive())]).optional().describe("uniform only: a share of every range, or an absolute step per number path"),
      robust: z
        .object({ radius: z.number().positive().max(1).optional(), neighbours: z.number().int().min(1).max(50).optional(), delta: z.number().min(0).optional() })
        .optional()
        .describe("neighbourhood radius (share of a range; default per shape: 0.1 up to 3 numbers, more above so about `neighbours` points fall in it at stage2_budget trials), neighbours a robust score should rest on (5), region depth below the best (default the larger of 0.5 pp for CAGR and the shape's noise: the median spread of neighbouring scores)"),
    }),
    run: async ({ mode, ...a }, _source, signal) => {
      const series = needSeries();
      const s = store.getState();
      const tune = mode ? mode === "tune" : hasOpen(s.strategy.root);
      // Tuning numbers only: buy and hold of the rule's own assets is the yardstick, not of every loaded series.
      const assets = a.assets ?? (tune && !hasOpenBranch(s.strategy.root) ? [...assetsUsed(s.strategy.root)] : series.info.assets);
      const badKinds = (a.kinds ?? []).filter((k) => !SEARCH_KINDS.includes(k));
      if (badKinds.length) throw new Error(`Unknown building blocks: ${badKinds.join(", ")}. Known: ${SEARCH_KINDS.join(", ")}`);
      if (tune && !hasOpen(s.strategy.root)) throw new Error("Nothing to tune: mark a number (a range {min, max}) or put an open branch in the rule first, or use mode new.");
      const unknown = assets.filter((x) => !series.info.assets.includes(x));
      if (unknown.length) throw new Error(`Not in the loaded data: ${unknown.join(", ")}`);
      const split = a.split ?? (await needEngine().holdout(s.run, {}));
      const holdoutKey = JSON.stringify([series.name, series.info.last, s.run.start, s.run.end, split]);
      if (holdoutKey !== holdoutTrials.key) holdoutTrials = { key: holdoutKey, searches: 0, sharpes: [] };
      const spec = { ...searchSpec({ ...a, assets }, s.run, tune ? s.strategy : undefined), earlier_sharpes: holdoutTrials.sharpes };
      const ctl = (gpAbort = new AbortController());
      signal?.addEventListener("abort", () => ctl.abort());
      set({ gp: { ...initial.gp, status: "running", split, template: spec.template ?? null, args: { ...a, assets }, spec }, candidate: null, tab: "results", searchTest: null });
      needEngine()
        .gpTraining(spec)
        .then((t) => set((st) => ({ gp: { ...st.gp, labels: t.labels } })))
        .catch(() => {});
      try {
        const res = await needEngine().optimise(
          spec,
          (g) => {
            set((st) => ({ gp: told(st.gp, g) }));
            void testRegions(false);
          },
          gpAbort.signal,
        );
        if (holdoutTrials.key === holdoutKey) holdoutTrials = { key: holdoutKey, searches: holdoutTrials.searches + 1, sharpes: [...holdoutTrials.sharpes, ...res.sharpes] };
        const from = res.split ?? split;
        const test: RunSpec = { ...s.run, start: from };
        const holdout = (st: Strategy) => needEngine().backtest(st, test).catch(() => null);
        const allTax = (h: BacktestResult) => returnIfSold(h.dates, { ...NO_FLOWS, ...test.flows }, h.liquidation_value);
        // Only the start dates and resampled histories: no periods, synthetic markets or crises (the same draws as the full bench).
        const light = { objective: a.objective, benchmark: assets[0], folds: 0, synthetic: [], crisis_threshold: 1 };
        const benchOf = (st: Strategy) => needEngine().bench(st, s.run, light).catch(() => null);
        const [tested, benched, reports] = await Promise.all([
          Promise.all(res.front.map((f) => holdout(f.strategy))),
          Promise.all(assets.map((asset) => holdout({ root: { kind: "weights", mix: [[asset, 1]] }, rebalance: { band: 0.05 } }))),
          Promise.all(res.front.map((f) => benchOf(f.strategy))),
        ]);
        const candidates: Candidate[] = res.front.map((f, i) => {
          const h = tested[i];
          return {
            strategy: f.strategy,
            objective: f.objectives[0],
            max_drawdown: f.objectives[1],
            nodes: -(f.objectives[2] ?? 0),
            holdout: h && { all_tax: allTax(h), cagr: h.metrics.cagr, sharpe: h.metrics.sharpe, max_drawdown: h.metrics.max_drawdown },
            starts_p25: reports[i]?.starts.p25 ?? null,
            resampled_p25: reports[i]?.boot.p25 ?? null,
          };
        });
        const benchmarks: State["gp"]["benchmarks"] = assets.flatMap((asset, i) => {
          const h = benched[i];
          return h ? [{ name: `Buy and hold ${asset}`, all_tax: allTax(h), cagr: h.metrics.cagr, sharpe: h.metrics.sharpe, max_drawdown: h.metrics.max_drawdown }] : [];
        });
        set((st) => ({
          gp: {
            ...st.gp,
            status: "done",
            split: from,
            candidates,
            benchmarks,
            deflated_sharpe: res.deflated_sharpe,
            n_evaluated: res.n_evaluated,
            pbo: res.pbo,
            spa_pvalue: res.spa_pvalue,
            overfit_trials: res.overfit_trials,
            training_runs: res.training_runs,
            searches: holdoutTrials.searches,
            trials: holdoutTrials.sharpes.length,
            regions: res.regions ?? st.gp.regions,
          },
        }));
        void testRegions(true);
        const warn = noWinner(res.pbo);
        return `${warn ? `${warn} ` : ""}${res.n_evaluated} trees evaluated on ${res.training_runs} training runs each (judged by ${a.aggregate}), ${candidates.length} on the Pareto front, tested from ${from}; deflated Sharpe of the best ${res.deflated_sharpe?.toFixed(2) ?? "n/a"}, PBO ${res.pbo?.toFixed(2) ?? "n/a"}, SPA p-value ${res.spa_pvalue?.toFixed(2) ?? "n/a"}${holdoutTrials.searches > 1 ? `; search ${holdoutTrials.searches} judged by these test years, the deflated Sharpe counts all ${holdoutTrials.sharpes.length} rules of them` : ""}`;
      } catch (e) {
        const stopped = gpAbort?.signal.aborted;
        set((st) => ({ gp: { ...st.gp, status: stopped ? "stopped" : "error", message: String((e as Error).message ?? e) } }));
        if (stopped) return "Optimisation stopped";
        throw e;
      } finally {
        gpAbort = null;
      }
    },
  }),
  bench: tool({
    description:
      "Run the current rule through the test bench (the app also does this by itself after every change): the holdout (last 20 %, at least 3 years) and the training years in equal periods (seen data, not a walk-forward) next to buy and hold, the objective over every start date, resampled and synthetic histories (Student-t, regimes, stagnation, wraparound), each crisis of the benchmark, and the rule with its numbers ±10 %, one bar late and at double costs. Figures only, no verdict.",
    schema: z.object({}),
    run: (_args, _source, signal) => runBench(true, signal),
  }),
  test_search: tool({
    description:
      "Test the search procedure itself by combinatorial purged cross-validation (slow: one full search per split, 15 for 6 blocks): the training years are cut into `groups` blocks; for every pair of blocks the last search reruns with its settings on the other blocks and its best rule runs unchanged on the pair. The tested blocks join into complete histories (5 for 6 blocks), each out of sample throughout and run as one depot (sold once, at the end), next to buy and hold of the search's assets and the pinned rules.",
    schema: z.object({ groups: z.number().int().min(4).max(8).default(6) }),
    run: async ({ groups }, _source, signal) => {
      const s = store.getState();
      if (!s.gp.args) throw new Error("Run a search first: test_search reruns it on each split.");
      if (s.gp.status === "running") throw new Error("Wait for the search to finish.");
      const spec = searchSpec(s.gp.args, s.run, s.gp.template ?? undefined);
      const cpcv: Cpcv = { groups, test_groups: 2 };
      const of = (groups * (groups - 1)) / 2;
      let done = 0;
      set({ searchTest: { done, of } });
      try {
        const splits = await Promise.all(
          Array.from({ length: of }, (_, k) =>
            needEngine()
              .cpcvSplit(spec, cpcv, k, signal)
              .then((r) => (set({ searchTest: { done: ++done, of } }), r)),
          ),
        );
        const pinned = s.compare.map((c) => ({ name: c.name, strategy: c.strategy }));
        const res: CpcvResult = { ...(await needEngine().cpcvPaths(spec, cpcv, splits, pinned)), groups };
        set({ searchTest: res });
        const beat = res.paths.filter((p) => (p.runs[0]?.cagr ?? -Infinity) > Math.max(...p.runs.slice(1).map((x) => x.cagr ?? -Infinity))).length;
        return `${of} searches on ${groups - 2} of ${groups} blocks of ${res.from} to ${res.to}; the search's picks beat every comparison (buy and hold of its assets, the pinned rules) on ${beat} of ${res.paths.length} complete out-of-sample histories, CAGR ${res.paths.map((p) => fmt(p.runs[0]?.cagr)).join(", ")} (${res.paths[0]?.runs.slice(1).map((r) => `${r.name} ${fmt(r.cagr)}`).join(", ")})`;
      } catch (e) {
        set({ searchTest: null });
        throw e;
      }
    },
  }),
  search_regions: tool({
    description:
      "The regions the last (or running) search found: per tree shape (most robust first) its connected regions of numbers whose robust score is within delta of the best, with each number's interval, size, centre and the centre's robust score, score and drawdown; whether the shape was tuned in stage 2 and its region is stable. The suggested rule is the first region's centre of the first shape (pin_region pins a centre for comparison).",
    schema: z.object({}),
    run: () => {
      const gp = store.getState().gp;
      if (!gp.regions.length && gp.status === "idle") throw new Error("No search has run yet.");
      const where = gp.status === "running" ? `running, stage ${gp.stage}, ${gp.archive.points.length} trees so far` : `${gp.status}, ${gp.archive.points.length} trees`;
      const test = (c: RegionComponent) => {
        const h = gp.holdouts[JSON.stringify(c.centre)];
        return h === "running" ? "being tested" : h ? `${fmt(h.all_tax)} a year all tax paid, drawdown ${fmt(h.max_drawdown)}` : "";
      };
      return `Search ${where}.\n${regionsText(gp.regions, (st) => describeRule(st.root), fmt, test, { labels: gp.labels, pbo: gp.pbo })}`;
    },
  }),
  search_sensitivity: tool({
    description:
      "What drives the last search's score and where it is flat, per number of a shape (`shape` index from search_regions, from 0): importance (share of the score's spread the number explains alone), the flat range (bins within the region depth of the best bin), the range flat in every era, and the mean score per bin. Rough under adaptive sampling (numbers move together); clean with sampling uniform.",
    schema: z.object({ shape: z.number().int().min(0).default(0) }),
    run: ({ shape }) => {
      const gp = store.getState().gp;
      const r = gp.regions[shape];
      if (!r) throw new Error(gp.regions.length ? `No shape ${shape}` : "No search has run yet.");
      return sensitivityText(r, sensitivity(gp.archive, r), gp.args?.sampling === "uniform", fmt);
    },
  }),
  sweep_rule: tool({
    description:
      "How far each number of a rule (the current strategy by default, `strategy`, or with `centre` the suggested region centre) can move on its own: one number at a time over `steps` values of its range, the others kept, each trial scored on the last search's training set (not added to the search). Per number: the range where the score stays within the region depth of the rule's own, the same in every era, and the best value along the line. Answers 'where is it stable around my rule'; search_sensitivity averages over all settings instead.",
    schema: z.object({ strategy: strategy.optional(), centre: z.boolean().default(false), steps: z.number().int().min(3).max(41).default(11) }),
    run: async ({ strategy: given, centre, steps }) => {
      const s = store.getState();
      if (!s.gp.spec || !s.gp.archive.points.length) throw new Error("No search has run yet.");
      const st = centre ? s.gp.regions[0]?.components[0]?.centre : ((given as Strategy | undefined) ?? s.strategy);
      if (!st) throw new Error("The search has no region yet.");
      set((x) => ({ gp: { ...x.gp, sweep: "running" } }));
      try {
        const sw = await needEngine().gpSweep(st, steps, s.gp.spec);
        set((x) => ({ gp: { ...x.gp, sweep: sw } }));
        const r = sw && store.getState().gp.regions.find((x) => x.shape === sw.shape);
        return sw && r ? sweepText(sw, r, s.gp.labels, fmt) : "The search evaluated no tree of this rule's shape: its tree differs from the searched ones in more than the numbers the search moved.";
      } catch (e) {
        set((x) => ({ gp: { ...x.gp, sweep: null } }));
        throw e;
      }
    },
  }),
  locate_rule: tool({
    description:
      "Where a rule (the current strategy by default, or `strategy`) lies in the last search's archive, without running it: the mean score of the evaluated trees around it (and per era), its rank among the shape's trees, its own score if it was evaluated, and whether it lies in a region (which numbers lie outside). For checking a hand-made rule against a search over the same tree with open numbers.",
    schema: z.object({ strategy: strategy.optional() }),
    run: async ({ strategy: given }) => {
      const s = store.getState();
      if (!s.gp.archive.points.length) throw new Error("No search has run yet.");
      const l = await needEngine().gpLocate((given as Strategy | undefined) ?? s.strategy);
      return locatedText(l, s.gp.regions, s.gp.labels, fmt);
    },
  }),
  pin_region: tool({
    description: "Pin the centre of a region (`shape` and `region` indices from search_regions, from 0) to the comparison, with the current money settings.",
    schema: z.object({ shape: z.number().int().min(0).default(0), region: z.number().int().min(0).default(0), name: z.string().min(1).max(80).optional() }),
    run: ({ shape, region, name }) => {
      const s = store.getState();
      const c = s.gp.regions[shape]?.components[region];
      if (!c) throw new Error(`No region ${region} of shape ${shape}`);
      const label = name ?? clipName(`Region ${shape + 1}.${region + 1}: ${describeRule(c.centre.root)}`);
      if (s.compare.length >= 6 && !s.compare.some((x) => x.name === label)) throw new Error("Six rules are pinned already; remove one first.");
      set({ compare: [...s.compare.filter((x) => x.name !== label), { name: label, strategy: c.centre, flows: { ...NO_FLOWS, ...s.run.flows } }] });
      return `Pinned ${label}`;
    },
  }),
  stop_optimise: tool({
    description: "Stop a running optimisation.",
    schema: z.object({}),
    run: () => {
      gpAbort?.abort();
      return gpAbort ? "Stopping" : "Nothing is running";
    },
  }),
  open_candidate: tool({
    description: "Make a Pareto-front tree the current strategy and backtest it over the whole window.",
    schema: z.object({ index: z.number().int().min(0) }),
    run: async ({ index }) => {
      const c = store.getState().gp.candidates[index];
      if (!c) throw new Error(`No candidate ${index}`);
      set({ strategy: c.strategy, selected: [], evaluation: null, fan: null, candidate: index });
      return `Opened candidate ${index + 1} (${c.nodes} nodes). ${await runBacktest()}`;
    },
  }),
  import_depot: tool({
    description: "Read a broker export (Trade Republic or the generic CSV) and report holdings and tax if sold.",
    schema: z.object({
      csv: z.string(),
      format: z.enum(["trade_republic", "generic"]).optional(),
      as_of: date.optional(),
      allowance: z.number().min(0).default(1000),
    }),
    run: async ({ csv, format, as_of, allowance }) => {
      const header = csv.replace(/^\uFEFF/, "").split(/\r?\n/, 1)[0].toLowerCase().split(/[,;]/).map((c) => c.trim());
      return runDepot({
        csv,
        format: format ?? (header.includes("kind") ? "generic" : "trade_republic"),
        as_of: as_of ?? new Date().toISOString().slice(0, 10),
        allowance,
        tax_types: {},
      });
    },
  }),
  map_depot: tool({
    description: "Say which loaded asset stands for each depot security (`map`: security -> asset); unmapped ones are guessed from the name (region, leverage, USD) and tax type. depot_as_start and a plan from the depot use it.",
    schema: z.object({ map: z.record(z.string(), z.string()) }),
    run: ({ map }) => {
      const s = store.getState();
      if (!s.depot) throw new Error("Import a broker export first (Depot).");
      const assets = needSeries().info.assets;
      const bad = Object.values(map).filter((a) => !assets.includes(a));
      if (bad.length) throw new Error(`Not in the loaded data: ${bad.join(", ")}`);
      const depotMap = { ...s.depotMap, ...map };
      set({ depotMap });
      const by = new Map<string, number>();
      for (const l of depotLots(s.depot, assets, depotMap)) by.set(l.asset, (by.get(l.asset) ?? 0) + l.value);
      return `Depot on the loaded assets: ${[...by].map(([a, v]) => `${a} ${Math.round(v)}`).join(", ")}`;
    },
  }),
  depot_as_start: tool({
    description:
      "Start the strategy from the imported depot: its open lots (today's value, cost and purchase date, so selling them later pays the tax on their gains) mapped onto the loaded assets (`map`: security -> asset; unmapped ones are guessed from the tax type and name), its cash, and the holdings as fixed weights. Optional `monthly` (e.g. -1100 to withdraw). set_run {fresh: true} drops the lots again.",
    schema: z.object({ map: z.record(z.string(), z.string()).optional(), monthly: z.number().optional() }),
    run: ({ map = {}, monthly }) => {
      const s = store.getState();
      const d = s.depot;
      if (!d) throw new Error("Import a broker export first (Depot).");
      const assets = needSeries().info.assets;
      const bad = Object.values(map).filter((a) => !assets.includes(a));
      if (bad.length) throw new Error(`Not in the loaded data: ${bad.join(", ")}`);
      map = { ...s.depotMap, ...map };
      const total = d.positions.reduce((t, p) => t + p.value, 0) + Math.max(0, d.cash);
      if (total <= 0) throw new Error("The depot has no value.");
      const by = new Map<string, number>();
      for (const p of d.positions) {
        const a = map[p.security] ?? guessAsset(p.security, d, assets);
        by.set(a, (by.get(a) ?? 0) + p.value);
      }
      const mix = [...by].map(([a, v]): [string, number] => [a, Math.floor((v / total) * 1000) / 1000]);
      const lots = depotLots(d, assets, map);
      const f = { ...NO_FLOWS, ...s.run.flows };
      const cash = Math.max(0, Math.round(d.cash));
      set({
        strategy: { root: { kind: "weights", mix }, rebalance: { band: 0.05 } },
        selected: [],
        run: { ...s.run, flows: { ...f, dated: undefined, initial: cash, lots, monthly: monthly ?? f.monthly } },
        depotMap: map,
      });
      const gain = lots.reduce((t, l) => t + l.value - l.cost, 0);
      return `Strategy: ${mix.map(([a, w]) => `${Math.round(w * 100)}% ${a}`).join(", ")} from ${Math.round(total)} (${lots.length} lots with ${Math.round(gain)} gain not yet taxed, ${cash} cash)${monthly ? `, ${monthly} a month` : ""}`;
    },
  }),
  depot_compare: tool({
    description:
      "Run the same money as the depot's own purchases and sales (on their dates) through buy and hold of `asset`, or through the current strategy when no asset is given, and show it next to the depot's value. Needs loaded data covering the depot's dates.",
    schema: z.object({ asset: z.string().optional() }),
    run: async ({ asset }) => {
      const s = store.getState();
      const d = s.depot;
      if (!d) throw new Error("Import a broker export first (Depot).");
      const series = needSeries();
      if (asset && !series.info.assets.includes(asset)) throw new Error(`${asset} is not in the loaded data`);
      const dated = investFlows(d);
      if (!dated.length) throw new Error("The depot has no purchases.");
      const start = dated[0][0] < series.info.first ? series.info.first : dated[0][0];
      const end = d.as_of > series.info.last ? series.info.last : d.as_of;
      if (start >= end) throw new Error(`The loaded data (${series.info.first} to ${series.info.last}) does not cover the depot's dates.`);
      const strategy: Strategy = asset ? { root: { kind: "weights", mix: [[asset, 1]] }, rebalance: { band: 0.05 } } : s.strategy;
      const r = await needEngine().backtest(strategy, { ...s.run, start, end, flows: { initial: 0, monthly: 0, growth: 0, dated } });
      const name = asset ? `Same money in ${asset}` : "Same money in your rule";
      set((x) => ({ depotRuns: [...x.depotRuns.filter((o) => o.name !== name), { name, dates: r.dates, equity: r.equity, liquidation_value: r.liquidation_value, total_tax: r.total_tax }] }));
      const early = dated[0][0] < series.info.first ? ` (purchases before ${series.info.first} land on that day)` : "";
      return `${name}: value if sold ${Math.round(r.liquidation_value ?? 0)} on ${end}${early}`;
    },
  }),
  // --- Plan view (plan.ts) ---
  set_plan: tool({
    description:
      "Set the life plan (Plan view): start capital, horizon, birth month, the profile (net salary until a month and spending, statutory pension from Entgeltpunkte or its known net amount, a home and its sale, named events), a Notgroschen kept outside the depot, and the phases on the timeline: each holds a mix of loaded assets, today's weights or a saved strategy (save_strategy), starts at a month, once a capital is reached or at an event, gets there at once, in monthly steps or via new money, and may withdraw a monthly need or change the saving. Optional: a goal and open numbers for search_plan. Only the fields given change; `phases` and `open` are replaced whole.",
    schema: planForm.partial(),
    run: (patch) => setPlan(patch),
  }),
  run_plan: tool({
    description:
      "Run the plan on resampled futures of the loaded data, after German tax (takes seconds): value after tax at the end (P5, median, P95, also in today's money), the share of futures in which the income lasted, survival to ages and the median age the money runs out; shown in the Plan view.",
    schema: z.object({}),
    run: async (_args, _source, signal) => {
      set({ view: store.getState().view === "agent" ? "agent" : "plan" });
      return runPlan(planContext(), signal);
    },
  }),
  plan_withdrawal: tool({
    description:
      "Find the highest monthly spending (today's money, the pension deducted) that `confidence` of the plan's futures pay to the horizon; `apply` sets it as the plan's spending. Runs the plan a dozen times (tens of seconds).",
    schema: z.object({ confidence: z.number().min(0.5).max(1).default(0.9), apply: z.boolean().default(false) }),
    run: async ({ confidence, apply }, _source, signal) => {
      const m = await findWithdrawal(planContext(), confidence, () => signal?.throwIfAborted());
      if (apply) setPlan(withWithdrawal(planStore.getState().form, m));
      return `Highest monthly spending that ${Math.round(confidence * 100)}% of the futures pay: ${m} in today's money${apply ? "; set as the plan's spending" : ""}`;
    },
  }),
  search_plan: tool({
    description:
      "Search the plan's open numbers (set_plan open: JSON pointers with ranges, e.g. a phase's start month or capital, the saving, a mix weight) for its goal (set_plan goal) with a TPE study over `budget` candidates, each run on the plan's futures; the best is then run on fresh futures and both figures are reported (how much luck the search found). `apply` writes the numbers into the plan. Takes minutes; a job.",
    schema: z.object({ budget: z.number().int().min(4).max(500).default(64), apply: z.boolean().default(false) }),
    run: async ({ budget, apply }, _source, signal) => {
      set({ view: store.getState().view === "agent" ? "agent" : "plan" });
      const ctl = (planAbort = new AbortController());
      signal?.addEventListener("abort", () => ctl.abort());
      try {
        return await searchPlan(planContext(), budget, apply, ctl.signal);
      } finally {
        if (planAbort === ctl) planAbort = null;
      }
    },
  }),
  stop_plan_search: tool({
    description: "Stop a running plan search.",
    schema: z.object({}),
    run: () => {
      planAbort?.abort();
      return planAbort ? "Stopping" : "Nothing is running";
    },
  }),
  apply_plan_search: tool({
    description: "Write the last plan search's numbers into the plan.",
    schema: z.object({}),
    run: () => {
      applySearch();
      return describeForm(planStore.getState().form);
    },
  }),
  job_status: tool({
    description: "State of a job started by a long call (optimise, bench, test_search, run_plan, plan_withdrawal, search_plan): running (with the search's generation), done, error or stopped, and its age in seconds.",
    schema: z.object({ id: z.number().int() }),
    run: ({ id }) => {
      const j = needJob(id);
      const s = store.getState();
      const g = s.gp.history.at(-1);
      const progress = j.status === "running" && j.tool === "optimise" && s.gp.status === "running" && g ? `, generation ${g.generation + 1} of ${s.gp.args?.generations}` : "";
      return `Job ${id} (${j.tool}): ${j.status}${progress}, ${Math.round((Date.now() - j.started) / 1000)} s`;
    },
  }),
  job_result: tool({
    description: "The answer of a finished job, as the tool would have given it; an error while it still runs.",
    schema: z.object({ id: z.number().int() }),
    run: ({ id }) => {
      const j = needJob(id);
      if (j.status === "stopped") return `Job ${id} was stopped. ${j.entry?.message ?? ""}`.trim();
      if (!j.entry) throw new Error(`Job ${id} (${j.tool}) is still running; poll job_status {"id": ${id}}.`);
      if (!j.entry.ok) throw new Error(j.entry.message);
      return j.entry.message;
    },
  }),
  job_cancel: tool({
    description: "Stop a running job: a search (optimise), plan_withdrawal and search_plan stop within a step, bench, test_search and run_plan at once.",
    schema: z.object({ id: z.number().int() }),
    run: ({ id }) => {
      const j = needJob(id);
      if (j.entry) return `Job ${id} has already ended: ${j.status}`;
      j.stop.abort();
      return `Stopping job ${id}`;
    },
  }),
  get_depot: tool({
    description:
      "The imported depot, only while the user allows it (switch in the Agent panel): date, cash, value, cost, gain, tax if all sold today, positions (value, cost, taxable gain, tax if sold now, weight) and the tax withheld per year next to the tax ledger.",
    schema: z.object({}),
    run: () => {
      const s = store.getState();
      if (!s.agent.depot) throw new Error("The user has not let you read the depot. Ask them to switch on \"Let the agent read my depot\" in the Agent panel.");
      const d = s.depot;
      if (!d) throw new Error("No depot imported yet: the user drops a broker export on the Depot view.");
      const names = new Map(d.securities.map((x) => [x.security, x.name]));
      const sum = (f: (p: Position) => number) => d.positions.reduce((t, p) => t + f(p), 0);
      return JSON.stringify({
        as_of: d.as_of,
        cash: d.cash,
        value: sum((p) => p.value),
        cost: sum((p) => p.cost),
        gain: sum((p) => p.value - p.cost),
        tax_if_sold_now: sum((p) => p.tax_if_sold_now),
        positions: d.positions.map(({ security, shares, value, cost, taxable_gain, tax_if_sold_now, weight }) => ({ security, name: names.get(security) ?? "", shares, value, cost, taxable_gain, tax_if_sold_now, weight })),
        tax_per_year: d.tax_check,
      });
    },
  }),
  canvas_help: tool({
    description: "The canvas contract (quantifynance.canvas/1): boards, block kinds, figure specs (chart layers, heatmap, image), layout, the app figures canvas_figure can place, limits, with examples. Read it once before writing to the canvas.",
    schema: z.object({}),
    run: () => CANVAS_DOC,
  }),
  canvas_get: tool({
    description: "A canvas board as JSON (default: the open one), in the form canvas_set takes.",
    schema: z.object({ board: z.string().optional() }),
    run: ({ board }) => JSON.stringify(canvasBoard(board)),
  }),
  canvas_set: tool({
    description: "Replace a whole canvas board ({version: 1, title, blocks}) and open it; `name` picks or creates a board (default: the open one). Blocks without an id get one. See canvas_help.",
    schema: z.object({ board: boardSchema, name: z.string().min(1).max(120).optional() }),
    run: ({ board, name }, source) => {
      const msg = setBoard(board, name);
      if (source === "agent") showView("canvas", undefined, source);
      return msg;
    },
  }),
  canvas_add: tool({
    description: "Add one block to a canvas board (default: the open one) after the block `after`, else at the end; returns its id. Kinds: text (Markdown), metrics, figure (chart, heatmap, image), table. See canvas_help.",
    schema: z.object({ block: blockSchema, after: z.string().optional(), board: z.string().optional() }),
    run: ({ block, after, board }, source) => {
      const id = addBlock(block as BlockInput, after, board);
      if (source === "agent") showView("canvas", undefined, source);
      return `Added block ${id}`;
    },
  }),
  canvas_update: tool({
    description: "Change fields of a canvas block by id (shallow: a new `figure`, `items` or `rows` replaces the old one whole), e.g. {id: 'intro', block: {text: '…'}} or {id: 'value', block: {width: 'half'}}.",
    schema: z.object({ id: z.string(), block: z.record(z.string(), z.unknown()), board: z.string().optional() }),
    run: ({ id, block, board }, source) => {
      if ("kind" in block || "id" in block) throw new Error("kind and id stay; remove the block and add a new one to change its kind.");
      updateBlock(id, block, board);
      if (source === "agent") showView("canvas", undefined, source);
      return `Changed block ${id}`;
    },
  }),
  canvas_remove: tool({
    description: "Remove a canvas block by id.",
    schema: z.object({ id: z.string(), board: z.string().optional() }),
    run: ({ id, board }) => {
      removeBlock(id, board);
      return `Removed block ${id}`;
    },
  }),
  canvas_figure: tool({
    description: `Put one of the app's own figures onto the canvas as a frozen copy (a plain block you may change later with canvas_update): sources ${Object.keys(FIGURE_SOURCES).join(", ")}. Run the backtest, plan or search first.`,
    schema: z.object({
      source: z.enum(Object.keys(FIGURE_SOURCES) as [string, ...string[]]),
      id: z.string().regex(/^[A-Za-z0-9_-]{1,40}$/).optional(),
      title: z.string().max(120).optional(),
      width: z.enum(["full", "half", "third"]).optional(),
      after: z.string().optional(),
    }),
    run: ({ source, id, title, width, after }, src) => {
      const b = figureFrom(source);
      if (id) b.id = id;
      if (width) b.width = width;
      if (title && b.kind === "figure") b.figure.title = title;
      if (title && (b.kind === "metrics" || b.kind === "table")) b.title = title;
      const made = addBlock(b, after);
      if (src === "agent") showView("canvas", undefined, src);
      return `Added block ${made} (${FIGURE_SOURCES[source]})`;
    },
  }),
  canvas_boards: tool({
    description: "Canvas boards: list (names and the open one), open, new, rename (name -> to), delete.",
    schema: z.object({ action: z.enum(["list", "open", "new", "rename", "delete"]), name: z.string().min(1).max(120).optional(), to: z.string().min(1).max(120).optional() }),
    run: ({ action, name, to }) => {
      const need = () => {
        if (!name) throw new Error(`${action} needs a name.`);
        return name;
      };
      if (action === "open") openBoard(need());
      if (action === "new") newBoard(need());
      if (action === "rename") {
        if (!to) throw new Error("rename needs to.");
        renameBoard(need(), to);
      }
      if (action === "delete") deleteBoard(need());
      const st = canvasStore.getState();
      return `Boards: ${Object.keys(st.boards).join(", ")}; open: ${st.current} (${st.boards[st.current].blocks.length} blocks)`;
    },
  }),
  canvas_import: tool({
    description: "Import a board exported as JSON (the text of the file); it opens under its title.",
    schema: z.object({ json: z.string().max(20_000_000) }),
    run: ({ json }) => importBoard(json),
  }),
  see_page: tool({
    description:
      "What the user sees now, as text: the view and, on the results stage, each heading with the key figures and table rows under it (long tables cut). Cheaper than a screenshot; get_state has the numbers as JSON.",
    schema: z.object({}),
    run: () => {
      const main = typeof document === "undefined" ? null : document.querySelector("main.stage");
      if (!main) throw new Error("No page to read here.");
      const s = store.getState();
      const shown = s.view === "agent" && s.agent.follow && s.agent.view ? s.agent.view.view : s.view;
      const head = `View: ${main.getAttribute("aria-label")}${shown !== s.view ? ` (showing the agent's ${shown})` : ""}${shown === "strategy" ? `, ${s.tab === "results" ? "search results" : s.tab}` : ""}`;
      if (shown === "depot" && !s.agent.depot) return `${head}\nThe depot is hidden: the user has not let you read it.`;
      return [head, ...pageLines(main)].join("\n");
    },
  }),
  set_depot_tax: tool({
    description: "Correct how a security of the imported depot is taxed, and recompute.",
    schema: z.object({ security: z.string(), tax_type: z.enum(TAX_TYPES) }),
    run: ({ security, tax_type }) => {
      const input = store.getState().depotInput;
      if (!input) throw new Error("Import a broker export first.");
      return runDepot({ ...input, tax_types: { ...input.tax_types, [security]: tax_type } });
    },
  }),
};

/** Tax type from an asset's name; equity fund unless it reads like gold, bonds or a coin. Shown and changeable on the Data side. */
/** The plan's key figures without the curves. */
const rows = (dates: string[], v: (number | null)[]): [string, number | null][] => dates.map((d, i) => [d, v[i] ?? null]);

export function figureFrom(source: string): BlockInput {
  const s = store.getState();
  const cur = s.series?.currency ?? "EUR";
  const ev = s.evaluation;
  const needEv = () => {
    if (!ev) throw new Error("No evaluation yet: load data and backtest a rule first.");
    return ev;
  };
  const bh = ev ? `Buy and hold ${ev.benchmark_asset}` : "";
  if (source === "evaluation.value") {
    const e = needEv();
    return {
      kind: "figure",
      figure: {
        type: "chart",
        title: `Value after ${taxLabel(s.run.tax)}, ${cur}`,
        caption: `${e.dates[0]} to ${e.dates.at(-1)}, log scale.`,
        x: { type: "time" },
        y: { log: true, format: "money" },
        layers: [
          { mark: "line", name: "Rule", color: "c1", data: rows(e.dates, e.strategy.equity) },
          { mark: "line", name: bh, color: "c2", data: rows(e.dates, e.benchmark.equity) },
          ...(e.compared ?? []).filter((c) => !c.error).slice(0, 4).map((c, k) => ({ mark: "line" as const, name: c.name, color: (["c3", "c4", "c5", "c6"] as const)[k], dash: true, data: rows(e.dates, c.equity) })),
        ],
      },
    };
  }
  if (source === "evaluation.drawdown") {
    const e = needEv();
    return {
      kind: "figure",
      figure: {
        type: "chart",
        title: "Drawdown from the last high",
        x: { type: "time" },
        y: { format: "percent", max: 0 },
        layers: [
          { mark: "area", name: "Rule", color: "c1", data: rows(e.dates, e.strategy.drawdown) },
          { mark: "line", name: bh, color: "c2", data: rows(e.dates, e.benchmark.drawdown) },
        ],
      },
    };
  }
  if (source === "evaluation.years") {
    const e = needEv();
    const bench = new Map(e.benchmark.years.map((y) => [y.year, y.return]));
    return {
      kind: "figure",
      figure: {
        type: "chart",
        title: "Calendar-year returns",
        x: { type: "band" },
        y: { format: "percent" },
        layers: [
          { mark: "bar", name: "Rule", color: "c1", data: e.strategy.years.map((y) => [String(y.year), y.return] as [string, number | null]) },
          { mark: "bar", name: bh, color: "c2", data: e.strategy.years.map((y) => [String(y.year), bench.get(y.year) ?? null] as [string, number | null]) },
        ],
      },
    };
  }
  if (source === "evaluation.kpis") {
    const e = needEv();
    const pc = (v: number | null) => (v === null ? "n/a" : `${(v * 100).toFixed(1)}%`);
    const money = (v: number | null) => (v === null ? "n/a" : `${Math.round(v).toLocaleString("en-GB")} ${cur}`);
    const [a, b] = [e.strategy, e.benchmark];
    return {
      kind: "metrics",
      title: `Rule vs ${bh.toLowerCase()}, ${e.dates[0]} to ${e.dates.at(-1)}, ${taxLabel(s.run.tax)}`,
      items: [
        { label: "Growth a year after tax", value: pc(a.metrics.cagr), note: `B&H ${pc(b.metrics.cagr)}` },
        { label: "Max drawdown", value: pc(a.metrics.max_drawdown), note: `B&H ${pc(b.metrics.max_drawdown)}` },
        { label: "Value if sold", value: money(a.liquidation_value), note: `B&H ${money(b.liquidation_value)}` },
        { label: "Tax paid", value: money(a.total_tax), note: `B&H ${money(b.total_tax)}` },
        { label: "Sharpe", value: a.metrics.sharpe === null ? "n/a" : a.metrics.sharpe.toFixed(2), note: `B&H ${b.metrics.sharpe === null ? "n/a" : b.metrics.sharpe.toFixed(2)}` },
        { label: "Trades", value: String(a.n_trades) },
      ],
    };
  }
  if (source === "plan.fan") {
    const r = planStore.getState().result;
    const q = r?.summary.summary[0]?.curve;
    if (!r || !q) throw new Error("No plan result yet: run the plan first.");
    const d = r.info.curve_dates;
    const band = (lo: (number | null)[], hi: (number | null)[]) => d.map((x, i) => [x, lo[i] ?? null, hi[i] ?? null] as [string, number | null, number | null]);
    return {
      kind: "figure",
      figure: {
        type: "chart",
        title: `Plan: depot value over ${r.info.n_paths} futures, ${cur}`,
        caption: "Median with the P25–P75 and P10–P90 ranges, before tax on a final sale.",
        x: { type: "time" },
        y: { format: "money" },
        layers: [
          { mark: "band", name: "P10–P90", color: "c1", data: band(q.p10, q.p90) },
          { mark: "band", name: "P25–P75", color: "c1", data: band(q.p25, q.p75) },
          { mark: "line", name: "Median", color: "c1", data: rows(d, q.p50) },
        ],
      },
    };
  }
  if (source === "search.front") {
    const c = s.gp.candidates;
    if (!c.length) throw new Error("No search results yet: run a search first.");
    return {
      kind: "figure",
      figure: {
        type: "chart",
        title: "Best trade-offs found (training years)",
        x: { type: "linear", label: "max drawdown", format: "percent" },
        y: { label: s.gp.args?.objective ?? "objective" },
        layers: [{ mark: "point", name: "Rule", color: "c1", data: c.filter((x) => x.max_drawdown !== null && x.objective !== null).map((x) => [x.max_drawdown!, x.objective!] as [number, number]) }],
      },
    };
  }
  if (source === "data.prices") {
    const p = s.prices;
    if (!p) throw new Error("No prices loaded yet.");
    return {
      kind: "figure",
      figure: {
        type: "chart",
        title: "Prices, indexed to 100",
        x: { type: "time" },
        y: { log: true },
        layers: p.columns.slice(0, 6).map((c) => {
          const first = c.values.find((v) => v !== null && v > 0) ?? 1;
          return { mark: "line" as const, name: c.name, data: rows(p.dates, c.values.map((v) => (v === null ? null : (v / first) * 100))) };
        }),
      },
    };
  }
  throw new Error(`Unknown figure ${source}.`);
}

function planResultFigures() {
  const r = planStore.getState().result;
  if (!r) return null;
  const { curve: _curve, ...figures } = r.summary.summary[0];
  return { ...figures, survival: r.summary.survival[0] ?? null, ages: r.ages };
}

/** The loaded data and tax settings a plan runs on. */
export function planContext(): PlanContext {
  const s = store.getState();
  const info = needSeries().info;
  const levered = Object.fromEntries(Object.entries(s.levered).filter(([a, l]) => info.assets.includes(a) && info.assets.includes(l.index)));
  const strategies = Object.fromEntries(s.library.map((e) => [e.name, { strategy: e.strategy, assets: e.assets }]));
  const lots = s.depot ? depotLots(s.depot, info.assets, s.depotMap) : null;
  return { last: info.last, assets: info.assets, tax: s.run.tax, cost_bps: s.run.cost_bps, order_fee: s.run.order_fee, strategies, lots, levered };
}

export function guessTaxType(name: string): string {
  if (/gold|silber|silver|xau|xag|ewg0ld|4gld/i.test(name)) return "gold_etc";
  if (/bond|anleih|rent|treasur|aggregate|^agg|govt/i.test(name)) return "bond_fund";
  if (/^(btc|eth|sol|xrp|ada|doge|bitcoin|ethereum)\b|crypto/i.test(name)) return "crypto";
  return "equity_fund";
}

const FIELD_NAMES: Record<string, string> = { mix: "weights", period: "period", value: "value", enter: "on above by", exit: "off below by", target_vol: "target volatility", top_k: "hold the best" };

const clipName = (t: string) => (t.length > 80 ? `${t.slice(0, 79)}…` : t);

/** Node kinds the search may build from (Rust `GrammarConfig.kinds`). */
const SEARCH_KINDS = ["if", "and", "or", "not", "vol_target", "compare", "hysteresis", "sma", "ema", "momentum", "vol", "drawdown", "rsi", "weights", "dual_momentum", "cross_sectional", "inverse_vol", "risk_parity"];

/** The depot's money into and out of securities, by day: purchases > 0, sales < 0 (fees in, tax out). */
export function investFlows(d: DepotReport): [string, number][] {
  const by = new Map<string, number>();
  for (const t of d.transactions) if (t.kind === "buy" || t.kind === "sell") by.set(t.date, (by.get(t.date) ?? 0) - t.cash);
  return [...by].filter(([, x]) => Math.abs(x) > 0.005).sort((a, b) => (a[0] < b[0] ? -1 : 1));
}

const MATCH: [RegExp, RegExp][] = [
  [/bond|anleih|aggregate|treasur|govt|rent/i, /bond|anleih|treasur|rent/i],
  [/gold|silver|xau|commod/i, /gold|xau|silver/i],
  [/btc|bitcoin|eth|crypto|sol\b/i, /btc|bitcoin|eth|crypto/i],
];

/** The depot's open lots on the loaded assets (`map`: security -> asset, else guessed), with their cost incl. the Vorabpauschale taxed. */
export function depotLots(d: DepotReport, assets: string[], map: Record<string, string> = {}): StartLot[] {
  return d.lots
    .filter((l) => l.value > 0)
    .map((l) => ({ asset: map[l.security] ?? guessAsset(l.security, d, assets), bought: l.bought, value: l.value, cost: (l.cost_ps + l.vorab_ps) * l.shares }));
}

const REGIONS = [/emerging|\bem\b/i, /europe|stoxx|dax/i, /pacific|japan/i, /north.?america|s&p|sp500|usa|nasdaq/i, /all.?world|acwi/i, /world/i];
const leverOf = (t: string) => Number(/(?:^|[^a-z0-9])\(?([2-9])x\)?(?:[^a-z0-9]|$)/i.exec(t)?.[1] ?? 1);

/** The loaded asset a holding most likely stands for: same name, then bond/gold/crypto by tax type or name, else an equity asset of the same region and leverage (USD-financed if the name says USD). */
export function guessAsset(security: string, d: DepotReport, assets: string[]): string {
  const sec = d.securities.find((x) => x.security === security);
  const text = `${security} ${sec?.name ?? ""} ${sec?.tax_type ?? ""}`;
  const same = assets.find((a) => a.toLowerCase() === security.toLowerCase());
  if (same) return same;
  const typed: Record<string, number> = { bond_fund: 0, gold_etc: 1, crypto: 2 };
  for (const [i, [holding, asset]] of MATCH.entries()) {
    if (typed[sec?.tax_type ?? ""] === i || holding.test(text)) {
      const a = assets.find((x) => asset.test(x));
      if (a) return a;
    }
  }
  const region = REGIONS.find((r) => r.test(text)) ?? /world/i;
  const lever = leverOf(text);
  const usd = lever > 1 && /usd/i.test(text);
  const fits = assets.filter((a) => region.test(a.replace(/_/g, " ")) && leverOf(a.replace(/_/g, " ")) === lever);
  return fits.find((a) => /usd/i.test(a) === usd) ?? fits[0] ?? assets.find((a) => /world|msci|acwi|equity|stock|sp500|s&p/i.test(a)) ?? assets[0];
}

/** The strategy with asset `from` called `to`: in `asset`, `universe` and the names of a `mix`. */
export function renameAsset<T>(x: T, from: string, to: string): T {
  if (Array.isArray(x)) return x.map((v) => renameAsset(v, from, to)) as T;
  if (!x || typeof x !== "object") return x;
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(x)) {
    if (k === "asset" && v === from) out[k] = to;
    else if (k === "universe" && Array.isArray(v)) out[k] = v.map((u) => (u === from ? to : u));
    else if (k === "mix" && Array.isArray(v)) out[k] = v.map(([a, w]: [string, unknown]) => [a === from ? to : a, w]);
    else out[k] = renameAsset(v, from, to);
  }
  return out as T;
}

/** Engine messages in the user's words. */
function friendly(message: string): string {
  const kinds = /unknown kinds \{(.*)\}/.exec(message);
  if (kinds)
    return `Unknown kind ${kinds[1]} in the CSV. Use buy, sell, dividend, interest, vorab, tax, split, or cash with an amount (deposit > 0, withdrawal < 0).`;
  if (/must be finite and >= 0/.test(message))
    return "Weights must be 0% or more: short selling (negative weights) and leverage are not possible yet (see the limits under Strategy).";
  const variant = /unknown variant `([^`]+)`/.exec(message);
  if (variant) return `Unknown box kind or option "${variant[1]}". ${message.includes("expected one of") ? `Known: ${message.split("expected one of")[1].replace(/`/g, "").trim()}` : ""}`;
  const field = /unknown field `([^`]+)`/.exec(message);
  if (field) return `This box has no field "${field[1]}".`;
  if (message.includes("did not match any variant of untagged enum Param")) return "A number field needs a number or a range {min, max}.";
  if (message.includes("not a Trade Republic"))
    return `${message}. Not from Trade Republic? Use the simple CSV: one row per booking with date, kind, security, shares, price (the columns are explained on the left).`;
  if (message.includes("sum to <= 1")) return "The weights add up to more than 100%. Lower them so that at most 100% is invested.";
  return message;
}

/** Loaded price files named like a security (its ISIN or ticker), as market prices for the depot. */
function depotPrices(): Record<string, [string, number][]> {
  const out: Record<string, [string, number][]> = {};
  for (const [file, series] of memo) {
    const m = /^user_(.+)\.csv$/.exec(file);
    if (m && m[1] !== "cash_rate") out[m[1].toUpperCase()] = [...series].filter(([, v]) => Number.isFinite(v)).sort((a, b) => (a[0] < b[0] ? -1 : 1));
  }
  return out;
}

async function runDepot(input: NonNullable<State["depotInput"]>) {
  const report = await needEngine().depot(input.csv, input.format, input.as_of, BASISZINS, input.allowance, input.tax_types, depotPrices()).catch((e) => {
    if (input !== store.getState().depotInput) set({ depot: null, depotRuns: [] });
    throw e;
  });
  set({ depot: report, depotInput: input, depotRuns: [] });
  return `${report.positions.length} positions on ${report.as_of}`;
}

export type ToolName = keyof typeof tools;

const SEE_ROWS = 12;
const squeeze = (e: Element) => {
  const c = e.cloneNode(true) as Element;
  c.querySelectorAll("[aria-hidden]").forEach((x) => x.remove());
  return (c.textContent ?? "").replace(/ⓘ/g, "").replace(/\s+/g, " ").trim();
};

/** Headings, key-figure cards and table rows of the stage, in page order; closed sections show only their title. */
function pageLines(root: Element): string[] {
  const out: string[] = [];
  let rows = 0;
  const walk = (e: Element) => {
    if (e instanceof HTMLElement && e.checkVisibility?.() === false) return;
    const tag = e.tagName;
    if (/^H[1-3]$/.test(tag)) return void out.push(`${"#".repeat(Number(tag[1]))} ${squeeze(e)}`);
    if (e.classList.contains("kpi")) return void out.push(`- ${[...e.children].map(squeeze).filter(Boolean).join(" · ")}`);
    if (tag === "TABLE") rows = 0;
    if (tag === "TR") {
      if (rows++ < SEE_ROWS) out.push(`| ${[...e.children].map(squeeze).join(" | ")} |`);
      else if (!e.nextElementSibling) out.push(`(${rows - SEE_ROWS} more rows)`);
      return;
    }
    if (tag === "DETAILS" && !(e as HTMLDetailsElement).open) {
      const sum = e.querySelector("summary");
      return void (sum && out.push(`${squeeze(sum)} (closed)`));
    }
    for (const c of e.children) walk(c);
  };
  walk(root);
  return out;
}

type Job = { id: number; tool: string; status: "running" | "done" | "error" | "stopped"; started: number; stop: AbortController; entry?: LogEntry };
/** Agent calls that can outlast the bridge's 120 s answer as a job; the page's buttons still wait for them. */
export const LONG = new Set<string>(["optimise", "bench", "test_search", "run_plan", "plan_withdrawal", "search_plan"]);
const jobs = new Map<number, Job>();
let jobIds = 0;

function needJob(id: number) {
  const j = jobs.get(id);
  if (!j) throw new Error(`No job ${id}`);
  return j;
}

/** Runs an agent call in the background; `done` ends with its log entry. */
export function startJob(name: ToolName, args: unknown, why?: string): { id: number; done: Promise<LogEntry> } {
  const j: Job = { id: ++jobIds, tool: name, status: "running", started: Date.now(), stop: new AbortController() };
  jobs.set(j.id, j);
  const done = invoke(name, args, "agent", why, j.stop.signal).then((e) => {
    j.entry = e;
    j.status = j.stop.signal.aborted ? "stopped" : e.ok ? "done" : "error";
    return e;
  });
  return { id: j.id, done };
}

const NOTE_WAIT_MS = 90_000;
let noteAnswer: ((choice: string) => void) | null = null;

/** The user clicked a button of the agent's note. */
export function answerNote(choice: string) {
  set((s) => ({ agent: { ...s.agent, note: s.agent.note && { ...s.agent.note, answer: choice } } }));
  noteAnswer?.(choice);
}

export function dismissNote() {
  noteAnswer?.("");
  set((s) => ({ agent: { ...s.agent, note: null } }));
}

export function setAgent(patch: Partial<AgentState>) {
  if (patch.status === "off") noteAnswer?.("");
  set((s) => ({ agent: { ...s.agent, ...patch } }));
}

function describe(s: State) {
  const side = (x: EvalSide | Omit<EvalSide, "dates">) => ({ ...x.metrics, total_tax: x.total_tax, liquidation_value: x.liquidation_value, n_trades: x.n_trades });
  const cv = canvasStore.getState();
  return {
    view: s.view,
    tab: s.tab,
    canvas: { board: cv.current, boards: Object.keys(cv.boards), blocks: outline(cv.boards[cv.current]) },
    series: s.series && { name: s.series.name, currency: s.series.currency, ...s.series.info },
    data: { consent: s.data.consent, currency: s.data.currency, assets: s.data.assets.map((a) => a.name) },
    run: s.run,
    strategy: s.strategy,
    selected: s.selected,
    evaluation: s.evaluation && {
      first: s.evaluation.dates[0],
      last: s.evaluation.dates.at(-1),
      benchmark_asset: s.evaluation.benchmark_asset,
      strategy: side(s.evaluation.strategy),
      benchmark: side(s.evaluation.benchmark),
      marks: s.evaluation.marks ?? [],
    },
    search: {
      status: s.gp.status,
      split: s.gp.split,
      deflated_sharpe: s.gp.deflated_sharpe,
      pbo: s.gp.pbo,
      spa_pvalue: s.gp.spa_pvalue,
      n_evaluated: s.gp.n_evaluated,
      front: s.gp.candidates.map(({ objective, max_drawdown, nodes, holdout, starts_p25, resampled_p25 }, index) => ({
        index,
        objective,
        max_drawdown,
        nodes,
        holdout,
        starts_p25,
        resampled_p25,
      })),
      open: s.candidate,
    },
    bench: s.bench?.report ? describeBench(s.bench.report) : null,
    compare: (s.evaluation?.compared ?? []).map((c) => ({ name: c.name, flows: c.flows, error: c.error, ...c.metrics, liquidation_value: c.liquidation_value, total_tax: c.total_tax })),
    note: s.agent.note && { text: s.agent.note.text, answer: s.agent.note.answer },
    follow: s.agent.follow,
    plan: { settings: describeForm(planStore.getState().form), result: planResultFigures() },
  };
}

const snapshot = (s: State): Snapshot => ({
  strategy: s.strategy,
  selected: s.selected,
  run: s.run,
  evaluation: s.evaluation,
  fan: s.fan,
  candidate: s.candidate,
  gp: s.gp,
  series: s.series,
  compare: s.compare,
});

/**
 * Puts back the strategy tree, run settings (window, costs, allowance, tax
 * types), the evaluation with its markers and the search results as they were
 * before the agent's first call since the user last connected, acted or undid.
 * Loaded data, currency, the depot, the log and the view stay. If the data
 * changed meanwhile, the old evaluation no longer fits and is cleared; a
 * running search is left alone.
 */
export function undoAgent(): string {
  const s = store.getState();
  const b = s.agent.before;
  if (!b) return "Nothing to undo";
  const sameData = b.series === s.series;
  const keepGp = s.gp.status === "running" || b.gp.status === "running";
  evalRun++;
  set({
    strategy: b.strategy,
    selected: b.selected,
    run: b.run,
    compare: b.compare,
    evaluation: sameData ? b.evaluation : null,
    fan: sameData && b.fan !== "running" ? b.fan : null,
    ...(keepGp ? {} : { gp: b.gp, candidate: b.candidate }),
    agent: { ...s.agent, before: null },
    log: [...s.log, { time: new Date().toISOString(), tool: "undo_agent", source: "ui", args: {}, ok: true, message: "Undid the agent's changes" }],
  });
  return "Undid the agent's changes";
}

// Data: fetched series are cached as files (folder or browser storage) and
// topped up from the last stored day; every change rebuilds the engine's CSV.
let fetcher: Fetch = (u) => fetch(u);
let files: Files | null = null;
let listed: Set<string> | null = null;
const memo = new Map<string, Series>();
let queue: Promise<unknown> = Promise.resolve();
const PREFS = "quantifynance.data";

/** For tests: replace the network and the storage. */
export function setDataBackend(f: Fetch, fs: Files | null) {
  fetcher = f;
  files = fs;
  listed = null;
  memo.clear();
}

function setData(patch: Partial<DataState>) {
  set((s) => ({ data: { ...s.data, ...patch } }));
  const { consent, currency, convert, assets } = store.getState().data;
  try {
    localStorage.setItem(PREFS, JSON.stringify({ consent, currency, convert, assets }));
  } catch {
    /* not remembered */
  }
}

async function keep(file: string, s: Series) {
  memo.set(file, s);
  await files?.write(file, toCsv(s));
}

/** A series from storage, topped up from its last day unless it reaches yesterday. */
async function cached(file: string, get: (since: string | null) => Promise<Series>): Promise<Series> {
  let s = memo.get(file);
  if (!s) {
    const text = await files?.read(file);
    s = text ? fromCsv(text) : new Map();
  }
  const last = [...s.keys()].sort().at(-1) ?? null;
  if (!last || last < iso(Date.now() - 86_400_000)) {
    const fresh = await get(last);
    if (fresh.size) {
      s = new Map([...s, ...fresh]);
      await keep(file, s);
    }
  }
  memo.set(file, s);
  return s;
}

async function needCatalog() {
  if (!store.getState().data.consent) throw new Error("Allow fetching prices first (Data panel).");
  if (!listed) {
    set({ progress: "List of coins…" });
    listed = await catalog(fetcher);
    const { currency, convert } = store.getState().data;
    setData({ coins: coins(listed, currency, convert) });
  }
  return listed;
}

async function needCoin(coin: string) {
  const { currency, convert } = store.getState().data;
  const pair = pickPair(await needCatalog(), coin, currency, convert);
  if (!pair) throw new Error(`${coin}: no ${convert ? "EUR or USD" : currency} pair on Binance or Coinbase.`);
  return pair;
}

/** How to get an asset the tool cannot fetch. */
export function howToGet(name: string) {
  return `"${name}" cannot be fetched automatically. Download its daily prices yourself from a source whose terms allow your use (or let your agent fetch them) and drop a CSV with the columns date,${name} into the Data panel, or call load_series.`;
}

/** Fetches coins the strategy needs; anything else gets instructions. */
async function ensureAssets(needed: Set<string>) {
  const have = new Set(store.getState().series?.info.assets ?? []);
  const missing = [...needed].filter((a) => !have.has(a));
  if (!missing.length) return;
  const cannot: string[] = [];
  const add: AssetRef[] = [];
  for (const a of missing) {
    if (store.getState().data.consent && (await needCatalog().then(() => needCoin(a.toUpperCase())).catch(() => null))) add.push({ name: a, kind: "coin" });
    else cannot.push(a);
  }
  if (add.length) {
    setData({ assets: [...store.getState().data.assets, ...add] });
    await rebuild();
  }
  if (cannot.length) throw new Error(cannot.map(howToGet).join(" "));
}

function rebuild(): Promise<string> {
  const run = queue.then(rebuildNow);
  queue = run.catch(() => {});
  return run;
}

async function rebuildNow(): Promise<string> {
  const { assets, currency, consent } = store.getState().data;
  if (!assets.length) {
    set({ series: null, prices: null, evaluation: null, fan: null });
    return "No data loaded";
  }
  set({ busy: "fetch" });
  try {
    const columns: Column[] = [];
    const used = new Set<string>();
    for (const a of assets) {
      if (a.kind === "leveraged") continue;
      if (a.kind === "file") {
        const prices = await userFile(a.name);
        if (!prices.size) throw new Error(`${a.name}: the CSV you brought is no longer in storage; drop it again.`);
        columns.push({ name: a.name, prices, currency: a.currency, label: `${a.name} (your CSV, ${a.currency})` });
        continue;
      }
      const pair = await needCoin(a.name.toUpperCase());
      set({ progress: `${pairLabel(pair)} from ${TERMS[pair.exchange].name}…` });
      const prices = await cached(pairFile(pair), (since) => fetchPair(fetcher, pair, since));
      if (!prices.size) throw new Error(`${pairLabel(pair)}: no daily data on ${TERMS[pair.exchange].name}.`);
      columns.push({ name: a.name, prices, currency: pair.currency, label: `${pairLabel(pair)} (${TERMS[pair.exchange].name})` });
      used.add(pair.exchange);
    }
    set({ progress: "Exchange and cash rates…" });
    // Every reference series read is credited below (a licence term of the ECB and New York Fed data).
    const refs = new Set<string>();
    const ref = (file: string) => {
      refs.add(file);
      return cached(file, (since) => REFERENCE[file].fetch(fetcher, since));
    };
    const userRate = await userFile("cash_rate");
    const signals: Record<string, string> = {};
    const checks: Record<string, LeverCheck> = {};
    const levered: Record<string, PlanLever> = {};
    for (const a of assets) {
      if (a.kind !== "file") continue;
      // A registry export: msci_<region>_<L>x with its financing column.
      const m = /^(msci_.+?)_(\d+)x(_[a-z]+)?$/.exec(a.name);
      const rate = await userFile(`financing_${a.name}`);
      if (m && m[2] !== "1" && rate.size && columns.some((c) => c.name === `${m[1]}_1x`)) levered[a.name] = { index: `${m[1]}_1x`, factor: Number(m[2]), financing: rate };
    }
    const leverNotes: string[] = [];
    for (const a of assets) {
      if (a.kind !== "leveraged") continue;
      const index = columns.find((c) => c.name === a.index);
      if (!index) throw new Error(`${a.name} needs its index ${a.index}: load it again or remove ${a.name}.`);
      const realCurrency = a.realCurrency ?? a.currency;
      const lfx = index.currency !== a.currency || realCurrency !== a.currency ? (consent ? await ref("ecb_EUR-USD.csv") : null) : null;
      if ((index.currency !== a.currency || realCurrency !== a.currency) && !lfx) throw new Error(`${a.name}: converting into ${a.currency} needs the ECB rate; allow fetching prices first.`);
      const rate = consent ? await ref(rateFile(a.currency)) : a.currency === currency ? userRate : new Map<string, number>();
      if (!rate.size) throw new Error(`${a.name}: financing in ${a.currency} needs the ${REFERENCE[rateFile(a.currency)].label}; allow fetching prices first${a.currency === currency ? ", or bring a cash_rate column" : ""}.`);
      const real = a.real ? convert(await userFile(a.real), realCurrency, a.currency, lfx) : null;
      const lev = await leveraged(a, convert(index.prices, index.currency, a.currency, lfx), real, rate);
      columns.push({ name: a.name, prices: lev.prices, currency: a.currency, label: lev.label });
      signals[a.name] = a.index;
      levered[a.name] = { index: a.index, factor: a.factor, financing: rate };
      if (lev.check) checks[a.name] = lev.check;
      leverNotes.push(lev.note);
    }
    const fxAll = columns.some((c) => c.currency !== currency);
    if (fxAll && !consent) throw new Error("Converting needs the ECB rate: allow fetching prices first, or bring prices in one currency.");
    const fx = fxAll ? await ref("ecb_EUR-USD.csv") : null;
    const rate = consent ? await ref(rateFile(currency)) : userRate;
    const built = buildCsv(columns, currency, fx, rate, iso(Date.now()));
    built.notes.push(...leverNotes);
    set({ leverage: checks, levered });
    const sources = [...used].map((e) => TERMS[e as "binance" | "coinbase"]);
    if ([...refs].some((f) => f.startsWith("ecb_"))) sources.push(TERMS.ecb);
    if ([...refs].some((f) => f.startsWith("nyfed_"))) sources.push(TERMS.nyfed);
    const financing = [...refs].filter((f) => f !== rateFile(currency) && f !== "ecb_EUR-USD.csv");
    const attribution = [
      `Prices: ${columns.map((c) => c.label).join(", ")}.`,
      consent ? `Cash rate: ${REFERENCE[rateFile(currency)].label}, floored at 0.` : userRate.size ? "Cash rate: from your CSV." : "No cash rate: cash earns nothing.",
      financing.length ? `Financing of leveraged funds: ${financing.map((f) => REFERENCE[f].label).join(", ")}.` : "",
      refs.has("ecb_EUR-USD.csv") ? "EUR/USD: ECB reference rate." : "",
      files ? `Kept in ${files.kind === "folder" ? `the folder "${files.name}"` : "this browser's storage"}.` : "",
    ]
      .filter(Boolean)
      .join(" ");
    const tax = Object.fromEntries(columns.map((c) => [c.name, store.getState().run.tax.assets[c.name] ?? (assets.find((a) => a.name === c.name)?.kind === "coin" ? "crypto" : "equity_fund")]));
    const name = `${columns.map((c) => c.name).join(", ")} in ${currency}`;
    return await loadSeries(built.csv, name, tax, currency, { csv: built.csv, attribution, notes: built.notes, sources }, signals);
  } finally {
    set({ busy: null, progress: "" });
  }
}

async function userFile(name: string): Promise<Series> {
  return memo.get(`user_${name}.csv`) ?? fromCsv((await files?.read(`user_${name}.csv`)) ?? "date,value\n");
}

/** A series quoted in `from` in `to`, at the ECB rate (USD per EUR) on or before each day. */
function convert(s: Series, from: Currency, to: Currency, fx: Series | null): Series {
  if (from === to) return s;
  const at = asOf(fx!);
  const out: Series = new Map();
  for (const [d, p] of [...s].sort((a, b) => (a[0] < b[0] ? -1 : 1))) {
    const r = at(d);
    if (r !== undefined) out.set(d, to === "EUR" ? p / r : p * r);
  }
  return out;
}

const pctText = (x: number) => `${(x * 100).toFixed(2)}%`;

/**
 * The fund in its lever currency on the index's days (and the real ETF's
 * from its first day), the rate carried to each day from its last fixing;
 * days before the first fixing are left out.
 */
async function leveraged(a: Leveraged, index: Series, real: Series | null, rate: Series) {
  const firstRate = [...rate.keys()].sort()[0];
  const today = iso(Date.now());
  const dates = [...new Set([...index.keys(), ...(real?.keys() ?? [])])].filter((d) => d >= firstRate && d < today).sort();
  const rateAt = asOf(rate);
  const out = await needEngine().leverage({
    dates,
    index: dates.map((d) => index.get(d) ?? null),
    rate: dates.map((d) => rateAt(d)!),
    real: real ? dates.map((d) => real.get(d) ?? null) : undefined,
    spec: { factor: a.factor, currency: a.currency === "EUR" ? "eur" : "usd", ter: a.ter, gap: a.gap ?? 0 },
  });
  const prices: Series = new Map();
  out.prices.forEach((p, i) => p !== null && prices.set(dates[i], p));
  const gap = out.fit?.gap ?? a.gap ?? 0;
  const financed = REFERENCE[rateFile(a.currency)].label;
  const label = `${a.name} (${a.factor}x ${a.index} daily in ${a.currency}${a.real ? `, ${a.real} from its first day` : ""})`;
  let note = `${a.name}: ${a.factor}x ${a.index} reset daily in ${a.currency}, financed at the ${financed}, TER ${pctText(a.ter)} + gap ${pctText(gap)} a year${dates[0] > [...index.keys()].sort()[0] ? ` (from ${dates[0]}, the first rate)` : ""}.`;
  let check: LeverCheck | null = null;
  if (a.real && real) {
    note += out.fit
      ? ` The gap is fitted on ${out.fit.years.toFixed(1)} years of ${a.real}; ${a.real} is used from its first day.`
      : ` Too short an overlap with ${a.real} to fit the gap (60 days needed); ${a.real} is used from its first day.`;
    const from = dates.findIndex((d) => real.has(d));
    const keep = dates.map((_, i) => i).filter((i) => i >= from && out.projected[i] !== null && real.has(dates[i]));
    const step = Math.max(1, Math.ceil(keep.length / 600));
    const kept = keep.filter((_, k) => k % step === 0 || k === keep.length - 1);
    check = {
      index: a.index,
      real: a.real,
      factor: a.factor,
      currency: a.currency,
      fit: out.fit,
      dates: kept.map((i) => dates[i]),
      projected: kept.map((i) => out.projected[i]),
      real_prices: kept.map((i) => real.get(dates[i]) ?? null),
    };
  }
  return { prices, label, note, check };
}

/** On start: open storage, restore the data settings, and load the data again if the user allowed fetching. */
export async function startData() {
  let prefs: Partial<DataState> = {};
  try {
    prefs = JSON.parse(localStorage.getItem(PREFS) ?? "{}");
  } catch {
    /* defaults */
  }
  const folder = await rememberedFolder();
  files = folder.files ?? (await browserFiles());
  set((s) => ({
    data: { ...s.data, ...prefs, storage: files && { kind: files.kind, name: files.name }, needsGrant: folder.needsGrant },
  }));
  const { consent, assets } = store.getState().data;
  if (consent || assets.length) await call("set_currency", { currency: store.getState().data.currency });
}

/** After picking or re-granting a folder (needs a click): copy what the browser holds, then use the folder. */
export async function useFolder(folder: Files) {
  const from = files?.kind === "browser" ? files : await browserFiles();
  if (from) for (const f of await from.list()) if (!(await folder.read(f))) await folder.write(f, (await from.read(f)) ?? "");
  files = folder;
  setData({ storage: { kind: folder.kind, name: folder.name }, needsGrant: null });
  memo.clear();
  await rebuild();
}

export async function call(name: ToolName, args: unknown, source: Source = "ui"): Promise<boolean> {
  return (await invoke(name, args, source)).ok;
}

/** User actions that change nothing Undo restores, so the agent's changes stay undoable after them. */
const KEEPS_AGENT_RUN = new Set<string>(["show_view", "stop_optimise", "stop_plan_search"]);

/** Runs a tool and returns its log entry. */
export async function invoke(name: ToolName, args: unknown, source: Source, why?: string, signal?: AbortSignal): Promise<LogEntry> {
  const t = tools[name] as Tool<z.ZodType>;
  const s0 = store.getState();
  if (source === "agent" && !s0.agent.before) set({ agent: { ...s0.agent, before: snapshot(s0) } });
  else if (source === "ui" && !KEEPS_AGENT_RUN.has(name) && s0.agent.before) set({ agent: { ...s0.agent, before: null } });
  const entry = (ok: boolean, message: string): LogEntry => {
    const e: LogEntry = { time: new Date().toISOString(), tool: name, source, args, ok, message, ...(why ? { why } : {}) };
    set((s) => ({ log: [...s.log, e], errors: { ...s.errors, [name]: ok ? undefined : message } }));
    return e;
  };
  const parsed = t.schema.safeParse(args);
  if (!parsed.success) return entry(false, parsed.error.issues.map((i) => `${i.path.join(".") || "input"}: ${i.message}`).join("; "));
  try {
    return entry(true, await t.run(parsed.data, source, signal));
  } catch (e) {
    return entry(false, friendly((e as Error).message ?? String(e)));
  }
}

/** Tool list with JSON schemas, for an agent link. */
export function toolManifest() {
  return Object.entries(tools).map(([name, t]) => ({
    name,
    description: LONG.has(name) ? `${t.description} Returns a job id at once (job_status, job_result, job_cancel).` : t.description,
    input_schema: z.toJSONSchema(t.schema as z.ZodType, { unrepresentable: "any" }),
  }));
}

/**
 * Money-weighted return a year if everything is sold at the end and all tax
 * is paid: the start capital and monthly amounts (on the first charted day
 * of each month) against the value if sold. The engine's CAGR and IRR use
 * the equity, which still owes the tax on unsold gains.
 */
export function returnIfSold(dates: string[], flows: Flows, valueIfSold: number | null): number | null {
  if (valueIfSold === null || dates.length < 2) return null;
  const t0 = Date.parse(dates[0]);
  const yrs = (d: string) => (Date.parse(d) - t0) / (365.25 * 86_400_000);
  const cash: [number, number][] = [[0, -startCapital(flows)]];
  for (let i = 1; i < dates.length; i++) {
    if (dates[i].slice(0, 7) === dates[i - 1].slice(0, 7)) continue;
    cash.push([yrs(dates[i]), -flows.monthly * (1 + flows.growth) ** Math.floor(yrs(dates[i]))]);
  }
  for (const [d, x] of flows.dated ?? []) if (d >= dates[0] && d <= dates.at(-1)!) cash.push([yrs(d), -x]);
  cash.push([yrs(dates.at(-1)!), valueIfSold]);
  const npv = (r: number) => cash.reduce((t, [y, x]) => t + x / (1 + r) ** y, 0);
  let [lo, hi] = [-0.99, 10];
  if (npv(lo) * npv(hi) > 0) return null;
  for (let i = 0; i < 80; i++) {
    const mid = (lo + hi) / 2;
    if (npv(lo) * npv(mid) <= 0) hi = mid;
    else lo = mid;
  }
  return (lo + hi) / 2;
}
