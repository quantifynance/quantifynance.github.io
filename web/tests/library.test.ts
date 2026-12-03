import { describe, expect, it } from "vitest";
import { openLibrary, type SavedStrategy } from "../src/library";

function memory() {
  const m = new Map<string, string>();
  return { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => void m.set(k, v) };
}

const entry = (name: string, w = 1): SavedStrategy => ({
  name,
  strategy: { root: { kind: "weights", mix: [["world", w]] }, rebalance: { band: 0.05 } },
  assets: ["world"],
  saved: "2026-11-17T10:00:00Z",
  data: "demo · 2024-12-31",
  checks: {},
});

describe("strategy library", () => {
  it("keeps strategies by name across reopening, a save replacing the same name", () => {
    const kv = memory();
    const lib = openLibrary(kv);
    lib.save(entry("Max CAGR"));
    lib.save(entry("Calm", 0.5));
    lib.save(entry("Max CAGR", 0.8));
    const again = openLibrary(kv);
    expect(again.list().map((s) => s.name)).toEqual(["Calm", "Max CAGR"]);
    expect(again.get("Max CAGR")?.strategy.root).toEqual({ kind: "weights", mix: [["world", 0.8]] });
    again.remove("Calm");
    expect(openLibrary(kv).list().map((s) => s.name)).toEqual(["Max CAGR"]);
  });

  it("exports and imports, counting what was added and replaced", () => {
    const a = openLibrary(memory());
    a.save(entry("A"));
    a.save(entry("B"));
    const b = openLibrary(memory());
    b.save(entry("B", 0.3));
    expect(b.import(a.export())).toEqual({ added: 1, replaced: 1 });
    expect(b.get("B")?.strategy.root).toEqual({ kind: "weights", mix: [["world", 1]] });
  });

  it("rejects an import that is not a library and leaves the entries alone", () => {
    const lib = openLibrary(memory());
    lib.save(entry("A"));
    expect(() => lib.import('{"nope": 1}')).toThrow(/library/);
    expect(() => lib.import("[{\"name\": \"x\"}]")).toThrow(/library/);
    expect(lib.list().map((s) => s.name)).toEqual(["A"]);
  });

  it("starts empty when the storage is broken or unreadable", () => {
    const broken = { getItem: () => { throw new Error("denied"); }, setItem: () => { throw new Error("denied"); } };
    const lib = openLibrary(broken);
    expect(lib.list()).toEqual([]);
    lib.save(entry("A"));
    expect(lib.get("A")?.name).toBe("A");
    const garbage = memory();
    garbage.setItem("quantifynance.library", "{not json");
    expect(openLibrary(garbage).list()).toEqual([]);
  });
});
