//! Searching a plan's open numbers for a goal: the TPE study (`tpe`) asks
//! batches of candidates in the numbers' ranges, the caller runs the plan on
//! each (all on the same futures) and tells the goal values back. A
//! candidate whose goal is not reached (NaN) counts as failed.

use serde::Deserialize;

use quantifynance_core::plan::{quantile, PlanRow};

use crate::tpe::Study;

/// What to maximise. Confidence: the share of paths that must make it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Goal {
    /// The earliest the income starts on `confidence` of the paths and lasts
    /// to `to_age`: minus those years.
    MonthlyIncome {
        net: f64,
        confidence: f64,
        to_age: f64,
    },
    /// The earliest the value first reaches `value` (the run's first hit
    /// level, before tax) on `confidence` of the paths: minus those years.
    Amount { value: f64, confidence: f64 },
    /// The after-tax wealth (with the home) at the horizon at `quantile`.
    Wealth { years: f64, quantile: f64 },
    /// The plan's withdrawal, if it lasts to `to_age` on `confidence` of the
    /// paths.
    Withdrawal { confidence: f64, to_age: f64 },
}

/// A number of the plan left open: a JSON pointer into the plan and its
/// range; `month`: the value is months after the start, written "YYYY-MM".
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Open {
    pub path: String,
    pub lo: f64,
    pub hi: f64,
    #[serde(default)]
    pub integer: bool,
    #[serde(default)]
    pub month: bool,
}

/// The smallest t such that `confidence` of `times` are <= t (NaN counts as
/// never); NaN if that is never.
fn time_at(times: &[f64], confidence: f64) -> f64 {
    let mut t: Vec<f64> = times
        .iter()
        .map(|x| if x.is_nan() { f64::INFINITY } else { *x })
        .collect();
    t.sort_by(f64::total_cmp);
    let k = ((confidence * t.len() as f64).ceil() as usize).clamp(1, t.len());
    let v = t[k - 1];
    if v.is_finite() {
        v
    } else {
        f64::NAN
    }
}

/// The goal's value on one plan's rows (maximised; NaN: not reached).
/// `withdraw`: the plan's withdrawal (for `Withdrawal`); `age`: at the start.
pub fn goal_value(
    goal: &Goal,
    rows: &[PlanRow],
    withdraw: Option<f64>,
    age: f64,
    horizon: f64,
) -> Result<f64, String> {
    if rows.is_empty() {
        return Err("goal: no rows".into());
    }
    // The years from the income's start until it lasted to `to_age` on a path,
    // NaN when it did not.
    let lasting = |to_age: f64| -> Result<Vec<f64>, String> {
        let need = to_age - age;
        if horizon + 1e-9 < need {
            return Err(format!(
                "goal: the horizon ({horizon} years) ends before age {to_age}"
            ));
        }
        rows.iter()
            .map(|r| {
                let i = r
                    .income
                    .as_ref()
                    .ok_or("goal: the plan has no income (a phase that withdraws)")?;
                let lasted = i.years_to_shortfall.is_nan() || i.years_to_shortfall >= need;
                Ok(if lasted { i.years_to_switch } else { f64::NAN })
            })
            .collect()
    };
    Ok(match goal {
        Goal::MonthlyIncome {
            confidence, to_age, ..
        } => -time_at(&lasting(*to_age)?, *confidence),
        Goal::Amount { confidence, .. } => {
            let times: Vec<f64> = rows
                .iter()
                .map(|r| r.years_to.first().copied().unwrap_or(f64::NAN))
                .collect();
            -time_at(&times, *confidence)
        }
        Goal::Wealth { quantile: q, .. } => {
            let w: Vec<f64> = rows
                .iter()
                .map(|r| r.liquidation_value + r.home_value)
                .collect();
            quantile(&w, *q)
        }
        Goal::Withdrawal { confidence, to_age } => {
            let w = withdraw.ok_or("goal: the plan has no withdrawal")?;
            let ok = lasting(*to_age)?.iter().filter(|x| !x.is_nan()).count();
            if ok as f64 >= confidence * rows.len() as f64 - 1e-9 {
                w
            } else {
                f64::NAN
            }
        }
    })
}

/// The value a candidate whose goal is not reached is told as.
const NOT_REACHED: f64 = -f64::MAX;

/// Candidates per batch: enough to keep the workers busy, few enough that
/// the study learns between batches.
const BATCH: usize = 8;

pub struct PlanSearch {
    study: Study,
    open: Vec<Open>,
    budget: usize,
    pending: Vec<Vec<(String, f64)>>,
}

impl PlanSearch {
    pub fn new(open: Vec<Open>, budget: usize, seed: u64) -> Result<Self, String> {
        if open.is_empty() {
            return Err("plan search: no open numbers".into());
        }
        if let Some(o) = open
            .iter()
            .find(|o| o.lo.partial_cmp(&o.hi).is_none_or(|c| c.is_gt()))
        {
            return Err(format!(
                "plan search: {}: lo {} above hi {}",
                o.path, o.lo, o.hi
            ));
        }
        if let Some(o) = open
            .iter()
            .find(|o| (o.integer || o.month) && o.lo.ceil() > o.hi.floor())
        {
            return Err(format!(
                "plan search: {}: no whole number between {} and {}",
                o.path, o.lo, o.hi
            ));
        }
        Ok(PlanSearch {
            study: Study::new(seed),
            open,
            budget,
            pending: Vec::new(),
        })
    }

    pub fn open(&self) -> &[Open] {
        &self.open
    }

    /// The next batch of candidates (one value per open number); empty when
    /// the budget is spent or a batch is still out.
    pub fn ask(&mut self) -> Vec<Vec<f64>> {
        if !self.pending.is_empty() {
            return Vec::new();
        }
        let n = BATCH.min(self.budget.saturating_sub(self.study.n_trials()));
        for _ in 0..n {
            // An untold trial leaves the study as it was except its random
            // stream, so a batch draws from the same knowledge.
            let mut t = self.study.ask();
            for (k, o) in self.open.iter().enumerate() {
                let name = format!("p{k}");
                if o.integer || o.month {
                    t.suggest_int(&name, o.lo.ceil() as i64, o.hi.floor() as i64, 1);
                } else {
                    t.suggest_float(&name, o.lo, o.hi);
                }
            }
            self.pending.push(t.params().to_vec());
        }
        self.pending
            .iter()
            .map(|p| p.iter().map(|(_, v)| *v).collect())
            .collect()
    }

    /// The goal values of the last batch, in its order.
    pub fn tell(&mut self, values: &[f64]) -> Result<(), String> {
        if values.len() != self.pending.len() {
            return Err(format!(
                "plan search: {} values for {} candidates",
                values.len(),
                self.pending.len()
            ));
        }
        // The study ignores non-finite values; a goal not reached must lose
        // instead, so the study learns to avoid it.
        for (params, &v) in std::mem::take(&mut self.pending).into_iter().zip(values) {
            self.study
                .record(params, if v.is_finite() { v } else { NOT_REACHED });
        }
        Ok(())
    }

    pub fn done(&self) -> bool {
        self.pending.is_empty() && self.study.n_trials() >= self.budget
    }

    /// The best candidate so far and its value.
    pub fn best(&self) -> Option<(Vec<f64>, f64)> {
        self.study
            .best()
            .filter(|t| t.value > NOT_REACHED)
            .map(|t| (t.params.iter().map(|(_, v)| *v).collect(), t.value))
    }

    pub fn n_told(&self) -> usize {
        self.study.n_trials()
    }
}
