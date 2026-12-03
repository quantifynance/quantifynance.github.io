import { describe, expect, it } from "vitest";
import { canRemove, children, dropOn, getAt, removeAt, hasOpen, label, layout, paramValue, replaceAt, setField, templates, typeOf, type Node } from "../src/tree";

const trend: Node = {
  kind: "if",
  cond: {
    kind: "compare",
    op: "gt",
    left: { kind: "price", asset: "world" },
    right: { kind: "signal", signal: "sma", asset: "world", period: 200 },
  },
  then: { kind: "weights", mix: [["world", 1]] },
  otherwise: { kind: "weights", mix: [] },
};

describe("tree", () => {
  it("lists typed children like the Rust tree", () => {
    expect(children(trend).map((c) => [c.key, typeOf(c.node)])).toEqual([
      ["cond", "Bool"],
      ["then", "Allocation"],
      ["otherwise", "Allocation"],
    ]);
    const and: Node = { kind: "and", items: [trend.cond as Node, trend.cond as Node] };
    expect(children(and).map((c) => c.key)).toEqual([0, 1]);
  });

  it("reads and replaces at a path without touching the original", () => {
    expect(getAt(trend, ["cond", "right"])).toMatchObject({ period: 200 });
    const next = replaceAt(trend, ["then"], { kind: "weights", mix: [["bonds", 1]] });
    expect(getAt(next, ["then"])).toEqual({ kind: "weights", mix: [["bonds", 1]] });
    expect(getAt(trend, ["then"])).toEqual({ kind: "weights", mix: [["world", 1]] });
    const p = setField(trend, ["cond", "right"], "period", 150);
    expect(getAt(p, ["cond", "right"])).toMatchObject({ period: 150 });
  });

  it("labels nodes in plain words", () => {
    expect(label(trend.cond as Node)).toBe("world > SMA 200");
    expect(label(getAt(trend, ["cond", "right"]))).toBe("SMA 200 of world");
    expect(label({ kind: "weights", mix: [["world", 0.6], ["bonds", 0.4]] })).toBe("60% world, 40% bonds");
    expect(label({ kind: "weights", mix: [] })).toBe("all cash");
    expect(label({ kind: "weights", mix: [["world", 0.06], ["gold", 0.07], ["bund", 0.46]] })).toBe("6% world, 7% gold, 46% bund, 41% cash");
  });

  it("offers templates of the slot's type only", () => {
    const assets = ["world", "bonds"];
    for (const ty of ["Bool", "Allocation", "Number"] as const) {
      const ts = templates(ty, assets);
      expect(ts.length).toBeGreaterThan(2);
      for (const t of ts) expect(typeOf(t.node)).toBe(ty);
    }
  });

  it("lays out every node once, children below their parent", () => {
    const l = layout(trend);
    expect(l.nodes).toHaveLength(6);
    const byPath = new Map(l.nodes.map((n) => [n.path.join("/"), n]));
    for (const e of l.edges) {
      expect(byPath.get(e.to.join("/"))!.y).toBeGreaterThan(byPath.get(e.from.join("/"))!.y);
    }
    expect(new Set(l.nodes.map((n) => `${n.x},${n.y}`)).size).toBe(6);
  });
});

describe("open parts", () => {
  it("a range backtests at its value, else its midpoint", () => {
    expect(paramValue(200)).toBe(200);
    expect(paramValue({ min: 140, max: 250, value: 200 })).toBe(200);
    expect(paramValue({ min: 140, max: 251 }, true)).toBe(195);
    expect(paramValue({ min: 0.5, max: 1 })).toBe(0.75);
  });

  it("finds open branches and ranges anywhere, and shows ranges in labels", () => {
    const closed = { kind: "if", cond: { kind: "compare", op: "gt", left: { kind: "price", asset: "a" }, right: { kind: "signal", signal: "sma", asset: "a", period: 200 } }, then: { kind: "weights", mix: [["a", 1]] }, otherwise: { kind: "weights", mix: [] } };
    expect(hasOpen(closed)).toBe(false);
    expect(hasOpen(setField(closed, ["cond", "right"], "period", { min: 140, max: 250 }))).toBe(true);
    expect(hasOpen(replaceAt(closed, ["otherwise"], { kind: "open", type: "allocation" }))).toBe(true);
    expect(label({ kind: "signal", signal: "sma", asset: "a", period: { min: 140, max: 250 } })).toBe("SMA 140–250 of a");
    expect(label({ kind: "weights", mix: [["a", { min: 0.5, max: 1 }]] })).toBe("50%–100% a");
    expect(typeOf({ kind: "open", type: "bool" })).toBe("Bool");
  });

  it("drops a condition on an allocation as if-then-else-cash, and removes it again", () => {
    const all: Node = { kind: "weights", mix: [["world", 1]] };
    const cond = trend.cond as Node;
    const d = dropOn(all, [], cond);
    expect(d.root).toEqual({ kind: "if", cond, then: all, otherwise: { kind: "weights", mix: [] } });
    expect(d.selected).toEqual(["cond"]);
    expect(canRemove(d.root, [])).toBe(true);
    expect(removeAt(d.root, []).root).toEqual(all);
    expect(() => dropOn(all, [], { kind: "const", value: 1 })).toThrow();
  });

  it("removes a branch of a list and collapses a list of one", () => {
    const a: Node = { kind: "weights", mix: [["world", 1]] };
    const b: Node = { kind: "weights", mix: [] };
    const sum: Node = { kind: "sum", items: [a, b] };
    expect(removeAt(sum, [1]).root).toEqual(a);
    expect(canRemove(trend, ["then"])).toBe(false);
  });
});

it("a hysteresis on a fixed number reads as buy below / sell above", () => {
  const rsi: Node = { kind: "signal", signal: "rsi", asset: "world", period: 14 };
  const h: Node = { kind: "hysteresis", value: rsi, level: { kind: "const", value: 50 }, enter: 0.4, exit: 0.4 };
  expect(label({ kind: "not", item: h })).toBe("RSI 14 of world: in below 30, out above 70");
  expect(label(h)).toBe("RSI 14 of world: in above 70, out below 30");
});
