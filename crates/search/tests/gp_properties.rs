//! Grammar GP: typed operators, determinism, worker split, that it finds a
//! planted rule, and that a template's fixed part survives.

use std::collections::{BTreeMap, BTreeSet};

use quantifynance_core::date::Date;
use quantifynance_core::engine::{Market, PerAsset};
use quantifynance_core::rng::Rng;
use quantifynance_core::tax::{AssetType, TaxLedger, TaxPolicy};
use quantifynance_core::tree::{Strategy, Ty};
use quantifynance_search::bench::{training_set, Aggregate, BenchSpec};
use quantifynance_search::gp::run_strategy;
use quantifynance_search::gp::{
    crossover, evaluate_range, evolve, fitness, mutate, random_strategy, within, GpConfig, GpState,
    GrammarConfig, SearchOptions, Template,
};
use quantifynance_search::{score, Objective, RunCosts};
use serde_json::{json, Value};

fn ledger(keys: &[&str]) -> TaxLedger {
    let n = keys.len();
    let fund = AssetType {
        teilfreistellung_rate: 0.3,
        vorab: true,
        private_sale: false,
        stock: false,
    };
    TaxLedger::new(
        keys.iter().map(|k| k.to_string()).collect(),
        vec![fund; n],
        BTreeMap::from([
            (2020, 0.0),
            (2021, 0.0),
            (2022, 0.0),
            (2023, 0.0253),
            (2024, 0.0229),
        ]),
        1000.0,
        TaxPolicy::default(),
        0.42 * 1.055,
    )
}

fn dates(t_n: usize) -> Vec<Date> {
    (0..)
        .map(|k| Date::new(2020, 1, 6).unwrap().add_days(k))
        .filter(|d| d.weekday() < 5)
        .take(t_n)
        .collect()
}

fn noisy_market(seed: u64, t_n: usize) -> Market {
    let mut rng = Rng::new(seed);
    let mut p = [100.0, 100.0, 100.0];
    let mut prices = Vec::new();
    for _ in 0..t_n {
        for (i, x) in p.iter_mut().enumerate() {
            *x *= 1.0 + 0.0002 * (1 + i) as f64 + 0.02 * (rng.uniform() - 0.5);
        }
        prices.extend(p);
    }
    Market {
        dates: dates(t_n),
        asset_keys: vec!["a".into(), "b".into(), "c".into()],
        prices,
        cash_rate: Some(vec![0.02; t_n]),
        signal_prices: None,
        start: 0,
        end: None,
    }
}

fn grammar(assets: &[&str], kinds: Option<&[&str]>, max_depth: usize) -> GrammarConfig {
    let mut g: GrammarConfig = serde_json::from_value(json!({
        "assets": assets, "max_depth": max_depth
    }))
    .unwrap();
    if let Some(k) = kinds {
        g.kinds = k.iter().map(|s| s.to_string()).collect();
    }
    g
}

fn config<'a>(g: GrammarConfig, tax: &'a TaxLedger, pop: usize, gens: usize) -> GpConfig<'a> {
    GpConfig {
        grammar: g,
        template: None,
        population: pop,
        generations: gens,
        costs: RunCosts {
            tax,
            cost_bps: PerAsset::One(8.0),
            order_fee: 0.0,
            flows: Default::default(),
        },
        objective: Objective::Cagr,
        max_dd: None,
        training: Default::default(),
        aggregate: Aggregate::Median,
        seed: 11,
        search: SearchOptions {
            shapes: 0,
            ..Default::default()
        },
    }
}

#[test]
fn operators_keep_types_and_depth() {
    let m = noisy_market(1, 50);
    let kinds = [
        "if",
        "and",
        "not",
        "compare",
        "weights",
        "sma",
        "momentum",
        "vol_target",
    ];
    let g = grammar(&["a", "b", "c"], Some(&kinds), 5);
    let mut rng = Rng::new(5);
    let mut a = random_strategy(&g, &mut rng);
    let mut b = random_strategy(&g, &mut rng);
    for _ in 0..10_000 {
        let c = if rng.uniform() < 0.5 {
            mutate(&a, &g, &mut rng)
        } else {
            crossover(&a, &b, &g, &mut rng).0
        };
        c.check(&m).unwrap_or_else(|e| panic!("{e}: {c:?}"));
        assert_eq!(c.root.ty(), Ty::Allocation);
        assert!(within(&c, &g), "outside grammar: {c:?}");
        (a, b) = (c, a);
    }
}

#[test]
fn same_seed_same_front() {
    let m = noisy_market(2, 300);
    let tax = ledger(&["a", "b", "c"]);
    let g = grammar(&["a", "b", "c"], None, 4);
    let run = || {
        let r = evolve(&m, &config(g.clone(), &tax, 12, 3), |_| {}).unwrap();
        (
            r.front
                .iter()
                .map(|i| i.strategy.clone())
                .collect::<Vec<_>>(),
            r.best.fitness.objectives,
        )
    };
    assert_eq!(run(), run());
}

#[test]
fn worker_split_invariant() {
    let m = noisy_market(3, 300);
    let tax = ledger(&["a", "b", "c"]);
    let mut cfg = config(grammar(&["a", "b", "c"], None, 4), &tax, 8, 1);
    cfg.training = training_set(&m, &BenchSpec::default());
    let mut rng = Rng::new(9);
    let pop: Vec<Strategy> = (0..8)
        .map(|_| random_strategy(&cfg.grammar, &mut rng))
        .collect();
    let whole = evaluate_range(&pop, 0..8, &m, &cfg);
    let split: Vec<_> = [0..3, 3..5, 5..8]
        .into_iter()
        .flat_map(|r| evaluate_range(&pop, r, &m, &cfg))
        .collect();
    assert_eq!(whole.len(), 8);
    assert_eq!(whole, split);
}

/// One asset in alternating 250-bar up and down regimes: holding it above
/// its SMA(50) and cash below is far better than buy-and-hold.
#[test]
fn finds_planted_rule() {
    let t_n = 2000;
    let mut rng = Rng::new(4);
    let mut p = 100.0;
    let mut prices = Vec::new();
    for t in 0..t_n {
        let drift = if (t / 250) % 2 == 0 { 1.003 } else { 0.997 };
        p *= drift + 0.01 * (rng.uniform() - 0.5);
        prices.push(p);
    }
    let m = Market {
        dates: dates(t_n),
        asset_keys: vec!["a".into()],
        prices,
        cash_rate: None,
        signal_prices: None,
        start: 0,
        end: None,
    };
    let tax = ledger(&["a"]);
    let kinds = ["if", "compare", "weights", "sma"];
    let cfg = config(grammar(&["a"], Some(&kinds), 3), &tax, 60, 40);
    let planted: Strategy = serde_json::from_value(json!({
        "root": {"kind": "if",
                 "cond": {"kind": "compare", "op": "gt",
                          "left": {"kind": "price", "asset": "a"},
                          "right": {"kind": "signal", "signal": "sma", "asset": "a", "period": 50}},
                 "then": {"kind": "weights", "mix": [["a", 1.0]]},
                 "otherwise": {"kind": "weights", "mix": []}},
        "rebalance": {"threshold": 0.02}
    }))
    .unwrap();
    let target = fitness(&planted, &m, &cfg).objectives[0];
    let hold: Strategy =
        serde_json::from_value(json!({"root": {"kind": "weights", "mix": [["a", 1.0]]}})).unwrap();
    assert!(target > fitness(&hold, &m, &cfg).objectives[0] + 0.05);
    let res = evolve(&m, &cfg, |_| {}).unwrap();
    assert!(
        res.best.fitness.objectives[0] >= 0.95 * target,
        "best {} vs planted {target}: {:?}",
        res.best.fitness.objectives[0],
        res.best.strategy
    );
}

/// `if price(a) > SMA(a, 20..60) and <open bool> then a: 0.5..1 else <open
/// allocation>`, with a fixed rebalance rule.
fn template() -> Strategy {
    serde_json::from_value(json!({
        "root": {"kind": "if",
                 "cond": {"kind": "and", "items": [
                     {"kind": "compare", "op": "gt", "left": {"kind": "price", "asset": "a"},
                      "right": {"kind": "signal", "signal": "sma", "asset": "a",
                                "period": {"min": 20, "max": 60}}},
                     {"kind": "open", "type": "bool", "max_depth": 3}]},
                 "then": {"kind": "weights", "mix": [["a", {"min": 0.5, "max": 1.0}]]},
                 "otherwise": {"kind": "open", "type": "allocation"}},
        "rebalance": {"threshold": 0.02, "band": 0.07}
    }))
    .unwrap()
}

/// `c` is the template `t` with its open nodes filled and its open numbers
/// fixed inside their ranges; everything else equal.
fn fills(t: &Value, c: &Value) -> bool {
    match (t, c) {
        (Value::Object(o), _) if o.get("kind") == Some(&json!("open")) => c.is_object(),
        (Value::Object(o), Value::Number(x)) if o.contains_key("min") => {
            let x = x.as_f64().unwrap();
            o["min"].as_f64().unwrap() <= x && x <= o["max"].as_f64().unwrap()
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|w| fills(v, w)))
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(v, w)| fills(v, w))
        }
        _ => t == c,
    }
}

#[test]
fn template_operators_keep_skeleton_and_ranges() {
    let m = noisy_market(1, 80);
    // the fixed part may use an asset the grammar does not offer
    let g = grammar(&["b", "c"], None, 5);
    let t = template();
    t.check(&m).unwrap();
    let tpl = Template::new(&t, &g).unwrap();
    let tv = serde_json::to_value(&t).unwrap();
    let mut rng = Rng::new(3);
    let (mut a, mut b) = (tpl.random(&g, &mut rng), tpl.random(&g, &mut rng));
    let (mut periods, mut weights) = (BTreeSet::new(), BTreeSet::new());
    for _ in 0..5_000 {
        let c = if rng.uniform() < 0.5 {
            tpl.mutate(&a, &g, &mut rng)
        } else {
            tpl.crossover(&a, &b, &g, &mut rng).0
        };
        c.check(&m).unwrap_or_else(|e| panic!("{e}: {c:?}"));
        assert!(c.root.is_closed(), "open: {c:?}");
        assert!(tpl.within(&c, &g), "outside grammar: {c:?}");
        let cv = serde_json::to_value(&c).unwrap();
        assert!(fills(&tv, &cv), "skeleton changed: {cv}");
        periods.insert(cv["root"]["cond"]["items"][0]["right"]["period"].to_string());
        weights.insert(cv["root"]["then"]["mix"][0][1].to_string());
        (a, b) = (c, a);
    }
    assert!(
        periods.len() > 10 && weights.len() > 10,
        "open numbers barely move"
    );
}

#[test]
fn template_results_are_closed_fills() {
    let m = noisy_market(2, 300);
    let tax = ledger(&["a", "b", "c"]);
    let mut cfg = config(grammar(&["a", "b", "c"], None, 4), &tax, 12, 3);
    cfg.template = Some(template());
    let tv = serde_json::to_value(template()).unwrap();
    let res = evolve(&m, &cfg, |_| {}).unwrap();
    for s in res.front.iter().map(|i| &i.strategy) {
        assert!(s.root.is_closed(), "open: {s:?}");
        assert!(fills(&tv, &serde_json::to_value(s).unwrap()), "{s:?}");
    }
}

#[test]
fn closed_template_is_the_result() {
    let m = noisy_market(3, 300);
    let tax = ledger(&["a", "b", "c"]);
    let mut cfg = config(grammar(&["a", "b", "c"], None, 4), &tax, 8, 3);
    let fixed: Strategy = serde_json::from_value(json!({
        "root": {"kind": "if",
                 "cond": {"kind": "compare", "op": "gt", "left": {"kind": "price", "asset": "a"},
                          "right": {"kind": "signal", "signal": "sma", "asset": "a", "period": 50}},
                 "then": {"kind": "weights", "mix": [["a", 1.0]]},
                 "otherwise": {"kind": "weights", "mix": [["b", 1.0]]}},
        "rebalance": {"band": 0.05}
    }))
    .unwrap();
    cfg.template = Some(fixed.clone());
    let res = evolve(&m, &cfg, |_| {}).unwrap();
    assert_eq!(res.best.strategy, fixed);
    assert!(res.front.iter().all(|i| i.strategy == fixed));
    assert_eq!(res.n_evaluated, 1);

    let open_number: Strategy = serde_json::from_value(json!({
        "root": {"kind": "if",
                 "cond": {"kind": "compare", "op": "gt", "left": {"kind": "price", "asset": "a"},
                          "right": {"kind": "open", "type": "number"}},
                 "then": {"kind": "weights", "mix": [["a", 1.0]]},
                 "otherwise": {"kind": "weights", "mix": []}}
    }))
    .unwrap();
    assert!(GpState::new(
        cfg.grammar.clone(),
        Some(&open_number),
        8,
        1,
        0,
        Default::default()
    )
    .is_err());
}

#[test]
fn front_is_distinct_and_non_dominated() {
    let m = noisy_market(3, 300);
    let tax = ledger(&["a", "b", "c"]);
    let mut cfg = config(grammar(&["a", "b"], None, 4), &tax, 40, 8);
    cfg.objective = Objective::Sharpe;
    let res = evolve(&m, &cfg, |_| {}).unwrap();
    let f: Vec<&Vec<f64>> = res.front.iter().map(|i| &i.fitness.objectives).collect();
    let dominates = |a: &[f64], b: &[f64]| {
        a.iter().zip(b).all(|(x, y)| x >= y) && a.iter().zip(b).any(|(x, y)| x > y)
    };
    for (i, a) in f.iter().enumerate() {
        for b in &f[i + 1..] {
            assert_ne!(a, b, "two front entries with the same objectives");
            assert!(!dominates(a, b) && !dominates(b, a));
        }
    }
    assert_eq!(res.history.last().unwrap().front_size, f.len());
}

fn digest(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100_0000_01b3)
    })
}

/// The front, objectives and deflated Sharpe of one fixed run without a
/// training set, pinned.
#[test]
fn empty_training_set_is_byte_identical_to_before() {
    let m = noisy_market(2, 300);
    let tax = ledger(&["a", "b", "c"]);
    let g = grammar(&["a", "b", "c"], None, 4);
    let r = evolve(&m, &config(g, &tax, 12, 3), |_| {}).unwrap();
    let text = format!(
        "{:?}",
        (
            &r.front,
            r.deflated_sharpe.to_bits(),
            r.n_evaluated,
            &r.history
        )
    );
    assert_eq!(digest(&text), 1110043197155115522);
}

#[test]
fn fitness_uses_aggregate_over_training_set() {
    let m = noisy_market(6, 1500);
    let tax = ledger(&["a", "b", "c"]);
    let mut cfg = config(grammar(&["a", "b", "c"], None, 4), &tax, 8, 1);
    cfg.training = training_set(&m, &BenchSpec::default());
    assert!(cfg.training.len() > 3);
    let s = random_strategy(&cfg.grammar, &mut Rng::new(12));
    let each: Vec<f64> = cfg
        .training
        .all()
        .map(|t| {
            score(
                &run_strategy(&s, t, &cfg.costs).unwrap(),
                t,
                Objective::Cagr,
                None,
            )
        })
        .collect();
    let lo = each.iter().copied().fold(f64::INFINITY, f64::min);
    let at = |a| {
        let c = GpConfig {
            aggregate: a,
            ..cfg.clone()
        };
        fitness(&s, &m, &c).objectives[0]
    };
    let (worst, p25, median) = (
        at(Aggregate::Worst),
        at(Aggregate::P25),
        at(Aggregate::Median),
    );
    let n_hist = cfg.training.history.len();
    let f = fitness(&s, &m, &cfg);
    assert_eq!(f.members, each, "one score per member, historical first");
    let hist = &each[..n_hist];
    assert_eq!(
        f.resampled,
        Some(quantifynance_search::bench::aggregate(
            &each[n_hist..],
            cfg.aggregate
        ))
    );
    let mut all = cfg.clone();
    all.search.score_members = quantifynance_search::gp::Members::All;
    all.aggregate = Aggregate::Worst;
    assert_eq!(fitness(&s, &m, &all).objectives[0], lo);
    let (lo, hi) = (
        hist.iter().copied().fold(f64::INFINITY, f64::min),
        hist.iter().copied().fold(f64::NEG_INFINITY, f64::max),
    );
    assert_eq!(worst, lo, "the score is over the historical members");
    assert!(lo < hi, "the training markets differ");
    assert!(worst <= p25 && p25 <= median && median <= hi);
    // The drawdown objective stays that of the training window itself.
    let own = run_strategy(&s, &m, &cfg.costs).unwrap().net.max_drawdown;
    let f = fitness(&s, &m, &cfg);
    assert_eq!(f.objectives[1], own);
}

/// Copies of one tree in the final population are one trial for PBO and
/// SPA, not several (a copy of the in-sample best never ranks below it).
#[test]
fn overfit_trials_are_distinct() {
    let m = noisy_market(3, 300);
    let tax = ledger(&["a", "b", "c"]);
    let res = evolve(
        &m,
        &config(grammar(&["a", "b"], None, 3), &tax, 40, 8),
        |_| {},
    )
    .unwrap();
    assert!(res.returns.len() >= 2);
    // The pick is the first trial: PBO and SPA are about it.
    let best = run_strategy(
        &res.best.strategy,
        &m,
        &config(grammar(&["a", "b"], None, 3), &tax, 40, 8).costs,
    )
    .unwrap();
    let bars: Vec<f64> = best.equity.windows(2).map(|w| w[1] / w[0] - 1.0).collect();
    assert_eq!(res.returns[0], bars);
    for (i, a) in res.returns.iter().enumerate() {
        assert!(
            res.returns[i + 1..].iter().all(|b| b != a),
            "trial {i} twice"
        );
    }
}

/// Without a bench spec a fold scores on its own training window only,
/// never on a training set that may reach into its test period.
#[test]
fn walk_forward_without_bench_scores_on_the_fold_only() {
    let m = noisy_market(4, 1500);
    let tax = ledger(&["a", "b", "c"]);
    let own = config(grammar(&["a", "b", "c"], None, 4), &tax, 12, 3);
    let leaky = GpConfig {
        training: training_set(&m, &BenchSpec::default()),
        ..own.clone()
    };
    assert!(!leaky.training.is_empty());
    let fold = quantifynance_search::Fold {
        train_start: m.dates[0],
        test_start: Date::new(2023, 1, 2).unwrap(),
        test_end: Date::new(2024, 12, 31).unwrap(),
    };
    let run = |cfg: &GpConfig| {
        let rows = quantifynance_search::gp::walk_forward(&m, &[fold], cfg, &[], None).unwrap();
        (rows[0].best.clone(), rows[0].train_score)
    };
    assert_eq!(run(&leaky), run(&own));
}

/// PBO and SPA see the variants of every generation, not only the survivors.
#[test]
fn overfit_trials_span_every_generation() {
    let m = noisy_market(3, 300);
    let tax = ledger(&["a", "b", "c"]);
    let res = evolve(
        &m,
        &config(grammar(&["a", "b"], None, 3), &tax, 6, 6),
        |_| {},
    )
    .unwrap();
    assert!(res.returns.len() > 6, "{} trials", res.returns.len());
}

/// A history whose every block picked the same rule is that rule's plain run
/// over the window, sold once at the end: no sale and no tax at a block's
/// edge, the same figure as its benchmark.
#[test]
fn a_cpcv_history_of_one_rule_is_its_plain_run() {
    use quantifynance_core::metrics::compute_all;
    use quantifynance_search::gp::cpcv::{paths, splits, Cpcv, CpcvSplit};
    use quantifynance_search::TestRun;
    let m = noisy_market(7, 1500);
    let tax = ledger(&["a", "b", "c"]);
    let cfg = config(grammar(&["a", "b"], None, 3), &tax, 6, 1);
    let mix: Strategy = serde_json::from_value(json!({
        "root": {"kind": "weights", "mix": [["a", 0.6], ["b", 0.4]]},
        "rebalance": {"band": 0.05}
    }))
    .unwrap();
    let done: Vec<CpcvSplit> = splits(6, 2)
        .into_iter()
        .enumerate()
        .map(|(k, test)| CpcvSplit {
            split: k,
            test,
            best: mix.clone(),
            train_score: 0.0,
            deflated_sharpe: 0.0,
            n_evaluated: 1,
        })
        .collect();
    let p = paths(
        &m,
        &Cpcv::default(),
        &done,
        &[("mix".into(), mix.clone())],
        &cfg.costs,
    )
    .unwrap();
    let res = run_strategy(&mix, &m, &cfg.costs).unwrap();
    let (s, e) = (m.start, m.window_end());
    let mut eq: Vec<f64> = res.equity.iter().map(|x| x / res.equity[0]).collect();
    *eq.last_mut().unwrap() = res.liquidation_value / res.equity[0];
    let plain = compute_all(
        &eq,
        &m.dates[s..e],
        m.cash_rate.as_ref().map(|r| &r[s..e]),
        None,
    );
    for path in &p {
        assert!(
            (path.runs[0].cagr - plain.cagr).abs() < 1e-12,
            "{} vs {}",
            path.runs[0].cagr,
            plain.cagr
        );
        assert_eq!(
            path.runs[0],
            TestRun {
                name: "chosen".into(),
                ..path.runs[1].clone()
            }
        );
    }
}

/// Each path of the cross-validation runs, block by block, the pick of a
/// split that tested that block, and uses each split's test blocks once.
#[test]
fn cpcv_paths_join_out_of_sample_blocks() {
    use quantifynance_search::gp::cpcv::{paths, split, splits, Cpcv};
    let m = noisy_market(5, 1500);
    let tax = ledger(&["a", "b", "c"]);
    let cfg = config(grammar(&["a", "b"], None, 3), &tax, 6, 1);
    let c = Cpcv::default();
    let done: Vec<_> = (0..15)
        .map(|k| split(&m, &c, &cfg, None, k).unwrap())
        .collect();
    assert_eq!(
        done[3],
        split(&m, &c, &cfg, None, 3).unwrap(),
        "a split alone is the same"
    );
    let hold = vec![(
        "Buy and hold a".to_string(),
        serde_json::from_value(json!({"root": {"kind": "weights", "mix": [["a", 1.0]]}})).unwrap(),
    )];
    let p = paths(&m, &c, &done, &hold, &cfg.costs).unwrap();
    assert_eq!(p.len(), 5);
    let mut used = BTreeSet::new();
    for path in &p {
        for (g, k) in path.splits.iter().enumerate() {
            assert!(splits(6, 2)[*k].contains(&g));
            assert!(used.insert((*k, g)), "split {k} block {g} twice");
        }
        assert!(path.runs[0].cagr.is_finite());
        assert_eq!(
            path.runs[1], p[0].runs[1],
            "the benchmark is the same on every path"
        );
    }
    assert_eq!(used.len(), 30);
    assert!(paths(&m, &c, &done[..14], &hold, &cfg.costs).is_err());
}
