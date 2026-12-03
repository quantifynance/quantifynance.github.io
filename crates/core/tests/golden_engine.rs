//! Reference cases `golden/engine/*.json` (format: golden/README.md).

use std::collections::BTreeMap;
use std::path::PathBuf;

use quantifynance_core::date::Date;
use quantifynance_core::engine::{simulate, CreditEventKind, Market, SimConfig, SimResult};
use quantifynance_core::metrics::Metrics;
use quantifynance_core::tax::{AssetType, TaxLedger, TaxPolicy};
use serde_json::Value;

fn golden_dir() -> PathBuf {
    std::env::var_os("GOLDEN_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../golden"))
}

/// A number, null (NaN) or "inf"/"-inf"/"nan".
fn num(v: &Value) -> f64 {
    match v {
        Value::Number(x) => x.as_f64().unwrap(),
        Value::Null => f64::NAN,
        Value::String(s) => match s.as_str() {
            "inf" => f64::INFINITY,
            "-inf" => f64::NEG_INFINITY,
            "nan" => f64::NAN,
            _ => panic!("not a number: {s:?}"),
        },
        _ => panic!("not a number: {v}"),
    }
}

fn nums(v: &Value) -> Vec<f64> {
    v.as_array().expect("array").iter().map(num).collect()
}

fn date(v: &Value) -> Date {
    v.as_str().expect("date string").parse().unwrap()
}

fn opt_date(v: &Value) -> Option<Date> {
    (!v.is_null()).then(|| date(v))
}

/// `abs` is the floor for values near zero.
fn close(a: f64, e: f64, abs: f64) -> bool {
    (a.is_nan() && e.is_nan()) || a == e || (a - e).abs() <= abs.max(1e-9 * a.abs().max(e.abs()))
}

const MONEY: f64 = 1e-6;
const UNITS: f64 = 1e-12;

struct Check<'a> {
    case: &'a str,
    errors: Vec<String>,
}

impl Check<'_> {
    fn scalar(&mut self, field: &str, a: f64, e: f64, abs: f64) {
        if !close(a, e, abs) {
            self.errors
                .push(format!("{}: {field}: got {a}, expected {e}", self.case));
        }
    }

    fn metrics(&mut self, field: &str, a: &Metrics, e: &Value) {
        let a = serde_json::to_value(a).unwrap();
        for (k, ev) in e.as_object().unwrap() {
            // NaN serialises as null, as in the case.
            self.scalar(&format!("{field}.{k}"), num(&a[k]), num(ev), 1e-9);
        }
    }

    fn series(&mut self, field: &str, a: &[f64], e: &[f64]) {
        if a.len() != e.len() {
            self.errors.push(format!(
                "{}: {field}: length {} != {}",
                self.case,
                a.len(),
                e.len()
            ));
            return;
        }
        for (t, (x, y)) in a.iter().zip(e).enumerate() {
            if !close(*x, *y, MONEY) {
                self.errors.push(format!(
                    "{}: {field}[bar {t}]: got {x}, expected {y}",
                    self.case
                ));
                return;
            }
        }
    }
}

fn build_ledger(spec: &Value) -> TaxLedger {
    let assets = spec["assets"].as_array().unwrap();
    let names = assets
        .iter()
        .map(|a| a["name"].as_str().unwrap().to_string())
        .collect();
    let types = assets
        .iter()
        .map(|a| serde_json::from_value::<AssetType>(a.clone()).unwrap())
        .collect();
    let basiszins: BTreeMap<i32, f64> = spec["basiszins"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(y, r)| (y.parse().unwrap(), num(r)))
        .collect();
    let policy: TaxPolicy = serde_json::from_value(spec["policy"].clone()).unwrap();
    let mut ledger = TaxLedger::new(
        names,
        types,
        basiszins,
        num(&spec["allowance"]),
        policy,
        num(&spec["personal_tax_rate"]),
    );
    for ev in spec["events"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        let idx = |l: &TaxLedger, v: &Value| {
            let name = v.as_str().unwrap();
            l.names
                .iter()
                .position(|n| n == name)
                .unwrap_or_else(|| panic!("unknown asset {name}"))
        };
        match ev["op"].as_str().unwrap() {
            "mark" => {
                let prices: Vec<(usize, f64)> = ev["prices"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(k, p)| (idx(&ledger, &Value::String(k.clone())), num(p)))
                    .collect();
                ledger.mark(date(&ev["date"]), &prices);
            }
            op @ ("buy" | "sell") => {
                let a = idx(&ledger, &ev["asset"]);
                let args = (
                    date(&ev["date"]),
                    num(&ev["shares"]),
                    num(&ev["price"]),
                    num(&ev["fee"]),
                );
                if op == "buy" {
                    ledger.buy(a, args.0, args.1, args.2, args.3);
                } else {
                    ledger.sell(a, args.0, args.1, args.2, args.3);
                }
            }
            "interest" => {
                ledger.add_interest(date(&ev["date"]), num(&ev["amount"]));
            }
            "dividend" => {
                let a = idx(&ledger, &ev["asset"]);
                ledger.add_dividend(a, date(&ev["date"]), num(&ev["amount"]));
            }
            "split" => {
                let a = idx(&ledger, &ev["asset"]);
                ledger.split(a, num(&ev["factor"]));
            }
            "add_asset" => {
                let a = &ev["asset"];
                let t: AssetType = serde_json::from_value(a.clone()).unwrap();
                ledger.add_asset(a["name"].as_str().unwrap(), t).unwrap();
            }
            op => panic!("unsupported setup event {op:?}"),
        }
    }
    ledger
}

fn run_case(name: &str, case: &Value) -> Vec<String> {
    let input = &case["input"];
    let rows = input["prices"].as_array().unwrap();
    let flat = |v: &Value| {
        v.as_array()
            .unwrap()
            .iter()
            .flat_map(nums)
            .collect::<Vec<f64>>()
    };
    let market = Market {
        dates: input["dates"]
            .as_array()
            .unwrap()
            .iter()
            .map(date)
            .collect(),
        asset_keys: input["asset_keys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| k.as_str().unwrap().to_string())
            .collect(),
        prices: flat(&input["prices"]),
        cash_rate: (!input["cash_rate"].is_null()).then(|| nums(&input["cash_rate"])),
        signal_prices: None,
        start: input["start"].as_u64().unwrap_or(0) as usize,
        end: input["end"].as_u64().map(|e| e as usize),
    };
    assert_eq!(rows.len(), market.dates.len(), "{name}: prices rows");
    let weights = flat(&input["target_weights"]);
    let config: SimConfig =
        serde_json::from_value(input.clone()).unwrap_or_else(|e| panic!("{name}: config: {e}"));
    let mut ledger = (!input["tax"].is_null()).then(|| build_ledger(&input["tax"]));
    let r: SimResult = match simulate(&market, &weights, &config, ledger.as_mut()) {
        Ok(r) => r,
        Err(e) => return vec![format!("{name}: simulate failed: {e}")],
    };

    let exp = &case["expected"];
    let mut c = Check {
        case: name,
        errors: Vec::new(),
    };
    c.series("equity", &r.equity, &nums(&exp["equity"]));
    c.series("flows", &r.flows, &nums(&exp["flows"]));
    c.series("tax_flows", &r.tax_flows, &nums(&exp["tax_flows"]));
    c.scalar("n_trades", r.n_trades as f64, num(&exp["n_trades"]), 0.0);
    c.scalar(
        "n_rebalances",
        r.n_rebalances as f64,
        num(&exp["n_rebalances"]),
        0.0,
    );
    c.scalar("total_tax", r.total_tax, num(&exp["total_tax"]), MONEY);
    c.scalar(
        "liquidation_value",
        r.liquidation_value,
        num(&exp["liquidation_value"]),
        MONEY,
    );

    c.metrics("net", &r.net, &exp["net"]);
    c.metrics("gross", &r.gross, &exp["gross"]);
    match (&r.credit, exp.get("credit")) {
        (None, None) => {}
        (Some(a), Some(e)) => {
            c.scalar("credit.debt", a.debt, num(&e["debt"]), MONEY);
            c.scalar(
                "credit.interest_paid",
                a.interest_paid,
                num(&e["interest_paid"]),
                MONEY,
            );
            c.scalar(
                "credit.margin_calls",
                a.margin_calls as f64,
                num(&e["margin_calls"]),
                0.0,
            );
            let events = e["events"].as_array().unwrap();
            if events.len() != a.events.len() {
                c.errors.push(format!(
                    "{name}: credit events: {} != expected {}",
                    a.events.len(),
                    events.len()
                ));
            }
            for (k, (a, e)) in a.events.iter().zip(events).enumerate() {
                let kind = match a.kind {
                    CreditEventKind::Draw => "draw",
                    CreditEventKind::Repay => "repay",
                    CreditEventKind::MarginCall => "margin call",
                };
                if a.date != date(&e["date"]) || kind != e["event"].as_str().unwrap() {
                    c.errors.push(format!(
                        "{name}: credit event {k}: {} {kind} != expected {} {}",
                        a.date, e["date"], e["event"]
                    ));
                    break;
                }
                c.scalar(
                    &format!("credit event {k} loan"),
                    a.loan,
                    num(&e["loan"]),
                    MONEY,
                );
            }
        }
        _ => c
            .errors
            .push(format!("{name}: credit result present on one side only")),
    }
    match (&r.switch, exp.get("switch")) {
        (None, None) => {}
        (Some(a), Some(e)) => {
            if a.date != opt_date(&e["date"]) || a.shortfall_date != opt_date(&e["shortfall_date"])
            {
                c.errors.push(format!(
                    "{name}: switch dates {:?} / shortfall {:?} != expected {} / {}",
                    a.date, a.shortfall_date, e["date"], e["shortfall_date"]
                ));
            }
            c.scalar("switch.value", a.value, num(&e["value"]), MONEY);
            c.scalar("switch.tax", a.tax, num(&e["tax"]), MONEY);
            c.scalar("switch.shortfall", a.shortfall, num(&e["shortfall"]), MONEY);
        }
        _ => c
            .errors
            .push(format!("{name}: switch result present on one side only")),
    }

    let trades = exp["trades"].as_array().unwrap();
    if trades.len() != r.trades.len() {
        c.errors.push(format!(
            "{name}: trades: {} != expected {}",
            r.trades.len(),
            trades.len()
        ));
    } else {
        for (k, (a, e)) in r.trades.iter().zip(trades).enumerate() {
            let asset = &market.asset_keys[a.asset];
            if a.date != date(&e["date"]) || asset != e["asset"].as_str().unwrap() {
                c.errors.push(format!(
                    "{name}: trade {k} (bar {}): {} {asset} != expected {} {}",
                    a.bar, a.date, e["date"], e["asset"]
                ));
                break;
            }
            let before = c.errors.len();
            c.scalar(
                &format!("trade {k} (bar {}) shares", a.bar),
                a.shares,
                num(&e["shares"]),
                UNITS,
            );
            c.scalar(
                &format!("trade {k} (bar {}) price", a.bar),
                a.price,
                num(&e["price"]),
                UNITS,
            );
            c.scalar(
                &format!("trade {k} (bar {}) fee", a.bar),
                a.fee,
                num(&e["fee"]),
                MONEY,
            );
            if c.errors.len() > before {
                break;
            }
        }
    }

    if let Some(expected) = exp["year_summaries"].as_array() {
        let got = ledger
            .as_ref()
            .map(|l| l.year_summaries.clone())
            .unwrap_or_default();
        if got.len() != expected.len() {
            c.errors.push(format!(
                "{name}: year_summaries: {} != expected {}",
                got.len(),
                expected.len()
            ));
        } else {
            for (a, e) in got.iter().zip(expected) {
                let a = serde_json::to_value(a).unwrap();
                for (field, ev) in e.as_object().unwrap() {
                    let Some(av) = a.get(field) else {
                        c.errors
                            .push(format!("{name}: year_summaries: no field {field}"));
                        continue;
                    };
                    c.scalar(
                        &format!("year {} {field}", e["year"]),
                        num(av),
                        num(ev),
                        MONEY,
                    );
                }
            }
        }
    }
    c.errors
}

#[test]
fn engine_reference_cases() {
    let dir = golden_dir().join("engine");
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
