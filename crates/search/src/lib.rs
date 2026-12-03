//! Search over portfolio rules, judged only out of sample.
//!
//! For each fold (train_start, test_start, test_end) a TPE search fits the
//! family's parameters on [train_start, test_start) and the best parameters
//! are then run unchanged on [test_start, test_end], next to fixed benchmark
//! rules. Signals use the full history up to each bar (causal).
//!
//! Every trial is after German tax (a fresh copy of the given ledger) and the
//! objective uses the after-tax liquidation value. With `n_boot` > 0 the
//! objective is the median over that many block-resampled training histories
//! (fixed per fold, the same for all trials). The deflated Sharpe of the best
//! trial on the actual training history accounts for the number of trials.

pub mod bench;
pub mod coverage;
pub mod gp;
pub mod mix;
pub mod overfit;
pub mod plan_search;
pub mod robust;
pub mod tpe;

use serde::{Deserialize, Serialize};

use quantifynance_core::bootstrap::resampled_portfolio;
use quantifynance_core::date::Date;
use quantifynance_core::engine::{
    simulate, Every, Market, PerAsset, RebalanceRule, SimConfig, SimResult,
};
use quantifynance_core::metrics::{deflated_sharpe_of_equity, irr};
use quantifynance_core::rng::Rng;
use quantifynance_core::strategies::{Mix, RiskWeights, StaticMix, TrendFilter};
use quantifynance_core::tax::{Lot, TaxLedger};

use tpe::{Study, Trial};

/// A parametrised rule (static, trend or risk parity).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Family {
    /// Constant mix of `assets` with a drift band. Weights from independent
    /// uniforms normalised to 1 (or to the invested share with `cash`);
    /// `caps` bound single assets.
    Static {
        assets: Vec<String>,
        #[serde(default)]
        caps: Mix,
        #[serde(default)]
        cash: bool,
    },
    /// A static mix whose `risky` sleeves go to `fallback` (None: cash)
    /// below their SMA.
    Trend {
        assets: Vec<String>,
        risky: Vec<String>,
        fallback: Option<String>,
        #[serde(default)]
        caps: Mix,
    },
    RiskParity {
        assets: Vec<String>,
    },
}

/// The parameters of one rule; which are set depends on the family.
/// `describe` lists them in this order.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Params {
    pub band: Option<f64>,
    pub invested: Option<f64>,
    pub weights: Option<Mix>,
    pub period: Option<usize>,
    pub lookback: Option<usize>,
    pub threshold: Option<f64>,
}

fn need<T: Copy>(v: Option<T>, name: &str) -> Result<T, String> {
    v.ok_or_else(|| format!("missing parameter {name}"))
}

impl Family {
    pub fn name(&self) -> String {
        match self {
            Family::Static { assets, .. } => format!("static({})", assets.join(",")),
            Family::Trend {
                risky, fallback, ..
            } => format!(
                "trend({}->{})",
                risky.join(","),
                fallback.as_deref().unwrap_or("cash")
            ),
            Family::RiskParity { assets } => format!("risk_parity({})", assets.join(",")),
        }
    }

    pub fn suggest(&self, trial: &mut Trial) -> Params {
        match self {
            Family::Static { assets, caps, cash } => {
                let raw: Mix = assets
                    .iter()
                    .map(|a| (a.clone(), trial.suggest_float(&format!("w_{a}"), 0.0, 1.0)))
                    .collect();
                let band = trial.suggest_float("band", 0.02, 0.20);
                let invested = cash.then(|| trial.suggest_float("invested", 0.5, 1.0));
                Params {
                    band: Some(band),
                    invested,
                    weights: Some(normalise(&raw, caps, invested.unwrap_or(1.0))),
                    ..Params::default()
                }
            }
            Family::Trend { assets, caps, .. } => {
                let base = Family::Static {
                    assets: assets.clone(),
                    caps: caps.clone(),
                    cash: false,
                };
                Params {
                    period: Some(trial.suggest_int("period", 50, 300, 10) as usize),
                    ..base.suggest(trial)
                }
            }
            Family::RiskParity { .. } => Params {
                lookback: Some(trial.suggest_int("lookback", 63, 504, 21) as usize),
                threshold: Some(trial.suggest_float("threshold", 0.02, 0.15)),
                ..Params::default()
            },
        }
    }

    /// Target weights (T x N over the market's full history) and the
    /// rebalance rule.
    pub fn build(&self, m: &Market, p: &Params) -> Result<(Vec<f64>, RebalanceRule), String> {
        let weights = || p.weights.clone().ok_or("missing parameter weights");
        match self {
            Family::Static { .. } => Ok((
                StaticMix {
                    weights: weights()?,
                }
                .weights(m)?,
                RebalanceRule {
                    band: Some(need(p.band, "band")?),
                    ..RebalanceRule::default()
                },
            )),
            Family::Trend {
                risky, fallback, ..
            } => {
                let w = weights()?;
                let get = |a: &str| w.iter().find(|(k, _)| k == a).map(|(_, v)| *v);
                let risky_w: Mix = risky
                    .iter()
                    .filter(|a| get(a).unwrap_or(0.0) > 0.0)
                    .map(|a| (a.clone(), get(a).unwrap()))
                    .collect();
                let rest: Mix = w
                    .iter()
                    .filter(|(a, _)| !risky_w.iter().any(|(r, _)| r == a))
                    .cloned()
                    .collect();
                let mut out = StaticMix { weights: rest }.weights(m)?;
                if !risky_w.is_empty() {
                    let trend = TrendFilter {
                        weights: risky_w,
                        period: need(p.period, "period")?,
                        fallback: fallback.clone(),
                    }
                    .weights(m)?;
                    out.iter_mut().zip(trend).for_each(|(o, t)| *o += t);
                }
                Ok((
                    out,
                    RebalanceRule {
                        threshold: 0.02,
                        band: Some(need(p.band, "band")?),
                        every: None,
                    },
                ))
            }
            Family::RiskParity { assets } => Ok((
                RiskWeights {
                    universe: assets.clone(),
                    lookback: need(p.lookback, "lookback")?,
                    every: Every::Monthly,
                }
                .risk_parity(m)?,
                RebalanceRule {
                    threshold: need(p.threshold, "threshold")?,
                    ..RebalanceRule::default()
                },
            )),
        }
    }
}

/// Scale `raw` to `total` (equal weights if all are 0); a weight above its
/// cap is cut to the cap and the rest renormalised once. Capped assets come
/// first in the result.
pub fn normalise(raw: &[(String, f64)], caps: &[(String, f64)], total: f64) -> Mix {
    let s: f64 = raw.iter().map(|(_, v)| v).sum();
    let w: Mix = raw
        .iter()
        .map(|(a, v)| {
            let share = if s > 0.0 {
                v / s
            } else {
                1.0 / raw.len() as f64
            };
            (a.clone(), share * total)
        })
        .collect();
    let cap = |a: &str| caps.iter().find(|(k, _)| k == a).map(|(_, c)| *c);
    let over: Mix = w
        .iter()
        .filter_map(|(a, v)| cap(a).filter(|c| v > c).map(|c| (a.clone(), c)))
        .collect();
    if over.is_empty() {
        return w;
    }
    let free = total - over.iter().map(|(_, c)| c).sum::<f64>();
    let rest: Mix = w
        .into_iter()
        .filter(|(a, _)| !over.iter().any(|(o, _)| o == a))
        .collect();
    let rs: f64 = rest.iter().map(|(_, v)| v).sum();
    over.into_iter()
        .chain(
            rest.into_iter()
                .map(|(a, v)| (a, if rs > 0.0 { v / rs * free } else { 0.0 })),
        )
        .collect()
}

/// Costs and tax of every run.
#[derive(Clone, Debug)]
pub struct RunCosts<'a> {
    /// Copied fresh for every run.
    pub tax: &'a TaxLedger,
    pub cost_bps: PerAsset,
    pub order_fee: f64,
    pub flows: Flows,
}

/// Money in and out of a run: the start capital, then a monthly amount on
/// the first bar of each month (> 0 saved, < 0 withdrawn) that grows by
/// `growth` per full year since the start (raises, inflation); `dated`
/// amounts land on the first bar on or after their date (a depot's own
/// purchases, to compare against).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Flows {
    pub initial: f64,
    pub monthly: f64,
    pub growth: f64,
    pub dated: Vec<(Date, f64)>,
    /// From each date on, the monthly amount changes by this much (before
    /// growth): a pension that starts later, a raise, the end of saving.
    pub steps: Vec<(Date, f64)>,
    /// Holdings to start from (a depot), with their cost so the tax on their
    /// gains is paid when they are sold; `initial` is then the cash.
    pub lots: Vec<StartLot>,
}

/// An open lot worth `value` at the window start, bought on `bought` for
/// `cost` (with fees and Vorabpauschale already taxed).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartLot {
    pub asset: String,
    pub bought: Date,
    pub value: f64,
    pub cost: f64,
}

impl Default for Flows {
    fn default() -> Self {
        Flows {
            initial: 100_000.0,
            monthly: 0.0,
            growth: 0.0,
            dated: Vec::new(),
            steps: Vec::new(),
            lots: Vec::new(),
        }
    }
}

impl Flows {
    /// Start capital and contributions per bar of `m`'s full history. The
    /// engine starts an account with savings empty, so the start capital is
    /// then the first contribution.
    pub fn config(&self, m: &Market) -> (f64, Option<Vec<f64>>) {
        if self.monthly == 0.0 && self.dated.is_empty() && self.steps.is_empty() {
            return (self.initial, None);
        }
        let start = m.dates[m.start];
        let mut c = vec![0.0; m.dates.len()];
        let bars = &m.dates[m.start..m.window_end()];
        for (k, w) in bars.windows(2).enumerate() {
            if (w[0].year, w[0].month) != (w[1].year, w[1].month) {
                let years = ((w[1].days() - start.days()) as f64 / 365.25).floor();
                let base = self.monthly
                    + self
                        .steps
                        .iter()
                        .filter(|(d, _)| *d <= w[1])
                        .map(|x| x.1)
                        .sum::<f64>();
                c[m.start + k + 1] = base * (1.0 + self.growth).powf(years);
            }
        }
        for (d, x) in &self.dated {
            let k = bars.partition_point(|b| b < d);
            if k < bars.len() {
                c[m.start + k] += x;
            }
        }
        if c.iter().any(|x| *x > 0.0) && self.lots.is_empty() {
            c[m.start] += self.initial;
            (0.0, Some(c))
        } else {
            (self.initial, Some(c))
        }
    }
}

/// Simulate the family's rule with `params` on the market's window, after tax.
pub fn evaluate(
    m: &Market,
    family: &Family,
    params: &Params,
    costs: &RunCosts,
) -> Result<SimResult, String> {
    let (weights, rebalance) = family.build(m, params)?;
    run(m, &weights, rebalance, costs)
}

/// Simulate target weights with the costs, the money flows and the start
/// lots (in a fresh copy of the ledger).
pub fn run(
    m: &Market,
    weights: &[f64],
    rebalance: RebalanceRule,
    costs: &RunCosts,
) -> Result<SimResult, String> {
    run_full(m, weights, rebalance, costs).map(|r| r.0)
}

/// `run`, plus the ledger afterwards (sales, years, loss pots).
pub fn run_full(
    m: &Market,
    weights: &[f64],
    rebalance: RebalanceRule,
    costs: &RunCosts,
) -> Result<(SimResult, TaxLedger), String> {
    let (initial_capital, contributions) = costs.flows.config(m);
    let mut tax = costs.tax.clone();
    let mut initial_shares = None;
    if !costs.flows.lots.is_empty() {
        let n = m.asset_keys.len();
        let start = m.dates[m.start];
        let mut shares = vec![0.0; n];
        for lot in &costs.flows.lots {
            let i = m
                .asset_keys
                .iter()
                .position(|k| *k == lot.asset)
                .ok_or_else(|| format!("start lot: {} is not in the loaded data", lot.asset))?;
            let a = tax
                .index_of(&lot.asset)
                .ok_or_else(|| format!("start lot: {} is not in the tax ledger", lot.asset))?;
            let price = m.prices[m.start * n + i];
            if !(lot.value > 0.0 && lot.cost >= 0.0 && price > 0.0) {
                return Err(format!(
                    "start lot of {}: value and cost must be positive",
                    lot.asset
                ));
            }
            let q = lot.value / price;
            shares[i] += q;
            // Pushed directly: the ledger's year starts at the window, so the
            // past Vorabpauschale is not charged again.
            tax.lots[a].push(Lot {
                shares: q,
                cost_ps: lot.cost / q,
                vorab_ps: 0.0,
                bought: lot.bought.min(start),
            });
        }
        for l in tax.lots.iter_mut() {
            l.sort_by_key(|x| x.bought);
        }
        initial_shares = Some(shares);
    }
    let config = SimConfig {
        rebalance,
        cost_bps: costs.cost_bps.clone(),
        order_fee: costs.order_fee,
        initial_capital,
        contributions,
        initial_shares,
        ..SimConfig::default()
    };
    let res = simulate(m, weights, &config, Some(&mut tax))?;
    Ok((res, tax))
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Objective {
    /// Net Sharpe.
    Sharpe,
    /// CAGR of the after-tax liquidation value.
    Cagr,
    /// That CAGR over the net max drawdown.
    Calmar,
}

fn window_dates(m: &Market) -> &[Date] {
    &m.dates[m.start..m.window_end()]
}

fn years(dates: &[Date]) -> f64 {
    (dates[dates.len() - 1].days() - dates[0].days()) as f64 / 365.25
}

/// The objective of a run on `m`'s window; a drawdown worse than `max_dd`
/// (negative) costs 10 x the excess. Non-finite: -1e9.
pub fn score(res: &SimResult, m: &Market, objective: Objective, max_dd: Option<f64>) -> f64 {
    let liq_cagr = all_tax_return(res, m);
    let mdd = res.net.max_drawdown;
    let mut value = match objective {
        Objective::Sharpe => res.net.sharpe,
        Objective::Cagr => liq_cagr,
        Objective::Calmar => liq_cagr / 1e-9f64.max(-mdd),
    };
    if let Some(limit) = max_dd.filter(|l| mdd < *l) {
        value -= 10.0 * (limit - mdd);
    }
    if value.is_finite() {
        value
    } else {
        -1e9
    }
}

/// The yearly return of the after-tax liquidation value on `m`'s window:
/// with savings or withdrawals money-weighted, else the new money would
/// count as growth.
pub fn all_tax_return(res: &SimResult, m: &Market) -> f64 {
    let start = if res.equity[0] > 0.0 {
        res.equity[0]
    } else {
        f64::NAN
    };
    if res.flows.iter().skip(1).any(|x| *x != 0.0) {
        let mut eq = res.equity.clone();
        *eq.last_mut().unwrap() = res.liquidation_value;
        irr(&eq, window_dates(m), Some(&res.flows))
    } else {
        (res.liquidation_value / start).powf(1.0 / years(window_dates(m))) - 1.0
    }
}

/// Training window [train_start, test_start) and test window
/// [test_start, test_end].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Fold {
    pub train_start: Date,
    pub test_start: Date,
    pub test_end: Date,
}

#[derive(Clone, Debug)]
pub struct WalkForward<'a> {
    pub costs: RunCosts<'a>,
    pub n_trials: usize,
    pub objective: Objective,
    pub max_dd: Option<f64>,
    pub n_boot: usize,
    pub mean_block: f64,
    /// Fixed rules run next to the chosen one on each test window.
    pub benchmarks: Vec<(String, Family, Params)>,
    /// Fold k uses seed + k for its resampled histories and its search.
    pub seed: u64,
}

/// Test-window metrics of one rule.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TestRun {
    pub name: String,
    /// Of the after-tax liquidation value.
    pub cagr: f64,
    pub sharpe: f64,
    pub max_drawdown: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FoldRow {
    pub fold: usize,
    pub train: String,
    pub test: String,
    pub best: Params,
    /// `describe(best)`.
    pub params: String,
    pub train_score: f64,
    pub deflated_sharpe: f64,
    pub n_trials: usize,
    /// "chosen" first, then the benchmarks.
    pub runs: Vec<TestRun>,
}

/// One row per fold: the chosen parameters, their training score and
/// deflated Sharpe, and the test-window metrics of the choice and of each
/// benchmark.
pub fn walk_forward(
    m: &Market,
    family: &Family,
    folds: &[Fold],
    cfg: &WalkForward,
) -> Result<Vec<FoldRow>, String> {
    let mut rows = Vec::new();
    for (k, fold) in folds.iter().enumerate() {
        let (train, test) = fold_markets(m, fold)?;
        let seed = cfg.seed + k as u64;
        let mut rng = Rng::new(seed);
        let paths: Vec<Market> = (0..cfg.n_boot)
            .map(|_| resampled_portfolio(&train, cfg.mean_block, &mut rng))
            .collect();
        let mut study = Study::new(seed);
        let mut sharpes = Vec::with_capacity(cfg.n_trials);
        let mut best: Option<(f64, Params)> = None;
        for _ in 0..cfg.n_trials {
            let mut trial = study.ask();
            let params = family.suggest(&mut trial);
            let (value, sharpe) = objective_value(&train, &paths, family, &params, cfg)?;
            trial.tell(value);
            sharpes.push(sharpe);
            if best.as_ref().is_none_or(|(b, _)| value > *b) {
                best = Some((value, params));
            }
        }
        let (train_score, best) = best.ok_or("walk_forward needs n_trials >= 1")?;
        rows.push(fold_row(
            k,
            &train,
            &test,
            family,
            best,
            train_score,
            &sharpes,
            cfg,
        )?);
    }
    Ok(rows)
}

/// The fold's training and test markets (full history, windows set).
pub fn fold_markets(m: &Market, fold: &Fold) -> Result<(Market, Market), String> {
    // Up to test_start - 1 day; bars are whole days.
    let train = Market {
        end: Some(m.dates.partition_point(|d| *d < fold.test_start)),
        ..m.between(fold.train_start, fold.test_start)
    };
    let test = m.between(fold.test_start, fold.test_end);
    for (what, w) in [("training", &train), ("test", &test)] {
        if w.start >= w.window_end() {
            return Err(format!("{what} window of {fold:?} has no bars"));
        }
    }
    Ok((train, test))
}

/// A trial's objective (the median over `paths` if any, else on `train`)
/// and its net Sharpe on `train` (for the deflated Sharpe).
pub fn objective_value(
    train: &Market,
    paths: &[Market],
    family: &Family,
    params: &Params,
    cfg: &WalkForward,
) -> Result<(f64, f64), String> {
    let res = evaluate(train, family, params, &cfg.costs)?;
    if paths.is_empty() {
        return Ok((
            score(&res, train, cfg.objective, cfg.max_dd),
            res.net.sharpe,
        ));
    }
    let mut scores = paths
        .iter()
        .map(|p| {
            Ok(score(
                &evaluate(p, family, params, &cfg.costs)?,
                p,
                cfg.objective,
                cfg.max_dd,
            ))
        })
        .collect::<Result<Vec<f64>, String>>()?;
    scores.sort_by(f64::total_cmp);
    let mid = scores.len() / 2;
    let median = if scores.len() % 2 == 1 {
        scores[mid]
    } else {
        0.5 * (scores[mid - 1] + scores[mid])
    };
    Ok((median, res.net.sharpe))
}

/// The row of fold `k` once `best` is chosen with `train_score`, given the
/// training Sharpe of every trial.
#[allow(clippy::too_many_arguments)]
pub fn fold_row(
    k: usize,
    train: &Market,
    test: &Market,
    family: &Family,
    best: Params,
    train_score: f64,
    trial_sharpes: &[f64],
    cfg: &WalkForward,
) -> Result<FoldRow, String> {
    let on_train = evaluate(train, family, &best, &cfg.costs)?;
    let rate = train
        .cash_rate
        .as_ref()
        .map(|r| &r[train.start..train.window_end()]);
    let deflated_sharpe =
        deflated_sharpe_of_equity(&on_train.equity, window_dates(train), rate, trial_sharpes);
    let mut runs = Vec::new();
    let chosen = ("chosen".to_string(), family.clone(), best.clone());
    for (name, fam, params) in std::iter::once(&chosen).chain(&cfg.benchmarks) {
        let res = evaluate(test, fam, params, &cfg.costs)?;
        runs.push(TestRun {
            name: name.clone(),
            cagr: (res.liquidation_value / res.equity[0]).powf(1.0 / years(window_dates(test)))
                - 1.0,
            sharpe: res.net.sharpe,
            max_drawdown: res.net.max_drawdown,
        });
    }
    Ok(FoldRow {
        fold: k,
        train: span(train),
        test: span(test),
        params: describe(&best),
        best,
        train_score,
        deflated_sharpe,
        n_trials: cfg.n_trials,
        runs,
    })
}

fn span(m: &Market) -> String {
    let d = window_dates(m);
    format!("{}..{}", d[0], d[d.len() - 1])
}

/// "band=0.05, world=0.60 bonds=0.40, period=200": floats to 3 significant
/// digits, weights above 0.005 to 2 decimals.
pub fn describe(p: &Params) -> String {
    let mut parts = Vec::new();
    let mut float = |k: &str, v: Option<f64>| {
        if let Some(v) = v {
            parts.push(format!("{k}={}", fmt_g3(v)));
        }
    };
    float("band", p.band);
    float("invested", p.invested);
    if let Some(w) = &p.weights {
        parts.push(
            w.iter()
                .filter(|(_, v)| *v > 0.005)
                .map(|(a, v)| format!("{a}={v:.2}"))
                .collect::<Vec<_>>()
                .join(" "),
        );
    }
    for (k, v) in [("period", p.period), ("lookback", p.lookback)] {
        if let Some(v) = v {
            parts.push(format!("{k}={v}"));
        }
    }
    if let Some(v) = p.threshold {
        parts.push(format!("threshold={}", fmt_g3(v)));
    }
    parts.join(", ")
}

/// Three significant digits, `%g` style.
fn fmt_g3(v: f64) -> String {
    if v == 0.0 || !v.is_finite() {
        return format!("{v}");
    }
    let sci = format!("{v:.2e}");
    let (mantissa, exp) = sci.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    let strip = |s: &str| {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s.to_string()
        }
    };
    if !(-4..3).contains(&exp) {
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{}e{sign}{:02}", strip(mantissa), exp.abs())
    } else {
        strip(&format!("{v:.*}", (2 - exp) as usize))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quantifynance_core::tax::{AssetType, TaxPolicy};

    /// "good": high Sharpe; "bad": same volatility, negative drift.
    fn market() -> Market {
        let n = 2600;
        let mut rng = Rng::new(3);
        let mut prices = vec![100.0, 100.0];
        for t in 1..n {
            for (i, drift) in [6e-4, -3e-4].iter().enumerate() {
                let z: f64 = (0..12).map(|_| rng.uniform()).sum::<f64>() - 6.0;
                prices.push(prices[(t - 1) * 2 + i] * (1.0 + drift + 0.006 * z));
            }
        }
        let mut dates = Vec::new();
        let mut d = Date::new(2010, 1, 1).unwrap();
        while dates.len() < n {
            if d.weekday() < 5 {
                dates.push(d);
            }
            d = d.add_days(1);
        }
        Market {
            dates,
            asset_keys: vec!["good".into(), "bad".into()],
            prices,
            cash_rate: Some(vec![0.01; n]),
            signal_prices: None,
            start: 0,
            end: None,
        }
    }

    #[test]
    fn walk_forward_finds_the_good_asset_and_reports_out_of_sample() {
        let fund = |tf| AssetType {
            teilfreistellung_rate: tf,
            vorab: true,
            private_sale: false,
            stock: false,
        };
        let tax = TaxLedger::new(
            vec!["good".into(), "bad".into()],
            vec![fund(0.3), fund(0.0)],
            Default::default(),
            1000.0,
            TaxPolicy::default(),
            0.42 * 1.055,
        );
        let fam = Family::Static {
            assets: vec!["good".into(), "bad".into()],
            caps: Vec::new(),
            cash: false,
        };
        let half = Params {
            band: Some(0.05),
            weights: Some(vec![("good".into(), 0.5), ("bad".into(), 0.5)]),
            ..Params::default()
        };
        let cfg = WalkForward {
            costs: RunCosts {
                tax: &tax,
                cost_bps: PerAsset::One(10.0),
                order_fee: 0.0,
                flows: Default::default(),
            },
            n_trials: 40,
            objective: Objective::Sharpe,
            max_dd: None,
            n_boot: 0,
            mean_block: 250.0,
            benchmarks: vec![("50/50".into(), fam.clone(), half)],
            seed: 0,
        };
        let fold = Fold {
            train_start: Date::new(2010, 1, 1).unwrap(),
            test_start: Date::new(2015, 1, 1).unwrap(),
            test_end: Date::new(2019, 12, 31).unwrap(),
        };
        let rows = walk_forward(&market(), &fam, &[fold], &cfg).unwrap();
        let row = &rows[0];
        let good = row.best.weights.as_ref().unwrap()[0].1;
        assert!(good > 0.8, "{}", row.params);
        assert!(row.runs[0].cagr > row.runs[1].cagr, "{:?}", row.runs);
        assert!(
            (0.0..=1.0).contains(&row.deflated_sharpe),
            "{}",
            row.deflated_sharpe
        );
        assert_eq!(row.n_trials, 40);
    }

    #[test]
    fn flows_put_the_start_capital_first_and_grow_yearly() {
        let m = Market {
            start: 5,
            ..market()
        };
        let save = Flows {
            initial: 1000.0,
            monthly: 100.0,
            growth: 0.1,
            ..Flows::default()
        };
        let (cap, c) = save.config(&m);
        let c = c.unwrap();
        assert_eq!(cap, 0.0);
        assert_eq!(c[5], 1000.0);
        assert!(c[..5].iter().all(|x| *x == 0.0));
        let paid: Vec<f64> = c[6..].iter().copied().filter(|x| *x != 0.0).collect();
        assert_eq!(paid[0], 100.0);
        assert!((paid[12] - 110.0).abs() < 1e-9, "{}", paid[12]);
        let (cap, c) = Flows {
            monthly: -100.0,
            ..save.clone()
        }
        .config(&m);
        assert_eq!(cap, 1000.0);
        assert!(c.unwrap().iter().all(|x| *x <= 0.0));
        let buys = Flows {
            initial: 0.0,
            monthly: 0.0,
            dated: vec![(m.dates[7], 50.0)],
            ..Flows::default()
        };
        let c = buys.config(&m).1.unwrap();
        assert_eq!(c[7], 50.0);
        let pension = Flows {
            initial: 1000.0,
            monthly: -300.0,
            steps: vec![(m.dates[40], 200.0)],
            ..Flows::default()
        };
        let c = pension.config(&m).1.unwrap();
        let out: Vec<f64> = c.iter().copied().filter(|x| *x != 0.0).collect();
        assert_eq!(out[0], -300.0);
        assert_eq!(*out.last().unwrap(), -100.0);
    }

    #[test]
    fn savings_do_not_count_as_growth_in_the_score() {
        let m = market();
        let tax = TaxLedger::new(
            vec!["good".into(), "bad".into()],
            vec![
                AssetType {
                    teilfreistellung_rate: 0.3,
                    vorab: true,
                    private_sale: false,
                    stock: false
                };
                2
            ],
            Default::default(),
            1000.0,
            TaxPolicy::default(),
            0.42 * 1.055,
        );
        let fam = Family::Static {
            assets: vec!["good".into()],
            caps: Vec::new(),
            cash: false,
        };
        let p = Params {
            band: Some(0.05),
            weights: Some(vec![("good".into(), 1.0)]),
            ..Params::default()
        };
        let run = |flows: Flows| {
            let costs = RunCosts {
                tax: &tax,
                cost_bps: PerAsset::One(10.0),
                order_fee: 0.0,
                flows,
            };
            score(
                &evaluate(&m, &fam, &p, &costs).unwrap(),
                &m,
                Objective::Cagr,
                None,
            )
        };
        let plain = run(Flows::default());
        let saving = run(Flows {
            initial: 10_000.0,
            monthly: 1_000.0,
            ..Flows::default()
        });
        assert!(
            plain > 0.0 && (saving - plain).abs() < 0.03,
            "{plain} vs {saving}"
        );
    }

    #[test]
    fn start_lots_carry_their_embedded_gain_into_the_tax() {
        let m = market();
        let tax = TaxLedger::new(
            vec!["good".into(), "bad".into()],
            vec![
                AssetType {
                    teilfreistellung_rate: 0.3,
                    vorab: true,
                    private_sale: false,
                    stock: false
                };
                2
            ],
            Default::default(),
            1000.0,
            TaxPolicy::default(),
            0.42 * 1.055,
        );
        let fam = Family::Static {
            assets: vec!["good".into()],
            caps: Vec::new(),
            cash: false,
        };
        let p = Params {
            band: Some(0.05),
            weights: Some(vec![("good".into(), 1.0)]),
            ..Params::default()
        };
        let run = |cost: f64| {
            let costs = RunCosts {
                tax: &tax,
                cost_bps: PerAsset::One(10.0),
                order_fee: 0.0,
                flows: Flows {
                    initial: 0.0,
                    lots: vec![StartLot {
                        asset: "good".into(),
                        bought: m.dates[0],
                        value: 100_000.0,
                        cost,
                    }],
                    ..Flows::default()
                },
            };
            evaluate(&m, &fam, &p, &costs).unwrap()
        };
        let fresh = run(100_000.0);
        let old = run(40_000.0);
        assert!((fresh.equity[0] - 100_000.0).abs() < 1e-6);
        assert_eq!(
            fresh.equity, old.equity,
            "same holdings, no sale in between"
        );
        // 60 000 more gain, 70 % of it taxable at 26.375 %.
        let extra = fresh.liquidation_value - old.liquidation_value;
        assert!((extra - 60_000.0 * 0.7 * 0.26375).abs() < 1.0, "{extra}");
    }

    #[test]
    fn g3_formats_with_three_significant_digits() {
        for (v, s) in [
            (0.05, "0.05"),
            (0.123456, "0.123"),
            (0.0999999, "0.1"),
            (12.0, "12"),
            (123.4, "123"),
            (1234.0, "1.23e+03"),
            (0.00001234, "1.23e-05"),
            (0.0001234, "0.000123"),
            (-0.5, "-0.5"),
            (999.6, "1e+03"),
        ] {
            assert_eq!(fmt_g3(v), s, "{v}");
        }
    }
}
