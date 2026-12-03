//! Reference cases `golden/strategies/*.json` (format: golden/README.md).

use std::path::PathBuf;

use quantifynance_core::date::Date;
use quantifynance_core::engine::Market;
use quantifynance_core::strategies::{
    equal_risk_contribution, CrossSectional, DualMomentum, RiskWeights, StaticMix, TrendFilter,
    VolTarget,
};
use serde::de::DeserializeOwned;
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

fn flat(v: &Value) -> Vec<f64> {
    v.as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap().iter().map(num))
        .collect()
}

fn market(m: &Value) -> Market {
    fn opt(v: &Value) -> Option<&Value> {
        (!v.is_null()).then_some(v)
    }
    Market {
        dates: m["dates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d.as_str().unwrap().parse::<Date>().unwrap())
            .collect(),
        asset_keys: m["asset_keys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| k.as_str().unwrap().to_string())
            .collect(),
        prices: flat(&m["prices"]),
        cash_rate: opt(&m["cash_rate"]).map(|r| r.as_array().unwrap().iter().map(num).collect()),
        signal_prices: opt(&m["signal_prices"]).map(flat),
        start: m["start"].as_u64().unwrap_or(0) as usize,
        end: m["end"].as_u64().map(|e| e as usize),
    }
}

fn params<T: DeserializeOwned>(input: &Value) -> T {
    serde_json::from_value(input["params"].clone()).expect("params")
}

fn run_case(name: &str, case: &Value) -> Vec<String> {
    let input = &case["input"];
    let strategy = input["strategy"].as_str().unwrap();
    let got: Result<Vec<f64>, String> = if strategy == "equal_risk_contribution" {
        Ok(equal_risk_contribution(&flat(&input["cov"]), 500, 1e-12))
    } else {
        let m = market(&input["market"]);
        match strategy {
            "static" => params::<StaticMix>(input).weights(&m),
            "trend_filter" => params::<TrendFilter>(input).weights(&m),
            "dual_momentum" => params::<DualMomentum>(input).weights(&m),
            "cross_sectional" => params::<CrossSectional>(input).weights(&m),
            "inverse_vol" => params::<RiskWeights>(input).inverse_vol(&m),
            "risk_parity" => params::<RiskWeights>(input).risk_parity(&m),
            "vol_target_overlay" => params::<VolTarget>(input).apply(&m, &flat(&input["weights"])),
            s => panic!("unknown strategy {s}"),
        }
    };
    let got = match got {
        Ok(w) => w,
        Err(e) => return vec![format!("{name}: {e}")],
    };
    let exp = &case["expected"]["weights"];
    let expected = if exp[0].is_array() {
        flat(exp)
    } else {
        exp.as_array().unwrap().iter().map(num).collect()
    };
    let n = if exp[0].is_array() {
        exp[0].as_array().unwrap().len()
    } else {
        expected.len()
    };
    if got.len() != expected.len() {
        return vec![format!(
            "{name}: {} weights, expected {}",
            got.len(),
            expected.len()
        )];
    }
    for (k, (a, e)) in got.iter().zip(&expected).enumerate() {
        if (a - e).abs() > 1e-12_f64.max(1e-9 * e.abs()) {
            return vec![format!(
                "{name}: bar {} asset {}: got {a}, expected {e}",
                k / n,
                k % n
            )];
        }
    }
    Vec::new()
}

#[test]
fn strategy_reference_cases() {
    let dir = golden_dir().join("strategies");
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
