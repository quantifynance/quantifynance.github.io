import { afterEach, describe, expect, it, vi } from "vitest";
import { createEngine } from "../src/engine";

type Msg = { id: number; type: string };
const workers: FakeWorker[] = [];

// Answers every message at once except bench, which waits for `reply`.
class FakeWorker {
  inbox: Msg[] = [];
  dead = false;
  onmessage: ((e: { data: unknown }) => void) | null = null;
  constructor() {
    workers.push(this);
  }
  postMessage(m: Msg) {
    this.inbox.push(m);
    if (m.type !== "bench") queueMicrotask(() => this.reply(m.id, m.type === "data" ? "{}" : "null"));
  }
  reply(id: number, value: string) {
    if (!this.dead) this.onmessage?.({ data: { id, ok: true, value } });
  }
  terminate() {
    this.dead = true;
  }
}

afterEach(() => {
  vi.unstubAllGlobals();
  workers.length = 0;
});

describe("worker pool", () => {
  it("a stopped call ends its worker, which restarts with the series and the other calls it held", async () => {
    vi.stubGlobal("Worker", FakeWorker);
    vi.stubGlobal("navigator", { hardwareConcurrency: 3 }); // two workers
    const engine = await createEngine();
    await engine.loadSeries("date,a\n2020-01-01,1\n");
    const [stop, keep] = [new AbortController(), new AbortController()];
    const run = { start: null } as never;
    const stopped = engine.bench({} as never, run, {}, stop.signal);
    const kept = engine.bench({} as never, run, {}, keep.signal);
    await new Promise((ok) => setTimeout(ok, 0));
    expect(workers[1].inbox.filter((m) => m.type === "bench")).toHaveLength(2); // worker 0 keeps the GP state

    stop.abort();
    await expect(stopped).rejects.toThrow("stopped");
    expect(workers[1].dead).toBe(true);
    const fresh = workers[2];
    expect(fresh.inbox.map((m) => m.type)).toEqual(["data", "bench"]);
    fresh.reply(fresh.inbox[1].id, '{"ok":1}');
    await expect(kept).resolves.toEqual({ ok: 1 });
  });
});
