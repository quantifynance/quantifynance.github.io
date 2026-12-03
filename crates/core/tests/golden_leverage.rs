//! Reference cases `golden/leverage/*.json` (format: golden/README.md) and
//! the wipe-out rule of the daily-reset projection.

use std::path::PathBuf;

use quantifynance_core::date::Date;
use quantifynance_core::leverage::{project, LeverCurrency, LeverSpec};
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
fn leverage_reference_cases() {
    let dir = golden_dir().join("leverage");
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
        let dates: Vec<Date> = serde_json::from_value(input["dates"].clone()).unwrap();
        let spec: LeverSpec = serde_json::from_value(input["spec"].clone()).unwrap();
        let got = project(
            &dates,
            &nums(&input["index"]).unwrap(),
            &nums(&input["rate"]).unwrap(),
            nums(&input["eur_per_usd"]).as_deref(),
            &spec,
        )
        .unwrap();
        let want = nums(&case["expected"]["prices"]).unwrap();
        assert_eq!(got.len(), want.len(), "{name}: length");
        let worst = got
            .iter()
            .zip(&want)
            .map(|(a, e)| (a - e).abs() / e.abs().max(1e-12))
            .filter(|x| !x.is_nan())
            .fold(0.0_f64, f64::max);
        let zeros_match = got
            .iter()
            .zip(&want)
            .all(|(a, e)| (*a == 0.0) == (*e == 0.0));
        if worst > 1e-9 || !zeros_match {
            errors.push(format!(
                "{name}: max relative error {worst:e}, zeros match {zeros_match}"
            ));
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn a_day_below_minus_one_over_f_wipes_out() {
    let dates: Vec<Date> = (0..30)
        .map(|i| Date::new(2024, 1, 1).unwrap().add_days(i))
        .collect();
    let mut index = vec![100.0; 30];
    for x in index.iter_mut().skip(10) {
        *x = 60.0; // -40% on day 10, then flat
    }
    index[20] = 90.0;
    let spec = LeverSpec {
        factor: 3.0,
        currency: LeverCurrency::Eur,
        ter: 0.0,
        gap: 0.0,
    };
    let p = project(&dates, &index, &[0.0; 30], None, &spec).unwrap();
    assert!(p[9] > 0.0);
    assert!(p[10..].iter().all(|&x| x == 0.0), "{:?}", &p[8..]);
}
