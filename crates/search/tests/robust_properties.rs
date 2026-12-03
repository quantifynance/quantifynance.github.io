//! Robust search: the robust score prefers a plateau to a spike, the archive
//! does not depend on how batches are split, operators keep the ranges, and
//! jittered neighbours stay within their share of a batch.

use std::collections::BTreeMap;

use quantifynance_core::date::Date;
use quantifynance_core::engine::{Market, PerAsset};
use quantifynance_core::rng::Rng;
use quantifynance_core::tax::{AssetType, TaxLedger, TaxPolicy};
use quantifynance_core::tree::Strategy;
use quantifynance_search::bench::Aggregate;
use quantifynance_search::gp::{
    evaluate_range, evolve, GpConfig, GpState, GrammarConfig, Sampling, SearchOptions, Step,
    Template,
};
use quantifynance_search::robust::Archive;
use quantifynance_search::{Objective, RunCosts};
use serde_json::json;

fn ledger(keys: &[&str]) -> TaxLedger {
    let fund = AssetType {
        teilfreistellung_rate: 0.3,
        vorab: true,
        private_sale: false,
        stock: false,
    };
    TaxLedger::new(
        keys.iter().map(|k| k.to_string()).collect(),
        vec![fund; keys.len()],
        BTreeMap::from([(2020, 0.0), (2021, 0.0), (2022, 0.0), (2023, 0.0253)]),
        1000.0,
        TaxPolicy::default(),
        0.42 * 1.055,
    )
}

fn market(seed: u64, t_n: usize) -> Market {
    let mut rng = Rng::new(seed);
    let mut p = [100.0, 100.0];
    let mut prices = Vec::new();
    for _ in 0..t_n {
        for (i, x) in p.iter_mut().enumerate() {
            *x *= 1.0 + 0.0003 * (1 + i) as f64 + 0.02 * (rng.uniform() - 0.5);
        }
        prices.extend(p);
    }
    Market {
        dates: (0..)
            .map(|k| Date::new(2020, 1, 6).unwrap().add_days(k))
            .filter(|d| d.weekday() < 5)
            .take(t_n)
            .collect(),
        asset_keys: vec!["a".into(), "b".into()],
        prices,
        cash_rate: Some(vec![0.02; t_n]),
        signal_prices: None,
        start: 0,
        end: None,
    }
}

fn grammar() -> GrammarConfig {
    serde_json::from_value(json!({"assets": ["a", "b"], "max_depth": 4})).unwrap()
}

fn config<'a>(tax: &'a TaxLedger, template: Option<Strategy>) -> GpConfig<'a> {
    GpConfig {
        grammar: grammar(),
        template,
        population: 16,
        generations: 4,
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
        seed: 3,
        search: SearchOptions {
            shapes: 2,
            stage2_budget: 30,
            ..Default::default()
        },
    }
}

fn tuned() -> Strategy {
    serde_json::from_value(json!({
        "root": {"kind": "if",
                 "cond": {"kind": "hysteresis", "value": {"kind": "price", "asset": "a"},
                          "level": {"kind": "signal", "signal": "sma", "asset": "a",
                                    "period": {"min": 10, "max": 120}},
                          "enter": {"min": 0.0, "max": 0.03}, "exit": {"min": 0.0, "max": 0.03}},
                 "then": {"kind": "weights", "mix": [["a", 1.0]]},
                 "otherwise": {"kind": "weights", "mix": [["a", {"min": 0.0, "max": 0.6}],
                                                          ["b", {"min": 0.0, "max": 0.6}]]}},
        "rebalance": {"threshold": 0.02, "band": 0.1}
    }))
    .unwrap()
}

/// A wide plateau at 1.0 and a narrow spike 1 pp above it: the best raw
/// score is on the spike, the best robust score on the plateau.
#[test]
fn robust_score_prefers_the_plateau_to_the_spike() {
    let f = |x: f64| {
        if (0.84..0.86).contains(&x) {
            1.01
        } else if (0.2..0.6).contains(&x) {
            1.0
        } else {
            0.5
        }
    };
    let mut a = Archive::new(0.1);
    let s = tuned();
    for i in 0..=200 {
        let x = i as f64 / 200.0;
        a.push("s", s.clone(), vec![x], vec![x], f(x), 0.0, 0.0, Vec::new());
    }
    let pts = a.points();
    let raw = (0..pts.len())
        .max_by(|&i, &j| pts[i].score.total_cmp(&pts[j].score))
        .unwrap();
    let robust = (0..pts.len())
        .max_by(|&i, &j| pts[i].robust().total_cmp(&pts[j].robust()))
        .unwrap();
    assert!((0.84..0.86).contains(&pts[raw].norm[0]));
    assert!(
        (0.3..0.5).contains(&pts[robust].norm[0]),
        "{}",
        pts[robust].norm[0]
    );
}

fn run(cfg: &GpConfig, m: &Market, chunks: usize) -> GpState {
    let mut st = GpState::new(
        cfg.grammar.clone(),
        cfg.template.as_ref(),
        cfg.population,
        cfg.generations,
        cfg.seed,
        cfg.search.clone(),
    )
    .unwrap();
    while !st.done() {
        let pending = st.pending();
        let n = pending.len();
        let mut fit = Vec::new();
        for k in 0..chunks {
            fit.extend(evaluate_range(
                &pending,
                k * n / chunks..(k + 1) * n / chunks,
                m,
                cfg,
            ));
        }
        st.tell(fit).unwrap();
    }
    st
}

#[test]
fn archive_does_not_depend_on_the_batch_split() {
    let m = market(1, 400);
    let tax = ledger(&["a", "b"]);
    let cfg = config(&tax, None);
    let (one, three) = (run(&cfg, &m, 1), run(&cfg, &m, 3));
    let view = |s: &GpState| -> Vec<(String, u64, u64)> {
        s.archive()
            .points()
            .iter()
            .map(|p| {
                (
                    format!("{:?}", p.strategy),
                    p.score.to_bits(),
                    p.robust().to_bits(),
                )
            })
            .collect()
    };
    assert!(one.archive().len() > 20);
    assert_eq!(view(&one), view(&three));
}

#[test]
fn jittered_neighbours_stay_within_their_share() {
    let m = market(2, 400);
    let tax = ledger(&["a", "b"]);
    let mut cfg = config(&tax, None);
    cfg.generations = 6;
    let st = run(&cfg, &m, 1);
    let max = (0.3 * cfg.population as f64) as usize;
    assert!(st.history().iter().all(|h| h.jittered <= max));
    assert!(
        st.history().iter().any(|h| h.jittered > 0),
        "no neighbours asked"
    );
}

/// Blend crossover of two trees of one shape and parameter steps keep every
/// number within its range, and the mix of a weights node at most 1.
#[test]
fn operators_keep_numbers_within_ranges() {
    let g = grammar();
    let t = tuned();
    let tpl = Template::new(&t, &g).unwrap();
    let mut rng = Rng::new(9);
    let (mut a, mut b) = (tpl.random(&g, &mut rng), tpl.random(&g, &mut rng));
    let nums = tpl.numbers(&a, &g);
    assert_eq!(nums.len(), 5);
    let mut blends = 0;
    for k in 0..4000 {
        let sigma = 0.2 - 0.15 * k as f64 / 4000.0;
        let c = if rng.uniform() < 0.5 {
            tpl.mutate_with(&a, &g, sigma, &mut rng)
        } else {
            blends += 1;
            tpl.crossover(&a, &b, &g, &mut rng).0
        };
        let v = Template::values(&c, &nums);
        for (n, x) in nums.iter().zip(&v) {
            assert!(n.lo <= *x && *x <= n.hi, "{} = {x} outside", n.id());
        }
        assert!(v[3] + v[4] <= 1.0 + 1e-12);
        assert_eq!(Template::shape(&c, &nums), Template::shape(&t, &nums));
        (a, b) = (c, a);
    }
    assert!(blends > 1000);
}

/// Points on a 2-D grid, scored by `f`; the archive's regions.
fn regions_of(
    f: impl Fn(f64, f64) -> f64,
    delta: f64,
) -> Vec<quantifynance_search::robust::Component> {
    let mut a = Archive::new(0.1);
    let s = tuned();
    for i in 0..=40 {
        for j in 0..=40 {
            let (x, y) = (i as f64 / 40.0, j as f64 / 40.0);
            a.push(
                "s",
                s.clone(),
                vec![x, y],
                vec![x, y],
                f(x, y),
                0.0,
                0.0,
                Vec::new(),
            );
        }
    }
    a.regions(0, 5, delta)
}

#[test]
fn regions_recover_a_known_plateau() {
    let plateau = |x: f64, y: f64| {
        if (0.3..=0.6).contains(&x) && (0.2..=0.5).contains(&y) {
            1.0
        } else {
            0.0
        }
    };
    let r = regions_of(plateau, 0.05);
    assert_eq!(r.len(), 1, "{r:?}");
    let step = 1.0 / 40.0;
    // the robust score dips near the plateau's edge: the region lies within
    // it, at most a radius in from each side
    for (k, (lo, hi)) in [(0.3, 0.6), (0.2, 0.5)].into_iter().enumerate() {
        assert!(
            r[0].lo[k] >= lo - step && r[0].lo[k] <= lo + 0.1 + step,
            "{k}: {r:?}"
        );
        assert!(
            r[0].hi[k] <= hi + step && r[0].hi[k] >= hi - 0.1 - step,
            "{k}: {r:?}"
        );
    }
}

#[test]
fn two_plateaus_give_two_components() {
    let two = |x: f64, y: f64| {
        let a = (0.1..=0.3).contains(&x) && (0.1..=0.3).contains(&y);
        let b = (0.6..=0.9).contains(&x) && (0.6..=0.9).contains(&y);
        if a || b {
            1.0
        } else {
            0.0
        }
    };
    let r = regions_of(two, 0.05);
    assert_eq!(r.len(), 2);
    assert!(r[0].members.len() > r[1].members.len(), "largest first");
    assert!(r[0].lo[0] >= 0.6 - 1e-9 && r[1].hi[0] <= 0.3 + 1e-9);
}

/// A template without open nodes is tuned in stage 2 alone: coverage, then
/// TPE, each trial counted for the deflated Sharpe; the result has regions.
#[test]
fn tuning_numbers_runs_stage_two_and_finds_regions() {
    let m = market(3, 400);
    let tax = ledger(&["a", "b"]);
    let mut cfg = config(&tax, Some(tuned()));
    cfg.search.stage2_budget = 60;
    let st = run(&cfg, &m, 2);
    assert!(st.done());
    assert!(st.history().iter().all(|h| h.stage == 2));
    let stage2 = st.stage2();
    assert_eq!(stage2.len(), 1);
    assert_eq!((stage2[0].1, stage2[0].2), (60, 60));
    assert!(st.n_evaluated() > 40 && st.n_evaluated() <= 60);
    assert_eq!(st.sharpes().len(), st.archive().len());
    let regions = st.regions();
    assert_eq!(regions.len(), 1);
    assert!(regions[0].tuned && !regions[0].components.is_empty());
    let c = &regions[0].components[0];
    for (n, (lo, hi)) in regions[0].numbers.iter().zip(&c.intervals) {
        assert!(n.lo <= *lo && lo <= hi && *hi <= n.hi, "{}", n.id());
    }
    assert!(Template::new(&tuned(), &grammar())
        .unwrap()
        .within(&c.centre, &grammar()));
    assert_eq!(view_of(&st), view_of(&run(&cfg, &m, 1)), "batch split");
}

fn view_of(s: &GpState) -> Vec<(String, u64)> {
    s.archive()
        .points()
        .iter()
        .map(|p| (format!("{:?}", p.strategy), p.score.to_bits()))
        .collect()
}

/// Uniform sampling evaluates exactly the grid, coarse first.
#[test]
fn uniform_sampling_runs_the_grid() {
    let m = market(4, 400);
    let tax = ledger(&["a", "b"]);
    let t: Strategy = serde_json::from_value(json!({
        "root": {"kind": "if",
                 "cond": {"kind": "compare", "op": "gt", "left": {"kind": "price", "asset": "a"},
                          "right": {"kind": "signal", "signal": "sma", "asset": "a",
                                    "period": {"min": 20, "max": 60}}},
                 "then": {"kind": "weights", "mix": [["a", 1.0]]},
                 "otherwise": {"kind": "weights", "mix": [["b", {"min": 0.0, "max": 1.0}]]}}
    }))
    .unwrap();
    let mut cfg = config(&tax, Some(t));
    cfg.search.sampling = Sampling::Uniform;
    cfg.search.step = Some(Step::Each(
        [("0.1:0".to_string(), 10.0), ("2:0".to_string(), 0.25)].into(),
    ));
    cfg.search.stage2_budget = 1000;
    let st = run(&cfg, &m, 1);
    assert_eq!(st.stage2()[0].2, 25, "5 periods x 5 weights");
    let mut seen: Vec<(u64, u64)> = st
        .archive()
        .points()
        .iter()
        .map(|p| (p.values[0] as u64, (p.values[1] * 100.0).round() as u64))
        .collect();
    assert!(
        seen.iter().all(|(p, w)| p % 10 == 0 && w % 25 == 0),
        "{seen:?}"
    );
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), st.archive().len());
}

/// After the generations the best shapes are tuned; every trial of both
/// stages counts for the deflated Sharpe.
#[test]
fn both_stages_count_for_multiple_testing() {
    let m = market(5, 400);
    let tax = ledger(&["a", "b"]);
    let cfg = config(&tax, None);
    let res = evolve(&m, &cfg, |_| {}).unwrap();
    let st = run(&cfg, &m, 1);
    assert!(st.history().iter().any(|h| h.stage == 1));
    assert!(st.history().iter().any(|h| h.stage == 2));
    let tuned: usize = st.stage2().iter().map(|t| t.1).sum();
    assert!(tuned > 0 && st.stage2().len() <= 2);
    assert_eq!(res.n_evaluated, st.n_evaluated());
    assert_eq!(st.sharpes().len(), st.archive().len());
    assert!(st.regions().iter().all(|r| r.tuned));
}

/// The default radius leaves about `k` neighbours under even sampling of
/// the budget, never less than 0.1.
#[test]
fn auto_radius_grows_with_the_numbers() {
    use quantifynance_search::robust::auto_radius;
    assert_eq!(auto_radius(2, 5, 1500), 0.1);
    assert!((auto_radius(6, 5, 1500) - 0.194).abs() < 0.01);
    assert!(auto_radius(8, 5, 1500) > auto_radius(6, 5, 1500));
    assert_eq!(auto_radius(3, 0, 0), 0.1);
}

/// A plateau with +-1 pp of noise: the noise estimate is near the noise's
/// spread, and a region as deep as the noise covers most of the plateau
/// where a shallow one breaks it up.
#[test]
fn noise_sets_a_region_deep_enough_for_the_plateau() {
    let mut rng = Rng::new(7);
    let mut a = Archive::new(0.1);
    let s = tuned();
    for i in 0..=400 {
        let x = i as f64 / 400.0;
        let base = if (0.2..0.7).contains(&x) { 0.10 } else { 0.05 };
        let y = base + 0.02 * (rng.uniform() - 0.5);
        a.push("s", s.clone(), vec![x], vec![x], y, 0.0, 0.0, Vec::new());
    }
    let sd = 0.02 / 12f64.sqrt();
    let noise = a.noise(0, 5, None);
    assert!(noise > 0.7 * sd && noise < 1.6 * sd, "{noise} vs {sd}");
    let covered = |d: f64| -> usize { a.regions(0, 5, d).iter().map(|c| c.members.len()).sum() };
    let (shallow, deep) = (covered(0.0005), covered(noise));
    assert!(deep > 3 * shallow, "{shallow} {deep}");
    let r = a.regions(0, 5, noise);
    assert!(r[0].lo[0] >= 0.15 && r[0].hi[0] <= 0.75, "{r:?}");
}

/// A spike that wins overall but loses one era is not in the every-era
/// region; the plateau that holds in every era is.
#[test]
fn every_era_regions_drop_what_one_era_rejects() {
    let mut a = Archive::new(0.1);
    let s = tuned();
    for i in 0..=200 {
        let x = i as f64 / 200.0;
        let (score, era2) = if (0.7..0.9).contains(&x) {
            (0.12, 0.0)
        } else if (0.2..0.5).contains(&x) {
            (0.11, 0.1)
        } else {
            (0.05, 0.05)
        };
        let members = vec![score, 0.1, era2, 0.1];
        a.push("s", s.clone(), vec![x], vec![x], score, 0.0, 0.0, members);
    }
    let overall = a.regions(0, 5, 0.015);
    assert!(overall.iter().any(|c| c.lo[0] >= 0.69));
    assert!(overall.iter().any(|c| c.hi[0] <= 0.51));
    let eras = [(1, 0.01), (2, 0.01), (3, 0.01)];
    let steady = a.regions_in(0, 5, 0.015, &eras);
    assert!(!steady.is_empty());
    assert!(steady.iter().all(|c| c.hi[0] <= 0.51), "{steady:?}");
    assert!((a.points()[60].robust_member(2) - 0.1).abs() < 1e-12);
    assert!(a.era_slack(0, 5, &eras) <= 0.0);
    // eras that peak in different places: no point is near every era's
    // best; the most even one misses by about half the disagreement
    let mut b = Archive::new(0.1);
    for i in 0..=200 {
        let x = i as f64 / 200.0;
        b.push(
            "s",
            s.clone(),
            vec![x],
            vec![x],
            0.1,
            0.0,
            0.0,
            vec![0.1, x, 1.0 - x, 0.5],
        );
    }
    let slack = b.era_slack(0, 5, &eras[..2]);
    assert!((slack - (0.5 - 0.01 - 0.05)).abs() < 0.02, "{slack}");
}

/// A tuned search locates its own region centre in the region, a rule of
/// another structure nowhere; limits flag only intervals at a range edge.
#[test]
fn locate_finds_a_rule_in_the_archive() {
    let m = market(3, 400);
    let tax = ledger(&["a", "b"]);
    let mut cfg = config(&tax, Some(tuned()));
    cfg.search.stage2_budget = 80;
    let st = run(&cfg, &m, 1);
    let r = &st.regions()[0];
    let c = &r.components[0];
    let at = st.locate(&c.centre).expect("its own shape");
    assert_eq!(at.values.len(), r.numbers.len());
    assert!(at.neighbours >= 1 && at.score.is_some());
    let (index, inside, outside) = at.region.clone().unwrap();
    assert_eq!(index, 0);
    assert!(inside && outside.is_empty(), "{at:?}");
    let other: Strategy =
        serde_json::from_value(json!({"root": {"kind": "weights", "mix": [["a", 0.5]]}})).unwrap();
    assert!(st.locate(&other).is_none());
    for (j, n) in r.numbers.iter().enumerate() {
        let (lo, hi) = c.intervals[j];
        match c.limits[j] {
            Some(quantifynance_search::gp::Limit::High) => {
                assert!(hi >= n.hi - 0.01 * (n.hi - n.lo))
            }
            Some(quantifynance_search::gp::Limit::Low) => {
                assert!(lo <= n.lo + 0.01 * (n.hi - n.lo))
            }
            None => {}
        }
    }
    assert!(r.delta >= 0.005 && r.radius >= 0.1);
}

/// A sweep moves one number at a time over its range and keeps the others.
#[test]
fn a_sweep_moves_one_number_at_a_time() {
    let m = market(3, 400);
    let tax = ledger(&["a", "b"]);
    let mut cfg = config(&tax, Some(tuned()));
    cfg.search.stage2_budget = 40;
    let st = run(&cfg, &m, 1);
    let c = st.regions()[0].components[0].centre.clone();
    let (_, nums, trials) = st.sweep(&c, 5).expect("its shape");
    let base = Template::values(&c, &nums);
    for j in 0..nums.len() {
        let of: Vec<_> = trials.iter().filter(|t| t.0 == j).collect();
        assert!(!of.is_empty() && of.len() <= 6);
        assert!(
            of.iter().any(|t| (t.1 - base[j]).abs() < 1e-9),
            "the rule's own value"
        );
        for (_, v, t) in of {
            let vals = Template::values(t, &nums);
            assert!((vals[j] - v).abs() < 1e-12);
            for (i, n) in nums.iter().enumerate() {
                if i != j && !n.weight {
                    assert_eq!(vals[i], base[i], "number {i} moved in the sweep of {j}");
                }
            }
            assert_eq!(Template::shape(t, &nums), Template::shape(&c, &nums));
        }
    }
    let other: Strategy =
        serde_json::from_value(json!({"root": {"kind": "weights", "mix": [["a", 0.5]]}})).unwrap();
    assert!(st.sweep(&other, 5).is_none());
}
