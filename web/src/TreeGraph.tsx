import { useEffect, useRef, useState } from "react";
import { NODE_H, NODE_W, canRemove, children, hasOpen, label, layout, type Node, type Path } from "./tree";

const same = (a: Path, b: Path) => a.length === b.length && a.every((k, i) => k === b[i]);

const KIND_NAMES: Record<string, string> = {
  price: "price",
  signal: "signal",
  const: "number",
  compare: "compare",
  and: "and",
  or: "or",
  not: "not",
  hysteresis: "hysteresis",
  if: "if",
  sum: "sum",
  weights: "weights",
  vol_target: "volatility target",
  dual_momentum: "dual momentum",
  cross_sectional: "ranking",
  inverse_vol: "inverse volatility",
  risk_parity: "risk parity",
};

/** The node without its child nodes, so only its own numbers count as open. */
function ownNumbers(n: Node): Node {
  const own = { ...n };
  for (const c of children(n)) delete own[c.key as string];
  if (Array.isArray(n.items)) delete own.items;
  return own;
}

function clip(s: string, n = 24) {
  return s.length > n ? `${s.slice(0, n - 1)}…` : s;
}

const EDGE: Record<string, string> = { cond: "if", then: "yes", otherwise: "no" };

/** Drag-and-drop payload of a building block (see the palette). */
export const BLOCK_MIME = "application/x-quantifynance-block";

/**
 * The strategy as a node graph; a node's colour is its type. A building
 * block dragged onto a box calls `onDrop`; the selected box gets a remove
 * button when it can go.
 */
export function TreeGraph({
  root,
  selected,
  onSelect,
  onDrop,
  onRemove,
}: {
  root: Node;
  selected: Path;
  onSelect: (p: Path) => void;
  onDrop?: (p: Path, block: Node) => void;
  onRemove?: (p: Path) => void;
}) {
  const [over, setOver] = useState<string | null>(null);
  const l = layout(root);
  const at = new Map(l.nodes.map((n) => [n.path.join("/"), n]));
  const box = useRef<HTMLDivElement>(null);
  const rootX = l.nodes[0].x / l.width;
  useEffect(() => {
    const el = box.current;
    if (el) el.scrollLeft = rootX * el.scrollWidth - el.clientWidth / 2;
  }, [root, rootX]);
  return (
    <div ref={box} style={{ overflowX: "auto" }}>
    <svg
      className="tree"
      viewBox={`0 0 ${l.width} ${l.height}`}
      style={{ width: `clamp(${Math.round(0.65 * l.width)}px, 100%, ${l.width}px)` }}
      role="tree"
      aria-label="Strategy tree"
    >
      {l.edges.map((e) => {
        const a = at.get(e.from.join("/"))!;
        const b = at.get(e.to.join("/"))!;
        const y1 = a.y + NODE_H / 2;
        const y2 = b.y - NODE_H / 2;
        const mid = (y1 + y2) / 2;
        const tag = EDGE[String(e.to.at(-1))];
        return (
          <g key={e.to.join("/")}>
            <path className={`edge ${e.ty}`} d={`M${a.x},${y1} C${a.x},${mid} ${b.x},${mid} ${b.x},${y2}`} />
            {tag && (
              <text className="edge-tag" x={(a.x + b.x) / 2} y={mid + 4} textAnchor="middle">
                {tag}
              </text>
            )}
          </g>
        );
      })}
      {l.nodes.map((n) => {
        const text = label(n.node);
        const isSel = same(n.path, selected);
        const id = n.path.join("/");
        return (
          <g
            key={id || "root"}
            className={`node ${n.ty}${isSel ? " selected" : ""}${over === id ? " drop" : ""}${hasOpen(n.node.kind === "open" ? n.node : ownNumbers(n.node)) ? " open" : ""}`}
            onDragOver={(e) => {
              if (!onDrop || !e.dataTransfer.types.includes(BLOCK_MIME)) return;
              e.preventDefault();
              setOver(id);
            }}
            onDragLeave={() => setOver((o) => (o === id ? null : o))}
            onDrop={(e) => {
              setOver(null);
              const raw = e.dataTransfer.getData(BLOCK_MIME);
              if (raw && onDrop) {
                e.preventDefault();
                onDrop(n.path, JSON.parse(raw) as Node);
              }
            }}
            transform={`translate(${n.x - NODE_W / 2},${n.y - NODE_H / 2})`}
            tabIndex={0}
            role="treeitem"
            aria-selected={isSel}
            aria-label={`${KIND_NAMES[n.node.kind] ?? n.node.kind}: ${text}`}
            onClick={() => onSelect(n.path)}
            onKeyDown={(e) => {
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                onSelect(n.path);
              }
            }}
          >
            <title>{text}</title>
            <rect width={NODE_W} height={NODE_H} />
            <text className="kind" x={12} y={20}>
              {KIND_NAMES[n.node.kind] ?? n.node.kind}
            </text>
            <text x={12} y={39}>
              {clip(text)}
            </text>
            {isSel && onRemove && canRemove(root, n.path) && (
              <g
                className="remove"
                transform={`translate(${NODE_W - 12},12)`}
                role="button"
                tabIndex={0}
                aria-label={`Remove ${text}`}
                onClick={(e) => {
                  e.stopPropagation();
                  onRemove(n.path);
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    e.stopPropagation();
                    onRemove(n.path);
                  }
                }}
              >
                <title>Remove this box</title>
                <circle r={9} />
                <path d="M-4,0 H4" />
              </g>
            )}
          </g>
        );
      })}
    </svg>
    </div>
  );
}
