import { StrictMode, useEffect, useState, type FunctionComponent, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { useStore } from "zustand";
import { autoConnect } from "./agent";
import { AgentBanner, AgentPill, AgentSide, AgentStage } from "./AgentPanel";
import { call, setEngine, startData, store, type View } from "./app";
import { createEngine } from "./engine";
import { DataSide, DataStage, DepotSide, DepotStage, LogStage, StrategySide, StrategyStage } from "./panels";
import { setPlanEngine } from "./plan";
import { PlanSide, PlanStage } from "./PlanPanel";
import { CanvasSide, CanvasStage } from "./CanvasView";
import "./styles.css";

const icon = (d: ReactNode) => (
  <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
    {d}
  </svg>
);

const VIEWS: { id: View; title: string; icon: ReactNode; side?: FunctionComponent; stage: FunctionComponent; bottom?: boolean }[] = [
  {
    id: "data",
    title: "Data",
    icon: icon(
      <>
        <ellipse cx="12" cy="5" rx="8" ry="3" />
        <path d="M4 5v14c0 1.7 3.6 3 8 3s8-1.3 8-3V5M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3" />
      </>,
    ),
    side: DataSide,
    stage: DataStage,
  },
  {
    id: "strategy",
    title: "Strategy",
    icon: icon(
      <>
        <circle cx="6" cy="5" r="2" />
        <circle cx="6" cy="19" r="2" />
        <circle cx="18" cy="12" r="2" />
        <path d="M6 7v10M8 5h4a4 4 0 0 1 4 4v1M8 19h4a4 4 0 0 0 4-4v-1" />
      </>,
    ),
    side: StrategySide,
    stage: StrategyStage,
  },
  {
    id: "plan",
    title: "Plan",
    icon: icon(<path d="M3 20h18M5 16l4-5 4 3 6-8M15 6h4v4" />),
    side: PlanSide,
    stage: PlanStage,
  },
  {
    id: "depot",
    title: "Depot",
    icon: icon(
      <>
        <rect x="3" y="7" width="18" height="13" rx="2" />
        <path d="M9 7V5a2 2 0 0 1 2-2h2a2 2 0 0 1 2 2v2" />
      </>,
    ),
    side: DepotSide,
    stage: DepotStage,
  },
  {
    id: "canvas",
    title: "Canvas",
    icon: icon(
      <>
        <rect x="3" y="3" width="18" height="18" rx="2" />
        <path d="M3 10h18M10 10v11" />
      </>,
    ),
    side: CanvasSide,
    stage: CanvasStage,
  },
  {
    id: "agent",
    title: "Agent",
    icon: icon(<path d="M9 2v5M15 2v5M6 7h12v4a6 6 0 0 1-12 0zM12 17v5" />),
    side: AgentSide,
    stage: AgentStage,
    bottom: true,
  },
  { id: "log", title: "Log", icon: icon(<path d="M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01" />), stage: LogStage, bottom: true },
];

function Rail({ view }: { view: View }) {
  const item = (v: (typeof VIEWS)[number]) => (
    <button key={v.id} className={v.id === view ? "on" : ""} aria-current={v.id === view ? "page" : undefined} onClick={() => call("show_view", { view: v.id })}>
      {v.icon}
      <span>{v.title}</span>
    </button>
  );
  return (
    <nav className="rail" aria-label="Sections">
      {VIEWS.filter((v) => !v.bottom).map(item)}
      <span className="sep" />
      {VIEWS.filter((v) => v.bottom).map(item)}
    </nav>
  );
}

const WIDTHS = "quantifynance.sideWidths";
const DEFAULT_W: Partial<Record<View, number>> = { strategy: 460 };
const readWidths = (): Partial<Record<View, number>> => {
  try {
    return JSON.parse(localStorage.getItem(WIDTHS) ?? "{}");
  } catch {
    return {};
  }
};

/** Side panel width per view: drag the edge, arrow keys on it, double-click resets; kept in this browser. */
function useSideWidth(view: View): [number, (w: number | null) => void] {
  const [widths, setWidths] = useState(readWidths);
  const w = widths[view] ?? DEFAULT_W[view] ?? 320;
  const set = (x: number | null) =>
    setWidths((old) => {
      const next = { ...old };
      if (x === null) delete next[view];
      else next[view] = Math.round(Math.min(Math.max(x, 260), window.innerWidth * 0.7));
      try {
        localStorage.setItem(WIDTHS, JSON.stringify(next));
      } catch {
        /* private window: the width just isn't kept */
      }
      return next;
    });
  return [w, set];
}

type Dock = "left" | "right" | "hidden";
const DOCK = "quantifynance.dock";

/** Where the settings panel sits: left, right or hidden (results full width); kept in this browser. */
function useDock(): [Dock, (d: Dock) => void] {
  const [dock, setDock] = useState<Dock>(() => {
    try {
      const d = localStorage.getItem(DOCK);
      return d === "right" || d === "hidden" ? d : "left";
    } catch {
      return "left";
    }
  });
  const set = (d: Dock) => {
    setDock(d);
    try {
      localStorage.setItem(DOCK, d);
    } catch {
      /* private window: not kept */
    }
  };
  return [dock, set];
}

function DockSwitch({ dock, onDock }: { dock: Dock; onDock: (d: Dock) => void }) {
  const opt = (d: Dock, text: string, title: string) => (
    <button className={dock === d ? "on" : ""} aria-pressed={dock === d} aria-label={title} title={title} onClick={() => onDock(d)}>
      {text}
    </button>
  );
  return (
    <span className="dock" role="group" aria-label="Settings panel">
      {opt("left", "◧", "Settings on the left")}
      {opt("hidden", "▢", "Hide the settings: results full width")}
      {opt("right", "◨", "Settings on the right")}
    </span>
  );
}

function Splitter({ width, onWidth, sign = 1 }: { width: number; onWidth: (w: number | null) => void; sign?: 1 | -1 }) {
  const drag = (e: ReactPointerEvent<HTMLDivElement>) => {
    const x0 = e.clientX;
    const el = e.currentTarget;
    el.setPointerCapture(e.pointerId);
    const move = (m: PointerEvent) => onWidth(width + sign * (m.clientX - x0));
    const up = () => {
      el.removeEventListener("pointermove", move);
      el.removeEventListener("pointerup", up);
    };
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", up);
  };
  return (
    <div
      className="splitter"
      role="separator"
      aria-orientation="vertical"
      aria-label="Resize the side panel"
      aria-valuenow={width}
      tabIndex={0}
      title="Drag to resize, double-click to reset"
      onPointerDown={drag}
      onDoubleClick={() => onWidth(null)}
      onKeyDown={(e) => {
        if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
          e.preventDefault();
          onWidth(width + sign * (e.key === "ArrowLeft" ? -24 : 24));
        }
      }}
    />
  );
}

// One pool for the page: StrictMode mounts App twice in dev, and a second pool
// finishing late replaced the engine after data was loaded into the first.
const engineReady = createEngine();

function App() {
  const view = useStore(store, (s) => s.view);
  const series = useStore(store, (s) => s.series);
  const agentView = useStore(store, (s) => (s.agent.follow ? s.agent.view?.view : undefined));
  const [status, setStatus] = useState("Loading the calculation engine…");
  useEffect(() => {
    let live = true;
    engineReady
      .then((e) => {
        if (!live) return;
        setEngine(e);
        setPlanEngine(e);
        setStatus("");
        return startData();
      })
      .catch((err) => live && setStatus(`The calculation engine did not load: ${err}`));
    return () => {
      live = false;
    };
  }, []);
  const [sideW, setSideW] = useSideWidth(view);
  // Phones show the settings or the results, switched by a bar (CSS hides the bar on wider screens),
  // remembered per view; the first visit to Data shows the ways to prices, not the settings.
  const [panes, setPanes] = useState<Partial<Record<View, "side" | "stage">>>({});
  const pane = panes[view] ?? (view === "data" && !series ? "stage" : "side");
  const setPane = (p: "side" | "stage") => setPanes((x) => ({ ...x, [view]: p }));
  const [dock, setDock] = useDock();
  const v = VIEWS.find((x) => x.id === view)!;
  const Side = v.side;
  // The Agent panel shows the agent's controls next to the view the agent opened.
  const Stage = view === "agent" && agentView ? VIEWS.find((x) => x.id === agentView)!.stage : v.stage;
  return (
    <div className="app">
      <header className="top">
        <span className="brand">Quantifynance</span>
        <span className="muted small wide-only">{series ? series.name : "Test your strategies after tax, alone or with your agent"}</span>
        <span className="grow" />
        {status && (
          <span className="muted small" role="status">
            {status}
          </span>
        )}
        {Side && <DockSwitch dock={dock} onDock={setDock} />}
        <AgentPill />
        <a className="small about-link" href={`${import.meta.env.BASE_URL}about.html`}>
          About · not advice
        </a>
      </header>
      <div className={`body pane-${Side ? pane : "stage"} dock-${dock}`}>
        <Rail view={view} />
        {Side && (
          <div className="pane-switch" role="tablist" aria-label="Show">
            <button role="tab" aria-selected={pane === "side"} className={pane === "side" ? "on" : ""} onClick={() => setPane("side")}>
              Settings
            </button>
            <button role="tab" aria-selected={pane === "stage"} className={pane === "stage" ? "on" : ""} onClick={() => setPane("stage")}>
              {view === "data" ? "Prices" : "Results"}
            </button>
          </div>
        )}
        {Side && (
          <>
            <aside className={`side side-${view}`} aria-label={`${v.title} settings`} style={{ width: sideW }}>
              <Side />
            </aside>
            <Splitter width={sideW} onWidth={setSideW} sign={dock === "right" ? -1 : 1} />
          </>
        )}
        <main className="stage" aria-label={v.title}>
          <AgentBanner />
          <Stage />
        </main>
      </div>
    </div>
  );
}

autoConnect();
createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
