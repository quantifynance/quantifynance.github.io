//! Stages of a run (`SimConfig::stages`): phases that start on a date or once
//! a capital is reached, in order, each with its own holdings and flows.

use quantifynance_core::date::Date;
use quantifynance_core::engine::{
    simulate, Market, NewMoney, PerAsset, SimConfig, SimResult, Stage,
};

/// Two assets at a constant price on weekdays from 2024-01-01; no costs, so
/// the holdings after a rebalance are exactly the targets.
fn market(n: usize) -> Market {
    let dates: Vec<Date> = (0..)
        .map(|k| Date::new(2024, 1, 1).unwrap().add_days(k))
        .filter(|d| d.weekday() < 5)
        .take(n)
        .collect();
    Market {
        dates,
        asset_keys: vec!["a".into(), "b".into()],
        prices: vec![100.0; 2 * n],
        cash_rate: None,
        signal_prices: None,
        start: 0,
        end: None,
    }
}

fn first_bar_of(m: &Market, year: i32, month: u8) -> usize {
    m.dates
        .iter()
        .position(|d| d.year == year && d.month == month)
        .unwrap()
}

fn stage(m: &Market, from: usize, required: f64, w: [f64; 2]) -> Stage {
    let t_n = m.dates.len();
    Stage {
        required: (0..t_n).map(|t| (t >= from).then_some(required)).collect(),
        weights: w.iter().copied().cycle().take(2 * t_n).collect(),
        flows: vec![0.0; t_n],
        months: 0,
        threshold: 0.0,
        sells: true,
        new_money: NewMoney::Target,
    }
}

fn config(stages: Vec<Stage>) -> SimConfig {
    SimConfig {
        cost_bps: PerAsset::One(0.0),
        initial_capital: 10_000.0,
        stages,
        ..SimConfig::default()
    }
}

/// Share of `b` held after the trades of each bar, bar by bar.
fn weight_b(m: &Market, res: &SimResult) -> Vec<f64> {
    let mut shares = [0.0, 0.0];
    let mut out = Vec::new();
    for t in 0..m.dates.len() {
        for tr in res.trades.iter().filter(|tr| tr.bar == t) {
            shares[tr.asset] += tr.shares;
        }
        let total = shares[0] + shares[1];
        out.push(if total > 0.0 {
            shares[1] / total
        } else {
            f64::NAN
        });
    }
    out
}

#[test]
fn a_dated_stage_switches_the_holdings_on_the_bar_after_its_month_starts() {
    let m = market(200);
    let march = first_bar_of(&m, 2024, 3);
    let res = simulate(
        &m,
        &[1.0, 0.0].repeat(200),
        &config(vec![stage(&m, march, f64::MIN, [0.0, 1.0])]),
        None,
    )
    .unwrap();
    let w = weight_b(&m, &res);
    assert_eq!(w[march], 0.0);
    assert!((w[march + 1] - 1.0).abs() < 1e-12);
    assert_eq!(res.stages[0].date, Some(m.dates[march]));
}

#[test]
fn gradual_shift_reaches_the_target_after_its_months() {
    let m = market(200);
    let march = first_bar_of(&m, 2024, 3);
    let mut s = stage(&m, march, f64::MIN, [0.0, 1.0]);
    s.months = 3;
    s.threshold = 1e-9;
    let res = simulate(&m, &[1.0, 0.0].repeat(200), &config(vec![s]), None).unwrap();
    let w = weight_b(&m, &res);
    let (apr, may, jun) = (
        first_bar_of(&m, 2024, 4),
        first_bar_of(&m, 2024, 5),
        first_bar_of(&m, 2024, 6),
    );
    assert!(
        (w[march + 1] - 1.0 / 3.0).abs() < 1e-9,
        "first month: {}",
        w[march + 1]
    );
    assert!(
        (w[apr + 1] - 2.0 / 3.0).abs() < 1e-9,
        "second month: {}",
        w[apr + 1]
    );
    assert!(
        (w[may + 1] - 1.0).abs() < 1e-9,
        "third month: {}",
        w[may + 1]
    );
    assert!((w[jun + 5] - 1.0).abs() < 1e-9);
}

#[test]
fn a_later_stage_starts_only_after_the_earlier_one_and_at_most_once() {
    let m = market(200);
    let (march, june) = (first_bar_of(&m, 2024, 3), first_bar_of(&m, 2024, 6));
    // The second stage's capital is met from the first bar; it still waits for the first.
    let stages = vec![
        stage(&m, june, f64::MIN, [0.0, 1.0]),
        stage(&m, 0, 1.0, [0.5, 0.5]),
    ];
    let res = simulate(&m, &[1.0, 0.0].repeat(200), &config(stages), None).unwrap();
    assert_eq!(res.stages[0].date, Some(m.dates[june]));
    let second = res.stages[1].date.unwrap();
    assert!(second > m.dates[june], "{second:?} not after June");
    let w = weight_b(&m, &res);
    assert!((w[march + 1]).abs() < 1e-12);
    assert!((w[199] - 0.5).abs() < 1e-9);
}

#[test]
fn a_stage_without_sales_only_buys_with_its_new_money() {
    let m = market(200);
    let march = first_bar_of(&m, 2024, 3);
    let mut s = stage(&m, march, f64::MIN, [0.0, 1.0]);
    s.sells = false;
    s.new_money = NewMoney::Underweight;
    for (t, d) in m.dates.iter().enumerate() {
        if t > march && m.dates[t - 1].month != d.month {
            s.flows[t] = 500.0;
        }
    }
    let res = simulate(&m, &[1.0, 0.0].repeat(200), &config(vec![s]), None).unwrap();
    assert!(
        res.trades
            .iter()
            .all(|tr| tr.bar <= march || tr.shares > 0.0),
        "no sale after the start"
    );
    assert!(
        res.trades.iter().any(|tr| tr.bar > march && tr.asset == 1),
        "new money buys b"
    );
    assert!(res.flows.iter().sum::<f64>() > 0.0);
}

#[test]
fn a_stage_that_withdraws_pays_out_and_never_reached_stages_report_no_date() {
    let m = market(200);
    let march = first_bar_of(&m, 2024, 3);
    let mut s = stage(&m, march, f64::MIN, [0.5, 0.5]);
    s.flows = vec![0.0; 200];
    let apr = first_bar_of(&m, 2024, 4);
    s.flows[apr] = -1000.0;
    let never = stage(&m, 0, 1e12, [1.0, 0.0]);
    let res = simulate(&m, &[1.0, 0.0].repeat(200), &config(vec![s, never]), None).unwrap();
    assert_eq!(res.flows[apr], -1000.0);
    assert!((res.liquidation_value - 9000.0).abs() < 1e-6);
    assert_eq!(res.stages[1].date, None);
    assert!(res.stages[1].value.is_nan());
}
