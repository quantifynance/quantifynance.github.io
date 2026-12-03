//! Strategy trees: hand-computed signal cases, the hysteresis latch,
//! causality, valid weights and the JSON format.

use quantifynance_core::date::Date;
use quantifynance_core::engine::Market;
use quantifynance_core::rng::Rng;
use quantifynance_core::tree::{signal_series, Node, SignalKind, Strategy};
use serde_json::json;

fn close(got: &[f64], want: &[f64]) {
    assert_eq!(got.len(), want.len());
    for (g, w) in got.iter().zip(want) {
        assert!(
            (g.is_nan() && w.is_nan()) || (g - w).abs() < 1e-12,
            "got {got:?}, want {want:?}"
        );
    }
}

const NAN: f64 = f64::NAN;

#[test]
fn ema_matches_hand_case() {
    // seed SMA(1,2,3) = 2, then 0.5 * x + 0.5 * prev
    let got = signal_series(
        SignalKind::Ema,
        &[1.0, 2.0, 3.0, 4.0, 5.0],
        &days([1.0, 2.0, 3.0, 4.0, 5.0].len(), 1),
        3,
    )
    .unwrap();
    close(&got, &[NAN, NAN, 2.0, 3.0, 4.0]);
}

#[test]
fn rsi_matches_hand_case() {
    // changes +1 -1 -> 50; -1 +2 -> 100 * 2 / 3
    let got = signal_series(
        SignalKind::Rsi,
        &[1.0, 2.0, 1.0, 3.0],
        &days([1.0, 2.0, 1.0, 3.0].len(), 1),
        2,
    )
    .unwrap();
    close(&got, &[NAN, NAN, 50.0, 200.0 / 3.0]);
}

#[test]
fn momentum_and_drawdown_match_hand_cases() {
    let x = [10.0, 12.0, 9.0, 15.0];
    close(
        &signal_series(SignalKind::Momentum, &x, &days(x.len(), 1), 2).unwrap(),
        &[NAN, NAN, -0.1, 0.25],
    );
    close(
        &signal_series(SignalKind::Drawdown, &x, &days(x.len(), 1), 3).unwrap(),
        &[NAN, NAN, -0.25, 0.0],
    );
}

#[test]
fn vol_is_annualised_by_the_bars_a_year_of_its_window() {
    // log returns ln2, 0 -> sample sd ln2 / sqrt2; daily bars (crypto) give
    // 365.25 bars a year, weekly bars 365.25 / 7
    let x = [1.0, 2.0, 2.0];
    let sd = 2f64.ln() / 2f64.sqrt();
    let daily = signal_series(SignalKind::Vol, &x, &days(3, 1), 2).unwrap();
    close(&daily, &[NAN, NAN, sd * 365.25f64.sqrt()]);
    let weekly = signal_series(SignalKind::Vol, &x, &days(3, 7), 2).unwrap();
    close(&weekly, &[NAN, NAN, sd * (365.25f64 / 7.0).sqrt()]);
}

fn days(n: usize, step: i64) -> Vec<Date> {
    let start = Date::new(2020, 1, 1).unwrap();
    (0..n as i64).map(|i| start.add_days(i * step)).collect()
}

fn market(prices: Vec<f64>, keys: &[&str]) -> Market {
    let n = keys.len();
    let start = Date::new(2020, 1, 1).unwrap();
    Market {
        dates: (0..prices.len() / n)
            .map(|t| start.add_days(t as i64))
            .collect(),
        asset_keys: keys.iter().map(|k| k.to_string()).collect(),
        prices,
        cash_rate: None,
        signal_prices: None,
        start: 0,
        end: None,
    }
}

#[test]
fn hysteresis_latches() {
    let m = market(vec![100.0, 106.0, 102.0, 96.0, 94.0, 104.0, 106.0], &["a"]);
    let tree: Node = serde_json::from_value(json!({
        "kind": "if",
        "cond": {"kind": "hysteresis", "value": {"kind": "price", "asset": "a"},
                 "level": {"kind": "const", "value": 100.0}, "enter": 0.05, "exit": 0.05},
        "then": {"kind": "weights", "mix": [["a", 1.0]]},
        "otherwise": {"kind": "weights", "mix": []}
    }))
    .unwrap();
    assert_eq!(
        tree.weights(&m).unwrap(),
        [0.0, 1.0, 1.0, 1.0, 0.0, 0.0, 1.0]
    );
}

#[test]
fn rate_is_the_cash_rate_per_bar() {
    let mut m = market(vec![100.0; 4], &["a"]);
    let tree: Node = serde_json::from_value(json!({
        "kind": "if",
        "cond": {"kind": "compare", "op": "gt", "left": {"kind": "rate"},
                 "right": {"kind": "const", "value": 0.03}},
        "then": {"kind": "weights", "mix": []},
        "otherwise": {"kind": "weights", "mix": [["a", 1.0]]}
    }))
    .unwrap();
    assert!(tree.check(&m).unwrap_err().contains("cash rate"));
    m.cash_rate = Some(vec![0.01, 0.04, 0.05, 0.02]);
    assert_eq!(tree.weights(&m).unwrap(), [1.0, 0.0, 0.0, 1.0]);
    let rate: Node = serde_json::from_value(json!({"kind": "rate"})).unwrap();
    assert_eq!(rate.series(&m).unwrap(), [0.01, 0.04, 0.05, 0.02]);
    assert_eq!(
        serde_json::to_value(&rate).unwrap(),
        json!({"kind": "rate"})
    );
}

fn random_market(seed: u64, t_n: usize) -> Market {
    let mut rng = Rng::new(seed);
    let keys = ["a", "b", "c"];
    let mut p = vec![100.0; keys.len()];
    let mut prices = Vec::new();
    for _ in 0..t_n {
        for x in p.iter_mut() {
            *x *= 1.0 + 0.02 * (rng.uniform() - 0.5);
        }
        prices.extend(&p);
    }
    market(prices, &keys)
}

/// One tree per node kind (and both signal comparisons).
fn zoo() -> Vec<Node> {
    let sig = |s: &str, a: &str, p: usize| json!({"kind": "signal", "signal": s, "asset": a, "period": p});
    let price = |a: &str| json!({"kind": "price", "asset": a});
    let w = |a: &str, x: f64| json!({"kind": "weights", "mix": [[a, x]]});
    let trees = vec![
        json!({"kind": "if",
               "cond": {"kind": "and", "items": [
                   {"kind": "compare", "op": "gt", "left": price("a"), "right": sig("sma", "a", 20)},
                   {"kind": "not", "item": {"kind": "compare", "op": "lt", "left": sig("rsi", "b", 14), "right": {"kind": "const", "value": 30.0}}}]},
               "then": w("a", 1.0), "otherwise": w("b", 0.5)}),
        json!({"kind": "if",
               "cond": {"kind": "or", "items": [
                   {"kind": "compare", "op": "gt", "left": sig("ema", "a", 10), "right": sig("sma", "a", 30)},
                   {"kind": "compare", "op": "lt", "left": sig("drawdown", "c", 40), "right": {"kind": "const", "value": -0.1}}]},
               "then": {"kind": "sum", "items": [w("a", 0.3), w("c", 0.3)]},
               "otherwise": {"kind": "weights", "mix": []}}),
        json!({"kind": "if",
               "cond": {"kind": "hysteresis", "value": price("b"), "level": sig("sma", "b", 25), "enter": 0.01, "exit": 0.02},
               "then": {"kind": "vol_target", "inner": w("b", 1.0), "target_vol": 0.1, "lookback": 20},
               "otherwise": {"kind": "inverse_vol", "universe": ["a", "c"], "lookback": 30}}),
        json!({"kind": "if",
               "cond": {"kind": "compare", "op": "gt", "left": sig("momentum", "a", 30), "right": sig("vol", "a", 30)},
               "then": {"kind": "dual_momentum", "universe": ["a", "b", "c"], "lookback": 40, "top_k": 2},
               "otherwise": {"kind": "risk_parity", "universe": ["a", "b"], "lookback": 40}}),
        json!({"kind": "cross_sectional", "universe": ["a", "b", "c"], "lookback": 30, "top_k": 2}),
    ];
    trees
        .into_iter()
        .map(|t| serde_json::from_value(t).unwrap())
        .collect()
}

#[test]
fn signals_are_causal() {
    let m = random_market(7, 300);
    let n = m.asset_keys.len();
    for tree in zoo() {
        let base = tree.weights(&m).unwrap();
        for cut in [50, 120, 250] {
            let mut later = m.clone();
            let mut rng = Rng::new(cut as u64);
            for v in later.prices[(cut + 1) * n..].iter_mut() {
                *v *= 0.5 + rng.uniform();
            }
            let w = tree.weights(&later).unwrap();
            assert_eq!(
                w[..(cut + 1) * n],
                base[..(cut + 1) * n],
                "{} looks ahead of bar {cut}",
                tree.name()
            );
        }
    }
}

#[test]
fn weights_are_valid() {
    for seed in 0..5 {
        let m = random_market(seed, 200);
        for tree in zoo() {
            let w = tree.weights(&m).unwrap();
            assert_eq!(w.len(), 200 * 3);
            assert!(
                w.iter().all(|x| x.is_finite() && *x >= 0.0),
                "{}",
                tree.name()
            );
            for row in w.chunks(3) {
                assert!(row.iter().sum::<f64>() <= 1.0 + 1e-9, "{}", tree.name());
            }
        }
    }
}

#[test]
fn json_roundtrip_and_rejects_unknown() {
    for tree in zoo() {
        let s = Strategy {
            root: tree,
            rebalance: Default::default(),
        };
        let back: Strategy = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }
    let unknown = json!({"kind": "weights", "mix": [], "extra": 1});
    assert!(serde_json::from_value::<Node>(unknown).is_err());
    let unknown_leaf = json!({"kind": "dual_momentum", "universe": ["a"], "bogus": 1});
    assert!(serde_json::from_value::<Node>(unknown_leaf).is_err());

    let m = random_market(1, 10);
    let bool_as_alloc: Node = serde_json::from_value(json!({
        "kind": "if",
        "cond": {"kind": "const", "value": 1.0},
        "then": {"kind": "weights", "mix": []},
        "otherwise": {"kind": "weights", "mix": []}
    }))
    .unwrap();
    assert!(bool_as_alloc.weights(&m).unwrap_err().contains("Bool"));
    let unknown_asset: Node =
        serde_json::from_value(json!({"kind": "price", "asset": "zz"})).unwrap();
    assert!(unknown_asset.check(&m).is_err());
}

#[test]
fn unknown_stays_unknown_through_not() {
    // SMA(3) is unknown on bars 0 and 1: neither `price > sma` nor its `not`
    // may hold there, so the `if` takes the else branch.
    let m = market(vec![10.0, 9.0, 8.0, 7.0], &["a"]);
    let above = json!({"kind": "compare", "op": "gt", "left": {"kind": "price", "asset": "a"},
                       "right": {"kind": "signal", "signal": "sma", "asset": "a", "period": 3}});
    let tree = |cond: serde_json::Value| -> Node {
        serde_json::from_value(json!({"kind": "if", "cond": cond,
            "then": {"kind": "weights", "mix": [["a", 1.0]]}, "otherwise": {"kind": "weights", "mix": []}}))
        .unwrap()
    };
    assert_eq!(
        tree(above.clone()).weights(&m).unwrap(),
        [0.0, 0.0, 0.0, 0.0]
    );
    assert_eq!(
        tree(json!({"kind": "not", "item": above.clone()}))
            .weights(&m)
            .unwrap(),
        [0.0, 0.0, 1.0, 1.0]
    );
    // `or` with a known true is true even next to an unknown
    let always = json!({"kind": "compare", "op": "gt", "left": {"kind": "price", "asset": "a"},
                        "right": {"kind": "const", "value": 0.0}});
    assert_eq!(
        tree(json!({"kind": "or", "items": [above.clone(), always]}))
            .weights(&m)
            .unwrap(),
        [1.0, 1.0, 1.0, 1.0]
    );
}

#[test]
fn check_rejects_bad_leaves_and_parameters() {
    let m = random_market(1, 10);
    for bad in [
        json!({"kind": "dual_momentum", "universe": ["zz"], "lookback": 5}),
        json!({"kind": "dual_momentum", "universe": [], "lookback": 5}),
        json!({"kind": "cross_sectional", "universe": ["a"], "lookback": 5, "top_k": 0}),
        json!({"kind": "risk_parity", "universe": ["a", "b"], "lookback": 0}),
        json!({"kind": "vol_target", "inner": {"kind": "weights", "mix": []}, "target_vol": 0.1, "max_scale": 1.5}),
        json!({"kind": "if", "cond": {"kind": "hysteresis", "value": {"kind": "price", "asset": "a"},
               "level": {"kind": "const", "value": 1.0}, "enter": -0.1, "exit": 0.0},
               "then": {"kind": "weights", "mix": []}, "otherwise": {"kind": "weights", "mix": []}}),
        json!({"kind": "if", "cond": {"kind": "compare", "op": "gt",
               "left": {"kind": "signal", "signal": "vol", "asset": "a", "period": 1},
               "right": {"kind": "const", "value": 0.1}},
               "then": {"kind": "weights", "mix": []}, "otherwise": {"kind": "weights", "mix": []}}),
    ] {
        let node: Node = serde_json::from_value(bad.clone()).unwrap();
        assert!(node.check(&m).is_err(), "accepted {bad}");
    }
}

#[test]
fn open_parts_backtest_as_their_defaults() {
    let m = random_market(3, 120);
    let rule = |period: serde_json::Value, otherwise: serde_json::Value| -> Node {
        serde_json::from_value(json!({"kind": "if",
            "cond": {"kind": "compare", "op": "gt", "left": {"kind": "price", "asset": "a"},
                     "right": {"kind": "signal", "signal": "sma", "asset": "a", "period": period}},
            "then": {"kind": "weights", "mix": [["a", 1.0]]}, "otherwise": otherwise}))
        .unwrap()
    };
    let cash = json!({"kind": "weights", "mix": []});
    let b = json!({"kind": "weights", "mix": [["b", 0.5]]});
    let open = json!({"kind": "open", "type": "allocation"});
    let closed = rule(json!(30), cash.clone());
    assert!(closed.is_closed());
    assert!(serde_json::to_string(&closed)
        .unwrap()
        .contains(r#""period":30}"#));

    // midpoint, explicit value, declared default
    let mid = rule(json!({"min": 20, "max": 41}), open.clone());
    assert!(!mid.is_closed());
    assert_eq!(mid.weights(&m).unwrap(), closed.weights(&m).unwrap());
    let valued = rule(
        json!({"min": 10, "max": 50, "value": 30}),
        json!({"kind": "open", "type": "allocation", "default": b, "max_depth": 3}),
    );
    valued.check(&m).unwrap();
    assert_eq!(
        valued.weights(&m).unwrap(),
        rule(json!(30), b.clone()).weights(&m).unwrap()
    );
    let back: Node = serde_json::from_str(&serde_json::to_string(&valued).unwrap()).unwrap();
    assert_eq!(back, valued);

    // an open condition without default is unknown: the else branch
    let open_cond: Node = serde_json::from_value(json!({"kind": "if",
        "cond": {"kind": "open", "type": "bool"},
        "then": {"kind": "weights", "mix": [["a", 1.0]]}, "otherwise": b}))
    .unwrap();
    let b_node: Node = serde_json::from_value(b.clone()).unwrap();
    assert_eq!(open_cond.weights(&m).unwrap(), b_node.weights(&m).unwrap());

    for bad in [
        rule(json!({"min": 20, "max": 40, "value": 50}), cash.clone()),
        rule(json!({"min": 40, "max": 20}), cash.clone()),
        rule(json!({"min": 0, "max": 20}), cash.clone()),
        rule(
            json!(30),
            json!({"kind": "open", "type": "bool", "default": cash}),
        ),
        rule(
            json!(30),
            json!({"kind": "open", "type": "allocation", "default": open}),
        ),
    ] {
        assert!(bad.check(&m).is_err(), "accepted {bad:?}");
    }
    assert!(serde_json::from_value::<Node>(json!({"kind": "const", "value": {"min": 1}})).is_err());
}
