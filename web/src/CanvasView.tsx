import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useStore } from "zustand";
import { renderToStaticMarkup } from "react-dom/server";
import { call, FIGURE_SOURCES, store } from "./app";
import { canvasStore, markdown, moveBlock, type Block, type Board, type Chart, type Heatmap, type Inline } from "./canvas";
import { ramp } from "./charts";

const COLORS: Record<string, string> = { c1: "--strategy", c2: "--s1", c3: "--s2", c4: "--s3", c5: "--s4", c6: "--s5", muted: "--muted", good: "--good", bad: "--bad" };
const ORDER = ["c1", "c2", "c3", "c4", "c5", "c6"];
const colorOf = (c: string | undefined, k: number) => `var(${COLORS[c ?? ORDER[k % ORDER.length]]})`;

type Fmt = "number" | "percent" | "money" | undefined;
export function fmt(v: number | null | undefined, f: Fmt): string {
  if (v === null || v === undefined || !Number.isFinite(v)) return "n/a";
  if (f === "percent") return `${(v * 100).toFixed(Math.abs(v) < 0.1 ? 1 : 0)}%`;
  const a = Math.abs(v);
  if (f === "money") return a >= 1e6 ? `${(v / 1e6).toFixed(1)}M` : a >= 1e4 ? `${Math.round(v / 1e3)}k` : Math.round(v).toLocaleString("en-GB");
  return a >= 1e6 ? `${(v / 1e6).toFixed(1)}M` : a >= 1e4 ? `${(v / 1e3).toFixed(0)}k` : a >= 100 ? v.toFixed(0) : a >= 1 ? +v.toFixed(2) + "" : +v.toPrecision(2) + "";
}

/** Width of a box, following resizes; `fixed` for the static export. */
function useWidth(fixed?: number): [React.RefObject<HTMLDivElement | null>, number] {
  const ref = useRef<HTMLDivElement | null>(null);
  const [w, setW] = useState(fixed ?? 640);
  useEffect(() => {
    if (fixed || !ref.current || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(([e]) => setW(Math.max(240, Math.round(e.contentRect.width))));
    ro.observe(ref.current);
    return () => ro.disconnect();
  }, [fixed]);
  return [ref, w];
}

const niceStep = (span: number, n: number) => {
  const raw = span / Math.max(1, n);
  const p = 10 ** Math.floor(Math.log10(raw || 1));
  return [1, 2, 2.5, 5, 10].map((m) => m * p).find((s) => s >= raw) ?? 10 * p;
};

const day = (s: string) => Date.parse(`${s.length === 7 ? `${s}-01` : s.slice(0, 10)}T00:00:00Z`);

type XKind = "time" | "linear" | "band";

function ChartView({ f, fixed }: { f: Chart; fixed?: number }) {
  const [ref, W] = useWidth(fixed);
  const [hover, setHover] = useState<number | null>(null);
  const H = f.height ?? 260;
  const m = { l: 56, r: 14, t: 10, b: f.x?.label ? 40 : 26 };
  const pw = W - m.l - m.r;
  const ph = H - m.t - m.b;
  const geo = useMemo(() => {
    const rows = f.layers.flatMap((l) => l.data ?? []);
    const first = rows[0]?.[0];
    const kind: XKind = f.x?.type ?? (typeof first === "number" ? "linear" : typeof first === "string" && /^\d{4}-\d{2}/.test(first) ? "time" : "band");
    const cats = kind === "band" ? [...new Set(rows.map((r) => String(r[0])))] : [];
    const xnum = (v: string | number) => (kind === "time" ? day(String(v)) : kind === "band" ? cats.indexOf(String(v)) : Number(v));
    let xs = rows.map((r) => xnum(r[0]));
    for (const l of f.layers) if (l.mark === "rule" && l.x !== undefined) xs.push(xnum(l.x));
    xs = xs.filter(Number.isFinite);
    let [x0, x1] = kind === "band" ? [-0.5, cats.length - 0.5] : [Math.min(...xs), Math.max(...xs)];
    if (x0 === x1) [x0, x1] = [x0 - 1, x1 + 1];
    const log = !!f.y?.log;
    const ys: number[] = [];
    for (const l of f.layers) {
      if (l.mark === "rule" && l.y !== undefined) ys.push(l.y);
      for (const r of l.data ?? []) for (const v of r.slice(1)) if (typeof v === "number" && Number.isFinite(v) && (!log || v > 0)) ys.push(v);
      if (!log && (l.mark === "bar" || l.mark === "area")) ys.push(0);
    }
    let y0 = f.y?.min ?? Math.min(...ys);
    let y1 = f.y?.max ?? Math.max(...ys);
    if (!Number.isFinite(y0) || !Number.isFinite(y1)) [y0, y1] = [0, 1];
    if (y0 === y1) [y0, y1] = log ? [y0 / 2, y1 * 2] : [y0 - 1, y1 + 1];
    if (!log && f.y?.min === undefined && y0 !== 0) y0 -= (y1 - y0) * 0.04;
    if (!log && f.y?.max === undefined) y1 += (y1 - y0) * 0.04;
    const ly = (v: number) => (log ? Math.log10(v) : v);
    const sx = (v: number) => m.l + ((v - x0) / (x1 - x0)) * pw;
    const sy = (v: number) => m.t + ph - ((ly(v) - ly(y0)) / (ly(y1) - ly(y0))) * ph;
    // ticks
    let yt: number[] = [];
    if (log) {
      for (let e = Math.floor(Math.log10(y0)); e <= Math.ceil(Math.log10(y1)); e++) for (const k of [1, 2, 5]) yt.push(k * 10 ** e);
      yt = yt.filter((v) => v >= y0 && v <= y1);
      if (yt.length > 8) yt = yt.filter((v) => Math.log10(v) % 1 === 0);
    } else {
      const st = niceStep(y1 - y0, Math.max(2, Math.round(ph / 50)));
      for (let v = Math.ceil(y0 / st) * st; v <= y1 + 1e-9; v += st) yt.push(+v.toPrecision(12));
    }
    let xt: { v: number; label: string }[] = [];
    if (kind === "band") {
      const every = Math.max(1, Math.ceil(cats.length / Math.max(1, Math.floor(pw / 64))));
      xt = cats.map((c, i) => ({ v: i, label: c })).filter((_, i) => i % every === 0);
    } else if (kind === "time") {
      const a = new Date(x0).getUTCFullYear();
      const b = new Date(x1).getUTCFullYear();
      const fit = Math.max(2, Math.floor(pw / 70));
      if (b - a >= 2) {
        const st = niceStep(b - a, fit);
        for (let yv = Math.ceil(a / st) * st; yv <= b; yv += st) xt.push({ v: Date.UTC(yv, 0, 1), label: String(yv) });
      } else {
        const months = (b - a) * 12 + new Date(x1).getUTCMonth() - new Date(x0).getUTCMonth();
        const st = Math.max(1, Math.ceil(months / fit));
        for (let k = 0; k <= months; k += st) {
          const d = new Date(Date.UTC(a, new Date(x0).getUTCMonth() + k, 1));
          xt.push({ v: d.getTime(), label: d.toISOString().slice(0, 7) });
        }
      }
      xt = xt.filter((t) => t.v >= x0 && t.v <= x1);
    } else {
      const st = niceStep(x1 - x0, Math.max(2, Math.floor(pw / 70)));
      for (let v = Math.ceil(x0 / st) * st; v <= x1 + 1e-9; v += st) xt.push({ v, label: fmt(+v.toPrecision(12), f.x?.format) });
    }
    const keys = [...new Set(f.layers.filter((l) => l.mark !== "rule").flatMap((l) => (l.data ?? []).map((r) => xnum(r[0]))))].filter(Number.isFinite).sort((p, q) => p - q);
    const byX = f.layers.map((l) => new Map((l.data ?? []).map((r) => [xnum(r[0]), r] as const)));
    return { kind, cats, xnum, sx, sy, y0, y1, yt, xt, keys, byX, log };
  }, [f, pw, ph, m.l, m.t]);
  const { kind, xnum, sx, sy, y0, yt, xt, keys, byX } = geo;
  const base = sy(geo.log ? y0 : Math.max(y0, Math.min(0, geo.y1)));
  const bars = f.layers.filter((l) => l.mark === "bar");
  const slot = kind === "band" ? pw / Math.max(1, geo.cats.length) : pw / Math.max(1, keys.length);
  const path = (pts: [number, number | null][]) => {
    let d = "";
    let pen = false;
    for (const [xv, yv] of pts) {
      if (yv === null || !Number.isFinite(yv) || (geo.log && yv <= 0)) {
        pen = false;
        continue;
      }
      d += `${pen ? "L" : "M"}${sx(xv).toFixed(1)},${sy(yv).toFixed(1)}`;
      pen = true;
    }
    return d;
  };
  const onMove = (e: React.MouseEvent<SVGSVGElement>) => {
    const r = e.currentTarget.getBoundingClientRect();
    const px = ((e.clientX - r.left) / r.width) * W;
    if (!keys.length) return;
    let best = keys[0];
    for (const k of keys) if (Math.abs(sx(k) - px) < Math.abs(sx(best) - px)) best = k;
    setHover(best);
  };
  const named = f.layers.filter((l) => l.name);
  return (
    <div ref={ref} className="cv-chart">
      {named.length > 1 && (
        <div className="cv-legend">
          {f.layers.map((l, k) =>
            l.name ? (
              <span key={k}>
                <i style={{ background: colorOf(l.color, k) }} />
                {l.name}
              </span>
            ) : null,
          )}
        </div>
      )}
      <svg viewBox={`0 0 ${W} ${H}`} width={W} height={H} role="img" aria-label={f.title ?? "chart"} onMouseMove={onMove} onMouseLeave={() => setHover(null)}>
        {yt.map((v) => (
          <g key={`y${v}`}>
            <line x1={m.l} x2={W - m.r} y1={sy(v)} y2={sy(v)} className="cv-gridline" />
            <text x={m.l - 6} y={sy(v)} className="cv-tick" textAnchor="end" dominantBaseline="middle">
              {fmt(v, f.y?.format)}
            </text>
          </g>
        ))}
        {xt.map((t) => (
          <text key={`x${t.v}`} x={sx(t.v)} y={H - m.b + 16} className="cv-tick" textAnchor="middle">
            {t.label}
          </text>
        ))}
        {f.x?.label && (
          <text x={m.l + pw / 2} y={H - 4} className="cv-axis" textAnchor="middle">
            {f.x.label}
          </text>
        )}
        {f.y?.label && (
          <text x={12} y={m.t + ph / 2} className="cv-axis" textAnchor="middle" transform={`rotate(-90 12 ${m.t + ph / 2})`}>
            {f.y.label}
          </text>
        )}
        {f.layers.map((l, k) => {
          const c = colorOf(l.color, k);
          const rows = (l.data ?? []).map((r) => [xnum(r[0]), r[1], r[2] ?? null] as [number, number | null, number | null]).filter((r) => Number.isFinite(r[0]));
          const dash = l.dash ? "5 4" : undefined;
          if (l.mark === "line") return <path key={k} d={path(rows.map((r) => [r[0], r[1]]))} fill="none" stroke={c} strokeWidth={1.8} strokeDasharray={dash} />;
          if (l.mark === "area" || l.mark === "band") {
            const top = rows.filter((r) => r[1] !== null && (l.mark === "area" || r[2] !== null));
            if (!top.length) return null;
            const upper = top.map((r) => `${sx(r[0]).toFixed(1)},${sy(r[1]!).toFixed(1)}`);
            const lower = l.mark === "band" ? [...top].reverse().map((r) => `${sx(r[0]).toFixed(1)},${sy(r[2]!).toFixed(1)}`) : [`${sx(top.at(-1)![0]).toFixed(1)},${base}`, `${sx(top[0][0]).toFixed(1)},${base}`];
            return <polygon key={k} points={[...upper, ...lower].join(" ")} fill={c} fillOpacity={l.mark === "band" ? 0.18 : 0.25} stroke={l.mark === "area" ? c : "none"} strokeWidth={1} />;
          }
          if (l.mark === "point")
            return (
              <g key={k} fill={c}>
                {rows.map((r, i) => (r[1] === null ? null : <circle key={i} cx={sx(r[0])} cy={sy(r[1])} r={3.2} />))}
              </g>
            );
          if (l.mark === "bar") {
            const j = bars.indexOf(l);
            const bw = Math.max(1, (slot * 0.8) / bars.length);
            return (
              <g key={k} fill={c}>
                {rows.map((r, i) => {
                  if (r[1] === null) return null;
                  const y = sy(r[1]);
                  return <rect key={i} x={sx(r[0]) - (slot * 0.8) / 2 + j * bw} y={Math.min(y, base)} width={bw} height={Math.max(1, Math.abs(base - y))} />;
                })}
              </g>
            );
          }
          // rule
          if (l.y !== undefined)
            return (
              <g key={k}>
                <line x1={m.l} x2={W - m.r} y1={sy(l.y)} y2={sy(l.y)} stroke={c} strokeDasharray="4 4" />
                {l.label && (
                  <text x={W - m.r - 4} y={sy(l.y) - 4} className="cv-tick" textAnchor="end" fill={c}>
                    {l.label}
                  </text>
                )}
              </g>
            );
          const xv = xnum(l.x!);
          return (
            <g key={k}>
              <line x1={sx(xv)} x2={sx(xv)} y1={m.t} y2={m.t + ph} stroke={c} strokeDasharray="4 4" />
              {l.label && (
                <text x={sx(xv) + 4} y={m.t + 12} className="cv-tick" fill={c}>
                  {l.label}
                </text>
              )}
            </g>
          );
        })}
        {hover !== null && <line x1={sx(hover)} x2={sx(hover)} y1={m.t} y2={m.t + ph} className="cv-cross" />}
      </svg>
      {hover !== null && (
        <div className="cv-tip" style={{ left: Math.min(sx(hover) + 12, W - 180) }}>
          <b>{kind === "time" ? new Date(hover).toISOString().slice(0, 10) : kind === "band" ? geo.cats[hover] : fmt(hover, f.x?.format)}</b>
          {f.layers.map((l, k) => {
            const r = byX[k].get(hover);
            if (!r || l.mark === "rule") return null;
            return (
              <div key={k}>
                <i style={{ background: colorOf(l.color, k) }} /> {l.name ?? l.mark} {fmt(r[1], f.y?.format)}
                {r[2] !== undefined && ` – ${fmt(r[2], f.y?.format)}`}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

function HeatmapView({ f, fixed }: { f: Heatmap; fixed?: number }) {
  const [ref, W] = useWidth(fixed);
  const lw = Math.min(140, 8 + 7 * Math.max(...f.y.map((s) => s.length)));
  const cw = (W - lw - 8) / f.x.length;
  const ch = Math.max(14, Math.min(34, cw));
  const H = ch * f.y.length + 26;
  const vals = f.values.flat().filter((v): v is number => v !== null && Number.isFinite(v));
  const [lo, hi] = [Math.min(...vals), Math.max(...vals)];
  const every = Math.max(1, Math.ceil(f.x.length / Math.max(1, Math.floor((W - lw) / 48))));
  return (
    <div ref={ref} className="cv-chart">
      <svg viewBox={`0 0 ${W} ${H}`} width={W} height={H} role="img" aria-label={f.title ?? "heatmap"}>
        {f.y.map((yl, i) => (
          <g key={i}>
            <text x={lw - 6} y={i * ch + ch / 2} className="cv-tick" textAnchor="end" dominantBaseline="middle">
              {yl}
            </text>
            {f.x.map((xl, j) => {
              const v = f.values[i][j];
              return (
                <rect key={j} x={lw + j * cw} y={i * ch} width={Math.max(1, cw - 1)} height={ch - 1} fill={v === null ? "var(--grid)" : ramp(hi > lo ? (v - lo) / (hi - lo) : 0.5)}>
                  <title>{`${yl} · ${xl}: ${fmt(v, f.format)}`}</title>
                </rect>
              );
            })}
          </g>
        ))}
        {f.x.map((xl, j) =>
          j % every === 0 ? (
            <text key={j} x={lw + j * cw + cw / 2} y={H - 8} className="cv-tick" textAnchor="middle">
              {xl}
            </text>
          ) : null,
        )}
      </svg>
      <p className="muted small">
        Scale {fmt(lo, f.format)} (dark) to {fmt(hi, f.format)} (light).
      </p>
    </div>
  );
}

function Spans({ v }: { v: Inline[] }) {
  return (
    <>
      {v.map((x, i) =>
        x.t === "b" ? (
          <b key={i}>{x.v}</b>
        ) : x.t === "i" ? (
          <i key={i}>{x.v}</i>
        ) : x.t === "code" ? (
          <code key={i}>{x.v}</code>
        ) : x.t === "a" ? (
          <a key={i} href={x.href} target="_blank" rel="noreferrer noopener">
            {x.v}
          </a>
        ) : (
          <span key={i}>{x.v}</span>
        ),
      )}
    </>
  );
}

function TextView({ text }: { text: string }) {
  return (
    <div className="cv-text">
      {markdown(text).map((b, i) =>
        b.t === "h" ? (
          b.level === 1 ? (
            <h2 key={i}>
              <Spans v={b.v} />
            </h2>
          ) : b.level === 2 ? (
            <h3 key={i}>
              <Spans v={b.v} />
            </h3>
          ) : (
            <h4 key={i}>
              <Spans v={b.v} />
            </h4>
          )
        ) : b.t === "p" ? (
          <p key={i}>
            <Spans v={b.v} />
          </p>
        ) : b.t === "ul" ? (
          <ul key={i}>
            {b.items.map((it, k) => (
              <li key={k}>
                <Spans v={it} />
              </li>
            ))}
          </ul>
        ) : (
          <ol key={i}>
            {b.items.map((it, k) => (
              <li key={k}>
                <Spans v={it} />
              </li>
            ))}
          </ol>
        ),
      )}
    </div>
  );
}

function Titled({ title, caption, children }: { title?: string; caption?: string; children: ReactNode }) {
  return (
    <>
      {title && <h3 className="cv-title">{title}</h3>}
      {children}
      {caption && <p className="muted small cv-caption">{caption}</p>}
    </>
  );
}

export function BlockView({ b, fixed }: { b: Block; fixed?: number }) {
  if (b.kind === "text") return <TextView text={b.text} />;
  if (b.kind === "metrics")
    return (
      <Titled title={b.title}>
        <div className="cv-metrics">
          {b.items.map((it, i) => (
            <div key={i} className="cv-metric">
              <span className="small muted">{it.label}</span>
              <b className={it.tone ?? ""}>{typeof it.value === "number" ? fmt(it.value, undefined) : it.value}</b>
              {it.note && <span className="small muted">{it.note}</span>}
            </div>
          ))}
        </div>
      </Titled>
    );
  if (b.kind === "table")
    return (
      <Titled title={b.title} caption={b.caption}>
        <div className="cv-table">
          <table>
            <thead>
              <tr>
                {b.columns.map((c, i) => (
                  <th key={i}>{c}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {b.rows.map((r, i) => (
                <tr key={i}>
                  {r.map((c, k) => (
                    <td key={k} className={typeof c === "number" ? "num" : ""}>
                      {c === null ? "" : typeof c === "number" ? fmt(c, undefined) : c}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </Titled>
    );
  const f = b.figure;
  return (
    <Titled title={f.title} caption={f.caption}>
      {f.type === "chart" ? <ChartView f={f} fixed={fixed} /> : f.type === "heatmap" ? <HeatmapView f={f} fixed={fixed} /> : <img className="cv-image" src={f.src} alt={f.alt} />}
    </Titled>
  );
}

export function BoardView({ board, edit, fixed }: { board: Board; edit?: boolean; fixed?: number }) {
  const [editing, setEditing] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const width = (w: Block["width"]) => (fixed ? (w === "full" || !w ? fixed : w === "half" ? fixed / 2 - 12 : fixed / 3 - 14) : undefined);
  return (
    <article className="cv-board">
      <h1 className="cv-board-title">{board.title}</h1>
      <div className="cv-grid">
        {board.blocks.map((b, i) => (
          <section key={b.id} className={`cv-block cv-${b.width ?? "full"} cv-k-${b.kind}`} aria-label={`Block ${b.id}`}>
            {edit && (
              <div className="cv-tools" role="toolbar" aria-label={`Edit block ${b.id}`}>
                <span className="muted small">{b.id}</span>
                <button className="link" aria-label={`Move ${b.id} up`} disabled={i === 0} onClick={() => moveBlock(b.id, -1)}>
                  ↑
                </button>
                <button className="link" aria-label={`Move ${b.id} down`} disabled={i === board.blocks.length - 1} onClick={() => moveBlock(b.id, 1)}>
                  ↓
                </button>
                <button className="link" aria-label={`Width of ${b.id}`} onClick={() => call("canvas_update", { id: b.id, block: { width: b.width === "half" ? "third" : b.width === "third" ? "full" : "half" } })}>
                  {b.width ?? "full"}
                </button>
                {b.kind === "text" && (
                  <button
                    className="link"
                    aria-label={`Edit ${b.id}`}
                    onClick={() => {
                      setEditing(b.id);
                      setDraft(b.text);
                    }}
                  >
                    edit
                  </button>
                )}
                <button className="link" aria-label={`Remove ${b.id}`} onClick={() => call("canvas_remove", { id: b.id })}>
                  remove
                </button>
              </div>
            )}
            {editing === b.id && b.kind === "text" ? (
              <div className="cv-edit">
                <textarea aria-label={`Text of ${b.id}`} value={draft} rows={Math.min(20, draft.split("\n").length + 2)} onChange={(e) => setDraft(e.target.value)} />
                <div className="row tight">
                  <button
                    className="primary"
                    onClick={async () => {
                      if (await call("canvas_update", { id: b.id, block: { text: draft } })) setEditing(null);
                    }}
                  >
                    Save
                  </button>
                  <button onClick={() => setEditing(null)}>Cancel</button>
                </div>
              </div>
            ) : (
              <BlockView b={b} fixed={width(b.width)} />
            )}
          </section>
        ))}
      </div>
    </article>
  );
}

/** A board as one self-contained HTML file (figures drawn as SVG, no scripts). */
export function boardHtml(b: Board): string {
  const body = renderToStaticMarkup(<BoardView board={b} fixed={880} />);
  const vars = [...document.styleSheets]
    .flatMap((s) => {
      try {
        return [...s.cssRules];
      } catch {
        return [];
      }
    })
    .map((r) => r.cssText)
    .filter((t) => t.startsWith(":root") || t.includes(".cv-"))
    .join("\n");
  const esc = (s: string) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!);
  return `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>${esc(b.title)}</title><style>${vars}
body{margin:0;background:var(--bg);color:var(--ink);font:15px/1.55 "IBM Plex Sans",system-ui,sans-serif}.cv-board{max-width:920px;margin:0 auto;padding:24px 16px}.muted{color:var(--muted)}.small{font-size:13px}a{color:var(--focus)}
</style></head><body>${body}<p class="muted small" style="max-width:920px;margin:0 auto;padding:0 16px 24px">Made with Quantifynance. A model of the inputs shown, not investment or tax advice.</p></body></html>`;
}

const download = (name: string, text: string, type: string) => {
  const a = document.createElement("a");
  a.href = URL.createObjectURL(new Blob([text], { type }));
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
};
const fileName = (s: string) => s.replace(/[^A-Za-z0-9_-]+/g, "-").replace(/^-|-$/g, "") || "board";

export function CanvasSide() {
  const s = useStore(canvasStore);
  const series = useStore(store, (x) => x.series);
  const [newName, setNewName] = useState("");
  const [rename, setRename] = useState("");
  const [source, setSource] = useState<string>(Object.keys(FIGURE_SOURCES)[0]);
  const b = s.boards[s.current];
  return (
    <div className="stack">
      <h2>Canvas</h2>
      <p className="muted small">
        A board of figures, tables and notes. Your agent fills it with the canvas tools (contract: <a href={`${import.meta.env.BASE_URL}canvas.md`} target="_blank" rel="noreferrer">canvas.md</a>); you can add, edit, reorder and
        export too. Boards stay in this browser.
      </p>
      <div className="field">
        <label htmlFor="cv-board">Board</label>
        <select id="cv-board" value={s.current} onChange={(e) => call("canvas_boards", { action: "open", name: e.target.value })}>
          {Object.keys(s.boards).map((n) => (
            <option key={n}>{n}</option>
          ))}
        </select>
      </div>
      <div className="row tight">
        <input aria-label="New board name" placeholder="New board" value={newName} onChange={(e) => setNewName(e.target.value)} />
        <button disabled={!newName.trim()} onClick={async () => (await call("canvas_boards", { action: "new", name: newName.trim() })) && setNewName("")}>
          New
        </button>
      </div>
      <div className="row tight">
        <input aria-label="Rename board" placeholder={s.current} value={rename} onChange={(e) => setRename(e.target.value)} />
        <button disabled={!rename.trim()} onClick={async () => (await call("canvas_boards", { action: "rename", name: s.current, to: rename.trim() })) && setRename("")}>
          Rename
        </button>
        <button onClick={() => confirm(`Delete the board "${s.current}"?`) && call("canvas_boards", { action: "delete", name: s.current })}>Delete</button>
      </div>
      <h3>Add</h3>
      <div className="row tight">
        <button onClick={() => call("canvas_add", { block: { kind: "text", text: "## Note\nWrite here." } })}>Text</button>
      </div>
      <div className="row tight">
        <select aria-label="Figure from the app" value={source} onChange={(e) => setSource(e.target.value)}>
          {Object.entries(FIGURE_SOURCES).map(([k, v]) => (
            <option key={k} value={k}>
              {v}
            </option>
          ))}
        </select>
        <button disabled={!series} onClick={() => call("canvas_figure", { source })}>
          Add figure
        </button>
      </div>
      <h3>File</h3>
      <div className="row tight">
        <button onClick={() => download(`${fileName(b.title)}.json`, JSON.stringify(b, null, 1), "application/json")}>Export JSON</button>
        <button onClick={() => download(`${fileName(b.title)}.html`, boardHtml(b), "text/html")}>Export HTML</button>
      </div>
      <label className="small">
        Import a board (JSON){" "}
        <input
          type="file"
          accept=".json,application/json"
          aria-label="Import a board"
          onChange={async (e) => {
            const file = e.target.files?.[0];
            if (file) await call("canvas_import", { json: await file.text() });
            e.target.value = "";
          }}
        />
      </label>
    </div>
  );
}

export function CanvasStage() {
  const s = useStore(canvasStore);
  const b = s.boards[s.current];
  if (!b.blocks.length)
    return (
      <div className="cv-empty">
        <h1>{b.title}</h1>
        <p className="muted">
          Empty. Connect your agent (Agent) and ask it to test something and lay out what it found here, or add a text or one of the app's figures from the panel.
        </p>
        <p className="muted small">
          Agents: call <code>canvas_help</code> for the contract (blocks, figure specs, layout), then <code>canvas_add</code> or <code>canvas_set</code>.
        </p>
      </div>
    );
  return <BoardView board={b} edit />;
}
