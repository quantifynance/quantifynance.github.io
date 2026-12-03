//! Replays the `golden/holdings/*.json` reference cases (format:
//! golden/README.md) through `holdings::replay` and `cash_book`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use quantifynance_core::date::Date;
use quantifynance_core::holdings::{cash_book, replay, Book, Prices, Transaction};
use quantifynance_core::tax::{AssetType, TaxLedger};
use serde_json::{json, Map, Value};

const MONEY_ABS: f64 = 1e-6;
const REL: f64 = 1e-9;
const REL_FIELDS: [&str; 7] = [
    "shares",
    "price",
    "cost_ps",
    "vorab_ps",
    "per_unit",
    "basiszins",
    "weight",
];

fn golden_dir() -> PathBuf {
    std::env::var_os("GOLDEN_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../golden"))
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
            (Value::Number(e), Value::Number(g)) => {
                let (e, g) = (e.as_f64().unwrap(), g.as_f64().unwrap());
                if !close(e, g, REL_FIELDS.contains(&field)) {
                    self.0.push(format!("{at}: expected {e:?}, got {g:?}"));
                }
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

fn basiszins(v: &Value) -> BTreeMap<i32, f64> {
    v.as_object()
        .expect("basiszins")
        .iter()
        .map(|(y, r)| (y.parse().expect("year"), r.as_f64().expect("rate")))
        .collect()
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

fn book_json(b: &Book) -> Value {
    let l = &b.ledger;
    json!({
        "as_of": b.as_of,
        "cash": b.cash,
        "lots": b.lots,
        "positions": b.positions,
        "tax_check": b.tax_check,
        "prices_now": b.prices_now,
        "ledger": {
            "year": l.year,
            "loss_carry": l.loss_carry,
            "stock_loss_carry": l.stock_loss_carry,
            "private_loss_carry": l.private_loss_carry,
            "sale_events": named(l, &l.sale_events),
            "vorab_events": named(l, &l.vorab_events),
            "settlements": named(l, &l.settlements),
            "year_summaries": l.year_summaries,
        },
    })
}

fn run_case(case: &Value) -> Vec<String> {
    let input = &case["input"];
    let book = if let Some(c) = input.get("cash_book") {
        Ok(cash_book(
            c["cash"].as_f64().unwrap(),
            date(&c["as_of"]),
            basiszins(&c["basiszins"]),
            c["allowance"].as_f64().unwrap(),
        ))
    } else {
        let tx: Vec<Transaction> =
            serde_json::from_value(input["transactions"].clone()).expect("transactions");
        let assets: Vec<(String, AssetType)> = input["assets"]
            .as_array()
            .expect("assets")
            .iter()
            .map(|a| {
                let name = a["name"].as_str().expect("asset name").to_string();
                (name, serde_json::from_value(a.clone()).expect("asset type"))
            })
            .collect();
        let prices: Prices = serde_json::from_value(input["prices"].clone()).expect("prices");
        replay(
            &tx,
            &assets,
            basiszins(&input["basiszins"]),
            &prices,
            date(&input["as_of"]),
            input["allowance"].as_f64().unwrap(),
            input["personal_tax_rate"].as_f64().unwrap(),
        )
    };
    let expected = &case["expected"];
    match (expected.get("error"), book) {
        (Some(e), Err(got)) if got.contains(e.as_str().unwrap()) => vec![],
        (Some(e), Err(got)) => vec![format!("expected an error with {e}, got {got:?}")],
        (Some(e), Ok(_)) => vec![format!("expected an error with {e}, got a book")],
        (None, Err(got)) => vec![format!("unexpected error {got:?}")],
        (None, Ok(book)) => {
            let mut diffs = Diffs(Vec::new());
            diffs.value("", "", expected, &book_json(&book));
            diffs.0
        }
    }
}

#[test]
fn golden_holdings_cases() {
    let dir = golden_dir().join("holdings");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no holdings cases in {}", dir.display());

    let mut failed = Vec::new();
    for p in &paths {
        let case: Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap())
            .unwrap_or_else(|e| panic!("{}: invalid JSON: {e}", p.display()));
        let name = case["name"].as_str().unwrap_or("?").to_string();
        let diffs = run_case(&case);
        if !diffs.is_empty() {
            eprintln!("case {name}:");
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
        "{} of {} holdings cases match",
        paths.len() - failed.len(),
        paths.len()
    );
    assert!(
        failed.is_empty(),
        "holdings cases with mismatches: {failed:?}"
    );
}
