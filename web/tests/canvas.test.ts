import { beforeEach, describe, expect, it } from "vitest";
import { call, figureFrom, store, toolManifest } from "../src/app";
import { addBlock, blockSchema, board, boardSchema, canvasStore, importBoard, inline, markdown, moveBlock, removeBlock, setBoard, updateBlock } from "../src/canvas";

const chart = (layers: unknown[], x?: unknown) => ({ kind: "figure", figure: { type: "chart", ...(x ? { x } : {}), layers } });

beforeEach(() => {
  canvasStore.setState({ boards: { Board: { version: 1, title: "Board", blocks: [] } }, current: "Board" }, true);
});

describe("canvas contract", () => {
  it("accepts every block kind and names what is wrong otherwise", () => {
    const ok = [
      { kind: "text", text: "## Hi" },
      { kind: "metrics", items: [{ label: "CAGR", value: "6%" }] },
      { kind: "table", columns: ["a", "b"], rows: [[1, "x"]] },
      chart([{ mark: "line", data: [["2020-01-02", 1]] }]),
      { kind: "figure", figure: { type: "heatmap", x: ["a"], y: ["b"], values: [[1]] } },
      { kind: "figure", figure: { type: "image", src: "data:image/png;base64,iVBORw0KGgo=", alt: "a dot" } },
    ];
    for (const b of ok) expect(blockSchema.safeParse(b).success, JSON.stringify(b)).toBe(true);
    expect(blockSchema.safeParse({ kind: "figure", figure: { type: "image", src: "javascript:alert(1)", alt: "x" } }).success).toBe(false);
    expect(blockSchema.safeParse({ kind: "text", text: "x", colour: "red" }).success).toBe(false);
    expect(boardSchema.safeParse({ version: 2, title: "x", blocks: [] }).success).toBe(false);
  });

  it("checks rows against their mark and axis, and ids", () => {
    expect(() => addBlock(chart([{ mark: "band", data: [["2020-01-02", 1]] }]) as never)).toThrow(/band needs rows \[x, y, y2\]/);
    expect(() => addBlock(chart([{ mark: "line", data: [[3, 1]] }], { type: "time" }) as never)).toThrow(/ISO dates/);
    expect(() => addBlock(chart([{ mark: "rule" }]) as never)).toThrow(/rule needs y or x/);
    expect(() => addBlock({ kind: "figure", figure: { type: "heatmap", x: ["a", "b"], y: ["c"], values: [[1]] } } as never)).toThrow(/1 rows of 2 values/);
    expect(() => addBlock({ kind: "table", columns: ["a", "b"], rows: [[1]] } as never)).toThrow(/2 cells/);
    expect(() => addBlock({ kind: "figure", figure: { type: "chart", y: { log: true }, layers: [{ mark: "line", data: [["2020-01-02", -1]] }] } } as never)).toThrow(/log axis/);
  });

  it("adds, places, updates, moves and removes blocks by id", () => {
    expect(addBlock({ kind: "text", text: "a" })).toBe("text1");
    expect(addBlock({ kind: "text", text: "c", id: "c" })).toBe("c");
    expect(addBlock({ kind: "text", text: "b", id: "b" }, "text1")).toBe("b");
    expect(board().blocks.map((b) => b.id)).toEqual(["text1", "b", "c"]);
    expect(() => addBlock({ kind: "text", text: "dup", id: "b" })).toThrow(/already has a block "b"/);
    updateBlock("b", { width: "half", text: "B" });
    expect(board().blocks[1]).toMatchObject({ id: "b", width: "half", text: "B" });
    expect(() => updateBlock("b", { width: "wide" })).toThrow(/width/);
    moveBlock("c", -1);
    expect(board().blocks.map((b) => b.id)).toEqual(["text1", "c", "b"]);
    removeBlock("text1");
    expect(() => removeBlock("text1")).toThrow(/No block "text1"/);
  });

  it("replaces a board, keeps given ids and imports an export under a free name", () => {
    setBoard({ version: 1, title: "Check", blocks: [{ kind: "text", text: "x", id: "intro" }, { kind: "text", text: "y" }] }, "Check");
    expect(canvasStore.getState().current).toBe("Check");
    expect(board().blocks.map((b) => b.id)).toEqual(["intro", "text1"]);
    expect(importBoard(JSON.stringify(board()))).toMatch(/"Check \(2\)"/);
    expect(() => importBoard("{")).toThrow(/not JSON/);
    expect(() => importBoard('{"version":1}')).toThrow(/Not a canvas board/);
  });
});

describe("markdown subset", () => {
  it("parses headings, lists and inline marks, never HTML, and links only to http(s)", () => {
    const md = markdown("# Title\n\nSome **bold** and *it* and `code`.\n- one\n- two\n\n1. first\n<b>raw</b> [x](javascript:alert(1)) [ok](https://a.b)");
    expect(md.map((b) => b.t)).toEqual(["h", "p", "ul", "ol", "p"]);
    expect(md[2]).toMatchObject({ items: [[{ t: "text", v: "one" }], [{ t: "text", v: "two" }]] });
    expect(md[3]).toMatchObject({ items: [[{ t: "text", v: "first" }]] });
    expect(inline("<b>raw</b> [x](javascript:alert(1)) [ok](https://a.b)")).toEqual([
      { t: "text", v: "<b>raw</b> [x](javascript:alert(1)) " },
      { t: "a", v: "ok", href: "https://a.b" },
    ]);
  });
});

describe("canvas tools", () => {
  it("are in the agent manifest with their JSON schemas", () => {
    const names = toolManifest().map((t) => t.name);
    for (const t of ["canvas_help", "canvas_get", "canvas_set", "canvas_add", "canvas_update", "canvas_remove", "canvas_figure", "canvas_boards", "canvas_import"]) expect(names).toContain(t);
    const add = toolManifest().find((t) => t.name === "canvas_add")!;
    expect(JSON.stringify(add.input_schema)).toContain("heatmap");
  });

  it("an agent adds blocks, an app figure needs its result first, and a board can be listed", async () => {
    expect(await call("canvas_add", { block: { kind: "text", text: "## Q", id: "q" } }, "agent")).toBe(true);
    expect(await call("canvas_figure", { source: "evaluation.value" }, "agent")).toBe(false);
    expect(store.getState().log.at(-1)?.message).toMatch(/No evaluation yet/);
    expect(await call("canvas_boards", { action: "new", name: "Second" }, "agent")).toBe(true);
    expect(store.getState().log.at(-1)?.message).toMatch(/open: Second/);
    expect(await call("canvas_update", { id: "q", block: { kind: "table" }, board: "Board" }, "agent")).toBe(false);
  });

  it("copies the evaluation's value chart as plain data", () => {
    const side = (eq: number[]) => ({ equity: eq, drawdown: eq.map(() => 0), years: [{ year: 2020, return: 0.1 }], metrics: { cagr: 0.05, sharpe: 0.5, sortino: null, max_drawdown: -0.2, calmar: null, irr: null }, liquidation_value: 1, total_tax: 0, n_trades: 3 });
    store.setState({ evaluation: { bars: 2, dates: ["2020-01-02", "2020-01-03"], strategy: side([100, 101]), benchmark: side([100, 99]), fan: null, benchmark_asset: "world" } as never });
    const b = figureFrom("evaluation.value");
    expect(b.kind === "figure" && b.figure.type === "chart" && b.figure.layers.map((l) => [l.name, l.data])).toEqual([
      ["Rule", [["2020-01-02", 100], ["2020-01-03", 101]]],
      ["Buy and hold world", [["2020-01-02", 100], ["2020-01-03", 99]]],
    ]);
    expect(blockSchema.safeParse(figureFrom("evaluation.kpis")).success).toBe(true);
    expect(blockSchema.safeParse(figureFrom("evaluation.years")).success).toBe(true);
    store.setState({ evaluation: null });
  });
});
