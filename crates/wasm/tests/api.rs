//! The wasm glue, natively: a backtest, a GP run driven like the tab does
//! (pending split across "workers", tell, result), and a depot report.

use quantifynance_import::series::parse_series;
use quantifynance_wasm::api;
use serde_json::{json, Value};

fn csv() -> String {
    weekdays(800)
}

fn weekdays(bars: usize) -> String {
    let mut s = String::from("date,a,b,cash_rate\n");
    let mut d = quantifynance_core::date::Date::new(2018, 1, 1).unwrap();
    let (mut a, mut b) = (100.0, 50.0);
    for t in 0..bars {
        while d.weekday() >= 5 {
            d = d.add_days(1);
        }
        a *= 1.0 + 0.0004 + 0.01 * ((t * 7919 % 13) as f64 / 13.0 - 0.5);
        b *= 1.0 + 0.0001 + 0.004 * ((t * 104729 % 11) as f64 / 11.0 - 0.5);
        s += &format!("{d},{a:.6},{b:.6},0.01\n");
        d = d.add_days(1);
    }
    s
}

fn run() -> Value {
    json!({"start": "2018-06-01", "cost_bps": 8,
           "tax": {"assets": {"b": "bond_fund"}, "basiszins": {"2023": 0.0255}}})
}

#[test]
fn backtest_reports_after_tax_run() {
    let m = parse_series(&csv()).unwrap();
    let strategy = json!({"root": {"kind": "weights", "mix": [["a", 0.6], ["b", 0.4]]},
                          "rebalance": {"band": 0.05}});
    let out: Value = serde_json::from_str(
        &api::backtest(&m, &strategy.to_string(), &run().to_string()).unwrap(),
    )
    .unwrap();
    assert_eq!(out["dates"][0], "2018-06-01");
    assert_eq!(
        out["dates"].as_array().unwrap().len(),
        out["equity"].as_array().unwrap().len()
    );
    assert!(
        out["liquidation_value"].as_f64().unwrap()
            < out["equity"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()
                .as_f64()
                .unwrap()
    );
    assert!(out["metrics"]["sharpe"].is_number());
    let bad = json!({"root": {"kind": "weights", "mix": [["zz", 1.0]]}});
    assert!(api::backtest(&m, &bad.to_string(), "{}")
        .unwrap_err()
        .contains("zz"));
}

#[test]
fn gp_runs_through_the_glue_like_the_tab() {
    // Ten years of weekdays to December 2027: the last 20 %, at least three
    // years, are held out.
    let m = parse_series(&weekdays(2610)).unwrap();
    let spec = json!({"run": run(), "grammar": {"assets": ["a", "b"], "max_depth": 4},
                      "population": 8, "generations": 2, "objective": "cagr", "shapes": 1, "stage2_budget": 16, "seed": 3,
                      "aggregate": "p25", "bench": {"train_boot": 2}})
    .to_string();
    let gp = search(&m, &spec);
    let res: Value = serde_json::from_str(&api::gp_result(&gp, &m, &spec).unwrap()).unwrap();
    assert!(!res["front"].as_array().unwrap().is_empty());
    api::check(&m, &res["best"].to_string()).unwrap();
    let split = api::holdout(&m, &run().to_string(), "{}").unwrap();
    assert_eq!(res["split"], split.as_str());
    assert!(
        split.as_str() > "2024-12-01" && split.as_str() < "2025-01-31",
        "{split}"
    );
    let pbo = f(&res["pbo"]);
    assert!((0.0..=1.0).contains(&pbo));
    assert!((0.0..=1.0).contains(&f(&res["spa_pvalue"])));
    let no_assets = spec.replace(r#""assets":["a","b"]"#, r#""assets":[]"#);
    assert!(api::gp_new(&no_assets).unwrap_err().contains("assets"));
    let short = parse_series(&csv()).unwrap();
    assert!(api::GpEval::new(&short, &spec)
        .err()
        .unwrap()
        .contains("too short"));
}

/// A GP run driven like the tab: pending split across "workers", tell.
fn search(m: &quantifynance_core::engine::Market, spec: &str) -> quantifynance_search::gp::GpState {
    let mut gp = api::gp_new(spec).unwrap();
    let mut eval = api::GpEval::new(m, spec).unwrap();
    while !gp.done() {
        let pending: Vec<Value> = serde_json::from_str(&api::gp_pending(&gp)).unwrap();
        let mut fitness: Vec<Value> = Vec::new();
        for chunk in pending.chunks(3) {
            let part = eval
                .evaluate(&Value::Array(chunk.to_vec()).to_string())
                .unwrap();
            fitness.extend(serde_json::from_str::<Vec<Value>>(&part).unwrap());
        }
        let stats: Value = serde_json::from_str(
            &api::gp_tell(&mut gp, &Value::Array(fitness).to_string()).unwrap(),
        )
        .unwrap();
        assert!(stats["front_size"].as_u64().unwrap() >= 1);
    }
    gp
}

#[test]
fn spa_compares_with_the_searchs_first_asset() {
    let m = parse_series(&weekdays(2610)).unwrap();
    let spec = |bench: Value| {
        json!({"run": run(), "grammar": {"assets": ["b"], "max_depth": 3},
               "population": 8, "generations": 1, "objective": "cagr", "shapes": 1, "stage2_budget": 16, "seed": 3, "bench": bench})
        .to_string()
    };
    let spa = |s: &str| {
        let res: Value =
            serde_json::from_str(&api::gp_result(&search(&m, s), &m, s).unwrap()).unwrap();
        res["spa_pvalue"].clone()
    };
    let (default, b) = (
        spa(&spec(json!({"train_boot": 1}))),
        spa(&spec(json!({"train_boot": 1, "benchmark": "b"}))),
    );
    assert_eq!(default, b);
    assert_ne!(spa(&spec(json!({"train_boot": 1, "benchmark": "a"}))), b);
}

fn small_bench() -> Value {
    json!({"n_boot": 4, "n_synthetic": 2, "horizon_years": 3, "objective": "sharpe",
           "synthetic": [{"kind": "parametric", "years": 2, "nu": 5},
                         {"kind": "regime_switch", "years": 2},
                         {"kind": "stagnation", "years": 2, "annual": 0.0},
                         {"kind": "wraparound", "years": 2}]})
}

#[test]
fn bench_reports_every_part() {
    let m = parse_series(&weekdays(2610)).unwrap();
    let out: Value = serde_json::from_str(
        &api::bench(
            &m,
            &trend().to_string(),
            &run().to_string(),
            &small_bench().to_string(),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(out["objective"], "sharpe");
    assert_eq!(out["benchmark"], "a");
    assert!(out["holdout"]["strategy"]["cagr"].is_number());
    assert_eq!(out["periods"].as_array().unwrap().len(), 5);
    assert_eq!(out["boot"]["n"], 4);
    assert!(out["starts"]["n"].as_u64().unwrap() >= 5);
    assert_eq!(out["synthetic"].as_array().unwrap().len(), 4);
    assert_eq!(out["synthetic"][0][1]["n"], 2);
    assert_eq!(out["sensitivity"].as_array().unwrap().len(), 5);
    assert!(out["crises"].is_array());
    assert!(api::bench(
        &m,
        &trend().to_string(),
        &run().to_string(),
        r#"{"objective": "x"}"#
    )
    .unwrap_err()
    .contains("objective"));
}

/// A loaded series the rule does not name, listed late, leaves the bench
/// as it is: resampling draws from the years the rule's assets share.
#[test]
fn an_unused_late_series_does_not_narrow_the_bench() {
    let base = weekdays(2610);
    let late: String = base
        .lines()
        .enumerate()
        .map(|(t, l)| match t {
            0 => format!("{l},c\n"),
            t if t < 2000 => format!("{l},\n"),
            t => format!("{l},{}\n", 10.0 + (t % 3) as f64),
        })
        .collect();
    let bench = |csv: &str| -> Value {
        let m = parse_series(csv).unwrap();
        let out = api::bench(
            &m,
            &trend().to_string(),
            &run().to_string(),
            &small_bench().to_string(),
        )
        .unwrap();
        let mut v: Value = serde_json::from_str(&out).unwrap();
        v.as_object_mut().unwrap().remove("crises");
        v
    };
    let (plain, with_c) = (bench(&base), bench(&late));
    assert_eq!(plain["boot"], with_c["boot"]);
    assert_eq!(plain["synthetic"], with_c["synthetic"]);
}

#[test]
fn gp_cpcv_tests_the_search_on_every_split() {
    let m = parse_series(&weekdays(2610)).unwrap();
    let spec = json!({"run": run(), "grammar": {"assets": ["a", "b"], "max_depth": 3},
                      "population": 6, "generations": 1, "objective": "cagr", "shapes": 1, "stage2_budget": 16, "seed": 1,
                      "bench": {"train_boot": 1}})
    .to_string();
    let c = r#"{"groups": 4, "test_groups": 2}"#;
    let rows: Vec<Value> = (0..6)
        .map(|k| serde_json::from_str(&api::gp_cpcv_split(&m, &spec, c, k).unwrap()).unwrap())
        .collect();
    let out: Value = serde_json::from_str(
        &api::gp_cpcv_paths(
            &m,
            &spec,
            c,
            &Value::Array(rows.clone()).to_string(),
            r#"[{"name": "half a", "strategy": {"root": {"kind": "weights", "mix": [["a", 0.5]]}, "rebalance": {}}}]"#,
        )
        .unwrap(),
    )
    .unwrap();
    let paths = out["paths"].as_array().unwrap();
    assert_eq!(paths.len(), 3);
    for p in paths {
        assert_eq!(p["runs"][0]["name"], "chosen");
        assert_eq!(p["runs"].as_array().unwrap().len(), 4);
        assert_eq!(
            p["runs"][3]["name"], "half a",
            "a pinned rule joins the benchmarks"
        );
    }
    assert_eq!(out["splits"].as_array().unwrap().len(), 6);
    let split = api::holdout(&m, &run().to_string(), "{}").unwrap();
    assert!(
        out["to"].as_str().unwrap() < split.as_str(),
        "the holdout stays out"
    );
    assert!(api::gp_cpcv_split(&m, &spec, c, 6)
        .unwrap_err()
        .contains("no split"));
}

#[test]
fn depot_report_from_generic_csv() {
    let csv = "date,kind,security,shares,price\n2022-01-03,buy,BTC,0.5,30000\n2022-02-01,sell,BTC,0.2,35000\n";
    let out: Value = serde_json::from_str(
        &api::depot_report(csv, "generic", "2022-03-01", "{}", 1000.0, "{}", "").unwrap(),
    )
    .unwrap();
    let pos = &out["positions"][0];
    assert_eq!(pos["security"], "BTC");
    assert!((pos["shares"].as_f64().unwrap() - 0.3).abs() < 1e-12);
    assert!(api::depot_report(csv, "xls", "2022-03-01", "{}", 1000.0, "{}", "").is_err());
    let crypto: Value = serde_json::from_str(
        &api::depot_report(
            csv,
            "generic",
            "2022-03-01",
            "{}",
            1000.0,
            r#"{"BTC":"crypto"}"#,
            "",
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(crypto["securities"][0]["tax_type"], "crypto");
    let priced: Value = serde_json::from_str(
        &api::depot_report(
            csv,
            "generic",
            "2022-03-01",
            "{}",
            1000.0,
            "{}",
            r#"{"BTC":[["2022-02-28",40000]]}"#,
        )
        .unwrap(),
    )
    .unwrap();
    assert!((priced["positions"][0]["value"].as_f64().unwrap() - 0.3 * 40000.0).abs() < 1e-6);
    assert_eq!(priced["priced"][0], "BTC");
    assert!(api::depot_report(
        csv,
        "generic",
        "2022-03-01",
        "{}",
        1000.0,
        r#"{"BTC":"nope"}"#,
        ""
    )
    .is_err());
}

fn trend() -> Value {
    json!({"root": {"kind": "if",
        "cond": {"kind": "compare", "op": "gt", "left": {"kind": "price", "asset": "a"},
                 "right": {"kind": "signal", "signal": "sma", "asset": "a", "period": 50}},
        "then": {"kind": "weights", "mix": [["a", 1.0]]},
        "otherwise": {"kind": "weights", "mix": []}}})
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn floats(v: &Value) -> Vec<f64> {
    v.as_array().unwrap().iter().map(f).collect()
}

#[test]
fn evaluate_compares_with_buy_and_hold_and_fans_out() {
    let m = parse_series(&csv()).unwrap();
    let (s, r) = (trend().to_string(), run().to_string());
    let spec = json!({"benchmark": "a", "max_points": 100,
                      "fan": {"years": 2, "paths": 40, "seed": 1}})
    .to_string();
    let text = api::evaluate(&m, &s, &r, &spec).unwrap();
    let out: Value = serde_json::from_str(&text).unwrap();
    let bt: Value = serde_json::from_str(&api::backtest(&m, &s, &r).unwrap()).unwrap();

    let dates = out["dates"].as_array().unwrap();
    assert!(dates.len() <= 100 && dates.len() > 50, "{}", dates.len());
    assert_eq!(out["bars"], bt["dates"].as_array().unwrap().len());
    assert_eq!(dates[0], bt["dates"][0]);
    assert_eq!(dates.last(), bt["dates"].as_array().unwrap().last());
    for (key, held) in [("strategy", false), ("benchmark", true)] {
        let e = &out[key];
        for series in ["equity", "drawdown", "exposure"] {
            assert_eq!(
                e[series].as_array().unwrap().len(),
                dates.len(),
                "{key} {series}"
            );
        }
        let eq = floats(&e["equity"]);
        let dd = floats(&e["drawdown"]);
        assert!(dd.iter().all(|d| *d <= 0.0));
        let deepest = dd.iter().copied().fold(0.0, f64::min);
        assert!((deepest - f(&e["metrics"]["max_drawdown"])).abs() < 1e-12);
        let tim = f(&e["time_in_market"]);
        assert!(
            if held {
                (tim - 1.0).abs() < 1e-12
            } else {
                tim > 0.1 && tim < 0.9
            },
            "{tim}"
        );
        let years: f64 = e["years"]
            .as_array()
            .unwrap()
            .iter()
            .map(|y| 1.0 + f(&y["return"]))
            .product();
        assert!((years - eq[eq.len() - 1] / eq[0]).abs() < 1e-9);
        let one = &e["rolling"][0];
        assert_eq!(one["years"], 1);
        assert_eq!(f(&one["best"]), f(&e["best_12m"]));
        assert!(f(&one["worst"]) <= f(&one["median"]) && f(&one["median"]) <= f(&one["best"]));
        // 800 weekdays from June 2018: 1-year windows, none of 3, 5 or 10 years.
        assert_eq!(e["rolling"].as_array().unwrap().len(), 1);
        assert!(f(&e["volatility"]) > 0.0);
    }
    assert_eq!(
        out["strategy"]["liquidation_value"],
        bt["liquidation_value"]
    );
    assert_eq!(out["strategy"]["metrics"], bt["metrics"]);

    let fan = &out["fan"];
    let years = floats(&fan["years"]);
    assert_eq!(years[0], 0.0);
    assert!((years[years.len() - 1] - 2.0).abs() < 0.01, "{years:?}");
    assert_eq!(fan["dates"][0], *dates.last().unwrap());
    for key in ["strategy", "benchmark"] {
        let q: Vec<Vec<f64>> = ["p10", "p25", "p50", "p75", "p90"]
            .iter()
            .map(|p| floats(&fan[key]["equity"][p]))
            .collect();
        assert!(q.iter().all(|v| v.len() == years.len()));
        assert_eq!(q[0][0], q[4][0], "every path starts from the same value");
        for t in 0..years.len() {
            assert!(q.windows(2).all(|w| w[0][t] <= w[1][t]));
        }
        assert!(q[0][years.len() - 1] < q[4][years.len() - 1]);
        let liq = &fan[key]["liquidation_value"];
        assert!(f(&liq["p10"]) <= f(&liq["p50"]) && f(&liq["p50"]) <= f(&liq["p90"]));
    }

    assert_eq!(api::evaluate(&m, &s, &r, &spec).unwrap(), text, "seeded");
    let other = spec.replace(r#""seed":1"#, r#""seed":2"#);
    assert_ne!(api::evaluate(&m, &s, &r, &other).unwrap(), text);
    let no_fan: Value =
        serde_json::from_str(&api::evaluate(&m, &s, &r, r#"{"benchmark": "b"}"#).unwrap()).unwrap();
    assert!(no_fan["fan"].is_null());
    assert!(api::evaluate(&m, &s, &r, r#"{"benchmark": "zz"}"#)
        .unwrap_err()
        .contains("zz"));
}

#[test]
fn evaluate_reports_risk_against_the_benchmark_and_in_todays_money() {
    let m = parse_series(&csv()).unwrap();
    let r = run().to_string();
    let spec = json!({"benchmark": "a", "inflation": 0.03}).to_string();
    let own = json!({"root": {"kind": "weights", "mix": [["a", 1.0]]}}).to_string();
    let same: Value = serde_json::from_str(&api::evaluate(&m, &own, &r, &spec).unwrap()).unwrap();
    let rel = &same["relative"];
    assert!((f(&rel["beta"]) - 1.0).abs() < 1e-9, "{rel}");
    assert!(f(&rel["tracking_error"]) < 1e-9 && f(&rel["alpha"]).abs() < 1e-9);

    let out: Value =
        serde_json::from_str(&api::evaluate(&m, &trend().to_string(), &r, &spec).unwrap()).unwrap();
    let rel = &out["relative"];
    assert!(f(&rel["beta"]) > 0.0 && f(&rel["beta"]) < 1.0, "{rel}");
    assert!(f(&rel["tracking_error"]) > 0.0 && rel["information_ratio"].is_number());
    for key in ["strategy", "benchmark"] {
        let e = &out[key];
        assert!(
            f(&e["cvar_95"]) >= f(&e["var_95"]) && f(&e["var_95"]) > 0.0,
            "{key}"
        );
        let vol = e["rolling_vol"].as_array().unwrap();
        assert_eq!(vol.len(), out["dates"].as_array().unwrap().len());
        assert!(vol[0].is_null() && vol.last().unwrap().is_number());
        // 3 % inflation over the window: today's money is worth less.
        let years = (out["bars"].as_f64().unwrap() - 1.0) / 260.0;
        let real = &e["real"];
        let want = f(&e["liquidation_value"]) / 1.03f64.powf(years);
        assert!(
            (f(&real["liquidation_value"]) / want - 1.0).abs() < 0.01,
            "{real}"
        );
        assert!(f(&real["cagr"]) < f(&e["metrics"]["cagr"]));
    }
}

/// Timing on demo-sized data (26 years of weekdays, 1000 paths x 10 years):
/// `cargo test --release -p quantifynance-wasm --test api -- --ignored --nocapture`.
#[test]
#[ignore]
fn evaluate_timing() {
    let m = parse_series(&weekdays(26 * 261)).unwrap();
    let s = trend().to_string();
    let t = std::time::Instant::now();
    api::evaluate(&m, &s, r#"{"cost_bps": 8}"#, r#"{"benchmark": "a"}"#).unwrap();
    println!("without fan: {:?}", t.elapsed());
    let spec = json!({"benchmark": "a", "fan": {"years": 10, "paths": 1000}}).to_string();
    let t = std::time::Instant::now();
    let out = api::evaluate(&m, &s, r#"{"cost_bps": 8}"#, &spec).unwrap();
    println!("with fan: {:?}, {} bytes", t.elapsed(), out.len());
}

#[test]
fn leverage_fits_the_gap_and_splices_onto_the_real_fund() {
    let m = parse_series(&weekdays(600)).unwrap();
    let dates: Vec<String> = m.dates.iter().map(|d| d.to_string()).collect();
    let index: Vec<f64> = (0..600).map(|t| m.prices[t * 2]).collect();
    let spec = json!({"factor": 2.0, "currency": "eur", "ter": 0.006});
    let plain: Value = serde_json::from_str(
        &api::leverage(
            &json!({"dates": dates, "index": index, "rate": vec![0.02; 600], "spec": spec})
                .to_string(),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(plain["fit"].is_null());
    let projected: Vec<f64> = plain["prices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect();
    assert_eq!(projected[0], 100.0);
    // The real fund from bar 400, trailing the projection by 1% a year.
    let real: Vec<Value> = (0..600)
        .map(|t| {
            if t < 400 {
                Value::Null
            } else {
                let years = (m.dates[t].days() - m.dates[400].days()) as f64 / 365.25;
                json!(projected[t] * 0.3 * (-0.01 * years).exp())
            }
        })
        .collect();
    let out: Value = serde_json::from_str(
        &api::leverage(
            &json!({"dates": dates, "index": index, "rate": vec![0.02; 600], "real": real, "spec": spec}).to_string(),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(
        (out["fit"]["gap"].as_f64().unwrap() - 0.01).abs() < 1e-6,
        "{}",
        out["fit"]
    );
    let prices = out["prices"].as_array().unwrap();
    assert_eq!(prices[599], real[599]);
    assert!(out["projected"].as_array().unwrap()[399].as_f64().unwrap() > 0.0);
    let e = api::leverage(
        &json!({"dates": dates, "index": index, "rate": vec![0.02; 600],
        "spec": {"factor": 4.0, "currency": "eur", "ter": 0.0}})
        .to_string(),
    )
    .unwrap_err();
    assert!(e.contains("1.5 to 3"), "{e}");
}

#[test]
fn signals_map_a_leveraged_asset_to_its_index() {
    let mut m = parse_series(&csv()).unwrap();
    api::set_signals(&mut m, r#"{"b": "a"}"#).unwrap();
    let s = m.signal_prices.as_ref().unwrap();
    assert_eq!(s[1], m.prices[0]);
    assert_eq!(s[0], m.prices[0]);
    assert!(api::set_signals(&mut m, r#"{"b": "zz"}"#).is_err());
    api::set_signals(&mut m, "{}").unwrap();
    assert!(m.signal_prices.is_none());
}

/// The full bench with its defaults on demo-sized data:
/// `cargo test --release -p quantifynance-wasm --test api bench_timing -- --ignored --nocapture`.
#[test]
#[ignore]
fn bench_timing() {
    let m = parse_series(&weekdays(26 * 261)).unwrap();
    let t = std::time::Instant::now();
    api::bench(&m, &trend().to_string(), r#"{"cost_bps": 8}"#, "{}").unwrap();
    println!("bench: {:?}", t.elapsed());
    let spec = json!({"run": {"cost_bps": 8}, "grammar": {"assets": ["a", "b"], "max_depth": 4},
                      "population": 60, "generations": 1, "objective": "cagr", "shapes": 1, "stage2_budget": 16})
    .to_string();
    let mut eval = api::GpEval::new(&m, &spec).unwrap();
    let gp = api::gp_new(&spec).unwrap();
    let pending = api::gp_pending(&gp);
    let t = std::time::Instant::now();
    eval.evaluate(&pending).unwrap();
    let n = serde_json::from_str::<Vec<Value>>(&pending).unwrap().len();
    println!("training-set fitness: {:?} for {n} trees", t.elapsed());
}

#[test]
fn plans_run_split_across_workers_and_summarise() {
    let m = parse_series(&weekdays(1500)).unwrap();
    let spec = json!({"capital": 100000, "years": 3, "paths": 6, "seed": 3,
                      "assets": ["a", "b"], "tax": {"assets": {"b": "bond_fund"}}})
    .to_string();
    let setup = api::PlanSetup::new(&m, &spec, 0..6).unwrap();
    let info: Value =
        serde_json::from_str(&api::PlanSetup::new(&m, &spec, 0..0).unwrap().info()).unwrap();
    assert_eq!(info["n_paths"], 6);
    assert_eq!(f(&info["start_value"]), 100000.0);
    let plans = json!([
        ["saver", {"target": {"a": 0.6, "b": 0.4}, "transition": "now", "monthly_savings": 500}],
        ["retire", {"target": {"a": 0.6, "b": 0.4}, "transition": "now", "reserve": 10000,
                    "income": {"target": {"a": 0.3, "b": 0.7}, "capital": 0, "monthly_net": 2500,
                               "pension": 600, "pension_from": "2025-06", "pension_growth": 0.03}}]
    ])
    .to_string();
    let opts = json!({"order_fee": 1, "curves": true}).to_string();
    let all: Vec<Value> = serde_json::from_str(&setup.run(&plans, &opts, 0, 6).unwrap()).unwrap();
    // Each worker builds only its own paths, from the same seeded draws.
    let part = |from, to| {
        let s = api::PlanSetup::new(&m, &spec, from..to).unwrap();
        serde_json::from_str::<Vec<Value>>(&s.run(&plans, &opts, from, to).unwrap()).unwrap()
    };
    let mut split = part(0, 2);
    split.extend(part(2, 6));
    assert_eq!(all, split, "workers see the same futures");
    let some = api::PlanSetup::new(&m, &spec, 2..4).unwrap();
    assert!(some.run(&plans, &opts, 0, 4).is_err());
    let rolling = spec.replace(r#""seed":3"#, r#""seed":3,"rolling_step":63"#);
    let rows = |from, to| {
        let s = api::PlanSetup::new(&m, &rolling, from..to).unwrap();
        serde_json::from_str::<Vec<Value>>(&s.run(&plans, &opts, from, to).unwrap()).unwrap()
    };
    let (whole, mut split) = (rows(0, 1000), rows(0, 3));
    split.extend(rows(3, 1000));
    assert!(rolling.contains("rolling_step") && whole.len() > 12);
    assert_eq!(whole, split, "rolling windows split too");
    assert_eq!(all.len(), 12);

    let rows = serde_json::to_string(&all).unwrap();
    let sum: Value = serde_json::from_str(
        &api::plan_summary(
            &rows,
            &json!({"start_value": 100000, "years": 3, "benchmark": "saver",
                                         "inflation": 0.02, "age": 60, "ages": [61, 62, 63]})
            .to_string(),
        )
        .unwrap(),
    )
    .unwrap();
    let plans_out = sum["summary"].as_array().unwrap();
    assert_eq!(plans_out.len(), 2);
    let retire = &plans_out[0];
    assert_eq!(retire["plan"], "retire");
    assert!(f(&retire["real_wealth_p50"]) < f(&retire["wealth_p50"]));
    let curve = &retire["curve"];
    assert!(floats(&curve["p10"])
        .iter()
        .zip(floats(&curve["p90"]))
        .all(|(a, b)| *a <= b));
    let surv = &sum["survival"][0];
    assert_eq!(surv["plan"], "retire");
    assert_eq!(surv["lasts_to"].as_array().unwrap().len(), 3);
    // One success test: the rows' flag (the web's withdrawal search), the
    // summary's share and the survival at the horizon (age 63) agree.
    let lasted: Vec<bool> = all
        .iter()
        .filter(|r| r["plan"] == "retire")
        .map(|r| r["income"]["lasted"].as_bool().unwrap())
        .collect();
    let share = lasted.iter().filter(|x| **x).count() as f64 / lasted.len() as f64;
    assert_eq!(f(&retire["p_lasts"]), share);
    assert_eq!(f(&surv["lasts_to"][2]), share);
}

#[test]
fn earlier_searches_on_the_same_holdout_deflate_the_sharpe() {
    let m = parse_series(&weekdays(2610)).unwrap();
    let spec = json!({"run": run(), "grammar": {"assets": ["a", "b"], "max_depth": 3},
                      "population": 8, "generations": 1, "objective": "cagr", "shapes": 1, "stage2_budget": 16, "seed": 3,
                      "bench": {"train_boot": 1}});
    let gp = search(&m, &spec.to_string());
    let res: Value =
        serde_json::from_str(&api::gp_result(&gp, &m, &spec.to_string()).unwrap()).unwrap();
    let sharpes = res["sharpes"].as_array().unwrap();
    assert!(!sharpes.is_empty());
    let mut earlier = spec.clone();
    earlier["earlier_sharpes"] = json!((0..2000)
        .map(|i| -1.0 + 3.0 * i as f64 / 2000.0)
        .collect::<Vec<_>>());
    let again: Value =
        serde_json::from_str(&api::gp_result(&gp, &m, &earlier.to_string()).unwrap()).unwrap();
    let (alone, counted) = (f(&res["deflated_sharpe"]), f(&again["deflated_sharpe"]));
    assert!(alone > 1e-4, "{alone}");
    assert!(counted < alone, "{counted} vs {alone}");
    assert_eq!(again["pbo"], res["pbo"]);
}

#[test]
fn a_levered_plan_asset_borrows_at_todays_rate_in_the_neutral_scenario() {
    // l: 2x a, financed at 4 % until the last month, 1 % since.
    let base = weekdays(1500);
    let mut csv = String::from("date,a,l,cash_rate\n");
    let (mut prev, mut l) = (None::<f64>, 100.0);
    let mut dates = Vec::new();
    for line in base.lines().skip(1) {
        let c: Vec<&str> = line.split(',').collect();
        let a: f64 = c[1].parse().unwrap();
        if let Some(p) = prev {
            l *= 1.0 + 2.0 * (a / p - 1.0) - 0.04 / 252.0;
        }
        prev = Some(a);
        csv += &format!("{},{a},{l:.6},0.01\n", c[0]);
        dates.push(c[0].to_string());
    }
    let m = parse_series(&csv).unwrap();
    let n = dates.len();
    let rate: Vec<f64> = (0..n)
        .map(|i| if i + 21 >= n { 0.01 } else { 0.04 })
        .collect();
    let spec = |extra: Value| {
        let mut s = json!({"capital": 100000, "years": 2, "paths": 20, "seed": 5,
                           "scenario": "neutral", "assets": ["l"]});
        s.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        s.to_string()
    };
    let plans = json!([["all", {"target": {"l": 1.0}, "transition": "now"}]]).to_string();
    let median = |spec: &str| {
        let s = api::PlanSetup::new(&m, spec, 0..20).unwrap();
        let rows: Vec<Value> = serde_json::from_str(&s.run(&plans, "{}", 0, 20).unwrap()).unwrap();
        let mut v: Vec<f64> = rows.iter().map(|r| f(&r["liquidation_value"])).collect();
        v.sort_by(f64::total_cmp);
        v[10]
    };
    let lever = json!({"levered": {"l": {"index": "a", "factor": 2}}});
    let plain = median(&spec(json!({})));
    let with_index = median(&spec(lever.clone()));
    let mut both = lever;
    both["financing"] = json!({"l": {"dates": dates, "rate": rate}});
    let refinanced = median(&spec(both));
    assert_ne!(
        plain, with_index,
        "moves with its index, not as an equity of its own"
    );
    assert!(
        refinanced > with_index * 1.04,
        "{refinanced} vs {with_index}"
    );
}

#[test]
fn plans_with_phases_report_when_each_phase_starts() {
    let m = parse_series(&weekdays(1500)).unwrap();
    let spec = json!({"capital": 100000, "years": 3, "paths": 6, "seed": 3,
                      "assets": ["a", "b"], "tax": {"assets": {"b": "bond_fund"}}})
    .to_string();
    let setup = api::PlanSetup::new(&m, &spec, 0..6).unwrap();
    let plans = json!([["life", {"monthly_savings": 500, "phases": [
        {"name": "grow", "holding": {"mix": {"a": 1.0}}},
        {"name": "calm", "start": {"date": "2026-06"}, "holding": {"mix": {"a": 0.5, "b": 0.5}},
         "shift": {"gradual": {"months": 6}}},
        {"name": "live", "start": {"capital": 1}, "holding": {"mix": {"b": 1.0}}, "withdraw": 1000}]}]])
    .to_string();
    let rows: Vec<Value> = serde_json::from_str(&setup.run(&plans, "{}", 0, 6).unwrap()).unwrap();
    let ph = rows[0]["phases"].as_array().unwrap();
    assert_eq!(
        ph.iter()
            .map(|p| p["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["grow", "calm", "live"]
    );
    assert!(f(&ph[2]["years_to_start"]) > f(&ph[1]["years_to_start"]));
    assert!(
        rows[0]["income"]["years_to_switch"].is_number(),
        "the withdrawing phase is the income"
    );
    let sum: Value = serde_json::from_str(
        &api::plan_summary(
            &serde_json::to_string(&rows).unwrap(),
            &json!({"start_value": 100000, "years": 3}).to_string(),
        )
        .unwrap(),
    )
    .unwrap();
    let p = &sum["summary"][0]["phases"];
    assert_eq!(p[1]["name"], "calm");
    assert_eq!(f(&p[1]["started"]), 1.0);
    assert!(f(&p[2]["years_p10"]) <= f(&p[2]["years_p90"]));
}

#[test]
fn plan_search_reports_both_futures() {
    let m = parse_series(&weekdays(1500)).unwrap();
    let spec = |seed: u64| {
        json!({"capital": 100000, "years": 3, "paths": 8, "seed": seed, "assets": ["a", "b"],
               "tax": {"assets": {"b": "bond_fund"}}})
        .to_string()
    };
    let (a, b) = (
        api::PlanSetup::new(&m, &spec(3), 0..8).unwrap(),
        api::PlanSetup::new(&m, &spec(4), 0..8).unwrap(),
    );
    let plan = json!({"monthly_savings": 500, "phases": [
        {"name": "grow", "holding": {"mix": {"a": 1.0}}},
        {"name": "calm", "start": {"date": "2026-01"}, "holding": {"mix": {"a": 0.3}}}]})
    .to_string();
    let open = json!([{"path": "/phases/1/start/date", "lo": 0, "hi": 30, "month": true},
                      {"path": "/phases/1/holding/mix/a", "lo": 0.0, "hi": 1.0}])
    .to_string();
    let goal = json!({"wealth": {"years": 3, "quantile": 0.5}}).to_string();
    let start = a.info();
    let start: Value = serde_json::from_str(&start).unwrap();
    let first = start["first"].as_str().unwrap().to_string();
    let value_on = |setup: &api::PlanSetup, p: &str| {
        let rows = setup
            .run(
                &json!([["p", serde_json::from_str::<Value>(p).unwrap()]]).to_string(),
                "{}",
                0,
                8,
            )
            .unwrap();
        api::goal_value(&goal, &rows, p, 0.0, 3.0).unwrap()
    };
    let mut s = api::plan_search_new(&open, 24, 1).unwrap();
    loop {
        let batch: Vec<Vec<f64>> = serde_json::from_str(&api::plan_search_ask(&mut s)).unwrap();
        if batch.is_empty() {
            break;
        }
        let values: Vec<f64> = batch
            .iter()
            .map(|x| {
                value_on(
                    &a,
                    &api::plan_apply(&plan, &open, &serde_json::to_string(x).unwrap(), &first)
                        .unwrap(),
                )
            })
            .collect();
        api::plan_search_tell(&mut s, &serde_json::to_string(&values).unwrap()).unwrap();
    }
    let best: Value = serde_json::from_str(&api::plan_search_best(&s)).unwrap();
    let applied = api::plan_apply(&plan, &open, &best["values"].to_string(), &first).unwrap();
    let p: Value = serde_json::from_str(&applied).unwrap();
    let month = p["phases"][1]["start"]["date"].as_str().unwrap();
    assert_eq!(month.len(), 7, "{month}");
    let (on_a, on_b) = (value_on(&a, &applied), value_on(&b, &applied));
    assert!((on_a - f(&best["value"])).abs() < 1e-6 * on_a);
    assert_ne!(on_a, on_b, "fresh futures give their own figure");
    assert!(api::plan_apply(
        &plan,
        &json!([{"path": "/nope", "lo": 0, "hi": 1}]).to_string(),
        "[0.5]",
        &first
    )
    .is_err());
}

#[test]
fn a_crisis_at_a_month_replaces_the_futures_bars_from_there() {
    // a's history falls 0.4 % a day for 100 bars in the middle
    let mut s = String::from("date,a,b\n");
    let mut d = quantifynance_core::date::Date::new(2010, 1, 1).unwrap();
    let (mut a, mut b) = (100.0, 50.0);
    for t in 0..2000 {
        while d.weekday() >= 5 {
            d = d.add_days(1);
        }
        let wiggle = 0.01 * ((t * 7919 % 13) as f64 / 13.0 - 0.5);
        a *=
            1.0 + if (900..1000).contains(&t) {
                -0.004
            } else {
                0.0004
            } + wiggle;
        b *= 1.0 + 0.0001;
        s += &format!("{d},{a:.6},{b:.6}\n");
        d = d.add_days(1);
    }
    let m = parse_series(&s).unwrap();
    let spec = json!({"capital": 100000, "years": 4, "paths": 3, "seed": 2, "assets": ["a", "b"]});
    let base = api::PlanSetup::new(&m, &spec.to_string(), 0..3).unwrap();
    let info: Value = serde_json::from_str(&base.info()).unwrap();
    let crisis = info["crises"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| f(&c["depth"]) < -0.25)
        .expect("the crash is found")
        .clone();
    let first = info["first"].as_str().unwrap();
    let at = format!("{}-01", (first[..4].parse::<i32>().unwrap() + 2));
    let mut with = spec.clone();
    with["crisis"] = json!({"peak": crisis["peak"], "at": &at[..7]});
    let hit = api::PlanSetup::new(&m, &with.to_string(), 0..3).unwrap();
    let plans =
        json!([["p", {"phases": [{"name": "all", "holding": {"mix": {"a": 1.0}}}]}]]).to_string();
    let curves = |setup: &api::PlanSetup| {
        let rows: Vec<Value> =
            serde_json::from_str(&setup.run(&plans, r#"{"curves": true}"#, 0, 3).unwrap()).unwrap();
        rows.iter().map(|r| floats(&r["curve"])).collect::<Vec<_>>()
    };
    let dates: Vec<String> = info["curve_dates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d.as_str().unwrap().to_string())
        .collect();
    let k = dates.iter().position(|d| *d >= at).unwrap();
    for (c0, c1) in curves(&base).iter().zip(curves(&hit)) {
        assert_eq!(c0[..k], c1[..k], "nothing changes before the crisis");
        let low = |c: &[f64]| c[k..].iter().copied().fold(f64::INFINITY, f64::min);
        assert!(
            low(&c1) < 0.8 * c1[k - 1],
            "the depot falls with the crisis: {} from {}",
            low(&c1),
            c1[k - 1]
        );
        assert!(low(&c1) < low(c0));
    }
    with["crisis"] = json!({"peak": "1999-01-01"});
    assert!(api::PlanSetup::new(&m, &with.to_string(), 0..3).is_err());
}

#[test]
fn a_plan_from_a_depot_taxes_the_gains_of_its_lots() {
    let m = parse_series(&weekdays(1500)).unwrap();
    let run = |cost: f64| {
        let spec = json!({"capital": 1000, "years": 2, "paths": 4, "seed": 1, "assets": ["a", "b"],
                          "lots": [{"asset": "a", "bought": "2020-01-02", "value": 100000, "cost": cost}]})
        .to_string();
        let setup = api::PlanSetup::new(&m, &spec, 0..4).unwrap();
        let info: Value = serde_json::from_str(&setup.info()).unwrap();
        assert_eq!(f(&info["start_value"]), 101000.0);
        let plans =
            json!([["switch", {"phases": [{"name": "b", "holding": {"mix": {"b": 1.0}}}]}]])
                .to_string();
        let rows: Vec<Value> =
            serde_json::from_str(&setup.run(&plans, "{}", 0, 4).unwrap()).unwrap();
        rows.iter().map(|r| f(&r["tax_paid"])).sum::<f64>()
    };
    let (cheap, at_value) = (run(20000.0), run(100000.0));
    // 80k gain of an equity fund: 70 % taxable at 26.375 %, about 14.8k a path.
    assert!(cheap > at_value + 4.0 * 14000.0, "{cheap} vs {at_value}");
}

#[test]
fn depot_report_reads_a_trade_republic_export() {
    let golden: Value =
        serde_json::from_str(include_str!("../../../golden/import/tr_all_events.json")).unwrap();
    let csv = golden["input"]["text"].as_str().unwrap();
    let rep: Value = serde_json::from_str(
        &api::depot_report(csv, "trade_republic", "2026-01-01", "{}", 1000.0, "{}", "").unwrap(),
    )
    .unwrap();
    assert!(!rep["positions"].as_array().unwrap().is_empty());
}

/// Each tell carries the new archive points, every point's robust score and
/// the regions; tuning a rule's numbers names them and keeps the centres
/// within the ranges.
#[test]
fn gp_tells_carry_the_archive_and_regions() {
    let m = parse_series(&weekdays(2610)).unwrap();
    let template = json!({"root": {"kind": "if",
        "cond": {"kind": "compare", "op": "gt", "left": {"kind": "price", "asset": "a"},
                 "right": {"kind": "signal", "signal": "sma", "asset": "a",
                           "period": {"min": 20, "max": 120}}},
        "then": {"kind": "weights", "mix": [["a", 1.0]]},
        "otherwise": {"kind": "weights", "mix": [["b", {"min": 0.0, "max": 1.0}]]}}});
    let spec = json!({"run": run(), "grammar": {"assets": ["a", "b"]}, "template": template,
                      "population": 12, "generations": 1, "objective": "cagr", "seed": 2,
                      "stage2_budget": 40, "bench": {"train_boot": 2}})
    .to_string();
    let mut gp = api::gp_new(&spec).unwrap();
    let mut eval = api::GpEval::new(&m, &spec).unwrap();
    let (mut points, mut last) = (0, Value::Null);
    while !gp.done() {
        let pending = api::gp_pending(&gp);
        let fit = eval.evaluate(&pending).unwrap();
        last = serde_json::from_str(&api::gp_tell(&mut gp, &fit).unwrap()).unwrap();
        points += last["archive_delta"].as_array().unwrap().len();
        assert_eq!(last["stage"], 2);
        assert_eq!(last["robust"].as_array().unwrap().len(), points);
    }
    assert_eq!(points, gp.archive().len());
    let delta = &last["archive_delta"][0];
    let training: Value = serde_json::from_str(&api::gp_training(&m, &spec).unwrap()).unwrap();
    let n_members = training["labels"].as_array().unwrap().len() + 2;
    assert_eq!(training["resampled"], 2);
    assert_eq!(delta["members"].as_array().unwrap().len(), n_members);
    assert_eq!(last["stage2"][0]["trials"], 40);
    let regions: Value = serde_json::from_str(&api::gp_regions(&gp)).unwrap();
    assert_eq!(regions, last["regions"]);
    let r = &regions[0];
    let names: Vec<&str> = r["numbers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["sma period of a", "weight b"]);
    let c = &r["components"][0];
    api::check(&m, &c["centre"].to_string()).unwrap();
    for (n, iv) in r["numbers"]
        .as_array()
        .unwrap()
        .iter()
        .zip(c["intervals"].as_array().unwrap())
    {
        assert!(f(&n["min"]) <= f(&iv["lo"]) && f(&iv["lo"]) <= f(&iv["hi"]));
        assert!(f(&iv["hi"]) <= f(&n["max"]));
    }
    assert_eq!(c["limits"].as_array().unwrap().len(), 2);
    assert_eq!(r["eras"], json!([1, 2, 3]));
    assert_eq!(c["eras"].as_array().unwrap().len(), 3);
    assert!(f(&r["delta"]) >= 0.005 && f(&r["radius"]) >= 0.1);
    assert!(r["every_era"].is_array());
    let at: Value =
        serde_json::from_str(&api::gp_locate(&gp, &c["centre"].to_string()).unwrap()).unwrap();
    assert_eq!(at["region"]["inside"], true);
    assert_eq!(at["numbers"].as_array().unwrap().len(), 2);
    let sw: Value =
        serde_json::from_str(&api::gp_sweep(&gp, &c["centre"].to_string(), 5).unwrap()).unwrap();
    assert_eq!(sw["numbers"].as_array().unwrap().len(), 2);
    let trials = sw["trials"].as_array().unwrap();
    assert!(trials.len() >= 6 && trials.len() <= 12, "{}", trials.len());
    let fit: Value = serde_json::from_str(
        &eval
            .evaluate(&json!(trials.iter().map(|t| &t["strategy"]).collect::<Vec<_>>()).to_string())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(fit.as_array().unwrap().len(), trials.len());
    let none = api::gp_locate(
        &gp,
        &json!({"root": {"kind": "weights", "mix": [["a", 1.0]]}}).to_string(),
    );
    assert_eq!(none.unwrap(), "null");
}

/// The study's base run is `evaluate`'s: same drawdown, and its CAGR is the
/// growth to the value if sold. A missing asset runs as cash and is named.
#[test]
fn tax_modes_none_and_flat_replace_the_german_rules() {
    // Two rising assets, so a final sale realises a gain.
    let mut text = String::from("date,a,b\n");
    let mut d = quantifynance_core::date::Date::new(2018, 1, 1).unwrap();
    for t in 0..800 {
        while d.weekday() >= 5 {
            d = d.add_days(1);
        }
        let t = t as f64;
        text += &format!(
            "{d},{:.6},{:.6}\n",
            100.0 * 1.0006f64.powf(t),
            50.0 * 1.0002f64.powf(t)
        );
        d = d.add_days(1);
    }
    let m = parse_series(&text).unwrap();
    let strategy = json!({"root": {"kind": "weights", "mix": [["a", 0.6], ["b", 0.4]]},
                          "rebalance": {"band": 0.05}})
    .to_string();
    let after = |tax: Value| -> (f64, f64) {
        let run = json!({"start": "2018-06-01", "cost_bps": 0, "tax": tax});
        let out: Value =
            serde_json::from_str(&api::backtest(&m, &strategy, &run.to_string()).unwrap()).unwrap();
        let eq = out["equity"].as_array().unwrap();
        (
            eq.last().unwrap().as_f64().unwrap(),
            out["liquidation_value"].as_f64().unwrap(),
        )
    };
    let (none_eq, none_liq) = after(json!({"mode": "none"}));
    assert!((none_eq - none_liq).abs() < 1e-9, "no tax on a final sale");
    // A flat rate of 0 is no tax; a positive one costs, with no allowance.
    let (zero_eq, _) = after(json!({"mode": "flat", "flat_rate": 0.0}));
    assert!((zero_eq - none_eq).abs() < 1e-9);
    let (_, flat_liq) = after(json!({"mode": "flat", "flat_rate": 0.2}));
    assert!(flat_liq < none_liq);
    let (_, german_liq) = after(json!({"assets": {"b": "bond_fund"}}));
    assert!(german_liq != flat_liq);
    let run = json!({"tax": {"mode": "flat", "flat_rate": 1.5}}).to_string();
    assert!(api::backtest(&m, &strategy, &run)
        .unwrap_err()
        .contains("flat_rate"));
}
