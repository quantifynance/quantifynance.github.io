// Named strategies the Plan's phases pick from, kept in this browser
// (exportable as a file), so tinkering in the Strategy view leaves a plan alone.
import type { Strategy } from "./tree";

/** What the rule had shown when it was saved. */
export type Checks = {
  /** Yearly return if sold at the end, all tax paid; `cagr`/`benchmark_cagr` in older entries (no tax on a final sale). */
  holdout?: { all_tax?: number | null; cagr?: number | null; benchmark: string; benchmark_all_tax?: number | null; benchmark_cagr?: number | null };
  /** The search that found it, tested by CPCV: its picks beat every buy and hold on `beat` of `of` histories. */
  cpcv?: { beat: number; of: number };
};
export type SavedStrategy = { name: string; strategy: Strategy; assets: string[]; saved: string; data: string; checks: Checks };
export type Kv = { getItem(k: string): string | null; setItem(k: string, v: string): void };

const KEY = "quantifynance.library";

function parse(text: string): SavedStrategy[] {
  const v: unknown = JSON.parse(text);
  const ok = (e: unknown): e is SavedStrategy => {
    const s = e as SavedStrategy;
    return !!s && typeof s.name === "string" && !!s.strategy && typeof s.strategy.root === "object" && Array.isArray(s.assets);
  };
  if (!Array.isArray(v) || !v.every(ok)) throw new Error("Not a strategy library: expected a list of saved strategies.");
  return v;
}

export function openLibrary(kv: Kv) {
  let items: SavedStrategy[] = [];
  try {
    items = parse(kv.getItem(KEY) ?? "[]");
  } catch {
    /* unreadable: start empty */
  }
  const keep = () => {
    try {
      kv.setItem(KEY, JSON.stringify(items));
    } catch {
      /* kept for this page only */
    }
  };
  const put = (s: SavedStrategy) => {
    const had = items.some((x) => x.name === s.name);
    items = [...items.filter((x) => x.name !== s.name), s].sort((a, b) => a.name.localeCompare(b.name));
    return had;
  };
  return {
    list: () => items,
    get: (name: string) => items.find((s) => s.name === name),
    save(s: SavedStrategy) {
      put(s);
      keep();
    },
    remove(name: string) {
      items = items.filter((s) => s.name !== name);
      keep();
    },
    export: () => JSON.stringify(items, null, 1),
    import(text: string) {
      const incoming = parse(text);
      let replaced = 0;
      for (const s of incoming) replaced += put(s) ? 1 : 0;
      keep();
      return { added: incoming.length - replaced, replaced };
    },
  };
}
export type Library = ReturnType<typeof openLibrary>;
