//! Reference cases `golden/plans/*.json` (format: golden/README.md).

use std::collections::BTreeMap;
use std::path::PathBuf;

use quantifynance_core::date::Date;
use quantifynance_core::holdings::{cash_book, Book, Position};
use quantifynance_core::plan::{
    build_universe, certainty_equivalent, futures, neutral_targets, run_plans, scenario_returns,
    shift_for, summarise, survival, sustainable_withdrawal, underlying_of, CrashCredit, Draw,
    Frame, Futures, FuturesSpec, LeverageRule, Plan, PlanRow, PlanSummary, Rates, Registry,
    RunOptions, Scenario, SecurityRow, Universe,
};
use quantifynance_core::tax::{AssetType, TaxLedger, TaxPolicy};
use serde_json::Value;

fn golden_dir() -> PathBuf {
    std::env::var_os("GOLDEN_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../golden"))
}

/// A number, null (NaN) or "inf"/"-inf".
fn num(v: &Value) -> f64 {
    match v {
        Value::Number(x) => x.as_f64().unwrap(),
        Value::Null => f64::NAN,
        Value::String(s) => match s.as_str() {
            "inf" => f64::INFINITY,
            "-inf" => f64::NEG_INFINITY,
            _ => panic!("not a number: {s:?}"),
        },
        _ => panic!("not a number: {v}"),
    }
}

fn nums(v: &Value) -> Vec<f64> {
    v.as_array().expect("array").iter().map(num).collect()
}

fn usizes(v: &Value) -> Vec<usize> {
    v.as_array()
        .expect("array")
        .iter()
        .map(|x| x.as_u64().unwrap() as usize)
        .collect()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .expect("array")
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect()
}

fn date(v: &Value) -> Date {
    v.as_str().expect("date string").parse().unwrap()
}

fn dates(v: &Value) -> Vec<Date> {
    v.as_array().expect("array").iter().map(date).collect()
}

fn from<T: serde::de::DeserializeOwned>(v: &Value) -> T {
    serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("{e}: {v}"))
}

/// Within `abs`, or 1e-9 relative.
fn close(a: f64, e: f64, abs: f64) -> bool {
    (a.is_nan() && e.is_nan()) || a == e || (a - e).abs() <= abs.max(1e-9 * a.abs().max(e.abs()))
}

const MONEY: f64 = 1e-6;
const TIGHT: f64 = 1e-12;

struct Check<'a> {
    case: &'a str,
    errors: Vec<String>,
}

impl Check<'_> {
    fn fail(&mut self, msg: String) {
        self.errors.push(format!("{}: {msg}", self.case));
    }

    fn scalar(&mut self, field: &str, a: f64, e: f64, abs: f64) {
        if !close(a, e, abs) {
            self.fail(format!("{field}: got {a}, expected {e}"));
        }
    }

    fn series(&mut self, field: &str, a: &[f64], e: &[f64], abs: f64) {
        if a.len() != e.len() {
            return self.fail(format!("{field}: length {} != {}", a.len(), e.len()));
        }
        if let Some(t) = (0..a.len()).find(|&t| !close(a[t], e[t], abs)) {
            self.fail(format!("{field}[{t}]: got {}, expected {}", a[t], e[t]));
        }
    }

    fn same<T: PartialEq + std::fmt::Debug>(&mut self, field: &str, a: T, e: T) {
        if a != e {
            self.fail(format!("{field}: got {a:?}, expected {e:?}"));
        }
    }

    /// `result` must be an error containing `expected["error"]`.
    fn error<T>(&mut self, result: Result<T, String>, expected: &Value) {
        let want = expected["error"].as_str().unwrap();
        match result {
            Ok(_) => self.fail(format!("expected an error containing {want:?}")),
            Err(e) if !e.contains(want) => self.fail(format!("error {e:?} lacks {want:?}")),
            Err(_) => {}
        }
    }
}

// --- inputs -------------------------------------------------------------------

fn frame(v: &Value) -> Frame {
    Frame {
        dates: dates(&v["dates"]),
        columns: strings(&v["columns"]),
        data: v["data"].as_array().unwrap().iter().map(nums).collect(),
    }
}

/// The ledger of a tax spec (export_golden `tax_spec`) after its events.
fn build_ledger(spec: &Value) -> TaxLedger {
    let assets = spec["assets"].as_array().unwrap();
    let names: Vec<String> = assets
        .iter()
        .map(|a| a["name"].as_str().unwrap().to_string())
        .collect();
    let types = assets.iter().map(from::<AssetType>).collect();
    let basiszins = spec["basiszins"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(y, r)| (y.parse().unwrap(), num(r)))
        .collect();
    let mut ledger = TaxLedger::new(
        names.clone(),
        types,
        basiszins,
        num(&spec["allowance"]),
        from::<TaxPolicy>(&spec["policy"]),
        num(&spec["personal_tax_rate"]),
    );
    let idx = |n: &str| names.iter().position(|x| x == n).unwrap();
    for ev in spec["events"].as_array().unwrap() {
        let d = date(&ev["date"]);
        match ev["op"].as_str().unwrap() {
            "mark" => {
                let prices: Vec<(usize, f64)> = ev["prices"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(k, p)| (idx(k), num(p)))
                    .collect();
                ledger.mark(d, &prices);
            }
            op @ ("buy" | "sell") => {
                let a = idx(ev["asset"].as_str().unwrap());
                let (q, p, f) = (num(&ev["shares"]), num(&ev["price"]), num(&ev["fee"]));
                if op == "buy" {
                    ledger.buy(a, d, q, p, f);
                } else {
                    ledger.sell(a, d, q, p, f);
                }
            }
            op => panic!("unsupported setup event {op:?}"),
        }
    }
    ledger
}

fn book(v: &Value, cash: Option<f64>) -> Book {
    let as_of = date(&v["as_of"]);
    let cash = cash.unwrap_or_else(|| num(&v["cash"]));
    let cb = &v["cash_book"];
    if !cb.is_null() {
        let basiszins: BTreeMap<i32, f64> = cb["basiszins"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(y, r)| (y.parse().unwrap(), num(r)))
            .collect();
        return cash_book(cash, as_of, basiszins, num(&cb["allowance"]));
    }
    let positions = v["positions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| Position {
            security: p["security"].as_str().unwrap().to_string(),
            shares: num(&p["shares"]),
            price: num(&p["price"]),
            value: num(&p["value"]),
            cost: num(&p["cost"]),
            taxable_gain: num(&p["taxable_gain"]),
            tax_if_sold_now: num(&p["tax_if_sold_now"]),
            weight: num(&p["weight"]),
        })
        .collect();
    Book {
        as_of,
        cash,
        ledger: build_ledger(&v["tax"]),
        lots: Vec::new(),
        positions,
        tax_check: Vec::new(),
        prices_now: v["prices_now"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, p)| (k.clone(), num(p)))
            .collect(),
    }
}

fn load(name: &str) -> Value {
    let path = golden_dir().join("plans").join(format!("{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn universe_from(input: &Value, cash: Option<f64>) -> (Book, Result<Universe, String>) {
    let b = book(&input["book"], cash);
    let securities: Vec<SecurityRow> = from(&input["securities"]);
    let registry: Registry = from(&input["registry"]);
    let own = (!input["own_prices"].is_null()).then(|| frame(&input["own_prices"]));
    let start = (!input["sample_start"].is_null()).then(|| date(&input["sample_start"]));
    let uni = build_universe(
        &b,
        &securities,
        &strings(&input["new_assets"]),
        &registry,
        &frame(&input["source_prices"]),
        own.as_ref(),
        start,
    );
    (b, uni)
}

/// The book and universe of the universe case a case refers to.
fn universe(input: &Value) -> (Book, Universe) {
    let cash = input.get("book_cash").filter(|v| !v.is_null()).map(num);
    let case = load(input["universe"].as_str().unwrap());
    let (b, uni) = universe_from(&case["input"], cash);
    (b, uni.expect("universe"))
}

fn make_futures(input: &Value, b: &Book, uni: &Universe) -> Result<Futures, String> {
    let spec: FuturesSpec = from(&input["futures"]);
    let windows: Vec<Vec<usize>> = match input["windows"].as_array() {
        Some(w) => w.iter().map(usizes).collect(),
        None => Vec::new(),
    };
    let draw = match input["rolling_step"].as_u64() {
        Some(step) => Draw::Rolling {
            step: step as usize,
        },
        None => Draw::Windows(&windows),
    };
    futures(b, uni, &spec, draw)
}

// --- cases --------------------------------------------------------------------

fn universe_case(c: &mut Check, input: &Value, exp: &Value) {
    let (_, uni) = universe_from(input, None);
    let uni = match uni {
        Ok(u) => u,
        Err(e) => return c.fail(format!("build_universe failed: {e}")),
    };
    c.same("columns", uni.columns.clone(), strings(&exp["columns"]));
    c.same("source", uni.source.clone(), strings(&exp["source"]));
    c.same("excluded", uni.excluded.clone(), strings(&exp["excluded"]));
    c.same("dates", uni.returns.dates.clone(), dates(&exp["dates"]));
    c.series(
        "prices_now",
        &uni.prices_now,
        &nums(&exp["prices_now"]),
        TIGHT,
    );
    let types: Vec<AssetType> = from(&exp["tax_types"]);
    c.same("tax_types", uni.tax_types.clone(), types);
    let er = exp["returns"].as_object().unwrap();
    c.same(
        "return sources",
        uni.returns.data.keys().cloned().collect::<Vec<_>>(),
        er.keys().cloned().collect(),
    );
    for (src, e) in er {
        if let Some(a) = uni.returns.data.get(src) {
            c.series(&format!("returns {src}"), a, &nums(e), 1e-15);
        }
    }
    let eu = exp["underlying"].as_object().unwrap();
    c.same(
        "underlying",
        uni.underlying.keys().cloned().collect::<Vec<_>>(),
        eu.keys().cloned().collect(),
    );
    for (src, e) in eu {
        if let Some(a) = uni.underlying.get(src) {
            c.series(&format!("underlying {src}"), a, &nums(e), 1e-15);
        }
    }
}

fn scenario_case(c: &mut Check, input: &Value, exp: &Value) {
    let (_, uni) = universe(input);
    let scenario: Scenario = from(&input["scenario"]);
    let yields: BTreeMap<String, f64> = from(&input["bond_yields"]);
    let financing: BTreeMap<String, Rates> = from(&input["financing"]);
    let periods: Option<Vec<(Date, Date)>> = from(&input["periods"]);
    let res = scenario_returns(&uni, &scenario, &yields, &financing, periods.as_deref());
    if exp.get("error").is_some() {
        return c.error(res, exp);
    }
    let out = match res {
        Ok(r) => r,
        Err(e) => return c.fail(format!("scenario_returns failed: {e}")),
    };
    c.same("dates", out.dates.clone(), dates(&exp["dates"]));
    let rows: Vec<usize> = out
        .dates
        .iter()
        .map(|d| uni.returns.dates.binary_search(d).unwrap())
        .collect();
    for (src, e) in exp["shift"].as_object().unwrap() {
        let (a, r) = (&out.data[src], &uni.returns.data[src]);
        let d: Vec<f64> = rows.iter().enumerate().map(|(k, &t)| a[k] - r[t]).collect();
        if e.is_null() {
            if d.iter().any(|x| *x != 0.0) {
                c.fail(format!("{src} is shifted, expected unshifted"));
            }
        } else {
            let want = vec![num(e); d.len()];
            c.series(&format!("shift {src}"), &d, &want, 1e-15);
        }
    }
    if let Some(t) = exp.get("targets") {
        let a = neutral_targets(out.data.keys(), &uni.meta, &yields).unwrap();
        let e: BTreeMap<String, f64> = from(t);
        c.same("targets", a.keys().collect::<Vec<_>>(), e.keys().collect());
        for (k, v) in &e {
            c.scalar(&format!("target {k}"), a[k], *v, TIGHT);
        }
    }
}

fn shift_for_case(c: &mut Check, input: &Value, exp: &Value) {
    let want = nums(&exp["shift"]);
    for (k, case) in input["cases"].as_array().unwrap().iter().enumerate() {
        let d = shift_for(
            &nums(&case["r"]),
            num(&case["target"]),
            num(&case["bars_per_year"]),
        );
        c.scalar(&format!("shift {k}"), d, want[k], 1e-15);
    }
}

fn underlying_case(c: &mut Check, input: &Value, exp: &Value) {
    let registry: Registry = from(&input["registry"]);
    let keys = strings(&input["keys"]);
    for (k, e) in keys.iter().zip(exp["underlying"].as_array().unwrap()) {
        let want = (e[0].as_str().map(str::to_string), num(&e[1]));
        c.same(k, underlying_of(k, &registry), want);
    }
}

fn futures_case(c: &mut Check, input: &Value, exp: &Value) {
    let (b, uni) = universe(input);
    let res = make_futures(input, &b, &uni);
    if exp.get("error").is_some() {
        return c.error(res, exp);
    }
    let fut = match res {
        Ok(f) => f,
        Err(e) => return c.fail(format!("futures failed: {e}")),
    };
    let n = fut.columns.len();
    c.same("dates", fut.dates.clone(), dates(&exp["dates"]));
    c.same(
        "month_starts",
        fut.month_starts.clone(),
        usizes(&exp["month_starts"]),
    );
    c.series("shares0", &fut.shares0, &nums(&exp["shares0"]), TIGHT);
    c.series("current_w", &fut.current_w, &nums(&exp["current_w"]), TIGHT);
    c.scalar(
        "start_value",
        fut.start_value,
        num(&exp["start_value"]),
        MONEY,
    );
    c.series("cost_bps", &fut.cost_bps, &nums(&exp["cost_bps"]), TIGHT);
    c.same(
        "n_paths",
        fut.info.n_paths,
        exp["n_paths"].as_u64().unwrap() as usize,
    );
    c.same(
        "sample",
        fut.info.sample.as_str(),
        exp["sample"].as_str().unwrap(),
    );
    let starts = (!exp["window_starts"].is_null()).then(|| dates(&exp["window_starts"]));
    c.same("window_starts", fut.info.window_starts.clone(), starts);
    let rows = usizes(&exp["path_rows"]);
    for (p, e) in exp["paths"].as_array().unwrap().iter().enumerate() {
        let Some(path) = fut.paths.get(p) else {
            return c.fail(format!("no path {p}"));
        };
        for (k, &t) in rows.iter().enumerate() {
            c.series(
                &format!("path {p} bar {t}"),
                &path[t * n..(t + 1) * n],
                &nums(&e[k]),
                1e-9,
            );
        }
    }
    let history: Vec<f64> = exp["history"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(nums)
        .collect();
    c.series("history", &fut.history, &history, 1e-9);
    c.same(
        "history_dates",
        fut.history_dates.clone(),
        dates(&exp["history_dates"]),
    );
}

fn row_check(c: &mut Check, k: usize, a: &PlanRow, e: &Value) {
    let f = format!("row {k} ({} path {})", a.plan, a.path);
    c.same(&format!("row {k} path/plan"), (a.path, a.plan.as_str()), {
        (
            e["path"].as_u64().unwrap() as usize,
            e["plan"].as_str().unwrap(),
        )
    });
    c.scalar(
        &format!("{f} liquidation_value"),
        a.liquidation_value,
        num(&e["liquidation_value"]),
        MONEY,
    );
    c.scalar(
        &format!("{f} paid_in"),
        a.paid_in,
        num(&e["paid_in"]),
        MONEY,
    );
    c.scalar(
        &format!("{f} tax_paid"),
        a.tax_paid,
        num(&e["tax_paid"]),
        MONEY,
    );
    c.scalar(
        &format!("{f} n_trades"),
        a.n_trades as f64,
        num(&e["n_trades"]),
        0.0,
    );
    c.scalar(
        &format!("{f} n_rebalances"),
        a.n_rebalances as f64,
        num(&e["n_rebalances"]),
        0.0,
    );
    c.scalar(
        &format!("{f} max_drawdown"),
        a.max_drawdown,
        num(&e["max_drawdown"]),
        1e-9,
    );
    match (&a.credit, e["credit"].is_null()) {
        (None, true) => {}
        (Some(cr), false) => {
            let ec = &e["credit"];
            c.scalar(
                &format!("{f} draws"),
                cr.draws as f64,
                num(&ec["draws"]),
                0.0,
            );
            c.scalar(
                &format!("{f} margin_calls"),
                cr.margin_calls as f64,
                num(&ec["margin_calls"]),
                0.0,
            );
            c.scalar(
                &format!("{f} interest_paid"),
                cr.interest_paid,
                num(&ec["interest_paid"]),
                MONEY,
            );
        }
        _ => c.fail(format!("{f}: credit fields on one side only")),
    }
    match (&a.income, e["income"].is_null()) {
        (None, true) => {}
        (Some(i), false) => {
            let ei = &e["income"];
            for (name, v, abs) in [
                ("years_to_switch", i.years_to_switch, TIGHT),
                ("switch_value", i.switch_value, MONEY),
                ("switch_tax", i.switch_tax, MONEY),
                ("shortfall", i.shortfall, MONEY),
                ("years_to_shortfall", i.years_to_shortfall, TIGHT),
                ("real_end_value", i.real_end_value, MONEY),
            ] {
                c.scalar(&format!("{f} {name}"), v, num(&ei[name]), abs);
            }
        }
        _ => c.fail(format!("{f}: income fields on one side only")),
    }
    match (&a.curve, e["curve"].is_null()) {
        (None, true) => {}
        (Some(cv), false) => c.series(&format!("{f} curve"), cv, &nums(&e["curve"]), MONEY),
        _ => c.fail(format!("{f}: curve on one side only")),
    }
    c.series(
        &format!("{f} years_to"),
        &a.years_to,
        &nums(&e["years_to"]),
        TIGHT,
    );
}

fn summary_check(c: &mut Check, a: &[PlanSummary], e: &Value) {
    let e = e.as_array().unwrap();
    if a.len() != e.len() {
        return c.fail(format!("summary: {} plans != {}", a.len(), e.len()));
    }
    for (s, e) in a.iter().zip(e) {
        c.same("summary plan", s.plan.as_str(), e["plan"].as_str().unwrap());
        for (name, v, abs) in [
            ("wealth_p5", s.wealth_p5, MONEY),
            ("wealth_p50", s.wealth_p50, MONEY),
            ("wealth_p95", s.wealth_p95, MONEY),
            ("cagr_p50", s.cagr_p50, TIGHT),
            ("max_dd_p50", s.max_dd_p50, TIGHT),
            ("max_dd_p5", s.max_dd_p5, TIGHT),
            ("tax_paid_p50", s.tax_paid_p50, MONEY),
            ("trades_p50", s.trades_p50, 0.0),
        ] {
            c.scalar(&format!("summary {} {name}", s.plan), v, num(&e[name]), abs);
        }
        match (&s.vs_benchmark, e["vs_benchmark"].is_null()) {
            (None, true) => {}
            (Some(v), false) => {
                let ev = &e["vs_benchmark"];
                c.scalar(
                    &format!("summary {} p_better", s.plan),
                    v.p_better,
                    num(&ev["p_better"]),
                    TIGHT,
                );
                c.scalar(
                    &format!("summary {} median_gain", s.plan),
                    v.median_gain,
                    num(&ev["median_gain"]),
                    MONEY,
                );
            }
            _ => c.fail(format!("summary {}: benchmark on one side only", s.plan)),
        }
    }
}

fn run_case(c: &mut Check, input: &Value, exp: &Value) {
    let (b, uni) = universe(input);
    let fut = match make_futures(input, &b, &uni) {
        Ok(f) => f,
        Err(e) => return c.fail(format!("futures failed: {e}")),
    };
    let plans: Vec<(String, Plan)> = from(&input["plans"]);
    let opts = RunOptions {
        order_fee: num(&input["order_fee"]),
        hit_levels: nums(&input["hit_levels"]),
        curves: input["curves"].as_bool().unwrap(),
    };
    let rows = match run_plans(&fut, &b, &uni, &plans, &opts, 0..fut.paths.len()) {
        Ok(r) => r,
        Err(e) => return c.fail(format!("run_plans failed: {e}")),
    };
    c.scalar(
        "start_value",
        fut.start_value,
        num(&exp["start_value"]),
        MONEY,
    );
    let er = exp["rows"].as_array().unwrap();
    if rows.len() != er.len() {
        return c.fail(format!("rows: {} != {}", rows.len(), er.len()));
    }
    for (k, (a, e)) in rows.iter().zip(er).enumerate() {
        row_check(c, k, a, e);
    }
    let s = summarise(
        &rows,
        fut.start_value,
        num(&exp["years"]),
        input["benchmark"].as_str().unwrap(),
    );
    summary_check(c, &s, &exp["summary"]);
    if let Some(sv) = input.get("survival") {
        let got = survival(
            &rows,
            num(&exp["years"]),
            num(&sv["age"]),
            &nums(&sv["ages"]),
        );
        let e = exp["survival"].as_array().unwrap();
        c.same("survival plans", got.len(), e.len());
        for (a, e) in got.iter().zip(e) {
            c.same(
                "survival plan",
                a.plan.as_str(),
                e["plan"].as_str().unwrap(),
            );
            c.series(
                &format!("{} lasts_to", a.plan),
                &a.lasts_to,
                &nums(&e["lasts_to"]),
                TIGHT,
            );
            c.scalar(
                &format!("{} median_depletion_age", a.plan),
                a.median_depletion_age.unwrap_or(f64::NAN),
                num(&e["median_depletion_age"]),
                TIGHT,
            );
        }
    }
}

fn sustainable_case(c: &mut Check, input: &Value, exp: &Value) {
    let (b, uni) = universe(input);
    let fut = match make_futures(input, &b, &uni) {
        Ok(f) => f,
        Err(e) => return c.fail(format!("futures failed: {e}")),
    };
    let plan: Plan = from(&input["plan"]);
    let got: Vec<f64> = nums(&input["confidences"])
        .into_iter()
        .map(|q| {
            sustainable_withdrawal(
                &fut,
                &b,
                &uni,
                &plan,
                q,
                num(&input["order_fee"]),
                num(&input["tol"]),
            )
            .unwrap()
        })
        .collect();
    c.series("monthly_net", &got, &nums(&exp["monthly_net"]), MONEY);
}

fn prices_of(v: &Value) -> Vec<f64> {
    v.as_array().unwrap().iter().flat_map(nums).collect()
}

fn crash_signals_case(c: &mut Check, input: &Value, exp: &Value) {
    let (d, cols, p) = (
        dates(&input["dates"]),
        strings(&input["columns"]),
        prices_of(&input["prices"]),
    );
    let bars = |v: &[bool]| (0..v.len()).filter(|&t| v[t]).collect::<Vec<usize>>();
    let variants = input["variants"].as_array().unwrap();
    for (k, (v, e)) in variants
        .iter()
        .zip(exp["signals"].as_array().unwrap())
        .enumerate()
    {
        let cc: CrashCredit = from(&v["credit"]);
        let start = v["start"].as_u64().unwrap() as usize;
        let (draw, repay) = cc.signals(&p, &d, &cols, start).unwrap();
        c.same(
            &format!("variant {k} draw"),
            bars(&draw),
            usizes(&e["draw"]),
        );
        c.same(
            &format!("variant {k} repay"),
            bars(&repay),
            usizes(&e["repay"]),
        );
    }
}

fn leverage_rule_case(c: &mut Check, input: &Value, exp: &Value) {
    let (d, cols, p) = (
        dates(&input["dates"]),
        strings(&input["columns"]),
        prices_of(&input["prices"]),
    );
    let n = cols.len();
    let rules = input["rules"].as_array().unwrap();
    for (k, (r, e)) in rules
        .iter()
        .zip(exp["weights"].as_array().unwrap())
        .enumerate()
    {
        let rule: LeverageRule = from(r);
        let w = match rule.weights(&p, &d, &cols) {
            Ok(w) => w,
            Err(err) => return c.fail(format!("rule {k}: {err}")),
        };
        let mut want = Vec::with_capacity(w.len());
        let segs = e.as_array().unwrap();
        for t in 0..d.len() {
            let seg = segs
                .iter()
                .rev()
                .find(|s| s[0].as_u64().unwrap() as usize <= t)
                .unwrap();
            want.extend(nums(&seg[1]));
        }
        if let Some(t) = (0..w.len()).find(|&j| !close(w[j], want[j], TIGHT)) {
            c.fail(format!(
                "rule {k} bar {}: got {:?}, expected {:?}",
                t / n,
                &w[t / n * n..t / n * n + n],
                &want[t / n * n..t / n * n + n]
            ));
        }
    }
}

fn summarise_case(c: &mut Check, input: &Value, exp: &Value) {
    let rows: Vec<PlanRow> = input["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| PlanRow {
            path: r["path"].as_u64().unwrap() as usize,
            plan: r["plan"].as_str().unwrap().to_string(),
            liquidation_value: num(&r["liquidation_value"]),
            paid_in: num(&r["paid_in"]),
            tax_paid: num(&r["tax_paid"]),
            n_trades: r["n_trades"].as_u64().unwrap() as usize,
            max_drawdown: num(&r["max_drawdown"]),
            ..PlanRow::default()
        })
        .collect();
    let s = summarise(
        &rows,
        num(&input["start_value"]),
        num(&input["years"]),
        input["benchmark"].as_str().unwrap(),
    );
    summary_check(c, &s, &exp["summary"]);
}

fn certainty_equivalent_case(c: &mut Check, input: &Value, exp: &Value) {
    let gammas = nums(&input["gammas"]);
    let wealths = input["wealth"].as_array().unwrap();
    for (k, (w, e)) in wealths
        .iter()
        .zip(exp["ce"].as_array().unwrap())
        .enumerate()
    {
        let want = nums(e);
        for (g, x) in gammas.iter().zip(want) {
            c.scalar(
                &format!("wealth {k} gamma {g}"),
                certainty_equivalent(&nums(w), *g),
                x,
                1e-15,
            );
        }
    }
}

fn run(name: &str, case: &Value) -> Vec<String> {
    let input = &case["input"];
    let exp = &case["expected"];
    let mut c = Check {
        case: name,
        errors: Vec::new(),
    };
    match input["kind"].as_str().unwrap() {
        "universe" => universe_case(&mut c, input, exp),
        "scenario" => scenario_case(&mut c, input, exp),
        "shift_for" => shift_for_case(&mut c, input, exp),
        "underlying" => underlying_case(&mut c, input, exp),
        "futures" => futures_case(&mut c, input, exp),
        "run" => run_case(&mut c, input, exp),
        "sustainable" => sustainable_case(&mut c, input, exp),
        "crash_signals" => crash_signals_case(&mut c, input, exp),
        "leverage_rule" => leverage_rule_case(&mut c, input, exp),
        "summarise" => summarise_case(&mut c, input, exp),
        "certainty_equivalent" => certainty_equivalent_case(&mut c, input, exp),
        k => c.fail(format!("unknown kind {k:?}")),
    }
    c.errors
}

#[test]
fn plan_reference_cases() {
    let dir = golden_dir().join("plans");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no reference cases in {}", dir.display());
    let only = std::env::var("GOLDEN_CASE").ok();
    let mut errors = Vec::new();
    let mut ran = 0;
    for path in &paths {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        if only.as_deref().is_some_and(|o| !name.contains(o)) {
            continue;
        }
        let case: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let errs = std::panic::catch_unwind(|| run(&name, &case))
            .unwrap_or_else(|_| vec![format!("{name}: panicked")]);
        println!("{} {name}", if errs.is_empty() { "ok  " } else { "FAIL" });
        errors.extend(errs.into_iter().take(10));
        ran += 1;
    }
    assert!(
        errors.is_empty(),
        "{} mismatches in {ran} cases:\n{}",
        errors.len(),
        errors.join("\n")
    );
}
