//! Reference cases `golden/search/*.json` (format: golden/README.md).

use std::collections::BTreeMap;
use std::path::PathBuf;

use quantifynance_core::bootstrap::resampled_portfolio_with;
use quantifynance_core::date::Date;
use quantifynance_core::engine::{Market, PerAsset};
use quantifynance_core::metrics::deflated_sharpe_of_equity;
use quantifynance_core::tax::{AssetType, TaxLedger, TaxPolicy};
use quantifynance_search::{
    describe, evaluate, fold_markets, fold_row, normalise, objective_value, score, Family, Fold,
    Objective, Params, RunCosts, WalkForward,
};
use serde_json::Value;

fn golden_dir() -> PathBuf {
    std::env::var_os("GOLDEN_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../golden"))
}

/// A number, or null for NaN.
fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(f64::NAN)
}

fn nums(v: &Value) -> Vec<f64> {
    v.as_array().unwrap().iter().map(num).collect()
}

fn flat(v: &Value) -> Vec<f64> {
    v.as_array().unwrap().iter().flat_map(nums).collect()
}

fn date(v: &Value) -> Date {
    v.as_str().unwrap().parse().unwrap()
}

fn dates(v: &Value) -> Vec<Date> {
    v.as_array().unwrap().iter().map(date).collect()
}

fn opt(v: &Value) -> Option<&Value> {
    (!v.is_null()).then_some(v)
}

fn market(m: &Value) -> Market {
    Market {
        dates: dates(&m["dates"]),
        asset_keys: m["asset_keys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| k.as_str().unwrap().to_string())
            .collect(),
        prices: flat(&m["prices"]),
        cash_rate: opt(&m["cash_rate"]).map(nums),
        signal_prices: opt(&m["signal_prices"]).map(flat),
        start: m["start"].as_u64().unwrap_or(0) as usize,
        end: m["end"].as_u64().map(|e| e as usize),
    }
}

fn ledger(spec: &Value) -> TaxLedger {
    let assets = spec["assets"].as_array().unwrap();
    assert!(
        spec["events"].as_array().unwrap().is_empty(),
        "no setup events"
    );
    TaxLedger::new(
        assets
            .iter()
            .map(|a| a["name"].as_str().unwrap().to_string())
            .collect(),
        assets
            .iter()
            .map(|a| serde_json::from_value::<AssetType>(a.clone()).unwrap())
            .collect(),
        spec["basiszins"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(y, r)| (y.parse().unwrap(), num(r)))
            .collect::<BTreeMap<i32, f64>>(),
        num(&spec["allowance"]),
        serde_json::from_value::<TaxPolicy>(spec["policy"].clone()).unwrap(),
        num(&spec["personal_tax_rate"]),
    )
}

fn parse<T: serde::de::DeserializeOwned>(v: &Value) -> T {
    serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("{v}: {e}"))
}

struct Check<'a> {
    case: &'a str,
    errors: Vec<String>,
}

impl Check<'_> {
    /// `abs` is the floor near zero; otherwise 1e-9 relative.
    fn scalar(&mut self, field: &str, a: f64, e: f64, abs: f64) {
        let ok = (a.is_nan() && e.is_nan())
            || a == e
            || (a - e).abs() <= abs.max(1e-9 * a.abs().max(e.abs()));
        if !ok {
            self.errors
                .push(format!("{}: {field}: got {a}, expected {e}", self.case));
        }
    }

    fn series(&mut self, field: &str, a: &[f64], e: &[f64], abs: f64) {
        if a.len() != e.len() {
            self.errors.push(format!(
                "{}: {field}: length {} != {}",
                self.case,
                a.len(),
                e.len()
            ));
            return;
        }
        let before = self.errors.len();
        for (k, (x, y)) in a.iter().zip(e).enumerate() {
            self.scalar(&format!("{field}[{k}]"), *x, *y, abs);
            if self.errors.len() > before {
                return;
            }
        }
    }

    fn text(&mut self, field: &str, a: &str, e: &Value) {
        if a != e.as_str().unwrap() {
            self.errors
                .push(format!("{}: {field}: got {a:?}, expected {e}", self.case));
        }
    }

    fn mix(&mut self, field: &str, a: &[(String, f64)], e: &Value) {
        let e: Vec<(String, f64)> = parse(e);
        if a.iter().map(|x| &x.0).ne(e.iter().map(|x| &x.0)) {
            self.errors
                .push(format!("{}: {field}: order {a:?} != {e:?}", self.case));
            return;
        }
        for ((k, x), (_, y)) in a.iter().zip(&e) {
            self.scalar(&format!("{field}.{k}"), *x, *y, 1e-12);
        }
    }
}

const MONEY: f64 = 1e-6;

fn costs<'a>(input: &Value, tax: &'a TaxLedger) -> RunCosts<'a> {
    RunCosts {
        tax,
        cost_bps: PerAsset::One(num(&input["cost_bps"])),
        order_fee: num(&input["order_fee"]),
        flows: Default::default(),
    }
}

fn run_case(name: &str, case: &Value) -> Vec<String> {
    let input = &case["input"];
    let exp = &case["expected"];
    let mut c = Check {
        case: name,
        errors: Vec::new(),
    };
    match input["kind"].as_str().unwrap() {
        "normalise" => {
            let w = normalise(
                &parse::<Vec<(String, f64)>>(&input["raw"]),
                &parse::<Vec<(String, f64)>>(&input["caps"]),
                num(&input["total"]),
            );
            c.mix("weights", &w, &exp["weights"]);
        }
        "evaluate" => {
            let m = market(&input["market"]);
            let family: Family = parse(&input["family"]);
            let params: Params = parse(&input["params"]);
            let tax = ledger(&input["tax"]);
            c.text("name", &family.name(), &exp["name"]);
            let (weights, rule) = family.build(&m, &params).unwrap();
            c.series("weights", &weights, &flat(&exp["weights"]), 1e-12);
            let er = &exp["rebalance"];
            c.scalar(
                "rebalance.threshold",
                rule.threshold,
                num(&er["threshold"]),
                0.0,
            );
            c.scalar(
                "rebalance.band",
                rule.band.unwrap_or(f64::NAN),
                num(&er["band"]),
                0.0,
            );
            assert!(rule.every.is_none() && er["every"].is_null());
            let res = evaluate(&m, &family, &params, &costs(input, &tax)).unwrap();
            c.series("equity", &res.equity, &nums(&exp["equity"]), MONEY);
            c.scalar(
                "liquidation_value",
                res.liquidation_value,
                num(&exp["liquidation_value"]),
                MONEY,
            );
            let net = serde_json::to_value(res.net).unwrap();
            for (k, v) in exp["net"].as_object().unwrap() {
                c.scalar(&format!("net.{k}"), num(&net[k]), num(v), 1e-9);
            }
            for s in exp["scores"].as_array().unwrap() {
                let objective: Objective = parse(&s["objective"]);
                let max_dd = opt(&s["max_dd"]).map(num);
                c.scalar(
                    &format!("score {objective:?} {max_dd:?}"),
                    score(&res, &m, objective, max_dd),
                    num(&s["value"]),
                    1e-9,
                );
            }
            c.text("describe", &describe(&params), &exp["describe"]);
        }
        "deflated_sharpe" => {
            let v = deflated_sharpe_of_equity(
                &nums(&input["equity"]),
                &dates(&input["dates"]),
                opt(&input["cash_rate"]).map(nums).as_deref(),
                &nums(&input["trial_sharpes"]),
            );
            c.scalar("value", v, num(&exp["value"]), 1e-9);
        }
        "resample" => {
            let m = market(&input["market"]);
            let idx: Vec<usize> = parse(&input["indices"]);
            let r = resampled_portfolio_with(&m, &idx);
            if r.dates != dates(&exp["dates"]) {
                c.errors.push(format!("{name}: dates differ"));
            }
            c.series("prices", &r.prices, &flat(&exp["prices"]), 0.0);
            match (&r.signal_prices, opt(&exp["signal_prices"])) {
                (None, None) => {}
                (Some(a), Some(e)) => c.series("signal_prices", a, &flat(e), 0.0),
                _ => c
                    .errors
                    .push(format!("{name}: signal_prices on one side only")),
            }
            match (&r.cash_rate, opt(&exp["cash_rate"])) {
                (None, None) => {}
                (Some(a), Some(e)) => c.series("cash_rate", a, &nums(e), 0.0),
                _ => c.errors.push(format!("{name}: cash_rate on one side only")),
            }
            c.scalar("start", r.start as f64, num(&exp["start"]), 0.0);
            c.scalar("end", r.window_end() as f64, num(&exp["end"]), 0.0);
        }
        "walk_forward" => walk_forward_case(input, exp, &mut c),
        k => panic!("unknown kind {k}"),
    }
    c.errors
}

/// The walk-forward with the search replaced by fixed parameters: the fold
/// pieces run without the search.
fn walk_forward_case(input: &Value, exp: &Value, c: &mut Check) {
    let m = market(&input["market"]);
    let family: Family = parse(&input["family"]);
    let params: Params = parse(&input["params"]);
    let tax = ledger(&input["tax"]);
    let cfg = WalkForward {
        costs: costs(input, &tax),
        n_trials: input["n_trials"].as_u64().unwrap() as usize,
        objective: parse(&input["objective"]),
        max_dd: opt(&input["max_dd"]).map(num),
        n_boot: input["n_boot"].as_u64().unwrap() as usize,
        mean_block: num(&input["mean_block"]),
        benchmarks: input["benchmarks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| {
                (
                    b["name"].as_str().unwrap().to_string(),
                    parse(&b["family"]),
                    parse(&b["params"]),
                )
            })
            .collect(),
        seed: input["seed"].as_u64().unwrap(),
    };
    let rows = exp["rows"].as_array().unwrap();
    let folds = input["folds"].as_array().unwrap();
    if rows.len() != folds.len() {
        c.errors.push(format!("{}: one row per fold", c.case));
        return;
    }
    for (k, (f, row)) in folds.iter().zip(rows).enumerate() {
        let fold = Fold {
            train_start: date(&f[0]),
            test_start: date(&f[1]),
            test_end: date(&f[2]),
        };
        let (train, test) = fold_markets(&m, &fold).unwrap();
        let paths: Vec<Market> = input["boot_indices"][k]
            .as_array()
            .unwrap()
            .iter()
            .map(|idx| resampled_portfolio_with(&train, &parse::<Vec<usize>>(idx)))
            .collect();
        let (value, sharpe) = objective_value(&train, &paths, &family, &params, &cfg).unwrap();
        let sharpes = vec![sharpe; cfg.n_trials];
        let r = fold_row(
            k,
            &train,
            &test,
            &family,
            params.clone(),
            value,
            &sharpes,
            &cfg,
        )
        .unwrap();
        let field = |f: &str| format!("fold {k} {f}");
        c.scalar(&field("fold"), r.fold as f64, num(&row["fold"]), 0.0);
        c.text(&field("train"), &r.train, &row["train"]);
        c.text(&field("test"), &r.test, &row["test"]);
        c.text(&field("params"), &r.params, &row["params"]);
        c.scalar(
            &field("train_score"),
            r.train_score,
            num(&row["train_score"]),
            1e-9,
        );
        c.scalar(
            &field("deflated_sharpe"),
            r.deflated_sharpe,
            num(&row["deflated_sharpe"]),
            1e-9,
        );
        c.scalar(
            &field("n_trials"),
            r.n_trials as f64,
            num(&row["n_trials"]),
            0.0,
        );
        let expected_runs = row
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| k.ends_with("_mdd"))
            .count();
        if expected_runs != r.runs.len() {
            c.errors
                .push(format!("{}: fold {k}: {} runs", c.case, r.runs.len()));
        }
        for run in &r.runs {
            let n = &run.name;
            c.scalar(
                &field(&format!("{n}_cagr")),
                run.cagr,
                num(&row[format!("{n}_cagr")]),
                1e-9,
            );
            c.scalar(
                &field(&format!("{n}_sharpe")),
                run.sharpe,
                num(&row[format!("{n}_sharpe")]),
                1e-9,
            );
            c.scalar(
                &field(&format!("{n}_mdd")),
                run.max_drawdown,
                num(&row[format!("{n}_mdd")]),
                1e-9,
            );
        }
    }
}

#[test]
fn search_reference_cases() {
    let dir = golden_dir().join("search");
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
        let errs = std::panic::catch_unwind(|| run_case(&name, &case))
            .unwrap_or_else(|_| vec![format!("{name}: panicked")]);
        println!("{} {name}", if errs.is_empty() { "ok  " } else { "FAIL" });
        errors.extend(errs);
        ran += 1;
    }
    assert!(
        errors.is_empty(),
        "{} mismatches in {ran} cases:\n{}",
        errors.len(),
        errors.join("\n")
    );
}
