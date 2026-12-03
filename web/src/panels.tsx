import { useMemo, useState, type ReactNode } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";
import { assetsUsed as strategyAssets, call, loadedAssets, TAX_MODES, taxLabel, type TaxMode, exportLibrary, type Aggregate, type BenchKpis, type BenchReport, type CpcvResult, type Dist, guessAsset, startCapital, survivalKey, returnIfSold, howToGet, investFlows, NO_FLOWS, paidFlows, ranOut, searchOrigin, store, TAX_LABELS, TAX_TYPES, useFolder, FAN, type Evaluation, type FanSide, type Flows, type Objective, type Prices, type State } from "./app";
import { Heatmap, LineChart, ramp, Scatter, XYLines, type Line } from "./charts";
import { cells, curves, erasText, interval, limitsText, noWinner, sensitivity, sweepLines, type ShapeRegion } from "./regions";
import { NodeEditor } from "./NodeEditor";
import { TERMS, type Currency } from "./sources";
import { canPickFolder, pickFolder } from "./storage";
import { describe as describeRule, filled, getAt, isRange, label, templates, type Node, type Strategy } from "./tree";
import { BLOCK_MIME, TreeGraph } from "./TreeGraph";

const use = <T,>(f: (s: State) => T) => useStore(store, f);

function Problem({ tool }: { tool: string }) {
  const message = use((s) => s.errors[tool]);
  return message ? (
    <p className="error" role="alert">
      {message}
    </p>
  ) : null;
}

const pct = (x: number | null | undefined, d = 1) => (x === null || x === undefined ? "n/a" : `${(x * 100).toFixed(d)}%`);
const money = (x: number | null | undefined, currency = "EUR") =>
  x === null || x === undefined ? "n/a" : (Math.abs(x) < 0.5 ? 0 : x).toLocaleString("en-GB", { style: "currency", currency, maximumFractionDigits: 0 });
const eur = (x: number | null | undefined) => money(x);
const signed = (x: number | null | undefined) => (x !== null && x !== undefined && x < 0 ? "neg" : "");
const SERIES = ["--s1", "--s2", "--s3", "--s4", "--s5"];

function FileDrop({ onText, accept, label, children }: { onText: (text: string, name: string) => void; accept: string; label: string; children: ReactNode }) {
  const [over, setOver] = useState(false);
  const read = (f: File | undefined) => f && f.text().then((t) => onText(t, f.name));
  return (
    <div
      className={`drop${over ? " over" : ""}`}
      onDragOver={(e) => {
        e.preventDefault();
        setOver(true);
      }}
      onDragLeave={() => setOver(false)}
      onDrop={(e) => {
        e.preventDefault();
        setOver(false);
        read(e.dataTransfer.files[0]);
      }}
    >
      <p>{children}</p>
      <input type="file" accept={accept} aria-label={label} onChange={(e) => read(e.target.files?.[0])} />
    </div>
  );
}

function saveCsv(csv: string, name: string, type = "text/csv", ext = "csv") {
  const a = document.createElement("a");
  a.href = URL.createObjectURL(new Blob([csv], { type }));
  a.download = `${name.replace(/[^A-Za-z0-9]+/g, "_").toLowerCase()}.${ext}`;
  a.click();
  URL.revokeObjectURL(a.href);
}

const Link = ({ t }: { t: { name: string; url: string; note: string } }) => (
  <a href={t.url} target="_blank" rel="noreferrer">
    {t.name}
  </a>
);

/* ---------- Data ---------- */

/** Where daily prices of shares, ETFs and indices come from, for the drop box. */
function HowToPrices() {
  return (
    <details className="small">
      <summary>Where do I get prices?</summary>
      <ol className="small tight-list">
        <li>
          Any site that lets you download daily closes: your broker, an exchange's price history page, or an index provider's export. Their terms apply to you;
          Quantifynance never sees or stores the file.
        </li>
        <li>For an index, an ETF on it is often the longest free history.</li>
        <li>Drop the file as it is. Date and close are found by themselves (Date/Close, Adj Close, Datum/Schlusskurs, ; or tab, decimal commas); the asset gets the file's name.</li>
        <li>Several assets in one file: a first column date and one column per asset; optional cash_rate (annual decimal) for the interest on cash.</li>
        <li>Or ask your agent to fetch and load them (Agent, then Connect Agent; it calls load_series).</li>
      </ol>
    </details>
  );
}

function Welcome() {
  const busy = use((s) => s.busy === "fetch");
  const progress = use((s) => s.progress);
  return (
    <div className="welcome">
      <section className="welcome-card" aria-label="Get prices">
        <h1>Bring your prices</h1>
        <p className="muted">
          Test your own strategies after tax, alone or with your own AI agent. Everything runs in this browser tab; Quantifynance ships no market data and stores
          nothing on a server.
        </p>
        <div className="ways3">
          <div className="card pad">
            <h2>Your price file</h2>
            <p className="muted small">Daily closes as CSV, from your broker, an exchange or any source whose terms allow your use.</p>
            <FileDrop accept=".csv,.txt,text/csv" label="Choose a price file" onText={(csv, name) => call("load_series", { csv, name })}>
              Drop a price file
            </FileDrop>
            <HowToPrices />
            <Problem tool="load_series" />
          </div>
          <div className="card pad">
            <h2>Your agent brings them</h2>
            <p className="muted small">
              Connect Claude Code, Codex or another local agent. It fetches prices with its own tools, loads them, runs tests and writes its findings onto a canvas
              for you.
            </p>
            <button onClick={() => call("show_view", { view: "agent" })}>Connect an agent</button>
          </div>
          <div className="card pad">
            <h2>Fetch from a provider</h2>
            <p className="muted small">
              Crypto and cash rates: your browser fetches daily closes from <Link t={TERMS.binance} /> and <Link t={TERMS.coinbase} />, rates from the{" "}
              <Link t={TERMS.ecb} /> and the <Link t={TERMS.nyfed} />. Their terms apply to you, and your IP address goes to them.
            </p>
            <button disabled={busy} onClick={() => call("accept_data_terms", {})}>
              Allow and load Bitcoin
            </button>
            <Problem tool="accept_data_terms" />
          </div>
          <div className="card pad">
            <h2>Just try it</h2>
            <p className="muted small">Synthetic world, bonds and gold, 2000 to 2025. Made-up prices for learning the tool, not for decisions.</p>
            <button className="primary" onClick={() => call("load_demo", {})}>
              Try demo data
            </button>
            <Problem tool="load_demo" />
          </div>
        </div>
        {progress && <p className="muted">{progress}</p>}
        <p className="muted small">
          Nobody checks the data for errors: read the warnings and compare with another source before you rely on a result. Not investment or tax advice;{" "}
          <a href={`${import.meta.env.BASE_URL}about.html`}>what this tool is and is not</a>.
        </p>
      </section>
    </div>
  );
}

function Coins() {
  const data = use((s) => s.data);
  const busy = use((s) => s.busy === "fetch");
  const [q, setQ] = useState("");
  const loaded = new Set(data.assets.map((a) => a.name));
  const hits = q.trim() ? data.coins.filter((c) => !loaded.has(c.toLowerCase()) && c.includes(q.trim().toUpperCase())) : [];
  return (
    <div>
      <input className="wide" aria-label="Find a coin" placeholder={`Add one of ${data.coins.length} coins`} value={q} onChange={(e) => setQ(e.target.value)} />
      <div className="chips">
        {hits.slice(0, 24).map((c) => (
          <button key={c} disabled={busy} onClick={() => call("add_asset", { coin: c })}>
            + {c}
          </button>
        ))}
        {hits.length > 24 && <span className="muted small">and {hits.length - 24} more: type to narrow</span>}
      </div>
      <Problem tool="add_asset" />
    </div>
  );
}

function Storage() {
  const data = use((s) => s.data);
  const pick = (reuse: boolean) => pickFolder(reuse).then(useFolder, () => {});
  return (
    <p className="muted small">
      {data.storage ? `Kept in ${data.storage.kind === "folder" ? `the folder "${data.storage.name}"` : "this browser"}, topped up daily. ` : "Not kept: this browser offers no storage. "}
      {data.needsGrant && <button onClick={() => pick(true)}>Use the folder "{data.needsGrant}" again</button>}
      {canPickFolder() && data.storage?.kind !== "folder" && !data.needsGrant && <button onClick={() => pick(false)}>Keep it in a folder…</button>}
      {canPickFolder() && data.storage?.kind === "folder" && <button onClick={() => pick(false)}>Other folder…</button>}
    </p>
  );
}

export function DataSide() {
  const series = use((s) => s.series);
  const tax = use((s) => s.run.tax.assets);
  const data = use((s) => s.data);
  const progress = use((s) => s.progress);
  const strategy = use((s) => s.strategy);
  const missing = series ? [...strategyAssets(strategy.root)].filter((a) => !series.info.assets.includes(a)) : [];
  const [renaming, setRenaming] = useState<string | null>(null);
  return (
    <>
      <section>
        <h2>Assets</h2>
        {!data.assets.length && series && (
          <ul className="assets" aria-label="Loaded assets">
            {series.info.assets.map((a, i) => (
              <li key={a}>
                <span className="dot" style={{ background: `var(${SERIES[i % SERIES.length]})` }} />
                <span className="grow">{a}</span>
                <span className="muted small">demo</span>
              </li>
            ))}
          </ul>
        )}
        {data.assets.length > 0 && (
          <ul className="assets" aria-label="Loaded assets">
            {data.assets.map((a, i) => (
              <li key={a.name}>
                <span className="dot" style={{ background: `var(${SERIES[i % SERIES.length]})` }} />
                {renaming === a.name ? (
                  <input
                    className="grow"
                    aria-label={`New name for ${a.name}`}
                    defaultValue={a.name}
                    autoFocus
                    onBlur={() => setRenaming(null)}
                    onKeyDown={(e) => {
                      if (e.key === "Escape") setRenaming(null);
                      if (e.key === "Enter") {
                        const to = e.currentTarget.value.trim();
                        setRenaming(null);
                        if (to && to !== a.name) call("rename_asset", { name: a.name, to });
                      }
                    }}
                  />
                ) : (
                  <span className="grow">{a.name}</span>
                )}
                <span className="muted small" title={a.kind === "leveraged" ? `${a.factor}x ${a.index}${a.real ? `, then ${a.real}` : ""}` : undefined}>
                  {a.kind === "coin" ? "fetched" : a.kind === "file" ? "your CSV" : `${a.factor}x ${a.index}`}
                </span>
                {a.kind === "file" && (
                  <button className="icon" aria-label={`Rename ${a.name}`} title="Rename" onClick={() => setRenaming(a.name)}>
                    ✎
                  </button>
                )}
                <button className="icon" aria-label={`Remove ${a.name}`} title="Remove" onClick={() => call("remove_asset", { name: a.name })}>
                  ×
                </button>
              </li>
            ))}
          </ul>
        )}
        {data.consent && <Coins />}
        {progress && <p className="muted small">{progress}</p>}
        {missing.length > 0 && (
          <ul className="warnings" aria-label="Missing data">
            {missing.map((a) => (
              <li key={a}>{howToGet(a)}</li>
            ))}
          </ul>
        )}
        <Problem tool="remove_asset" />
        <Problem tool="rename_asset" />
      </section>
      <section>
        <h2>Shares, ETFs, indices</h2>
        <Problem tool="load_series" />
        <FileDrop accept=".csv,.txt,text/csv" label="Choose a price CSV" onText={(csv, name) => call("load_series", { csv, name })}>
          Drop a daily price history as downloaded (one asset, named after the file), or a CSV with a <code>date</code> column and one column per asset in{" "}
          {data.currency}, optionally <code>cash_rate</code>.
        </FileDrop>
        <HowToPrices />
        <div className="row">
          <button onClick={() => call("load_demo", {})}>Use demo data</button>
          <span className="muted small">synthetic, for trying things out</span>
        </div>
        <Problem tool="load_demo" />
      </section>
      {data.assets.some((a) => a.kind === "file") && <LeveragedForm />}
      <section>
        <h2>Currency</h2>
        <div className="seg" role="group" aria-label="Currency">
          {(["EUR", "USD"] as Currency[]).map((c) => (
            <button key={c} aria-pressed={data.currency === c} onClick={() => call("set_currency", { currency: c })}>
              {c}
            </button>
          ))}
        </div>
        <label className="check">
          <input type="checkbox" checked={data.convert} onChange={(e) => call("set_currency", { currency: data.currency, convert: e.target.checked })} /> Convert
          prices quoted in the other currency at the ECB rate
        </label>
        <Problem tool="set_currency" />
        <Storage />
      </section>
      {series && (
        <section>
          <h2>Tax treatment</h2>
          {series.info.assets.map((a) => (
            <div className="field" key={a}>
              <label htmlFor={`tax-${a}`}>{a}</label>
              <select id={`tax-${a}`} value={tax[a] ?? "equity_fund"} onChange={(e) => call("set_tax_type", { asset: a, tax_type: e.target.value })}>
                {TAX_TYPES.map((t) => (
                  <option key={t} value={t}>
                    {TAX_LABELS[t]}
                  </option>
                ))}
              </select>
            </div>
          ))}
        </section>
      )}
    </>
  );
}

function LeveragedForm() {
  const files = use((s) => s.data.assets).filter((a): a is Extract<State["data"]["assets"][number], { kind: "file" }> => a.kind === "file");
  const [f, setF] = useState({ index: "", real: "", factor: 2, currency: "" as "" | Currency, ter: 0.6, gap: 0, name: "" });
  const index = f.index || files[0]?.name || "";
  const currency = f.currency || files.find((a) => a.name === index)?.currency || "EUR";
  const name = f.name || `${index}_${f.factor}x`;
  const num = (k: "factor" | "ter" | "gap") => (e: { target: { value: string } }) => setF({ ...f, [k]: Number(e.target.value) });
  return (
    <details className="section">
      <summary>Leveraged from a 1x index</summary>
      <p className="small hint">
        A daily-reset 2x or 3x fund computed from a 1x index you loaded: each day the factor times the index return, minus the borrowed part at the {currency === "EUR" ? "ECB deposit" : "Fed funds"} rate and
        the costs. Add the real ETF&apos;s prices to fit its extra cost on the years both exist; the series then continues as the real ETF. Rules on it read the 1x index.
      </p>
      <div className="field">
        <label htmlFor="lev-index">1x index</label>
        <select id="lev-index" value={index} onChange={(e) => setF({ ...f, index: e.target.value })}>
          {files.map((a) => (
            <option key={a.name}>{a.name}</option>
          ))}
        </select>
      </div>
      <div className="field">
        <label htmlFor="lev-factor">Factor</label>
        <span>
          <input id="lev-factor" type="number" min={1.5} max={3} step={0.5} value={f.factor} onChange={num("factor")} /> x
        </span>
      </div>
      <div className="field">
        <label htmlFor="lev-currency" title="The currency the fund levers and borrows in: a USD-levered World ETF doubles the USD index and pays the USD rate">
          Levered in ⓘ
        </label>
        <select id="lev-currency" value={currency} onChange={(e) => setF({ ...f, currency: e.target.value as Currency })}>
          <option>EUR</option>
          <option>USD</option>
        </select>
      </div>
      <div className="field">
        <label htmlFor="lev-ter">TER</label>
        <span>
          <input id="lev-ter" type="number" min={0} max={5} step={0.05} value={f.ter} onChange={num("ter")} /> % a year
        </span>
      </div>
      <div className="field">
        <label htmlFor="lev-real">Real ETF</label>
        <select id="lev-real" value={f.real} onChange={(e) => setF({ ...f, real: e.target.value })}>
          <option value="">none</option>
          {files
            .filter((a) => a.name !== index)
            .map((a) => (
              <option key={a.name}>{a.name}</option>
            ))}
        </select>
      </div>
      {!f.real && (
        <div className="field">
          <label htmlFor="lev-gap" title="What the fund loses beyond its TER (swap costs, tracking); fitted when the real ETF is given">
            Extra cost ⓘ
          </label>
          <span>
            <input id="lev-gap" type="number" min={-5} max={5} step={0.1} value={f.gap} onChange={num("gap")} /> % a year
          </span>
        </div>
      )}
      <div className="field">
        <label htmlFor="lev-name">Name</label>
        <input id="lev-name" value={name} onChange={(e) => setF({ ...f, name: e.target.value })} />
      </div>
      <button
        disabled={!index}
        onClick={() =>
          call("add_leveraged", { index, factor: f.factor, currency, ter: f.ter / 100, name, ...(f.real ? { real: f.real } : { gap: f.gap / 100 }) })
        }
      >
        Add leveraged fund
      </button>
      <Problem tool="add_leveraged" />
    </details>
  );
}

function LeverChecks() {
  const checks = use((s) => s.leverage);
  return (
    <>
      {Object.entries(checks).map(([name, c]) => {
        const base = c.projected.findIndex((p, i) => p !== null && c.real_prices[i] !== null);
        const scale = base >= 0 ? c.real_prices[base]! / c.projected[base]! : 1;
        const lines: Line[] = [
          { label: c.real, color: SERIES[0], values: c.real_prices },
          { label: `${c.factor}x ${c.index}, projected`, color: SERIES[1], values: c.projected.map((p) => (p === null ? null : p * scale)) },
        ];
        const kpis: [string, string, string][] = c.fit
          ? [
              ["Gap a year", pct(c.fit.gap, 2), "What the real fund lost beyond the TER-only projection, per year on the overlap; charged on the whole projection"],
              ["Tracking error", pct(c.fit.tracking_error, 2), "Yearly standard deviation of the daily differences"],
              ["Largest deviation", pct(c.fit.max_deviation, 2), "Furthest the real fund strayed from the projection with the gap"],
              ["Overlap", `${c.fit.years.toFixed(1)} years`, "Days both series have"],
            ]
          : [];
        return (
          <div className="card pad" key={name} aria-label={`Check of ${name}`}>
            <h2>
              {name}: projection against {c.real}
            </h2>
            {c.fit ? (
              <div className="kpis">
                {kpis.map(([k, v, help]) => (
                  <div className="card kpi" key={k} title={help}>
                    <span className="muted small">
                      {k} <span aria-hidden>ⓘ</span>
                    </span>
                    <span className="v">{v}</span>
                  </div>
                ))}
              </div>
            ) : (
              <p className="small hint">The overlap is under 60 days: no gap fitted, the extra cost stays as entered.</p>
            )}
            {c.dates.length > 1 && <LineChart dates={c.dates} lines={lines} height={220} label={`${c.real} and the projection in ${c.currency}`} />}
          </div>
        );
      })}
    </>
  );
}

/** Each column divided by its value on the first date where every column has one, drawn over its whole history. */
function indexed(p: Prices): Line[] {
  const common = p.dates.findIndex((_, i) => p.columns.every((c) => c.values[i] !== null));
  return p.columns.map((c, k) => {
    const base = common >= 0 ? c.values[common]! : null;
    return {
      label: c.name,
      color: SERIES[k % SERIES.length],
      values: c.values.map((v) => (base === null || v === null ? null : (100 * v) / base)),
    };
  });
}

const index = (n: number | null) => (n === null ? "" : n >= 1e4 ? `${Math.round(n / 1e3)}k` : `${Math.round(n)}`);

function useTemplates(asset: string): { name: string; note: string; strategy: Strategy }[] {
  return useMemo(() => {
    const trend = templates("Allocation", [asset]).find((t) => t.node.kind === "if")!.node;
    return [
      { name: "Buy and hold", note: "the baseline, after tax", strategy: { root: { kind: "weights", mix: [[asset, 1]] }, rebalance: { band: 0.05 } } },
      { name: "Trend: 200-day average", note: "in above the average, cash below", strategy: { root: trend, rebalance: { threshold: 0.02, band: 0.05 } } },
      { name: "Half in cash", note: "rebalanced at a 10% drift", strategy: { root: { kind: "weights", mix: [[asset, 0.5]] }, rebalance: { band: 0.1 } } },
    ];
  }, [asset]);
}

async function tryStrategy(strategy: Strategy) {
  if (await call("set_strategy", { strategy })) {
    await call("show_view", { view: "strategy", tab: "evaluation" });
    await call("backtest", {});
  }
}

export function DataStage() {
  const series = use((s) => s.series);
  const prices = use((s) => s.prices);
  const consent = use((s) => s.data.consent);
  const busy = use((s) => s.busy);
  const progress = use((s) => s.progress);
  const lines = useMemo(() => (prices ? (prices.columns.length > 1 ? indexed(prices) : [{ label: prices.columns[0].name, color: SERIES[0], values: prices.columns[0].values }]) : []), [prices]);
  const first = series?.info.assets[0] ?? "asset";
  const tpl = useTemplates(first);
  if (!series && !consent) return <Welcome />;
  if (!series || !prices) return <p className="muted">{busy === "fetch" ? progress || "Fetching prices…" : "Add an asset on the left."}</p>;
  const multi = prices.columns.length > 1;
  return (
    <>
      <div className="stage-head">
        <h1>{series.name}</h1>
        <span className="muted">
          {series.info.bars.toLocaleString("en-GB")} days from {series.info.first} to {series.info.last}
          {multi ? " · indexed, 100 = first common day" : ""} · log scale
        </span>
      </div>
      <div className="card chart-card">
        <div className="legend-row">
          {lines.map((l) => (
            <span key={l.label}>
              <span className="dot" style={{ background: `var(${l.color})` }} /> {l.label}
            </span>
          ))}
        </div>
        <LineChart dates={prices.dates} lines={lines} height={340} format={multi ? index : undefined} label={`Prices of ${series.info.assets.join(", ")}`} />
      </div>
      <div className="card scroll-x">
        <table>
          <thead>
            <tr>
              <th>Asset</th>
              <th>Since</th>
              <th>CAGR</th>
              <th>Max drawdown</th>
              <th>Last close</th>
            </tr>
          </thead>
          <tbody>
            {prices.columns.map((c, k) => {
              const st = c.stats;
              return (
                <tr key={c.name}>
                  <td>
                    <span className="dot" style={{ background: `var(${SERIES[k % SERIES.length]})` }} /> {c.name}
                  </td>
                  <td>{st?.since ?? "n/a"}</td>
                  <td className={signed(st?.cagr)}>{pct(st?.cagr)}</td>
                  <td className="neg">{pct(st?.dd)}</td>
                  <td>{money(st?.last, series.currency)}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      <LeverChecks />
      {series.fetched && (
        <div className="muted small">
          {series.fetched.attribution}{" "}
          <button className="link" onClick={() => saveCsv(series.fetched!.csv, series.name)}>
            Save as CSV
          </button>
          {series.fetched.notes.length > 0 && (
            <ul className="warnings" aria-label="Data warnings">
              {series.fetched.notes.map((n) => (
                <li key={n}>{n}</li>
              ))}
            </ul>
          )}
        </div>
      )}
      <section>
        <h2>Next: test a strategy on {first}</h2>
        <div className="tpls">
          {tpl.map((t) => (
            <button key={t.name} className="tpl" onClick={() => tryStrategy(t.strategy)}>
              <strong>{t.name}</strong>
              <span className="muted small">{t.note}</span>
            </button>
          ))}
          <button className="tpl" onClick={() => call("show_view", { view: "strategy", tab: "results" })}>
            <strong>Let the search find one</strong>
            <span className="muted small">return against drawdown, checked on later years</span>
          </button>
        </div>
      </section>
    </>
  );
}

/* ---------- Strategy ---------- */

const GROUPS: [string, [string, string][]][] = [
  ["Structure", [["if", "if … then … else"], ["and", "all of"], ["or", "any of"], ["not", "not"], ["vol_target", "volatility target"]]],
  ["Conditions", [["compare", "comparisons"], ["hysteresis", "hysteresis"]]],
  ["Signals", [["sma", "SMA"], ["ema", "EMA"], ["momentum", "momentum"], ["vol", "volatility"], ["drawdown", "drawdown"], ["rsi", "RSI"]]],
  [
    "Allocations",
    [
      ["weights", "fixed weights"],
      ["dual_momentum", "dual momentum"],
      ["cross_sectional", "ranking"],
      ["inverse_vol", "inverse volatility"],
      ["risk_parity", "risk parity"],
    ],
  ],
];
const ALL_KINDS = GROUPS.flatMap(([, ks]) => ks.map(([k]) => k));

function MoneySettings() {
  const run = use((s) => s.run);
  const series = use((s) => s.series);
  const busy = use((s) => s.busy);
  const strategy = use((s) => s.strategy);
  const f = { ...NO_FLOWS, ...run.flows };
  const cur = series?.currency ?? "EUR";
  const band = strategy.rebalance.band ?? null;
  const threshold = strategy.rebalance.threshold ?? 0;
  const [keep, setKeep] = useState(0);
  // The direction is kept apart from the amount: an amount of 0 has no sign.
  const [picked, setPicked] = useState<"save" | "withdraw" | null>(null);
  const dir = f.monthly < 0 ? "withdraw" : f.monthly > 0 ? "save" : (picked ?? "save");
  return (
    <details className="section" open>
      <summary>Money and period</summary>
      <div className="field">
        <label htmlFor="initial">{f.lots?.length ? "Cash besides" : "Start with"}</label>
        <span>
          <input id="initial" type="number" min={0} step={1000} value={f.initial} onChange={(e) => call("set_run", { initial: Number(e.target.value) })} /> {cur}
        </span>
      </div>
      {!!f.lots?.length && (
        <p className="small hint">
          Starts from your depot: {f.lots.length} lots worth {money(startCapital(f) - f.initial, cur)}, bought for {money(f.lots.reduce((t, l) => t + l.cost, 0), cur)}. Selling them pays the tax on that gain.{" "}
          <button className="link" onClick={() => call("set_run", { fresh: true, initial: Math.round(startCapital(f)) })}>
            Start from cash instead
          </button>
        </p>
      )}
      <div className="field">
        <label htmlFor="monthly">Every month</label>
        <span className="row tight">
          <select aria-label="Save or withdraw" value={dir} onChange={(e) => {
              const d = e.target.value as "save" | "withdraw";
              setPicked(d);
              call("set_run", { monthly: (d === "withdraw" ? -1 : 1) * Math.abs(f.monthly), ...(d === "withdraw" && f.growth === 0 ? { growth: 0.02 } : {}) });
            }}
          >
            <option value="save">save</option>
            <option value="withdraw">withdraw</option>
          </select>
          <input id="monthly" type="number" min={0} step={50} value={Math.abs(f.monthly)} onChange={(e) => call("set_run", { monthly: (dir === "withdraw" ? -1 : 1) * Number(e.target.value) })} /> {cur}
        </span>
      </div>
      <div className="field">
        <label htmlFor="growth">Rising by</label>
        <span>
          <input id="growth" type="number" step={0.5} value={Math.round(f.growth * 1000) / 10} onChange={(e) => call("set_run", { growth: Number(e.target.value) / 100 })} /> % a year
        </span>
      </div>
      {dir === "withdraw" && (
        <div className="hint">
          <p className="small">
            Retired? Withdraw what your pension leaves open: spending minus pension, e.g. 3,000 − 1,900 = 1,100 a month, rising with inflation (2%).
          </p>
          <div className="row tight">
            <button disabled={!series || busy === "withdrawal"} onClick={() => call("max_withdrawal", { keep })}>
              Find the highest withdrawal
            </button>
            <label className="small">
              keeping{" "}
              <input aria-label="Share of the start capital to keep" type="number" min={0} max={200} step={10} value={keep * 100} onChange={(e) => setKeep(Number(e.target.value) / 100)} />% of the
              start
            </label>
          </div>
          <Problem tool="max_withdrawal" />
          <div className="field">
            <label htmlFor="pension-from" title="A pension (or other income) that starts later lowers the withdrawal from then on, e.g. retiring at 60 with the pension from 67">
              Pension from ⓘ
            </label>
            <span className="row tight">
              <input
                id="pension-from"
                type="date"
                value={f.steps?.[0]?.[0] ?? ""}
                onChange={(e) => call("set_run", { pension: e.target.value ? { from: e.target.value, monthly: f.steps?.[0]?.[1] ?? 1000 } : null })}
              />
              <input
                aria-label="Pension a month"
                type="number"
                min={0}
                step={50}
                value={f.steps?.[0]?.[1] ?? ""}
                placeholder="a month"
                onChange={(e) => f.steps?.[0] && call("set_run", { pension: { from: f.steps[0][0], monthly: Number(e.target.value) } })}
              />{" "}
              {cur}
            </span>
          </div>
          <Survival />
        </div>
      )}
      <details open={!!(run.start || run.end)}>
        <summary className="small">Advanced: restrict to dates</summary>
        <p className="muted small">
          Every rule is tested on all the data: the last years held out, every start date, resampled and synthetic histories, every crisis. A window confines all of
          it; periods outside are then not tested.
        </p>
        <div className="field">
          <label htmlFor="from">From</label>
          <input id="from" type="date" value={run.start ?? series?.info.first ?? ""} onChange={(e) => call("set_run", { advanced: { start: e.target.value } })} />
        </div>
        <div className="field">
          <label htmlFor="to">To</label>
          <input id="to" type="date" value={run.end ?? series?.info.last ?? ""} onChange={(e) => call("set_run", { advanced: { end: e.target.value } })} />
        </div>
        {(run.start || run.end) && (
          <button className="link small" onClick={() => call("set_run", { advanced: null })}>
            Use all data again
          </button>
        )}
      </details>
      <details>
        <summary className="small">Trading and tax ({taxLabel(run.tax)})</summary>
        <div className="field">
          <label htmlFor="band">Drift band</label>
          <span>
            <input
              id="band"
              type="number"
              min={0}
              step={1}
              value={band === null ? "" : Math.round(band * 100)}
              onChange={(e) => call("set_rebalance", { band: e.target.value === "" ? null : Number(e.target.value) / 100, threshold })}
            />{" "}
            %
          </span>
        </div>
        <div className="field">
          <label htmlFor="costs">Costs</label>
          <span>
            <input id="costs" type="number" min={0} step={1} value={run.cost_bps} onChange={(e) => call("set_run", { cost_bps: Number(e.target.value) })} /> bp
          </span>
        </div>
        <div className="field">
          <label htmlFor="fee">Fee per order</label>
          <span>
            <input id="fee" type="number" min={0} step={0.5} value={run.order_fee} onChange={(e) => call("set_run", { order_fee: Number(e.target.value) })} /> {cur}
          </span>
        </div>
        <div className="field">
          <label htmlFor="taxmode">Tax</label>
          <select id="taxmode" value={run.tax.mode ?? "german"} onChange={(e) => call("set_run", { tax_mode: e.target.value as TaxMode })}>
            {Object.entries(TAX_MODES).map(([k, v]) => (
              <option key={k} value={k}>
                {v}
              </option>
            ))}
          </select>
        </div>
        {run.tax.mode === "flat" && (
          <div className="field">
            <label htmlFor="flatrate">Flat rate</label>
            <span>
              <input id="flatrate" type="number" min={0} max={99} step={1} value={Math.round((run.tax.flat_rate ?? 0) * 1000) / 10} onChange={(e) => call("set_run", { flat_rate: Number(e.target.value) / 100 })} /> %
            </span>
          </div>
        )}
        {(run.tax.mode ?? "german") === "german" && (<>
        <div className="field">
          <label htmlFor="allowance" title="Sparerpauschbetrag: capital income tax-free a year (1,000 EUR single, 2,000 EUR married); the Freistellungsauftrag at your broker">
            Allowance ⓘ
          </label>
          <span>
            <input id="allowance" type="number" min={0} step={100} value={run.tax.allowance} onChange={(e) => call("set_run", { allowance: Number(e.target.value) })} /> {cur}
          </span>
        </div>
        <div className="field">
          <label htmlFor="church">Church tax</label>
          <select id="church" value={run.tax.church ?? 0} onChange={(e) => call("set_run", { church: Number(e.target.value) as 0 | 0.08 | 0.09 })}>
            <option value={0}>none</option>
            <option value={0.08}>8% (Bavaria, Baden-Württemberg)</option>
            <option value={0.09}>9% (other states)</option>
          </select>
        </div>
        <div className="field">
          <label htmlFor="personal" title="Your income tax rate, used for private sales: crypto and gold sold within a year. Soli is added.">
            Income tax rate ⓘ
          </label>
          <span>
            <input
              id="personal"
              type="number"
              min={0}
              max={45}
              step={1}
              value={Math.round(((run.tax.personal_rate ?? 0.42 * 1.055) / 1.055) * 100)}
              onChange={(e) => call("set_run", { personal_rate: (Number(e.target.value) / 100) * 1.055 })}
            />{" "}
            %
          </span>
        </div>
        </>)}
        <p className="muted small">
          Drift band: trade back to the target when a weight drifts this far; empty: only when the target changes. Costs: spread and commission in basis points of
          each trade, plus the fee per order.{" "}
          {run.tax.mode === "none"
            ? "Tax: none."
            : run.tax.mode === "flat"
              ? "Tax: the flat rate on every realised gain, dividend and interest, losses offset later gains; no allowance and no special rules."
              : "Tax: German Abgeltungsteuer 25% plus Soli and church tax, fund rules (Teilfreistellung, Vorabpauschale); private sales (crypto, gold within a year) at your income tax rate plus Soli."}
        </p>
        <p className="muted small">
          <b>Not possible yet:</b> intraday bars, stop and limit orders, short selling and leverage. Entry and exit with memory (buy below 30, sell above 70) is
          the block “Buy RSI below 30, sell above 70”. Trades fill at the next day's close.
        </p>
      </details>
      <Problem tool="set_run" />
    </details>
  );
}

/** In how many start years the money lasted N years with this rule and withdrawal. */
function Survival() {
  const r = use((s) => s.survival);
  const key = use(survivalKey);
  const busy = use((s) => s.busy);
  const [years, setYears] = useState(25);
  const fresh = r && r.key === key ? r : null;
  const ok = fresh ? fresh.rows.filter((x) => x.lasted).length : 0;
  return (
    <div>
      <div className="row tight">
        <button disabled={busy === "survival"} onClick={() => call("survival", { years })}>
          Would it have lasted?
        </button>
        <label className="small">
          <input aria-label="Years to last" type="number" min={5} max={50} value={years} onChange={(e) => setYears(Number(e.target.value))} /> years, from every start year
        </label>
      </div>
      <Problem tool="survival" />
      {fresh && (
        <>
          <p className="small">
            <b className={ok === fresh.rows.length ? "good" : "neg"}>
              Lasted {fresh.years} years in {ok} of {fresh.rows.length} start years ({Math.round((ok / fresh.rows.length) * 100)}%)
            </b>
            . History only: the futures below draw more paths.
            {fresh.rows.length < 5 ? ` Only ${fresh.rows.length} start year${fresh.rows.length > 1 ? "s" : ""} fit${fresh.rows.length > 1 ? "" : "s"} into the data: try fewer years or load a longer history.` : ""}
          </p>
          <div className="chips" role="list" aria-label="Start years">
            {fresh.rows.map((x) => (
              <span key={x.start} role="listitem" className={`chip ${x.lasted ? "ok" : "bad"}`} title={x.lasted ? `${x.start}: ${money(x.value)} left after ${fresh.years} years, after tax` : `${x.start}: ran out ${x.ran_out}`}>
                {x.start.slice(0, 4)}
              </span>
            ))}
          </div>
        </>
      )}
    </div>
  );
}

type Block = { name: string; hint: string; node: Node };

/** Building blocks to drag onto a box of the rule (or click: onto the selected box). */
function useBlocks(assets: string[]): [string, string, Block[]][] {
  return useMemo(() => {
    const [a, b] = assets;
    const sig = (signal: string, period: number): Node => ({ kind: "signal", signal, asset: a, period });
    const price: Node = { kind: "price", asset: a };
    const alloc = templates("Allocation", assets);
    const t = (name: string) => alloc.find((x) => x.name === name)!.node;
    return [
      [
        "Allocation",
        "what to hold",
        [
          ...assets.slice(0, 4).map((x) => ({ name: `100% ${x}`, hint: `hold only ${x}`, node: { kind: "weights", mix: [[x, 1]] } as Node })),
          ...(b ? [{ name: `60/40 ${a}/${b}`, hint: "fixed mix, rebalanced", node: { kind: "weights", mix: [[a, 0.6], [b, 0.4]] } as Node }] : []),
          { name: "Cash", hint: "hold nothing", node: { kind: "weights", mix: [] } },
          { name: "Dual momentum", hint: "the strongest asset, if it beats cash", node: t("Dual momentum") },
          { name: "Momentum ranking", hint: "the best by past return", node: t("Momentum ranking") },
          { name: "Risk parity", hint: "equal risk from each", node: t("Risk parity") },
          { name: "Volatility target", hint: "wraps a box: less in when markets are wild", node: t("Volatility target") },
          { name: "Search fills this", hint: "the search finds an allocation here", node: t("Open: let the search fill this") },
        ],
      ],
      [
        "Bool",
        "when: drop on an allocation to hold it only then",
        [
          { name: `Trend: ${a} above its 200-day average`, hint: "in a rising market", node: { kind: "compare", op: "gt", left: price, right: sig("sma", 200) } },
          { name: "Momentum above 0", hint: "the last year was positive", node: { kind: "compare", op: "gt", left: sig("momentum", 252), right: { kind: "const", value: 0 } } },
          { name: "Not in a deep drawdown", hint: "less than 20% below its high", node: { kind: "compare", op: "gt", left: sig("drawdown", 252), right: { kind: "const", value: -0.2 } } },
          { name: "RSI below 30", hint: "after a sharp fall", node: { kind: "compare", op: "lt", left: sig("rsi", 14), right: { kind: "const", value: 30 } } },
          {
            name: "Buy RSI below 30, sell above 70",
            hint: "with memory: stays in until RSI passes 70",
            node: { kind: "not", item: { kind: "hysteresis", value: sig("rsi", 14), level: { kind: "const", value: 50 }, enter: 0.4, exit: 0.4 } },
          },
          {
            name: `Trend with a buffer`,
            hint: `in 2% above the 200-day average, out 2% below: fewer trades`,
            node: { kind: "hysteresis", value: price, level: sig("sma", 200), enter: 0.02, exit: 0.02 },
          },
          { name: "Golden cross", hint: "50-day average above the 200-day", node: { kind: "compare", op: "gt", left: sig("ema", 50), right: sig("ema", 200) } },
          { name: "Search finds a condition", hint: "the search fills this", node: { kind: "open", type: "bool" } },
        ],
      ],
    ];
  }, [assets]);
}

function Palette({ assets }: { assets: string[] }) {
  const groups = useBlocks(assets);
  const selected = use((s) => s.selected);
  return (
    <section aria-label="Building blocks">
      <h2>Building blocks</h2>
      <p className="muted small">Drag a block onto a box of the rule, or select a box and click a block.</p>
      {groups.map(([ty, what, items]) => (
        <div key={ty} className="blocks">
          <span className="muted small">{what}</span>
          <div className="chips">
            {items.map((it) => (
              <button
                key={it.name}
                className={`block ${ty}`}
                draggable
                title={`${it.hint}. Drag onto a box, or click to put it on the selected box.`}
                onDragStart={(e) => {
                  e.dataTransfer.setData(BLOCK_MIME, JSON.stringify(it.node));
                  e.dataTransfer.effectAllowed = "copy";
                }}
                onClick={() => call("add_block", { path: selected, node: it.node })}
              >
                + {it.name}
              </button>
            ))}
          </div>
        </div>
      ))}
      <Problem tool="add_block" />
    </section>
  );
}

/** The numbers and branches the search may change, in words. */
function openParts(n: Node, out: string[] = []): string[] {
  if (n.kind === "open") out.push(`a ${n.type === "bool" ? "condition" : "branch"}`);
  for (const [k, v] of Object.entries(n)) {
    if (isRange(v)) out.push(`${k.replace("_", " ")} ${label(n)}`);
    else if (Array.isArray(v) && k === "mix") (v as [string, unknown][]).forEach(([a, w]) => isRange(w) && out.push(`weight of ${a}`));
    else if (Array.isArray(v)) v.forEach((c) => typeof c === "object" && c && "kind" in c && openParts(c as Node, out));
    else if (typeof v === "object" && v !== null && "kind" in v) openParts(v as Node, out);
  }
  return out;
}

// The search form outlives switching views; a new series (key) starts it afresh.
type SearchForm = {
  key: string;
  form: { population: number; generations: number; objective: Objective; aggregate: Aggregate; max_depth: number; seed: number; shapes: number; stage2_budget: number };
  /** Advanced: empty means the automatic holdout. */
  split: string;
  kinds: string[];
  chosen: string[] | null;
  open: boolean;
  /** Tune the rule's open parts, or search whole new rules. */
  mode: "tune" | "new" | null;
};
const freshForm = (key: string): SearchForm => ({
  key,
  form: { population: 60, generations: 40, objective: "cagr", aggregate: "p25", max_depth: 5, seed: 0, shapes: 6, stage2_budget: 1500 },
  split: "",
  kinds: ALL_KINDS,
  chosen: null,
  open: false,
  mode: null,
});
const searchForm = createStore<SearchForm>(() => freshForm(""));
// A search started by the agent (or the button) shows its settings in the form.
store.subscribe((st, prev) => {
  const args = st.gp.args;
  if (!args || args === prev.gp.args) return;
  const { split, assets, kinds, sampling: _s, step: _t, robust: _r, ...rest } = args;
  const form = { ...freshForm("").form, ...rest };
  searchForm.setState({ form, split: split ?? "", chosen: assets, kinds: kinds ?? ALL_KINDS });
});

function SearchSettings({ assets, formKey }: { assets: string[]; formKey: string }) {
  const gp = use((s) => s.gp);
  if (searchForm.getState().key !== formKey) searchForm.setState(freshForm(formKey));
  const { form, split, kinds, chosen, open: more, mode: picked } = useStore(searchForm);
  const root = use((s) => s.strategy.root);
  const parts = openParts(root);
  const mode = picked ?? (parts.length || gp.template ? "tune" : "new");
  const open = mode === "tune";
  const setForm = (f: SearchForm["form"]) => searchForm.setState({ form: f });
  const setSplit = (v: string) => searchForm.setState({ split: v });
  const setKinds = (v: string[]) => searchForm.setState({ kinds: v });
  const setChosen = (v: string[] | null) => searchForm.setState({ chosen: v });
  const useAssets = chosen ?? assets;
  const last = gp.history.at(-1);
  const num = (k: keyof typeof form, label: string, min: number, max: number) => (
    <div className="field">
      <label htmlFor={`gp-${k}`}>{label}</label>
      <input id={`gp-${k}`} type="number" min={min} max={max} value={form[k]} onChange={(e) => setForm({ ...form, [k]: Number(e.target.value) })} />
    </div>
  );
  return (
    <section id="search">
      <h2>
        <span className="step">2</span> Let the app optimise
      </h2>
      <div className="modes" role="radiogroup" aria-label="What to optimise">
        <label className={`mode${open ? " on" : ""}`}>
          <input type="radio" name="mode" checked={open} onChange={() => searchForm.setState({ mode: "tune" })} />
          <b>Tune my rule</b>
          <span className="small">
            {parts.length
              ? `Finds the best value for what you marked: ${parts.slice(0, 3).join("; ")}${parts.length > 3 ? ` and ${parts.length - 3} more` : ""}. The rest stays as you built it.`
              : "Mark a number first: select a box, then press “tune” next to its number (a weight, a period). Or drop “Search fills this” on a box."}
          </span>
        </label>
        <label className={`mode${!open ? " on" : ""}`}>
          <input type="radio" name="mode" checked={!open} onChange={() => searchForm.setState({ mode: "new" })} />
          <b>Find whole new rules</b>
          <span className="small">Ignores your rule and builds rules from the building blocks.</span>
        </label>
      </div>
      {gp.template && !parts.length && (
        <p className="muted small">The rule shown is a search result; “Back to your rule with open parts” in the results brings your marked rule back.</p>
      )}
      <p className="muted small">
        The search scores each rule on the training years, from many start dates and on resampled histories, and judges it by a bad case of these runs. The last
        20 % of the years (at least three) are held out: every result then runs unchanged on them.
      </p>
      <div className="field">
        <label htmlFor="goal">Goal</label>
        <select id="goal" value={form.objective} onChange={(e) => setForm({ ...form, objective: e.target.value as Objective })}>
          <option value="cagr">after-tax growth (CAGR)</option>
          <option value="sharpe">Sharpe ratio</option>
          <option value="calmar">growth per drawdown (Calmar)</option>
        </select>
      </div>
      <div className="field">
        <label htmlFor="aggregate" title="Each rule runs on many training runs; this picks which of its results counts. A bad case rewards rules that hold up everywhere, not on average.">
          Judge by ⓘ
        </label>
        <select id="aggregate" value={form.aggregate} onChange={(e) => setForm({ ...form, aggregate: e.target.value as Aggregate })}>
          <option value="median">the typical run (median)</option>
          <option value="p25">a bad run (25th percentile)</option>
          <option value="p10">a very bad run (10th percentile)</option>
          <option value="worst">the worst run</option>
        </select>
      </div>
      <div className="chips" role="group" aria-label="Assets the search may use">
        {assets.map((a) => (
          <label key={a} className="chip">
            <input
              type="checkbox"
              checked={useAssets.includes(a)}
              onChange={(e) => setChosen(e.target.checked ? assets.filter((b) => b === a || useAssets.includes(b)) : useAssets.filter((b) => b !== a))}
            />{" "}
            {a}
          </label>
        ))}
      </div>
      <details open={more} onToggle={(e) => searchForm.setState({ open: e.currentTarget.open })}>
        <summary>Building blocks and budget</summary>
        {num("population", "Trees per generation", 4, 500)}
        {num("generations", "Generations", 1, 500)}
        {num("max_depth", "Max depth", 2, 8)}
        {num("shapes", "Shapes to tune after", 0, 20)}
        {num("stage2_budget", "Trials per shape", 1, 20000)}
        <div className="field">
          <label htmlFor="split" title="Advanced: the first day of the test years instead of the automatic holdout (last 20 %, at least three years)">
            Test from ⓘ
          </label>
          <span className="row tight">
            <input id="split" type="date" value={split} onChange={(e) => setSplit(e.target.value)} />
            {split && (
              <button className="link small" onClick={() => setSplit("")}>
                automatic
              </button>
            )}
          </span>
        </div>
        {GROUPS.map(([g, ks]) => (
          <fieldset key={g}>
            <legend>{g}</legend>
            {ks.map(([k, t]) => (
              <label key={k} className="check">
                <input type="checkbox" checked={kinds.includes(k)} onChange={(e) => setKinds(e.target.checked ? [...kinds, k] : kinds.filter((x) => x !== k))} /> {t}
              </label>
            ))}
          </fieldset>
        ))}
      </details>
      <div className="row">
        {gp.status === "running" ? (
          <button onClick={() => call("stop_optimise", {})}>Stop</button>
        ) : open && !parts.length && gp.template ? (
          <button onClick={() => call("set_strategy", { strategy: gp.template })}>Back to my rule with the marked parts</button>
        ) : (
          <button className="primary" disabled={!useAssets.length || (open && !parts.length)} onClick={() => call("optimise", { ...form, ...(split ? { split } : {}), assets: useAssets, kinds, mode })}>
            {open ? "Tune my rule" : "Find new rules"}
          </button>
        )}
        {last && (
          <span className="muted small" aria-live="polite">
            {last.stage === 2 ? `Tuning ${gp.stage2.length} shape${gp.stage2.length === 1 ? "" : "s"}: ${gp.stage2.reduce((n, t) => n + t.trials, 0)} of ${gp.stage2.reduce((n, t) => n + t.budget, 0)} trials` : `Generation ${last.generation} of ${form.generations}`}
          </span>
        )}
      </div>
      <Problem tool="optimise" />
    </section>
  );
}

export function StrategySide() {
  const strategy = use((s) => s.strategy);
  const selected = use((s) => s.selected);
  const series = use((s) => s.series);
  const assets = series?.info.assets ?? ["world"];
  return (
    <>
      <section>
        <h2>
          <span className="step">1</span> Build your rule
        </h2>
        <p className="muted small">Every change runs at once after tax; the result and what the change did are shown next to it.</p>
        <TreeGraph
          root={strategy.root}
          selected={selected}
          onSelect={(path) => call("select_node", { path })}
          onDrop={(path, node) => call("add_block", { path, node })}
          onRemove={(path) => call("remove_node", { path })}
        />
        <div className="legend" aria-hidden>
          <span className="Allocation">what to hold</span>
          <span className="Bool">when</span>
          <span className="Number">number</span>
        </div>
        <Problem tool="remove_node" />
      </section>
      <Palette assets={assets} />
      <section>
        <h2>Selected box: {label(getAt(strategy.root, selected))}</h2>
        <NodeEditor root={strategy.root} path={selected} assets={assets} />
      </section>
      <LibraryCard />
      <MoneySettings />
      {series ? (
        <SearchSettings formKey={`${series.name}:${series.info.first}:${series.info.last}`} assets={series.info.assets} />
      ) : (
        <p className="muted small">Load price data to run or search.</p>
      )}
    </>
  );
}

type Side = Evaluation["strategy"];

type Prev = NonNullable<NonNullable<State["evaluation"]>["previous"]>;

/** Change against the run before, in points for rates and in money for amounts. */
function Delta({ now, before, kind, bad, currency }: { now: number | null; before: number | null | undefined; kind: "pct" | "money" | "num"; bad?: boolean; currency: string }) {
  if (now === null || before === null || before === undefined) return null;
  const d = now - before;
  const tiny = kind === "money" ? Math.abs(d) < 1 : Math.abs(d) < (kind === "pct" ? 0.0005 : 0.005);
  if (tiny) return <span className="delta muted small">unchanged vs before</span>;
  const good = bad ? d < 0 : d > 0;
  const text = kind === "pct" ? `${d > 0 ? "+" : "−"}${Math.abs(d * 100).toFixed(1)} pts` : kind === "money" ? `${d > 0 ? "+" : "−"}${money(Math.abs(d), currency)}` : `${d > 0 ? "+" : "−"}${Math.abs(d).toFixed(2)}`;
  return (
    <span className={`delta small ${good ? "good" : "neg"}`} title="Change against the run before your last change">
      {text} vs before
    </span>
  );
}

/** name, help, value, unit, shown in red, lower is better (for the change) */
type Kpi = [string, string, (r: Side | Prev) => number | null, "pct" | "money" | "num", boolean?, boolean?];

function Kpis({ st, bh, prev, currency, flows, dates, run }: { st: Side; bh: Side; prev: Prev | null | undefined; currency: string; flows: boolean; dates: string[]; run: State["run"] }) {
  const f = { ...NO_FLOWS, ...run.flows };
  const sold = (r: Side | Prev) => returnIfSold(dates, f, r.liquidation_value);
  const rows: Kpi[] = [
    [
      "Return a year, all tax paid",
      "Money-weighted return a year if everything is sold on the last day and all tax paid, including the tax on gains not yet sold. The fair number to compare rules by.",
      sold,
      "pct",
    ],
    [
      flows ? "Return a year (time-weighted)" : "CAGR after tax",
      "Growth a year of the value after the tax paid along the way, before the tax still owed on unsold gains; with savings or withdrawals time-weighted (they don't count as gains).",
      (r) => r.metrics.cagr,
      "pct",
    ],
    ["Max drawdown", "Largest fall from a high, of the time-weighted value.", (r) => r.metrics.max_drawdown, "pct", true],
    ["Value if sold, after tax", "Everything sold at the last close, tax and costs paid.", (r) => r.liquidation_value, "money"],
    ["Tax paid on the way", "Tax paid during the run: on sales, dividends and the Vorabpauschale (in every year, as under today's law; before 2018 with the Basiszins of the time, before 2009 estimated from the Bundesbank 15-year yield), after the allowance and loss pots.", (r) => r.total_tax, "money", false, true],
    [
      "Sharpe (over cash)",
      "Mean daily return above the cash rate, divided by its standard deviation, times the square root of trading days a year. Demo data: cash earns the demo rate.",
      (r) => r.metrics.sharpe,
      "num",
    ],
  ];
  const show = (x: number | null, k: string) => (k === "pct" ? pct(x) : k === "money" ? money(x, currency) : x?.toFixed(2) ?? "n/a");
  return (
    <div className="kpis">
      {rows.map(([name, help, fn, k, bad, lower]) => (
        <div className="card kpi" key={name} title={help}>
          <span className="muted small">
            {name} <span aria-hidden>ⓘ</span>
          </span>
          <span className={`v${k === "pct" && bad ? " neg" : ""}`}>{show(fn(st), k)}</span>
          <Delta now={fn(st)} before={prev ? fn(prev) : undefined} kind={k} bad={lower} currency={currency} />
          <span className="muted small">B&amp;H {show(fn(bh), k)}</span>
        </div>
      ))}
    </div>
  );
}

/** The last edit, in words, so the deltas have a cause. */
const EDITS = new Set(["set_field", "replace_node", "add_block", "remove_node", "set_strategy", "set_run", "set_rebalance", "open_candidate", "compare_open", "depot_as_start", "max_withdrawal"]);
function LastChange() {
  const e = use((s) => [...s.log].reverse().find((x) => EDITS.has(x.tool) && x.ok));
  const prev = use((s) => s.evaluation?.previous);
  if (!e) return null;
  return (
    <p className="muted small last-change">
      Last change{e.source === "agent" ? " (agent)" : ""}: {e.message}.{" "}
      {prev ? "The small numbers show what it did." : "The money changed, so the numbers are not compared with the run before."}
    </p>
  );
}

const ddFmt = (n: number | null) => (n === null ? "" : `${Math.round(n * 100)}%`);

/** Calendar-year returns, strategy and buy and hold side by side; bars scaled to the largest year, capped at ±150%. */
function Years({ st, bh }: { st: Side; bh: Side }) {
  const b = new Map(bh.years.map((y) => [y.year, y.return]));
  const top = Math.min(1.5, Math.max(0.05, ...[...st.years, ...bh.years].map((y) => Math.abs(y.return ?? 0))));
  const h = (r: number | null | undefined, up: boolean) => (r === null || r === undefined || r > 0 !== up || r === 0 ? 0 : Math.min(1, Math.abs(r) / top));
  return (
    <div className="card pad">
      <h2>Calendar years</h2>
      <div className="years" role="img" aria-label="Calendar-year returns of the strategy and of buy and hold">
        {st.years.map((y) => (
          <div className="year" key={y.year} title={`${y.year}: strategy ${pct(y.return)}, buy and hold ${pct(b.get(y.year))}`}>
            <div className="up">
              <i style={{ height: `${h(y.return, true) * 100}%`, background: "var(--strategy)" }} />
              <i style={{ height: `${h(b.get(y.year), true) * 100}%`, background: "var(--bench)" }} />
            </div>
            <div className="down">
              <i style={{ height: `${h(y.return, false) * 100}%`, background: "var(--strategy)" }} />
              <i style={{ height: `${h(b.get(y.year), false) * 100}%`, background: "var(--bench)" }} />
            </div>
            <span>{st.years.length > 16 ? `’${String(y.year).slice(2)}` : y.year}</span>
            <span className={`muted ${signed(y.return)}`}>{pct(y.return, 0)}</span>
          </div>
        ))}
      </div>
    </div>
  );
}

/** Money in and out, tax, gains and the loss pot per calendar year of the strategy. */
function MoneyYears({ st, currency }: { st: Side; currency: string }) {
  if (!st.years.some((y) => y.tax !== undefined)) return null;
  const m = (x: number | null | undefined) => (x ? money(x, currency) : "–");
  return (
    <details className="card pad">
      <summary>
        <h2 className="inline">Money and tax per year</h2> <span className="muted small">total tax {money(st.total_tax, currency)}</span>
      </summary>
      <div className="scroll-x">
        <table>
          <thead>
            <tr>
              <th>Year</th>
              <th>Return</th>
              <th>Paid in</th>
              <th>Withdrawn</th>
              <th title="Realised gains of sales, after loss offsets within the year">Gains sold</th>
              <th title="Vorabpauschale taxed on funds held over the year end">Vorabpauschale</th>
              <th title="Sparerpauschbetrag used">Allowance used</th>
              <th>Tax</th>
              <th title="Losses carried into the next year (Verlusttopf)">Loss pot</th>
            </tr>
          </thead>
          <tbody>
            {st.years.map((y) => (
              <tr key={y.year}>
                <td>{y.year}</td>
                <td className={signed(y.return)}>{pct(y.return)}</td>
                <td>{m(y.paid_in)}</td>
                <td>{m(y.withdrawn)}</td>
                <td>{m(y.realized_gain)}</td>
                <td>{m(y.vorabpauschale)}</td>
                <td>{m(y.allowance_used)}</td>
                <td>{m(y.tax)}</td>
                <td>{m(y.loss_pot)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </details>
  );
}

/** The run's trades, newest first; sales with their gain and tax. */
function Trades({ st, currency }: { st: Side; currency: string }) {
  const [all, setAll] = useState(false);
  if (!st.trades?.length) return null;
  const rows = [...st.trades].reverse();
  const shown = all ? rows : rows.slice(0, 30);
  return (
    <details className="card pad">
      <summary>
        <h2 className="inline">Trades</h2>{" "}
        <span className="muted small">
          {st.trades_total} in all{st.trades_total > st.trades.length ? `, the last ${st.trades.length} listed` : ""}
        </span>
      </summary>
      <div className="scroll-x">
        <table>
          <thead>
            <tr>
              <th>Date</th>
              <th>Asset</th>
              <th />
              <th>Amount</th>
              <th>Price</th>
              <th>Fee</th>
              <th title="Realised gain of the sale (first in, first out)">Gain</th>
              <th title="Tax booked on this sale, after allowance and loss pots">Tax</th>
            </tr>
          </thead>
          <tbody>
            {shown.map((t, i) => (
              <tr key={i}>
                <td>{t.date}</td>
                <td>{t.asset}</td>
                <td className={t.shares > 0 ? "good" : "neg"}>{t.shares > 0 ? "buy" : "sell"}</td>
                <td>{money(Math.abs(t.shares) * t.price, currency)}</td>
                <td>{t.price.toFixed(2)}</td>
                <td>{money(t.fee, currency)}</td>
                <td className={signed(t.gain)}>{t.gain === null ? "" : money(t.gain, currency)}</td>
                <td>{t.tax === null ? "" : money(t.tax, currency)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {rows.length > shown.length && (
        <button className="link" onClick={() => setAll(true)}>
          Show all {rows.length}
        </button>
      )}
    </details>
  );
}

function Rolling({ st, bh, asset }: { st: Side; bh: Side; asset: string }) {
  if (!st.rolling.length) return null;
  const b = new Map(bh.rolling.map((r) => [r.years, r]));
  return (
    <div className="card scroll-x">
      <h2 className="pad-h">Every window of N years</h2>
      <table>
        <thead>
          <tr>
            <th>Years</th>
            <th>Worst</th>
            <th>Median</th>
            <th>Best</th>
            <th>Lost money</th>
            <th>B&amp;H worst</th>
            <th>B&amp;H median</th>
            <th>B&amp;H lost money</th>
          </tr>
        </thead>
        <tbody>
          {st.rolling.map((r) => {
            const o = b.get(r.years);
            return (
              <tr key={r.years}>
                <td>
                  {r.years} <span className="muted small">({r.windows} starts)</span>
                </td>
                <td className={signed(r.worst)}>{pct(r.worst, 0)}</td>
                <td>{pct(r.median, 0)}</td>
                <td>{pct(r.best, 0)}</td>
                <td>{pct(r.share_losing, 0)}</td>
                <td className={signed(o?.worst)}>{pct(o?.worst, 0)}</td>
                <td>{pct(o?.median, 0)}</td>
                <td>{pct(o?.share_losing, 0)}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
      <p className="muted small pad-h">Total return over each window, one per start day; buy and hold of {asset} for comparison.</p>
    </div>
  );
}

function Futures({ currency, asset }: { currency: string; asset: string }) {
  const fan = use((s) => s.fan);
  const [years, setYears] = useState(FAN.years);
  const lines = useMemo<Line[]>(() => {
    if (!fan || fan === "running") return [];
    const q = fan.strategy.equity;
    const none = "rgba(0,0,0,0)";
    return [
      { label: "P90", color: none, values: q.p90 },
      { label: "P10", color: none, values: q.p10 },
      { label: "P75", color: none, values: q.p75 },
      { label: "P25", color: none, values: q.p25 },
      { label: `Buy and hold ${asset}, median`, color: "--bench", values: fan.benchmark.equity.p50, dash: true },
      { label: "Median", color: "--strategy", values: q.p50, width: 2 },
    ];
  }, [fan, asset]);
  const bands = useMemo(
    () => [
      { upper: 0, lower: 1, fill: "rgba(90,169,255,0.12)" },
      { upper: 2, lower: 3, fill: "rgba(90,169,255,0.22)" },
    ],
    [],
  );
  if (!fan)
    return (
      <div className="card pad">
        <h2>Possible futures</h2>
        <p className="muted small">
          Run the rule on {FAN.paths} histories resampled from the past, from your start capital with the same monthly amounts. Takes a few seconds.
        </p>
        <div className="row tight">
          <button onClick={() => call("futures", { years })}>Simulate possible futures</button>
          <label className="small">
            over{" "}
            <select aria-label="Years of the futures" value={years} onChange={(e) => setYears(Number(e.target.value))}>
              {[10, 20, 30, 40].map((y) => (
                <option key={y} value={y}>
                  {y}
                </option>
              ))}
            </select>{" "}
            years
          </label>
        </div>
        <Problem tool="futures" />
      </div>
    );
  if (fan === "running")
    return (
      <div className="card pad">
        <h2>Possible futures</h2>
        <p className="muted small">Running the rule on {FAN.paths} resampled histories of {FAN.years} years…</p>
      </div>
    );
  const L = (f: FanSide) => f.liquidation_value;
  return (
    <div className="card chart-card">
      <h2>Possible futures, {Math.round(fan.years.at(-1) ?? FAN.years)} years</h2>
      <div className="legend-row">
        <span>
          <span className="dot" style={{ background: "var(--strategy)" }} /> Strategy: median, P25–P75, P10–P90
        </span>
        <span>
          <span className="dot" style={{ background: "var(--bench)" }} /> Buy and hold {asset}, median
        </span>
        <span className="muted">{fan.paths} histories resampled from the past, from your start capital with the same monthly amounts</span>
      </div>
      <LineChart dates={fan.dates} lines={lines} bands={bands} height={260} label="Fan chart of possible future values of the strategy" />
      <div className="scroll-x">
        <table>
          <thead>
            <tr>
              <th>Value if sold at the end</th>
              <th>P10</th>
              <th>P25</th>
              <th>Median</th>
              <th>P75</th>
              <th>P90</th>
            </tr>
          </thead>
          <tbody>
            {(
              [
                ["Strategy", L(fan.strategy)],
                [`Buy and hold ${asset}`, L(fan.benchmark)],
              ] as const
            ).map(([n, q]) => (
              <tr key={n}>
                <td>{n}</td>
                <td>{money(q.p10, currency)}</td>
                <td>{money(q.p25, currency)}</td>
                <td>{money(q.p50, currency)}</td>
                <td>{money(q.p75, currency)}</td>
                <td>{money(q.p90, currency)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}

/** Start capital plus monthly amounts so far (withdrawals subtract), on the charted days. */
function paidOverTime(f: NonNullable<State["run"]["flows"]>, dates: string[]): number[] {
  let sum = startCapital(f);
  const t0 = Date.parse(dates[0]);
  return dates.map((d, i) => {
    if (i > 0 && d.slice(0, 7) !== dates[i - 1].slice(0, 7)) sum += f.monthly * (1 + f.growth) ** Math.floor((Date.parse(d) - t0) / (365.25 * 86_400_000));
    return sum;
  });
}

const PIN = ["--s3", "--s4", "--s5", "--s2", "--s1", "--muted"];
/** Log scale can't draw 0: a run that ran out of money ends there. */
const positive = (v: (number | null)[]) => v.map((x) => (x === null || x < 1 ? null : x));

const lowest = (eq: (number | null)[]) => {
  const v = eq.filter((x): x is number => x !== null);
  return v.length ? Math.min(...v) : null;
};
function moneyText(r: { flows?: State["run"]["flows"] }, currency: string) {
  const f = { ...NO_FLOWS, ...r.flows };
  const m = f.monthly ? `, ${f.monthly > 0 ? "+" : "−"}${money(Math.abs(f.monthly), currency)} a month${f.growth ? ` (+${(f.growth * 100).toFixed(1)}%/yr)` : ""}` : "";
  return `${money(startCapital(f), currency)}${f.lots?.length ? " depot" : ""}${m}`;
}

function Comparison({ ev, currency }: { ev: NonNullable<State["evaluation"]>; currency: string }) {
  const compare = use((s) => s.compare);
  const run = use((s) => s.run);
  const assets = use(loadedAssets);
  const pinned = new Set(compare.map((c) => c.name));
  const rows = ev.compared ?? [];
  const bh = returnIfSold(ev.dates, { ...NO_FLOWS, ...run.flows }, ev.benchmark.liquidation_value);
  const vsBh = (liq: number | null, flows: Flows) => {
    const r = returnIfSold(ev.dates, flows, liq);
    return r === null || bh === null ? null : r - bh;
  };
  const pts = (d: number | null) => (d === null ? "n/a" : `${d > 0 ? "+" : "−"}${Math.abs(d * 100).toFixed(1)} pts`);
  return (
    <div className="card pad">
      <div className="row between">
        <h2>Compare</h2>
        <div className="row tight">
          <button onClick={() => call("compare_add", {})}>Pin this rule</button>
          {assets
            .filter((a) => !pinned.has(`Buy and hold ${a}`))
            .map((a) => (
              <button key={a} className="link" onClick={() => call("compare_add", { asset: a })}>
                + buy and hold {a}
              </button>
            ))}
        </div>
      </div>
      <Problem tool="compare_add" />
      {ev.compared?.some((c) => c.error) && <p className="muted small">A pinned rule that does not run is kept; fix it with “open”.</p>}
      {!rows.length ? (
        <p className="muted small">
          Pin a rule to keep it on the chart above, with the money it was pinned with (start, monthly amount) and on the current window. Then change the rule or the
          money and compare.
        </p>
      ) : (
        <div className="scroll-x">
          <table>
            <thead>
              <tr>
                <th>Rule</th>
                <th>Money</th>
                <th title="Money-weighted, everything sold at the end and all tax paid">Return a year, all tax paid</th>
                <th>Max drawdown</th>
                <th>Lowest value</th>
                <th>Value if sold</th>
                <th>Tax paid</th>
                <th title="Downside-only Sharpe">Sortino</th>
                <th title="Return a year over the max drawdown">Calmar</th>
                <th title={`Return a year, all tax paid, minus that of buy and hold ${ev.benchmark_asset} with the current money`}>vs buy and hold</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {[
                { name: "Current rule", color: "--strategy", flows: { ...NO_FLOWS, ...run.flows }, r: ev.strategy },
                { name: `Buy and hold ${ev.benchmark_asset}`, color: "--bench", flows: { ...NO_FLOWS, ...run.flows }, r: ev.benchmark },
              ].map(({ name, color, flows, r }) => (
                <tr key={name}>
                  <td>
                    <span className="dot" style={{ background: `var(${color})` }} /> {name}
                  </td>
                  <td className="small">{moneyText({ flows }, currency)}</td>
                  <td>{pct(returnIfSold(ev.dates, flows, r.liquidation_value))}</td>
                  <td className="neg">{pct(r.metrics.max_drawdown)}</td>
                  <td>{money(lowest(r.equity), currency)}</td>
                  <td>{money(r.liquidation_value, currency)}</td>
                  <td>{money(r.total_tax, currency)}</td>
                  <td>{r.metrics.sortino?.toFixed(2) ?? "n/a"}</td>
                  <td>{r.metrics.calmar?.toFixed(2) ?? "n/a"}</td>
                  <td className={signed(vsBh(r.liquidation_value, flows))}>{r === ev.benchmark ? "" : pts(vsBh(r.liquidation_value, flows))}</td>
                  <td />
                </tr>
              ))}
              {rows.map((c, i) => (
                <tr key={c.name}>
                  <td>
                    <span className="dot" style={{ background: `var(${PIN[i % PIN.length]})` }} /> {c.name}
                    {c.error && <div className="error small">does not run: {c.error}</div>}
                  </td>
                  <td className="small">{moneyText({ flows: c.flows }, currency)}</td>
                  <td>{pct(returnIfSold(ev.dates, c.flows, c.liquidation_value))}</td>
                  <td className="neg">{pct(c.metrics.max_drawdown)}</td>
                  <td>{money(lowest(c.equity), currency)}</td>
                  <td>{money(c.liquidation_value, currency)}</td>
                  <td>{money(c.total_tax, currency)}</td>
                  <td>{c.metrics.sortino?.toFixed(2) ?? "n/a"}</td>
                  <td>{c.metrics.calmar?.toFixed(2) ?? "n/a"}</td>
                  <td className={signed(vsBh(c.liquidation_value, c.flows))}>{pts(vsBh(c.liquidation_value, c.flows))}</td>
                  <td className="row tight">
                    <button className="link" onClick={() => call("compare_open", { name: c.name })}>
                      open
                    </button>
                    <button className="link" aria-label={`Unpin ${c.name}`} onClick={() => call("compare_remove", { name: c.name })}>
                      unpin
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

function LibraryCard() {
  const lib = use((s) => s.library);
  const series = use((s) => s.series);
  const [name, setName] = useState("");
  const fmtPct = (x: number | null | undefined) => (x === null || x === undefined ? "n/a" : `${(x * 100).toFixed(1)}%`);
  return (
    <section>
      <h2>Saved strategies</h2>
      <p className="muted small">The Plan's phases hold these. Saving keeps what the test bench and the search test showed.</p>
      <div className="row tight">
        <input aria-label="Name to save the rule as" placeholder="Name" value={name} onChange={(e) => setName(e.target.value)} />
        <button disabled={!name.trim() || !series} onClick={() => call("save_strategy", { name: name.trim() }).then((ok) => ok && setName(""))}>
          Save rule
        </button>
      </div>
      <Problem tool="save_strategy" />
      {lib.length > 0 && (
        <ul className="plain">
          {lib.map((e) => (
            <li key={e.name} className="row between">
              <span title={`${e.data}, saved ${e.saved.slice(0, 10)}`}>
                {e.name}
                <span className="muted small">
                  {e.checks.holdout &&
                    (e.checks.holdout.all_tax !== undefined
                      ? ` · holdout ${fmtPct(e.checks.holdout.all_tax)} a year all tax paid vs ${e.checks.holdout.benchmark} ${fmtPct(e.checks.holdout.benchmark_all_tax ?? null)}`
                      : ` · holdout CAGR ${fmtPct(e.checks.holdout.cagr ?? null)} vs ${e.checks.holdout.benchmark} ${fmtPct(e.checks.holdout.benchmark_cagr ?? null)}`)}
                  {e.checks.cpcv && ` · search test ${e.checks.cpcv.beat}/${e.checks.cpcv.of}`}
                </span>
              </span>
              <span className="row tight">
                <button className="link" onClick={() => call("load_strategy", { name: e.name })}>
                  open
                </button>
                <button className="link" aria-label={`Delete ${e.name}`} onClick={() => call("delete_strategy", { name: e.name })}>
                  delete
                </button>
              </span>
            </li>
          ))}
        </ul>
      )}
      <Problem tool="load_strategy" />
      <div className="row tight">
        <button className="link" disabled={!lib.length} onClick={() => saveCsv(exportLibrary(), "quantifynance_strategies", "application/json", "json")}>
          Export
        </button>
        <FileDrop accept=".json,application/json" label="Import saved strategies" onText={(json) => call("import_strategies", { json })}>
          Import a strategies file
        </FileDrop>
      </div>
      <Problem tool="import_strategies" />
    </section>
  );
}

/** The charted values as CSV, and everything needed to run it again as JSON. */
function Export({ ev }: { ev: NonNullable<State["evaluation"]> }) {
  const s = store.getState;
  const csv = () => {
    const cols = [["strategy", ev.strategy.equity], [`buy_and_hold_${ev.benchmark_asset}`, ev.benchmark.equity], ...(ev.compared ?? []).map((c) => [c.name, c.equity] as const)] as const;
    const head = ["date", ...cols.map(([n]) => `"${n.replace(/"/g, "'")}"`)].join(",");
    const rows = ev.dates.map((d, i) => [d, ...cols.map(([, v]) => v[i] ?? "")].join(","));
    saveCsv([head, ...rows].join("\n"), "quantifynance_evaluation");
  };
  const json = () => {
    const st = s();
    const spec = {
      app: "Quantifynance",
      saved: new Date().toISOString(),
      data: st.series && { name: st.series.name, assets: st.series.info.assets, first: st.series.info.first, last: st.series.info.last, currency: st.series.currency },
      strategy: st.strategy,
      run: st.run,
      compare: st.compare,
      figures: { strategy: ev.strategy.metrics, liquidation_value: ev.strategy.liquidation_value, total_tax: ev.strategy.total_tax },
    };
    saveCsv(JSON.stringify(spec, null, 2), "quantifynance_run", "application/json", "json");
  };
  return (
    <p className="muted small row tight">
      Export:{" "}
      <button className="link" onClick={csv}>
        values over time (CSV)
      </button>
      <button className="link" onClick={json}>
        rule, settings and figures (JSON)
      </button>
      <span>The values are on the charted days (thinned to about 1,000).</span>
    </p>
  );
}

/** Shown wherever results depend on the run: an advanced date window confines the whole bench. */
function WindowBanner() {
  const run = use((s) => s.run);
  const info = use((s) => s.series?.info);
  if (!run.start && !run.end) return null;
  return (
    <p className="banner" role="status">
      Restricted to {run.start ?? info?.first} – {run.end ?? info?.last}; periods outside not tested.{" "}
      <button className="link" onClick={() => call("set_run", { advanced: null })}>
        Use all data
      </button>
    </p>
  );
}

function KpiCells({ k }: { k: BenchKpis }) {
  return (
    <>
      <td className={signed(k.all_tax)}>{pct(k.all_tax)}</td>
      <td className={signed(k.cagr)}>{pct(k.cagr)}</td>
      <td>{k.sharpe?.toFixed(2) ?? "n/a"}</td>
      <td className="neg">{pct(k.max_drawdown)}</td>
      <td>{k.calmar?.toFixed(2) ?? "n/a"}</td>
    </>
  );
}

const KPI_HEAD = (
  <>
    <th title="Yearly return of the value if everything is sold at the end, all tax paid">All-tax return</th>
    <th>CAGR</th>
    <th>Sharpe</th>
    <th>Max drawdown</th>
    <th>Calmar</th>
  </>
);

function DistRow({ name, d, fmt }: { name: string; d: Dist; fmt: (v: number | null) => string }) {
  return (
    <tr>
      <td>{name}</td>
      <td>{fmt(d.median)}</td>
      <td>{fmt(d.p25)}</td>
      <td>{fmt(d.p10)}</td>
      <td>{fmt(d.worst)}</td>
      <td>{pct(d.share_losing, 0)}</td>
      <td>{d.n}</td>
    </tr>
  );
}

/** Every part of the test bench as tables; figures only, the user judges. */
export function BenchCard({ report, running, error, origin }: { report: BenchReport | null; running?: boolean; error?: string; origin?: ReturnType<typeof searchOrigin> }) {
  if (!report)
    return (
      <section className="card pad" aria-label="Test bench">
        <h2>Test bench</h2>
        {error ? (
          <p className="error" role="alert">
            {error}
          </p>
        ) : (
          <p className="muted small">{running ? "Running the rule through the test bench…" : "The test bench runs after the evaluation."}</p>
        )}
      </section>
    );
  const r = report;
  const fmt = goalFmt(r.objective);
  return (
    <section className="card pad bench" aria-label="Test bench">
      <h2>Test bench{running ? <span className="muted small"> · updating…</span> : null}</h2>
      <p className="muted small">
        {r.from} to {r.to}, after tax, next to buy and hold {r.benchmark}. The {GOALS[r.objective]} is spread over many runs below; no verdict, you judge.
      </p>
      <h3>Held-out years (from {r.split})</h3>
      <div className="scroll-x">
        <table>
          <thead>
            <tr>
              <th />
              {KPI_HEAD}
            </tr>
          </thead>
          <tbody>
            <tr>
              <td>Rule</td>
              <KpiCells k={r.holdout.strategy} />
            </tr>
            <tr>
              <td>Buy and hold {r.benchmark}</td>
              <KpiCells k={r.holdout.benchmark} />
            </tr>
          </tbody>
        </table>
      </div>
      <h3>The training years period by period</h3>
      <p className="muted small">
        The same rule in equal slices of the training years. It shows whether the rule did well throughout or only in a few years. A rule a search found has
        seen these years, so this is no test on new data: that is the test years above, and "Test the search itself", which searches again before each test.
      </p>
      <div className="scroll-x">
        <table>
          <thead>
            <tr>
              <th>Period</th>
              <th>Rule, all-tax</th>
              <th>Buy and hold, all-tax</th>
              <th>Rule, drawdown</th>
              <th>Buy and hold, drawdown</th>
            </tr>
          </thead>
          <tbody>
            {r.periods.map((p) => (
              <tr key={p.from}>
                <td>
                  {p.from} – {p.to}
                </td>
                <td className={signed(p.strategy.all_tax)}>{pct(p.strategy.all_tax)}</td>
                <td className={signed(p.benchmark.all_tax)}>{pct(p.benchmark.all_tax)}</td>
                <td className="neg">{pct(p.strategy.max_drawdown)}</td>
                <td className="neg">{pct(p.benchmark.max_drawdown)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <h3>{GOALS[r.objective]} over many runs</h3>
      <p className="muted small">
        These runs, the synthetic histories and the crises below cover every year, the training years included. They show how robust a rule is; for a rule a
        search found, only the test years and "Test the search itself" show data it never saw.
      </p>
      <div className="scroll-x">
        <table>
          <thead>
            <tr>
              <th>Runs</th>
              <th>Median</th>
              <th>P25</th>
              <th>P10</th>
              <th>Worst</th>
              <th>Below 0</th>
              <th>n</th>
            </tr>
          </thead>
          <tbody>
            <DistRow name={`Every start date, ${r.horizon_years} years each`} d={r.starts} fmt={fmt} />
            <DistRow name="Resampled histories" d={r.boot} fmt={fmt} />
            {r.synthetic.map(([name, d]) => (
              <DistRow key={name} name={`Synthetic: ${name}`} d={d} fmt={fmt} />
            ))}
          </tbody>
        </table>
      </div>
      <h3>Crises of {r.benchmark} (falls deeper than 20 %)</h3>
      {r.crises.length ? (
        <div className="scroll-x">
          <table>
            <thead>
              <tr>
                <th>Crisis</th>
                <th>Peak – low – recovered</th>
                <th>Fall</th>
                <th>Rule, drawdown</th>
                <th>Rule, return</th>
                <th>Buy and hold, drawdown</th>
                <th>Buy and hold, return</th>
              </tr>
            </thead>
            <tbody>
              {r.crises.map((c) => (
                <tr key={c.peak}>
                  <td>{c.name ?? "unnamed"}</td>
                  <td>
                    {c.peak} – {c.trough} – {c.recovery ?? "not yet"}
                  </td>
                  <td className="neg">{pct(c.depth, 0)}</td>
                  <td className="neg">{pct(c.strategy_drawdown)}</td>
                  <td className={signed(c.strategy_return)}>{pct(c.strategy_return)}</td>
                  <td className="neg">{pct(c.benchmark_drawdown)}</td>
                  <td className={signed(c.benchmark_return)}>{pct(c.benchmark_return)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        <p className="muted small">None in the window.</p>
      )}
      <h3>Sensitivity, whole window</h3>
      <div className="scroll-x">
        <table>
          <thead>
            <tr>
              <th>Rule</th>
              {KPI_HEAD}
            </tr>
          </thead>
          <tbody>
            {r.sensitivity.map(([name, k]) => (
              <tr key={name}>
                <td>{name}</td>
                <KpiCells k={k} />
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {origin ? (
        <p className="muted small">
          Deflated Sharpe: <b>{origin.deflated_sharpe?.toFixed(2) ?? "n/a"}</b> counting the {origin.trials} rules the search tried before picking this one (its best; above 0.95 is
          convincing). Taken as if it were the only rule ever tried: {r.deflated_sharpe?.toFixed(2) ?? "n/a"}, which overstates a found rule.
        </p>
      ) : (
        <p className="muted small">
          Deflated Sharpe on the whole window: {r.deflated_sharpe?.toFixed(2) ?? "n/a"} (the chance the Sharpe ratio is above 0 and not noise, as if this were the only rule
          tried; every rule you tried by hand counts too).
        </p>
      )}
    </section>
  );
}

/** The held-out years first: the only part of the window no search and no tuning on it has seen. */
/** The days of the window [from, to] every asset of the rule and the benchmark has a price: what resampled histories draw from. */
function sharedYears(s: State, benchmark: string, from: string, to: string): string {
  const p = s.prices;
  if (!p) return "";
  const names = new Set([...strategyAssets(s.strategy.root), benchmark]);
  let first = from;
  let last = to;
  let latest = "";
  for (const c of p.columns) {
    if (!names.has(c.name)) continue;
    const priced = p.dates.filter((_, i) => c.values[i] !== null);
    if (!priced.length) continue;
    if (priced[0] > first) [first, latest] = [priced[0], c.name];
    if (priced.at(-1)! < last) last = priced.at(-1)!;
  }
  if (last <= first) return "";
  return latest ? `${first} to ${last} (${latest} has prices only from then)` : `${first} to ${last}, the whole window`;
}

/** The window split into the years a search learns on and the years that judge it, to scale. */
function SplitBar({ from, split, to, benchmark }: { from: string; split: string; to: string; benchmark: string }) {
  const shared = use((s) => sharedYears(s, benchmark, from, to));
  const t = (d: string) => Date.parse(d);
  const share = (t(split) - t(from)) / Math.max(1, t(to) - t(from));
  const y = (d: string) => d.slice(0, 4);
  return (
    <figure className="split" aria-label={`Training years ${from} to ${split}, test years ${split} to ${to}`}>
      <div className="split-bar">
        <div className="train" style={{ flexGrow: share }}>
          <b>Training years</b> {y(from)}–{y(split)}
          <span>a search tries its rules here</span>
        </div>
        <div className="test" style={{ flexGrow: 1 - share }}>
          <b>Test years</b> {y(split)}–{y(to)}
          <span>no search looks here</span>
        </div>
      </div>
      <figcaption className="muted small">
        A rule is run on all years. A search for rules or numbers only sees the training years, so the best it finds looks good there by construction; the test years
        show what it is worth on years it never saw. That is why they come first below.
        {shared && ` Resampled and synthetic histories draw only from the days all of the rule's assets have prices: ${shared}.`}
      </figcaption>
    </figure>
  );
}

function TestYears({ asset }: { asset: string }) {
  const r = use((s) => s.bench?.report);
  if (!r) return null;
  const st = r.holdout.strategy;
  const bh = r.holdout.benchmark;
  const rows: [string, string, number | null, number | null, boolean?][] = [
    ["All-tax return a year", "Money-weighted, everything sold at the end", st.all_tax, bh.all_tax],
    ["Growth a year after tax", "Growth a year of the value after the tax paid along the way", st.cagr, bh.cagr],
    ["Deepest fall", "Largest fall from a high in the test years", st.max_drawdown, bh.max_drawdown, true],
  ];
  return (
    <section aria-label="Test years">
      <SplitBar from={r.from} split={r.split} to={r.to} benchmark={r.benchmark} />
      <h2 title="The last years of the window, held out: a search never sees them, so they are the fair test of a rule it found">
        Test years <span className="muted small">from {r.split}, never seen by a search</span>
      </h2>
      <div className="kpis">
        {rows.map(([name, help, a, b, bad]) => (
          <div className="card kpi" key={name} title={help}>
            <span className="muted small">
              {name} <span aria-hidden>ⓘ</span>
            </span>
            <span className={`v${bad ? " neg" : ""}`}>{pct(a)}</span>
            <span className="muted small">
              B&amp;H {r.benchmark || asset} {pct(b)}
            </span>
          </div>
        ))}
      </div>
    </section>
  );
}

/** The bench's rolling starts as a fan: what 100 became, year by year, had you started on any of them. */
function StartFan() {
  const r = use((s) => s.bench?.report ?? null);
  const fan = r?.fan;
  const lines = useMemo<Line[]>(() => {
    if (!fan) return [];
    const none = "rgba(0,0,0,0)";
    return [
      { label: "Best start", color: none, values: fan.best },
      { label: "Worst start", color: none, values: fan.worst },
      { label: "P75", color: none, values: fan.p75 },
      { label: "P25", color: none, values: fan.p25 },
      { label: `Buy and hold ${r!.benchmark}, median`, color: "--bench", values: fan.benchmark_median, dash: true },
      { label: "Median", color: "--strategy", values: fan.median, width: 2 },
    ];
  }, [fan, r]);
  const bands = useMemo(
    () => [
      { upper: 0, lower: 1, fill: "rgba(90,169,255,0.12)" },
      { upper: 2, lower: 3, fill: "rgba(90,169,255,0.26)" },
    ],
    [],
  );
  if (!r || !fan || fan.n < 2) return null;
  const y = fan.years.at(-1)!;
  const end = (v: number[]) => v.at(-1)!;
  const a = (v: number) => pct((v / 100) ** (1 / y) - 1, 1);
  const tile = (name: string, v: number, help: string) => (
    <div className="card kpi" title={help}>
      <span className="muted small">{name}</span>
      <span className="v">{Math.round(v)}</span>
      <span className="muted small">{a(v)} a year</span>
    </div>
  );
  return (
    <section className="card chart-card" aria-label="From every start date">
      <h2>Had you started on another day</h2>
      <p className="muted small">
        100 put into the rule on each of {fan.n} start dates from {r.from}, one a year, and what it grew to over the next {Math.round(y)} years. The worst and the best
        start are the outer edge, the middle half of the starts the dark band. The starts overlap, so they are fewer independent tries than they look.
      </p>
      <div className="kpis">
        {tile("Worst start", end(fan.worst), "The start date that went worst")}
        {tile("Bad quarter", end(fan.p25), "A quarter of the starts ended lower")}
        {tile("Median", end(fan.median), "Half of the starts ended lower, half higher")}
        {tile("Good quarter", end(fan.p75), "A quarter of the starts ended higher")}
        {tile("Best start", end(fan.best), "The start date that went best")}
        {tile(`Buy and hold, median`, end(fan.benchmark_median), `Buy and hold ${r.benchmark} from the same starts`)}
      </div>
      <div className="legend-row">
        <span>
          <span className="dot" style={{ background: "var(--strategy)" }} /> Rule: median, middle half, worst to best start
        </span>
        <span>
          <span className="dot" style={{ background: "var(--bench)" }} /> Buy and hold {r.benchmark}, median
        </span>
        <span className="muted">growth of 100, before the tax still owed on a final sale, log scale</span>
      </div>
      <LineChart dates={[]} years={fan.years} lines={lines} bands={bands} height={260} log={false} format={(n) => (n === null ? "" : `${Math.round(n)}`)} label={`What 100 became over ${Math.round(y)} years from each of ${fan.n} start dates`} />
    </section>
  );
}

function CurrentBench() {
  const b = use((s) => s.bench);
  // Primitives: a selector returning a fresh object would re-render forever.
  const trials = use((s) => searchOrigin(s)?.trials ?? null);
  const deflated = use((s) => searchOrigin(s)?.deflated_sharpe ?? null);
  const origin = trials === null ? null : { trials, deflated_sharpe: deflated };
  return <BenchCard report={b?.report ?? null} running={b?.running} error={b?.error} origin={origin} />;
}

function EvaluationView() {
  const ev = use((s) => s.evaluation);
  const busy = use((s) => s.busy);
  const series = use((s) => s.series);
  const run = use((s) => s.run);
  const error = use((s) => s.errors.backtest);
  const currency = series?.currency ?? "EUR";
  const asset = ev?.benchmark_asset ?? "";
  // In today's money: every value divided by the price level since the start.
  const [real, setReal] = useState<number | null>(null);
  const lines = useMemo<Line[]>(() => {
    if (!ev) return [];
    const t0 = Date.parse(ev.dates[0]);
    const r = (v: (number | null)[]) => (real === null ? v : v.map((x, i) => (x === null ? null : x / (1 + real) ** ((Date.parse(ev.dates[i]) - t0) / (365.25 * 86_400_000)))));
    const p = (v: (number | null)[]) => positive(r(v));
    return [
      { label: `Buy and hold ${asset}`, color: "--bench", values: p(ev.benchmark.equity) },
      ...(ev.compared ?? []).map((c, i) => ({ label: c.name, color: PIN[i % PIN.length], values: p(c.equity), dash: true })),
      ...(run.flows?.monthly ? [{ label: "Money paid in, net", color: "--muted", values: p(paidOverTime({ ...NO_FLOWS, ...run.flows }, ev.dates)), width: 1, dash: true }] : []),
      { label: "Strategy", color: "--strategy", values: p(ev.strategy.equity), width: 2 },
    ];
  }, [ev, asset, run.flows, real]);
  const split = use((s) => s.bench?.report?.split ?? null);
  const marks = useMemo(() => [...(ev?.marks ?? []), ...(split ? [{ date: split, label: "Test years from here" }] : [])], [ev, split]);
  const dd = useMemo<Line[]>(
    () =>
      ev
        ? [
            { label: `Buy and hold ${asset}`, color: "--bench", values: ev.benchmark.drawdown, width: 1, fill: "rgba(240,165,72,0.15)" },
            { label: "Strategy", color: "--strategy", values: ev.strategy.drawdown, width: 1, fill: "rgba(90,169,255,0.22)" },
          ]
        : [],
    [ev, asset],
  );
  if (!ev)
    return (
      <div className="empty">
        <WindowBanner />
        {error ? (
          <p className="error" role="alert">
            {error}
          </p>
        ) : (
          <p className="muted">{busy === "backtest" ? "Running…" : series ? "Build a rule on the left: it runs by itself." : "Load price data first (Data)."}</p>
        )}
      </div>
    );
  const f = { ...NO_FLOWS, ...run.flows };
  const hasFlows = f.monthly !== 0 || !!f.dated?.length;
  const paid = paidFlows(f, ev.dates);
  const out = ranOut(ev.dates, ev.strategy.equity);
  return (
    <>
      {error && (
        <p className="error" role="alert">
          {error} The figures below are from the last run that worked.
        </p>
      )}
      <WindowBanner />
      <LastChange />
      {out && (
        <p className="error" role="alert">
          The money ran out on {out}: the withdrawals were more than this rule could pay. Lower them, or use “Find the highest withdrawal”.
        </p>
      )}
      <TestYears asset={asset} />
      <h2 title="A rule found or tuned on this data looks best here; judge it by the test years above">
        Whole window <span className="muted small">with the training years</span>
      </h2>
      <Kpis st={ev.strategy} bh={ev.benchmark} prev={ev.previous} currency={currency} flows={hasFlows} dates={ev.dates} run={run} />
      <p className="muted small">
        {money(startCapital(f), currency)} at the start{f.lots?.length ? " (your depot's lots, their untaxed gains taxed when sold)" : ""}
        {paid.in > startCapital(f) + 0.5 ? `, ${money(paid.in - startCapital(f), currency)} saved on top` : ""}
        {paid.out > 0 ? `, ${money(paid.out, currency)} withdrawn` : ""}, {ev.dates[0]} to {ev.dates.at(-1)}. Buy and hold gets the same money.
        {busy === "backtest" ? " Updating…" : ""}
      </p>
      <div className="card chart-card">
        <div className="legend-row">
          <span>
            <span className="dot" style={{ background: "var(--strategy)" }} /> Strategy
          </span>
          <span>
            <span className="dot" style={{ background: "var(--bench)" }} /> Buy and hold {asset}
          </span>
          {(ev.compared ?? []).map((c, i) => (
            <span key={c.name}>
              <span className="dot" style={{ background: `var(${PIN[i % PIN.length]})` }} /> {c.name}
            </span>
          ))}
          {run.flows?.monthly ? (
            <span>
              <span className="dot" style={{ background: "var(--muted)" }} /> Money paid in, net
            </span>
          ) : null}
          <label className="small">
            <input type="checkbox" checked={real !== null} onChange={(e) => setReal(e.target.checked ? (f.growth > 0 ? f.growth : 0.02) : null)} /> in today’s money
            {real !== null && (
              <>
                {" "}
                at <input aria-label="Inflation a year" type="number" min={0} max={20} step={0.5} value={Math.round(real * 1000) / 10} onChange={(e) => setReal(Number(e.target.value) / 100)} />% inflation
              </>
            )}
          </label>
          <span className="muted">
            value after tax{real !== null ? `, in ${ev.dates[0].slice(0, 4)} money` : ""}, log scale · {ev.strategy.n_trades} trades · volatility {pct(ev.strategy.volatility, 0)} · best 12 months {pct(ev.strategy.best_12m, 0)}, worst{" "}
            {pct(ev.strategy.worst_12m, 0)}
          </span>
        </div>
        <LineChart dates={ev.dates} lines={lines} height={280} markers={marks} label="Value after tax of the strategy, of buy and hold and of the pinned rules" />
        <h2 className="pad-top">Drawdown</h2>
        <LineChart dates={ev.dates} lines={dd} height={120} log={false} format={ddFmt} label="Drawdowns of the strategy and of buy and hold" />
      </div>
      <StartFan />
      <Futures currency={currency} asset={asset} />
      <CurrentBench />
      <RiskAndRealMoney ev={ev} asset={asset} currency={currency} />
      <Comparison ev={ev} currency={currency} />
      <Export ev={ev} />
      <Years st={ev.strategy} bh={ev.benchmark} />
      <MoneyYears st={ev.strategy} currency={currency} />
      <Trades st={ev.strategy} currency={currency} />
      <Rolling st={ev.strategy} bh={ev.benchmark} asset={asset} />
    </>
  );
}

/** Today's money, risk against buy and hold, tail risk of a day and the volatility over time. */
function RiskAndRealMoney({ ev, asset, currency }: { ev: NonNullable<State["evaluation"]>; asset: string; currency: string }) {
  const st = ev.strategy;
  const bh = ev.benchmark;
  const vol = useMemo<Line[]>(
    () => [
      { label: `Buy and hold ${asset}`, color: "--bench", values: bh.rolling_vol ?? [], width: 1 },
      { label: "Strategy", color: "--strategy", values: st.rolling_vol ?? [], width: 2 },
    ],
    [st, bh, asset],
  );
  if (!st.real) return null;
  const rel = ev.relative;
  const inflation = ((ev.inflation ?? 0.02) * 100).toFixed(1);
  const num = (x: number | null | undefined) => (x === null || x === undefined ? "n/a" : x.toFixed(2));
  const rows: [string, string, string, string][] = [
    [`Value if sold, at ${ev.dates[0].slice(0, 4)} prices`, `The value if sold divided by ${inflation}% inflation a year (the yearly rise of your monthly amounts, else 2%).`, money(st.real.liquidation_value, currency), money(bh.real?.liquidation_value, currency)],
    ["Real return a year", `Time-weighted growth a year after the tax paid on the way, less ${inflation}% inflation.`, pct(st.real.cagr), pct(bh.real?.cagr)],
    ["Worst day in 20 (VaR 95%)", "Historical: on 1 day in 20 the value fell by at least this much.", pct(st.var_95), pct(bh.var_95)],
    ["Average of those days (CVaR 95%)", "Historical expected shortfall: the mean fall on the worst 5% of days.", pct(st.cvar_95), pct(bh.cvar_95)],
  ];
  const relRows: [string, string, string][] = rel
    ? [
        ["Beta", `How much the strategy moves when buy and hold ${asset} moves 1%.`, num(rel.beta)],
        ["Alpha a year", "Return a year not explained by beta × buy and hold (before the cash rate).", pct(rel.alpha)],
        ["Tracking error", "Volatility of the daily difference to buy and hold, a year.", pct(rel.tracking_error)],
        ["Information ratio", "Mean difference to buy and hold a year over the tracking error.", num(rel.information_ratio)],
      ]
    : [];
  return (
    <div className="card pad">
      <h2>In today's money and risk</h2>
      <div className="scroll-x">
        <table>
          <thead>
            <tr>
              <th />
              <th>Strategy</th>
              <th>Buy and hold {asset}</th>
            </tr>
          </thead>
          <tbody>
            {rows.map(([name, help, a, b]) => (
              <tr key={name} title={help}>
                <td>{name} ⓘ</td>
                <td>{a}</td>
                <td>{b}</td>
              </tr>
            ))}
            {relRows.map(([name, help, a]) => (
              <tr key={name} title={help}>
                <td>{name} ⓘ</td>
                <td>{a}</td>
                <td className="muted">against it</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {st.rolling_vol?.some((x) => x !== null) && (
        <>
          <h2 className="pad-top">Volatility over the year before</h2>
          <LineChart dates={ev.dates} lines={vol} height={120} log={false} format={(n) => (n === null ? "" : `${Math.round(n * 100)}%`)} label="Volatility of the strategy and of buy and hold over the year before each day" />
        </>
      )}
    </div>
  );
}

const GOALS: Record<Objective, string> = { cagr: "CAGR", sharpe: "Sharpe", calmar: "Calmar" };
const AGGREGATES: Record<Aggregate, string> = { median: "the typical run", p25: "a bad run (P25)", p10: "a very bad run (P10)", worst: "the worst run" };
const goalFmt = (o: Objective) => (v: number | null | undefined) => (o === "cagr" ? pct(v) : v === null || v === undefined ? "n/a" : v.toFixed(2));

function Results() {
  const gp = use((s) => s.gp);
  const active = use((s) => s.candidate);
  if (gp.status === "idle") return <p className="muted empty">Set up the search in the left panel and press Start search. The Pareto front appears here.</p>;
  if (gp.status === "running") {
    const last = gp.history.at(-1);
    return (
      <p className="muted empty" aria-live="polite">
        Searching… {last ? `generation ${last.generation}, ${last.evaluated} trees, best on training ${pct(last.best)}` : "starting"}
      </p>
    );
  }
  if (gp.status !== "done") return <p className={gp.status === "error" ? "error" : "muted"}>{gp.status === "error" ? gp.message : "The search was stopped."}</p>;
  const open = (i: number) => call("open_candidate", { index: i });
  const obj = gp.args?.objective ?? "cagr";
  const fmt = goalFmt(obj);
  const what = (i: number) => (gp.template ? filled(gp.template.root, gp.candidates[i].strategy.root).join("; ") : describeRule(gp.candidates[i].strategy.root));
  // Rules that read the same (they differ only in what the figures can't see) are listed once.
  const seen = new Set<string>();
  const rows = gp.candidates.map((_, i) => i).filter((i) => !seen.has(what(i)) && seen.add(what(i)));
  const best = rows.reduce((b, i) => ((gp.candidates[i].objective ?? -Infinity) > (gp.candidates[b].objective ?? -Infinity) ? i : b), rows[0] ?? 0);
  return (
    <>
      <section className="card pad pareto-card">
        <h2>Best trade-offs found</h2>
        <p className="muted small">
          {gp.n_evaluated} rules tried{rows.length < gp.candidates.length ? `, ${gp.candidates.length - rows.length} that read the same as another left out` : ""}. Each one listed is not beaten on growth, drawdown and simplicity (box count) at once by any other; so a point that looks worse
          in the chart is simpler. The test years show how each held up on data the search never saw; choosing among them by the test result fits again, so
          prefer rules that do well in both.
          {gp.searches > 1 && ` These test years have now judged ${gp.searches} searches: picking the best of them fits the test years too.`} Deflated Sharpe of the
          best: {gp.deflated_sharpe?.toFixed(2) ?? "n/a"} (the chance its result is not luck from trying so many
          {gp.searches > 1 ? `, counting all ${gp.trials} rules of these searches` : ""}; above 0.95 is convincing). Each rule was scored on {gp.training_runs} training runs, judged by{" "}
          {AGGREGATES[gp.args?.aggregate ?? "p25"]}; test years from {gp.split}.
        </p>
        <p className="muted small">
          How much of it is luck, over the pick and {gp.overfit_trials ? gp.overfit_trials - 1 : "up to 500"} other distinct rules of every generation, on the training years cut
          into 16 blocks and halved every possible way: PBO {gp.pbo?.toFixed(2) ?? "n/a"} is how often the rule best on one half lands in the worse half of the others on the
          rest (near 0 is good; 0.5 means the ranking is chance). SPA p-value {gp.spa_pvalue?.toFixed(2) ?? "n/a"} is the chance that none of them truly beats buy and
          hold and the best only looks better (below 0.05 is convincing). PBO ranks by {gp.args?.objective === "sharpe" ? "the Sharpe ratio" : "growth"}, as the search did, SPA by
          growth over buy and hold; both on the training years before tax on a final sale, not by the search's spread over runs.
        </p>
        {gp.candidates.length > 0 && (
          <div className="best">
            <span>
              Best on the training years: <b>{what(best)}</b> · test years {pct(gp.candidates[best].holdout?.all_tax)} a year all tax paid, drawdown {pct(gp.candidates[best].holdout?.max_drawdown)}
              {gp.benchmarks.length > 0 && ` · same test years, buy and hold: ${gp.benchmarks.map((b) => `${b.name} ${pct(b.all_tax)}`).join(", ")}`}
            </span>
            <div className="row tight">
              <button
                className="primary"
                onClick={async () => {
                  if (await call("open_candidate", { index: best })) call("show_view", { view: "strategy", tab: "evaluation" });
                }}
              >
                Use it
              </button>
              {gp.template && <button onClick={() => call("set_strategy", { strategy: gp.template })}>Back to your rule with open parts</button>}
            </div>
          </div>
        )}
        <div className="pareto">
        <Scatter
          points={gp.candidates.map((c) => ({
            x: c.max_drawdown ?? 0,
            y: c.objective ?? 0,
            r: 4 + Math.min(8, c.nodes / 2),
            title: `${GOALS[obj]} ${fmt(c.objective)} on training, drawdown ${pct(c.max_drawdown)}, ${c.nodes} nodes`,
          }))}
          active={active}
          onPick={open}
          xLabel="max drawdown, training"
          yLabel={`${GOALS[obj]}, training`}
          yFormat={(v) => fmt(v)}
        />
        <div className="scroll-x">
          <table>
            <thead>
              <tr>
                <th>Rule</th>
                <th title="Yearly return on the test years if everything is sold at the end, all tax paid">Test, all tax a year</th>
                <th>Test drawdown</th>
                <th title="Over every start date in the data, the training years included: robustness, not a test">{GOALS[obj]}, start dates P25</th>
                <th title="Over resampled histories of all the data, the training years included: robustness, not a test">{GOALS[obj]}, resampled P25</th>
                <th>{GOALS[obj]}, training</th>
                <th>Drawdown, training</th>
                <th>Boxes</th>
                <th className="what">{gp.template ? "Found" : "What it does"}</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((i) => [gp.candidates[i], i] as const).map(([c, i]) => (
                <tr
                  key={i}
                  className={`clickable${i === active ? " active" : ""}`}
                  tabIndex={0}
                  onClick={() => open(i)}
                  onKeyDown={(e) => e.key === "Enter" && open(i)}
                >
                  <td>Rule {i + 1}</td>
                  <td className={signed(c.holdout?.all_tax)}>{pct(c.holdout?.all_tax)}</td>
                  <td className="neg">{pct(c.holdout?.max_drawdown)}</td>
                  <td>{fmt(c.starts_p25)}</td>
                  <td>{fmt(c.resampled_p25)}</td>
                  <td>{fmt(c.objective)}</td>
                  <td className="neg">{pct(c.max_drawdown)}</td>
                  <td>{c.nodes}</td>
                  <td className="small what">{what(i)}</td>
                </tr>
              ))}
              {gp.benchmarks.map((b) => (
                <tr key={b.name}>
                  <td>{b.name}</td>
                  <td className={signed(b.all_tax)}>{pct(b.all_tax)}</td>
                  <td className="neg">{pct(b.max_drawdown)}</td>
                  <td />
                  <td />
                  <td />
                  <td />
                  <td />
                  <td />
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        </div>
      </section>
      <SearchTest />
      {active === null ? <p className="muted empty">Click a point or a row to see that rule's full evaluation here.</p> : <EvaluationView />}
    </>
  );
}

/** The search itself tested by cross-validation: does the procedure, not one rule, hold up? */
function SearchTest() {
  const t = use((s) => s.searchTest);
  const running = t !== null && "done" in t;
  return (
    <section className="card pad" aria-label="Test of the search">
      <h2>Test the search itself</h2>
      <p className="muted small">
        Cuts the training years into six blocks. For every pair of blocks it runs the same search again on the other four and its best rule on the pair, which
        that search never saw. The tested blocks join into five complete histories, each out of sample throughout. Slow: fifteen whole searches.
      </p>
      <div className="row tight">
        <button disabled={running} onClick={() => call("test_search", {})}>
          {running ? `Testing the search… ${t.done} of ${t.of}` : "Test the search procedure"}
        </button>
      </div>
      <Problem tool="test_search" />
      {t !== null && "paths" in t && <PathTable r={t} />}
    </section>
  );
}

function PathTable({ r }: { r: CpcvResult }) {
  const names = r.paths[0]?.runs.map((x) => x.name) ?? [];
  const median = (k: number) => {
    const v = r.paths.map((p) => p.runs[k]?.cagr).filter((x): x is number => typeof x === "number").sort((a, b) => a - b);
    return v.length ? (v[(v.length - 1) >> 1] + v[v.length >> 1]) / 2 : null;
  };
  const beats = (k: number) => r.paths.filter((p) => (p.runs[0]?.cagr ?? -Infinity) > (p.runs[k]?.cagr ?? Infinity)).length;
  return (
    <>
      <div className="best">
        <span>
          Out of sample, the search's picks grew a median <b>{pct(median(0))}</b> a year
          {names.slice(1).map((n, i) => ` · ${n} ${pct(median(i + 1))} (picks ahead in ${beats(i + 1)} of ${r.paths.length})`).join("")}. This is what the search can be
          expected to deliver on years it has not seen, not the figures of one rule on the training years.
        </span>
      </div>
      <p className="muted small">
        {r.splits.length} searches on {r.groups - 2} of {r.groups} blocks of {r.from} to {r.to}. Each history runs, block by block, the pick of a search that did
        not see that block.
      </p>
      <div className="scroll-x">
        <table>
          <thead>
            <tr>
              <th>History</th>
              {names.map((n) => (
                <th key={n}>{n === "chosen" ? "Search's picks, CAGR" : `${n}, CAGR`}</th>
              ))}
              <th>Picks, Sharpe</th>
              <th>Picks, drawdown</th>
            </tr>
          </thead>
          <tbody>
            {r.paths.map((p) => (
              <tr key={p.path}>
                <td>{p.path + 1}</td>
                {p.runs.map((x) => (
                  <td key={x.name} className={signed(x.cagr)}>
                    {pct(x.cagr)}
                  </td>
                ))}
                <td>{p.runs[0]?.sharpe?.toFixed(2) ?? "n/a"}</td>
                <td className="neg">{pct(p.runs[0]?.max_drawdown)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  );
}

function RegionsView() {
  const gp = use((s) => s.gp);
  const [shapeAt, setShapeAt] = useState(0);
  const [ax, setAx] = useState<[number, number]>([0, 1]);
  const [curveAt, setCurveAt] = useState(0);
  const [mode, setMode] = useState<"best" | "mean">("best");
  const { archive, regions } = gp;
  if (!archive.points.length)
    return <p className="muted empty">Start a search: the regions that work (plateaus of its numbers, not single winners) appear here while it runs, and sharpen the longer it runs.</p>;
  const fmt = goalFmt(gp.args?.objective ?? "cagr");
  const r: ShapeRegion | undefined = regions[Math.min(shapeAt, regions.length - 1)];
  const shape = r?.shape ?? null;
  const nums = r?.numbers ?? [];
  const comp = r?.components[0];
  const [xa, ya] = [Math.min(ax[0], nums.length - 1), Math.min(ax[1], nums.length - 1)];
  const uniform = gp.args?.sampling === "uniform";
  const box = comp && nums.length > 1 && {
    x0: nums[xa] ? (comp.intervals[xa].lo - nums[xa].min) / (nums[xa].max - nums[xa].min || 1) : 0,
    x1: nums[xa] ? (comp.intervals[xa].hi - nums[xa].min) / (nums[xa].max - nums[xa].min || 1) : 1,
    y0: nums[ya] ? (comp.intervals[ya].lo - nums[ya].min) / (nums[ya].max - nums[ya].min || 1) : 0,
    y1: nums[ya] ? (comp.intervals[ya].hi - nums[ya].min) / (nums[ya].max - nums[ya].min || 1) : 1,
  };
  const ofShape = archive.points.map((p, i) => ({ p, i })).filter(({ p }) => p.shape === shape);
  const eras = gp.labels.map((l, i) => ({ l, i })).filter(({ l, i }) => i === 0 || l.startsWith("era"));
  const curve = shape !== null && nums.length ? curves(archive, shape, Math.min(curveAt, nums.length - 1), eras.map((e) => e.i), 16) : null;
  const ci = Math.min(curveAt, nums.length - 1);
  const colours = ["--strategy", "--bench", "--bool", "--good"];
  // The scatter shows the latest points (rendering thousands of circles stalls the page).
  const shown = archive.points.map((p, i) => ({ p, i, r: archive.robust[i] })).slice(-1500);
  const rs = shown.map((x) => x.r).filter((v): v is number => v !== null);
  const [rlo, rhi] = [Math.min(...rs), Math.max(...rs)];
  // The front of robust scores: no other point has both a better robust score and a smaller drawdown.
  const front = shown
    .map((x, k) => ({ ...x, k }))
    .filter((x) => x.r !== null && x.p.dd !== null)
    .sort((a, b) => (b.p.dd ?? 0) - (a.p.dd ?? 0))
    .reduce<{ k: number; r: number }[]>((acc, x) => (acc.length && (acc.at(-1)!.r >= (x.r as number)) ? acc : [...acc, { k: x.k, r: x.r as number }]), [])
    .map((x) => x.k);
  const holdout = (c: ShapeRegion["components"][number] | undefined) => {
    const h = c && gp.holdouts[JSON.stringify(c.centre)];
    return h === "running" ? "testing…" : h ? `${pct(h.all_tax)} · ${pct(h.max_drawdown)}` : "—";
  };
  const trials = gp.stage2.reduce((n, t) => n + t.trials, 0);
  const warn = noWinner(gp.pbo);
  const sens = r && shape !== null ? sensitivity(archive, r) : [];
  const topImportance = Math.max(0.01, ...sens.map((x) => x.importance));
  const sweep = gp.sweep && gp.sweep !== "running" && r && gp.sweep.shape === r.shape ? gp.sweep : null;
  const lines = sweep && r ? sweepLines(sweep, r) : [];
  return (
    <>
      {warn && (
        <p className="card pad warn" role="alert">
          {warn}
        </p>
      )}
      <section className="card pad">
        <h2>Regions that work</h2>
        <p className="muted small" aria-live="polite">
          {archive.points.length} trees evaluated in {gp.history.length} batches;{" "}
          {gp.stage === 2 ? `tuning the numbers of ${gp.stage2.length} shapes (${trials} trials), regions stable: ${gp.stage2.filter((t) => t.stable).length} of ${gp.stage2.length}` : "evolving shapes"}
          {gp.status === "running" ? "" : gp.status === "stopped" ? " · stopped, everything found so far is kept" : gp.status === "done" ? " · done" : ""}.{" "}
          {gp.status === "running" && (
            <button className="link small" onClick={() => call("stop_optimise", {})}>
              Stop
            </button>
          )}
        </p>
        <p className="muted small">
          A region is a connected set of settings whose robust score (the mean over its neighbours, within {r?.radius ? `${Math.round(r.radius * 100)} %` : "a tenth"} of each range) is within{" "}
          {r?.delta !== null && r?.delta !== undefined ? fmt(r.delta) : "a little"} of the best (the noise between neighbours, at least 0.5 pp); its centre is the suggested rule. Aim for the plateau, not the
          last tenth of a point. &ldquo;Every era&rdquo; checks the centre on each third of the training years. The test years of a stable region&apos;s centre are run once and only shown.
        </p>
        <div className="scroll-x regions">
          <table aria-label="Shapes and their regions">
            <thead>
              <tr>
                <th className="what">Shape</th>
                <th className="what">Region</th>
                <th title="Mean score of the centre's neighbours">Robust</th>
                <th title="The centre's own score on the training set">Score</th>
                <th>Drawdown</th>
                <th className="what" title="Whether the centre is within reach of the best in each era of the training years">Every era</th>
                <th title="All tax paid a year, and the drawdown, on the test years">Test years</th>
                <th>Trials</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {regions.map((x, i) => {
                const c = x.components[0];
                return (
                  <tr key={i} aria-selected={i === shapeAt} onClick={() => setShapeAt(i)}>
                    <td className="what">{c ? describeRule(c.centre.root) : "—"}</td>
                    <td className="what">
                      {c ? x.numbers.map((n, j) => interval(n, c.intervals[j].lo, c.intervals[j].hi)).join("; ") || "no numbers" : "—"}
                      {x.components.length > 1 ? ` (+${x.components.length - 1} more)` : ""}
                      {c && limitsText(x, c) && <div className="small warn-text">{limitsText(x, c)}</div>}
                    </td>
                    <td>{fmt(c?.robust ?? null)}</td>
                    <td>{fmt(c?.score ?? null)}</td>
                    <td>{pct(c?.dd)}</td>
                    <td className="what small">{c ? erasText(x, c, gp.labels, fmt) || "—" : "—"}</td>
                    <td>{holdout(c)}</td>
                    <td>
                      {x.trials}
                      {x.stable ? " · stable" : ""}
                    </td>
                    <td className="row tight">
                      <button onClick={(e) => (e.stopPropagation(), call("pin_region", { shape: i, region: 0 }))} disabled={!c}>
                        Pin
                      </button>
                      <button onClick={(e) => (e.stopPropagation(), c && call("set_strategy", { strategy: c.centre }))} disabled={!c}>
                        Open
                      </button>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      </section>
      {r && nums.length > 0 && shape !== null && (
        <section className="card pad">
          <h2>Shape {Math.min(shapeAt, regions.length - 1) + 1}: where it works</h2>
          {r.eras.length > 0 && (
            <p className="muted small">
              {r.every_era[0]
                ? `${(r.era_slack ?? 0) > 0 ? `No setting is within reach of each era's best (the eras disagree); the most even ones miss by up to ${fmt(r.era_slack ?? null)} more than the noise` : "Within reach of the best in every era"}: ${nums.map((n, j) => interval(n, r.every_era[0].intervals[j].lo, r.every_era[0].intervals[j].hi)).join("; ")}.`
                : "No setting is within reach of the best in each era."}
            </p>
          )}
          <div className="regions-grid">
            {nums.length > 1 && (
              <div>
                <div className="row tight small">
                  {[0, 1].map((k) => (
                    <select key={k} aria-label={k ? "Up" : "Across"} value={k ? ya : xa} onChange={(e) => setAx(k ? [xa, Number(e.target.value)] : [Number(e.target.value), ya])}>
                      {nums.map((n, j) => (
                        <option key={n.path} value={j}>
                          {n.name}
                        </option>
                      ))}
                    </select>
                  ))}
                  <button className="link small" onClick={() => setMode(mode === "best" ? "mean" : "best")}>
                    cells: {mode === "best" ? "best" : "mean"}
                  </button>
                </div>
                <Heatmap
                  label={`Robust score over ${nums[xa].name} and ${nums[ya].name}`}
                  cells={uniform ? cells(archive, shape, xa, ya, 20, mode) : undefined}
                  dots={uniform ? undefined : ofShape.map(({ p, i }) => ({ x: p.norm[xa], y: p.norm[ya], v: archive.robust[i] }))}
                  outline={box || undefined}
                  xLabel={nums[xa].name}
                  yLabel={nums[ya].name}
                  format={fmt}
                />
              </div>
            )}
            {curve && (
              <div>
                <select aria-label="Number on the curve" value={ci} onChange={(e) => setCurveAt(Number(e.target.value))}>
                  {nums.map((n, j) => (
                    <option key={n.path} value={j}>
                      {n.name}
                    </option>
                  ))}
                </select>
                <XYLines
                  label={`Score by ${nums[ci].name}, one line per era of the training years`}
                  x={curve.x}
                  lines={eras.map((e, k) => ({ label: e.l, color: colours[k % colours.length], values: curve.lines[k] }))}
                  band={comp ? [comp.intervals[ci].lo, comp.intervals[ci].hi] : undefined}
                  xLabel={nums[ci].name}
                  format={fmt}
                  xFormat={(v) => interval({ ...nums[ci], name: "" }, v, v).trim()}
                />
              </div>
            )}
          </div>
        </section>
      )}
      {r && sens.length > 0 && (
        <section className="card pad">
          <h2>What drives the result</h2>
          <p className="muted small">
            Per number of shape {Math.min(shapeAt, regions.length - 1) + 1}: how much of the score&apos;s spread it explains alone (importance), and where the score stays within {fmt(r.delta)} of its best (flat), overall
            and in every era, averaged over every setting the search tried. Click a row for its curve above.
            {uniform ? "" : " The search sampled good settings more often, so numbers move together and importances are rough; a search with sampling uniform gives clean ones."} How far a number can
            move from one rule, the others kept, is the sweep: each number over its range, scored like the search.
          </p>
          <div className="row tight small">
            <button onClick={() => call("sweep_rule", { centre: true })} disabled={gp.sweep === "running" || !r.components[0]}>
              Sweep around the centre
            </button>
            <button onClick={() => call("sweep_rule", {})} disabled={gp.sweep === "running"}>
              Sweep around my rule
            </button>
            {gp.sweep === "running" && <span className="muted">sweeping…</span>}
            {sweep && <span className="muted">around {nums.map((n, j) => interval(n, sweep.values[j] ?? NaN, sweep.values[j] ?? NaN)).join("; ")}</span>}
          </div>
          <div className="scroll-x">
            <table aria-label="What drives the result">
              <thead>
                <tr>
                  <th className="what">Number</th>
                  <th className="what">Importance</th>
                  <th className="what">Flat</th>
                  <th className="what">Flat in every era</th>
                  {sweep && <th className="what" title="One number moved, the others kept: where the score stays within the depth of the rule's own">Around the rule</th>}
                  {sweep && <th className="what">… in every era</th>}
                </tr>
              </thead>
              <tbody>
                {[...sens]
                  .sort((a, b) => b.importance - a.importance)
                  .map((x) => {
                    const n = nums[x.number];
                    const span = (v: [number, number] | null) => (v ? interval({ ...n, name: "" }, v[0], v[1]).trim() : "none");
                    return (
                      <tr key={n.path} aria-selected={x.number === ci} onClick={() => setCurveAt(x.number)}>
                        <td className="what">{n.name}</td>
                        <td className="what">
                          <span className="meter" style={{ width: `${Math.round((60 * x.importance) / topImportance)}px` }} /> {x.importance.toFixed(2)}
                        </td>
                        <td className="what">{span(x.flat)}</td>
                        <td className="what">{span(x.everyEra)}</td>
                        {sweep && <td className="what">{span(lines[x.number]?.stable ?? null)}</td>}
                        {sweep && <td className="what">{span(lines[x.number]?.everyEra ?? null)}</td>}
                      </tr>
                    );
                  })}
              </tbody>
            </table>
          </div>
        </section>
      )}
      <section className="card pad">
        <h2>Every tree tried</h2>
        <p className="muted small">Training score against drawdown, coloured by robust score (brighter is more robust); the line joins the most robust trees for each drawdown. Click one to pin it.</p>
        <Scatter
          label="Archive"
          points={shown.map(({ p, r: rob }) => ({
            x: p.dd ?? 0,
            y: p.score ?? 0,
            r: 3,
            color: ramp(rob === null || rhi <= rlo ? 1 : (rob - rlo) / (rhi - rlo)),
            title: `score ${fmt(p.score)}, robust ${fmt(rob)}, drawdown ${pct(p.dd)}`,
          }))}
          line={front}
          active={null}
          onPick={(k) => {
            const st = shown[k].p.strategy;
            if (st) call("compare_add", { strategy: st, name: `Tree ${shown[k].i + 1}` });
          }}
          xLabel="max drawdown, training"
          yLabel="score, training"
          yFormat={(v) => fmt(v)}
        />
      </section>
    </>
  );
}

export function StrategyStage() {
  const tab = use((s) => s.tab);
  const gp = use((s) => s.gp);
  const n = gp.status === "done" ? ` · ${gp.candidates.length}` : gp.status === "running" ? " · running" : "";
  return (
    <>
      <div className="stage-head">
        <div className="seg" role="group" aria-label="Strategy view">
          <button aria-pressed={tab === "evaluation"} onClick={() => call("show_view", { view: "strategy", tab: "evaluation" })}>
            Evaluation
          </button>
          <button aria-pressed={tab === "results"} onClick={() => call("show_view", { view: "strategy", tab: "results" })}>
            Search results{n}
          </button>
          <button aria-pressed={tab === "regions"} onClick={() => call("show_view", { view: "strategy", tab: "regions" })}>
            Regions{gp.regions.length ? ` · ${gp.regions.length}` : ""}
          </button>
        </div>
      </div>
      {tab === "evaluation" ? <EvaluationView /> : tab === "regions" ? <RegionsView /> : <Results />}
    </>
  );
}

/* ---------- Depot ---------- */

export function DepotSide() {
  const depot = use((s) => s.depot);
  const [allowance, setAllowance] = useState(1000);
  return (
    <>
      <section>
        <h2>Broker export</h2>
        <p className="muted small">Stays in this browser tab. Trade Republic's transaction export works as it is. From any other broker, write one row per booking:</p>
        <details className="small">
          <summary>The simple CSV, column by column</summary>
          <ul className="small tight-list">
            <li>
              <b>date</b>: YYYY-MM-DD
            </li>
            <li>
              <b>kind</b>: buy, sell, dividend, interest, tax, vorab, split, or cash (deposit &gt; 0, withdrawal &lt; 0)
            </li>
            <li>
              <b>security</b>: the ISIN, or the ticker for crypto; empty for cash
            </li>
            <li>
              <b>shares</b>, <b>price</b> (EUR per share): for buy and sell
            </li>
            <li>
              <b>amount</b> (EUR): for dividend, interest and cash rows
            </li>
            <li>
              a <b>tax</b> row (tax booked on its own, e.g. on the Vorabpauschale): the amount goes in the <b>tax</b> column, &gt; 0 paid, &lt; 0 refunded
            </li>
            <li>
              optional: <b>name</b>, <b>fee</b>, <b>tax</b> (withheld by the broker), <b>asset_class</b>: FUND (also bond and gold ETFs), STOCK, CRYPTO, or BOND (a
              single bond)
            </li>
          </ul>
          <p className="muted small">A position moved from another broker: a buy with its original date and price, so cost and holding period stay right.</p>
        </details>
        <div className="field">
          <label htmlFor="depot-allowance">Allowance</label>
          <span>
            <input id="depot-allowance" type="number" min={0} step={100} value={allowance} onChange={(e) => setAllowance(Number(e.target.value))} /> EUR
          </span>
        </div>
        <Problem tool="import_depot" />
        <FileDrop accept=".csv,text/csv" label="Choose a broker export" onText={(csv) => call("import_depot", { csv, allowance })}>
          Drop a broker export here.
        </FileDrop>
      </section>
      {depot && (
        <section>
          <h2>How each security is taxed</h2>
          <p className="muted small">Guessed from the names; correct any that are wrong and the figures are recomputed.</p>
          {depot.securities.map((s) => (
            <div key={s.security}>
            <div className="field">
              <label htmlFor={`dt-${s.security}`} title={s.note}>
                {s.name && s.name !== s.security ? s.name : s.security}
              </label>
              <select
                id={`dt-${s.security}`}
                aria-label={`Tax treatment of ${s.security}`}
                value={s.tax_type}
                onChange={(e) => call("set_depot_tax", { security: s.security, tax_type: e.target.value })}
              >
                {TAX_TYPES.map((t) => (
                  <option key={t} value={t}>
                    {TAX_LABELS[t]}
                  </option>
                ))}
              </select>
            </div>
            {s.note && !/modelled by/.test(s.note) && <p className="muted small">{s.note}</p>}
            </div>
          ))}
        </section>
      )}
    </>
  );
}

const EXAMPLE_DEPOT =
  "date,kind,security,name,asset_class,shares,price,amount\n2015-01-02,cash,,,,,,20000\n2015-01-05,buy,IE00B4L5Y983,iShares Core MSCI World,FUND,200,38\n2018-03-01,buy,IE00B4L5Y983,iShares Core MSCI World,FUND,100,48\n2019-06-03,buy,IE00BZ163G84,Vanguard EUR Corporate Bond,FUND,50,52\n2021-01-04,buy,BTC,Bitcoin,CRYPTO,0.1,25000\n2022-12-15,dividend,IE00BZ163G84,Vanguard EUR Corporate Bond,FUND,,,60\n2024-02-01,sell,IE00B4L5Y983,iShares Core MSCI World,FUND,60,85\n";

/** Shares and last trade price per security after each booking day: the depot's value and the money put in, over time. */
function depotHistory(d: DepotReport) {
  const shares = new Map<string, number>();
  const price = new Map<string, number>();
  const days = new Map<string, { value: number; invested: number }>();
  let invested = 0;
  const flows = new Map(investFlows(d));
  const value = () => [...shares].reduce((t, [k, n]) => t + n * (price.get(k) ?? 0), 0);
  for (const t of d.transactions) {
    if (t.kind === "buy") shares.set(t.security, (shares.get(t.security) ?? 0) + t.shares);
    if (t.kind === "sell") shares.set(t.security, (shares.get(t.security) ?? 0) - t.shares);
    if (t.kind === "split") shares.set(t.security, (shares.get(t.security) ?? 0) + t.shares);
    if ((t.kind === "buy" || t.kind === "sell") && t.price > 0) price.set(t.security, t.price);
    if (flows.has(t.date)) {
      invested += flows.get(t.date)!;
      flows.delete(t.date);
    }
    days.set(t.date, { value: value(), invested });
  }
  const now = d.positions.reduce((t, p) => t + p.value, 0);
  days.set(d.as_of, { value: now, invested });
  return [...days].sort((a, b) => (a[0] < b[0] ? -1 : 1));
}

type DepotReport = NonNullable<State["depot"]>;
const DEPOT_RUNS = ["--s1", "--s4", "--s5", "--s2"];

function DepotChart({ d }: { d: DepotReport }) {
  const runs = use((s) => s.depotRuns);
  const { dates, lines } = useMemo(() => {
    const hist = depotHistory(d);
    const all = [...new Set([...hist.map(([x]) => x), ...runs.flatMap((r) => r.dates)])].sort();
    const step = Math.max(1, Math.ceil(all.length / 800));
    const dates = all.filter((_, i) => i % step === 0 || i === all.length - 1 || hist.some(([x]) => x === all[i]));
    const stepwise = (pick: (v: { value: number; invested: number }) => number) => {
      let k = -1;
      return dates.map((x) => {
        while (k + 1 < hist.length && hist[k + 1][0] <= x) k++;
        return k < 0 ? null : pick(hist[k][1]);
      });
    };
    const runLines: Line[] = runs.map((r, i) => {
      const at = new Map(r.dates.map((x, j) => [x, r.equity[j]]));
      let last: number | null = null;
      return {
        label: r.name,
        color: DEPOT_RUNS[i % DEPOT_RUNS.length],
        dash: true,
        values: dates.map((x) => (x < r.dates[0] || x > r.dates.at(-1)! ? null : (last = at.get(x) ?? last))),
      };
    });
    return {
      dates,
      lines: [
        { label: "Money put in", color: "--muted", values: stepwise((v) => v.invested), dash: true },
        ...runLines,
        { label: "Your depot", color: "--strategy", values: stepwise((v) => v.value), width: 2 },
      ] as Line[],
    };
  }, [d, runs]);
  return (
    <div className="card chart-card">
      <div className="legend-row">
        {lines.map((l) => (
          <span key={l.label}>
            <span className="dot" style={{ background: `var(${l.color})` }} /> {l.label}
          </span>
        ))}
        <span className="muted">
          your depot valued at your own trade prices between trades{d.priced?.length ? `; today's value from your price files for ${d.priced.join(", ")}` : ""}
        </span>
      </div>
      <LineChart dates={dates} lines={lines} height={260} log={false} label="Value of the depot and the money put in, over time" />
    </div>
  );
}

function TaxYears({ d }: { d: DepotReport }) {
  const years = d.tax_check.filter((t) => t.broker !== 0 || t.ledger !== 0);
  if (!years.length) return null;
  const top = Math.max(1, ...years.map((t) => Math.max(Math.abs(t.broker), Math.abs(t.ledger))));
  return (
    <div className="card pad">
      <h2>Tax per year</h2>
      <div className="taxbars" role="img" aria-label="Tax withheld by the broker and computed by the model, per year">
        {years.map((t) => (
          <div className="taxyear" key={t.year} title={`${t.year}: broker ${eur(t.broker)}, model ${eur(t.ledger)}`}>
            <div className="bars">
              <i style={{ height: `${(Math.max(0, t.broker) / top) * 100}%`, background: "var(--strategy)" }} />
              <i style={{ height: `${(Math.max(0, t.ledger) / top) * 100}%`, background: "var(--bench)" }} />
            </div>
            <span>{t.year}</span>
            <span className="muted">{eur(t.broker)}</span>
            <span className="muted">{eur(t.ledger)}</span>
          </div>
        ))}
      </div>
      <p className="muted small">
        <span className="dot" style={{ background: "var(--strategy)" }} /> withheld by your broker (from the export) ·{" "}
        <span className="dot" style={{ background: "var(--bench)" }} /> what this tool computes from your trades. A gap means a booking the tool doesn't know (a
        transfer, a refund, a Freistellungsauftrag at another bank) or a difference in the rules; negative is a refund.
      </p>
    </div>
  );
}

function DepotPlan({ d }: { d: DepotReport }) {
  const series = use((s) => s.series);
  const map = use((s) => s.depotMap);
  const [monthly, setMonthly] = useState(0);
  const names = new Map(d.securities.map((x) => [x.security, x.name || x.security]));
  if (!series)
    return (
      <div className="card pad">
        <h2>Test this depot as a strategy</h2>
        <p className="muted small">
          Load price data first (Data): for each holding a price series that stands for it, e.g. an index for an ETF. With the demo data: world, bonds and gold.
        </p>
        <button onClick={() => call("load_demo", {})}>Use demo data</button>
      </div>
    );
  const assets = series.info.assets;
  const pick = (sec: string) => map[sec] ?? guessAsset(sec, d, assets);
  return (
    <div className="card pad">
      <h2>Test this depot as a strategy</h2>
      <p className="muted small">Which loaded series stands for each holding? Then run the mix from today's value, saving or withdrawing every month.</p>
      {d.positions.map((p) => (
        <div className="field" key={p.security}>
          <label htmlFor={`map-${p.security}`}>{names.get(p.security)}</label>
          <select id={`map-${p.security}`} value={pick(p.security)} onChange={(e) => call("map_depot", { map: { [p.security]: e.target.value } })}>
            {assets.map((a) => (
              <option key={a}>{a}</option>
            ))}
          </select>
        </div>
      ))}
      <div className="field">
        <label htmlFor="plan-monthly">Every month</label>
        <span>
          <input id="plan-monthly" type="number" step={100} value={monthly} onChange={(e) => setMonthly(Number(e.target.value))} /> EUR (− to withdraw)
        </span>
      </div>
      <div className="row tight">
        <button
          className="primary"
          onClick={async () => {
            if (await call("depot_as_start", { map: Object.fromEntries(d.positions.map((p) => [p.security, pick(p.security)])), monthly })) call("show_view", { view: "strategy", tab: "evaluation" });
          }}
        >
          Test it in Strategy
        </button>
      </div>
      <p className="muted small">The run starts from your lots as they are: what they cost and when you bought them, so a sale pays the tax on the gain already in them.</p>
      <Problem tool="depot_as_start" />
      <h2 className="pad-top">Your purchases, into something else</h2>
      <p className="muted small">The same money on the same days, into one asset or into your current rule from Strategy.</p>
      <div className="row tight">
        {assets.map((a) => (
          <button key={a} onClick={() => call("depot_compare", { asset: a })}>
            Same money in {a}
          </button>
        ))}
        <button onClick={() => call("depot_compare", {})}>In my current rule</button>
      </div>
      <Problem tool="depot_compare" />
    </div>
  );
}

export function DepotStage() {
  const depot = use((s) => s.depot);
  const runs = use((s) => s.depotRuns);
  if (!depot)
    return (
      <div className="empty prose">
        <h1>Your depot after tax</h1>
        <p className="muted">
          Drop your broker's transaction export into the box on the left (Trade Republic's CSV export works as it is). You get your holdings, what you paid, the tax
          you paid per year and the tax due if you sold today, your depot over time, and the same money run through other assets or your own rule. The file stays in
          this tab.
        </p>
        <p className="muted">Another broker: a CSV with one row per booking (the columns are on the left). For example:</p>
        <pre className="small">{EXAMPLE_DEPOT}</pre>
        <button className="primary" onClick={() => call("import_depot", { csv: EXAMPLE_DEPOT, allowance: 1000 })}>
          Try this example
        </button>
      </div>
    );
  const names = new Map(depot.securities.map((x) => [x.security, x.name || x.security]));
  const sum = (f: (p: DepotReport["positions"][number]) => number) => depot.positions.reduce((t, p) => t + f(p), 0);
  const value = sum((p) => p.value);
  const cost = sum((p) => p.cost);
  const taxNow = sum((p) => p.tax_if_sold_now);
  const paid = depot.tax_check.reduce((t, x) => t + x.broker, 0);
  const kpis: [string, string, string?][] = [
    ["Value", eur(value)],
    ["Paid for it", eur(cost)],
    ["Gain", eur(value - cost), value < cost ? "neg" : ""],
    ["Tax if you sold all today", eur(taxNow)],
    ["Value after that tax", eur(value - taxNow)],
    ["Tax withheld so far", eur(paid)],
  ];
  return (
    <>
      <div className="stage-head">
        <h1>Your depot on {depot.as_of}</h1>
        <span className="muted">
          Cash {eur(depot.cash)}.{" "}
          {depot.priced?.length
            ? `Valued at your price files for ${depot.priced.join(", ")}; the rest at its last trade price.`
            : "Values use the last trade price of each security: drop a price file named after its ISIN (e.g. IE00B4L5Y983.csv) on Data to value it at market prices."}
          {depot.cash < 0 &&
            (depot.transactions.some((t) => t.kind === "cash")
              ? " Cash is negative: the export pays out more (purchases, fees, tax) than its deposits; a missing deposit or transfer would explain it. The tax figures do not depend on cash."
              : " Cash is negative because the export has no deposits (cash rows); that does not change the tax figures.")}
        </span>
      </div>
      <div className="kpis">
        {kpis.map(([k, v, c]) => (
          <div className="card kpi" key={k}>
            <span className="muted small">{k}</span>
            <span className={`v ${c ?? ""}`}>{v}</span>
          </div>
        ))}
      </div>
      <div className="card pad">
        <h2>What you hold</h2>
        <div className="alloc" role="img" aria-label={`Weights: ${depot.positions.map((p) => `${names.get(p.security)} ${pct(p.weight, 0)}`).join(", ")}`}>
          {depot.positions.map((p, i) => (
            <i key={p.security} style={{ width: `${p.weight * 100}%`, background: `var(${SERIES[i % SERIES.length]})` }} title={`${names.get(p.security)}: ${pct(p.weight)}`} />
          ))}
        </div>
        <div className="legend-row">
          {depot.positions.map((p, i) => (
            <span key={p.security}>
              <span className="dot" style={{ background: `var(${SERIES[i % SERIES.length]})` }} /> {names.get(p.security)} {pct(p.weight, 0)}
            </span>
          ))}
        </div>
      </div>
      <DepotChart d={depot} />
      {runs.length > 0 && (
        <div className="card scroll-x">
          <table>
            <thead>
              <tr>
                <th>Same money</th>
                <th>Until</th>
                <th>Value if sold, after tax</th>
                <th>Your depot then</th>
                <th>Difference</th>
              </tr>
            </thead>
            <tbody>
              {runs.map((r) => {
                const end = r.dates.at(-1) ?? depot.as_of;
                // Before the depot's own date only its value at trade prices is known, not its tax.
                const then = end < depot.as_of ? (depotHistory(depot).filter(([d]) => d <= end).at(-1)?.[1].value ?? null) : value - taxNow;
                return (
                  <tr key={r.name}>
                    <td>{r.name}</td>
                    <td>{end}</td>
                    <td>{eur(r.liquidation_value)}</td>
                    <td>
                      {eur(then)} <span className="muted small">{end < depot.as_of ? "at trade prices, before tax" : "after tax if sold"}</span>
                    </td>
                    <td className={signed((r.liquidation_value ?? 0) - (then ?? 0))}>{eur((r.liquidation_value ?? 0) - (then ?? 0))}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          <p className="muted small pad-h">
            Up to the last day of the loaded data; when that is before your depot's date, your depot is shown on that day at your trade prices. Dividends paid in
            cash are not counted on either side.
          </p>
        </div>
      )}
      <DepotPlan d={depot} />
      <TaxYears d={depot} />
      <div className="card scroll-x">
        <table>
          <thead>
            <tr>
              <th>Security</th>
              <th>Shares</th>
              <th>Value</th>
              <th>Paid</th>
              <th>Taxable gain</th>
              <th>Tax if sold now</th>
              <th>Weight</th>
            </tr>
          </thead>
          <tbody>
            {depot.positions.map((p) => (
              <tr key={p.security}>
                <td title={p.security}>{names.get(p.security)}</td>
                <td>{p.shares.toLocaleString("en-GB", { maximumFractionDigits: 4 })}</td>
                <td>{eur(p.value)}</td>
                <td>{eur(p.cost)}</td>
                <td className={signed(p.taxable_gain)}>{eur(p.taxable_gain)}</td>
                <td>{eur(p.tax_if_sold_now)}</td>
                <td>{pct(p.weight)}</td>
              </tr>
            ))}
            <tr className="total">
              <td>Total</td>
              <td />
              <td>{eur(value)}</td>
              <td>{eur(cost)}</td>
              <td>{eur(sum((p) => p.taxable_gain))}</td>
              <td>{eur(taxNow)}</td>
              <td />
            </tr>
          </tbody>
        </table>
        <p className="muted small pad-h">
          Taxable gain: value minus what you paid and minus the Vorabpauschale already taxed, before the Teilfreistellung (an equity fund: 30% of it is tax-free).
          The tax column applies it, your allowance left this year and the loss pots; crypto and gold held over a year are tax-free (tax 0). Negative tax: the loss
          would get tax back from this year's gains.
        </p>
      </div>
    </>
  );
}

/* ---------- Log ---------- */

export function LogStage() {
  const log = use((s) => s.log);
  return (
    <div className="log">
      <div className="stage-head">
        <h1>Log</h1>
        <span className="muted">Every action, from a button or an agent.</span>
      </div>
      {!log.length && <p className="muted">Nothing yet.</p>}
      <ul>
        {[...log].reverse().map((e, i) => (
          <li key={log.length - i}>
            <span className="muted">{new Date(e.time).toLocaleTimeString("en-GB")}</span> <strong>{e.tool}</strong> <span className="muted">({e.source})</span>{" "}
            <span className={e.ok ? "" : "error"}>{e.message}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}
