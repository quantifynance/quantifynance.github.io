//! The JSON glue behind the wasm exports, callable natively for tests.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use serde::Deserialize;
use serde_json::{json, Value};

use quantifynance_core::analysis::{
    beta_alpha, calendar_years, crisis_windows, deflate, drawdown, exposure, information_ratio,
    path_quantiles, rolling, rolling_volatility, tracking_error, var_cvar, volatility,
};
use quantifynance_core::bootstrap::{
    common_draw, future_dates, resampled_future, stationary_bootstrap_draw,
};
use quantifynance_core::date::Date;
use quantifynance_core::engine::{Market, PerAsset};
use quantifynance_core::holdings::{replay, Book, Prices};
use quantifynance_core::leverage::{fit_gap, project, splice, LeverCurrency};
use quantifynance_core::metrics::{deflated_sharpe_of_equity, growth_index, periods_per_year};
use quantifynance_core::plan::{
    build_universe, future_dates as future_plan_dates, futures as plan_futures, quantile,
    run_plans, splice_window, summarise, survival, AssetClass, Cost, Draw, Frame, Futures,
    FuturesSpec, IncomeRow, PhaseRow, Plan, PlanRow, Rates, Registry, RunOptions, Scenario,
    SourceMeta, Universe,
};
use quantifynance_core::rng::Rng;
use quantifynance_core::tax::{AssetType, Lot, TaxLedger, TaxPolicy};
use quantifynance_core::tree::{Node, Param, Strategy};
use quantifynance_import::broker::{read_generic, read_trade_republic};
use quantifynance_import::securities::{asset_types, guess_securities, tax_type};
use quantifynance_search::bench::{
    holdout_start, run_bench, training_set, Aggregate, BenchSpec, TrainingSet,
};
use quantifynance_search::gp::cpcv::{self, Cpcv, CpcvSplit};
use quantifynance_search::gp::{
    evaluate_range, run_strategy, Fitness, GpConfig, GpState, GrammarConfig, Limit, Members,
    Region, Sampling, SearchOptions, Step,
};
use quantifynance_search::overfit::{pbo, spa_pvalue, Perf};
use quantifynance_search::plan_search::{goal_value as plan_goal_value, Goal, Open, PlanSearch};
use quantifynance_search::robust::RobustSpec;
use quantifynance_search::{run_full, Flows, Objective, RunCosts, StartLot};

/// Window, costs and tax of a run.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunSpec {
    #[serde(default)]
    pub start: Option<Date>,
    #[serde(default)]
    pub end: Option<Date>,
    #[serde(default = "default_bps")]
    pub cost_bps: f64,
    #[serde(default)]
    pub order_fee: f64,
    #[serde(default)]
    pub tax: TaxSpec,
    #[serde(default)]
    pub flows: Flows,
}

fn default_bps() -> f64 {
    8.0
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TaxSpec {
    /// Asset key -> tax type name (`securities::TAX_TYPES`); default equity_fund.
    pub assets: BTreeMap<String, String>,
    pub basiszins: BTreeMap<i32, f64>,
    /// Freistellungsauftrag; default 1000.
    pub allowance: Option<f64>,
    /// Kirchensteuer, 0.08 or 0.09 of the tax; default none.
    pub church: f64,
    /// Income tax rate incl. Soli on private sales (crypto, gold held under
    /// a year); default 0.42 * 1.055.
    pub personal_rate: Option<f64>,
    /// `german` (default): the German private investor. `none`: no tax.
    /// `flat`: `flat_rate` on every realised gain and income, no allowance,
    /// no fund rules, no holding periods, one loss pot.
    pub mode: TaxMode,
    pub flat_rate: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaxMode {
    #[default]
    German,
    None,
    Flat,
}

/// The ledger's treatment of an asset of tax type `name`: outside German tax
/// every asset is a plain security (no Teilfreistellung, Vorabpauschale,
/// holding period or separate stock pot).
fn asset_tax(spec: &TaxSpec, name: &str, asset: &str) -> Result<AssetType, String> {
    let name = if spec.mode == TaxMode::German {
        name
    } else {
        "other"
    };
    tax_type(name).ok_or_else(|| format!("unknown tax type {name:?} for {asset:?}"))
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GpSpec {
    pub run: RunSpec,
    pub grammar: GrammarConfig,
    /// A strategy with open parts for the GP to fill.
    #[serde(default)]
    pub template: Option<Strategy>,
    pub population: usize,
    pub generations: usize,
    pub objective: Objective,
    #[serde(default)]
    pub max_dd: Option<f64>,
    /// How the objective over the training set becomes one score.
    #[serde(default)]
    pub aggregate: Aggregate,
    /// Holdout and training set (`bench.split` overrides the holdout).
    #[serde(default)]
    pub bench: BenchSpec,
    #[serde(default)]
    pub seed: u64,
    /// Trial Sharpes of earlier searches against the same holdout: the
    /// deflated Sharpe counts them too, since each search the user judged
    /// by its holdout was one more try.
    #[serde(default)]
    pub earlier_sharpes: Vec<f64>,
    /// Neighbourhood of the robust score and depth of a region.
    #[serde(default)]
    pub robust: RobustSpec,
    /// Which training members the score aggregates (default the historical).
    #[serde(default)]
    pub score_members: Members,
    /// The resampled members' aggregate as one more objective.
    #[serde(default)]
    pub resampled_objective: bool,
    /// How stage 2 draws a shape's numbers, and the grid step if uniform.
    #[serde(default)]
    pub sampling: Sampling,
    #[serde(default)]
    pub step: Option<Step>,
    /// Shapes tuned after the generations (0: none) and trials per shape.
    #[serde(default = "default_shapes")]
    pub shapes: usize,
    #[serde(default = "default_stage2_budget")]
    pub stage2_budget: usize,
}

fn default_shapes() -> usize {
    SearchOptions::default().shapes
}

fn default_stage2_budget() -> usize {
    SearchOptions::default().stage2_budget
}

fn search_options(spec: &GpSpec) -> SearchOptions {
    SearchOptions {
        robust: spec.robust.clone(),
        score_members: spec.score_members,
        resampled_objective: spec.resampled_objective,
        sampling: spec.sampling,
        step: spec.step.clone(),
        shapes: spec.shapes,
        stage2_budget: spec.stage2_budget,
        objective: spec.objective,
    }
}

fn default_block() -> f64 {
    20.0
}

fn parse<T: serde::de::DeserializeOwned>(what: &str, s: &str) -> Result<T, String> {
    serde_json::from_str(s).map_err(|e| format!("{what}: {e}"))
}

fn window(m: &Market, spec: &RunSpec) -> Market {
    let start = spec.start.unwrap_or(m.dates[0]);
    let end = spec.end.unwrap_or(m.dates[m.dates.len() - 1]);
    m.between(start, end)
}

fn ledger(m: &Market, spec: &TaxSpec) -> Result<TaxLedger, String> {
    ledger_for(&m.asset_keys, spec)
}

fn ledger_for(keys: &[String], spec: &TaxSpec) -> Result<TaxLedger, String> {
    let types = keys
        .iter()
        .map(|k| {
            let name = spec
                .assets
                .get(k)
                .map(String::as_str)
                .unwrap_or("equity_fund");
            asset_tax(spec, name, k)
        })
        .collect::<Result<Vec<_>, String>>()?;
    let rate = match spec.mode {
        TaxMode::German => None,
        TaxMode::None => Some(0.0),
        TaxMode::Flat if (0.0..1.0).contains(&spec.flat_rate) => Some(spec.flat_rate),
        TaxMode::Flat => {
            return Err(format!(
                "flat_rate must be in [0, 1), not {}",
                spec.flat_rate
            ))
        }
    };
    let (allowance, policy, personal) = match rate {
        None => (
            spec.allowance.unwrap_or(1000.0),
            TaxPolicy {
                kirchensteuer_rate: spec.church,
                ..TaxPolicy::default()
            },
            spec.personal_rate.unwrap_or(0.42 * 1.055),
        ),
        Some(r) => (
            0.0,
            TaxPolicy {
                abgeltungsteuer_rate: r,
                soli_rate_on_tax: 0.0,
                kirchensteuer_rate: 0.0,
                vorabpauschale_factor: 0.0,
            },
            r,
        ),
    };
    Ok(TaxLedger::new(
        keys.to_vec(),
        types,
        spec.basiszins.clone(),
        allowance,
        policy,
        personal,
    ))
}

fn costs<'a>(spec: &RunSpec, tax: &'a TaxLedger) -> RunCosts<'a> {
    RunCosts {
        tax,
        cost_bps: PerAsset::One(spec.cost_bps),
        order_fee: spec.order_fee,
        flows: spec.flows.clone(),
    }
}

fn gp_config<'a>(spec: &GpSpec, tax: &'a TaxLedger, training: TrainingSet) -> GpConfig<'a> {
    GpConfig {
        grammar: spec.grammar.clone(),
        template: spec.template.clone(),
        population: spec.population,
        generations: spec.generations,
        costs: costs(&spec.run, tax),
        objective: spec.objective,
        max_dd: spec.max_dd,
        training,
        aggregate: spec.aggregate,
        seed: spec.seed,
        search: search_options(spec),
    }
}

/// The run's window and its training part (up to the holdout).
/// The asset keys `rules` name anywhere in their trees.
fn named_assets(m: &Market, rules: &[&Strategy]) -> BTreeSet<String> {
    fn walk(v: &Value, keys: &[String], out: &mut BTreeSet<String>) {
        match v {
            Value::String(x) if keys.contains(x) => {
                out.insert(x.clone());
            }
            Value::Array(a) => a.iter().for_each(|v| walk(v, keys, out)),
            Value::Object(o) => o.iter().for_each(|(k, v)| {
                if keys.contains(k) {
                    out.insert(k.clone());
                }
                walk(v, keys, out)
            }),
            _ => {}
        }
    }
    let mut out = BTreeSet::new();
    for r in rules {
        walk(&serde_json::to_value(r).unwrap(), &m.asset_keys, &mut out);
    }
    out
}

/// `m` with every column but `keep` unpriced (no column removed, so the
/// ledger's columns stay), so resampling draws from the years the kept
/// assets share (`bootstrap::common_bars`), not those of every loaded series.
fn only(m: &Market, keep: &BTreeSet<String>) -> Market {
    let n = m.asset_keys.len();
    let drop: Vec<usize> = (0..n)
        .filter(|i| !keep.contains(&m.asset_keys[*i]))
        .collect();
    let blank = |p: &[f64]| {
        let mut p = p.to_vec();
        for row in p.chunks_mut(n) {
            for &i in &drop {
                row[i] = f64::NAN;
            }
        }
        p
    };
    Market {
        prices: blank(&m.prices),
        signal_prices: m.signal_prices.as_deref().map(blank),
        ..m.clone()
    }
}

/// The run's window and its training part, with only the columns the search
/// may use or compare with (and those `extra` rules name) priced.
fn gp_windows(m: &Market, spec: &GpSpec, extra: &[&Strategy]) -> (Market, Market) {
    let w = window(m, &spec.run);
    let w = if spec.grammar.assets.is_empty() {
        w
    } else {
        let mut rules: Vec<&Strategy> = extra.to_vec();
        rules.extend(spec.template.as_ref());
        let mut keep = named_assets(&w, &rules);
        keep.extend(spec.grammar.assets.iter().cloned());
        keep.extend(spec.bench.benchmark.iter().cloned());
        only(&w, &keep)
    };
    let train = Market {
        end: Some(holdout_start(&w, &spec.bench)),
        ..w.clone()
    };
    (w, train)
}

/// The first holdout date of a run's window.
pub fn holdout(m: &Market, run: &str, spec: &str) -> Result<String, String> {
    let run: RunSpec = parse("run", run)?;
    let spec: BenchSpec = parse("spec", spec)?;
    let w = window(m, &run);
    if w.window_end() <= w.start {
        return Err("the window has no bars".into());
    }
    Ok(w.dates[holdout_start(&w, &spec).min(w.window_end() - 1)].to_string())
}

/// NaN as null.
fn num(x: f64) -> Value {
    if x.is_finite() {
        json!(x)
    } else {
        Value::Null
    }
}

pub fn info(m: &Market) -> String {
    json!({
        "assets": m.asset_keys,
        "bars": m.dates.len(),
        "first": m.dates[0].to_string(),
        "last": m.dates[m.dates.len() - 1].to_string(),
        "cash_rate": m.cash_rate.is_some(),
    })
    .to_string()
}

pub fn check(m: &Market, strategy: &str) -> Result<(), String> {
    parse::<Strategy>("strategy", strategy)?.check(m)
}

/// Equity, after-tax liquidation value, tax, trades and metrics of a run.
pub fn backtest(m: &Market, strategy: &str, run: &str) -> Result<String, String> {
    let s: Strategy = parse("strategy", strategy)?;
    let spec: RunSpec = parse("run", run)?;
    let w = window(m, &spec);
    let tax = ledger(m, &spec.tax)?;
    let res = run_strategy(&s, &w, &costs(&spec, &tax))?;
    let dates: Vec<String> = w.dates[w.start..w.window_end()]
        .iter()
        .map(|d| d.to_string())
        .collect();
    Ok(json!({
        "dates": dates,
        "equity": res.equity.iter().map(|x| num(*x)).collect::<Vec<_>>(),
        "liquidation_value": num(res.liquidation_value),
        "total_tax": num(res.total_tax),
        "n_trades": res.n_trades,
        "n_rebalances": res.n_rebalances,
        "metrics": res.net,
    })
    .to_string())
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvalSpec {
    /// Asset held 100 % (bought once, never rebalanced) as the comparison.
    pub benchmark: String,
    #[serde(default = "default_rolling")]
    pub rolling_years: Vec<u32>,
    /// Series longer than this are downsampled to about this many points.
    #[serde(default = "default_points")]
    pub max_points: usize,
    /// Omitted: no fan (it costs most of the time).
    #[serde(default)]
    pub fan: Option<FanSpec>,
    /// A year, for the figures in today's money (money of the first day).
    #[serde(default = "default_inflation")]
    pub inflation: f64,
}

fn default_inflation() -> f64 {
    0.02
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FanSpec {
    pub years: u32,
    pub paths: usize,
    pub mean_block: f64,
    pub seed: u64,
}

impl Default for FanSpec {
    fn default() -> Self {
        FanSpec {
            years: 10,
            paths: 1000,
            mean_block: default_block(),
            seed: 0,
        }
    }
}

fn default_rolling() -> Vec<u32> {
    vec![1, 3, 5, 10]
}

fn default_points() -> usize {
    1000
}

const FAN_QUANTILES: [(&str, f64); 5] = [
    ("p10", 0.1),
    ("p25", 0.25),
    ("p50", 0.5),
    ("p75", 0.75),
    ("p90", 0.9),
];

/// Bar 0, then one bucket per ceil((len - 1) / (max_points - 1)) bars, as
/// (first, last) bar; the last bucket ends on the final bar.
fn buckets(len: usize, max_points: usize) -> Vec<(usize, usize)> {
    let k = (len - 1).div_ceil(max_points.max(2) - 1).max(1);
    let mut out = vec![(0, 0)];
    out.extend((1..len).step_by(k).map(|a| (a, (a + k - 1).min(len - 1))));
    out
}

fn nums(x: impl IntoIterator<Item = f64>) -> Vec<Value> {
    x.into_iter().map(num).collect()
}

fn buy_and_hold(asset: &str) -> Strategy {
    Strategy {
        root: Node::Weights {
            mix: vec![(asset.to_string(), Param::Fixed(1.0))],
        },
        rebalance: Default::default(),
    }
}

/// One run on the window with everything the evaluation view shows, and its
/// time-weighted growth index. Series per bucket: the equity at its last bar,
/// its deepest drawdown, its mean exposure and the one-year volatility at its
/// last bar.
fn run_report(
    s: &Strategy,
    w: &Market,
    costs: &RunCosts,
    spec: &EvalSpec,
    at: &[(usize, usize)],
) -> Result<(Value, Vec<f64>), String> {
    let (res, ledger) = run_full(w, &s.weights(w)?, s.rebalance.clone(), costs)?;
    let dates = &w.dates[w.start..w.window_end()];
    // Returns, drawdowns and volatility of the money's growth, not of the
    // balance: savings and withdrawals would read as gains and losses.
    let flows = res
        .flows
        .iter()
        .any(|x| *x != 0.0)
        .then_some(&res.flows[..]);
    let index = growth_index(&res.equity, flows);
    let eq = &index;
    let dd = drawdown(eq);
    let ex = exposure(&s.weights(w)?, w.asset_keys.len(), w.start, w.window_end());
    let one_year = rolling(eq, dates, 1);
    let windows: Vec<Value> = spec
        .rolling_years
        .iter()
        .filter_map(|y| rolling(eq, dates, *y))
        .map(|r| {
            json!({"years": r.years, "windows": r.windows, "worst": num(r.worst),
                   "median": num(r.median), "best": num(r.best),
                   "share_losing": num(r.share_losing)})
        })
        .collect();
    let mut money: BTreeMap<i32, (f64, f64, f64)> = BTreeMap::new();
    for (t, d) in dates.iter().enumerate() {
        let e = money.entry(d.year).or_default();
        let f = if t == 0 { 0.0 } else { res.flows[t] };
        e.0 += f.max(0.0);
        e.1 -= f.min(0.0);
        e.2 -= res.tax_flows[t];
    }
    let years: Vec<Value> = calendar_years(eq, dates)
        .into_iter()
        .map(|(y, r)| {
            let (paid_in, out, tax) = money.get(&y).copied().unwrap_or_default();
            let sum = ledger.year_summaries.iter().find(|x| x.year == y);
            json!({"year": y, "return": num(r), "tax": num(tax), "paid_in": num(paid_in),
                   "withdrawn": num(out),
                   "realized_gain": sum.map_or(Value::Null, |x| num(x.net_realized_gain + x.private_sale_gain)),
                   "vorabpauschale": sum.map_or(Value::Null, |x| num(x.vorabpauschale)),
                   "allowance_used": sum.map_or(Value::Null, |x| num(x.allowance_used)),
                   "loss_pot": sum.map_or(Value::Null, |x| num(x.loss_carryforward_end))})
        })
        .collect();
    // The latest trades, sales with the gain and tax the ledger booked.
    const MAX_TRADES: usize = 500;
    let trades: Vec<Value> = res
        .trades
        .iter()
        .skip(res.trades.len().saturating_sub(MAX_TRADES))
        .map(|t| {
            let sale = ledger
                .sale_events
                .iter()
                .filter(|e| t.shares < 0.0 && e.date == t.date && ledger.names[e.asset] == w.asset_keys[t.asset]);
            let (gain, tax) = sale.fold((0.0, 0.0), |a, e| (a.0 + e.realized_gain, a.1 + e.tax));
            json!({"date": t.date.to_string(), "asset": w.asset_keys[t.asset], "shares": num(t.shares),
                   "price": num(t.price), "fee": num(t.fee),
                   "gain": if t.shares < 0.0 { num(gain) } else { Value::Null },
                   "tax": if t.shares < 0.0 { num(tax) } else { Value::Null }})
        })
        .collect();
    let bucket_mean = |x: &[f64]| x.iter().sum::<f64>() / x.len() as f64;
    let bars_a_year = periods_per_year(eq.len(), dates).round() as usize;
    let vol = rolling_volatility(eq, dates, bars_a_year);
    let r: Vec<f64> = eq.windows(2).map(|x| x[1] / x[0] - 1.0).collect();
    let (var, cvar) = if r.len() > 1 {
        var_cvar(&r, 0.95)
    } else {
        (f64::NAN, f64::NAN)
    };
    let real = deflate(eq, dates, spec.inflation);
    let span = (dates[dates.len() - 1].days() - dates[0].days()) as f64 / 365.25;
    let real_end = res.liquidation_value / (1.0 + spec.inflation).powf(span);
    let report = json!({
        "equity": nums(at.iter().map(|b| res.equity[b.1])),
        "drawdown": nums(at.iter().map(|b| dd[b.0..=b.1].iter().copied().fold(0.0, f64::min))),
        "exposure": nums(at.iter().map(|b| bucket_mean(&ex[b.0..=b.1]))),
        "liquidation_value": num(res.liquidation_value),
        "total_tax": num(res.total_tax),
        "n_trades": res.n_trades,
        "n_rebalances": res.n_rebalances,
        "metrics": res.net,
        "volatility": num(volatility(eq, dates)),
        "time_in_market": num(bucket_mean(&ex)),
        "best_12m": one_year.as_ref().map_or(Value::Null, |r| num(r.best)),
        "worst_12m": one_year.as_ref().map_or(Value::Null, |r| num(r.worst)),
        "years": years,
        "rolling": windows,
        "trades": trades,
        "trades_total": res.trades.len(),
        "var_95": num(var),
        "cvar_95": num(cvar),
        "rolling_vol": nums(at.iter().map(|b| vol[b.1])),
        "real": {"liquidation_value": num(real_end),
                 "cagr": num((real[real.len() - 1] / real[0]).powf(1.0 / span) - 1.0)},
    });
    Ok((report, index))
}

/// Percentiles over `fan.paths` possible futures of `fan.years` after the
/// window's last bar (`bootstrap::resampled_future`; every strategy runs on
/// the same draws). The last given Basiszins holds for later years, else
/// no Vorabpauschale would be due in the future.
fn fan_report(
    strategies: &[&Strategy],
    w: &Market,
    run: &RunSpec,
    fan: &FanSpec,
    max_points: usize,
) -> Result<Value, String> {
    let returns = w.window_end() - w.start - 1;
    if returns == 0 || fan.paths == 0 || fan.years == 0 {
        return Err("fan: needs a window of two bars or more, paths > 0 and years > 0".into());
    }
    let last = w.dates[w.window_end() - 1];
    let until = (0..fan.years).fold(last, |d, _| d.plus_one_year());
    let dates: Vec<Date> = std::iter::once(last)
        .chain(future_dates(w).take_while(|d| *d <= until))
        .collect();
    let horizon = dates.len() - 1;
    let mut tax_spec = run.tax.clone();
    if let Some((&y, &b)) = tax_spec.basiszins.last_key_value() {
        tax_spec
            .basiszins
            .extend((y + 1..=until.year).map(|y| (y, b)));
    }
    let tax = ledger(w, &tax_spec)?;
    let costs = costs(run, &tax);
    let at: Vec<usize> = buckets(horizon + 1, max_points)
        .into_iter()
        .map(|b| b.1)
        .collect();
    let mut rng = Rng::new(fan.seed);
    let mut equity = vec![Vec::with_capacity(fan.paths); strategies.len()];
    let mut liquidation = vec![Vec::with_capacity(fan.paths); strategies.len()];
    for _ in 0..fan.paths {
        let idx = common_draw(w, horizon, fan.mean_block, &mut rng);
        let future = resampled_future(w, &idx);
        for (k, s) in strategies.iter().enumerate() {
            let res = run_strategy(s, &future, &costs)?;
            equity[k].push(at.iter().map(|t| res.equity[*t]).collect::<Vec<_>>());
            liquidation[k].push(vec![res.liquidation_value]);
        }
    }
    let qs = FAN_QUANTILES.map(|q| q.1);
    let named = |q: Vec<Vec<f64>>, f: &dyn Fn(Vec<f64>) -> Value| {
        FAN_QUANTILES
            .iter()
            .zip(q)
            .map(|((name, _), v)| (name.to_string(), f(v)))
            .collect::<serde_json::Map<_, _>>()
    };
    let all: Vec<usize> = (0..at.len()).collect();
    let per: Vec<Value> = (0..strategies.len())
        .map(|k| {
            json!({
                "equity": named(path_quantiles(&equity[k], &all, &qs), &|v| Value::Array(nums(v))),
                "liquidation_value": named(path_quantiles(&liquidation[k], &[0], &qs), &|v| num(v[0])),
            })
        })
        .collect();
    Ok(json!({
        "paths": fan.paths,
        "dates": at.iter().map(|t| dates[*t].to_string()).collect::<Vec<_>>(),
        "years": nums(at.iter().map(|t| (dates[*t].days() - last.days()) as f64 / 365.25)),
        "strategy": per[0],
        "benchmark": per[1],
    }))
}

/// `backtest` of the strategy and of buy-and-hold `spec.benchmark`, each
/// with drawdown, exposure, calendar years, rolling windows, volatility and
/// best/worst 12 months, plus the fan of possible futures when asked for.
pub fn evaluate(m: &Market, strategy: &str, run: &str, spec: &str) -> Result<String, String> {
    let s: Strategy = parse("strategy", strategy)?;
    let run: RunSpec = parse("run", run)?;
    let spec: EvalSpec = parse("spec", spec)?;
    let bench = buy_and_hold(&spec.benchmark);
    bench.check(m)?;
    let w = window(m, &run);
    let tax = ledger(m, &run.tax)?;
    let costs = costs(&run, &tax);
    let bars = w.window_end() - w.start;
    let at = buckets(bars, spec.max_points);
    let (strategy, r) = run_report(&s, &w, &costs, &spec, &at)?;
    let (benchmark, b) = run_report(&bench, &w, &costs, &spec, &at)?;
    let ret = |x: &[f64]| {
        x.windows(2)
            .map(|p| p[1] / p[0] - 1.0)
            .collect::<Vec<f64>>()
    };
    let (r, b) = (ret(&r), ret(&b));
    let bpy = periods_per_year(bars, &w.dates[w.start..w.window_end()]);
    let relative = if r.len() > 1 {
        let (beta, alpha) = beta_alpha(&r, &b, bpy);
        json!({"beta": num(beta), "alpha": num(alpha),
               "tracking_error": num(tracking_error(&r, &b, bpy)),
               "information_ratio": num(information_ratio(&r, &b, bpy))})
    } else {
        Value::Null
    };
    let fan = match &spec.fan {
        Some(f) => fan_report(
            &[&s, &bench],
            &only(&w, &named_assets(&w, &[&s, &bench])),
            &run,
            f,
            spec.max_points,
        )?,
        None => Value::Null,
    };
    Ok(json!({
        "bars": bars,
        "dates": at.iter().map(|b| w.dates[w.start + b.1].to_string()).collect::<Vec<_>>(),
        "strategy": strategy,
        "benchmark": benchmark,
        "relative": relative,
        "inflation": spec.inflation,
        "fan": fan,
    })
    .to_string())
}

fn fitness_json(f: &[Fitness]) -> String {
    let rows: Vec<Value> = f
        .iter()
        .map(|f| json!({"objectives": f.objectives.iter().map(|x| num(*x)).collect::<Vec<_>>(), "sharpe": num(f.sharpe),
                        "resampled": f.resampled.map(num), "members": f.members.iter().map(|x| num(*x)).collect::<Vec<_>>()}))
        .collect();
    Value::Array(rows).to_string()
}

fn fitness_from_json(s: &str) -> Result<Vec<Fitness>, String> {
    #[derive(Deserialize)]
    struct Row {
        objectives: Vec<Option<f64>>,
        sharpe: Option<f64>,
        #[serde(default)]
        resampled: Option<f64>,
        #[serde(default)]
        members: Vec<Option<f64>>,
    }
    let rows: Vec<Row> = parse("fitness", s)?;
    Ok(rows
        .into_iter()
        .map(|r| Fitness {
            objectives: r
                .objectives
                .into_iter()
                .map(|x| x.unwrap_or(f64::NAN))
                .collect(),
            sharpe: r.sharpe.unwrap_or(f64::NAN),
            resampled: r.resampled,
            members: r
                .members
                .into_iter()
                .map(|x| x.unwrap_or(f64::NAN))
                .collect(),
        })
        .collect())
}

/// What a worker needs to score trees for one GP run: the training window,
/// the ledger and the training set, built once per run.
pub struct GpEval {
    spec: GpSpec,
    train: Market,
    tax: TaxLedger,
    training: TrainingSet,
}

impl GpEval {
    pub fn new(m: &Market, spec: &str) -> Result<GpEval, String> {
        let spec: GpSpec = parse("gp", spec)?;
        let (w, train) = gp_windows(m, &spec, &[]);
        if train.window_end() < train.start + 2 {
            return Err(
                "the window is too short: the last 20% (at least 3 years) are held out".into(),
            );
        }
        if let Some(t) = &spec.template {
            t.check(&train)?;
        }
        let tax = ledger(m, &spec.run.tax)?;
        let training = training_set(&w, &spec.bench);
        Ok(GpEval {
            spec,
            train,
            tax,
            training,
        })
    }

    /// Fitness of `strategies` (a JSON array): a worker's slice of `pending`.
    pub fn evaluate(&mut self, strategies: &str) -> Result<String, String> {
        let pop: Vec<Strategy> = parse("strategies", strategies)?;
        let cfg = gp_config(&self.spec, &self.tax, std::mem::take(&mut self.training));
        let fit = evaluate_range(&pop, 0..pop.len(), &self.train, &cfg);
        self.training = cfg.training;
        Ok(fitness_json(&fit))
    }
}

pub fn gp_new(spec: &str) -> Result<GpState, String> {
    let spec: GpSpec = parse("gp", spec)?;
    GpState::new(
        spec.grammar.clone(),
        spec.template.as_ref(),
        spec.population,
        spec.generations,
        spec.seed,
        search_options(&spec),
    )
}

pub fn gp_pending(state: &GpState) -> String {
    serde_json::to_string(&state.pending()).unwrap()
}

/// Told the fitness of `pending()`: the round's stats, its stage, per tuned
/// shape the trials asked of its budget and whether its region is stable,
/// the shapes first seen this round (id and numbers), the archive points
/// added this round (shape id, values, normalised, score, drawdown, Sharpe,
/// the score per training member, the tree), the robust score of every
/// archive point so far, and the regions (`gp_regions`).
pub fn gp_tell(state: &mut GpState, fitness: &str) -> Result<String, String> {
    let (before, shapes_before) = (state.archive().len(), state.archive().n_shapes());
    state.tell(fitness_from_json(fitness)?)?;
    let h = state.history().last().unwrap();
    let a = state.archive();
    let shapes_new: Vec<Value> = (shapes_before..a.n_shapes())
        .map(|id| json!({"id": id, "numbers": numbers_json(state, &a.points()[a.of_shape(id)[0]].strategy)}))
        .collect();
    let delta: Vec<Value> = a.points()[before..]
        .iter()
        .map(|p| {
            json!({"shape": p.shape, "values": nums(p.values.iter().copied()),
                   "norm": nums(p.norm.iter().copied()), "score": num(p.score), "dd": num(p.dd),
                   "sharpe": num(p.sharpe), "members": nums(p.members.iter().copied()),
                   "strategy": p.strategy})
        })
        .collect();
    let stage2: Vec<Value> = state
        .stage2()
        .into_iter()
        .map(|(shape, asked, budget, stable)| {
            json!({"shape": a.shape_id(&shape), "trials": asked, "budget": budget, "stable": stable})
        })
        .collect();
    Ok(
        json!({"generation": h.generation, "best": num(h.best), "front_size": h.front_size,
              "evaluated": h.evaluated, "jittered": h.jittered, "stage": h.stage,
              "done": state.done(), "stage2": stage2, "shapes_new": shapes_new,
              "archive_delta": delta, "robust": nums(a.points().iter().map(|p| p.robust())),
              "regions": regions_value(state)})
        .to_string(),
    )
}

fn numbers_json(state: &GpState, s: &Strategy) -> Vec<Value> {
    state
        .numbers(s)
        .iter()
        .map(|n| json!({"path": n.id(), "name": n.name(s), "min": n.lo, "max": n.hi, "int": n.int}))
        .collect()
}

fn regions_value(state: &GpState) -> Value {
    let a = state.archive();
    Value::Array(
        state
            .regions()
            .into_iter()
            .map(|r| {
                let id = a.shape_id(&r.shape);
                let example = &a.points()[a.of_shape(id.unwrap_or(0))[0]].strategy;
                let comps = |cs: &[Region]| -> Vec<Value> {
                    cs.iter()
                        .map(|c| {
                            let intervals: Vec<Value> = r
                                .numbers
                                .iter()
                                .zip(&c.intervals)
                                .map(|(n, (lo, hi))| json!({"path": n.id(), "lo": lo, "hi": hi}))
                                .collect();
                            let limits: Vec<Value> = c
                                .limits
                                .iter()
                                .map(|l| match l {
                                    Some(Limit::Low) => json!("low"),
                                    Some(Limit::High) => json!("high"),
                                    None => Value::Null,
                                })
                                .collect();
                            json!({"intervals": intervals, "limits": limits, "size": c.size,
                                   "centre": c.centre, "robust": num(c.robust),
                                   "score": num(c.score), "dd": num(c.dd),
                                   "eras": nums(c.eras.iter().copied()), "every_era": c.every_era})
                        })
                        .collect()
                };
                json!({"shape": id, "numbers": numbers_json(state, example),
                       "components": comps(&r.components), "every_era": comps(&r.every_era),
                       "trials": r.trials, "best_robust": num(r.best_robust), "tuned": r.tuned,
                       "stable": r.stable, "delta": num(r.delta), "radius": num(r.radius),
                       "eras": r.eras, "era_delta": nums(r.era_delta.iter().copied()),
                       "era_best": nums(r.era_best.iter().copied()),
                       "era_slack": num(r.era_slack)})
            })
            .collect(),
    )
}

/// Per shape (most robust first): its numbers, the regions (components of
/// points within `delta` of the best robust score: per number the interval
/// and whether it reaches the range's edge, the size, the centre tree and
/// its robust score, score, drawdown and robust score per era), trials,
/// whether it was tuned in stage 2 and whether its region is stable, the
/// depth and radius, the eras (member indices) with their depth and best,
/// and `every_era`: the components within depth overall and in every era.
/// The suggested rule is the first component's centre of the first shape.
pub fn gp_regions(state: &GpState) -> String {
    regions_value(state).to_string()
}

/// One number of `strategy` at a time over `steps` values of its range
/// and its own value (`GpState::sweep`): `{shape, numbers, values,
/// trials: [{number, value, strategy}]}`, or null when no evaluated tree has its shape. The page
/// scores the trials with `GpEval` (they are a check of one rule, not part
/// of the search: not in the archive, not counted as trials).
pub fn gp_sweep(state: &GpState, strategy: &str, steps: usize) -> Result<String, String> {
    let s: Strategy = parse("strategy", strategy)?;
    let Some((shape, numbers, trials)) = state.sweep(&s, steps.clamp(2, 41)) else {
        return Ok("null".into());
    };
    let names: Vec<Value> = numbers
        .iter()
        .map(
            |n| json!({"path": n.id(), "name": n.name(&s), "min": n.lo, "max": n.hi, "int": n.int}),
        )
        .collect();
    let trials: Vec<Value> = trials
        .iter()
        .map(|(j, v, t)| json!({"number": j, "value": num(*v), "strategy": t}))
        .collect();
    let values = quantifynance_search::gp::Template::values(&s, &numbers);
    Ok(
        json!({"shape": shape, "numbers": names, "values": nums(values), "trials": trials})
            .to_string(),
    )
}

/// Where `strategy` lies in the search's archive (`GpState::locate`), or
/// null when no evaluated tree has its shape.
pub fn gp_locate(state: &GpState, strategy: &str) -> Result<String, String> {
    let s: Strategy = parse("strategy", strategy)?;
    let Some(l) = state.locate(&s) else {
        return Ok("null".into());
    };
    let a = state.archive();
    let names: Vec<Value> = l
        .numbers
        .iter()
        .map(
            |n| json!({"path": n.id(), "name": n.name(&s), "min": n.lo, "max": n.hi, "int": n.int}),
        )
        .collect();
    let region = l.region.map(|(index, inside, outside)| {
        json!({"index": index, "inside": inside,
               "outside": outside.iter().map(|&j| l.numbers[j].id()).collect::<Vec<_>>()})
    });
    Ok(json!({"shape": a.shape_id(&l.shape), "numbers": names, "values": nums(l.values.iter().copied()),
              "neighbours": l.neighbours, "robust": l.robust.map(num),
              "eras": nums(l.eras.iter().copied()), "rank": l.rank.map(num),
              "score": l.score.map(num), "region": region})
    .to_string())
}

/// Names of the training set's historical members (the score's runs, in
/// the order of `members`) and the count of resampled ones after them.
pub fn gp_training(m: &Market, spec: &str) -> Result<String, String> {
    let spec: GpSpec = parse("gp", spec)?;
    let (w, _) = gp_windows(m, &spec, &[]);
    let set = training_set(&w, &spec.bench);
    Ok(json!({"labels": set.labels, "resampled": set.resampled.len()}).to_string())
}

/// The Pareto front (strategies with their objectives), the best tree, its
/// deflated Sharpe over all evaluated trees and `earlier_sharpes`, this
/// search's trial Sharpes, the first holdout date, and over trees of every
/// generation on the training window the PBO (16 blocks) and the SPA
/// p-value against buy and hold of the bench's benchmark (else the
/// search's first asset).
pub fn gp_result(state: &GpState, m: &Market, spec: &str) -> Result<String, String> {
    let spec: GpSpec = parse("gp", spec)?;
    let (_, train) = gp_windows(m, &spec, &[]);
    let tax = ledger(m, &spec.run.tax)?;
    let cfg = gp_config(&spec, &tax, TrainingSet::default());
    let mut res = state.result(&train, &cfg)?;
    if !spec.earlier_sharpes.is_empty() {
        let best = run_strategy(&res.best.strategy, &train, &cfg.costs)?;
        let (s, e) = (train.start, train.window_end());
        let all = [&spec.earlier_sharpes[..], state.sharpes()].concat();
        res.deflated_sharpe = deflated_sharpe_of_equity(
            &best.equity,
            &train.dates[s..e],
            train.cash_rate.as_ref().map(|r| &r[s..e]),
            &all,
        );
    }
    let asset = spec
        .bench
        .benchmark
        .clone()
        .or_else(|| spec.grammar.assets.first().cloned())
        .unwrap_or_else(|| m.asset_keys[0].clone());
    let base = run_strategy(&buy_and_hold(&asset), &train, &cfg.costs)?;
    let flows = base
        .flows
        .iter()
        .any(|x| *x != 0.0)
        .then_some(&base.flows[..]);
    let b: Vec<f64> = growth_index(&base.equity, flows)
        .windows(2)
        .map(|w| w[1] / w[0] - 1.0)
        .collect();
    let excess: Vec<Vec<f64>> = res
        .returns
        .iter()
        .map(|r| {
            r.iter()
                .zip(&b)
                .map(|(x, y)| x.ln_1p() - y.ln_1p())
                .collect()
        })
        .collect();
    let mut rng = Rng::new(spec.seed);
    let spa = spa_pvalue(&excess, 200, spec.bench.mean_block, &mut rng);
    let perf = match spec.objective {
        Objective::Sharpe => Perf::Sharpe,
        _ => Perf::Growth,
    };
    let front: Vec<Value> = res
        .front
        .iter()
        .map(|i| {
            json!({"strategy": i.strategy,
                   "objectives": i.fitness.objectives.iter().map(|x| num(*x)).collect::<Vec<_>>(),
                   "sharpe": num(i.fitness.sharpe)})
        })
        .collect();
    Ok(json!({"front": front, "best": res.best.strategy, "deflated_sharpe": num(res.deflated_sharpe),
              "n_evaluated": res.n_evaluated, "split": train.dates.get(train.window_end()).map(|d| d.to_string()),
              "training_runs": training_set(&window(m, &spec.run), &spec.bench).len(),
              "regions": regions_value(state),
              "pbo": num(pbo(&res.returns, 16, perf)), "spa_pvalue": num(spa), "overfit_trials": res.returns.len(),
              "sharpes": state.sharpes()})
    .to_string())
}

/// `run_bench` of the strategy on the run's window; `spec` is a
/// `BenchSpec` plus `objective` (default cagr). The last Basiszins holds for
/// the synthetic years after the window.
pub fn bench(m: &Market, strategy: &str, run: &str, spec: &str) -> Result<String, String> {
    let s: Strategy = parse("strategy", strategy)?;
    let run: RunSpec = parse("run", run)?;
    let mut raw: serde_json::Map<String, Value> = parse("spec", spec)?;
    let objective: Objective = match raw.remove("objective") {
        Some(v) => serde_json::from_value(v).map_err(|e| format!("objective: {e}"))?,
        None => Objective::Cagr,
    };
    let spec: BenchSpec =
        serde_json::from_value(Value::Object(raw)).map_err(|e| format!("spec: {e}"))?;
    let w = window(m, &run);
    let mut keep = named_assets(&w, &[&s]);
    keep.insert(
        spec.benchmark
            .clone()
            .unwrap_or_else(|| w.asset_keys[0].clone()),
    );
    let w = only(&w, &keep);
    let report = run_bench(
        &s,
        &w,
        &costs(&run, &future_ledger(&w, &run, &spec)?),
        &spec,
        objective,
    )?;
    Ok(serde_json::to_string(&report).unwrap())
}

/// The run's ledger with the last Basiszins carried over the synthetic years.
fn future_ledger(w: &Market, run: &RunSpec, spec: &BenchSpec) -> Result<TaxLedger, String> {
    let years = spec.synthetic.iter().map(|s| s.years()).max().unwrap_or(0);
    let last = w.dates[w.window_end().max(1) - 1].year + years as i32;
    let mut tax = run.tax.clone();
    if let Some((&y, &b)) = tax.basiszins.last_key_value() {
        tax.basiszins.extend((y + 1..=last).map(|y| (y, b)));
    }
    ledger(w, &tax)
}

/// Test the search itself by combinatorial purged cross-validation of the
/// training part (`cpcv`: groups, test_groups, embargo): split `only` reruns
/// the search on its training blocks (on their training set) and its best
/// tree on its test blocks. One split per call, so the tab can run them on
/// several workers; the rows go to `gp_cpcv_paths`.
pub fn gp_cpcv_split(m: &Market, spec: &str, cpcv: &str, only: usize) -> Result<String, String> {
    let spec: GpSpec = parse("gp", spec)?;
    let c: Cpcv = parse("cpcv", cpcv)?;
    let (_, train) = gp_windows(m, &spec, &[]);
    let tax = ledger(m, &spec.run.tax)?;
    let cfg = gp_config(&spec, &tax, TrainingSet::default());
    let row = cpcv::split(&train, &c, &cfg, Some(&spec.bench), only)?;
    Ok(serde_json::to_string(&row).unwrap())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NamedRule {
    name: String,
    strategy: Strategy,
}

/// The complete out-of-sample histories of the splits (all of them, in
/// order), next to buy and hold of every grammar asset and the `extra` rules
/// ([{name, strategy}], e.g. the pinned ones), each one plain run.
pub fn gp_cpcv_paths(
    m: &Market,
    spec: &str,
    cpcv: &str,
    splits: &str,
    extra: &str,
) -> Result<String, String> {
    let spec: GpSpec = parse("gp", spec)?;
    let c: Cpcv = parse("cpcv", cpcv)?;
    let done: Vec<CpcvSplit> = parse("splits", splits)?;
    let extra = parse::<Vec<NamedRule>>("extra", extra)?;
    let named: Vec<&Strategy> = extra.iter().map(|r| &r.strategy).collect();
    let (_, train) = gp_windows(m, &spec, &named);
    let tax = ledger(m, &spec.run.tax)?;
    let cfg = gp_config(&spec, &tax, TrainingSet::default());
    let benchmarks: Vec<(String, Strategy)> = spec
        .grammar
        .assets
        .iter()
        .map(|a| (format!("Buy and hold {a}"), buy_and_hold(a)))
        .chain(extra.into_iter().map(|r| (r.name, r.strategy)))
        .collect();
    let paths = cpcv::paths(&train, &c, &done, &benchmarks, &cfg.costs)?;
    let (s, e) = (train.start, train.window_end());
    Ok(json!({"from": train.dates[s].to_string(), "to": train.dates[e - 1].to_string(),
              "paths": paths, "splits": done.iter().map(|d| json!({"split": d.split, "test": d.test,
              "best": d.best, "train_score": num(d.train_score), "n_evaluated": d.n_evaluated})).collect::<Vec<_>>()})
    .to_string())
}

/// Broker CSV ("trade_republic" or "generic") -> positions, open lots,
/// broker-vs-model tax per year and the securities table (guessed, with the
/// user's `tax_types` overrides: security -> tax type name), valued at
/// `prices` (security -> [[date, close], ...] ascending) where given, else
/// at the last trade price.
pub fn depot_report(
    csv: &str,
    format: &str,
    as_of: &str,
    basiszins: &str,
    allowance: f64,
    tax_types: &str,
    prices: &str,
) -> Result<String, String> {
    let tx = match format {
        "trade_republic" => read_trade_republic(csv, "DEFAULT")?,
        "generic" => read_generic(csv)?,
        f => return Err(format!("unknown format {f:?}")),
    };
    let as_of: Date = as_of.parse()?;
    let basiszins: BTreeMap<i32, f64> = parse("basiszins", basiszins)?;
    let overrides: BTreeMap<String, String> = parse("tax_types", tax_types)?;
    let quotes: Prices = if prices.is_empty() {
        Prices::new()
    } else {
        parse("prices", prices)?
    };
    let mut securities = guess_securities(&tx);
    for s in securities.iter_mut() {
        if let Some(t) = overrides.get(&s.security) {
            s.tax_type = t.clone();
            s.note = "set by you".into();
        }
    }
    let book = replay(
        &tx,
        &asset_types(&securities)?,
        basiszins,
        &quotes,
        as_of,
        allowance,
        0.42 * 1.055,
    )?;
    Ok(json!({
        "as_of": book.as_of.to_string(),
        "cash": book.cash,
        "positions": book.positions,
        "lots": book.lots,
        "tax_check": book.tax_check,
        "securities": securities,
        "transactions": tx,
        "priced": quotes.keys().collect::<Vec<_>>(),
    })
    .to_string())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LeverInput {
    dates: Vec<Date>,
    index: Vec<Option<f64>>,
    rate: Vec<f64>,
    #[serde(default)]
    real: Option<Vec<Option<f64>>>,
    spec: LeverArgs,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LeverArgs {
    factor: f64,
    currency: LeverCurrency,
    ter: f64,
    /// Used without a real fund (or with too short an overlap to fit).
    #[serde(default)]
    gap: f64,
}

/// A leveraged fund from its 1x index (`null` = no price), aligned on
/// `dates` with the financing rate and, optionally, the real ETF. With the
/// real ETF the gap is fitted on the overlap, the projection carries it and
/// is spliced onto the ETF. -> {prices (traded), projected, fit | null};
/// prices stay in the lever currency.
pub fn leverage(input: &str) -> Result<String, String> {
    let i: LeverInput = parse("leverage", input)?;
    let nan = |v: &[Option<f64>]| {
        v.iter()
            .map(|x| x.unwrap_or(f64::NAN))
            .collect::<Vec<f64>>()
    };
    let index = nan(&i.index);
    let mut spec = quantifynance_core::leverage::LeverSpec {
        factor: i.spec.factor,
        currency: i.spec.currency,
        ter: i.spec.ter,
        gap: 0.0,
    };
    let real = i.real.as_deref().map(nan);
    let fit = match &real {
        Some(real) => fit_gap(
            &i.dates,
            &project(&i.dates, &index, &i.rate, None, &spec)?,
            real,
        ),
        None => None,
    };
    spec.gap = fit.as_ref().map_or(i.spec.gap, |f| f.gap);
    let projected = project(&i.dates, &index, &i.rate, None, &spec)?;
    let prices = real
        .as_deref()
        .map_or(projected.clone(), |r| splice(&projected, r));
    Ok(json!({
        "prices": nums(prices),
        "projected": nums(projected),
        "fit": fit,
    })
    .to_string())
}

/// Signals of an asset from another one's prices (`{"world_2x": "world"}`:
/// rules on world_2x read the 1x index); `{}` clears them.
pub fn set_signals(m: &mut Market, map: &str) -> Result<(), String> {
    let map: BTreeMap<String, String> = parse("signals", map)?;
    if map.is_empty() {
        m.signal_prices = None;
        return Ok(());
    }
    let col = |k: &str| {
        m.asset_keys
            .iter()
            .position(|a| a == k)
            .ok_or_else(|| format!("signals: {k:?} is not in the data"))
    };
    let n = m.asset_keys.len();
    let mut s = m.prices.clone();
    for (asset, from) in &map {
        let (a, f) = (col(asset)?, col(from)?);
        for t in 0..m.dates.len() {
            s[t * n + a] = m.prices[t * n + f];
        }
    }
    m.signal_prices = Some(s);
    Ok(())
}

// --- forward plans ------------------------------------------------------------

/// A plan's market: the loaded series of `assets` from `sample_start` on (the
/// common weekdays), a cash book of
/// `capital` on the last day, and `paths` futures of `years` drawn by the
/// stationary bootstrap (or every `rolling_step` bars of the real history).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanSpec {
    pub capital: f64,
    pub years: u32,
    pub assets: Vec<String>,
    #[serde(default = "default_paths")]
    pub paths: usize,
    #[serde(default = "default_plan_block")]
    pub mean_block: f64,
    #[serde(default)]
    pub seed: u64,
    #[serde(default)]
    pub scenario: Scenario,
    /// Today's yield per bond asset, for the "neutral" scenario.
    #[serde(default)]
    pub bond_yields: BTreeMap<String, f64>,
    /// Leveraged assets: in a shifted scenario each moves with its index
    /// (L x the index's shift) instead of by its own asset class.
    #[serde(default)]
    pub levered: BTreeMap<String, Levered>,
    /// Financing rate per leveraged asset: it borrows at today's rate in a
    /// shifted scenario (absent: at the sample's).
    #[serde(default)]
    pub financing: BTreeMap<String, Rates>,
    #[serde(default)]
    pub rolling_step: Option<usize>,
    #[serde(default)]
    pub sample_start: Option<Date>,
    /// Held over the horizon; default the series' last cash rate (else 0).
    #[serde(default)]
    pub cash_rate: Option<f64>,
    #[serde(default = "default_bps")]
    pub cost_bps: f64,
    #[serde(default)]
    pub tax: TaxSpec,
    /// A crisis of the history (by its peak, from `info().crises`) put into
    /// every future from the month `at` on (None: from the start).
    #[serde(default)]
    pub crisis: Option<CrisisAt>,
    /// A depot to start from (its lots on `assets`, with their cost so their
    /// gains are taxed when sold); `capital` is then the cash beside it.
    #[serde(default)]
    pub lots: Vec<StartLot>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrisisAt {
    pub peak: Date,
    #[serde(default)]
    pub at: Option<String>,
}

/// Drawdowns deeper than 20 % of the first equity asset (else the first) in
/// the universe's returns, as (its bars of the returns, the crisis).
fn plan_crises(uni: &Universe, spec: &PlanSpec) -> Vec<(Range<usize>, Value)> {
    let class = |a: &String| class_of(spec.tax.assets.get(a).map_or("equity_fund", String::as_str));
    let Some(col) = spec
        .assets
        .iter()
        .find(|a| class(a) == AssetClass::Equity)
        .or(spec.assets.first())
    else {
        return Vec::new();
    };
    let Some(r) = uni.returns.data.get(col) else {
        return Vec::new();
    };
    let dates = &uni.returns.dates;
    // p[t]: the index after the returns before bar t
    let mut p = vec![1.0];
    for x in r.iter().take(r.len().saturating_sub(1)) {
        p.push(p[p.len() - 1] * (1.0 + if x.is_nan() { 0.0 } else { *x }));
    }
    crisis_windows(&p, dates, 0.2)
        .into_iter()
        .map(|c| {
            let end = c.recovery.unwrap_or(r.len()).min(r.len());
            let v = json!({"name": c.name, "asset": col, "peak": dates[c.peak].to_string(), "trough": dates[c.trough].to_string(),
                           "recovery": c.recovery.map(|t| dates[t].to_string()), "depth": num(c.depth)});
            (c.peak..end, v)
        })
        .collect()
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Levered {
    /// The loaded asset that is its 1x index.
    pub index: String,
    pub factor: f64,
}

fn default_paths() -> usize {
    300
}

fn default_plan_block() -> f64 {
    250.0
}

/// The asset class a plan's "neutral" scenario uses, from the tax type.
fn class_of(tax_type: &str) -> AssetClass {
    match tax_type {
        "crypto" => AssetClass::Crypto,
        "gold_etc" => AssetClass::Gold,
        "bond_fund" => AssetClass::Bond,
        _ => AssetClass::Equity,
    }
}

/// Book, universe and futures of one `PlanSpec`, built once per worker with
/// the prices of its own paths only (`fut.paths[k]` is path `first + k`;
/// every path's window is drawn, so the draws depend only on the seed).
pub struct PlanSetup {
    book: Book,
    uni: Universe,
    fut: Futures,
    first: usize,
    crises: Vec<Value>,
}

impl PlanSetup {
    pub fn new(m: &Market, spec: &str, keep: Range<usize>) -> Result<PlanSetup, String> {
        let spec: PlanSpec = parse("plan", spec)?;
        if spec.assets.is_empty() || spec.years == 0 || spec.capital < 0.0 {
            return Err("plan: needs assets, years > 0 and a capital >= 0".into());
        }
        let mut registry = Registry::new();
        let mut data = Vec::new();
        let column = |a: &str| -> Result<Vec<f64>, String> {
            let i = m
                .asset_keys
                .iter()
                .position(|k| k == a)
                .ok_or_else(|| format!("{a} is not in the loaded data"))?;
            let n = m.asset_keys.len();
            Ok((0..m.dates.len()).map(|t| m.prices[t * n + i]).collect())
        };
        for a in &spec.assets {
            let name = spec
                .tax
                .assets
                .get(a)
                .map(String::as_str)
                .unwrap_or("equity_fund");
            let tax_type = asset_tax(&spec.tax, name, a)?;
            registry.insert(
                a.clone(),
                SourceMeta {
                    asset_class: class_of(name),
                    leverage: spec.levered.get(a).map_or(1.0, |l| l.factor),
                    cost_bps: spec.cost_bps,
                    tax_type,
                    underlying: spec.levered.get(a).map(|l| l.index.clone()),
                },
            );
            data.push(column(a)?);
        }
        let mut columns = spec.assets.clone();
        for l in spec.levered.values() {
            if !columns.contains(&l.index) {
                data.push(column(&l.index)?);
                columns.push(l.index.clone());
            }
        }
        let frame = Frame {
            dates: m.dates.clone(),
            columns,
            data,
        };
        let as_of = m.dates[m.dates.len() - 1];
        let mut tax_spec = spec.tax.clone();
        if let Some((&y, &b)) = tax_spec.basiszins.last_key_value() {
            let until = as_of.year + spec.years as i32;
            tax_spec.basiszins.extend((y + 1..=until).map(|y| (y, b)));
        }
        let mut ledger = ledger_for(
            if spec.lots.is_empty() {
                &[]
            } else {
                &spec.assets
            },
            &tax_spec,
        )?;
        for lot in &spec.lots {
            let a = ledger.index_of(&lot.asset).ok_or_else(|| {
                format!(
                    "plan: the depot holds {}, not among the plan's assets",
                    lot.asset
                )
            })?;
            if !(lot.value > 0.0 && lot.cost >= 0.0) {
                return Err(format!(
                    "plan: a lot of {} needs a positive value",
                    lot.asset
                ));
            }
            // Every column starts at price 100 (`build_universe`).
            let shares = lot.value / 100.0;
            ledger.lots[a].push(Lot {
                shares,
                cost_ps: lot.cost / shares,
                vorab_ps: 0.0,
                bought: lot.bought.min(as_of),
            });
        }
        for l in ledger.lots.iter_mut() {
            l.sort_by_key(|x| x.bought);
        }
        ledger.mark(as_of, &[]);
        let book = Book {
            as_of,
            cash: spec.capital,
            ledger,
            lots: Vec::new(),
            positions: Vec::new(),
            tax_check: Vec::new(),
            prices_now: BTreeMap::new(),
        };
        let uni = build_universe(
            &book,
            &[],
            &spec.assets,
            &registry,
            &frame,
            None,
            spec.sample_start,
        )?;
        let cash_rate = spec.cash_rate.unwrap_or_else(|| {
            m.cash_rate
                .as_ref()
                .and_then(|r| r.iter().rev().find(|x| x.is_finite()).copied())
                .unwrap_or(0.0)
        });
        let fspec = FuturesSpec {
            years: spec.years,
            scenario: spec.scenario.clone(),
            periods: None,
            bond_yields: spec.bond_yields.clone(),
            financing: spec.financing.clone(),
            cash_rate,
            cost_bps: Some(Cost::One(spec.cost_bps)),
            ..FuturesSpec::default()
        };
        let horizon = future_plan_dates(as_of, spec.years).len() - 1;
        let n_r = uni.returns.dates.len();
        let mut rng = Rng::new(spec.seed);
        let windows: Vec<Vec<usize>> = (0..spec.paths)
            .map(|_| stationary_bootstrap_draw(n_r, horizon, spec.mean_block, &mut rng))
            .enumerate()
            .filter(|(k, _)| keep.contains(k))
            .map(|(_, w)| w)
            .collect();
        let crises = plan_crises(&uni, &spec);
        let windows = match &spec.crisis {
            None => windows,
            Some(c) => {
                if spec.rolling_step.is_some() {
                    return Err(
                        "plan: a crisis needs resampled futures, not rolling windows".into(),
                    );
                }
                let peak = c.peak.to_string();
                let (block, _) =
                    crises
                        .iter()
                        .find(|(_, v)| v["peak"] == peak)
                        .ok_or_else(|| {
                            format!(
                                "plan: no crisis with its peak on {peak}; found: {:?}",
                                crises
                                    .iter()
                                    .map(|(_, v)| v["peak"].clone())
                                    .collect::<Vec<_>>()
                            )
                        })?;
                let dates = future_plan_dates(as_of, spec.years);
                let at = match &c.at {
                    None => 0,
                    Some(m) => {
                        let d: Date = format!("{}-01", m.get(..7).unwrap_or(m)).parse()?;
                        dates.iter().position(|x| *x >= d).unwrap_or(dates.len())
                    }
                };
                windows
                    .iter()
                    .map(|w| splice_window(w, at, block.clone()))
                    .collect()
            }
        };
        let draw = match spec.rolling_step {
            Some(step) => Draw::Rolling { step },
            None => Draw::Windows(&windows),
        };
        let mut fut = plan_futures(&book, &uni, &fspec, draw)?;
        if spec.rolling_step.is_some() {
            fut.paths = std::mem::take(&mut fut.paths)
                .into_iter()
                .enumerate()
                .filter(|(k, _)| keep.contains(k))
                .map(|(_, p)| p)
                .collect();
        } else {
            fut.info.n_paths = spec.paths;
        }
        Ok(PlanSetup {
            book,
            uni,
            fut,
            first: keep.start,
            crises: crises.into_iter().map(|(_, v)| v).collect(),
        })
    }

    /// Whether the prices of paths from..to are built here.
    pub fn holds(&self, from: usize, to: usize) -> bool {
        let to = to.min(self.fut.info.n_paths).max(from);
        self.first <= from && to <= self.first + self.fut.paths.len()
    }

    /// Start value, horizon, paths, the sample and the curve dates (each
    /// month start and the last day).
    pub fn info(&self) -> String {
        let f = &self.fut;
        let curve_dates: Vec<String> = f
            .month_starts
            .iter()
            .map(|&t| f.dates[t])
            .chain(f.dates.last().copied())
            .map(|d| d.to_string())
            .collect();
        json!({"start_value": f.start_value, "years": f.info.years, "n_paths": f.info.n_paths,
               "sample": f.info.sample, "first": f.dates[0].to_string(),
               "last": f.dates[f.dates.len() - 1].to_string(), "cash_rate": f.cash_rate[0],
               "window_starts": f.info.window_starts.as_ref().map(|w| w.iter().map(|d| d.to_string()).collect::<Vec<_>>()),
               "curve_dates": curve_dates, "crises": self.crises})
        .to_string()
    }

    /// Rows of `plans` ([[name, plan], ...]) on paths from..to.
    pub fn run(&self, plans: &str, opts: &str, from: usize, to: usize) -> Result<String, String> {
        let plans: Vec<(String, Plan)> = parse("plans", plans)?;
        #[derive(Deserialize)]
        #[serde(default)]
        struct Opts {
            order_fee: f64,
            curves: bool,
        }
        impl Default for Opts {
            fn default() -> Self {
                Opts {
                    order_fee: 1.0,
                    curves: false,
                }
            }
        }
        let o: Opts = parse("options", opts)?;
        let opts = RunOptions {
            order_fee: o.order_fee,
            hit_levels: Vec::new(),
            curves: o.curves,
        };
        if !self.holds(from, to) {
            return Err(format!(
                "paths {from}..{to} are not built here (only {}..{})",
                self.first,
                self.first + self.fut.paths.len()
            ));
        }
        let to = to.min(self.fut.info.n_paths).max(from);
        let mut rows = run_plans(
            &self.fut,
            &self.book,
            &self.uni,
            &plans,
            &opts,
            from - self.first..to - self.first,
        )?;
        rows.iter_mut().for_each(|r| r.path += self.first);
        Ok(Value::Array(rows.iter().map(row_json).collect()).to_string())
    }
}

fn row_json(r: &PlanRow) -> Value {
    json!({"path": r.path, "plan": r.plan, "liquidation_value": num(r.liquidation_value),
           "paid_in": num(r.paid_in), "tax_paid": num(r.tax_paid), "n_trades": r.n_trades,
           "n_rebalances": r.n_rebalances, "max_drawdown": num(r.max_drawdown),
           "income": r.income.as_ref().map(|i| json!({
               "years_to_switch": num(i.years_to_switch), "switch_value": num(i.switch_value),
               "switch_tax": num(i.switch_tax), "shortfall": num(i.shortfall),
               "years_to_shortfall": num(i.years_to_shortfall), "real_end_value": num(i.real_end_value),
               "lasted": i.lasted()})),
           "curve": r.curve.as_ref().map(|c| nums(c.iter().copied())),
           "years_to": nums(r.years_to.iter().copied()), "home_value": num(r.home_value),
           "phases": r.phases.iter().map(|p| json!({"name": p.name, "years_to_start": num(p.years_to_start),
               "value_at_start": num(p.value_at_start), "tax_at_start": num(p.tax_at_start)})).collect::<Vec<_>>()})
}

fn row_from(v: &Value) -> PlanRow {
    let x = |v: &Value| v.as_f64().unwrap_or(f64::NAN);
    PlanRow {
        path: v["path"].as_u64().unwrap_or(0) as usize,
        plan: v["plan"].as_str().unwrap_or("").to_string(),
        liquidation_value: x(&v["liquidation_value"]),
        paid_in: x(&v["paid_in"]),
        tax_paid: x(&v["tax_paid"]),
        n_trades: v["n_trades"].as_u64().unwrap_or(0) as usize,
        n_rebalances: v["n_rebalances"].as_u64().unwrap_or(0) as usize,
        max_drawdown: x(&v["max_drawdown"]),
        credit: None,
        income: v["income"].as_object().map(|_| {
            let i = &v["income"];
            IncomeRow {
                years_to_switch: x(&i["years_to_switch"]),
                switch_value: x(&i["switch_value"]),
                switch_tax: x(&i["switch_tax"]),
                shortfall: x(&i["shortfall"]),
                years_to_shortfall: x(&i["years_to_shortfall"]),
                real_end_value: x(&i["real_end_value"]),
            }
        }),
        curve: v["curve"].as_array().map(|c| c.iter().map(x).collect()),
        home_value: x(&v["home_value"]),
        years_to: v["years_to"]
            .as_array()
            .map_or_else(Vec::new, |c| c.iter().map(x).collect()),
        phases: v["phases"].as_array().map_or_else(Vec::new, |ps| {
            ps.iter()
                .map(|p| PhaseRow {
                    name: p["name"].as_str().unwrap_or("").to_string(),
                    years_to_start: x(&p["years_to_start"]),
                    value_at_start: x(&p["value_at_start"]),
                    tax_at_start: x(&p["tax_at_start"]),
                })
                .collect()
        }),
    }
}

/// Per phase of a plan's rows: the share of paths on which it started and
/// P10/P50/P90 of the years to its start on those.
fn phase_starts(rows: &[&PlanRow]) -> Vec<Value> {
    let Some(first) = rows.first() else {
        return Vec::new();
    };
    (0..first.phases.len())
        .map(|k| {
            let ys: Vec<f64> = rows
                .iter()
                .filter_map(|r| r.phases.get(k))
                .map(|p| p.years_to_start)
                .filter(|y| !y.is_nan())
                .collect();
            let q = |p: f64| if ys.is_empty() { Value::Null } else { num(quantile(&ys, p)) };
            json!({"name": first.phases[k].name, "started": num(ys.len() as f64 / rows.len() as f64),
                   "years_p10": q(0.1), "years_p50": q(0.5), "years_p90": q(0.9)})
        })
        .collect()
}

/// Per plan: `summarise` against `benchmark`, the median wealth in today's
/// money (`inflation`), the share of paths whose income lasted, quantiles of
/// the curves, and with `age` the survival to `ages`.
pub fn plan_summary(rows: &str, spec: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Spec {
        start_value: f64,
        years: f64,
        #[serde(default)]
        benchmark: String,
        #[serde(default = "default_inflation")]
        inflation: f64,
        #[serde(default)]
        age: Option<f64>,
        #[serde(default)]
        ages: Vec<f64>,
    }
    let spec: Spec = parse("summary", spec)?;
    let rows: Vec<PlanRow> = parse::<Vec<Value>>("rows", rows)?
        .iter()
        .map(row_from)
        .collect();
    if rows.is_empty() {
        return Err("plan summary: no rows".into());
    }
    let level = (1.0 + spec.inflation).powf(spec.years);
    let qs = FAN_QUANTILES.map(|q| q.1);
    let summary: Vec<Value> = summarise(&rows, spec.start_value, spec.years, &spec.benchmark)
        .into_iter()
        .map(|s| {
            let mine: Vec<&PlanRow> = rows.iter().filter(|r| r.plan == s.plan).collect();
            let lasted = mine
                .iter()
                .filter_map(|r| r.income.as_ref())
                .map(|i| i.lasted() as u8 as f64)
                .collect::<Vec<_>>();
            let curves: Vec<Vec<f64>> = mine.iter().filter_map(|r| r.curve.clone()).collect();
            let curve = curves.first().map(|c| {
                let at: Vec<usize> = (0..c.len()).collect();
                let q = path_quantiles(&curves, &at, &qs);
                FAN_QUANTILES
                    .iter()
                    .zip(q)
                    .map(|((name, _), v)| (name.to_string(), Value::Array(nums(v))))
                    .collect::<serde_json::Map<_, _>>()
            });
            json!({"plan": s.plan, "wealth_p5": num(s.wealth_p5), "wealth_p50": num(s.wealth_p50),
                   "wealth_p95": num(s.wealth_p95), "cagr_p50": num(s.cagr_p50),
                   "real_wealth_p5": num(s.wealth_p5 / level), "real_wealth_p50": num(s.wealth_p50 / level),
                   "real_wealth_p95": num(s.wealth_p95 / level),
                   "max_dd_p50": num(s.max_dd_p50), "max_dd_p5": num(s.max_dd_p5),
                   "tax_paid_p50": num(s.tax_paid_p50), "trades_p50": num(s.trades_p50),
                   "p_lasts": if lasted.is_empty() { Value::Null } else { num(lasted.iter().sum::<f64>() / lasted.len() as f64) },
                   "vs_benchmark": s.vs_benchmark.map(|v| json!({"p_better": num(v.p_better), "median_gain": num(v.median_gain)})),
                   "curve": curve, "phases": phase_starts(&mine)})
        })
        .collect();
    let survival: Vec<Value> = match spec.age {
        None => Vec::new(),
        Some(age) => survival(&rows, spec.years, age, &spec.ages)
            .into_iter()
            .map(|s| {
                json!({"plan": s.plan, "lasts_to": nums(s.lasts_to),
                       "median_depletion_age": s.median_depletion_age.map_or(Value::Null, num)})
            })
            .collect(),
    };
    Ok(json!({"summary": summary, "survival": survival}).to_string())
}

// --- searching a plan's open numbers ----------------------------------------

pub fn plan_search_new(open: &str, budget: usize, seed: u64) -> Result<PlanSearch, String> {
    PlanSearch::new(parse("open numbers", open)?, budget, seed)
}

/// The next batch of candidates as JSON (empty when done).
pub fn plan_search_ask(s: &mut PlanSearch) -> String {
    serde_json::to_string(&s.ask()).expect("numbers")
}

/// `values`: the goal per candidate of the last batch (null: not reached).
pub fn plan_search_tell(s: &mut PlanSearch, values: &str) -> Result<(), String> {
    let v: Vec<Option<f64>> = parse("goal values", values)?;
    s.tell(
        &v.into_iter()
            .map(|x| x.unwrap_or(f64::NAN))
            .collect::<Vec<_>>(),
    )
}

/// {"values", "value", "told"}; values null before a reached goal.
pub fn plan_search_best(s: &PlanSearch) -> String {
    let (values, value) = s
        .best()
        .map_or((Value::Null, Value::Null), |(x, v)| (json!(x), num(v)));
    json!({"values": values, "value": value, "told": s.n_told()}).to_string()
}

/// `plan` with each open number set to its value: a month open is that many
/// months after `start` ("YYYY-MM-DD"), written "YYYY-MM"; an integer open a
/// whole number.
pub fn plan_apply(plan: &str, open: &str, values: &str, start: &str) -> Result<String, String> {
    let mut p: Value = parse("plan", plan)?;
    let open: Vec<Open> = parse("open numbers", open)?;
    let values: Vec<f64> = parse("values", values)?;
    if open.len() != values.len() {
        return Err(format!(
            "{} values for {} open numbers",
            values.len(),
            open.len()
        ));
    }
    let d0: Date = start.parse()?;
    for (o, &v) in open.iter().zip(&values) {
        let slot = p
            .pointer_mut(&o.path)
            .ok_or_else(|| format!("open number {}: no such field in the plan", o.path))?;
        *slot = if o.month {
            let m = d0.year * 12 + d0.month as i32 - 1 + v.round() as i32;
            json!(format!(
                "{:04}-{:02}",
                m.div_euclid(12),
                m.rem_euclid(12) + 1
            ))
        } else if o.integer {
            json!(v.round() as i64)
        } else {
            json!(v)
        };
    }
    Ok(p.to_string())
}

/// The goal's value on the rows of one plan (`plan`: its JSON, for the
/// withdrawal); NaN: not reached.
pub fn goal_value(
    goal: &str,
    rows: &str,
    plan: &str,
    age: f64,
    horizon: f64,
) -> Result<f64, String> {
    let goal: Goal = parse("goal", goal)?;
    let plan: Plan = parse("plan", plan)?;
    let rows: Vec<PlanRow> = parse::<Vec<Value>>("rows", rows)?
        .iter()
        .map(row_from)
        .collect();
    let withdraw = plan.phases.iter().find_map(|p| p.withdraw);
    plan_goal_value(&goal, &rows, withdraw, age, horizon)
}
