//! The test bench: the training set stays before the holdout, the
//! aggregates are ordered, buy and hold reproduces plain backtests, a date
//! window confines every part, and a seed fixes the report.

use std::collections::BTreeMap;

use quantifynance_core::date::Date;
use quantifynance_core::engine::{Market, PerAsset};
use quantifynance_core::rng::Rng;
use quantifynance_core::synthetic::Synthetic;
use quantifynance_core::tax::{AssetType, TaxLedger, TaxPolicy};
use quantifynance_core::tree::{Node, Param, Strategy};
use quantifynance_search::bench::{
    aggregate, holdout_start, run_bench, training_set, Aggregate, BenchSpec, Kpis,
};
use quantifynance_search::gp::run_strategy;
use quantifynance_search::{Objective, RunCosts};
use serde_json::json;

fn ledger() -> TaxLedger {
    let fund = AssetType {
        teilfreistellung_rate: 0.3,
        vorab: true,
        private_sale: false,
        stock: false,
    };
    TaxLedger::new(
        vec!["a".into(), "b".into()],
        vec![fund; 2],
        BTreeMap::from([(2023, 0.0255)]),
        1000.0,
        TaxPolicy::default(),
        0.42 * 1.055,
    )
}

fn costs(tax: &TaxLedger) -> RunCosts<'_> {
    RunCosts {
        tax,
        cost_bps: PerAsset::One(8.0),
        order_fee: 0.0,
        flows: Default::default(),
    }
}

/// Weekdays from 2008-01-07 for `years`; asset a drifts up with noise and
/// falls 35 % over 2011, b is calm.
fn market(years: usize, seed: u64) -> Market {
    let mut rng = Rng::new(seed);
    let dates: Vec<Date> = (0..)
        .map(|k| Date::new(2008, 1, 7).unwrap().add_days(k))
        .filter(|d| d.weekday() < 5)
        .take(years * 261)
        .collect();
    let mut p = [100.0, 100.0];
    let mut prices = Vec::new();
    for d in &dates {
        let crash = if d.year == 2011 { -0.0017 } else { 0.0 };
        p[0] *= 1.0 + 0.0004 + crash + 0.02 * (rng.uniform() - 0.5);
        p[1] *= 1.0 + 0.0001 + 0.004 * (rng.uniform() - 0.5);
        prices.extend(p);
    }
    Market {
        cash_rate: Some(vec![0.01; dates.len()]),
        dates,
        asset_keys: vec!["a".into(), "b".into()],
        prices,
        signal_prices: None,
        start: 0,
        end: None,
    }
}

fn spec() -> BenchSpec {
    BenchSpec {
        n_boot: 6,
        n_synthetic: 3,
        horizon_years: 4,
        synthetic: vec![
            Synthetic::Parametric { years: 3, nu: 5.0 },
            Synthetic::Wraparound { years: 3 },
        ],
        ..BenchSpec::default()
    }
}

fn hold(asset: &str) -> Strategy {
    Strategy {
        root: Node::Weights {
            mix: vec![(asset.into(), Param::Fixed(1.0))],
        },
        rebalance: Default::default(),
    }
}

fn trend() -> Strategy {
    serde_json::from_value(json!({
        "root": {"kind": "if",
                 "cond": {"kind": "compare", "op": "gt",
                          "left": {"kind": "price", "asset": "a"},
                          "right": {"kind": "signal", "signal": "sma", "asset": "a", "period": 100}},
                 "then": {"kind": "weights", "mix": [["a", 1.0]]},
                 "otherwise": {"kind": "weights", "mix": [["b", 1.0]]}},
        "rebalance": {"band": 0.05}
    }))
    .unwrap()
}

#[test]
fn training_set_never_touches_holdout() {
    let m = market(15, 1);
    let s = spec();
    let h = holdout_start(&m, &s);
    let split = m.dates[h];
    let years_out = (m.dates[m.dates.len() - 1].days() - split.days()) as f64 / 365.25;
    assert!(years_out >= 3.0 - 1e-9);
    assert!(((m.dates.len() - h) as f64 / m.dates.len() as f64 - 0.2).abs() < 0.01);
    let set = training_set(&m, &s);
    assert!(set.len() > 2 + s.train_boot, "rolling starts in the set");
    assert_eq!(set.labels.len(), set.history.len());
    let eras = set.labels.iter().filter(|l| l.starts_with("era")).count();
    assert_eq!((eras, set.resampled.len()), (3, s.train_boot));
    for t in set.all() {
        assert!(t.dates.len() <= h, "{} bars", t.dates.len());
        assert!(t.dates.iter().all(|d| *d < split));
        assert_eq!(t.prices.len(), t.dates.len() * 2);
    }
    // A short window: at least three years held out.
    let short = Market {
        end: Some(6 * 261),
        ..market(15, 1)
    };
    let h = holdout_start(&short, &s);
    let span = (short.dates[6 * 261 - 1].days() - short.dates[h].days()) as f64 / 365.25;
    assert!((3.0..3.01).contains(&span), "{span}");
}

#[test]
fn aggregate_order_worst_le_p10_le_p25_le_median() {
    let mut rng = Rng::new(3);
    for n in [1, 2, 7, 40] {
        let v: Vec<f64> = (0..n).map(|_| rng.uniform() - 0.5).collect();
        let [w, p10, p25, med] = [
            Aggregate::Worst,
            Aggregate::P10,
            Aggregate::P25,
            Aggregate::Median,
        ]
        .map(|a| aggregate(&v, a));
        assert!(
            w <= p10 && p10 <= p25 && p25 <= med,
            "{n}: {w} {p10} {p25} {med}"
        );
    }
    let v = [5.0, 1.0, 3.0, 2.0, 4.0];
    assert_eq!(aggregate(&v, Aggregate::Median), 3.0);
    assert_eq!(aggregate(&v, Aggregate::P25), 2.0);
    assert_eq!(aggregate(&v, Aggregate::Worst), 1.0);
    let parsed: Aggregate = serde_json::from_str("\"p10\"").unwrap();
    assert_eq!(parsed, Aggregate::P10);
}

fn plain(s: &Strategy, m: &Market, from: Date, to: Date, tax: &TaxLedger) -> Kpis {
    let w = m.between(from, to);
    let res = run_strategy(s, &w, &costs(tax)).unwrap();
    Kpis::of(&res, &w)
}

#[test]
fn buy_and_hold_bench_matches_plain_backtests() {
    let m = market(15, 2);
    let tax = ledger();
    let s = hold("a");
    let r = run_bench(&s, &m, &costs(&tax), &spec(), Objective::Cagr).unwrap();
    let last = m.dates[m.dates.len() - 1];
    assert_eq!(r.holdout.strategy, plain(&s, &m, r.split, last, &tax));
    assert_eq!(r.holdout.strategy, r.holdout.benchmark);
    // Five equal periods covering the training years from their first day.
    assert_eq!(r.periods.len(), 5);
    assert_eq!(r.periods[0].from, m.dates[m.start]);
    for (p, q) in r.periods.iter().zip(&r.periods[1..]) {
        assert!(p.to < q.from);
    }
    for p in &r.periods {
        assert_eq!(p.strategy, plain(&s, &m, p.from, p.to, &tax));
        assert!(p.to < r.split);
    }
    // The 2011 fall of a is found, and buy and hold of a goes through it.
    let c = r
        .crises
        .iter()
        .find(|c| c.peak.year <= 2011 && c.trough.year >= 2011)
        .unwrap_or_else(|| panic!("the 2011 crisis: {:?}", r.crises));
    assert_eq!(c.strategy_drawdown, c.benchmark_drawdown);
    assert!(c.benchmark_drawdown < -0.2);
    assert_eq!(r.sensitivity[0].0, "as is");
    assert_eq!(r.synthetic.len(), 2);
    assert!(r.starts.n >= 5 && r.boot.n == 6);
    // The fan: one path per start, from 100, ordered, and buy and hold is
    // its own benchmark.
    let f = &r.fan;
    assert_eq!(
        (f.n, f.years.len()),
        (r.starts.n, r.horizon_years as usize * 12 + 1)
    );
    assert_eq!(f.median, f.benchmark_median);
    assert!(f.worst[0] == 100.0 && f.best[0] == 100.0);
    for k in 0..f.years.len() {
        assert!(f.worst[k] <= f.p25[k] && f.p25[k] <= f.median[k]);
        assert!(f.median[k] <= f.p75[k] && f.p75[k] <= f.best[k]);
    }
}

#[test]
fn window_restricts_every_part() {
    let full = market(18, 4);
    let (from, to) = (
        Date::new(2010, 1, 1).unwrap(),
        Date::new(2022, 12, 31).unwrap(),
    );
    let m = full.between(from, to);
    // Garbage after the window must not change anything.
    let mut other = m.clone();
    let e = m.window_end();
    for x in other.prices[e * 2..].iter_mut() {
        *x *= 0.01;
    }
    let tax = ledger();
    let a = run_bench(&trend(), &m, &costs(&tax), &spec(), Objective::Cagr).unwrap();
    let b = run_bench(&trend(), &other, &costs(&tax), &spec(), Objective::Cagr).unwrap();
    assert_eq!(format!("{a:?}"), format!("{b:?}"));
    assert_eq!((a.from, a.to), (m.dates[m.start], m.dates[e - 1]));
    assert!(a.from <= a.split && a.split <= to);
    for p in &a.periods {
        assert!(from <= p.from && p.to <= to);
    }
    for c in &a.crises {
        assert!(from <= c.peak && c.recovery.is_none_or(|r| r <= to));
    }
}

#[test]
fn bench_is_deterministic_in_seed() {
    let m = market(12, 5);
    let tax = ledger();
    let run = |seed| {
        let s = BenchSpec { seed, ..spec() };
        format!(
            "{:?}",
            run_bench(&trend(), &m, &costs(&tax), &s, Objective::Sharpe).unwrap()
        )
    };
    assert_eq!(run(1), run(1));
    assert_ne!(run(1), run(2));
}

/// The web benches a search's front without periods, synthetic markets and
/// crises; its start-date and resampled figures stay those of the full bench.
#[test]
fn light_bench_keeps_starts_and_resampled() {
    let m = market(12, 5);
    let tax = ledger();
    let full = run_bench(&trend(), &m, &costs(&tax), &spec(), Objective::Cagr).unwrap();
    let light = BenchSpec {
        folds: 0,
        synthetic: Vec::new(),
        crisis_threshold: 1.0,
        ..spec()
    };
    let light = run_bench(&trend(), &m, &costs(&tax), &light, Objective::Cagr).unwrap();
    assert!(!full.crises.is_empty() && !full.periods.is_empty());
    assert!(light.crises.is_empty() && light.periods.is_empty() && light.synthetic.is_empty());
    assert_eq!((light.starts, light.boot), (full.starts, full.boot));
}
