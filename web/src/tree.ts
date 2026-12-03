// Strategy trees as the Rust core defines them (crates/core/src/tree.rs):
// typed children, immutable edits at a path, labels, templates and layout.
import { hierarchy, tree as d3tree } from "d3-hierarchy";

export type Node = { kind: string; [field: string]: unknown };
export type Ty = "Bool" | "Number" | "Allocation";
export type Key = string | number;
export type Path = Key[];
export type Strategy = { root: Node; rebalance: { threshold?: number; band?: number | null; every?: string | null } };

/** A number field, fixed or open for the search within a range (Rust `Param`). */
export type Range = { min: number; max: number; value?: number };
export type Param = number | Range;

export const isRange = (v: unknown): v is Range => typeof v === "object" && v !== null && "min" in v && "max" in v;

/** What a backtest uses: the fixed number, or the range's value, else its midpoint (whole numbers round down). */
export function paramValue(v: unknown, whole = false): number {
  if (!isRange(v)) return Number(v);
  if (v.value !== undefined) return v.value;
  const mid = (v.min + v.max) / 2;
  return whole ? Math.floor(mid) : mid;
}

const show = (v: unknown, f: (x: number) => string) => (isRange(v) ? `${f(v.min)}–${f(v.max)}` : f(Number(v)));

/** True if the tree has an open branch or an open number anywhere. */
export function hasOpen(v: unknown): boolean {
  if (Array.isArray(v)) return v.some(hasOpen);
  if (typeof v !== "object" || v === null) return false;
  if (isRange(v) || (v as Node).kind === "open") return true;
  return Object.values(v).some(hasOpen);
}

/** True if the tree has an open branch (a search may put any asset there). */
export function hasOpenBranch(v: unknown): boolean {
  if (Array.isArray(v)) return v.some(hasOpenBranch);
  if (typeof v !== "object" || v === null) return false;
  return (v as Node).kind === "open" || Object.values(v).some(hasOpenBranch);
}

const NUMBER = new Set(["price", "signal", "const", "rate"]);
const BOOL = new Set(["compare", "and", "or", "not", "hysteresis"]);
const OPEN_TY: Record<string, Ty> = { number: "Number", bool: "Bool", allocation: "Allocation" };

export function typeOf(n: Node): Ty {
  if (n.kind === "open") return OPEN_TY[n.type as string] ?? "Allocation";
  if (NUMBER.has(n.kind)) return "Number";
  if (BOOL.has(n.kind)) return "Bool";
  return "Allocation";
}

const CHILD_KEYS: Record<string, string[]> = {
  compare: ["left", "right"],
  hysteresis: ["value", "level"],
  not: ["item"],
  if: ["cond", "then", "otherwise"],
  vol_target: ["inner"],
};

export function children(n: Node): { key: Key; node: Node }[] {
  if (n.kind === "and" || n.kind === "or" || n.kind === "sum") {
    return (n.items as Node[]).map((node, i) => ({ key: i, node }));
  }
  return (CHILD_KEYS[n.kind] ?? []).map((key) => ({ key, node: n[key] as Node }));
}

export function isChildKey(n: Node, field: string): boolean {
  return field === "items" ? ["and", "or", "sum"].includes(n.kind) : (CHILD_KEYS[n.kind] ?? []).includes(field);
}

function child(n: Node, key: Key): Node {
  return typeof key === "number" ? (n.items as Node[])[key] : (n[key] as Node);
}

export function getAt(n: Node, path: Path): Node {
  return path.reduce<Node>(child, n);
}

export function replaceAt(n: Node, path: Path, value: Node): Node {
  if (path.length === 0) return value;
  const [key, ...rest] = path;
  const next = replaceAt(child(n, key), rest, value);
  if (typeof key === "number") {
    const items = [...(n.items as Node[])];
    items[key] = next;
    return { ...n, items };
  }
  return { ...n, [key]: next };
}

export function setField(n: Node, path: Path, field: string, value: unknown): Node {
  return replaceAt(n, path, { ...getAt(n, path), [field]: value });
}

const SIGNAL_NAMES: Record<string, string> = {
  sma: "SMA",
  ema: "EMA",
  momentum: "Momentum",
  vol: "Volatility",
  drawdown: "Drawdown",
  rsi: "RSI",
};

const pct = (x: number) => `${Math.round(x * 100)}%`;

/** A hysteresis against a fixed number, as the two absolute thresholds. */
function memory(n: Node | undefined): { value: string; low: string; high: string } | null {
  if (n?.kind !== "hysteresis") return null;
  const l = n.level as Node;
  if (l?.kind !== "const" || typeof l.value !== "number" || typeof n.enter !== "number" || typeof n.exit !== "number") return null;
  const r = (x: number) => String(Number(x.toPrecision(3)));
  return { value: label(n.value as Node), low: r(l.value * (1 - n.exit)), high: r(l.value * (1 + n.enter)) };
}

export function label(n: Node): string {
  switch (n.kind) {
    case "price":
      return `price of ${n.asset}`;
    case "signal":
      return `${SIGNAL_NAMES[n.signal as string] ?? n.signal} ${show(n.period, String)} of ${n.asset}`;
    case "const":
      return show(n.value, (x) => String(Number(x.toPrecision(3))));
    case "rate":
      return "cash rate";
    case "open":
      return "open: the search fills this";
    case "compare": {
      const [l, r] = [n.left as Node, n.right as Node];
      const same = l.asset !== undefined && l.asset === r.asset;
      const side = (x: Node) => (same ? label(x).replace(` of ${x.asset}`, "").replace(/^price$/, `${x.asset}`) : label(x));
      const text = `${side(l)} ${n.op === "gt" ? ">" : "<"} ${side(r)}`;
      return same && l.kind !== "price" ? `${l.asset}: ${text}` : text;
    }
    case "and":
      return "all of";
    case "or":
      return "any of";
    case "not": {
      const h = memory(n.item as Node);
      return h ? `${h.value}: in below ${h.low}, out above ${h.high}` : "not";
    }
    case "hysteresis": {
      const [v, l] = [n.value as Node, n.level as Node];
      const h = memory(n);
      if (h) return `${h.value}: in above ${h.high}, out below ${h.low}`;
      return `${v ? label(v) : "value"} above ${l ? label(l).replace(` of ${l.asset}`, "") : "level"} (in at +${show(n.enter, pct)}, out at −${show(n.exit, pct)})`;
    }
    case "if":
      return n.cond ? `if ${label(n.cond as Node)}` : "if … then … else";
    case "sum":
      return "sum of";
    case "weights": {
      const mix = n.mix as [string, Param][];
      if (!mix.length) return "all cash";
      const words = mix.map(([a, w]) => `${show(w, pct)} ${a}`).join(", ");
      // the engine holds what the weights leave as cash; name it so a search's leftover is seen
      const sum = mix.every(([, w]) => typeof w === "number") ? mix.reduce((t, [, w]) => t + (w as number), 0) : 1;
      return sum < 0.995 ? `${words}, ${show(1 - sum, pct)} cash` : words;
    }
    case "vol_target":
      return `volatility target ${show(n.target_vol, pct)}`;
    case "dual_momentum":
      return `dual momentum, best ${n.top_k ?? 1} of ${(n.universe as string[]).length}`;
    case "cross_sectional":
      return `ranking, best ${n.top_k ?? 1} of ${(n.universe as string[]).length}`;
    case "inverse_vol":
      return `inverse volatility of ${(n.universe as string[]).length}`;
    case "risk_parity":
      return `risk parity of ${(n.universe as string[]).length}`;
    default:
      return n.kind;
  }
}

/** Starting points for a slot of type `ty`, named for the editor. */
export function templates(ty: Ty, assets: string[]): { name: string; node: Node }[] {
  const a = assets[0] ?? "asset";
  const sig = (signal: string, period: number): Node => ({ kind: "signal", signal, asset: a, period });
  const price: Node = { kind: "price", asset: a };
  const above: Node = { kind: "compare", op: "gt", left: price, right: sig("sma", 200) };
  const all: Node = { kind: "weights", mix: [[a, 1]] };
  const cash: Node = { kind: "weights", mix: [] };
  const universe = assets.slice(0, 4);
  if (ty === "Number") {
    return [
      { name: "Price", node: price },
      { name: "SMA", node: sig("sma", 200) },
      { name: "EMA", node: sig("ema", 100) },
      { name: "Momentum", node: sig("momentum", 252) },
      { name: "Volatility", node: sig("vol", 60) },
      { name: "Drawdown", node: sig("drawdown", 252) },
      { name: "RSI", node: sig("rsi", 14) },
      { name: "Number", node: { kind: "const", value: 0 } },
    ];
  }
  if (ty === "Bool") {
    return [
      { name: "Price above its SMA", node: above },
      { name: "Momentum above 0", node: { kind: "compare", op: "gt", left: sig("momentum", 252), right: { kind: "const", value: 0 } } },
      { name: "RSI below 30", node: { kind: "compare", op: "lt", left: sig("rsi", 14), right: { kind: "const", value: 30 } } },
      { name: "Hysteresis around the SMA", node: { kind: "hysteresis", value: price, level: sig("sma", 200), enter: 0.02, exit: 0.02 } },
      { name: "All of", node: { kind: "and", items: [above, above] } },
      { name: "Any of", node: { kind: "or", items: [above, above] } },
      { name: "Not", node: { kind: "not", item: above } },
      { name: "Open: let the search find a condition", node: { kind: "open", type: "bool" } },
    ];
  }
  return [
    { name: "Fixed weights", node: all },
    { name: "All cash", node: cash },
    { name: "If … then … else", node: { kind: "if", cond: above, then: all, otherwise: cash } },
    { name: "Volatility target", node: { kind: "vol_target", inner: all, target_vol: 0.1, lookback: 60, max_scale: 1, step: 0.05 } },
    { name: "Dual momentum", node: { kind: "dual_momentum", universe, lookback: 252, top_k: 1, abs_filter: true } },
    { name: "Momentum ranking", node: { kind: "cross_sectional", universe, lookback: 252, top_k: 1 } },
    { name: "Inverse volatility", node: { kind: "inverse_vol", universe, lookback: 60 } },
    { name: "Risk parity", node: { kind: "risk_parity", universe, lookback: 252 } },
    { name: "Sum", node: { kind: "sum", items: [all, cash] } },
    { name: "Open: let the search fill this", node: { kind: "open", type: "allocation", default: cash } },
  ];
}

export const NODE_W = 168;
export const NODE_H = 52;

export type Placed = { path: Path; node: Node; x: number; y: number; ty: Ty };

/** Tidy tree layout, root at the top; x, y are node centres. */
export function layout(root: Node): { nodes: Placed[]; edges: { from: Path; to: Path; ty: Ty }[]; width: number; height: number } {
  type Item = { node: Node; path: Path };
  const h = hierarchy<Item>({ node: root, path: [] }, (it) =>
    children(it.node).map((c) => ({ node: c.node, path: [...it.path, c.key] })),
  );
  d3tree<Item>().nodeSize([NODE_W + 24, NODE_H + 44])(h);
  const all = h.descendants();
  const minX = Math.min(...all.map((d) => d.x!));
  const maxX = Math.max(...all.map((d) => d.x!));
  const maxY = Math.max(...all.map((d) => d.y!));
  const pad = NODE_W / 2 + 12;
  const nodes = all.map((d) => ({
    path: d.data.path,
    node: d.data.node,
    x: d.x! - minX + pad,
    y: d.y! + NODE_H / 2 + 12,
    ty: typeOf(d.data.node),
  }));
  const edges = all
    .filter((d) => d.parent)
    .map((d) => ({ from: d.parent!.data.path, to: d.data.path, ty: typeOf(d.data.node) }));
  return { nodes, edges, width: maxX - minX + 2 * pad, height: maxY + NODE_H + 24 };
}

/** A node of a fixed slot can't go; one of a list (all of, any of, sum) can, and wrappers give way to what they wrap. */
export function canRemove(root: Node, path: Path): boolean {
  if (!path.length) return ["if", "not", "vol_target", "and", "or", "sum"].includes(root.kind);
  const n = getAt(root, path);
  return typeof path.at(-1) === "number" || ["if", "not", "vol_target", "and", "or", "sum"].includes(n.kind);
}

/**
 * Takes the node at `path` out: from a list it is dropped (a list of one
 * becomes that one); "if" keeps its then branch, "not" and a volatility
 * target what they wrap; a list at the root keeps its first item.
 */
export function removeAt(root: Node, path: Path): { root: Node; selected: Path } {
  const n = getAt(root, path);
  const key = path.at(-1);
  if (typeof key === "number") {
    const parentPath = path.slice(0, -1);
    const parent = getAt(root, parentPath);
    const items = (parent.items as Node[]).filter((_, i) => i !== key);
    return items.length === 1
      ? { root: replaceAt(root, parentPath, items[0]), selected: parentPath }
      : { root: replaceAt(root, parentPath, { ...parent, items }), selected: parentPath };
  }
  const keep = n.kind === "if" ? (n.then as Node) : n.kind === "not" ? (n.item as Node) : n.kind === "vol_target" ? (n.inner as Node) : Array.isArray(n.items) ? (n.items as Node[])[0] : null;
  if (!keep) throw new Error(`${label(n)} can't be removed here: replace it instead`);
  return { root: replaceAt(root, path, keep), selected: path };
}

/**
 * What dropping a building block on a node does: a block of the same type
 * replaces it; a condition on an allocation makes "if condition, then this,
 * else cash"; a wrapper (volatility target) goes around it.
 */
export function dropOn(root: Node, path: Path, block: Node): { root: Node; selected: Path; what: string } {
  const old = getAt(root, path);
  const [to, from] = [typeOf(old), typeOf(block)];
  if (to === "Allocation" && block.kind === "vol_target") {
    return { root: replaceAt(root, path, { ...block, inner: old }), selected: path, what: `volatility target around ${label(old)}` };
  }
  if (to === from) return { root: replaceAt(root, path, block), selected: path, what: `${label(old)} replaced by ${label(block)}` };
  if (to === "Allocation" && from === "Bool") {
    return {
      root: replaceAt(root, path, { kind: "if", cond: block, then: old, otherwise: { kind: "weights", mix: [] } }),
      selected: [...path, "cond"],
      what: `${label(old)} now only while ${label(block)}, else cash`,
    };
  }
  throw new Error(`A ${from === "Bool" ? "condition" : from === "Number" ? "number" : "allocation"} can't go on a ${to === "Bool" ? "condition" : to === "Number" ? "number" : "allocation"}`);
}

/** What a search put into the open parts of `template`, as labels of the filled boxes of `result`. */
export function filled(template: Node, result: Node, out: string[] = []): string[] {
  if (template.kind === "open") {
    out.push(label(result));
    return out;
  }
  const own = Object.entries(template).some(([k, v]) => isRange(v) || (k === "mix" && (v as [string, unknown][]).some(([, w]) => isRange(w))));
  if (own) out.push(label(result));
  const kids = children(template);
  const theirs = result.kind === template.kind ? children(result) : [];
  kids.forEach((c, i) => theirs[i] && filled(c.node, theirs[i].node, out));
  return out;
}

/** A rule in a few words, for names in lists: "60% world, 40% bonds while world > SMA 200, else all cash". */
export function describe(n: Node): string {
  if (n.kind === "if") return `${describe(n.then as Node)} while ${label(n.cond as Node)}, else ${describe(n.otherwise as Node)}`;
  if (n.kind === "vol_target") return `${describe(n.inner as Node)}, ${label(n)}`;
  if (n.kind === "sum") return (n.items as Node[]).map(describe).join(" + ");
  return label(n);
}
