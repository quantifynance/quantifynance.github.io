// Agent link: the tab long-polls a local bridge (public/bridge.py) that the
// user's agent starts; calls run through the same tool registry as the buttons.
import { call, invoke, LONG, setAgent, startJob, store, toolManifest, tools, type ToolName } from "./app";
import { planStore } from "./plan";

// `?port=` picks another relay port (several tabs or test runs side by side).
const asked = typeof location === "undefined" ? NaN : Number(new URLSearchParams(location.search).get("port"));
export const PORT = Number.isInteger(asked) && asked > 1024 && asked < 65536 ? asked : 8777;
export const BRIDGE = `http://127.0.0.1:${PORT}`;

let abort: AbortController | null = null;
let running = 0;

export function newToken(): string {
  return [...crypto.getRandomValues(new Uint8Array(16))].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/** WebKit blocks http://127.0.0.1 from an HTTPS page (mixed content, bug 171934). */
export const isSafari = () => /^((?!chrome|chromium|android|firefox).)*safari/i.test(navigator.userAgent);

export function instruction(token: string, origin: string): string {
  const auth = `-H 'Authorization: Bearer ${token}'`;
  return `Quantifynance is open in my browser and offers you tools through a local relay. Set it up and use it:

1. Start the relay as a background process (one file, Python 3 standard library, listens on 127.0.0.1:${PORT} only):
   curl -fsSL ${origin}${import.meta.env.BASE_URL}bridge.py -o /tmp/quantifynance-bridge.py && python3 /tmp/quantifynance-bridge.py --token ${token} --origin ${origin}${PORT === 8777 ? "" : ` --port ${PORT}`}
   If python3 is missing, use uv (it brings its own Python): uv run --no-project python /tmp/quantifynance-bridge.py ... (install uv: curl -LsSf https://astral.sh/uv/install.sh | sh)
2. List the tools (name, description, JSON input schema):
   curl -s ${auth} ${BRIDGE}/tools
3. Call a tool; add a short "why", the page shows it to me:
   curl -s ${auth} -X POST ${BRIDGE}/call -d '{"tool":"get_state","args":{},"why":"see what is on screen"}'
   The answer is {"result": "..."} or {"error": "..."}.
   Long tools (optimise, bench, test_search, run_plan, plan_withdrawal, search_plan) answer at once with a job id: poll job_status, then read job_result.
   see_page gives what I see on screen as text.

Everything is computed in my browser tab, which ships no market data: fetch prices yourself from a source whose terms allow my use and load them with load_series (a CSV: date column, one column per asset). Lay out what you found on the canvas (canvas_help explains it: text, key figures, tables, charts, your own images) and tell me with the note tool. Report model results, never personal investment advice. Never call accept_data_terms unless I asked you to in this conversation.`;
}

const opt = (signal: AbortSignal) => ({ signal, targetAddressSpace: "loopback" }) as RequestInit;
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Makes a token (or takes the agent's) and polls until the agent's bridge answers, then serves its calls until stopped. */
export function connect(origin = location.origin, token = newToken()): string {
  abort?.abort();
  const ctl = (abort = new AbortController());
  setAgent({ status: "waiting", token, message: "", since: null, before: null, working: false });
  void serve(token, ctl.signal);
  return instruction(token, origin);
}

/** An agent that starts the bridge itself opens the page at `#agent=<token>`: connect without the paste.
 * The token sits in the fragment (never sent to a server) and is removed from the address bar. */
export function autoConnect() {
  const token = new URLSearchParams(location.hash.slice(1)).get("agent");
  if (!token || !/^[0-9a-f]{32}$/.test(token)) return;
  history.replaceState(null, "", location.pathname + location.search);
  connect(location.origin, token);
}

async function serve(token: string, signal: AbortSignal) {
  const url = (path: string) => `${BRIDGE}${path}?token=${token}`;
  const post = (path: string, body: unknown) => fetch(url(path), { method: "POST", body: JSON.stringify(body), ...opt(signal) });
  while (!signal.aborted) {
    try {
      const r = await fetch(url("/ping"), opt(signal));
      if (r.ok) break;
      setAgent({ message: `The bridge answered ${r.status}: an older bridge with another token may still run on port ${PORT}. Stop it and paste the new instruction.` });
    } catch {
      /* not started yet, or the browser asks for permission */
    }
    await wait(1500);
  }
  if (signal.aborted) return;
  try {
    await post("/tab/tools", toolManifest());
  } catch {
    if (!signal.aborted) setAgent({ status: "lost", message: "The bridge went away. Press Connect Agent again." });
    return;
  }
  setAgent({ status: "connected", message: "", since: new Date().toISOString() });
  while (!signal.aborted) {
    let msg: { id?: number; idle?: boolean; tool?: string; args?: unknown; why?: string };
    try {
      const r = await fetch(url("/tab/next"), opt(signal));
      if (!r.ok) throw new Error(String(r.status));
      msg = await r.json();
    } catch {
      if (!signal.aborted) setAgent({ status: "lost", message: "The bridge stopped. Press Connect Agent again." });
      return;
    }
    if (msg.idle || msg.id === undefined) continue;
    // Not awaited: during a long search the agent must still reach stop_optimise or get_state.
    const id = msg.id;
    void run(msg.tool, msg.args ?? {}, msg.why).then((reply) => {
      if (!signal.aborted) post(`/tab/reply/${id}`, reply).catch(() => {});
    });
  }
}

export async function run(tool: string | undefined, args: unknown, why?: string): Promise<{ result: string } | { error: string }> {
  if (!tool || !(tool in tools)) return { error: `No tool "${tool}". Tools: ${Object.keys(tools).join(", ")}` };
  const w = typeof why === "string" ? why.slice(0, 200) : undefined;
  setAgent({ working: ++running > 0 });
  const job = LONG.has(tool) ? startJob(tool as ToolName, args, w) : null;
  const done = job ? job.done : invoke(tool as ToolName, args, "agent", w);
  void done.finally(() => setAgent({ working: --running > 0 }));
  if (job) return { result: `Started job ${job.id} (${tool}). Poll job_status {"id": ${job.id}} every few seconds; job_result {"id": ${job.id}} gives the answer when it is done, job_cancel stops it.` };
  const e = await done;
  return e.ok ? { result: e.message } : { error: e.message };
}

/** Stop agent: ends the bridge, drops the token and stops a running search. */
export async function disconnect() {
  const token = store.getState().agent.token;
  abort?.abort();
  abort = null;
  setAgent({ status: "off", token: null, message: "", working: false });
  if (store.getState().gp.status === "running") await call("stop_optimise", {});
  if (planStore.getState().busy === "search") await call("stop_plan_search", {});
  if (token) await fetch(`${BRIDGE}/tab/bye?token=${token}`, { method: "POST", targetAddressSpace: "loopback" } as RequestInit).catch(() => {});
}
