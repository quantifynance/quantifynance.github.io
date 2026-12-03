//! optimize_mix on a two-asset universe where one asset dominates.

use std::collections::BTreeMap;

use quantifynance_core::bootstrap::stationary_bootstrap_indices;
use quantifynance_core::date::Date;
use quantifynance_core::holdings::{cash_book, Book};
use quantifynance_core::plan::{
    build_universe, futures, AssetClass, Draw, Frame, Futures, FuturesSpec, Plan, Registry,
    RunOptions, SourceMeta, Transition, Universe,
};
use quantifynance_core::rng::Rng;
use quantifynance_core::tax::AssetType;
use quantifynance_search::mix::{optimize_mix, MixSearch};

const ASSETS: [&str; 2] = ["msci_world_1x", "gold_eur"];

fn setup() -> (Book, Universe) {
    let dates: Vec<Date> = (0..)
        .map(|k| Date::new(2021, 1, 4).unwrap().add_days(k))
        .filter(|d| d.weekday() < 5)
        .take(800)
        .collect();
    let mut rng = Rng::new(3);
    let (mut good, mut bad) = (100.0, 100.0);
    let mut data = vec![Vec::new(), Vec::new()];
    for _ in &dates {
        good *= 1.0008 + 0.004 * (rng.uniform() - 0.5);
        bad *= 0.9996 + 0.02 * (rng.uniform() - 0.5);
        data[0].push(good);
        data[1].push(bad);
    }
    let frame = Frame {
        dates,
        columns: ASSETS.iter().map(|k| k.to_string()).collect(),
        data,
    };
    let fund = AssetType {
        teilfreistellung_rate: 0.3,
        vorab: true,
        private_sale: false,
        stock: false,
    };
    let registry: Registry = [
        (ASSETS[0], AssetClass::Equity),
        (ASSETS[1], AssetClass::Gold),
    ]
    .into_iter()
    .map(|(k, c)| {
        let meta = SourceMeta {
            asset_class: c,
            leverage: 1.0,
            cost_bps: 5.0,
            tax_type: fund.clone(),
            underlying: None,
        };
        (k.to_string(), meta)
    })
    .collect();
    let as_of = Date::new(2025, 1, 15).unwrap();
    let book = cash_book(50_000.0, as_of, BTreeMap::from([(2025, 0.0253)]), 1000.0);
    let new: Vec<String> = ASSETS.iter().map(|k| k.to_string()).collect();
    let uni = build_universe(&book, &[], &new, &registry, &frame, None, None).unwrap();
    (book, uni)
}

fn scenario(book: &Book, uni: &Universe, seed: u64) -> Futures {
    let mut rng = Rng::new(seed);
    let mut resample = |n: usize| stationary_bootstrap_indices(n, 60.0, &mut rng);
    let spec = FuturesSpec {
        years: 1,
        cash_rate: 0.02,
        ..FuturesSpec::default()
    };
    let draw = Draw::Bootstrap {
        n_paths: 3,
        resample: &mut resample,
    };
    futures(book, uni, &spec, draw).unwrap()
}

fn run(
    seed: u64,
) -> (
    BTreeMap<String, f64>,
    Vec<quantifynance_search::mix::MixRow>,
) {
    let (book, uni) = setup();
    let scenarios = vec![
        ("a".to_string(), scenario(&book, &uni, seed)),
        ("b".to_string(), scenario(&book, &uni, seed + 1)),
    ];
    let assets: Vec<String> = ASSETS.iter().map(|k| k.to_string()).collect();
    let now = Plan {
        transition: Transition::Now,
        ..Plan::default()
    };
    let all_bad = Plan {
        target: Some(BTreeMap::from([(ASSETS[1].to_string(), 1.0)])),
        ..now.clone()
    };
    let search = MixSearch {
        assets: &assets,
        scenarios: &scenarios,
        gamma: 3.0,
        n_trials: 15,
        caps: &[],
        plan: &now,
        benchmarks: &[("all bad".to_string(), all_bad)],
        opts: &RunOptions::default(),
        seed,
    };
    optimize_mix(&book, &uni, &search).unwrap()
}

#[test]
fn finds_the_dominant_asset_and_ranks_rows() {
    let (best, rows) = run(11);
    assert!(best[ASSETS[0]] > 0.8, "best mix {best:?}");
    assert!((best.values().sum::<f64>() - 1.0).abs() < 1e-12);
    assert_eq!(rows.len(), 16); // 15 trials + 1 benchmark
    assert!(rows.windows(2).all(|w| w[0].objective >= w[1].objective));
    assert_eq!(rows.last().unwrap().plan, "all bad");
    assert!(rows.iter().all(|r| r.ce.len() == 2 && r.p50.len() == 2));
    assert_eq!(run(11).0, best); // deterministic per seed
}
