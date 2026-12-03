//! Replays the `golden/tax/*.json` reference cases (format: golden/README.md)
//! against `TaxLedger`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use quantifynance_core::date::Date;
use quantifynance_core::tax::{AssetType, TaxLedger, TaxPolicy};
use serde_json::{Map, Value};

const MONEY_ABS: f64 = 1e-6;
const REL: f64 = 1e-9;
const REL_FIELDS: [&str; 6] = [
    "shares",
    "price",
    "cost_ps",
    "vorab_ps",
    "per_unit",
    "basiszins",
];

fn golden_dir() -> PathBuf {
    std::env::var_os("GOLDEN_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../golden"))
}

fn num(v: &Value) -> f64 {
    match v {
        Value::String(s) if s == "inf" => f64::INFINITY,
        Value::String(s) if s == "-inf" => f64::NEG_INFINITY,
        _ => v.as_f64().unwrap_or_else(|| panic!("not a number: {v}")),
    }
}

fn close(expected: f64, got: f64, rel: bool) -> bool {
    if expected == got {
        return true;
    }
    let diff = (expected - got).abs();
    if rel {
        diff <= REL * expected.abs().max(got.abs()) || diff <= 1e-12
    } else {
        diff <= MONEY_ABS
    }
}

struct Diffs(Vec<String>);

impl Diffs {
    fn num(&mut self, at: &str, expected: f64, got: f64, rel: bool) {
        if !close(expected, got, rel) {
            self.0
                .push(format!("{at}: expected {expected:?}, got {got:?}"));
        }
    }

    /// Compares two JSON values; numbers by the tolerance of their field name.
    fn value(&mut self, at: &str, field: &str, expected: &Value, got: &Value) {
        match (expected, got) {
            (Value::Object(e), Value::Object(g)) => self.object(at, e, g),
            (Value::Array(e), Value::Array(g)) => {
                if e.len() != g.len() {
                    self.0.push(format!(
                        "{at}: expected {} entries, got {}",
                        e.len(),
                        g.len()
                    ));
                }
                for (i, (ev, gv)) in e.iter().zip(g).enumerate() {
                    self.value(&format!("{at}[{i}]"), field, ev, gv);
                }
            }
            (Value::Number(_), Value::Number(_)) | (Value::String(_), Value::Number(_)) => {
                self.num(at, num(expected), num(got), REL_FIELDS.contains(&field))
            }
            _ if expected == got => {}
            _ => self.0.push(format!("{at}: expected {expected}, got {got}")),
        }
    }

    fn object(&mut self, at: &str, e: &Map<String, Value>, g: &Map<String, Value>) {
        for (k, ev) in e {
            match g.get(k) {
                Some(gv) => self.value(&format!("{at}.{k}"), k, ev, gv),
                None => self.0.push(format!("{at}.{k}: missing in Rust output")),
            }
        }
        for k in g.keys().filter(|k| !e.contains_key(*k)) {
            self.0.push(format!("{at}.{k}: not in the reference case"));
        }
    }
}

fn asset_type(v: &Value) -> AssetType {
    serde_json::from_value(v.clone()).expect("asset type")
}

fn index(l: &TaxLedger, name: &Value) -> usize {
    let name = name.as_str().expect("asset name");
    l.names
        .iter()
        .position(|n| n == name)
        .unwrap_or_else(|| panic!("unknown asset {name}"))
}

fn date(v: &Value) -> Date {
    v.as_str().expect("date string").parse().expect("date")
}

/// Rust events as JSON with the asset index replaced by its name.
fn named<T: serde::Serialize>(l: &TaxLedger, items: &[T]) -> Value {
    let mut v = serde_json::to_value(items).unwrap();
    for item in v.as_array_mut().unwrap() {
        if let Some(a) = item.get_mut("asset") {
            *a = Value::String(l.names[a.as_u64().unwrap() as usize].clone());
        }
    }
    v
}

fn run_case(case: &Value) -> Vec<String> {
    let input = &case["input"];
    let expected = &case["expected"];
    let assets = input["assets"].as_array().expect("assets");
    let basiszins: BTreeMap<i32, f64> = input["basiszins"]
        .as_object()
        .expect("basiszins")
        .iter()
        .map(|(y, r)| (y.parse().expect("year"), num(r)))
        .collect();
    let mut l = TaxLedger::new(
        assets
            .iter()
            .map(|a| a["name"].as_str().unwrap().to_string())
            .collect(),
        assets.iter().map(asset_type).collect(),
        basiszins,
        num(&input["allowance"]),
        serde_json::from_value::<TaxPolicy>(input["policy"].clone()).expect("policy"),
        num(&input["personal_tax_rate"]),
    );

    let mut diffs = Diffs(Vec::new());
    let events = input["events"].as_array().expect("events");
    let results = expected["results"].as_array().expect("results");
    if events.len() != results.len() {
        diffs.0.push(format!(
            "{} events but {} results",
            events.len(),
            results.len()
        ));
    }
    for (i, (ev, want)) in events.iter().zip(results).enumerate() {
        let op = ev["op"].as_str().expect("op");
        let f = |k: &str| {
            if ev[k].is_null() && k == "fee" {
                0.0
            } else {
                num(&ev[k])
            }
        };
        let (got, rel) = match op {
            "mark" => {
                let prices: Vec<(usize, f64)> = ev["prices"]
                    .as_object()
                    .expect("prices")
                    .iter()
                    .map(|(k, p)| (index(&l, &Value::String(k.clone())), num(p)))
                    .collect();
                (Some(l.mark(date(&ev["date"]), &prices)), false)
            }
            "buy" => {
                let a = index(&l, &ev["asset"]);
                (
                    Some(l.buy(a, date(&ev["date"]), f("shares"), f("price"), f("fee"))),
                    false,
                )
            }
            "sell" => {
                let a = index(&l, &ev["asset"]);
                (
                    Some(l.sell(a, date(&ev["date"]), f("shares"), f("price"), f("fee"))),
                    false,
                )
            }
            "interest" => (Some(l.add_interest(date(&ev["date"]), f("amount"))), false),
            "dividend" => {
                let a = index(&l, &ev["asset"]);
                (
                    Some(l.add_dividend(a, date(&ev["date"]), f("amount"))),
                    false,
                )
            }
            "split" => {
                let a = index(&l, &ev["asset"]);
                l.split(a, f("factor"));
                (None, false)
            }
            "add_asset" => {
                let name = ev["asset"]["name"].as_str().expect("asset name");
                l.add_asset(name, asset_type(&ev["asset"]))
                    .expect("add_asset");
                (None, false)
            }
            "allowance_room" => (Some(l.allowance_room()), false),
            "shares_for_taxable_gain" => {
                let a = index(&l, &ev["asset"]);
                (
                    Some(l.shares_for_taxable_gain(a, f("price"), f("room"))),
                    true,
                )
            }
            "finish" => (Some(l.finish(date(&ev["date"]))), false),
            other => panic!("unknown op {other}"),
        };
        let at = format!("results[{i}] ({op})");
        match (want, got) {
            (Value::Null, None) => {}
            (Value::Null, Some(g)) => diffs.0.push(format!("{at}: expected null, got {g}")),
            (w, None) => diffs.0.push(format!("{at}: expected {w}, got null")),
            (w, Some(g)) => diffs.num(&at, num(w), g, rel),
        }
    }

    diffs.value(
        "sale_events",
        "",
        &expected["sale_events"],
        &named(&l, &l.sale_events),
    );
    diffs.value(
        "vorab_events",
        "",
        &expected["vorab_events"],
        &named(&l, &l.vorab_events),
    );
    diffs.value(
        "settlements",
        "",
        &expected["settlements"],
        &named(&l, &l.settlements),
    );
    let summaries = serde_json::to_value(&l.year_summaries).unwrap();
    diffs.value(
        "year_summaries",
        "",
        &expected["year_summaries"],
        &summaries,
    );

    let lots: Map<String, Value> = l
        .names
        .iter()
        .zip(&l.lots)
        .map(|(n, lots)| (n.clone(), serde_json::to_value(lots).unwrap()))
        .collect();
    let got_final = serde_json::json!({
        "loss_carry": l.loss_carry,
        "stock_loss_carry": l.stock_loss_carry,
        "private_loss_carry": l.private_loss_carry,
        "lots": lots,
    });
    diffs.value("final", "", &expected["final"], &got_final);
    diffs.0
}

#[test]
fn golden_tax_cases() {
    let dir = golden_dir().join("tax");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    assert!(
        !paths.is_empty(),
        "no tax reference cases in {} (set GOLDEN_DIR)",
        dir.display()
    );

    let mut failed = Vec::new();
    for p in &paths {
        let text = std::fs::read_to_string(p).unwrap();
        let case: Value = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("{}: invalid JSON: {e}", p.display()));
        let name = case["name"].as_str().unwrap_or("?").to_string();
        let diffs = run_case(&case);
        if !diffs.is_empty() {
            eprintln!("case {name} ({}):", p.display());
            for d in diffs.iter().take(20) {
                eprintln!("  {d}");
            }
            if diffs.len() > 20 {
                eprintln!("  ... {} more", diffs.len() - 20);
            }
            failed.push(name);
        }
    }
    eprintln!(
        "{} of {} tax cases match",
        paths.len() - failed.len(),
        paths.len()
    );
    assert!(failed.is_empty(), "tax cases with mismatches: {failed:?}");
}
