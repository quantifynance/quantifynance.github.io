//! The test bench every rule runs through instead of one user-picked
//! window. Inside the market's window (the user's date window, else all
//! data):
//!
//! - the last `holdout` share of the bars (at least three years) is the
//!   holdout, never seen by a search;
//! - the training part before it gives the search's training set
//!   (`training_set`: the training window, its three eras, rolling start
//!   dates, and apart from these historical members a few resampled
//!   histories), whose objectives a search aggregates (`aggregate`) into one
//!   score per rule;
//! - the report (`run_bench`) runs the rule on the holdout, on `folds`
//!   equal periods of the training part (seen years, not a walk-forward:
//!   a fixed rule refits nothing; `gp::walk_forward` and the CPCV test
//!   search again on each training part), from every
//!   `start_every_months` start date for `horizon_years`, on resampled and
//!   synthetic histories, through every crisis of the benchmark, and with
//!   its numbers, timing and costs disturbed.
//!
//! Data after the window is never used; history before it only warms up
//! signals.

use serde::{Deserialize, Serialize};

use quantifynance_core::analysis::crisis_windows;
use quantifynance_core::bootstrap::{
    bear_returns, regime_resampled_portfolio, resampled_portfolio,
};
use quantifynance_core::date::Date;
use quantifynance_core::engine::{Market, PerAsset, SimResult};
use quantifynance_core::metrics::{deflated_sharpe_of_equity, growth_index};
use quantifynance_core::plan::quantile;
use quantifynance_core::rng::Rng;
use quantifynance_core::synthetic::{synthetic_paths, Synthetic};
use quantifynance_core::tree::{Node, Param, ParamMut, Strategy};

use crate::gp::run_strategy;
use crate::{all_tax_return, score, Objective, RunCosts};

/// How a search folds a rule's objectives over the training set into one.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Aggregate {
    Median,
    #[default]
    P25,
    P10,
    Worst,
}

/// NaN-free input; quantiles interpolate linearly; Worst = min.
pub fn aggregate(values: &[f64], a: Aggregate) -> f64 {
    match a {
        Aggregate::Median => quantile(values, 0.5),
        Aggregate::P25 => quantile(values, 0.25),
        Aggregate::P10 => quantile(values, 0.1),
        Aggregate::Worst => values.iter().copied().fold(f64::INFINITY, f64::min),
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sensitivity {
    /// Every number of the rule times 1 - x and 1 + x.
    pub neighbour: f64,
    /// Trading this many bars after the signal.
    pub delay_bars: usize,
    /// Costs and order fees times this.
    pub cost_factor: f64,
}

impl Default for Sensitivity {
    fn default() -> Self {
        Sensitivity {
            neighbour: 0.1,
            delay_bars: 1,
            cost_factor: 2.0,
        }
    }
}

/// How resampled histories are drawn.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Resampling {
    /// Bull and bear phases of the benchmark kept whole
    /// (`bootstrap::regime_draw`).
    #[default]
    Regime,
    /// Stationary bootstrap of `mean_block` bars over the whole window.
    Stationary,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct BenchSpec {
    /// Share of the window's bars held out at the end (at least 3 years).
    pub holdout: f64,
    /// First holdout date instead of `holdout` (advanced).
    pub split: Option<Date>,
    /// Equal periods the training part is split into for the report.
    pub folds: usize,
    pub start_every_months: u32,
    /// Length of each rolling run; halved down to fit short windows.
    pub horizon_years: u32,
    /// Resampled histories in the report.
    pub n_boot: usize,
    /// Resampled histories in the training set.
    pub train_boot: usize,
    pub mean_block: f64,
    pub resampling: Resampling,
    pub crisis_threshold: f64,
    /// Asset held as the comparison and whose crises are found; default the
    /// first asset.
    pub benchmark: Option<String>,
    pub synthetic: Vec<Synthetic>,
    /// Paths per synthetic kind.
    pub n_synthetic: usize,
    pub sensitivity: Sensitivity,
    pub seed: u64,
}

impl Default for BenchSpec {
    fn default() -> Self {
        BenchSpec {
            holdout: 0.2,
            split: None,
            folds: 5,
            start_every_months: 12,
            horizon_years: 10,
            n_boot: 50,
            train_boot: 4,
            mean_block: 20.0,
            resampling: Resampling::Regime,
            crisis_threshold: 0.2,
            benchmark: None,
            synthetic: vec![
                Synthetic::Parametric { years: 10, nu: 5.0 },
                Synthetic::RegimeSwitch { years: 10 },
                Synthetic::Stagnation {
                    years: 10,
                    annual: 0.0,
                },
                Synthetic::Wraparound { years: 10 },
            ],
            n_synthetic: 20,
            sensitivity: Sensitivity::default(),
            seed: 0,
        }
    }
}

const MIN_HOLDOUT_YEARS: i32 = 3;
/// Rolling starts in the training set, at most (evenly picked).
const TRAIN_STARTS: usize = 12;

fn years_before(d: Date, years: i32) -> Date {
    let day = if d.month == 2 { d.day.min(28) } else { d.day };
    Date::new(d.year - years, d.month, day).unwrap()
}

fn add_months(d: Date, months: u32) -> Date {
    let m = d.month as u32 - 1 + months;
    let (y, m) = (d.year + (m / 12) as i32, (m % 12 + 1) as u8);
    Date::new(y, m, d.day.min(28)).unwrap()
}

fn span_years(m: &Market, a: usize, b: usize) -> f64 {
    (m.dates[b - 1].days() - m.dates[a].days()) as f64 / 365.25
}

/// First bar of the holdout: `spec.split`, else the last `holdout` share of
/// the window's bars, moved earlier until it spans three years.
pub fn holdout_start(m: &Market, spec: &BenchSpec) -> usize {
    let (s, e) = (m.start, m.window_end());
    if let Some(d) = spec.split {
        return m.dates.partition_point(|x| *x < d).clamp(s, e);
    }
    let by_share = e - ((e - s) as f64 * spec.holdout).round() as usize;
    let latest = years_before(m.dates[e - 1], MIN_HOLDOUT_YEARS);
    let by_years = m.dates[..e].partition_point(|x| *x <= latest);
    by_share.min(by_years.saturating_sub(1)).max(s)
}

/// `m` cut after bar `end` - 1, the window [start, end).
fn cut(m: &Market, start: usize, end: usize) -> Market {
    let n = m.asset_keys.len();
    Market {
        dates: m.dates[..end].to_vec(),
        asset_keys: m.asset_keys.clone(),
        prices: m.prices[..end * n].to_vec(),
        cash_rate: m.cash_rate.as_ref().map(|r| r[..end].to_vec()),
        signal_prices: m.signal_prices.as_ref().map(|p| p[..end * n].to_vec()),
        start,
        end: None,
    }
}

/// Bar windows [a, b) of `horizon` years from every `every` months after
/// bar `from`, ending by bar `to` - 1.
fn starts(m: &Market, from: usize, to: usize, every: u32, horizon: u32) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut d = m.dates[from];
    loop {
        let a = m.dates.partition_point(|x| *x < d);
        let until = (0..horizon).fold(d, |d, _| d.plus_one_year());
        if a >= to || until > m.dates[to - 1] {
            return out;
        }
        out.push((a, m.dates.partition_point(|x| *x <= until)));
        d = add_months(d, every.max(1));
    }
}

/// `spec.horizon_years`, halved down to half the span (at least one year).
fn horizon(spec: &BenchSpec, years: f64) -> u32 {
    spec.horizon_years.min(((years / 2.0) as u32).max(1))
}

/// The benchmark's column: `spec.benchmark`, else the first column priced
/// at the window's end.
fn benchmark_column(m: &Market, spec: &BenchSpec) -> Result<usize, String> {
    match &spec.benchmark {
        Some(k) => m
            .asset_keys
            .iter()
            .position(|x| x == k)
            .ok_or_else(|| format!("bench: unknown benchmark {k:?}")),
        None => {
            let (e, n) = (m.window_end(), m.asset_keys.len());
            Ok((0..n)
                .find(|i| m.prices[(e - 1) * n + i].is_finite())
                .unwrap_or(0))
        }
    }
}

/// Depth of a fall of the benchmark that makes a bear phase of the regime
/// resampling (the default crisis threshold; fixed, so a bench that leaves
/// out the crisis table draws the same paths).
const BEAR_DEPTH: f64 = 0.2;

/// Draws resampled histories of `m`'s window by `spec.resampling`; the
/// phases of the regime resampling are the benchmark's falls deeper than
/// `BEAR_DEPTH`, found like the crisis windows.
fn resampler<'a>(m: &'a Market, spec: &'a BenchSpec) -> impl Fn(&mut Rng) -> Market + 'a {
    let bear = match spec.resampling {
        Resampling::Regime => benchmark_column(m, spec)
            .ok()
            .map(|b| bear_returns(m, b, BEAR_DEPTH)),
        Resampling::Stationary => None,
    };
    move |rng| match &bear {
        Some(bear) => regime_resampled_portfolio(m, bear, spec.mean_block, rng),
        None => resampled_portfolio(m, spec.mean_block, rng),
    }
}

/// The training members that are the training window's three eras (when
/// the window has at least six bars; `training_set` pushes them right after
/// the window itself).
pub const ERAS: std::ops::Range<usize> = 1..4;

/// The markets a search scores a rule on, all cut before the holdout.
#[derive(Clone, Debug, Default)]
pub struct TrainingSet {
    /// The training window, its three eras (equal thirds) and rolling start
    /// dates in it (at most 12), named in `labels`.
    pub history: Vec<Market>,
    pub labels: Vec<String>,
    /// `train_boot` resampled histories of the training window.
    pub resampled: Vec<Market>,
}

impl TrainingSet {
    pub fn is_empty(&self) -> bool {
        self.history.is_empty() && self.resampled.is_empty()
    }

    pub fn len(&self) -> usize {
        self.history.len() + self.resampled.len()
    }

    pub fn all(&self) -> impl Iterator<Item = &Market> {
        self.history.iter().chain(&self.resampled)
    }
}

/// The training set of `m`'s window (see `TrainingSet`). Deterministic in
/// `spec.seed`; the same paths for every rule scored on it.
pub fn training_set(m: &Market, spec: &BenchSpec) -> TrainingSet {
    let (s, h) = (m.start, holdout_start(m, spec));
    if h < s + 2 {
        return TrainingSet::default();
    }
    let train = cut(m, s, h);
    let mut runs = starts(
        m,
        s,
        h,
        spec.start_every_months,
        horizon(spec, span_years(m, s, h)),
    );
    if runs.len() > TRAIN_STARTS {
        let k = runs.len() - 1;
        runs = (0..TRAIN_STARTS)
            .map(|i| runs[i * k / (TRAIN_STARTS - 1)])
            .collect();
    }
    let year = |t: usize| m.dates[t].year;
    let mut out = TrainingSet {
        history: vec![train.clone()],
        labels: vec![format!("training {}-{}", year(s), year(h - 1))],
        resampled: Vec::new(),
    };
    for i in 0..3 {
        let (a, b) = (s + (h - s) * i / 3, s + (h - s) * (i + 1) / 3);
        if b >= a + 2 {
            out.history.push(cut(m, a, b));
            out.labels.push(format!("era {}-{}", year(a), year(b - 1)));
        }
    }
    for (a, b) in runs {
        out.history.push(cut(m, a, b));
        out.labels.push(format!("from {}", m.dates[a]));
    }
    let draw = resampler(&train, spec);
    let mut rng = Rng::new(spec.seed);
    out.resampled = (0..spec.train_boot).map(|_| draw(&mut rng)).collect();
    out
}

/// The training part in `folds` equal periods, [from, to] each.
fn periods(m: &Market, spec: &BenchSpec) -> Vec<(Date, Date)> {
    let (s, h) = (m.start, holdout_start(m, spec));
    let k = spec.folds;
    let edge = |i: usize| s + (h - s) * i / k.max(1);
    (0..k)
        .filter(|i| edge(*i + 1) > edge(*i))
        .map(|i| (m.dates[edge(i)], m.dates[edge(i + 1) - 1]))
        .collect()
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Kpis {
    /// Time-weighted, of the equity.
    pub cagr: f64,
    /// Of the value if sold, all tax paid (`all_tax_return`).
    pub all_tax: f64,
    pub sharpe: f64,
    pub max_drawdown: f64,
    pub calmar: f64,
}

impl Kpis {
    pub fn of(res: &SimResult, m: &Market) -> Kpis {
        Kpis {
            cagr: res.net.cagr,
            all_tax: all_tax_return(res, m),
            sharpe: res.net.sharpe,
            max_drawdown: res.net.max_drawdown,
            calmar: res.net.calmar,
        }
    }

    fn nan() -> Kpis {
        Kpis {
            cagr: f64::NAN,
            all_tax: f64::NAN,
            sharpe: f64::NAN,
            max_drawdown: f64::NAN,
            calmar: f64::NAN,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Pair {
    pub strategy: Kpis,
    pub benchmark: Kpis,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PeriodRow {
    pub from: Date,
    pub to: Date,
    pub strategy: Kpis,
    pub benchmark: Kpis,
}

/// Spread of the objective over many runs.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Dist {
    pub median: f64,
    pub p25: f64,
    pub p10: f64,
    pub worst: f64,
    /// Share of runs with an objective below 0.
    pub share_losing: f64,
    pub n: usize,
}

impl Dist {
    fn of(v: &[f64]) -> Dist {
        let n = v.len();
        Dist {
            median: aggregate(v, Aggregate::Median),
            p25: aggregate(v, Aggregate::P25),
            p10: aggregate(v, Aggregate::P10),
            worst: if n == 0 {
                f64::NAN
            } else {
                aggregate(v, Aggregate::Worst)
            },
            share_losing: v.iter().filter(|x| **x < 0.0).count() as f64 / n.max(1) as f64,
            n,
        }
    }
}

/// Growth of 100 over the years after each rolling start: per month since
/// the start, the quantiles over the starts. The starts overlap (one a year
/// over a ten-year horizon), so they are not independent draws.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Fan {
    pub years: Vec<f64>,
    pub worst: Vec<f64>,
    pub p25: Vec<f64>,
    pub median: Vec<f64>,
    pub p75: Vec<f64>,
    pub best: Vec<f64>,
    /// Buy and hold of the benchmark from the same starts, median.
    pub benchmark_median: Vec<f64>,
    pub n: usize,
}

/// `res`'s growth of 100 at each month since the window's first bar, up to
/// `months` (before the tax still owed on a final sale).
fn monthly_growth(res: &SimResult, w: &Market, months: u32) -> Vec<f64> {
    let flows = res
        .flows
        .iter()
        .any(|x| *x != 0.0)
        .then_some(&res.flows[..]);
    let g = growth_index(&res.equity, flows);
    let dates = &w.dates[w.start..w.start + g.len()];
    (0..=months)
        .map(|k| {
            let i = dates.partition_point(|d| *d <= add_months(dates[0], k));
            100.0 * g[i.max(1) - 1] / g[0]
        })
        .collect()
}

impl Fan {
    fn of(runs: &[Vec<f64>], bench: &[Vec<f64>]) -> Fan {
        let len = runs.iter().chain(bench).map(Vec::len).min().unwrap_or(0);
        let at = |v: &[Vec<f64>], k: usize, q: f64| {
            quantile(&v.iter().map(|r| r[k]).collect::<Vec<_>>(), q)
        };
        let col = |v: &[Vec<f64>], q: f64| (0..len).map(|k| at(v, k, q)).collect();
        Fan {
            years: (0..len).map(|k| k as f64 / 12.0).collect(),
            worst: col(runs, 0.0),
            p25: col(runs, 0.25),
            median: col(runs, 0.5),
            p75: col(runs, 0.75),
            best: col(runs, 1.0),
            benchmark_median: col(bench, 0.5),
            n: runs.len(),
        }
    }
}

/// A crisis of the benchmark, run from its peak to its recovery (or the
/// window end); drawdowns and returns time-weighted.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CrisisRow {
    pub name: Option<String>,
    pub peak: Date,
    pub trough: Date,
    pub recovery: Option<Date>,
    /// Of the benchmark's price.
    pub depth: f64,
    pub strategy_drawdown: f64,
    pub strategy_return: f64,
    pub benchmark_drawdown: f64,
    pub benchmark_return: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BenchReport {
    /// The window.
    pub from: Date,
    pub to: Date,
    /// First holdout date.
    pub split: Date,
    pub benchmark: String,
    pub objective: Objective,
    /// Of the rolling starts, after shortening to the window.
    pub horizon_years: u32,
    pub holdout: Pair,
    pub periods: Vec<PeriodRow>,
    /// Of the objective.
    pub starts: Dist,
    /// The rolling starts' paths, month by month.
    pub fan: Fan,
    pub boot: Dist,
    pub crises: Vec<CrisisRow>,
    pub synthetic: Vec<(String, Dist)>,
    /// "as is" first, then the disturbed runs, on the whole window.
    pub sensitivity: Vec<(String, Kpis)>,
    /// On the whole window, as one trial.
    pub deflated_sharpe: f64,
}

fn hold(asset: &str) -> Strategy {
    Strategy {
        root: Node::Weights {
            mix: vec![(asset.to_string(), Param::Fixed(1.0))],
        },
        rebalance: Default::default(),
    }
}

fn window(m: &Market, a: usize, b: usize) -> Market {
    Market {
        start: a,
        end: Some(b),
        ..m.clone()
    }
}

/// Every number of the tree times `f` (whole numbers rounded, at least 1;
/// a mix above 100 % scaled back to 100 %).
pub fn scaled(s: &Strategy, f: f64) -> Strategy {
    fn walk(n: &mut Node, f: f64) {
        for p in n.params_mut() {
            match p {
                ParamMut::Int(p) => {
                    *p = Param::Fixed(((p.get() as f64 * f).round() as usize).max(1))
                }
                ParamMut::Float(p) => *p = Param::Fixed(p.get() * f),
            }
        }
        match n {
            Node::Weights { mix } => {
                let total: f64 = mix.iter().map(|(_, w)| w.get()).sum();
                if total > 1.0 {
                    mix.iter_mut()
                        .for_each(|(_, w)| *w = Param::Fixed(w.get() / total));
                }
            }
            Node::DualMomentum(x) => x.lookback = ((x.lookback as f64 * f).round() as usize).max(1),
            Node::CrossSectional(x) => {
                x.lookback = ((x.lookback as f64 * f).round() as usize).max(1)
            }
            Node::InverseVol(x) | Node::RiskParity(x) => {
                x.lookback = ((x.lookback as f64 * f).round() as usize).max(1)
            }
            _ => {}
        }
        for c in n.children_mut() {
            walk(c, f);
        }
    }
    let mut out = s.clone();
    walk(&mut out.root, f);
    out
}

/// The rule acting `bars` later than its signals.
fn delayed(s: &Strategy, m: &Market, costs: &RunCosts, bars: usize) -> Result<SimResult, String> {
    let w = s.weights(m)?;
    let n = m.asset_keys.len();
    let t = w.len() / n;
    let late: Vec<f64> = (0..t)
        .flat_map(|r| {
            let from = r.saturating_sub(bars);
            w[from * n..(from + 1) * n].to_vec()
        })
        .collect();
    crate::run(m, &late, s.rebalance.clone(), costs)
}

fn time_weighted(res: &SimResult) -> f64 {
    let flows = res
        .flows
        .iter()
        .any(|x| *x != 0.0)
        .then_some(&res.flows[..]);
    let g = growth_index(&res.equity, flows);
    g[g.len() - 1] / g[0] - 1.0
}

/// The full bench of `s` on `m`'s window (see the module docs).
pub fn run_bench(
    s: &Strategy,
    m: &Market,
    costs: &RunCosts,
    spec: &BenchSpec,
    objective: Objective,
) -> Result<BenchReport, String> {
    let (start, end) = (m.start, m.window_end());
    if end < start + 2 {
        return Err("bench: the window needs two bars or more".into());
    }
    let m = &cut(m, start, end);
    let h = holdout_start(m, spec);
    if h < start + 2 || h + 2 > end {
        return Err(format!(
            "bench: the window {}..{} is too short for a holdout of {MIN_HOLDOUT_YEARS} years and a training part",
            m.dates[start],
            m.dates[end - 1]
        ));
    }
    let b = benchmark_column(m, spec)?;
    let bench_asset = m.asset_keys[b].clone();
    let bh = hold(&bench_asset);
    let goal = |res: &SimResult, w: &Market| score(res, w, objective, None);
    let pair = |w: &Market| -> Result<Pair, String> {
        Ok(Pair {
            strategy: Kpis::of(&run_strategy(s, w, costs)?, w),
            benchmark: Kpis::of(&run_strategy(&bh, w, costs)?, w),
        })
    };

    let holdout = pair(&window(m, h, end))?;
    let periods = periods(m, spec)
        .into_iter()
        .map(|(from, to)| {
            let p = pair(&m.between(from, to))?;
            Ok(PeriodRow {
                from,
                to,
                strategy: p.strategy,
                benchmark: p.benchmark,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;

    let horizon_years = horizon(spec, span_years(m, start, end));
    let months = horizon_years * 12;
    let (mut paths, mut bench_paths) = (Vec::new(), Vec::new());
    let starts = starts(m, start, end, spec.start_every_months, horizon_years)
        .into_iter()
        .map(|(a, b)| {
            let w = window(m, a, b);
            let res = run_strategy(s, &w, costs)?;
            paths.push(monthly_growth(&res, &w, months));
            bench_paths.push(monthly_growth(&run_strategy(&bh, &w, costs)?, &w, months));
            Ok(goal(&res, &w))
        })
        .collect::<Result<Vec<_>, String>>()?;

    let mut rng = Rng::new(spec.seed);
    let draw = resampler(m, spec);
    let boot = (0..spec.n_boot)
        .map(|_| {
            let w = draw(&mut rng);
            Ok(goal(&run_strategy(s, &w, costs)?, &w))
        })
        .collect::<Result<Vec<_>, String>>()?;

    let n = m.asset_keys.len();
    let prices: Vec<f64> = (start..end).map(|t| m.prices[t * n + b]).collect();
    let crises = crisis_windows(&prices, &m.dates[start..end], spec.crisis_threshold)
        .into_iter()
        .map(|c| {
            let (a, z) = (start + c.peak, c.recovery.map_or(end, |r| start + r + 1));
            let w = window(m, a, z);
            let (rs, rb) = (run_strategy(s, &w, costs)?, run_strategy(&bh, &w, costs)?);
            Ok(CrisisRow {
                name: c.name.map(String::from),
                peak: m.dates[a],
                trough: m.dates[start + c.trough],
                recovery: c.recovery.map(|r| m.dates[start + r]),
                depth: c.depth,
                strategy_drawdown: rs.net.max_drawdown,
                strategy_return: time_weighted(&rs),
                benchmark_drawdown: rb.net.max_drawdown,
                benchmark_return: time_weighted(&rb),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;

    let synthetic = spec
        .synthetic
        .iter()
        .map(|kind| {
            let v = synthetic_paths(m, kind, spec.n_synthetic, &mut rng)?
                .iter()
                .map(|w| Ok(goal(&run_strategy(s, w, costs)?, w)))
                .collect::<Result<Vec<_>, String>>()?;
            Ok((kind.name(), Dist::of(&v)))
        })
        .collect::<Result<Vec<_>, String>>()?;

    let whole = window(m, start, end);
    let base = run_strategy(s, &whole, costs)?;
    let x = spec.sensitivity.neighbour;
    let pct = |v: f64| format!("{:.0}%", v * 100.0);
    let costly = RunCosts {
        cost_bps: match &costs.cost_bps {
            PerAsset::One(v) => PerAsset::One(v * spec.sensitivity.cost_factor),
            PerAsset::Each(v) => {
                PerAsset::Each(v.iter().map(|c| c * spec.sensitivity.cost_factor).collect())
            }
        },
        order_fee: costs.order_fee * spec.sensitivity.cost_factor,
        ..costs.clone()
    };
    let kpis =
        |r: Result<SimResult, String>| r.map_or_else(|_| Kpis::nan(), |r| Kpis::of(&r, &whole));
    let late = spec.sensitivity.delay_bars;
    let sensitivity = vec![
        ("as is".to_string(), Kpis::of(&base, &whole)),
        (
            format!("neighbour -{}", pct(x)),
            kpis(run_strategy(&scaled(s, 1.0 - x), &whole, costs)),
        ),
        (
            format!("neighbour +{}", pct(x)),
            kpis(run_strategy(&scaled(s, 1.0 + x), &whole, costs)),
        ),
        (
            if late == 1 {
                "one bar late".into()
            } else {
                format!("{late} bars late")
            },
            kpis(delayed(s, &whole, costs, late)),
        ),
        (
            format!("costs x{}", spec.sensitivity.cost_factor),
            kpis(run_strategy(s, &whole, &costly)),
        ),
    ];
    let rate = m.cash_rate.as_ref().map(|r| &r[start..end]);
    let deflated_sharpe =
        deflated_sharpe_of_equity(&base.equity, &m.dates[start..end], rate, &[base.net.sharpe]);

    Ok(BenchReport {
        from: m.dates[start],
        to: m.dates[end - 1],
        split: m.dates[h],
        benchmark: bench_asset,
        objective,
        horizon_years,
        holdout,
        periods,
        starts: Dist::of(&starts),
        fan: Fan::of(&paths, &bench_paths),
        boot: Dist::of(&boot),
        crises,
        synthetic,
        sensitivity,
        deflated_sharpe,
    })
}
