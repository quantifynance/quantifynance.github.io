import type { Strategy } from "./tree";

/** A number the search moves: `path` is the node path and field ("0.1:0", or "band"). */
export type NumberInfo = { path: string; name: string; min: number; max: number; int: boolean };

export type ArchivePoint = {
  shape: number;
  values: number[];
  /** The values in [0, 1] over their ranges. */
  norm: number[];
  score: number | null;
  dd: number | null;
  sharpe: number | null;
  /** The score per training member: the historical ones (`labels`) first, then the resampled. */
  members: (number | null)[];
  /** Kept for the first `KEEP_STRATEGIES` points only (memory). */
  strategy: Strategy | null;
};

export type RegionComponent = {
  intervals: { path: string; lo: number; hi: number }[];
  /** Per number, whether the interval reaches the edge of its range (a weight's 0 and 1 are not flagged). */
  limits: (null | "low" | "high")[];
  size: number;
  centre: Strategy;
  robust: number | null;
  score: number | null;
  dd: number | null;
  /** The centre's robust score per era (`ShapeRegion.eras`). */
  eras: (number | null)[];
  /** Within the era depth of every era's best. */
  every_era: boolean;
};

export type ShapeRegion = {
  shape: number | null;
  numbers: NumberInfo[];
  components: RegionComponent[];
  trials: number;
  best_robust: number | null;
  tuned: boolean;
  stable: boolean;
  /** Region depth below the best and neighbourhood radius (a share of each range). */
  delta: number | null;
  radius: number | null;
  /** The training members that are eras (indices into the labels), each era's depth and best robust score. */
  eras: number[];
  era_delta: (number | null)[];
  era_best: (number | null)[];
  /** Components within delta overall and in every era; if none, of the most even settings (every era within its depth plus `era_slack`). */
  every_era: RegionComponent[];
  /** 0 when `every_era` holds strictly, else how far its settings miss each era's best (the eras disagree by about this much). */
  era_slack?: number | null;
};

/** Where a rule lies in the last search's archive (`Gp.locate`). */
export type Located = {
  shape: number | null;
  numbers: NumberInfo[];
  values: (number | null)[];
  neighbours: number;
  robust: number | null;
  eras: (number | null)[];
  /** Share of the shape's points with a better robust score (0: best). */
  rank: number | null;
  /** Its own score when the search evaluated it. */
  score: number | null;
  /** The nearest region of the shape (index into its components), whether the rule lies in it, the numbers (paths) outside its intervals. */
  region: { index: number; inside: boolean; outside: string[] } | null;
};

export type Stage2 = { shape: number | null; trials: number; budget: number; stable: boolean };

/** What a search's `tell` returns besides the round's stats. */
export type TellArchive = {
  stage: 1 | 2;
  jittered: number;
  stage2: Stage2[];
  shapes_new: { id: number; numbers: NumberInfo[] }[];
  archive_delta: ArchivePoint[];
  robust: (number | null)[];
  regions: ShapeRegion[];
};

export type Archive = {
  shapes: Record<number, NumberInfo[]>;
  points: ArchivePoint[];
  /** Current robust score of every point (it changes as neighbours arrive). */
  robust: (number | null)[];
};

export const EMPTY_ARCHIVE: Archive = { shapes: {}, points: [], robust: [] };
export const KEEP_STRATEGIES = 3000;

/** The archive after one round: new shapes and points appended, robust scores replaced. */
export function appendArchive(a: Archive, t: Pick<TellArchive, "shapes_new" | "archive_delta" | "robust">): Archive {
  const shapes = { ...a.shapes };
  for (const s of t.shapes_new) shapes[s.id] = s.numbers;
  const points = a.points.concat(t.archive_delta.map((p, i) => (a.points.length + i < KEEP_STRATEGIES ? p : { ...p, strategy: null })));
  return { shapes, points, robust: t.robust };
}

/**
 * An n x n grid over two numbers of a shape: per cell the best (or mean)
 * robust score of the shape's points in it, null where none fell.
 */
export function cells(a: Archive, shape: number, ax: number, ay: number, n: number, mode: "best" | "mean"): (number | null)[][] {
  const sum = Array.from({ length: n }, () => Array<number>(n).fill(0));
  const count = Array.from({ length: n }, () => Array<number>(n).fill(0));
  const best = Array.from({ length: n }, () => Array<number | null>(n).fill(null));
  a.points.forEach((p, i) => {
    const r = a.robust[i];
    if (p.shape !== shape || r === null || r === undefined) return;
    const cx = Math.min(n - 1, Math.floor(p.norm[ax] * n));
    const cy = Math.min(n - 1, Math.floor(p.norm[ay] * n));
    sum[cy][cx] += r;
    count[cy][cx] += 1;
    best[cy][cx] = Math.max(best[cy][cx] ?? -Infinity, r);
  });
  return mode === "best" ? best : sum.map((row, y) => row.map((v, x) => (count[y][x] ? v / count[y][x] : null)));
}

/**
 * One number of a shape on x (`bins` equal bins of its range), per training
 * member the mean score of the points in each bin: the parameter's curve on
 * each era.
 */
export function curves(a: Archive, shape: number, axis: number, members: number[], bins: number): { x: number[]; lines: (number | null)[][] } {
  const nums = a.shapes[shape] ?? [];
  const num = nums[axis];
  const x = Array.from({ length: bins }, (_, b) => (num ? num.min + ((b + 0.5) / bins) * (num.max - num.min) : b));
  const lines = members.map((m) => {
    const sum = Array<number>(bins).fill(0);
    const count = Array<number>(bins).fill(0);
    for (const p of a.points) {
      const v = p.members[m];
      if (p.shape !== shape || v === null || v === undefined) continue;
      const b = Math.min(bins - 1, Math.floor(p.norm[axis] * bins));
      sum[b] += v;
      count[b] += 1;
    }
    return sum.map((v, b) => (count[b] ? v / count[b] : null));
  });
  return { x, lines };
}

export type Sensitivity = {
  /** Index of the number in the shape. */
  number: number;
  /** Share of the score's variance the number explains alone (between-bin variance). */
  importance: number;
  /** Bin edges in the number's units, and per bin the mean score, mean drawdown, points. */
  edges: number[];
  score: (number | null)[];
  dd: (number | null)[];
  count: number[];
  /** Mean score per bin of each era (`ShapeRegion.eras`). */
  eras: (number | null)[][];
  /** The run of bins around the best within delta, in the number's units. */
  flat: [number, number] | null;
  /** The longest run of bins where every era is within its depth of its best bin. */
  everyEra: [number, number] | null;
};

const MIN_BIN = 3;

/** Bins of one series: the run of bins with values >= best - depth around the best (indices). */
function run(v: (number | null)[], depth: number): [number, number] | null {
  let best = -1;
  v.forEach((x, b) => {
    if (x !== null && (best < 0 || x > (v[best] as number))) best = b;
  });
  if (best < 0) return null;
  const ok = (b: number) => v[b] !== null && (v[b] as number) >= (v[best] as number) - depth;
  let [lo, hi] = [best, best];
  while (lo > 0 && ok(lo - 1)) lo--;
  while (hi < v.length - 1 && ok(hi + 1)) hi++;
  return [lo, hi];
}

/**
 * Per number of a shape, how much it moves the score and where it is flat:
 * the archive's points in `bins` equal bins of the range (bins with fewer
 * than three points left out). Under adaptive sampling the numbers move
 * together (good settings are sampled more), so the figures are rough;
 * uniform sampling gives clean ones.
 */
export function sensitivity(a: Archive, r: ShapeRegion, bins = 8): Sensitivity[] {
  const pts = a.points.filter((p) => p.shape === r.shape && p.score !== null);
  if (!pts.length) return [];
  const mean = pts.reduce((s, p) => s + (p.score as number), 0) / pts.length;
  const total = pts.reduce((s, p) => s + ((p.score as number) - mean) ** 2, 0);
  const delta = r.delta ?? 0.005;
  return r.numbers.map((n, j) => {
    const at = (p: ArchivePoint) => Math.min(bins - 1, Math.floor((p.norm[j] ?? 0) * bins));
    const avg = (f: (p: ArchivePoint) => number | null) => {
      const sum = Array<number>(bins).fill(0);
      const cnt = Array<number>(bins).fill(0);
      for (const p of pts) {
        const v = f(p);
        if (v === null || v === undefined || !Number.isFinite(v)) continue;
        sum[at(p)] += v;
        cnt[at(p)] += 1;
      }
      return { m: sum.map((v, b) => (cnt[b] >= MIN_BIN ? v / cnt[b] : null)), cnt };
    };
    const score = avg((p) => p.score);
    const between = score.m.reduce<number>((s, m, b) => s + (m === null ? 0 : score.cnt[b] * (m - mean) ** 2), 0);
    const eras = r.eras.map((m) => avg((p) => p.members[m]).m);
    const edges = Array.from({ length: bins + 1 }, (_, b) => n.min + (b / bins) * (n.max - n.min));
    const units = (x: [number, number] | null): [number, number] | null => (x ? [edges[x[0]], edges[x[1] + 1]] : null);
    // every era within its depth of its own best bin
    const okAll = Array.from({ length: bins }, (_, b) =>
      eras.length > 0 &&
      eras.every((e, k) => {
        const best = Math.max(...e.filter((x): x is number => x !== null));
        return e[b] !== null && (e[b] as number) >= best - (r.era_delta[k] ?? delta);
      }),
    );
    let longest: [number, number] | null = null;
    for (let b = 0; b < bins; b++) {
      if (!okAll[b]) continue;
      let e = b;
      while (e + 1 < bins && okAll[e + 1]) e++;
      if (!longest || e - b > longest[1] - longest[0]) longest = [b, e];
      b = e;
    }
    return {
      number: j,
      importance: total > 0 ? between / total : 0,
      edges,
      score: score.m,
      dd: avg((p) => p.dd).m,
      count: score.cnt,
      eras,
      flat: units(run(score.m, delta)),
      everyEra: units(longest),
    };
  });
}

/** The sensitivity of a shape as text (for the agent), most important number first. */
export function sensitivityText(r: ShapeRegion, s: Sensitivity[], uniform: boolean, pct: (v: number | null) => string): string {
  if (!s.length) return "No points of this shape yet.";
  const rows = [...s]
    .sort((x, y) => y.importance - x.importance)
    .map((x) => {
      const n = r.numbers[x.number];
      const curve = x.score.map((v, b) => (v === null ? null : `${fmtNum(n, x.edges[b])}..${fmtNum(n, x.edges[b + 1])} ${pct(v)}`)).filter(Boolean);
      const span = (v: [number, number] | null) => (v ? interval({ ...n, name: "" }, v[0], v[1]).trim() : "none");
      return `- ${n.name}: importance ${x.importance.toFixed(2)}; flat ${span(x.flat)}, flat in every era ${span(x.everyEra)}; score by bin: ${curve.join(", ")}`;
    });
  const note = uniform ? "" : " Adaptive sampling: numbers move together, so importances are rough (sampling uniform gives clean ones).";
  return `What drives the score (importance: share of its spread explained by the number alone; flat: within ${pct(r.delta)} of the best bin).${note}\n${rows.join("\n")}`;
}

/** One number of a rule at a time over its range, each trial scored on the search's training set. */
export type Sweep = {
  shape: number | null;
  numbers: NumberInfo[];
  /** The rule's own values. */
  values: (number | null)[];
  trials: { number: number; value: number | null; score: number | null; dd: number | null; members: (number | null)[] }[];
};

export type SweepLine = {
  number: number;
  /** The trials of this number by value. */
  points: Sweep["trials"];
  /** The rule's own score (and per era). */
  own: number | null;
  /** The range around the rule's value where the score stays within delta of its own. */
  stable: [number, number] | null;
  /** The same with every era within its depth of the rule's own score in that era. */
  everyEra: [number, number] | null;
  /** The best trial along the line. */
  best: { value: number; score: number } | null;
};

/** Around the run containing index `at`: neighbours while `ok`. */
function around(n: number, at: number, ok: (i: number) => boolean): [number, number] | null {
  if (at < 0 || !ok(at)) return null;
  let [lo, hi] = [at, at];
  while (lo > 0 && ok(lo - 1)) lo--;
  while (hi < n - 1 && ok(hi + 1)) hi++;
  return [lo, hi];
}

/** Per number of a sweep: how far it can move from the rule's value before the score falls by more than the region depth, overall and in every era. */
export function sweepLines(sw: Sweep, r: ShapeRegion): SweepLine[] {
  const delta = r.delta ?? 0.005;
  return sw.numbers.map((_, j) => {
    const points = sw.trials.filter((t) => t.number === j && t.value !== null).sort((a, b) => (a.value as number) - (b.value as number));
    const v0 = sw.values[j] ?? NaN;
    const at = points.reduce((best, t, i) => (best < 0 || Math.abs((t.value as number) - v0) < Math.abs((points[best].value as number) - v0) ? i : best), -1);
    const own = at >= 0 ? points[at].score : null;
    const ownEras = r.eras.map((m) => (at >= 0 ? points[at].members[m] : null));
    const ok = (i: number) => own !== null && points[i].score !== null && (points[i].score as number) >= own - delta;
    const okEras = (i: number) =>
      ok(i) && r.eras.every((m, k) => ownEras[k] === null || (points[i].members[m] ?? -Infinity) >= (ownEras[k] as number) - (r.era_delta[k] ?? delta));
    const span = (x: [number, number] | null): [number, number] | null => (x ? [points[x[0]].value as number, points[x[1]].value as number] : null);
    const best = points.reduce<{ value: number; score: number } | null>(
      (b, t) => (t.score !== null && (!b || t.score > b.score) ? { value: t.value as number, score: t.score } : b),
      null,
    );
    return { number: j, points, own, stable: span(around(points.length, at, ok)), everyEra: r.eras.length ? span(around(points.length, at, okEras)) : null, best };
  });
}

/** A sweep in words (for the agent). */
export function sweepText(sw: Sweep, r: ShapeRegion, labels: string[], pct: (v: number | null) => string): string {
  const lines = sweepLines(sw, r);
  const at = sw.numbers.map((n, j) => interval(n, sw.values[j] ?? NaN, sw.values[j] ?? NaN)).join(", ");
  const rows = lines.map((l) => {
    const n = sw.numbers[l.number];
    const span = (v: [number, number] | null) => (v ? interval({ ...n, name: "" }, v[0], v[1]).trim() : "not even its own value");
    const curve = l.points.map((t) => `${fmtNum(n, t.value as number)} ${pct(t.score)}`).join(", ");
    const best = l.best ? `; best along the line ${fmtNum(n, l.best.value)} ${pct(l.best.score)}` : "";
    return `- ${n.name}: stable ${span(l.stable)}, in every era ${r.eras.length ? span(l.everyEra) : "n/a"}${best}; ${curve}`;
  });
  const eras = r.eras.map((m) => labels[m] ?? `member ${m}`).join(", ");
  return `Sweep around ${at} (own score ${pct(lines[0]?.own ?? null)}): one number at a time, the others kept; stable = the score stays within ${pct(r.delta)} of the rule's own${eras ? `, every era = also each of ${eras} within its noise of the rule's own there` : ""}. Scored on the search's training set; not part of the search.\n${rows.join("\n")}`;
}

const fmtNum = (n: NumberInfo, v: number) => (n.int ? String(Math.round(v)) : Math.abs(n.max - n.min) <= 1.5 ? `${(v * 100).toFixed(1)}%` : v.toFixed(2));

/** The interval of one number in words, e.g. "sma period of world 200..255". */
export function interval(n: NumberInfo, lo: number, hi: number): string {
  return `${n.name} ${fmtNum(n, lo)}${hi > lo ? `..${fmtNum(n, hi)}` : ""}`;
}

/** The numbers whose interval reaches the edge of the range, in words (empty if none). */
export function limitsText(r: ShapeRegion, c: RegionComponent): string {
  const at = r.numbers
    .map((n, j) => (c.limits?.[j] ? `${n.name} at its ${c.limits[j] === "high" ? "upper" : "lower"} limit ${fmtNum(n, c.limits[j] === "high" ? n.max : n.min)}` : ""))
    .filter(Boolean);
  return at.length ? `reaches the range's edge (${at.join(", ")}): the best may lie outside, widen the range` : "";
}

/** How a region's centre fares per era: the eras it falls behind in, by how much (empty if it holds in every era). */
export function erasText(r: ShapeRegion, c: RegionComponent, labels: string[], pct: (v: number | null) => string): string {
  if (!r.eras.length) return "";
  if (c.every_era) return "holds in every era";
  const behind = r.eras
    .map((m, k) => ({ l: labels[m] ?? `era ${k + 1}`, gap: (r.era_best[k] ?? 0) - (c.eras[k] ?? 0), d: r.era_delta[k] ?? 0 }))
    .filter((x) => x.gap > x.d)
    .map((x) => `${x.l} ${pct(x.gap)} behind that era's best`);
  return behind.length ? `not in every era: ${behind.join(", ")}` : "";
}

/** The overfitting warning that leads a result when PBO is above 0.5 (empty otherwise). */
export function noWinner(pbo: number | null | undefined): string {
  return pbo !== null && pbo !== undefined && pbo > 0.5
    ? `No reliable winner: PBO ${pbo.toFixed(2)} (above 0.5, the in-sample best is more likely than not below the median out of sample). Read the regions and what drives the score, not the centre.`
    : "";
}

/** The shapes table as text (for the agent): per shape its regions with intervals. */
export function regionsText(
  regions: ShapeRegion[],
  describe: (s: Strategy) => string,
  pct: (v: number | null) => string,
  test?: (c: RegionComponent) => string,
  ctx: { labels?: string[]; pbo?: number | null } = {},
): string {
  if (!regions.length) return "No regions yet: the search has not evaluated a tree with numbers to move.";
  const labels = ctx.labels ?? [];
  const warn = noWinner(ctx.pbo);
  const comp = (r: ShapeRegion, c: RegionComponent, name: string) => {
    const iv = r.numbers.map((n, j) => interval(n, c.intervals[j]?.lo ?? NaN, c.intervals[j]?.hi ?? NaN)).join(", ");
    const t = test?.(c);
    const notes = [erasText(r, c, labels, pct), limitsText(r, c)].filter(Boolean).join("; ");
    return `  ${name}: ${c.size} points; ${iv || "no numbers"}; centre robust ${pct(c.robust)}, score ${pct(c.score)}, drawdown ${pct(c.dd)}${t ? `; test years ${t}` : ""}${notes ? `; ${notes}` : ""}`;
  };
  const body = regions
    .map((r, i) => {
      const depth = r.delta !== null ? `; regions reach ${pct(r.delta)} below the best (noise or 0.5 pp), radius ${r.radius?.toFixed(2)}` : "";
      const head = `Shape ${i + 1}${r.tuned ? " (tuned" + (r.stable ? ", region stable)" : ")") : ""}: ${r.components[0] ? describe(r.components[0].centre) : "?"}; ${r.trials} trials, best robust score ${pct(r.best_robust)}${depth}`;
      const comps = r.components.slice(0, 3).map((c, k) => comp(r, c, `region ${k + 1}`));
      const more = r.components.length > 3 ? [`  and ${r.components.length - 3} smaller regions`] : [];
      const slack = r.era_slack ?? 0;
      const steady = !r.eras.length
        ? []
        : !r.every_era.length
          ? ["  in every era: no setting is within reach of the best in each era (the eras disagree)"]
          : slack > 0
            ? [
                `  in every era: no setting is within reach of each era's best (the eras disagree); the most even settings miss each era's best by at most ${pct(slack)} more than its noise:`,
                comp(r, r.every_era[0], "most even"),
              ]
            : [comp(r, r.every_era[0], "in every era")];
      return [head, ...comps, ...more, ...steady].join("\n");
    })
    .join("\n");
  return warn ? `${warn}\n${body}` : body;
}

/** Where a rule lies, in words (for the agent). */
export function locatedText(l: Located | null, regions: ShapeRegion[], labels: string[], pct: (v: number | null) => string): string {
  if (!l) return "The search evaluated no tree of this rule's shape: its tree differs from the searched ones in more than the numbers the search moved.";
  const r = regions.find((x) => x.shape === l.shape);
  const vals = l.numbers.map((n, j) => interval(n, l.values[j] ?? NaN, l.values[j] ?? NaN)).join(", ");
  const near = l.neighbours
    ? `${l.neighbours} evaluated neighbours, their mean score ${pct(l.robust)}${l.rank !== null ? `; ${Math.round(l.rank * 100)} % of the shape's trees have a better robust score` : ""}`
    : "no evaluated tree within the radius (the search did not look here)";
  const eras = r && l.eras.length ? `; per era ${r.eras.map((m, k) => `${labels[m] ?? `era ${k + 1}`} ${pct(l.eras[k])} (best ${pct(r.era_best[k])})`).join(", ")}` : "";
  const own = l.score !== null ? `; its own score ${pct(l.score)}` : "";
  const shapeAt = regions.findIndex((x) => x.shape === l.shape);
  const reg = !l.region
    ? "the shape has no region"
    : l.region.inside
      ? `inside region ${l.region.index + 1} of shape ${shapeAt + 1}`
      : `outside the regions; nearest region ${l.region.index + 1} of shape ${shapeAt + 1}, numbers outside its intervals: ${l.region.outside.map((p) => l.numbers.find((n) => n.path === p)?.name ?? p).join(", ") || "none (between its points)"}`;
  const best = r ? `; best robust score of the shape ${pct(r.best_robust)}` : "";
  return `${vals}: ${near}${own}${eras}${best}; ${reg}.`;
}
