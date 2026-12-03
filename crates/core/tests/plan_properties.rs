//! Properties of the plan module on synthetic data.

use std::collections::BTreeMap;

use quantifynance_core::date::Date;
use quantifynance_core::holdings::{cash_book, Book, Position};
use quantifynance_core::plan::{
    build_universe, futures, run_plan, run_plans, scenario_returns, splice_window, AssetClass,
    CrashCredit, Draw, Frame, Futures, FuturesSpec, LeverageRule, Plan, Rates, Registry, Rule,
    RunOptions, Scenario, SecurityRow, SourceMeta, Transition, Universe,
};
use quantifynance_core::tax::{AssetType, TaxLedger, TaxPolicy};

/// SplitMix64 with Box-Muller normals.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn uniform(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn normal(&mut self) -> f64 {
        let (u, v) = (self.uniform().max(1e-300), self.uniform());
        (-2.0 * u.ln()).sqrt() * (2.0 * std::f64::consts::PI * v).cos()
    }
    fn below(&mut self, n: usize) -> usize {
        (self.uniform() * n as f64) as usize
    }
}

fn weekdays(from: Date, n: usize) -> Vec<Date> {
    (0..)
        .map(|k| from.add_days(k))
        .filter(|d| d.weekday() < 5)
        .take(n)
        .collect()
}

fn fund() -> AssetType {
    AssetType {
        teilfreistellung_rate: 0.3,
        vorab: true,
        private_sale: false,
        stock: false,
    }
}

fn meta(class: AssetClass, leverage: f64, cost_bps: f64) -> SourceMeta {
    SourceMeta {
        asset_class: class,
        leverage,
        cost_bps,
        tax_type: fund(),
        underlying: None,
    }
}

const KEYS: [&str; 5] = [
    "bund_10y_tr",
    "gold_eur",
    "msci_world_1x",
    "msci_world_2x",
    "msci_world_3x",
];

/// A held fund (proxy msci_world_1x) plus the five registry keys as new
/// assets, on 1000 synthetic bars with a crash.
fn setup() -> (Book, Universe) {
    let dates = weekdays(Date::new(2021, 1, 4).unwrap(), 1000);
    let mut rng = Rng(42);
    let mut px = [100.0; 5];
    let mut data = vec![Vec::new(); 5];
    for t in 0..dates.len() {
        let w = 0.0003 + 0.011 * rng.normal() - if (500..560).contains(&t) { 0.006 } else { 0.0 };
        let r = [
            0.0001 + 0.004 * rng.normal(),
            0.0002 + 0.009 * rng.normal(),
            w,
            2.0 * w,
            3.0 * w,
        ];
        for i in 0..5 {
            px[i] *= 1.0 + r[i];
            data[i].push(px[i]);
        }
    }
    let frame = Frame {
        dates,
        columns: KEYS.iter().map(|k| k.to_string()).collect(),
        data,
    };
    let registry: Registry = [
        ("bund_10y_tr", meta(AssetClass::Bond, 1.0, 5.0)),
        ("gold_eur", meta(AssetClass::Gold, 1.0, 8.0)),
        ("msci_world_1x", meta(AssetClass::Equity, 1.0, 5.0)),
        ("msci_world_2x", meta(AssetClass::Equity, 2.0, 10.0)),
        ("msci_world_3x", meta(AssetClass::Equity, 3.0, 15.0)),
    ]
    .into_iter()
    .map(|(k, m)| (k.to_string(), m))
    .collect();
    let as_of = Date::new(2025, 1, 15).unwrap();
    let mut ledger = TaxLedger::new(
        vec!["IE00".into()],
        vec![fund()],
        BTreeMap::from([(2024, 0.0229), (2025, 0.0253), (2026, 0.025)]),
        1000.0,
        TaxPolicy::default(),
        0.42 * 1.055,
    );
    ledger.buy(0, Date::new(2023, 3, 1).unwrap(), 400.0, 80.0, 1.0);
    ledger.mark(as_of, &[(0, 100.0)]);
    let book = Book {
        positions: vec![Position {
            security: "IE00".into(),
            shares: 400.0,
            price: 100.0,
            value: 40_000.0,
            cost: 32_001.0,
            taxable_gain: 0.0,
            tax_if_sold_now: 0.0,
            weight: 0.0,
        }],
        prices_now: BTreeMap::from([("IE00".to_string(), 100.0)]),
        ledger,
        ..cash_book(10_000.0, as_of, BTreeMap::new(), 1000.0)
    };
    let securities = [SecurityRow {
        security: "IE00".into(),
        proxy: "msci_world_1x".into(),
        tax_type: fund(),
    }];
    let new: Vec<String> = KEYS.iter().map(|k| k.to_string()).collect();
    let uni = build_universe(&book, &securities, &new, &registry, &frame, None, None).unwrap();
    (book, uni)
}

fn yields() -> BTreeMap<String, f64> {
    BTreeMap::from([("bund_10y_tr".to_string(), 0.025)])
}

fn make_futures(book: &Book, uni: &Universe, scenario: Scenario) -> Futures {
    let mut rng = Rng(7);
    let mut resample = move |n: usize| {
        // blocks of 1..=40 bars from random starts, wrapping
        let mut out = Vec::with_capacity(n);
        while out.len() < n {
            let (a, len) = (rng.below(n), 1 + rng.below(40));
            out.extend((a..a + len).map(|i| i % n));
        }
        out.truncate(n);
        out
    };
    let spec = FuturesSpec {
        years: 2,
        scenario,
        bond_yields: yields(),
        cash_rate: 0.02,
        ..FuturesSpec::default()
    };
    let draw = Draw::Bootstrap {
        n_paths: 4,
        resample: &mut resample,
    };
    futures(book, uni, &spec, draw).unwrap()
}

fn target(pairs: &[(&str, f64)]) -> Option<BTreeMap<String, f64>> {
    Some(pairs.iter().map(|(k, w)| (k.to_string(), *w)).collect())
}

#[test]
fn paired_paths_identical_across_plans() {
    let (book, uni) = setup();
    let fut = make_futures(&book, &uni, Scenario::Neutral);
    let current: BTreeMap<String, f64> = fut
        .columns
        .iter()
        .zip(&fut.current_w)
        .map(|(c, w)| (c.clone(), *w))
        .collect();
    let switch = Plan {
        target: target(&[("msci_world_2x", 0.6), ("bund_10y_tr", 0.4)]),
        transition: Transition::Now,
        monthly_savings: 500.0,
        ..Plan::default()
    };
    let plans = vec![
        ("keep".to_string(), Plan::default()),
        (
            "same".to_string(),
            Plan {
                target: Some(current),
                transition: Transition::Now,
                band: None,
                ..Plan::default()
            },
        ),
        ("switch".to_string(), switch.clone()),
        ("switch again".to_string(), switch),
    ];
    let rows = run_plans(&fut, &book, &uni, &plans, &RunOptions::default(), 0..4).unwrap();
    let by = |plan: &str| -> Vec<f64> {
        rows.iter()
            .filter(|r| r.plan == plan)
            .map(|r| r.liquidation_value)
            .collect()
    };
    assert_eq!(by("switch"), by("switch again"));
    for (k, (s, kp)) in by("same").iter().zip(by("keep")).enumerate() {
        assert!((s - kp).abs() <= 1e-9 * s.abs(), "path {k}: {s} != {kp}");
    }
    assert!(rows
        .iter()
        .filter(|r| r.plan == "same")
        .all(|r| r.n_trades == 0));
    let mut keep = by("keep");
    keep.dedup();
    assert_eq!(keep.len(), 4, "different futures, the same for every plan");
}

#[test]
fn neutral_scenario_hits_target_log_return() {
    let (_, uni) = setup();
    let r = &uni.returns;
    let n = r.dates.len();
    let bpy = n as f64 / ((r.dates[n - 1].days() - r.dates[0].days()) as f64 / 365.25);
    let periods = [
        (
            Date::new(2021, 3, 1).unwrap(),
            Date::new(2021, 12, 31).unwrap(),
        ),
        (
            Date::new(2023, 1, 1).unwrap(),
            Date::new(2023, 6, 30).unwrap(),
        ),
    ];
    for p in [None, Some(&periods[..])] {
        let out =
            scenario_returns(&uni, &Scenario::Neutral, &yields(), &BTreeMap::new(), p).unwrap();
        let mean_log = |k: &str| {
            let v = &out.data[k];
            v.iter().map(|x| x.ln_1p()).sum::<f64>() / v.len() as f64 * bpy
        };
        for (k, want) in [
            ("msci_world_1x", 0.055),
            ("gold_eur", 0.025),
            ("bund_10y_tr", 0.025f64.ln_1p()),
        ] {
            assert!((mean_log(k) - want).abs() < 1e-10, "{k}: {}", mean_log(k));
        }
        // leveraged: L x the shift of the 1x index, on the same bars
        let rows: Vec<usize> = out
            .dates
            .iter()
            .map(|d| r.dates.binary_search(d).unwrap())
            .collect();
        let shift = |k: &str| out.data[k][0] - r.data[k][rows[0]];
        for (k, lev) in [("msci_world_2x", 2.0), ("msci_world_3x", 3.0)] {
            assert!((shift(k) - lev * shift("msci_world_1x")).abs() < 1e-15);
        }
    }
}

fn signal_rule() -> LeverageRule {
    LeverageRule {
        diversifiers: vec![("bund_10y_tr".into(), 0.2)],
        target_vol: Some(0.25),
        lookback: 40,
        sma: Some(50),
        step: 0.1,
        ..LeverageRule::default()
    }
}

fn crash() -> CrashCredit {
    CrashCredit {
        drawdown: 0.1,
        confirm_sma: Some(20),
        fraction: 0.3,
        ..CrashCredit::default()
    }
}

#[test]
fn signals_use_only_past_prices() {
    let (book, uni) = setup();
    let fut = make_futures(&book, &uni, Scenario::Historical);
    let n = fut.columns.len();
    let (prices, dates) = quantifynance_core::plan::with_history(&fut, &fut.paths[0]);
    let t_n = dates.len();
    let rule = signal_rule();
    let full = rule.weights(&prices, &dates, &fut.columns).unwrap();
    let (draw, repay) = crash().signals(&prices, &dates, &fut.columns, 100).unwrap();
    assert!(draw.iter().any(|d| *d), "the crash case needs a draw");
    for k in [45, 120, 300, 555, t_n - 1] {
        let w = rule
            .weights(&prices[..k * n], &dates[..k], &fut.columns)
            .unwrap();
        assert_eq!(w, full[..k * n]);
        let (d, r) = crash()
            .signals(&prices[..k * n], &dates[..k], &fut.columns, 100)
            .unwrap();
        assert_eq!((&d[..], &r[..]), (&draw[..k], &repay[..k]));
    }
}

#[test]
fn changing_prices_after_bar_k_changes_nothing_before_it() {
    let (book, uni) = setup();
    let fut = make_futures(&book, &uni, Scenario::Historical);
    let n = fut.columns.len();
    let plan = Plan {
        rule: Some(Rule::Leverage(signal_rule())),
        transition: Transition::Now,
        credit: Some(crash()),
        ..Plan::default()
    };
    let k = 300;
    let base = &fut.paths[1];
    let mut bumped = base.clone();
    let t_n = base.len() / n;
    for t in k..t_n {
        let f = 0.5 + (t - k) as f64 / (t_n - k) as f64;
        for x in &mut bumped[t * n..(t + 1) * n] {
            *x *= f;
        }
    }
    let a = run_plan(&fut, base, &plan, &book, &uni, 1.0).unwrap();
    let b = run_plan(&fut, &bumped, &plan, &book, &uni, 1.0).unwrap();
    assert_eq!(a.equity[..k], b.equity[..k]);
    let before = |r: &quantifynance_core::engine::SimResult| {
        r.trades
            .iter()
            .filter(|t| t.bar < k)
            .map(|t| (t.bar, t.asset, t.shares.to_bits()))
            .collect::<Vec<_>>()
    };
    assert_eq!(before(&a), before(&b));
    assert_ne!(a.trades, b.trades);
    let events = |r: &quantifynance_core::engine::SimResult| {
        r.credit
            .as_ref()
            .unwrap()
            .events
            .iter()
            .filter(|e| e.bar < k)
            .map(|e| (e.bar, e.kind))
            .collect::<Vec<_>>()
    };
    assert_eq!(events(&a), events(&b));
}

#[test]
fn a_leveraged_source_with_an_index_moves_with_it_and_borrows_at_todays_rate() {
    let dates = weekdays(Date::new(2021, 1, 4).unwrap(), 600);
    let mut rng = Rng(7);
    let (mut w, mut w2) = (100.0, 100.0);
    let (mut pw, mut pw2) = (Vec::new(), Vec::new());
    for _ in 0..dates.len() {
        let r = 0.0003 + 0.01 * rng.normal();
        w *= 1.0 + r;
        w2 *= 1.0 + 2.0 * r - 0.0001;
        pw.push(w);
        pw2.push(w2);
    }
    let frame = Frame {
        dates: dates.clone(),
        columns: vec!["w".into(), "w2".into()],
        data: vec![pw, pw2],
    };
    let registry: Registry = [
        ("w", meta(AssetClass::Equity, 1.0, 5.0)),
        (
            "w2",
            SourceMeta {
                underlying: Some("w".into()),
                ..meta(AssetClass::Equity, 2.0, 10.0)
            },
        ),
    ]
    .into_iter()
    .map(|(k, m)| (k.to_string(), m))
    .collect();
    let book = cash_book(10_000.0, dates[dates.len() - 1], BTreeMap::new(), 1000.0);
    let new = vec!["w".to_string(), "w2".to_string()];
    let uni = build_universe(&book, &[], &new, &registry, &frame, None, None).unwrap();
    // 4 % until 30 days before the last rate, 1 % since: today is 1 %.
    let last = dates[dates.len() - 1];
    let rate: Vec<f64> = dates
        .iter()
        .map(|d| {
            if d.days() > last.days() - 30 {
                0.01
            } else {
                0.04
            }
        })
        .collect();
    let financing = BTreeMap::from([(
        "w2".to_string(),
        Rates {
            dates: dates.clone(),
            rate: rate.clone(),
        },
    )]);
    let r = &uni.returns;
    let n = r.dates.len();
    let bpy = n as f64 / ((r.dates[n - 1].days() - r.dates[0].days()) as f64 / 365.25);
    let out = scenario_returns(&uni, &Scenario::Neutral, &yields(), &financing, None).unwrap();
    let shift = |k: &str| out.data[k][0] - r.data[k][0];
    let sampled = r
        .dates
        .iter()
        .map(|d| rate[dates.binary_search(d).unwrap()])
        .sum::<f64>()
        / n as f64;
    let want = 2.0 * shift("w") + (sampled - 0.01) / bpy;
    assert!(
        (shift("w2") - want).abs() < 1e-15,
        "{} vs {want}",
        shift("w2")
    );
    assert!(sampled - 0.01 > 0.02);
}

fn from_json(v: serde_json::Value) -> Plan {
    serde_json::from_value(v).unwrap()
}

type Outcome = (f64, f64, usize, Option<(f64, f64, f64)>);

/// Rows without the phase report, to compare a phase plan with the old form.
fn outcome(rows: &[quantifynance_core::plan::PlanRow], plan: &str) -> Vec<Outcome> {
    rows.iter()
        .filter(|r| r.plan == plan)
        .map(|r| {
            (
                r.liquidation_value,
                r.tax_paid,
                r.n_trades,
                r.income
                    .as_ref()
                    .map(|i| (i.years_to_switch, i.switch_value, i.shortfall)),
            )
        })
        .collect()
}

#[test]
fn one_phase_plan_equals_the_old_target_plan() {
    let (book, uni) = setup();
    let fut = make_futures(&book, &uni, Scenario::Neutral);
    let mix = serde_json::json!({"msci_world_2x": 0.6, "bund_10y_tr": 0.4});
    for (shift, transition) in [
        (serde_json::json!("now"), Transition::Now),
        (
            serde_json::json!({"gradual": {"months": 6}}),
            Transition::Gradual,
        ),
        (
            serde_json::json!("contributions"),
            Transition::Contributions,
        ),
    ] {
        let old = Plan {
            target: target(&[("msci_world_2x", 0.6), ("bund_10y_tr", 0.4)]),
            transition,
            months: 6,
            monthly_savings: 500.0,
            ..Plan::default()
        };
        let new = from_json(serde_json::json!({"monthly_savings": 500,
            "phases": [{"name": "grow", "holding": {"mix": mix}, "shift": shift}]}));
        let plans = vec![("old".to_string(), old), ("new".to_string(), new)];
        let rows = run_plans(&fut, &book, &uni, &plans, &RunOptions::default(), 0..4).unwrap();
        assert_eq!(
            format!("{:?}", outcome(&rows, "old")),
            format!("{:?}", outcome(&rows, "new")),
            "{transition:?}"
        );
    }
}

#[test]
fn old_income_goal_equals_two_phases() {
    let (book, uni) = setup();
    let fut = make_futures(&book, &uni, Scenario::Neutral);
    let old = from_json(
        serde_json::json!({"target": {"msci_world_1x": 1.0}, "transition": "now",
        "monthly_savings": 800,
        "income": {"target": {"bund_10y_tr": 0.5, "msci_world_1x": 0.5}, "capital": 55000,
                   "monthly_net": 1500, "inflation": 0.2}}),
    );
    let new = from_json(
        serde_json::json!({"monthly_savings": 800, "inflation": 0.2, "phases": [
        {"name": "grow", "holding": {"mix": {"msci_world_1x": 1.0}}, "shift": "now"},
        {"name": "live", "start": {"capital": 55000},
         "holding": {"mix": {"bund_10y_tr": 0.5, "msci_world_1x": 0.5}}, "shift": "now", "withdraw": 1500}]}),
    );
    let plans = vec![("old".to_string(), old), ("new".to_string(), new)];
    let rows = run_plans(&fut, &book, &uni, &plans, &RunOptions::default(), 0..4).unwrap();
    let o = outcome(&rows, "old");
    assert!(
        o.iter().any(|r| !r.3.unwrap().0.is_nan()),
        "the income starts on some path"
    );
    // NaN (never) compares by its text
    assert_eq!(format!("{o:?}"), format!("{:?}", outcome(&rows, "new")));
    let live: Vec<f64> = rows
        .iter()
        .filter(|r| r.plan == "new")
        .map(|r| r.phases[1].years_to_start)
        .collect();
    let switch: Vec<f64> = o.iter().map(|r| r.3.unwrap().0).collect();
    assert_eq!(format!("{live:?}"), format!("{switch:?}"));
}

#[test]
fn phases_start_in_order_on_dates_and_capital() {
    let (book, uni) = setup();
    let fut = make_futures(&book, &uni, Scenario::Neutral);
    let plan = from_json(serde_json::json!({"phases": [
        {"name": "a", "holding": {"mix": {"msci_world_1x": 1.0}}, "shift": "now"},
        {"name": "b", "start": {"date": "2025-09"}, "holding": {"mix": {"bund_10y_tr": 1.0}}, "shift": "now"},
        {"name": "c", "start": {"capital": 1.0}, "holding": {"mix": {"gold_eur": 1.0}}, "shift": "now"}]}));
    let rows = run_plans(
        &fut,
        &book,
        &uni,
        &[("p".into(), plan)],
        &RunOptions::default(),
        0..4,
    )
    .unwrap();
    let sept = (Date::new(2025, 9, 1).unwrap().days() - fut.dates[0].days()) as f64 / 365.25;
    for r in &rows {
        assert!(r.phases[0].years_to_start == 0.0);
        assert!(
            (r.phases[1].years_to_start - sept).abs() < 5.0 / 365.25,
            "{}",
            r.phases[1].years_to_start
        );
        assert!(r.phases[2].years_to_start > r.phases[1].years_to_start);
    }
}

#[test]
fn a_tree_phase_holds_what_the_tree_says() {
    let (book, uni) = setup();
    let fut = make_futures(&book, &uni, Scenario::Neutral);
    let mix = from_json(serde_json::json!({"phases": [
        {"name": "m", "holding": {"mix": {"msci_world_1x": 0.7, "gold_eur": 0.3}}, "shift": "now"}]}));
    let tree = from_json(
        serde_json::json!({"phases": [{"name": "t", "holding": {"rule": {"tree":
        {"root": {"kind": "weights", "mix": [["msci_world_1x", 0.7], ["gold_eur", 0.3]]}, "rebalance": {}}}}}]}),
    );
    let timing = from_json(
        serde_json::json!({"phases": [{"name": "s", "holding": {"rule": {"tree":
        {"root": {"kind": "if",
                  "cond": {"kind": "compare", "left": {"kind": "price", "asset": "msci_world_1x"}, "op": "gt",
                           "right": {"kind": "signal", "signal": "sma", "asset": "msci_world_1x", "period": 50}},
                  "then": {"kind": "weights", "mix": [["msci_world_1x", 1.0]]},
                  "otherwise": {"kind": "weights", "mix": [["bund_10y_tr", 1.0]]}},
         "rebalance": {}}}}}]}),
    );
    let plans = vec![
        ("mix".to_string(), mix),
        ("tree".to_string(), tree),
        ("timing".to_string(), timing),
    ];
    let rows = run_plans(&fut, &book, &uni, &plans, &RunOptions::default(), 0..4).unwrap();
    let liq = |p: &str| {
        rows.iter()
            .filter(|r| r.plan == p)
            .map(|r| r.liquidation_value)
            .collect::<Vec<_>>()
    };
    for (a, b) in liq("mix").iter().zip(liq("tree")) {
        assert!((a - b).abs() <= 1e-9 * a, "{a} vs {b}");
    }
    let switches = rows
        .iter()
        .filter(|r| r.plan == "timing")
        .map(|r| r.n_rebalances)
        .max()
        .unwrap();
    assert!(
        switches > 2,
        "the timing tree trades on its signal: {switches}"
    );
}

#[test]
fn phases_exclude_the_old_target_fields() {
    let (book, uni) = setup();
    let fut = make_futures(&book, &uni, Scenario::Neutral);
    let both = from_json(serde_json::json!({"target": {"gold_eur": 1.0},
        "phases": [{"name": "a", "holding": {"mix": {"gold_eur": 1.0}}, "shift": "now"}]}));
    let err = run_plan(&fut, &fut.paths[0], &both, &book, &uni, 1.0).unwrap_err();
    assert!(err.contains("target"), "{err}");
    let late = from_json(serde_json::json!({"phases": [
        {"name": "a", "start": {"capital": 5.0}, "holding": {"mix": {"gold_eur": 1.0}}, "shift": "now"}]}));
    assert!(run_plan(&fut, &fut.paths[0], &late, &book, &uni, 1.0)
        .unwrap_err()
        .contains("first phase"));
}

/// Flows at the month starts of `fut` (the first one has none).
fn monthly_flows(fut: &Futures, res: &quantifynance_core::engine::SimResult) -> Vec<(Date, f64)> {
    fut.month_starts
        .iter()
        .skip(1)
        .map(|&t| (fut.dates[t], res.flows[t]))
        .collect()
}

#[test]
fn salary_saves_until_it_ends_then_the_depot_pays_the_spending_less_the_pension() {
    let (book, uni) = setup();
    let fut = make_futures(&book, &uni, Scenario::Neutral);
    let pension = serde_json::json!({"points": 20, "start": "2026-06", "growth": 0.0});
    let plan = from_json(serde_json::json!({"inflation": 0.0, "profile": {
        "born": "1966-05", "salary": {"net_monthly": 3000, "spending_monthly": 2000, "until": "2025-12"},
        "pension": pension},
        "phases": [{"name": "all", "holding": {"mix": {"msci_world_1x": 1.0}}}]}));
    let net = quantifynance_core::pension::net_monthly(
        &serde_json::from_value(pension).unwrap(),
        fut.dates[0],
    )
    .unwrap();
    assert!(net > 500.0 && net < 20.0 * 42.52);
    let res = run_plan(&fut, &fut.paths[0], &plan, &book, &uni, 1.0).unwrap();
    for (d, f) in monthly_flows(&fut, &res) {
        let want = if d < Date::new(2026, 1, 1).unwrap() {
            1000.0
        } else if d < Date::new(2026, 6, 1).unwrap() {
            -2000.0
        } else {
            -(2000.0 - net)
        };
        assert!((f - want).abs() < 1e-6, "{d:?}: {f} != {want}");
    }
}

#[test]
fn home_sale_adds_its_proceeds_once_and_an_unsold_home_counts_as_wealth() {
    let (book, uni) = setup();
    let fut = make_futures(&book, &uni, Scenario::Neutral);
    let phases = serde_json::json!([{"name": "all", "holding": {"mix": {"msci_world_1x": 1.0}}}]);
    let sold = from_json(serde_json::json!({"profile": {"born": "1970-01",
        "home": {"value": 300000, "sale": "2026-03", "sale_cost": 0.05}}, "phases": phases}));
    let res = run_plan(&fut, &fut.paths[0], &sold, &book, &uni, 1.0).unwrap();
    let inflows: Vec<(Date, f64)> = monthly_flows(&fut, &res)
        .into_iter()
        .filter(|(_, f)| *f != 0.0)
        .collect();
    assert_eq!(inflows, vec![(Date::new(2026, 3, 2).unwrap(), 285000.0)]);
    let kept = from_json(serde_json::json!({"profile": {"born": "1970-01",
        "home": {"value": 300000, "growth": 0.03}}, "phases": phases}));
    let plans = vec![("sold".to_string(), sold), ("kept".to_string(), kept)];
    let rows = run_plans(&fut, &book, &uni, &plans, &RunOptions::default(), 0..1).unwrap();
    let years = (fut.dates.last().unwrap().days() - fut.dates[0].days()) as f64 / 365.25;
    assert_eq!(rows[0].home_value, 0.0);
    assert!((rows[1].home_value - 300000.0 * 1.03f64.powf(years)).abs() < 1e-6);
}

#[test]
fn an_event_phase_starts_at_the_profile_event() {
    let (book, uni) = setup();
    let fut = make_futures(&book, &uni, Scenario::Neutral);
    let plan = from_json(serde_json::json!({"profile": {"born": "1966-05",
        "salary": {"net_monthly": 3000, "spending_monthly": 2000, "until": "2025-10"}},
        "phases": [{"name": "work", "holding": {"mix": {"msci_world_1x": 1.0}}},
                   {"name": "free", "start": {"event": "salary_end"}, "holding": {"mix": {"bund_10y_tr": 1.0}}}]}));
    let rows = run_plans(
        &fut,
        &book,
        &uni,
        &[("p".into(), plan)],
        &RunOptions::default(),
        0..2,
    )
    .unwrap();
    let nov = (Date::new(2025, 11, 3).unwrap().days() - fut.dates[0].days()) as f64 / 365.25;
    assert!(
        rows.iter()
            .all(|r| (r.phases[1].years_to_start - nov).abs() < 1e-9),
        "{:?}",
        rows[0].phases
    );
    let unknown = from_json(serde_json::json!({"profile": {"born": "1966-05"},
        "phases": [{"name": "a", "holding": "current"}, {"name": "b", "start": {"event": "lottery"}, "holding": "current"}]}));
    assert!(run_plan(&fut, &fut.paths[0], &unknown, &book, &uni, 1.0)
        .unwrap_err()
        .contains("lottery"));
}

#[test]
fn parametric_scenario_hits_its_volatility_and_return() {
    let (_, uni) = setup();
    let r = &uni.returns;
    let n = r.dates.len();
    let bpy = n as f64 / ((r.dates[n - 1].days() - r.dates[0].days()) as f64 / 365.25);
    let scenario: Scenario = serde_json::from_value(serde_json::json!({
        "mu": {"msci_world_1x": 0.03}, "sigma": {"msci_world_1x": 0.10}}))
    .unwrap();
    let out = scenario_returns(&uni, &scenario, &yields(), &BTreeMap::new(), None).unwrap();
    let v = &out.data["msci_world_1x"];
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    let sd =
        (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / v.len() as f64).sqrt() * bpy.sqrt();
    let mean_log = v.iter().map(|x| x.ln_1p()).sum::<f64>() / v.len() as f64 * bpy;
    assert!((sd - 0.10).abs() < 1e-9, "volatility {sd}");
    assert!((mean_log - 0.03).abs() < 1e-10, "log return {mean_log}");
    assert_eq!(
        out.data["gold_eur"], r.data["gold_eur"],
        "a source without targets is left alone"
    );
}

#[test]
fn a_crisis_spliced_at_a_bar_replaces_the_bars_from_there() {
    let window: Vec<usize> = (100..110).collect();
    assert_eq!(
        splice_window(&window, 3, 50..54),
        vec![100, 101, 102, 50, 51, 52, 53, 103, 104, 105]
    );
    assert_eq!(
        splice_window(&window, 8, 50..54),
        vec![100, 101, 102, 103, 104, 105, 106, 107, 50, 51]
    );
    assert_eq!(splice_window(&window, 20, 50..54), window);
}

#[test]
fn a_phase_without_its_own_flows_keeps_the_one_before() {
    let (book, uni) = setup();
    let fut = make_futures(&book, &uni, Scenario::Neutral);
    let plan = from_json(
        serde_json::json!({"monthly_savings": 500, "inflation": 0.0, "phases": [
        {"name": "grow", "holding": {"mix": {"msci_world_1x": 1.0}}},
        {"name": "live", "start": {"date": "2025-06"}, "holding": {"mix": {"msci_world_1x": 1.0}}, "withdraw": 1000},
        {"name": "calm", "start": {"date": "2026-01"}, "holding": {"mix": {"bund_10y_tr": 1.0}}}]}),
    );
    let res = run_plan(&fut, &fut.paths[0], &plan, &book, &uni, 1.0).unwrap();
    for (d, f) in monthly_flows(&fut, &res) {
        let want = if d < Date::new(2025, 7, 1).unwrap() {
            500.0
        } else {
            -1000.0
        };
        // the month a phase starts is still the one before's
        if d.year == 2025 && d.month == 6 {
            continue;
        }
        assert!((f - want).abs() < 1e-6, "{d:?}: {f} != {want}");
    }
}

#[test]
fn a_first_phase_saving_with_a_salary_says_what_to_do() {
    let (book, uni) = setup();
    let fut = make_futures(&book, &uni, Scenario::Neutral);
    let plan = from_json(serde_json::json!({"profile": {"born": "1980-01",
        "salary": {"net_monthly": 3000, "spending_monthly": 2000, "until": "2026-12"}},
        "phases": [{"name": "work", "holding": {"mix": {"msci_world_1x": 1.0}}, "savings": 800}]}));
    let err = run_plan(&fut, &fut.paths[0], &plan, &book, &uni, 1.0).unwrap_err();
    assert!(
        err.contains("first phase") && err.contains("salary"),
        "{err}"
    );
}

#[test]
fn a_tree_phase_shifts_gradually_when_asked() {
    let (book, uni) = setup();
    let fut = make_futures(&book, &uni, Scenario::Neutral);
    let tree = |shift: serde_json::Value| {
        from_json(
            serde_json::json!({"phases": [{"name": "t", "shift": shift, "holding": {"rule": {"tree":
            {"root": {"kind": "weights", "mix": [["msci_world_1x", 0.7], ["gold_eur", 0.3]]}, "rebalance": {}}}}}]}),
        )
    };
    let plans = vec![
        ("now".to_string(), tree(serde_json::json!("now"))),
        (
            "gradual".to_string(),
            tree(serde_json::json!({"gradual": {"months": 12}})),
        ),
    ];
    let rows = run_plans(&fut, &book, &uni, &plans, &RunOptions::default(), 0..4).unwrap();
    assert_ne!(
        format!("{:?}", outcome(&rows, "now")),
        format!("{:?}", outcome(&rows, "gradual"))
    );
}
