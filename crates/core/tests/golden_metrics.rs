//! Reference cases `golden/metrics/*.json` (format: golden/README.md).

use std::path::PathBuf;

use quantifynance_core::date::Date;
use quantifynance_core::metrics::compute_all;
use serde_json::Value;

fn golden_dir() -> PathBuf {
    std::env::var_os("GOLDEN_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../golden"))
}

fn nums(v: &Value) -> Option<Vec<f64>> {
    v.as_array()
        .map(|a| a.iter().map(|x| x.as_f64().unwrap()).collect())
}

#[test]
fn metrics_reference_cases() {
    let dir = golden_dir().join("metrics");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no reference cases in {}", dir.display());
    let mut errors = Vec::new();
    for path in &paths {
        let case: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let (name, input) = (case["name"].as_str().unwrap(), &case["input"]);
        let dates: Vec<Date> = input["dates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d.as_str().unwrap().parse().unwrap())
            .collect();
        let m = compute_all(
            &nums(&input["equity"]).unwrap(),
            &dates,
            nums(&input["cash_rate"]).as_deref(),
            nums(&input["flows"]).as_deref(),
        );
        let got = serde_json::to_value(m).unwrap();
        for (k, e) in case["expected"].as_object().unwrap() {
            let (a, e) = (got[k].as_f64(), e.as_f64());
            let ok = match (a, e) {
                (None, None) => true, // NaN as null
                (Some(a), Some(e)) => a == e || (a - e).abs() <= 1e-9_f64.max(1e-9 * e.abs()),
                _ => false,
            };
            if !ok {
                errors.push(format!("{name}: {k}: got {a:?}, expected {e:?}"));
            }
        }
    }
    assert!(
        errors.is_empty(),
        "{} mismatches:\n{}",
        errors.len(),
        errors.join("\n")
    );
}
