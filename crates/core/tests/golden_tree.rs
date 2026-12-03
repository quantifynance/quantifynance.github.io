//! Every `golden/strategies/*.json` case rebuilt as a strategy tree gives the
//! case's weights. Trend and static rules are rebuilt from atoms (If, Compare,
//! Signal, Weights, Sum), the ranking and risk rules as leaves.

use std::path::PathBuf;

use quantifynance_core::date::Date;
use quantifynance_core::engine::Market;
use quantifynance_core::tree::Node;
use serde_json::{json, Value};

fn golden_dir() -> PathBuf {
    std::env::var_os("GOLDEN_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../golden"))
}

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
    let opt = |v: &Value| (!v.is_null()).then(|| v.clone());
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
        signal_prices: opt(&m["signal_prices"]).map(|v| flat(&v)),
        start: m["start"].as_u64().unwrap_or(0) as usize,
        end: m["end"].as_u64().map(|e| e as usize),
    }
}

/// Weights mix of one asset (cash when `asset` is None).
fn single(asset: Option<&Value>, w: &Value) -> Value {
    match asset {
        Some(a) if !a.is_null() => json!({"kind": "weights", "mix": [[a, w]]}),
        _ => json!({"kind": "weights", "mix": []}),
    }
}

/// The tree for a case, or None for cases that are not a strategy
/// (`equal_risk_contribution` on a bare covariance).
fn tree(input: &Value) -> Option<Value> {
    let p = &input["params"];
    let mut leaf = p.clone();
    Some(match input["strategy"].as_str().unwrap() {
        "static" => json!({"kind": "weights", "mix": p["weights"]}),
        "trend_filter" => {
            let items: Vec<Value> = p["weights"]
                .as_array()
                .unwrap()
                .iter()
                .map(|aw| {
                    let (a, w) = (&aw[0], &aw[1]);
                    json!({
                        "kind": "if",
                        "cond": {"kind": "compare", "op": "gt",
                                 "left": {"kind": "price", "asset": a},
                                 "right": {"kind": "signal", "signal": "sma", "asset": a, "period": p["period"]}},
                        "then": single(Some(a), w),
                        "otherwise": single(p.get("fallback"), w),
                    })
                })
                .collect();
            json!({"kind": "sum", "items": items})
        }
        "dual_momentum" => {
            leaf["kind"] = json!("dual_momentum");
            leaf
        }
        "cross_sectional" => {
            leaf["kind"] = json!("cross_sectional");
            leaf
        }
        "inverse_vol" => {
            leaf["kind"] = json!("inverse_vol");
            leaf
        }
        "risk_parity" => {
            leaf["kind"] = json!("risk_parity");
            leaf
        }
        "vol_target_overlay" => return None,
        "equal_risk_contribution" => return None,
        s => panic!("unknown strategy {s}"),
    })
}

fn compare(name: &str, got: &[f64], exp: &Value) -> Result<(), String> {
    let expected = flat(exp);
    let n = exp[0].as_array().unwrap().len();
    if got.len() != expected.len() {
        return Err(format!(
            "{name}: {} weights, expected {}",
            got.len(),
            expected.len()
        ));
    }
    for (k, (a, e)) in got.iter().zip(&expected).enumerate() {
        if (a - e).abs() > 1e-12_f64.max(1e-9 * e.abs()) {
            return Err(format!(
                "{name}: bar {} asset {}: got {a}, expected {e}",
                k / n,
                k % n
            ));
        }
    }
    Ok(())
}

#[test]
fn trees_rebuild_strategies() {
    let dir = golden_dir().join("strategies");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    let (mut errors, mut ran) = (Vec::new(), 0);
    for path in &paths {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let case: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let input = &case["input"];
        let Some(t) = tree(input) else { continue };
        let node: Node = serde_json::from_value(t).unwrap_or_else(|e| panic!("{name}: {e}"));
        let m = market(&input["market"]);
        let res = node
            .weights(&m)
            .and_then(|w| compare(&name, &w, &case["expected"]["weights"]));
        if let Err(e) = res {
            errors.push(e);
        }
        ran += 1;
    }
    assert!(ran >= 25, "only {ran} cases rebuilt");
    assert!(
        errors.is_empty(),
        "{} mismatches in {ran} cases:\n{}",
        errors.len(),
        errors.join("\n")
    );
}

/// `VolTarget { inner }` scales the inner tree's weights like the overlay.
#[test]
fn vol_target_node_matches_overlay() {
    let dir = golden_dir().join("strategies");
    let case: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("trend_cash.json")).unwrap())
            .unwrap();
    let input = &case["input"];
    let m = market(&input["market"]);
    let inner = tree(input).unwrap();
    let node: Node = serde_json::from_value(json!({
        "kind": "vol_target", "inner": inner,
        "target_vol": 0.1, "lookback": 60, "max_scale": 1.0, "step": 0.05
    }))
    .unwrap();
    let inner_w = serde_json::from_value::<Node>(inner)
        .unwrap()
        .weights(&m)
        .unwrap();
    let want = quantifynance_core::strategies::VolTarget {
        target_vol: 0.1,
        lookback: 60,
        max_scale: 1.0,
        step: 0.05,
    }
    .apply(&m, &inner_w)
    .unwrap();
    assert_eq!(node.weights(&m).unwrap(), want);
}
