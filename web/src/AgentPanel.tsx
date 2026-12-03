import { useState } from "react";
import { useStore } from "zustand";
import { connect, disconnect, instruction, isSafari } from "./agent";
import { answerNote, call, dismissNote, setAgent, store, undoAgent, type LogEntry, type State, type View } from "./app";

const use = <T,>(f: (s: State) => T) => useStore(store, f);
const clock = (iso: string) => new Date(iso).toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit", second: "2-digit" });
const short = (s: string, n: number) => (s.length > n ? `${s.slice(0, n - 1)}…` : s);
export const VIEW_TITLES: Record<View, string> = { data: "Data", strategy: "Strategy", plan: "Plan", depot: "Depot", canvas: "Canvas", agent: "Agent", log: "Log" };

function args(a: unknown) {
  const s = JSON.stringify(a);
  return !s || s === "{}" ? "" : short(s, 60);
}

/** Top-bar pill: connection state; opens the Agent panel. */
export function AgentPill() {
  const a = use((s) => s.agent);
  const text = { off: "Agent: not connected", waiting: "Agent: waiting for the bridge", connected: a.note?.choices.length && a.note.answer === null ? "Agent connected · waiting for you" : a.working ? "Agent connected · working" : "Agent connected", lost: "Agent: link lost" }[a.status];
  return (
    <>
      <button className={`pill${a.status === "connected" ? " agent" : ""}`} onClick={() => call("show_view", { view: "agent" })} aria-label={`${text}. Open the Agent panel`}>
        <span className={`dot${a.status === "connected" ? " agent" : ""}`} />
        {text}
      </button>
      {(a.status === "connected" || a.status === "waiting") && (
        <button className="pill" onClick={() => disconnect()}>
          Stop agent
        </button>
      )}
    </>
  );
}

function Note() {
  const note = use((s) => s.agent.note);
  if (!note) return null;
  return (
    <div className="say" role="status">
      <div className="row tight">
        <strong className="agent-ink">Agent note</strong>
        <span className="muted small">{clock(note.time)}</span>
        <span className="grow" />
        <button className="icon" aria-label="Dismiss the note" onClick={dismissNote}>
          ×
        </button>
      </div>
      <p>{note.text}</p>
      {note.choices.length > 0 && (
        <div className="row tight">
          {note.choices.map((c, i) => (
            <button key={c} className={i === 0 ? "agent-btn" : ""} disabled={note.answer !== null} aria-pressed={note.answer === c} onClick={() => answerNote(c)}>
              {c}
            </button>
          ))}
          {note.answer !== null && <span className="muted small">{note.answer ? `You chose "${note.answer}"` : "Not answered"}</span>}
        </div>
      )}
    </div>
  );
}

/** Over every stage: the agent's note, and on the Agent panel which view the agent opened. */
export function AgentBanner() {
  const view = use((s) => s.view);
  const a = use((s) => s.agent);
  const opened = view === "agent" && a.follow && a.view && a.view.view !== "agent" ? a.view : null;
  return (
    <>
      {opened && (
        <div className="card agent-banner">
          <span className="dot agent" />
          <span>
            <strong>Your agent opened this view:</strong>{" "}
            <span className="muted">
              {VIEW_TITLES[opened.view]}
              {opened.view === "strategy" ? `, ${opened.tab === "results" ? "search results" : "evaluation"}` : ""}
            </span>
          </span>
          <span className="grow" />
          <button onClick={() => call("show_view", { view: opened.view, tab: opened.tab })}>Open in {VIEW_TITLES[opened.view]}</button>
        </div>
      )}
      {view !== "agent" && <Note />}
    </>
  );
}

function Feed({ log }: { log: LogEntry[] }) {
  if (!log.length) return <p className="muted small">No calls yet.</p>;
  return (
    <ol className="feed" aria-label="Agent calls, newest first">
      {log.map((e, i) => (
        <li key={log.length - i}>
          <span className={`ic ${e.ok ? "ok" : "bad"}`} aria-label={e.ok ? "done" : "failed"}>
            {e.ok ? "✓" : "!"}
          </span>
          <div className="feed-body">
            <div className="feed-tool">
              {e.tool} <span className="muted">{args(e.args)}</span>
            </div>
            {e.why && <div className="small">{e.why}</div>}
            <div className={`small ${e.ok ? "muted" : "error"}`}>{short(e.message, 160)}</div>
          </div>
          <span className="muted small feed-time">{clock(e.time).slice(0, 5)}</span>
        </li>
      ))}
    </ol>
  );
}

export function AgentSide() {
  const a = use((s) => s.agent);
  const log = use((s) => s.log);
  const calls = log.filter((e) => e.source === "agent").reverse();
  const linked = a.status === "connected" || a.status === "waiting";
  const pending = !a.follow && a.view;
  return (
    <>
      <section>
        <div className="row tight">
          <h2 className="flush">Your agent</h2>
          <span className="grow" />
          {a.since && a.status === "connected" && <span className="muted small">since {clock(a.since).slice(0, 5)}</span>}
        </div>
        <p className="small" role="status">
          <span className={`dot${a.status === "connected" ? " agent" : ""}`} />{" "}
          {{ off: "Not connected.", waiting: "Waiting for your agent to start the bridge…", connected: a.working ? "Connected, working." : "Connected.", lost: "The link was lost." }[a.status]}
          {a.message && <span className="muted"> {a.message}</span>}
        </p>
        {isSafari() ? (
          <p className="error small">The agent link needs Chrome or Firefox: Safari blocks this page from reaching your computer's local bridge. The rest of the site works here.</p>
        ) : linked ? (
          <button onClick={() => disconnect()}>Stop agent</button>
        ) : (
          <button className="agent-btn" onClick={() => connect()}>
            Connect Agent
          </button>
        )}
        <div className="chips">
          <span className="chip">Reads and changes data, strategy, runs ✓</span>
          <span className="chip">{a.depot ? "Reads your depot ✓" : "Depot: not readable"}</span>
          <span className="chip warn">Data terms: only you agree</span>
        </div>
        <label className="check">
          <input type="checkbox" checked={a.follow} onChange={(e) => setAgent({ follow: e.target.checked })} />
          Follow the agent's view
        </label>
        <label className="check">
          <input type="checkbox" checked={a.depot} onChange={(e) => setAgent({ depot: e.target.checked })} />
          Let the agent read my depot
        </label>
        {pending && (
          <p className="small">
            Your agent wants to show you {VIEW_TITLES[pending.view]}
            {pending.view === "strategy" ? ` (${pending.tab === "results" ? "search results" : "evaluation"})` : ""}.{" "}
            <button className="link" onClick={() => call("show_view", { view: pending.view, tab: pending.tab })}>
              Open it
            </button>
          </p>
        )}
      </section>
      <Note />
      <section>
        <button disabled={!a.before} onClick={undoAgent}>
          Undo its changes
        </button>
        <p className="muted small pad-top">
          Puts back the strategy tree, the run settings, the evaluation and the search results as they were before the agent's first call since you connected, last
          changed something yourself or undid. Loaded data, the depot and the log stay.
        </p>
      </section>
      <section>
        <h2>What it did</h2>
        <Feed log={calls} />
      </section>
      <p className="muted small">You talk to your agent where it runs (e.g. Claude Code). Here you see each step, follow along, stop it or undo it.</p>
    </>
  );
}

/** The Agent panel's stage when it shows no view of the agent: how to connect. */
export function AgentStage() {
  const a = use((s) => s.agent);
  const [copied, setCopied] = useState(false);
  if (a.status === "connected")
    return (
      <p className="muted empty">
        Your agent is connected. {a.follow ? "Views it opens appear here." : "You are not following its view; switch it on in the left panel to see what it opens."}
      </p>
    );
  const text = a.token ? instruction(a.token, location.origin) : "";
  return (
    <div className="card pad agent-connect">
      <h1>Connect your agent</h1>
      <p className="muted">
        Your agent (Claude Code, Codex or any agent with a shell) can drive this page: load data, edit and run strategies, search, show you results. It starts a
        small relay on your computer (127.0.0.1 only, one Python file); nothing leaves this machine.
      </p>
      {!a.token ? (
        <p>Press Connect Agent on the left. You get an instruction with a one-time key to paste into your agent.</p>
      ) : (
        <>
          <p>
            Paste this into your agent. <strong>Your browser will ask to allow access to devices on your local network: allow it</strong>, or the page cannot reach
            the relay.
          </p>
          <pre className="instruction">{text}</pre>
          <button
            onClick={() =>
              navigator.clipboard.writeText(text).then(
                () => setCopied(true),
                () => setCopied(false),
              )
            }
          >
            {copied ? "Copied" : "Copy"}
          </button>
        </>
      )}
    </div>
  );
}
