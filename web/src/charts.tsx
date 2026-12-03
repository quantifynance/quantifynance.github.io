import { useEffect, useRef, useState, type ReactNode } from "react";
import uPlot from "uplot";

const css = (name: string) => getComputedStyle(document.documentElement).getPropertyValue(name).trim();

// Log-scale minor ticks come as null: leave them unlabelled.
const money = (n: number | null) => (n === null ? "" : n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1e3 ? `${Math.round(n / 1e3)}k` : `${Math.round(n)}`);

export type Line = { label: string; color: string; values: (number | null)[]; width?: number; dash?: boolean; fill?: string };
/** Shade between two lines (indexes into `lines`). */
export type Band = { upper: number; lower: number; fill: string };
/** A dashed vertical line with a label at a date. */
export type Marker = { date: string; label: string };

const NO_MARKERS: Marker[] = [];
const unix = (d: string) => Date.parse(`${d}T00:00:00Z`) / 1000;

/** The uPlot tooltip: the snapped date and each series' value, inside the plot, flipped near the edges. */
function showTip(u: uPlot, el: { current: HTMLDivElement | null }, lines: Line[], dates: string[], fmt: (v: number | null) => string) {
  const box = el.current;
  const i = u.cursor.idx;
  if (!box) return;
  if (i === null || i === undefined || u.cursor.left === undefined || u.cursor.left < 0) {
    box.hidden = true;
    return;
  }
  box.replaceChildren();
  const head = document.createElement("div");
  head.className = "tip-head";
  head.textContent = dates[i] ?? "";
  box.append(head);
  lines.forEach((l, k) => {
    const row = document.createElement("div");
    const dot = document.createElement("i");
    dot.style.background = css(l.color) || l.color;
    row.append(dot, document.createTextNode(` ${l.label} `));
    const b = document.createElement("b");
    b.textContent = fmt((u.data[k + 1]?.[i] as number | null | undefined) ?? null);
    row.append(b);
    box.append(row);
  });
  box.hidden = false;
  const left = u.cursor.left + u.over.offsetLeft;
  const right = left + 14 + box.offsetWidth > u.over.offsetLeft + u.over.clientWidth;
  box.style.left = `${right ? left - 14 - box.offsetWidth : left + 14}px`;
  // inside the chart: below its top edge, never past its bottom
  box.style.top = `${Math.max(0, Math.min(u.over.offsetTop + 6, (box.parentElement?.clientHeight ?? 0) - box.offsetHeight))}px`;
}

function drawMarkers(u: uPlot, markers: Marker[]) {
  const { ctx, bbox } = u;
  const color = css("--agent");
  const pr = devicePixelRatio || 1;
  ctx.save();
  ctx.font = `${12 * pr}px "IBM Plex Sans", system-ui, sans-serif`;
  ctx.textBaseline = "top";
  ctx.textAlign = "left";
  markers.forEach((m, i) => {
    const x = Math.round(u.valToPos(unix(m.date), "x", true));
    ctx.strokeStyle = color;
    ctx.lineWidth = pr;
    ctx.setLineDash([3 * pr, 3 * pr]);
    ctx.beginPath();
    ctx.moveTo(x, bbox.top);
    ctx.lineTo(x, bbox.top + bbox.height);
    ctx.stroke();
    const w = ctx.measureText(m.label).width + 12 * pr;
    const left = Math.min(Math.max(x - w / 2, bbox.left), bbox.left + bbox.width - w);
    const top = bbox.top + (4 + 24 * (i % 3)) * pr;
    ctx.setLineDash([]);
    ctx.fillStyle = css("--agent-soft");
    ctx.fillRect(left, top, w, 20 * pr);
    ctx.strokeRect(left, top, w, 20 * pr);
    ctx.fillStyle = css("--agent-ink");
    ctx.fillText(m.label, left + 6 * pr, top + 4 * pr);
  });
  ctx.restore();
}

const NO_SPANS: { start: string; end: string }[] = [];
const NO_TICKS: string[] = [];

function drawSpans(u: uPlot, spans: { start: string; end: string }[], ticks: string[]) {
  const { ctx, bbox } = u;
  const pr = devicePixelRatio || 1;
  ctx.save();
  ctx.fillStyle = css("--shade");
  for (const sp of spans) {
    const x0 = u.valToPos(unix(sp.start), "x", true);
    const x1 = u.valToPos(unix(sp.end), "x", true);
    ctx.fillRect(x0, bbox.top, Math.max(pr, x1 - x0), bbox.height);
  }
  ctx.strokeStyle = css("--bad");
  ctx.lineWidth = 1.5 * pr;
  for (const d of ticks) {
    const x = Math.round(u.valToPos(unix(d), "x", true));
    ctx.beginPath();
    ctx.moveTo(x, bbox.top + bbox.height);
    ctx.lineTo(x, bbox.top + bbox.height - 8 * pr);
    ctx.stroke();
  }
  ctx.restore();
}

/** Lines over dates, or over `years` since a start (log scale unless `log` is false); resizes with its box. */
/** A linear axis around the data; a flat line gets room too (a zero span breaks uPlot's splits). */
const linearRange = (lo: number, hi: number): [number, number] => {
  const pad = (hi - lo) * 0.05 || Math.abs(hi) * 0.05 || 1;
  return [lo - pad, hi + pad];
};

export function LineChart({
  dates,
  lines,
  height = 320,
  label,
  format = money,
  log = true,
  bands = [],
  markers = NO_MARKERS,
  spans = NO_SPANS,
  ticks = NO_TICKS,
  years,
  tip,
  sync,
  decades = 4,
}: {
  /** How many decades below the top a log axis may reach. */
  decades?: number;
  /** A crosshair that snaps to the nearest date, a dot per series and a tooltip with every series' value there. */
  tip?: (v: number | null) => string;
  /** Charts with the same key share the cursor. */
  sync?: string;
  dates: string[];
  years?: number[];
  lines: Line[];
  height?: number;
  label: string;
  format?: (n: number | null) => string;
  log?: boolean;
  bands?: Band[];
  markers?: Marker[];
  /** Shaded date ranges (e.g. the periods below the line). */
  spans?: { start: string; end: string }[];
  /** Short marks at the bottom edge at these dates (e.g. exits). */
  ticks?: string[];
}) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = ref.current;
    if (!el || !(years ?? dates).length) return;
    const x = years ?? dates.map(unix);
    const axis = { stroke: css("--muted"), grid: { stroke: css("--grid") }, ticks: { stroke: css("--grid") } };
    const plot = new uPlot(
      {
        width: el.clientWidth || 600,
        height,
        legend: { show: false },
        cursor: tip ? { points: { show: true, size: 7 }, drag: { x: false, y: false, setScale: false }, ...(sync ? { sync: { key: sync } } : {}) } : { points: { show: false } },
        // uPlot widens a log axis to whole decades; keep it close to the data,
        // and at most four decades deep (a run-out depot's dust would need
        // hundreds of splits).
        scales: { ...(years ? { x: { time: false } } : {}), y: log ? { distr: 3, range: (_u, lo, hi) => [Math.max(lo, hi * 10 ** -decades) / 1.1, hi * 1.1] } : { range: (_u, lo, hi) => linearRange(lo, hi) } },
        axes: [years ? { ...axis, values: (_u, v) => v.map((y) => `${y} y`) } : axis, { ...axis, size: 64, values: (_u, v) => v.map(format) }],
        series: [
          {},
          ...lines.map((l) => ({
            label: l.label,
            stroke: css(l.color) || l.color,
            width: l.width ?? 1.6,
            dash: l.dash ? [5, 4] : undefined,
            fill: l.fill,
          })),
        ],
        bands: bands.map((b) => ({ series: [b.upper + 1, b.lower + 1] as [number, number], fill: b.fill })),
        hooks: {
          ...(markers.length || spans.length || ticks.length ? { draw: [(u: uPlot) => drawSpans(u, spans, ticks), (u: uPlot) => drawMarkers(u, markers)] } : {}),
          ...(tip ? { setCursor: [(u: uPlot) => showTip(u, tipEl, lines, dates, tip)] } : {}),
        },
      },
      // A log axis cannot show 0 (a depot that ran out): a gap instead.
      [x, ...lines.map((l) => (log ? l.values.map((v) => (v !== null && v > 0 ? v : null)) : l.values))],
      el,
    );
    // touch: a tap or drag moves the cursor (uPlot itself follows the mouse only)
    const touch = (e: PointerEvent) => {
      if (e.pointerType === "mouse") return;
      const r = plot.over.getBoundingClientRect();
      plot.setCursor({ left: e.clientX - r.left, top: e.clientY - r.top });
    };
    if (tip) {
      plot.over.addEventListener("pointerdown", touch);
      plot.over.addEventListener("pointermove", touch);
      plot.over.style.touchAction = "pan-y";
    }
    const ro = new ResizeObserver(() => plot.setSize({ width: el.clientWidth, height }));
    ro.observe(el);
    return () => {
      ro.disconnect();
      plot.destroy();
    };
  }, [dates, years, lines, height, format, log, bands, markers, spans, ticks, tip, sync, decades]);
  const tipEl = useRef<HTMLDivElement>(null);
  const described = markers.length ? `${label}. Agent markers: ${markers.map((m) => `${m.date} ${m.label}`).join("; ")}` : label;
  return (
    <div className="chartwrap">
      <div ref={ref} className="chart" role="img" aria-label={described} />
      {tip && <div ref={tipEl} className="tip" hidden />}
    </div>
  );
}

export type Point = { x: number; y: number; r: number; title: string; color?: string; shape?: Shape; ringColor?: string; faded?: boolean };
export type Shape = "circle" | "square" | "diamond" | "triangle" | "down" | "plus";

/** A mark of `shape` centred at (x, y) with radius r. */
export function Mark({ shape = "circle", x, y, r, ...rest }: { shape?: Shape; x: number; y: number; r: number } & React.SVGProps<SVGPathElement & SVGCircleElement>) {
  if (shape === "circle") return <circle cx={x} cy={y} r={r} {...rest} />;
  const d = {
    square: `M${x - r},${y - r}h${2 * r}v${2 * r}h${-2 * r}z`,
    diamond: `M${x},${y - r * 1.3}l${r * 1.3},${r * 1.3}l${-r * 1.3},${r * 1.3}l${-r * 1.3},${-r * 1.3}z`,
    triangle: `M${x},${y - r * 1.3}l${r * 1.2},${r * 2.1}h${-r * 2.4}z`,
    down: `M${x},${y + r * 1.3}l${r * 1.2},${-r * 2.1}h${-r * 2.4}z`,
    plus: `M${x - r * 0.4},${y - r * 1.3}h${r * 0.8}v${r * 0.9}h${r * 0.9}v${r * 0.8}h${-r * 0.9}v${r * 0.9}h${-r * 0.8}v${-r * 0.9}h${-r * 0.9}v${-r * 0.8}h${r * 0.9}z`,
  }[shape];
  return <path d={d} {...rest} />;
}

/**
 * Clickable scatter (default: the Pareto front, x max drawdown, y objective); `line` joins points
 * by index. With `tip`: the pointer snaps to the nearest point within ~24 px (ringed, with the
 * tooltip; a click picks it), a dragged rectangle zooms in and a double click zooms out.
 */
export function Scatter({
  points,
  active,
  onPick,
  xLabel,
  yLabel,
  yFormat,
  label = "Pareto front",
  line,
  width = 460,
  height = 260,
  xFormat,
  ring = [],
  tags = [],
  tip,
}: {
  points: Point[];
  active: number | null;
  onPick: (i: number) => void;
  xLabel: string;
  yLabel: string;
  yFormat?: (v: number) => string;
  label?: string;
  line?: number[];
  width?: number;
  height?: number;
  xFormat?: (v: number) => string;
  /** Points to ring (e.g. the rule). */
  ring?: number[];
  /** Points to label in the chart. */
  tags?: { i: number; text: string }[];
  tip?: (i: number) => ReactNode;
}) {
  const W = width;
  const H = height;
  const [hot, setHot] = useState<{ i: number; k: number; w: number; h: number } | null>(null);
  const [zoom, setZoom] = useState<{ x0: number; x1: number; y0: number; y1: number } | null>(null);
  const [drag, setDrag] = useState<{ x: number; y: number; x2: number; y2: number; moved: boolean } | null>(null);
  const m = { l: 60, r: 16, t: 12, b: 40 };
  if (!points.length) return null;
  const span = (v: number[]) => {
    const lo = Math.min(...v);
    const hi = Math.max(...v);
    const pad = (hi - lo) * 0.04;
    return hi > lo ? [lo - pad, hi + pad] : [lo - 0.01, hi + 0.01];
  };
  const [x0, x1] = zoom ? [zoom.x0, zoom.x1] : span(points.map((p) => p.x));
  const [y0, y1] = zoom ? [zoom.y0, zoom.y1] : span(points.map((p) => p.y));
  const sx = (v: number) => m.l + ((v - x0) / (x1 - x0)) * (W - m.l - m.r);
  const sy = (v: number) => H - m.b - ((v - y0) / (y1 - y0)) * (H - m.t - m.b);
  const ix = (px: number) => x0 + ((px - m.l) / (W - m.l - m.r)) * (x1 - x0);
  const iy = (py: number) => y0 + ((H - m.b - py) / (H - m.t - m.b)) * (y1 - y0);
  const inside = (p: Point) => p.x >= x0 && p.x <= x1 && p.y >= y0 && p.y <= y1;
  const pct = (v: number) => `${(v * 100).toFixed(1)}%`;
  const fx = xFormat ?? pct;
  const fy = yFormat ?? pct;
  const snap = (p: ReturnType<typeof svgPoint>) => {
    let best = -1;
    let d = 24 / p.k;
    points.forEach((q, i) => {
      if (!inside(q)) return;
      const dq = Math.hypot(sx(q.x) - p.x, sy(q.y) - p.y);
      if (dq < d) [best, d] = [i, dq];
    });
    setHot(best < 0 ? null : { i: best, k: p.k, w: p.w, h: p.h });
  };
  const down = (e: React.PointerEvent<SVGSVGElement>) => {
    const p = svgPoint(e, W, H);
    if (e.pointerType === "mouse") e.preventDefault();
    if (e.pointerType === "mouse") setDrag({ x: p.x, y: p.y, x2: p.x, y2: p.y, moved: false });
    snap(p);
  };
  const move = (e: React.PointerEvent<SVGSVGElement>) => {
    const p = svgPoint(e, W, H);
    if (drag) {
      const moved = drag.moved || Math.hypot(p.x - drag.x, p.y - drag.y) > 6;
      setDrag({ ...drag, x2: p.x, y2: p.y, moved });
      if (moved) return setHot(null);
    }
    snap(p);
  };
  const up = () => {
    if (drag?.moved) {
      const [a, b] = [Math.min(drag.x, drag.x2), Math.max(drag.x, drag.x2)];
      const [c, d] = [Math.min(drag.y, drag.y2), Math.max(drag.y, drag.y2)];
      if (b - a > 8 && d - c > 8) setZoom({ x0: ix(a), x1: ix(b), y0: iy(d), y1: iy(c) });
    } else if (hot) onPick(hot.i);
    setDrag(null);
  };
  const key = (e: React.KeyboardEvent<SVGSVGElement>) => {
    if (!tip || !["ArrowLeft", "ArrowRight", "Enter"].includes(e.key)) return;
    e.preventDefault();
    if (e.key === "Enter") return hot && onPick(hot.i);
    // left/right walk the visible points in x order
    const order = points.map((_, i) => i).filter((i) => inside(points[i])).sort((a, b) => points[a].x - points[b].x);
    const at = hot ? order.indexOf(hot.i) : -1;
    const next = order[Math.max(0, Math.min(order.length - 1, at + (e.key === "ArrowLeft" ? -1 : 1)))];
    const r = e.currentTarget.getBoundingClientRect();
    if (next !== undefined) setHot({ i: next, k: r.width / W, w: r.width, h: r.height });
  };
  const ticks = (lo: number, hi: number) => [0, 0.25, 0.5, 0.75, 1].map((t) => lo + t * (hi - lo));
  const svg = (
    <svg
      className="scatter"
      viewBox={`0 0 ${W} ${H}`}
      width="100%"
      style={{ maxWidth: W, ...(tip ? { touchAction: "pan-y" } : {}) }}
      role="group"
      aria-label={label}
      {...(tip
        ? { tabIndex: 0, onPointerMove: move, onPointerDown: down, onPointerUp: up, onPointerLeave: () => (setHot(null), setDrag(null)), onKeyDown: key, onDoubleClick: () => setZoom(null), onBlur: () => setHot(null) }
        : {})}
    >
      <defs>
        <clipPath id="scatter-plot">
          <rect x={m.l} y={m.t} width={W - m.l - m.r} height={H - m.t - m.b} />
        </clipPath>
      </defs>
      <line className="axis" x1={m.l} y1={H - m.b} x2={W - m.r} y2={H - m.b} />
      <line className="axis" x1={m.l} y1={m.t} x2={m.l} y2={H - m.b} />
      {tip ? (
        <>
          {ticks(x0, x1).map((v, i) => (
            <text key={`x${i}`} x={sx(v)} y={H - 24} textAnchor={i === 0 ? "start" : i === 4 ? "end" : "middle"}>
              {fx(v)}
            </text>
          ))}
          {ticks(y0, y1).map((v, i) => (
            <text key={`y${i}`} x={m.l - 6} y={sy(v) + 4} textAnchor="end">
              {fy(v)}
            </text>
          ))}
        </>
      ) : (
        <>
          <text x={m.l} y={H - 8}>
            {fx(x0)}
          </text>
          <text x={W - m.r} y={H - 8} textAnchor="end">
            {fx(x1)}
          </text>
          <text x={m.l - 6} y={H - m.b} textAnchor="end">
            {fy(y0)}
          </text>
          <text x={m.l - 6} y={m.t + 10} textAnchor="end">
            {fy(y1)}
          </text>
        </>
      )}
      <text x={(W + m.l) / 2} y={H - 6} textAnchor="middle">
        {xLabel}
      </text>
      <text x={12} y={(H - m.b + m.t) / 2} transform={`rotate(-90 12 ${(H - m.b + m.t) / 2})`} textAnchor="middle">
        {yLabel}
      </text>
      {line && line.length > 1 && <polyline className="front" points={line.map((i) => `${sx(points[i].x)},${sy(points[i].y)}`).join(" ")} />}
      <g clipPath={tip ? "url(#scatter-plot)" : undefined}>
        {points.map((p, i) => {
          if (tip ? !inside(p) : points.slice(0, i).some((q) => Math.hypot(sx(q.x) - sx(p.x), sy(q.y) - sy(p.y)) < p.r)) return null;
          // without a tooltip a circle over an earlier one's centre would take its clicks; the earlier (better) one stays
          return (
            <Mark
              key={i}
              shape={p.shape}
              className={i === active ? "active" : ""}
              x={sx(p.x)}
              y={sy(p.y)}
              r={p.r}
              style={p.color ? { fill: p.color, stroke: p.color, opacity: p.faded ? 0.18 : undefined } : undefined}
              tabIndex={tip ? undefined : 0}
              role={tip ? undefined : "button"}
              aria-label={tip ? undefined : p.title}
              onClick={tip ? undefined : () => onPick(i)}
              onKeyDown={tip ? undefined : (e: React.KeyboardEvent) => (e.key === "Enter" || e.key === " ") && onPick(i)}
            >
              {!tip && <title>{p.title}</title>}
            </Mark>
          );
        })}
        {points.map((p, i) => p.ringColor && inside(p) && <circle key={`c${i}`} className="ring" cx={sx(p.x)} cy={sy(p.y)} r={p.r + 4} style={{ stroke: css(p.ringColor) || p.ringColor }} pointerEvents="none" />)}
        {ring.map((i) => points[i] && inside(points[i]) && <circle key={`r${i}`} className="ring" cx={sx(points[i].x)} cy={sy(points[i].y)} r={points[i].r + 4} pointerEvents="none" />)}
        {tags.map((t) => {
          const p = points[t.i];
          if (!p || !inside(p)) return null;
          const x = sx(p.x);
          return (
            <text key={`t${t.i}`} className="tag" x={x} y={sy(p.y) - p.r - 8} textAnchor={x > W - 80 ? "end" : x < m.l + 80 ? "start" : "middle"}>
              {t.text}
            </text>
          );
        })}
        {hot && points[hot.i] && <circle className="ring hot" cx={sx(points[hot.i].x)} cy={sy(points[hot.i].y)} r={points[hot.i].r + 5} pointerEvents="none" />}
      </g>
      {drag?.moved && <rect className="zoombox" x={Math.min(drag.x, drag.x2)} y={Math.min(drag.y, drag.y2)} width={Math.abs(drag.x2 - drag.x)} height={Math.abs(drag.y2 - drag.y)} />}
    </svg>
  );
  if (!tip) return svg;
  return (
    <div className="tipwrap">
      {svg}
      {zoom && (
        <button className="zoomreset small" onClick={() => setZoom(null)}>
          Zoom out
        </button>
      )}
      {hot && points[hot.i] && (
        <Tip x={sx(points[hot.i].x) * hot.k} y={sy(points[hot.i].y) * hot.k} width={hot.w} height={hot.h}>
          {tip(hot.i)}
        </Tip>
      )}
    </div>
  );
}

/** A colour from low (dark) to high (bright) on the "good" hue, for t in [0, 1]. */
export const ramp = (t: number) => `hsl(165 60% ${14 + 52 * Math.max(0, Math.min(1, t))}%)`;

/**
 * A grid of cells (rows bottom to top) over two axes in [0, 1], coloured by
 * value; or `dots` at their own places. `outline` is a box in the same
 * units (a region's intervals).
 */
export function Heatmap({
  cells,
  dots,
  outline,
  xLabel,
  yLabel,
  label,
  format,
  xTicks,
  yTicks,
  ring,
  titles,
  width = 460,
  height = 300,
}: {
  cells?: (number | null)[][];
  dots?: { x: number; y: number; v: number | null }[];
  outline?: { x0: number; x1: number; y0: number; y1: number };
  xLabel: string;
  yLabel: string;
  label: string;
  format: (v: number | null) => string;
  /** Labels of the columns and rows of `cells` (a few are shown when there are many). */
  xTicks?: string[];
  yTicks?: string[];
  /** A cell to ring: [column, row]. */
  ring?: [number, number] | null;
  titles?: string[][];
  width?: number;
  height?: number;
}) {
  const W = width;
  const H = height;
  const m = { l: yTicks ? 52 : 40, r: 12, t: 10, b: xTicks ? 52 : 40 };
  const w = W - m.l - m.r;
  const h = H - m.t - m.b;
  const values = [...(cells?.flat() ?? []), ...(dots ?? []).map((d) => d.v)].filter((v): v is number => v !== null);
  const lo = Math.min(...values);
  const hi = Math.max(...values);
  const t = (v: number) => (hi > lo ? (v - lo) / (hi - lo) : 1);
  const n = cells?.length ?? 0;
  const nx = cells?.[0]?.length ?? 0;
  const every = (k: number) => Math.max(1, Math.ceil(k / 6));
  return (
    <svg className="heatmap" viewBox={`0 0 ${W} ${H}`} width="100%" style={{ maxWidth: W }} role="img" aria-label={`${label}: from ${format(values.length ? lo : null)} to ${format(values.length ? hi : null)}`}>
      <rect className="field" x={m.l} y={m.t} width={w} height={h} />
      {cells?.map((row, y) =>
        row.map((v, x) =>
          v === null ? null : (
            <rect key={`${x}-${y}`} x={m.l + (x / nx) * w} y={m.t + h - ((y + 1) / n) * h} width={w / nx + 0.5} height={h / n + 0.5} fill={ramp(t(v))}>
              <title>{titles?.[y]?.[x] ?? format(v)}</title>
            </rect>
          ),
        ),
      )}
      {ring && nx > 0 && <rect className="ring" x={m.l + (ring[0] / nx) * w + 1} y={m.t + h - ((ring[1] + 1) / n) * h + 1} width={w / nx - 2} height={h / n - 2} />}
      {xTicks?.map((tk, x) => (x % every(nx) ? null : <text key={`x${x}`} x={m.l + ((x + 0.5) / nx) * w} y={m.t + h + 16} textAnchor="middle">{tk}</text>))}
      {yTicks?.map((tk, y) => (y % every(n) ? null : <text key={`y${y}`} x={m.l - 6} y={m.t + h - ((y + 0.5) / n) * h + 4} textAnchor="end">{tk}</text>))}
      {dots?.map((d, i) => (d.v === null ? null : <circle key={i} cx={m.l + d.x * w} cy={m.t + h - d.y * h} r={2.5} fill={ramp(t(d.v))} />))}
      {outline && (
        <rect className="outline" x={m.l + outline.x0 * w} y={m.t + h - outline.y1 * h} width={Math.max(2, (outline.x1 - outline.x0) * w)} height={Math.max(2, (outline.y1 - outline.y0) * h)} />
      )}
      <text x={(W + m.l) / 2} y={H - 8} textAnchor="middle">
        {xLabel}
      </text>
      <text x={12} y={m.t + h / 2} transform={`rotate(-90 12 ${m.t + h / 2})`} textAnchor="middle">
        {yLabel}
      </text>
    </svg>
  );
}

/** Lines over a numeric x with gaps at null, and a shaded x band. */
export function XYLines({
  x,
  lines,
  band,
  xLabel,
  label,
  format,
  xFormat,
  yBand,
  ring,
  width = 460,
  height = 260,
}: {
  x: number[];
  lines: { label: string; color: string; values: (number | null)[] }[];
  band?: [number, number];
  xLabel: string;
  label: string;
  format: (v: number) => string;
  xFormat: (v: number) => string;
  /** A shaded y range (e.g. the noise around the rule's own value). */
  yBand?: [number, number];
  /** A point to ring (the rule's own setting). */
  ring?: { x: number; y: number } | null;
  width?: number;
  height?: number;
}) {
  const W = width;
  const H = height;
  const m = { l: 56, r: 12, t: 10, b: 40 };
  const ys = [...lines.flatMap((l) => l.values), ...(yBand ?? [])].filter((v): v is number => v !== null);
  if (!x.length || !ys.length) return null;
  const [x0, x1] = [x[0], x[x.length - 1]];
  const [y0, y1] = [Math.min(...ys), Math.max(...ys)];
  const sx = (v: number) => m.l + (x1 > x0 ? (v - x0) / (x1 - x0) : 0.5) * (W - m.l - m.r);
  const sy = (v: number) => H - m.b - (y1 > y0 ? (v - y0) / (y1 - y0) : 0.5) * (H - m.t - m.b);
  const path = (vals: (number | null)[]) =>
    vals.map((v, i) => (v === null ? "" : `${i && vals[i - 1] !== null ? "L" : "M"}${sx(x[i])},${sy(v)}`)).join(" ");
  return (
    <figure className="xylines">
      <svg viewBox={`0 0 ${W} ${H}`} width="100%" style={{ maxWidth: W }} role="img" aria-label={label}>
        {band && <rect className="band" x={sx(band[0])} y={m.t} width={Math.max(2, sx(band[1]) - sx(band[0]))} height={H - m.t - m.b} />}
        {yBand && <rect className="band" x={m.l} y={sy(yBand[1])} width={W - m.l - m.r} height={Math.max(2, sy(yBand[0]) - sy(yBand[1]))} />}
        <line className="axis" x1={m.l} y1={H - m.b} x2={W - m.r} y2={H - m.b} />
        <line className="axis" x1={m.l} y1={m.t} x2={m.l} y2={H - m.b} />
        {lines.map((l) => (
          <path key={l.label} d={path(l.values)} stroke={css(l.color) || l.color} fill="none" strokeWidth={1.6} />
        ))}
        {lines.length === 1 &&
          lines[0].values.map((v, i) =>
            v === null ? null : (
              <circle key={i} cx={sx(x[i])} cy={sy(v)} r={2.5} fill={css(lines[0].color) || lines[0].color}>
                <title>{`${xFormat(x[i])}: ${format(v)}`}</title>
              </circle>
            ),
          )}
        {ring && <circle className="ring" cx={sx(ring.x)} cy={sy(ring.y)} r={6} />}
        <text x={m.l} y={H - 22}>{xFormat(x0)}</text>
        <text x={W - m.r} y={H - 22} textAnchor="end">
          {xFormat(x1)}
        </text>
        <text x={(W + m.l) / 2} y={H - 6} textAnchor="middle">
          {xLabel}
        </text>
        <text x={m.l - 6} y={H - m.b} textAnchor="end">
          {format(y0)}
        </text>
        <text x={m.l - 6} y={m.t + 10} textAnchor="end">
          {format(y1)}
        </text>
      </svg>
      <figcaption className="legend small">
        {lines.map((l) => (
          <span key={l.label}>
            <i style={{ background: css(l.color) || l.color }} /> {l.label}
          </span>
        ))}
      </figcaption>
    </figure>
  );
}

/** The shared tooltip of the SVG charts and tables: placed at (x, y) inside its positioned parent, flipped near the right and bottom edges. */
export function Tip({ x, y, width, height, children }: { x: number; y: number; width: number; height: number; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState({ w: 0, h: 0 });
  useEffect(() => {
    const el = ref.current;
    if (el && (el.offsetWidth !== size.w || el.offsetHeight !== size.h)) setSize({ w: el.offsetWidth, h: el.offsetHeight });
  });
  const left = x + 14 + size.w > width ? Math.max(0, x - 14 - size.w) : x + 14;
  const top = Math.max(0, Math.min(y - 10, height - size.h));
  return (
    <div ref={ref} className="tip" role="tooltip" style={{ left, top }}>
      {children}
    </div>
  );
}

/** Pointer position in an SVG's viewBox units, and the scale to pixels. */
export function svgPoint(e: { clientX: number; clientY: number; currentTarget: Element }, W: number, H: number) {
  const r = (e.currentTarget.closest("svg") ?? e.currentTarget).getBoundingClientRect();
  return { x: ((e.clientX - r.left) * W) / r.width, y: ((e.clientY - r.top) * H) / r.height, k: r.width / W, px: e.clientX - r.left, py: e.clientY - r.top, w: r.width, h: r.height };
}
