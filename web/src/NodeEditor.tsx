import { call } from "./app";
import { getAt, isRange, paramValue, templates, typeOf, type Node, type Param, type Path, type Range } from "./tree";

type FieldKind = "asset" | "int" | "count" | "number" | "percent" | "bool" | "signal" | "op" | "every" | "weighting";

const FIELDS: Record<string, [string, string, FieldKind][]> = {
  price: [["asset", "Asset", "asset"]],
  signal: [
    ["signal", "Signal", "signal"],
    ["asset", "Asset", "asset"],
    ["period", "Period (days)", "int"],
  ],
  const: [["value", "Value", "number"]],
  compare: [["op", "Comparison", "op"]],
  hysteresis: [
    ["enter", "On above by", "percent"],
    ["exit", "Off below by", "percent"],
  ],
  vol_target: [
    ["target_vol", "Target volatility", "percent"],
    ["lookback", "Lookback (days)", "int"],
  ],
  dual_momentum: [
    ["lookback", "Lookback (days)", "int"],
    ["top_k", "Hold the best", "int"],
    ["abs_filter", "Only if beating cash", "bool"],
    ["every", "Decide", "every"],
  ],
  cross_sectional: [
    ["lookback", "Lookback (days)", "int"],
    ["skip", "Skip recent (days)", "count"],
    ["top_k", "Hold the best", "int"],
    ["reversal", "Hold the worst instead", "bool"],
    ["abs_filter", "Only if beating cash", "bool"],
    ["weighting", "Weighting", "weighting"],
    ["every", "Decide", "every"],
  ],
  inverse_vol: [
    ["lookback", "Lookback (days)", "int"],
    ["every", "Decide", "every"],
  ],
  risk_parity: [
    ["lookback", "Lookback (days)", "int"],
    ["every", "Decide", "every"],
  ],
};

const OPTIONS: Partial<Record<FieldKind, [string, string][]>> = {
  signal: [
    ["sma", "Simple moving average"],
    ["ema", "Exponential moving average"],
    ["momentum", "Momentum (return)"],
    ["vol", "Volatility"],
    ["drawdown", "Drawdown"],
    ["rsi", "RSI"],
  ],
  op: [
    ["gt", "greater than"],
    ["lt", "less than"],
  ],
  every: [
    ["monthly", "monthly"],
    ["quarterly", "quarterly"],
    ["yearly", "yearly"],
  ],
  weighting: [
    ["equal", "equal"],
    ["inverse_vol", "inverse volatility"],
  ],
};

// Field defaults as in the Rust structs, per node kind.
const DEFAULTS: Record<string, Record<string, unknown>> = {
  dual_momentum: { every: "monthly", top_k: 1, abs_filter: true },
  cross_sectional: { every: "monthly", top_k: 1, skip: 0, weighting: "equal", abs_filter: false, reversal: false },
  inverse_vol: { every: "monthly" },
  risk_parity: { every: "monthly" },
};

// Number fields the core lets the search tune within a range (Rust `Param`).
const OPENABLE: Record<string, string[]> = {
  signal: ["period"],
  const: ["value"],
  hysteresis: ["enter", "exit"],
  vol_target: ["target_vol", "lookback"],
};

/** A first range around a fixed number: half to one and a half times it. */
function openRange(v: number, whole: boolean): Range {
  if (v === 0) return { min: -1, max: 1, value: 0 };
  const [a, b] = [v * 0.5, v * 1.5].sort((x, y) => x - y);
  return whole ? { min: Math.max(1, Math.round(a)), max: Math.round(b), value: v } : { min: a, max: b, value: v };
}

/** One number in the user's units (percent shown as %), or a from–to pair when open. */
function ParamInput({ id, text, value, kind, onChange }: { id: string; text: string; value: Param; kind: FieldKind; onChange: (v: Param) => void }) {
  const pct = kind === "percent";
  const whole = kind === "int" || kind === "count";
  const shown = (x: number) => (pct ? Math.round(x * 1000) / 10 : x);
  const parse = (t: string) => {
    const v = Number(t);
    return pct ? Math.max(0, v) / 100 : whole ? Math.max(kind === "int" ? 1 : 0, Math.round(v)) : v;
  };
  const box = (val: number, label: string, set: (v: number) => void, inputId?: string) => (
    <input id={inputId} aria-label={label} type="number" step={pct ? 0.5 : whole ? 1 : "any"} value={shown(val)} onChange={(e) => set(parse(e.target.value))} />
  );
  if (!isRange(value)) return box(value, text, onChange, id);
  // Editing a bound drops the starting value: a backtest then uses the midpoint.
  return (
    <span className="range">
      {box(value.min, `${text}: from`, (min) => onChange({ min, max: value.max }), id)}–{box(value.max, `${text}: to`, (max) => onChange({ min: value.min, max }))}
      {pct ? " %" : ""}
    </span>
  );
}

function OpenToggle({ value, kind, onChange }: { value: Param; kind: FieldKind; onChange: (v: Param) => void }) {
  const whole = kind === "int" || kind === "count";
  return isRange(value) ? (
    <button className="open-btn on" title="The search tunes this number within the range; click to fix it" aria-label="Fix this number" onClick={() => onChange(paramValue(value, whole))}>
      tuning ✓
    </button>
  ) : (
    <button className="open-btn" title="Let the search choose this number within a range" aria-label="Open this number for the search" onClick={() => onChange(openRange(value, whole))}>
      tune
    </button>
  );
}

function Field({ node, path, name, text, kind, assets }: { node: Node; path: Path; name: string; text: string; kind: FieldKind; assets: string[] }) {
  const value = node[name] ?? DEFAULTS[node.kind]?.[name];
  const setV = (v: unknown) => call("set_field", { path, field: name, value: v });
  const id = `f-${name}`;
  let input;
  if (kind === "bool") {
    input = <input id={id} type="checkbox" checked={Boolean(value)} onChange={(e) => setV(e.target.checked)} />;
  } else if (kind === "asset" || OPTIONS[kind]) {
    const opts = kind === "asset" ? assets.map((a) => [a, a]) : OPTIONS[kind]!;
    input = (
      <select id={id} value={String(value)} onChange={(e) => setV(e.target.value)}>
        {opts.map(([v, t]) => (
          <option key={v} value={v}>
            {t}
          </option>
        ))}
      </select>
    );
  } else {
    const p = value as Param;
    input = (
      <span className="param">
        <ParamInput id={id} text={text} value={p} kind={kind} onChange={setV} />
        {OPENABLE[node.kind]?.includes(name) && <OpenToggle value={p} kind={kind} onChange={setV} />}
      </span>
    );
  }
  return (
    <div className="field">
      <label htmlFor={id}>{text}</label>
      <div>{input}</div>
    </div>
  );
}

function MixEditor({ node, path, assets }: { node: Node; path: Path; assets: string[] }) {
  const mix = node.mix as [string, Param][];
  const setMix = (m: [string, Param][]) => call("set_field", { path, field: "mix", value: m });
  const total = mix.reduce((s, [, w]) => s + paramValue(w), 0);
  const setW = (i: number, w: Param) => setMix(mix.map((x, j) => (j === i ? [x[0], w] : x)));
  const free = assets.filter((a) => !mix.some(([b]) => b === a));
  return (
    <div>
      {mix.map(([a, w], i) => (
        <div className="row" key={a}>
          <label htmlFor={`mix-${a}`} style={{ width: "9em" }}>
            {a}
          </label>
          <ParamInput id={`mix-${a}`} text={`Weight of ${a} in percent`} value={w} kind="percent" onChange={(v) => setW(i, v)} />
          {!isRange(w) && "%"}
          <OpenToggle
            value={w}
            kind="percent"
            onChange={(v) => {
              // A tuned weight can't take more than the other weights leave.
              const room = Math.max(0, 1 - mix.reduce((t, [, x], j) => (j === i ? t : t + (isRange(x) ? x.min : paramValue(x))), 0));
              setW(i, isRange(v) ? { ...v, min: Math.min(v.min, room), max: Math.min(v.max, room), value: Math.min(v.value ?? v.max, room) } : v);
            }}
          />
          <button onClick={() => setMix(mix.filter((_, j) => j !== i))}>Remove</button>
        </div>
      ))}
      <div className="row">
        {free.length > 0 && <button onClick={() => setMix([...mix, [free[0], 0]])}>Add {free[0]}</button>}
        {total > 1.0000001 && mix.length > 1 && (
          <button
            onClick={() => {
              const last = mix.length - 1;
              const fixed = mix.slice(0, last).reduce((t, [, w]) => t + paramValue(w), 0);
              setW(last, Math.max(0, Math.round((1 - fixed) * 1000) / 1000));
            }}
            title="Lower the last weight so that 100% is invested"
          >
            Fit {mix.at(-1)![0]} to 100%
          </button>
        )}
        <span className={total > 1.0000001 ? "error" : "muted"}>
          {Math.round(total * 100)}% invested{total > 1.0000001 ? ", more than 100% is not allowed" : `, ${Math.round((1 - total) * 100)}% cash`}
        </span>
      </div>
    </div>
  );
}

function UniverseEditor({ node, path, assets }: { node: Node; path: Path; assets: string[] }) {
  const u = node.universe as string[];
  return (
    <div className="field">
      <span>Choose from</span>
      <div className="row">
        {assets.map((a) => (
          <label key={a}>
            <input
              type="checkbox"
              checked={u.includes(a)}
              onChange={(e) =>
                call("set_field", { path, field: "universe", value: e.target.checked ? assets.filter((b) => b === a || u.includes(b)) : u.filter((b) => b !== a) })
              }
            />{" "}
            {a}
          </label>
        ))}
      </div>
    </div>
  );
}

export function NodeEditor({ root, path, assets }: { root: Node; path: Path; assets: string[] }) {
  const node = getAt(root, path);
  const ty = typeOf(node);
  const options = templates(ty, assets);
  const list = node.kind === "and" || node.kind === "or" || node.kind === "sum";
  return (
    <div>
      {node.kind === "open" && (
        <p className="muted small">
          The search fills this {ty === "Bool" ? "condition" : "branch"} from the building blocks chosen under Search. Until then a backtest uses{" "}
          {ty === "Bool" ? "the else branch" : "all cash"}.
        </p>
      )}
      <div className="field">
        <label htmlFor="replace">Replace with</label>
        <select
          id="replace"
          value=""
          onChange={(e) => {
            const t = options[Number(e.target.value)];
            if (t) call("replace_node", { path, node: t.node });
          }}
        >
          <option value="">Choose…</option>
          {options.map((t, i) => (
            <option key={t.name} value={i}>
              {t.name}
            </option>
          ))}
        </select>
      </div>
      {(FIELDS[node.kind] ?? []).map(([name, text, kind]) => (
        <Field key={name} node={node} path={path} name={name} text={text} kind={kind} assets={assets} />
      ))}
      {node.kind === "vol_target" && (
        <p className="muted small">
          Scales what it wraps down when its volatility over the lookback is above the target, never above 100% invested: on something calmer than the target it
          changes nothing.
        </p>
      )}
      {node.kind === "weights" && <MixEditor node={node} path={path} assets={assets} />}
      {Array.isArray(node.universe) && <UniverseEditor node={node} path={path} assets={assets} />}
      {list && (
        <div className="row">
          <button onClick={() => call("set_field", { path, field: "items", value: [...(node.items as Node[]), (node.items as Node[])[0]] })}>Add a branch</button>
          {(node.items as Node[]).length > 2 && (
            <button onClick={() => call("set_field", { path, field: "items", value: (node.items as Node[]).slice(0, -1) })}>Remove the last branch</button>
          )}
        </div>
      )}
    </div>
  );
}
