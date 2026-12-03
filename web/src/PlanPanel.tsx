// The Plan view: the profile, the phases, a goal and the search on the side;
// the timeline, the futures' figures and the search's result on the stage.
import { useMemo, useState } from "react";
import { useStore } from "zustand";
import { call, loadedAssets, planContext, store, type State } from "./app";
import { LineChart, type Line, type Marker } from "./charts";
import { ageToday, describeGoalValue, describeHolding, planKey, planStore, searchKey, withdrawalKey, type Goal, type Open, type Phase, type PlanForm, type PlanState } from "./plan";

const use = <T,>(f: (s: State) => T) => useStore(store, f);
const usePlan = <T,>(f: (s: PlanState) => T) => useStore(planStore, f);
const pct = (x: number | null | undefined, d = 0) => (x === null || x === undefined ? "n/a" : `${(x * 100).toFixed(d)}%`);
const money = (x: number | null | undefined, currency = "EUR") =>
  x === null || x === undefined ? "n/a" : x.toLocaleString("en-GB", { style: "currency", currency, maximumFractionDigits: 0 });

function Problem({ tool }: { tool: string }) {
  const message = use((s) => s.errors[tool]);
  return message ? (
    <p className="error" role="alert">
      {message}
    </p>
  ) : null;
}

const set = (patch: Partial<PlanForm>) => call("set_plan", patch);

function Num({ id, label, value, onChange, step = 1, unit, title, min = 0 }: { id: string; label: string; value: number; onChange: (v: number) => void; step?: number; unit?: string; title?: string; min?: number }) {
  return (
    <div className="field">
      <label htmlFor={id} title={title}>
        {label}
        {title ? " ⓘ" : ""}
      </label>
      <span>
        <input id={id} type="number" min={min} step={step} value={value} onChange={(e) => onChange(Number(e.target.value))} /> {unit}
      </span>
    </div>
  );
}

function Month({ id, label, value, onChange, title }: { id: string; label: string; value: string; onChange: (v: string) => void; title?: string }) {
  return (
    <div className="field">
      <label htmlFor={id} title={title}>
        {label}
        {title ? " ⓘ" : ""}
      </label>
      <input id={id} type="month" value={value} onChange={(e) => e.target.value && onChange(e.target.value)} />
    </div>
  );
}

/** Percent fields hold the rate as shown (2 for 2 %). */
const pctIn = (x: number) => Math.round(x * 1000) / 10;

/** "YYYY-MM" `months` after the month of `day`. */
function addMonths(day: string, months: number) {
  const m = Number(day.slice(0, 4)) * 12 + Number(day.slice(5, 7)) - 1 + months;
  return `${Math.floor(m / 12)}-${String((m % 12) + 1).padStart(2, "0")}`;
}

const today = () => new Date().toISOString().slice(0, 10);
const CONFIDENCES = [0.5, 0.75, 0.9, 0.95];

export function PlanSide() {
  const f = usePlan((s) => s.form);
  const busy = usePlan((s) => s.busy);
  const series = use((s) => s.series);
  const depot = use((s) => s.depot);
  const cur = series?.currency ?? "EUR";
  const [confidence, setConfidence] = useState(0.9);
  const last = series?.info.last ?? today();
  const salary = f.salary ?? { net_monthly: 3_500, spending_monthly: 2_500, until: addMonths(last, 12 * 20), growth: 0.02 };
  const pension = f.pension ?? { net_monthly: 1_200, points: 30, points_per_year: 1, start: addMonths(last, 12 * 25), regular_start: null, growth: 0.02 };
  const home = f.home ?? { value: 400_000, growth: 0.02, sale: null, sale_cost: 0.06 };
  return (
    <section>
      <h2>Plan your life's money</h2>
      <p className="muted small">From today forward, phase by phase, on {f.paths} futures resampled from the loaded prices, after tax.</p>
      <details className="section" open>
        <summary>You</summary>
        {depot && (
          <label className="check small" title="Its lots keep their cost: selling them pays the tax on their gains">
            <input type="checkbox" checked={f.from_depot} onChange={(e) => set({ from_depot: e.target.checked })} /> start from my depot ({money(depot.positions.reduce((t, p) => t + p.value, 0), cur)})
          </label>
        )}
        <Num id="plan-capital" label={f.from_depot ? "Cash beside it" : "Start with"} value={f.capital} step={1000} unit={cur} onChange={(capital) => set({ capital })} />
        <Num id="plan-reserve" label="Notgroschen" value={f.reserve} step={1000} unit={cur} title="Part of the start capital kept as cash outside the depot: not invested, not spent, counted at the end" onChange={(reserve) => set({ reserve })} />
        <Month id="plan-born" label="Born" value={f.born} onChange={(born) => set({ born })} />
        <Num id="plan-life" label="Plan to age" value={f.life_expectancy} min={50} title="Life expectancy: the age the money should last to" onChange={(life_expectancy) => set({ life_expectancy })} />
        <Num
          id="plan-years"
          label="Over"
          value={f.years}
          unit="years"
          min={1}
          onChange={(years) => set({ years, ...(f.goal && "wealth" in f.goal ? { goal: { wealth: { ...f.goal.wealth, years } } } : {}) })}
        />
        <Num id="plan-infl" label="Inflation" value={pctIn(f.inflation)} step={0.5} unit="% a year" title="Grows the needs, the spending and the capitals that start a phase" onChange={(v) => set({ inflation: v / 100 })} />
      </details>
      <details className="section" open>
        <summary>Income and home</summary>
        <label className="check small">
          <input type="checkbox" checked={!!f.salary} onChange={(e) => set({ salary: e.target.checked ? salary : null })} /> a salary
        </label>
        {f.salary ? (
          <>
            <Num id="plan-salary" label="Net salary a month" value={f.salary.net_monthly} step={100} unit={cur} onChange={(net_monthly) => set({ salary: { ...salary, net_monthly } })} />
            <Num id="plan-spending" label="Spending a month" value={f.salary.spending_monthly} step={100} unit={cur} title="The rest of the salary is saved; after the salary ends the depot pays this (with inflation) less the pension" onChange={(spending_monthly) => set({ salary: { ...salary, spending_monthly } })} />
            <Month id="plan-salary-until" label="Salary until" value={f.salary.until} onChange={(until) => set({ salary: { ...salary, until } })} />
            <Num id="plan-raise" label="Raises" value={pctIn(f.salary.growth)} step={0.5} unit="% a year" onChange={(v) => set({ salary: { ...salary, growth: v / 100 } })} />
          </>
        ) : (
          <Num id="plan-save" label="Save a month" value={f.monthly_savings} step={50} unit={cur} onChange={(monthly_savings) => set({ monthly_savings })} />
        )}
        <label className="check small">
          <input type="checkbox" checked={!!f.pension} onChange={(e) => set({ pension: e.target.checked ? pension : null })} /> a statutory pension
        </label>
        {f.pension && (
          <>
            <div className="field">
              <label htmlFor="plan-pension-kind">Known as</label>
              <select id="plan-pension-kind" value={f.pension.net_monthly === null ? "points" : "net"} onChange={(e) => set({ pension: { ...pension, net_monthly: e.target.value === "net" ? 1_200 : null } })}>
                <option value="net">the net amount</option>
                <option value="points">Entgeltpunkte</option>
              </select>
            </div>
            {f.pension.net_monthly !== null ? (
              <Num id="plan-pension" label="Pension a month" value={f.pension.net_monthly} step={50} unit={cur} title="Net, in today's money (as in the Renteninformation)" onChange={(net_monthly) => set({ pension: { ...pension, net_monthly } })} />
            ) : (
              <>
                <Num id="plan-points" label="Entgeltpunkte" value={f.pension.points} step={1} title="So far, from the Renteninformation; × 42.52 EUR (from July 2026), less KV/PV and income tax" onChange={(points) => set({ pension: { ...pension, points } })} />
                <Num id="plan-points-year" label="Points a year" value={f.pension.points_per_year} step={0.1} title="Expected until the pension starts (1 = the average salary)" onChange={(points_per_year) => set({ pension: { ...pension, points_per_year } })} />
              </>
            )}
            <Month id="plan-pension-start" label="Pension starts" value={f.pension.start} onChange={(start) => set({ pension: { ...pension, start } })} />
            <Num id="plan-rentenanpassung" label="Rentenanpassung" value={pctIn(f.pension.growth)} step={0.5} unit="% every 1 July" onChange={(v) => set({ pension: { ...pension, growth: v / 100 } })} />
          </>
        )}
        <label className="check small">
          <input type="checkbox" checked={!!f.home} onChange={(e) => set({ home: e.target.checked ? home : null })} /> a home
        </label>
        {f.home && (
          <>
            <Num id="plan-home" label="Home value" value={f.home.value} step={10_000} unit={cur} title="Counted in the wealth; sold, the proceeds go into the depot tax-free (owner-occupied)" onChange={(value) => set({ home: { ...home, value } })} />
            <Num id="plan-home-growth" label="Value grows" value={pctIn(f.home.growth)} step={0.5} unit="% a year" onChange={(v) => set({ home: { ...home, growth: v / 100 } })} />
            <label className="check small">
              <input type="checkbox" checked={f.home.sale !== null} onChange={(e) => set({ home: { ...home, sale: e.target.checked ? addMonths(last, 12 * 25) : null } })} /> sold
            </label>
            {f.home.sale !== null && <Month id="plan-home-sale" label="Home sold in" value={f.home.sale} onChange={(sale) => set({ home: { ...home, sale } })} />}
          </>
        )}
      </details>
      <details className="section" open>
        <summary>Phases</summary>
        <p className="muted small">What the depot holds, from when, and what it pays. Each phase starts after the one before.</p>
        {f.phases.map((_, k) => (
          <PhaseEditor key={k} f={f} k={k} currency={cur} last={last} />
        ))}
        {f.phases.length < 8 && (
          <button
            className="link"
            onClick={() =>
              set({ phases: [...f.phases, { name: `Phase ${f.phases.length + 1}`, start: { date: addMonths(last, 12 * 10) }, holding: { mix: {} }, shift: "now", withdraw: null, savings: null }] })
            }
          >
            Add a phase
          </button>
        )}
      </details>
      <details className="section" open>
        <summary>Scenario</summary>
        <Scenario f={f} />
        <Num id="plan-paths" label="Futures" value={f.paths} step={50} min={10} onChange={(paths) => set({ paths })} />
      </details>
      <div className="row tight">
        <button className="primary" disabled={!series || !!busy} onClick={() => call("run_plan", {})}>
          {busy === "run" ? "Running…" : "Run the plan"}
        </button>
      </div>
      <Problem tool="run_plan" />
      <Problem tool="set_plan" />
      {f.phases.some((p) => p.withdraw !== null) && (
        <div className="hint">
          <div className="row tight">
            <button disabled={!series || !!busy} onClick={() => call("plan_withdrawal", { confidence })}>
              {busy === "withdrawal" ? "Searching…" : "Find the highest spending"}
            </button>
            <label className="small">
              that{" "}
              <select aria-label="Share of futures that must last" value={confidence} onChange={(e) => setConfidence(Number(e.target.value))}>
                {[...CONFIDENCES, 1].map((c) => (
                  <option key={c} value={c}>
                    {c * 100}%
                  </option>
                ))}
              </select>{" "}
              of the futures pay
            </label>
          </div>
          <Problem tool="plan_withdrawal" />
          <Withdrawal currency={cur} />
        </div>
      )}
      <GoalEditor f={f} currency={cur} />
    </section>
  );
}

/** Returns and a crash at a bad moment (from the last run's list of the history's crises). */
function Scenario({ f }: { f: PlanForm }) {
  const assets = use(loadedAssets);
  const result = usePlan((s) => s.result);
  const crises = result?.info.crises ?? [];
  const kind = typeof f.scenario === "string" ? f.scenario : "mu" in f.scenario ? "own" : "historical";
  type Own = { mu: Record<string, number>; sigma: Record<string, number> };
  const own: Own = typeof f.scenario === "object" && "mu" in f.scenario ? (f.scenario as Own) : { mu: Object.fromEntries(assets.map((a) => [a, 0.05])), sigma: Object.fromEntries(assets.map((a) => [a, 0.15])) };
  const starts = (result?.summary.summary[0].phases ?? []).slice(1).filter((p) => p.years_p50 !== null);
  const when = f.crisis?.at ?? "";
  return (
    <>
      <div className="field">
        <label
          htmlFor="plan-scenario"
          title="Historical: the past's returns resampled in blocks. Neutral: the same swings, but equity earns 5.5% and gold or crypto 2.5% a year (log). Rolling: every window of the real history in turn. Your numbers: the same swings scaled to a volatility and shifted to a return."
        >
          Returns ⓘ
        </label>
        <select id="plan-scenario" value={kind} onChange={(e) => set({ scenario: e.target.value === "own" ? own : (e.target.value as "historical" | "neutral" | "rolling"), ...(e.target.value === "rolling" ? { crisis: null } : {}) })}>
          <option value="historical">as in the past</option>
          <option value="neutral">neutral</option>
          <option value="rolling">the real history, window by window</option>
          <option value="own">your numbers</option>
        </select>
      </div>
      {kind === "own" &&
        assets.map((a) => (
          <div className="field" key={a}>
            <label htmlFor={`sc-mu-${a}`}>{a}</label>
            <span className="row tight small">
              <input id={`sc-mu-${a}`} type="number" step={0.5} aria-label={`Return of ${a}`} value={pctIn(own.mu[a] ?? 0)} onChange={(e) => set({ scenario: { ...own, mu: { ...own.mu, [a]: Number(e.target.value) / 100 } } })} />% a year, swings
              <input type="number" step={1} min={1} aria-label={`Volatility of ${a}`} value={pctIn(own.sigma[a] ?? 0.15)} onChange={(e) => set({ scenario: { ...own, sigma: { ...own.sigma, [a]: Math.max(0.01, Number(e.target.value) / 100) } } })} />%
            </span>
          </div>
        ))}
      {kind === "own" && <p className="muted small">A saved strategy reacts to the shape of the swings, not to these numbers: on scaled prices its signals say little.</p>}
      {kind !== "rolling" && (
        <div className="field">
          <label htmlFor="plan-crash" title="Stress test: a crash of the loaded history (peak to recovery) put into every future at the chosen month">
            Crash ⓘ
          </label>
          <span className="row tight">
            <select id="plan-crash" value={f.crisis?.peak ?? ""} onChange={(e) => set({ crisis: e.target.value ? { peak: e.target.value, at: f.crisis?.at ?? null } : null })}>
              <option value="">none</option>
              {crises.map((c) => (
                <option key={c.peak} value={c.peak}>
                  {c.name ?? `from ${c.peak.slice(0, 7)}`} ({pct(c.depth)})
                </option>
              ))}
            </select>
            {!crises.length && <span className="muted small">run the plan once to list the history's crashes</span>}
          </span>
        </div>
      )}
      {f.crisis && (
        <div className="field">
          <label htmlFor="plan-crash-at">Strikes</label>
          <span className="row tight">
            <select
              id="plan-crash-at"
              value={when === "" ? "start" : starts.some((p) => addYears(result!.info.first, p.years_p50!).slice(0, 7) === when) ? when : "month"}
              onChange={(e) => set({ crisis: { ...f.crisis!, at: e.target.value === "start" ? null : e.target.value === "month" ? addMonths(result?.info.first ?? today(), 120) : e.target.value } })}
            >
              <option value="start">at the start</option>
              {starts.map((p) => (
                <option key={p.name} value={addYears(result!.info.first, p.years_p50!).slice(0, 7)}>
                  when {p.name} starts (median)
                </option>
              ))}
              <option value="month">in a month</option>
            </select>
            {when && <input type="month" aria-label="Crash month" value={when} onChange={(e) => e.target.value && set({ crisis: { ...f.crisis!, at: e.target.value } })} />}
          </span>
        </div>
      )}
    </>
  );
}

type StartKind = "date" | "capital" | "event";
const startKind = (s: Phase["start"]): StartKind => (!s || "date" in s ? "date" : "capital" in s ? "capital" : "event");

function PhaseEditor({ f, k, currency, last }: { f: PlanForm; k: number; currency: string; last: string }) {
  const p = f.phases[k];
  const lib = use((s) => s.library);
  const assets = use(loadedAssets);
  const n = `phase ${k + 1}`;
  const put = (patch: Partial<Phase>) => set({ phases: f.phases.map((x, i) => (i === k ? { ...x, ...patch } : x)) });
  const events = ["salary_end", "pension_start", "home_sale", ...Object.keys(f.events)];
  const holdKind = "strategy" in p.holding ? `s:${p.holding.strategy}` : "mix";
  const mix = "mix" in p.holding ? p.holding.mix : {};
  const shown = Object.values(mix).some((w) => w > 0) ? mix : assets.length ? { [assets[0]]: 1 } : {};
  const shiftKind = typeof p.shift === "string" ? p.shift : "gradual";
  return (
    <fieldset className="phase" aria-label={`Phase ${k + 1}`}>
      <legend className="row between">
        <input aria-label={`Name of ${n}`} value={p.name} maxLength={40} onChange={(e) => put({ name: e.target.value || `Phase ${k + 1}` })} />
        <span className="row tight">
          {k > 1 && (
            <button className="link" aria-label={`Move ${n} up`} onClick={() => set({ phases: f.phases.map((x, i) => (i === k - 1 ? p : i === k ? f.phases[k - 1] : x)) })}>
              up
            </button>
          )}
          {k > 0 && (
            <button className="link" aria-label={`Remove ${n}`} onClick={() => set({ phases: f.phases.filter((_, i) => i !== k), open: f.open.filter((o) => !o.path.startsWith(`/phases/${k}/`)) })}>
              remove
            </button>
          )}
        </span>
      </legend>
      {k === 0 ? (
        <p className="muted small">Starts today.</p>
      ) : (
        <div className="field">
          <label htmlFor={`ph-${k}-start`}>Starts</label>
          <span className="row tight">
            <select
              id={`ph-${k}-start`}
              aria-label={`When ${n} starts`}
              value={startKind(p.start)}
              onChange={(e) => {
                const v = e.target.value as StartKind;
                put({ start: v === "date" ? { date: addMonths(last, 120) } : v === "capital" ? { capital: 500_000 } : { event: events[0] } });
              }}
            >
              <option value="date">in</option>
              <option value="capital">once the depot reaches</option>
              <option value="event">at</option>
            </select>
            {p.start && "date" in p.start && <input type="month" aria-label={`Start month of ${n}`} value={p.start.date} onChange={(e) => e.target.value && put({ start: { date: e.target.value } })} />}
            {p.start && "capital" in p.start && (
              <>
                <input type="number" step={10_000} min={0} aria-label={`Start capital of ${n}`} value={p.start.capital} onChange={(e) => put({ start: { capital: Number(e.target.value) } })} /> {currency}
              </>
            )}
            {p.start && "event" in p.start && (
              <select aria-label={`Start event of ${n}`} value={p.start.event} onChange={(e) => put({ start: { event: e.target.value } })}>
                {events.map((ev) => (
                  <option key={ev} value={ev}>
                    {ev.replace(/_/g, " ")}
                  </option>
                ))}
              </select>
            )}
          </span>
        </div>
      )}
      <div className="field">
        <label htmlFor={`ph-${k}-hold`}>Holds</label>
        <select
          id={`ph-${k}-hold`}
          aria-label={`What ${n} holds`}
          value={holdKind}
          onChange={(e) => {
            const v = e.target.value;
            put({ holding: v === "mix" ? { mix: {} } : { strategy: v.slice(2) } });
          }}
        >
          <option value="mix">a mix</option>
          {lib.map((s) => (
            <option key={s.name} value={`s:${s.name}`}>
              strategy {s.name}
            </option>
          ))}
        </select>
      </div>
      {holdKind === "mix" &&
        assets.map((a) => (
          <Num key={a} id={`ph-${k}-w-${a}`} label={a} value={pctIn(shown[a] ?? 0)} step={5} unit="%" onChange={(v) => put({ holding: { mix: { ...shown, [a]: v / 100 } } })} />
        ))}
      {holdKind.startsWith("s:") && <StrategyChecks name={holdKind.slice(2)} />}
      <div className="field">
        <label htmlFor={`ph-${k}-shift`}>Gets there</label>
        <span className="row tight">
          <select id={`ph-${k}-shift`} aria-label={`How ${n} gets there`} value={shiftKind} onChange={(e) => put({ shift: e.target.value === "gradual" ? { gradual: { months: 12 } } : (e.target.value as "now" | "contributions") })}>
            <option value="now">at once</option>
            <option value="gradual">in monthly steps</option>
            <option value="contributions">with new money only</option>
          </select>
          {typeof p.shift === "object" && (
            <>
              <input type="number" min={1} max={120} aria-label={`Months of ${n}`} value={p.shift.gradual.months} onChange={(e) => put({ shift: { gradual: { months: Math.max(1, Math.round(Number(e.target.value))) } } })} /> months
            </>
          )}
        </span>
      </div>
      <label className="check small">
        <input type="checkbox" checked={p.withdraw !== null} onChange={(e) => put({ withdraw: e.target.checked ? 2_000 : null })} /> pays out
      </label>
      {p.withdraw !== null && (
        <Num id={`ph-${k}-need`} label="Need a month" value={p.withdraw} step={100} unit={currency} title="In today's money, rising with inflation; the pension is deducted, saving stops" onChange={(withdraw) => put({ withdraw })} />
      )}
      {p.withdraw === null && k > 0 && (
        <>
          <label className="check small">
            <input type="checkbox" checked={p.savings !== null} onChange={(e) => put({ savings: e.target.checked ? 500 : null })} /> changes the saving
          </label>
          {p.savings !== null && <Num id={`ph-${k}-save`} label="Save a month" value={p.savings} step={50} unit={currency} onChange={(savings) => put({ savings })} />}
        </>
      )}
    </fieldset>
  );
}

function StrategyChecks({ name }: { name: string }) {
  const e = use((s) => s.library.find((x) => x.name === name));
  if (!e) return <p className="error small">No saved strategy named {name}.</p>;
  const h = e.checks.holdout;
  return (
    <p className="muted small">
      {h ? `Holdout CAGR ${pct(h.cagr, 1)} vs ${h.benchmark} ${pct(h.benchmark_cagr, 1)}` : "Not tested on a holdout yet"}
      {e.checks.cpcv ? ` · its search beat buy and hold on ${e.checks.cpcv.beat} of ${e.checks.cpcv.of} out-of-sample histories` : ""}.
    </p>
  );
}

type GoalKind = "none" | "monthly_income" | "amount" | "wealth" | "withdrawal";
const goalKind = (g: Goal | null): GoalKind => (!g ? "none" : (Object.keys(g)[0] as GoalKind));

/** The numbers a search could fill, with a range to start from. */
function openChoices(f: PlanForm): (Open & { label: string })[] {
  const out: (Open & { label: string })[] = [];
  if (!f.salary) out.push({ path: "/monthly_savings", label: "Saving a month", lo: 0, hi: Math.max(1000, f.monthly_savings * 3) });
  f.phases.forEach((p, k) => {
    if (p.start && "date" in p.start) out.push({ path: `/phases/${k}/start/date`, label: `${p.name}: start month`, lo: 12, hi: f.years * 12, month: true });
    if (p.start && "capital" in p.start) out.push({ path: `/phases/${k}/start/capital`, label: `${p.name}: start capital`, lo: 0, hi: Math.max(1e6, p.start.capital * 2) });
    if (p.withdraw !== null) out.push({ path: `/phases/${k}/withdraw`, label: `${p.name}: need a month`, lo: 0, hi: Math.max(5000, p.withdraw * 2) });
    if (p.savings !== null) out.push({ path: `/phases/${k}/savings`, label: `${p.name}: saving a month`, lo: 0, hi: Math.max(1000, p.savings * 3) });
    if (typeof p.shift === "object") out.push({ path: `/phases/${k}/shift/gradual/months`, label: `${p.name}: months to get there`, lo: 1, hi: 60, integer: true });
    const h = p.holding;
    if ("mix" in h)
      for (const a of Object.keys(h.mix).filter((a) => h.mix[a] > 0))
        out.push({ path: `/phases/${k}/holding/mix/${a}`, label: `${p.name}: weight of ${a}`, lo: 0, hi: 1 });
  });
  return out;
}

function GoalEditor({ f, currency }: { f: PlanForm; currency: string }) {
  const busy = usePlan((s) => s.busy);
  const progress = usePlan((s) => s.progress);
  const series = use((s) => s.series);
  const [budget, setBudget] = useState(64);
  const kind = goalKind(f.goal);
  const g = f.goal;
  const choices = openChoices(f);
  const free = choices.filter((c) => !f.open.some((o) => o.path === c.path));
  const label = (o: Open) => choices.find((c) => c.path === o.path)?.label ?? o.path;
  // the goal's age within the horizon (the search can judge no further)
  const toAge = Math.min(f.life_expectancy, Math.floor(ageToday(f, { last: series?.info.last ?? today() }) + f.years));
  const setGoal = (k: GoalKind) =>
    set({
      goal:
        k === "none"
          ? null
          : k === "monthly_income"
            ? { monthly_income: { net: 2_000, confidence: 0.9, to_age: toAge } }
            : k === "amount"
              ? { amount: { value: 1_000_000, confidence: 0.5 } }
              : k === "wealth"
                ? { wealth: { years: f.years, quantile: 0.5 } }
                : { withdrawal: { confidence: 0.9, to_age: toAge } },
    });
  const conf = (c: number, put: (c: number) => void) => (
    <div className="field">
      <label htmlFor="goal-conf">In</label>
      <span>
        <select id="goal-conf" aria-label="Goal confidence" value={c} onChange={(e) => put(Number(e.target.value))}>
          {CONFIDENCES.map((x) => (
            <option key={x} value={x}>
              {x * 100}%
            </option>
          ))}
        </select>{" "}
        of the futures
      </span>
    </div>
  );
  return (
    <details className="section" open>
      <summary>Goal and search</summary>
      <p className="muted small">Mark numbers as open and let the search find the ones that serve the goal best. It searches on the plan's futures and checks the best on fresh ones.</p>
      <div className="field">
        <label htmlFor="goal-kind">Goal</label>
        <select id="goal-kind" value={kind} onChange={(e) => setGoal(e.target.value as GoalKind)}>
          <option value="none">none</option>
          <option value="monthly_income">earliest monthly income</option>
          <option value="amount">earliest amount</option>
          <option value="wealth">most wealth at the horizon</option>
          <option value="withdrawal">highest spending</option>
        </select>
      </div>
      {g && "monthly_income" in g && (
        <>
          <Num id="goal-net" label="Net a month" value={g.monthly_income.net} step={100} unit={currency} title="The need of the phase that pays out, in today's money; the pension is deducted" onChange={(net) => set({ goal: { monthly_income: { ...g.monthly_income, net } } })} />
          <Num id="goal-age" label="Lasting to age" value={g.monthly_income.to_age} onChange={(to_age) => set({ goal: { monthly_income: { ...g.monthly_income, to_age } } })} />
          {conf(g.monthly_income.confidence, (confidence) => set({ goal: { monthly_income: { ...g.monthly_income, confidence } } }))}
        </>
      )}
      {g && "amount" in g && (
        <>
          <Num id="goal-amount" label="Amount" value={g.amount.value} step={50_000} unit={currency} onChange={(value) => set({ goal: { amount: { ...g.amount, value } } })} />
          {conf(g.amount.confidence, (confidence) => set({ goal: { amount: { ...g.amount, confidence } } }))}
        </>
      )}
      {g && "wealth" in g && (
        <div className="field">
          <label htmlFor="goal-q">At</label>
          <select id="goal-q" value={g.wealth.quantile} onChange={(e) => set({ goal: { wealth: { ...g.wealth, quantile: Number(e.target.value) } } })}>
            <option value={0.1}>a bad future (P10)</option>
            <option value={0.25}>a weak future (P25)</option>
            <option value={0.5}>the median</option>
          </select>
        </div>
      )}
      {g && "withdrawal" in g && (
        <>
          <Num id="goal-wage" label="Lasting to age" value={g.withdrawal.to_age} onChange={(to_age) => set({ goal: { withdrawal: { ...g.withdrawal, to_age } } })} />
          {conf(g.withdrawal.confidence, (confidence) => set({ goal: { withdrawal: { ...g.withdrawal, confidence } } }))}
        </>
      )}
      {g && (
        <>
          <ul className="plain" aria-label="Open numbers">
            {f.open.map((o, i) => {
              const put = (patch: Partial<Open>) => set({ open: f.open.map((x, j) => (j === i ? { ...x, ...patch } : x)) });
              return (
                <li key={o.path} className="row between">
                  <span className="small">{label(o)}</span>
                  <span className="row tight small">
                    <input type="number" aria-label={`${label(o)} from`} value={o.lo} onChange={(e) => put({ lo: Number(e.target.value) })} />
                    to
                    <input type="number" aria-label={`${label(o)} to`} value={o.hi} onChange={(e) => put({ hi: Number(e.target.value) })} />
                    {o.month ? "months on" : ""}
                    <button className="link" aria-label={`Close ${label(o)}`} onClick={() => set({ open: f.open.filter((_, j) => j !== i) })}>
                      ×
                    </button>
                  </span>
                </li>
              );
            })}
          </ul>
          {free.length > 0 && (
            <div className="field">
              <label htmlFor="open-add">Leave open</label>
              <select
                id="open-add"
                value=""
                onChange={(e) => {
                  const c = free.find((x) => x.path === e.target.value);
                  if (c) set({ open: [...f.open, { path: c.path, lo: c.lo, hi: c.hi, ...(c.integer ? { integer: true } : {}), ...(c.month ? { month: true } : {}) }] });
                }}
              >
                <option value="">choose a number…</option>
                {free.map((c) => (
                  <option key={c.path} value={c.path}>
                    {c.label}
                  </option>
                ))}
              </select>
            </div>
          )}
          <Num id="search-budget" label="Candidates" value={budget} step={8} min={4} title="Each candidate runs the whole plan on every future" onChange={(v) => setBudget(Math.max(4, Math.round(v)))} />
          <div className="row tight">
            {busy === "search" ? (
              <button onClick={() => call("stop_plan_search", {})}>
                Stop ({progress?.done ?? 0} of {progress?.of ?? budget})
              </button>
            ) : (
              <button className="primary" disabled={!series || !!busy || !f.open.length} onClick={() => call("search_plan", { budget })}>
                Search the open numbers
              </button>
            )}
          </div>
          <Problem tool="search_plan" />
        </>
      )}
    </details>
  );
}

function Withdrawal({ currency }: { currency: string }) {
  const w = usePlan((s) => s.withdrawal);
  const f = usePlan((s) => s.form);
  const series = use((s) => s.series);
  if (!w || !series) return null;
  let fresh = false;
  try {
    fresh = w.key === withdrawalKey(f, planContext());
  } catch {
    /* no data */
  }
  if (!fresh) return null;
  const phase = f.phases.find((p) => p.withdraw !== null);
  return (
    <p className="small" role="status">
      <b>{money(w.monthly_net, currency)} a month</b> in today's money is paid in {w.confidence * 100}% of the futures.{" "}
      {phase?.withdraw !== w.monthly_net && (
        <button className="link" onClick={() => set({ phases: f.phases.map((p) => (p === phase ? { ...p, withdraw: w.monthly_net } : p)) })}>
          Use it
        </button>
      )}
    </p>
  );
}

/** "YYYY-MM-DD" `years` after `day`. */
function addYears(day: string, years: number) {
  const d = new Date(`${day}T00:00:00Z`);
  d.setUTCDate(d.getUTCDate() + Math.round(years * 365.25));
  return d.toISOString().slice(0, 10);
}

/**
 * The plan's phases on a date axis: each from its median start to the next
 * one's; a capital or event start also shows its P10 to P90 spread. Below,
 * the profile's events.
 */
function Timeline({ r, f }: { r: NonNullable<PlanState["result"]>; f: PlanForm }) {
  const first = r.info.first;
  const span = r.info.years;
  const at = (years: number) => `${Math.min(100, Math.max(0, (years / span) * 100))}%`;
  const yearsOf = (d: string) => (Date.parse(`${d}T00:00:00Z`) - Date.parse(`${first}T00:00:00Z`)) / (365.25 * 864e5);
  const starts = r.summary.summary[0].phases ?? [];
  const begins = starts.map((p, k) => (k === 0 ? 0 : (p.years_p50 ?? null)));
  const events: [string, string][] = [];
  if (f.salary) events.push(["salary ends", `${f.salary.until}-28`]);
  if (f.pension) events.push(["pension", `${f.pension.start}-01`]);
  if (f.home?.sale) events.push(["home sold", `${f.home.sale}-01`]);
  for (const [k, v] of Object.entries(f.events)) events.push([k.replace(/_/g, " "), `${v}-01`]);
  const ticks = Array.from({ length: Math.floor(span / 5) + 1 }, (_, i) => i * 5);
  return (
    <div className="card pad timeline" role="group" aria-label="Timeline">
      <div className="tl-track">
        {starts.map((p, k) => {
          const from = begins[k];
          if (from === null) return null;
          const to = begins.slice(k + 1).find((x) => x !== null) ?? span;
          const ph = f.phases[k];
          return (
            <div key={k} className={`tl-phase c${k % 5}`} style={{ left: at(from), width: `calc(${at(to)} - ${at(from)})` }} title={`${p.name}: ${ph ? describeHolding(ph.holding) : ""}; starts in ${pct(p.started)} of the futures`}>
              <span>{p.name}</span>
            </div>
          );
        })}
        {starts.map((p, k) =>
          k > 0 && p.years_p10 !== null && p.years_p90 !== null && p.years_p90 - p.years_p10 > 0.05 ? (
            <div key={`s${k}`} className="tl-spread" style={{ left: at(p.years_p10), width: `calc(${at(p.years_p90)} - ${at(p.years_p10)})` }} title={`${p.name} starts between ${addYears(first, p.years_p10).slice(0, 7)} and ${addYears(first, p.years_p90).slice(0, 7)} (P10–P90)`} />
          ) : null,
        )}
      </div>
      <div className="tl-events">
        {events
          .filter(([, d]) => yearsOf(d) >= 0 && yearsOf(d) <= span)
          .map(([name, d]) => (
            <span key={name} className="tl-event" style={{ left: at(yearsOf(d)) }}>
              ▲ {name}
            </span>
          ))}
      </div>
      <div className="tl-axis muted small">
        {ticks.map((y) => (
          <span key={y} style={{ left: at(y) }}>
            {addYears(first, y).slice(0, 4)}
          </span>
        ))}
      </div>
      <ul className="plain small" aria-label="Phase starts">
        {starts.map((p, k) => (
          <li key={k}>
            <b>{p.name}</b>:{" "}
            {k === 0
              ? `from ${first}`
              : p.started === 0
                ? "never starts within the horizon"
                : `starts in ${pct(p.started)} of the futures, median ${p.years_p50 === null ? "n/a" : addYears(first, p.years_p50).slice(0, 7)}${p.years_p10 !== null && p.years_p90 !== null && p.years_p90 - p.years_p10 > 0.05 ? ` (P10 ${addYears(first, p.years_p10).slice(0, 7)}, P90 ${addYears(first, p.years_p90).slice(0, 7)})` : ""}`}
          </li>
        ))}
      </ul>
    </div>
  );
}

function SearchResult({ currency }: { currency: string }) {
  const r = usePlan((s) => s.search);
  const f = usePlan((s) => s.form);
  if (!r) return null;
  let current = false;
  try {
    current = r.key === searchKey(f, planContext());
  } catch {
    /* no data */
  }
  const applied = JSON.stringify(r.form.phases) === JSON.stringify(f.phases) && r.form.monthly_savings === f.monthly_savings;
  const value = (v: number | null) => ("wealth" in r.goal ? money(v, currency) : describeGoalValue(r.goal, v));
  const shown = (o: Open, v: number) => (o.month ? addMonths(planContext().last, Math.round(v)) : o.integer ? String(Math.round(v)) : o.hi <= 1 ? pct(v, 1) : money(v, currency));
  return (
    <div className="card pad" role="region" aria-label="Plan search">
      <h2>Search for the goal</h2>
      {!current && !applied && <p className="hint small">The plan changed since this search.</p>}
      <ul className="plain small">
        {r.open.map((o, i) => (
          <li key={o.path}>
            {openChoices(r.form).find((c) => c.path === o.path)?.label ?? o.path}: <b>{shown(o, r.values[i])}</b>
          </li>
        ))}
      </ul>
      <div className="kpis">
        <div className="card kpi" title="The best candidate on the futures the search compared on">
          <span className="muted small">On the search's futures</span>
          <span className="v">{value(r.value_search)}</span>
        </div>
        <div className="card kpi" title="The same plan on futures the search never saw: what to expect">
          <span className="muted small">On fresh futures</span>
          <span className="v">{value(r.value_fresh)}</span>
        </div>
      </div>
      <p className="muted small">{r.told} candidates. The gap between the two shows how much of the best result was luck in the search's own futures.</p>
      {!applied && (
        <button className="primary" onClick={() => call("apply_plan_search", {})}>
          Use these numbers
        </button>
      )}
    </div>
  );
}

export function PlanStage() {
  const r = usePlan((s) => s.result);
  const f = usePlan((s) => s.form);
  const busy = usePlan((s) => s.busy);
  const progress = usePlan((s) => s.progress);
  const series = use((s) => s.series);
  const cur = series?.currency ?? "EUR";
  const lines = useMemo<Line[]>(() => {
    const q = r?.summary.summary[0]?.curve;
    if (!q) return [];
    const none = "rgba(0,0,0,0)";
    const goal = f.goal && "amount" in f.goal ? f.goal.amount.value : null;
    return [
      { label: "P90", color: none, values: q.p90 },
      { label: "P10", color: none, values: q.p10 },
      { label: "P75", color: none, values: q.p75 },
      { label: "P25", color: none, values: q.p25 },
      { label: "Median", color: "--strategy", values: q.p50, width: 2 },
      ...(goal ? [{ label: "Goal", color: "--good", values: q.p50.map(() => goal), dash: true }] : []),
    ];
  }, [r, f.goal]);
  const bands = useMemo(
    () => [
      { upper: 0, lower: 1, fill: "rgba(90,169,255,0.12)" },
      { upper: 2, lower: 3, fill: "rgba(90,169,255,0.22)" },
    ],
    [],
  );
  const markers = useMemo<Marker[]>(
    () =>
      (r?.summary.summary[0]?.phases ?? [])
        .slice(1)
        .filter((p) => p.years_p50 !== null)
        .map((p) => ({ date: addYears(r!.info.first, p.years_p50!), label: p.name })),
    [r],
  );
  if (!r)
    return (
      <div className="empty">
        <p className="muted">{busy === "run" ? "Running the plan…" : busy === "search" ? `Searching… ${progress?.done ?? 0} of ${progress?.of ?? "?"}` : series ? "Set up the plan (phases, scenario, goal) and press Run the plan. The futures, how long the money lasts and each phase's start appear here." : "Load price data first (Data)."}</p>
        <SearchResult currency={cur} />
      </div>
    );
  let stale = false;
  try {
    stale = r.key !== planKey(f, planContext());
  } catch {
    stale = true;
  }
  const s = r.summary.summary[0];
  const sv = r.summary.survival[0];
  const end = r.ages.at(-1);
  const kpis: [string, string, string, string?][] = [
    ["Value after tax at the end, median", "Everything sold at the horizon and the tax paid; the Notgroschen counted.", money(s.wealth_p50, cur), `P5 ${money(s.wealth_p5, cur)} · P95 ${money(s.wealth_p95, cur)}`],
    [`In today's money`, `The same divided by ${(r.inflation * 100).toFixed(1)}% inflation a year over ${r.info.years} years.`, money(s.real_wealth_p50, cur), `P5 ${money(s.real_wealth_p5, cur)} · P95 ${money(s.real_wealth_p95, cur)}`],
    ["Tax paid, median", "On sales, the Vorabpauschale and cash interest, over the whole plan.", money(s.tax_paid_p50, cur)],
  ];
  if (s.p_lasts !== null) kpis.push(["Income lasted", "Share of the futures in which the income phase started and was paid to the horizon.", pct(s.p_lasts), s.p_lasts < 0.9 ? "fewer than 9 in 10" : undefined]);
  if (sv) {
    kpis.push([`Money lasts to age ${end}`, "Share of the futures in which no withdrawal fell short up to that age.", pct(sv.lasts_to.at(-1))]);
    kpis.push(["Median age it runs out", "Half of the futures run out before this age; beyond the horizon when more than half last.", sv.median_depletion_age === null ? `after ${end}` : sv.median_depletion_age.toFixed(1)]);
  }
  return (
    <>
      {stale && <p className="hint small">The settings changed since this run: run the plan again.</p>}
      {busy === "search" && (
        <p className="hint small" role="status">
          Searching the open numbers… {progress?.done ?? 0} of {progress?.of ?? "?"} candidates
        </p>
      )}
      <div className="kpis">
        {kpis.map(([name, help, v, sub]) => (
          <div className="card kpi" key={name} title={help}>
            <span className="muted small">
              {name} <span aria-hidden>ⓘ</span>
            </span>
            <span className="v">{v}</span>
            {sub && <span className="muted small">{sub}</span>}
          </div>
        ))}
      </div>
      <Timeline r={r} f={f} />
      <p className="muted small">
        {r.info.n_paths} futures of {r.info.years} years from {r.info.first}, drawn from {r.info.sample}; cash earns {(r.info.cash_rate * 100).toFixed(1)}%.
      </p>
      <div className="card chart-card">
        <div className="legend-row">
          <span>
            <span className="dot" style={{ background: "var(--strategy)" }} /> Depot value before tax: median, P25–P75, P10–P90; dashed: where a phase starts (median)
          </span>
        </div>
        <LineChart dates={r.info.curve_dates} lines={lines} bands={bands} markers={markers} height={280} label="Possible depot values over the plan" />
      </div>
      {sv && (
        <div className="card pad">
          <h2>How long the money lasts</h2>
          <div className="chips" role="list" aria-label="Survival by age">
            {r.ages.map((a, i) => (
              <span key={a} role="listitem" className={`chip ${(sv.lasts_to[i] ?? 0) >= 0.9 ? "ok" : "bad"}`}>
                {a}: {pct(sv.lasts_to[i])}
              </span>
            ))}
          </div>
        </div>
      )}
      <SearchResult currency={cur} />
    </>
  );
}
