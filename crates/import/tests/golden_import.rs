//! Checks the `golden/import/*.json` reference cases (format:
//! golden/README.md): broker CSV text -> transactions, positions, guessed and
//! saved securities; securities CSV text -> table.

use std::path::PathBuf;

use quantifynance_import::broker::{positions, read_generic, read_trade_republic};
use quantifynance_import::securities::{
    guess_securities, load_securities, save_securities, TAX_TYPES,
};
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

fn run_case(case: &Value) -> Vec<String> {
    let input = &case["input"];
    let text = input["text"].as_str().unwrap_or_default();
    let full = |tx: Vec<_>| {
        let sec = guess_securities(&tx);
        json!({
            "transactions": tx,
            "positions": positions(&tx),
            "saved": save_securities(&sec),
            "securities": sec,
        })
    };
    let got = match input["format"].as_str().expect("format") {
        "trade_republic" => {
            read_trade_republic(text, input["account"].as_str().unwrap_or("DEFAULT")).map(full)
        }
        "generic" => read_generic(text).map(full),
        "securities" => {
            load_securities(text).map(|s| json!({"saved": save_securities(&s), "securities": s}))
        }
        "tax_types" => {
            let types: Map<String, Value> = TAX_TYPES
                .iter()
                .map(|(k, a)| (k.to_string(), serde_json::to_value(a).unwrap()))
                .collect();
            Ok(json!({ "tax_types": types }))
        }
        other => panic!("unknown format {other}"),
    };
    let expected = &case["expected"];
    match (expected.get("error"), got) {
        (Some(e), Err(got)) if got.contains(e.as_str().unwrap()) => vec![],
        (Some(e), Err(got)) => vec![format!("expected an error with {e}, got {got:?}")],
        (Some(e), Ok(_)) => vec![format!("expected an error with {e}, got a result")],
        (None, Err(got)) => vec![format!("unexpected error {got:?}")],
        (None, Ok(got)) => {
            let mut diffs = Diffs(Vec::new());
            diffs.value("", "", expected, &got);
            diffs.0
        }
    }
}

#[test]
fn golden_import_cases() {
    let dir = golden_dir().join("import");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no import cases in {}", dir.display());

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
        "{} of {} import cases match",
        paths.len() - failed.len(),
        paths.len()
    );
    assert!(
        failed.is_empty(),
        "import cases with mismatches: {failed:?}"
    );
}
