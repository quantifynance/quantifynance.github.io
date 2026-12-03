//! Static target weights that maximise the after-tax certainty equivalent
//! over several scenarios.

use std::collections::BTreeMap;

use quantifynance_core::holdings::Book;
use quantifynance_core::plan::{
    certainty_equivalent, quantile, run_plans, Futures, Plan, RunOptions, Universe,
};

use crate::normalise;
use crate::tpe::Study;

/// One trial or benchmark: its weights, per scenario the certainty
/// equivalent and the median of the after-tax wealth, and the objective
/// (mean over scenarios of ln(CE / start value)).
#[derive(Clone, Debug, PartialEq)]
pub struct MixRow {
    pub plan: String,
    pub weights: Option<BTreeMap<String, f64>>,
    pub ce: Vec<f64>,
    pub p50: Vec<f64>,
    pub objective: f64,
}

pub struct MixSearch<'a> {
    /// Columns of the universe the mix may hold.
    pub assets: &'a [String],
    /// (name, futures): every trial sees the same futures. Build each with
    /// its own seed (seed + k).
    pub scenarios: &'a [(String, Futures)],
    pub gamma: f64,
    pub n_trials: usize,
    pub caps: &'a [(String, f64)],
    /// The plan the trials' targets are put into (default "now").
    pub plan: &'a Plan,
    pub benchmarks: &'a [(String, Plan)],
    pub opts: &'a RunOptions,
    pub seed: u64,
}

/// The best trial's weights and every row, best objective first.
pub fn optimize_mix(
    book: &Book,
    uni: &Universe,
    s: &MixSearch,
) -> Result<(BTreeMap<String, f64>, Vec<MixRow>), String> {
    let first = s.scenarios.first().ok_or("optimize_mix needs a scenario")?;
    let start = first.1.start_value;
    let evaluate = |name: &str, plan: &Plan| -> Result<MixRow, String> {
        let (mut ce, mut p50) = (Vec::new(), Vec::new());
        let named = [(name.to_string(), plan.clone())];
        for (_, fut) in s.scenarios {
            let rows = run_plans(fut, book, uni, &named, s.opts, 0..fut.paths.len())?;
            let wealth: Vec<f64> = rows.iter().map(|r| r.liquidation_value).collect();
            ce.push(certainty_equivalent(&wealth, s.gamma));
            p50.push(quantile(&wealth, 0.5));
        }
        let objective = ce.iter().map(|c| (c / start).ln()).sum::<f64>() / ce.len() as f64;
        Ok(MixRow {
            plan: name.to_string(),
            weights: plan.target.clone(),
            ce,
            p50,
            objective,
        })
    };

    let mut rows = Vec::new();
    let mut failed: Option<String> = None;
    let mut study = Study::new(s.seed);
    study.optimize(s.n_trials, |trial| {
        if failed.is_some() {
            return f64::NAN;
        }
        let raw: Vec<(String, f64)> = s
            .assets
            .iter()
            .map(|a| (a.clone(), trial.suggest_float(&format!("w_{a}"), 0.0, 1.0)))
            .collect();
        let target = normalise(&raw, s.caps, 1.0).into_iter().collect();
        let plan = Plan {
            target: Some(target),
            ..s.plan.clone()
        };
        match evaluate(&format!("trial {}", rows.len()), &plan) {
            Ok(row) => {
                let v = row.objective;
                rows.push(row);
                v
            }
            Err(e) => {
                failed = Some(e);
                f64::NAN
            }
        }
    });
    if let Some(e) = failed {
        return Err(e);
    }
    for (name, plan) in s.benchmarks {
        rows.push(evaluate(name, plan)?);
    }
    // NaN objectives (a scenario with no paths) sort last.
    rows.sort_by(|a, b| b.objective.total_cmp(&a.objective));
    rows.sort_by_key(|r| r.objective.is_nan());
    let best = rows
        .iter()
        .find(|r| r.plan.starts_with("trial"))
        .and_then(|r| r.weights.clone())
        .ok_or("optimize_mix needs at least one trial")?;
    Ok((best, rows))
}
