//! The search over a plan's open numbers and the goals it maximises.

use quantifynance_core::plan::{IncomeRow, PlanRow};
use quantifynance_search::plan_search::{goal_value, Goal, Open, PlanSearch};

fn open(lo: f64, hi: f64, integer: bool) -> Open {
    Open {
        path: "/x".into(),
        lo,
        hi,
        integer,
        month: false,
    }
}

fn run(search: &mut PlanSearch, f: impl Fn(&[f64]) -> f64) {
    while !search.done() {
        let batch = search.ask();
        assert!(!batch.is_empty());
        let values: Vec<f64> = batch.iter().map(|x| f(x)).collect();
        search.tell(&values).unwrap();
    }
}

#[test]
fn finds_the_optimum_of_a_known_bowl() {
    let mut s = PlanSearch::new(
        vec![
            open(0.0, 1.0, false),
            open(-5.0, 5.0, false),
            open(0.0, 10.0, true),
        ],
        160,
        3,
    )
    .unwrap();
    run(&mut s, |x| {
        -((x[0] - 0.3).powi(2) + (x[1] - 2.0).powi(2) / 25.0 + (x[2] - 7.0).powi(2) / 100.0)
    });
    let (best, _) = s.best().unwrap();
    assert!((best[0] - 0.3).abs() < 0.15, "{best:?}");
    assert!((best[1] - 2.0).abs() < 1.5, "{best:?}");
    assert_eq!(best[2].fract(), 0.0, "integers stay integers");
    assert!((best[2] - 7.0).abs() <= 2.0, "{best:?}");
}

#[test]
fn nan_candidates_lose() {
    let mut s = PlanSearch::new(vec![open(0.0, 1.0, false)], 60, 1).unwrap();
    run(&mut s, |x| if x[0] > 0.5 { f64::NAN } else { x[0] });
    let (best, v) = s.best().unwrap();
    assert!(best[0] <= 0.5 && v == best[0]);
}

#[test]
fn same_seed_same_candidates() {
    let go = |seed| {
        let mut s =
            PlanSearch::new(vec![open(0.0, 1.0, false), open(1.0, 9.0, true)], 40, seed).unwrap();
        let mut all = Vec::new();
        while !s.done() {
            let b = s.ask();
            let v: Vec<f64> = b.iter().map(|x| x[0] - x[1] / 10.0).collect();
            all.extend(b);
            s.tell(&v).unwrap();
        }
        all
    };
    assert_eq!(go(5), go(5));
    assert_ne!(go(5), go(6));
}

#[test]
fn tell_needs_one_value_per_candidate_and_bounds_must_be_ordered() {
    assert!(PlanSearch::new(vec![open(2.0, 1.0, false)], 10, 1).is_err());
    assert!(PlanSearch::new(Vec::new(), 10, 1).is_err());
    let mut s = PlanSearch::new(vec![open(0.0, 1.0, false)], 10, 1).unwrap();
    let b = s.ask();
    assert!(s.tell(&vec![0.0; b.len() + 1]).is_err());
}

fn row(years_to: f64, switch: f64, shortfall_at: f64, liq: f64) -> PlanRow {
    PlanRow {
        plan: "p".into(),
        liquidation_value: liq,
        years_to: vec![years_to],
        income: Some(IncomeRow {
            years_to_switch: switch,
            shortfall: if shortfall_at.is_nan() { 0.0 } else { 1.0 },
            years_to_shortfall: shortfall_at,
            ..IncomeRow::default()
        }),
        ..PlanRow::default()
    }
}

#[test]
fn goal_value_amount_is_minus_the_confidence_quantile_of_years_to() {
    let nan = f64::NAN;
    // years to the amount on ten paths: 1..9 and never
    let rows: Vec<PlanRow> = (1..=9)
        .map(|y| row(y as f64, nan, nan, 0.0))
        .chain([row(nan, nan, nan, 0.0)])
        .collect();
    let amount = |c| {
        goal_value(
            &Goal::Amount {
                value: 1e6,
                confidence: c,
            },
            &rows,
            None,
            0.0,
            10.0,
        )
        .unwrap()
    };
    assert_eq!(amount(0.5), -5.0);
    assert_eq!(amount(0.9), -9.0);
    assert!(amount(0.95).is_nan(), "one path in ten never gets there");
}

#[test]
fn goal_value_income_counts_only_paths_that_last_to_the_age() {
    let nan = f64::NAN;
    // age 60 at the start, to 90: 30 years; switches at 2, 4, 6, 8; the one at 4 runs out at 20
    let rows = vec![
        row(nan, 2.0, nan, 0.0),
        row(nan, 4.0, 20.0, 0.0),
        row(nan, 6.0, nan, 0.0),
        row(nan, 8.0, nan, 0.0),
    ];
    let goal = |c| Goal::MonthlyIncome {
        net: 2000.0,
        confidence: c,
        to_age: 90.0,
    };
    assert_eq!(
        goal_value(&goal(0.5), &rows, None, 60.0, 30.0).unwrap(),
        -6.0
    );
    assert!(goal_value(&goal(0.9), &rows, None, 60.0, 30.0)
        .unwrap()
        .is_nan());
    assert!(
        goal_value(&goal(0.5), &rows, None, 60.0, 20.0).is_err(),
        "the horizon must reach the age"
    );
}

#[test]
fn goal_value_wealth_and_withdrawal() {
    let nan = f64::NAN;
    let rows: Vec<PlanRow> = (1..=5)
        .map(|k| row(nan, 1.0, nan, k as f64 * 100.0))
        .collect();
    assert_eq!(
        goal_value(
            &Goal::Wealth {
                years: 10.0,
                quantile: 0.5
            },
            &rows,
            None,
            0.0,
            10.0
        )
        .unwrap(),
        300.0
    );
    let w = Goal::Withdrawal {
        confidence: 0.9,
        to_age: 90.0,
    };
    assert_eq!(
        goal_value(&w, &rows, Some(1800.0), 60.0, 30.0).unwrap(),
        1800.0
    );
    let mut short = rows.clone();
    short[0].income.as_mut().unwrap().years_to_shortfall = 5.0;
    assert!(
        goal_value(&w, &short, Some(1800.0), 60.0, 30.0)
            .unwrap()
            .is_nan(),
        "4 of 5 last: below 90 %"
    );
}

#[test]
fn infeasible_candidates_teach_the_study() {
    // only x < 0.1 reaches the goal
    let mut s = PlanSearch::new(vec![open(0.0, 1.0, false)], 40, 2).unwrap();
    let mut asked = Vec::new();
    while !s.done() {
        let b = s.ask();
        let v: Vec<f64> = b
            .iter()
            .map(|x| if x[0] < 0.1 { -x[0] } else { f64::NAN })
            .collect();
        asked.extend(b.into_iter().map(|x| x[0]));
        s.tell(&v).unwrap();
    }
    let late = &asked[16..];
    let failed = late.iter().filter(|x| **x >= 0.1).count() as f64 / late.len() as f64;
    // 0.875 when failures are ignored instead of losing
    assert!(failed < 0.75, "{failed} of the later candidates still fail");
    assert!(s.best().unwrap().0[0] < 0.1);
}

#[test]
fn a_whole_number_range_without_a_whole_number_is_rejected() {
    assert!(PlanSearch::new(vec![open(0.2, 0.8, true)], 10, 1).is_err());
    let month = Open {
        month: true,
        ..open(12.2, 12.8, false)
    };
    assert!(PlanSearch::new(vec![month], 10, 1).is_err());
}
