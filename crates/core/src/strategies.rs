//! Allocation strategies: market + parameters -> target weights (T x N,
//! row-major, over the full history).
//!
//! Weight row t uses data up to bar t only (the engine acts on it at t + 1).
//! Signals are computed on `Market::signals()` (signal prices, default the
//! prices); NaN there means "not listed yet". Rules that rank or estimate risk
//! decide on the first bar of each calendar period (`every`) and hold the
//! weights in between. Cash is whatever the weights leave below 1.

use serde::{Deserialize, Serialize};

use crate::date::Date;
use crate::engine::{Every, Market};

/// Asset key -> weight.
pub type Mix = Vec<(String, f64)>;

fn index(m: &Market, key: &str) -> Result<usize, String> {
    m.asset_keys
        .iter()
        .position(|k| k == key)
        .ok_or_else(|| format!("unknown asset {key:?}"))
}

fn indices(m: &Market, keys: &[String]) -> Result<Vec<usize>, String> {
    keys.iter().map(|k| index(m, k)).collect()
}

fn monthly() -> Every {
    Every::Monthly
}

/// A constant mix.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StaticMix {
    pub weights: Mix,
}

impl StaticMix {
    pub fn weights(&self, m: &Market) -> Result<Vec<f64>, String> {
        let n = m.asset_keys.len();
        let mut row = vec![0.0; n];
        for (k, w) in &self.weights {
            row[index(m, k)?] = *w;
        }
        Ok(row.repeat(m.dates.len()))
    }
}

/// Hold each asset's weight while its signal is above its SMA(period),
/// otherwise move that weight to `fallback` (an asset; None: cash). During the
/// SMA warm-up, and while the window holds a NaN signal, the weight is in the
/// fallback.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TrendFilter {
    pub weights: Mix,
    #[serde(default = "TrendFilter::default_period")]
    pub period: usize,
    #[serde(default)]
    pub fallback: Option<String>,
}

impl TrendFilter {
    fn default_period() -> usize {
        200
    }

    pub fn weights(&self, m: &Market) -> Result<Vec<f64>, String> {
        let base = StaticMix {
            weights: self.weights.clone(),
        }
        .weights(m)?;
        let fallback = self.fallback.as_deref().map(|k| index(m, k)).transpose()?;
        let (t_n, n) = (m.dates.len(), m.asset_keys.len());
        let sig = m.signals();
        let mut out = vec![0.0; t_n * n];
        for i in 0..n {
            let col: Vec<f64> = (0..t_n).map(|t| sig[t * n + i]).collect();
            let sma = rolling_mean(&col, self.period)?;
            for t in 0..t_n {
                let up = !sma[t].is_nan() && col[t] > sma[t];
                let w = base[t * n + i];
                if up {
                    out[t * n + i] += w;
                } else if let Some(f) = fallback {
                    out[t * n + f] += w;
                }
            }
        }
        Ok(out)
    }
}

/// Simple moving average; NaN for the first `period - 1` bars and wherever
/// the window holds a NaN.
pub fn rolling_mean(x: &[f64], period: usize) -> Result<Vec<f64>, String> {
    if period < 1 {
        return Err(format!("period must be >= 1, got {period}"));
    }
    let mut out = vec![f64::NAN; x.len()];
    // Cumulative sums as in the reference, so the averages agree to the bit.
    let (mut sum, mut nans) = (vec![0.0], vec![0usize]);
    for v in x {
        sum.push(sum[sum.len() - 1] + if v.is_nan() { 0.0 } else { *v });
        nans.push(nans[nans.len() - 1] + usize::from(v.is_nan()));
    }
    for t in period.saturating_sub(1)..x.len() {
        if nans[t + 1] == nans[t + 1 - period] {
            out[t] = (sum[t + 1] - sum[t + 1 - period]) / period as f64;
        }
    }
    Ok(out)
}

/// Equal weight in the `top_k` assets of `universe` with the highest return
/// over `lookback` bars; with `abs_filter`, a pick that did not beat cash over
/// the same bars hands its slot to `fallback` (None: cash). An asset without a
/// return (NaN signal) never beats cash; without `abs_filter` its slot stays
/// in cash.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct DualMomentum {
    pub universe: Vec<String>,
    pub lookback: usize,
    pub top_k: usize,
    pub abs_filter: bool,
    pub fallback: Option<String>,
    pub every: Every,
}

impl Default for DualMomentum {
    fn default() -> Self {
        DualMomentum {
            universe: Vec::new(),
            lookback: 252,
            top_k: 1,
            abs_filter: true,
            fallback: None,
            every: monthly(),
        }
    }
}

impl DualMomentum {
    pub fn weights(&self, m: &Market) -> Result<Vec<f64>, String> {
        if self.top_k < 1 {
            return Err("top_k must be >= 1".into());
        }
        let idx = indices(m, &self.universe)?;
        let fallback = self.fallback.as_deref().map(|k| index(m, k)).transpose()?;
        let (t_n, n) = (m.dates.len(), m.asset_keys.len());
        let sig = m.signals();
        let growth = cash_growth(m);
        let slot = 1.0 / self.top_k as f64;
        let mut out = vec![0.0; t_n * n];
        for t in decision_bars(&m.dates, self.every) {
            if t < self.lookback {
                continue;
            }
            let past: Vec<f64> = idx
                .iter()
                .map(|&i| sig[t * n + i] / sig[(t - self.lookback) * n + i] - 1.0)
                .collect();
            let hurdle = growth[t] / growth[t - self.lookback] - 1.0;
            let keys: Vec<f64> = past.iter().map(|p| -p).collect();
            for j in argsort(&keys).into_iter().take(self.top_k) {
                if past[j].is_finite() && (!self.abs_filter || past[j] > hurdle) {
                    out[t * n + idx[j]] += slot;
                } else if let (true, Some(f)) = (self.abs_filter, fallback) {
                    out[t * n + f] += slot;
                }
            }
        }
        Ok(hold(&out, &m.dates, self.every, n))
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Weighting {
    #[default]
    Equal,
    InverseVol,
}

/// Rank `universe` by the return from bar t - skip - lookback to t - skip and
/// hold the `top_k` best (momentum) or worst (`reversal`), equal-weighted or
/// inverse-vol weighted over `vol_lookback` bars. With `abs_filter` a pick
/// that did not beat cash over the same bars hands its slot to cash. Assets
/// whose signal is NaN over the window are not ranked.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct CrossSectional {
    pub universe: Vec<String>,
    pub lookback: usize,
    pub skip: usize,
    pub top_k: usize,
    pub reversal: bool,
    pub abs_filter: bool,
    pub weighting: Weighting,
    pub vol_lookback: usize,
    pub every: Every,
}

impl Default for CrossSectional {
    fn default() -> Self {
        CrossSectional {
            universe: Vec::new(),
            lookback: 252,
            skip: 0,
            top_k: 1,
            reversal: false,
            abs_filter: false,
            weighting: Weighting::Equal,
            vol_lookback: 63,
            every: monthly(),
        }
    }
}

impl CrossSectional {
    pub fn weights(&self, m: &Market) -> Result<Vec<f64>, String> {
        if self.top_k < 1 {
            return Err("top_k must be >= 1".into());
        }
        let idx = indices(m, &self.universe)?;
        let (t_n, n) = (m.dates.len(), m.asset_keys.len());
        let sig = |t: usize, j: usize| m.signals()[t * n + idx[j]];
        let growth = cash_growth(m);
        let start = self.skip + self.lookback;
        let inverse_vol = self.weighting == Weighting::InverseVol;
        let first = start.max(if inverse_vol { self.vol_lookback } else { 0 });
        let mut out = vec![0.0; t_n * n];
        for t in decision_bars(&m.dates, self.every) {
            if t < first {
                continue;
            }
            let past: Vec<f64> = (0..idx.len())
                .map(|j| sig(t - self.skip, j) / sig(t - start, j) - 1.0)
                .collect();
            let vol: Vec<f64> = if inverse_vol {
                (0..idx.len())
                    .map(|j| {
                        let r: Vec<f64> = (t - self.vol_lookback..t)
                            .map(|s| sig(s + 1, j).ln() - sig(s, j).ln())
                            .collect();
                        std_ddof1(&r)
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let ok = |j: usize| {
                past[j].is_finite() && (!inverse_vol || (vol[j].is_finite() && vol[j] > 0.0))
            };
            let cand: Vec<usize> = (0..idx.len()).filter(|&j| ok(j)).collect();
            let keys: Vec<f64> = cand
                .iter()
                .map(|&j| if self.reversal { past[j] } else { -past[j] })
                .collect();
            let mut picks: Vec<usize> = argsort(&keys)
                .into_iter()
                .take(self.top_k)
                .map(|k| cand[k])
                .collect();
            if self.abs_filter {
                let hurdle = growth[t - self.skip] / growth[t - start] - 1.0;
                picks.retain(|&j| past[j] > hurdle);
            }
            if picks.is_empty() {
                continue;
            }
            let top_k = self.top_k as f64;
            let w: Vec<f64> = if inverse_vol {
                // Inverse-vol over the picks; slots lost to the filter stay in cash.
                let inv: Vec<f64> = picks.iter().map(|&j| 1.0 / vol[j]).collect();
                let s: f64 = inv.iter().sum();
                inv.iter()
                    .map(|v| v / s * picks.len() as f64 / top_k)
                    .collect()
            } else {
                vec![1.0 / top_k; picks.len()]
            };
            for (&j, w) in picks.iter().zip(w) {
                out[t * n + idx[j]] = w;
            }
        }
        Ok(hold(&out, &m.dates, self.every, n))
    }
}

/// Risk-based weights over `universe` from the sample covariance of daily
/// log returns over `lookback` bars: inverse volatility, or equal risk
/// contribution (risk parity). Nothing is held while an asset's variance is
/// not positive (e.g. before it is listed).
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RiskWeights {
    pub universe: Vec<String>,
    pub lookback: usize,
    #[serde(default = "monthly")]
    pub every: Every,
}

impl RiskWeights {
    /// Weights proportional to 1 / realised volatility (default lookback
    /// 60).
    pub fn inverse_vol(&self, m: &Market) -> Result<Vec<f64>, String> {
        self.solve(m, |cov, k| {
            normalise(
                &(0..k)
                    .map(|i| 1.0 / cov[i * k + i].sqrt())
                    .collect::<Vec<_>>(),
            )
        })
    }

    /// Equal risk contribution (default lookback 252).
    pub fn risk_parity(&self, m: &Market) -> Result<Vec<f64>, String> {
        self.solve(m, |cov, _| equal_risk_contribution(cov, 500, 1e-12))
    }

    fn solve(
        &self,
        m: &Market,
        solve: impl Fn(&[f64], usize) -> Vec<f64>,
    ) -> Result<Vec<f64>, String> {
        let idx = indices(m, &self.universe)?;
        let (t_n, n, k) = (m.dates.len(), m.asset_keys.len(), idx.len());
        let sig = m.signals();
        let mut logret = vec![0.0; t_n * k];
        for t in 1..t_n {
            for (j, &i) in idx.iter().enumerate() {
                logret[t * k + j] = sig[t * n + i].ln() - sig[(t - 1) * n + i].ln();
            }
        }
        let mut out = vec![0.0; t_n * n];
        for t in decision_bars(&m.dates, self.every) {
            if t < self.lookback {
                continue;
            }
            let rows = t + 1 - self.lookback..t + 1;
            let len = self.lookback as f64;
            let means: Vec<f64> = (0..k)
                .map(|j| rows.clone().map(|s| logret[s * k + j]).sum::<f64>() / len)
                .collect();
            let mut cov = vec![0.0; k * k];
            for a in 0..k {
                for b in 0..k {
                    cov[a * k + b] = rows
                        .clone()
                        .map(|s| (logret[s * k + a] - means[a]) * (logret[s * k + b] - means[b]))
                        .sum::<f64>()
                        / (len - 1.0);
                }
            }
            if (0..k).all(|j| cov[j * k + j] > 0.0) {
                for (j, w) in solve(&cov, k).into_iter().enumerate() {
                    out[t * n + idx[j]] = w;
                }
            }
        }
        Ok(hold(&out, &m.dates, self.every, n))
    }
}

/// Long-only weights (sum 1) with equal risk contributions w_i (Cov w)_i, for
/// a k x k row-major covariance.
///
/// Cyclical coordinate descent on x_i (Cov x)_i = 1/k (Griveau-Billion,
/// Richard & Roncalli 2013): each step takes the positive root of a
/// quadratic, so it stays valid with negative correlations.
pub fn equal_risk_contribution(cov: &[f64], iters: usize, tol: f64) -> Vec<f64> {
    let k = (cov.len() as f64).sqrt().round() as usize;
    let mut x: Vec<f64> = (0..k).map(|i| 1.0 / cov[i * k + i].sqrt()).collect();
    for _ in 0..iters {
        let prev = x.clone();
        for i in 0..k {
            let cii = cov[i * k + i];
            let dot: f64 = (0..k).map(|j| cov[i * k + j] * x[j]).sum();
            let c = dot - cii * x[i];
            x[i] = (-c + (c * c + 4.0 * cii / k as f64).sqrt()) / (2.0 * cii);
        }
        let change = x
            .iter()
            .zip(&prev)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f64::max);
        if change < tol * x.iter().copied().fold(f64::NEG_INFINITY, f64::max) {
            break;
        }
    }
    normalise(&x)
}

/// Scale a weight array so the portfolio's realised volatility (of the
/// weights as held, i.e. lagged a bar, on the traded prices) targets
/// `target_vol`; the rest goes to cash. The scale is rounded down to `step`
/// (0: not rounded), capped at `max_scale`, and 0 during the warm-up.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct VolTarget {
    pub target_vol: f64,
    pub lookback: usize,
    pub max_scale: f64,
    pub step: f64,
}

impl Default for VolTarget {
    fn default() -> Self {
        VolTarget {
            target_vol: 0.10,
            lookback: 60,
            max_scale: 1.0,
            step: 0.05,
        }
    }
}

impl VolTarget {
    pub fn apply(&self, m: &Market, weights: &[f64]) -> Result<Vec<f64>, String> {
        let (t_n, n) = (m.dates.len(), m.asset_keys.len());
        if weights.len() != t_n * n {
            return Err(format!(
                "weights have {} values, market is {t_n} x {n}",
                weights.len()
            ));
        }
        let lb = self.lookback;
        if lb < 1 {
            return Err("lookback must be >= 1".into());
        }
        let p = &m.prices;
        let port: Vec<f64> = (0..t_n)
            .map(|t| {
                let held = t.max(1) - 1;
                (0..n)
                    .map(|i| {
                        let w = weights[held * n + i];
                        // An unheld column may not be listed yet (NaN price):
                        // it adds nothing instead of making the sum NaN.
                        if t == 0 || w == 0.0 {
                            return 0.0;
                        }
                        w * (p[t * n + i] / p[(t - 1) * n + i] - 1.0)
                    })
                    .sum()
            })
            .collect();
        let mut out = vec![0.0; t_n * n];
        for t in lb..t_n {
            let sd = std_ddof1(&port[t + 1 - lb..=t]);
            let span = (m.dates[t].days() - m.dates[t - lb].days()) as f64;
            let vol = sd * (lb as f64 * 365.25 / span).sqrt();
            let mut scale = if vol.is_nan() {
                0.0
            } else if vol > 0.0 {
                self.max_scale.min(self.target_vol / vol)
            } else {
                self.max_scale
            };
            if self.step > 0.0 {
                scale = (scale / self.step + 1e-9).floor() * self.step;
            }
            for i in 0..n {
                out[t * n + i] = weights[t * n + i] * scale;
            }
        }
        Ok(out)
    }
}

/// Sample standard deviation (NaN for fewer than two values), two-pass.
fn std_ddof1(x: &[f64]) -> f64 {
    let mean = x.iter().sum::<f64>() / x.len() as f64;
    (x.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / (x.len() as f64 - 1.0)).sqrt()
}

fn normalise(w: &[f64]) -> Vec<f64> {
    let s: f64 = w.iter().sum();
    w.iter().map(|x| x / s).collect()
}

/// Indices that sort `keys` ascending, stable, NaN last.
fn argsort(keys: &[f64]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..keys.len()).collect();
    order.sort_by(|&a, &b| {
        let (x, y) = (keys[a], keys[b]);
        match (x.is_nan(), y.is_nan()) {
            (false, false) => x.partial_cmp(&y).unwrap(),
            (a_nan, b_nan) => a_nan.cmp(&b_nan),
        }
    });
    order
}

/// Bar 0 and the first bar of each new calendar period.
pub fn decision_bars(dates: &[Date], every: Every) -> Vec<usize> {
    (0..dates.len())
        .filter(|&t| t == 0 || every.period(dates[t]) != every.period(dates[t - 1]))
        .collect()
}

/// Carry each decision row forward to the next decision bar.
fn hold(decided: &[f64], dates: &[Date], every: Every, n: usize) -> Vec<f64> {
    let mut out = vec![0.0; decided.len()];
    let mut row = 0;
    let bars = decision_bars(dates, every);
    let mut next = bars.iter().peekable();
    for t in 0..dates.len() {
        if next.peek() == Some(&&t) {
            row = t;
            next.next();
        }
        out[t * n..(t + 1) * n].copy_from_slice(&decided[row * n..(row + 1) * n]);
    }
    out
}

/// Value of 1 EUR of cash at each bar of the full history, with the
/// engine's interest (rate[t-1] x calendar days / 365 credited at t).
pub fn cash_growth(m: &Market) -> Vec<f64> {
    let mut out = vec![1.0; m.dates.len()];
    if let Some(rate) = &m.cash_rate {
        for t in 1..m.dates.len() {
            let days = (m.dates[t].days() - m.dates[t - 1].days()) as f64;
            out[t] = out[t - 1] * (1.0 + rate[t - 1] * days / 365.0);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rng::Rng;

    fn market(t_n: usize) -> Market {
        let keys = ["eq", "bond", "gold"];
        let (vols, drifts) = ([0.012, 0.004, 0.009], [4e-4, 1e-4, 2e-4]);
        let mut rng = Rng::new(0);
        let mut prices = vec![100.0; 3];
        for t in 1..t_n {
            for i in 0..3 {
                let r = drifts[i] + vols[i] * 3.4 * (rng.uniform() - 0.5);
                prices.push(prices[(t - 1) * 3 + i] * (1.0 + r));
            }
        }
        let mut dates = Vec::new();
        let mut d = Date::new(2015, 1, 1).unwrap();
        while dates.len() < t_n {
            if d.weekday() < 5 {
                dates.push(d);
            }
            d = d.add_days(1);
        }
        Market {
            dates,
            asset_keys: keys.iter().map(|k| k.to_string()).collect(),
            prices,
            cash_rate: Some(vec![0.02; t_n]),
            signal_prices: None,
            start: 0,
            end: None,
        }
    }

    fn keys(k: &[&str]) -> Vec<String> {
        k.iter().map(|s| s.to_string()).collect()
    }

    fn mix(k: &[(&str, f64)]) -> Mix {
        k.iter().map(|(a, w)| (a.to_string(), *w)).collect()
    }

    #[test]
    fn vol_target_ignores_an_unheld_column_not_listed_yet() {
        let mut m = market(400);
        for t in 0..300 {
            m.prices[t * 3 + 2] = f64::NAN;
        }
        let w: Vec<f64> = (0..400).flat_map(|_| [1.0, 0.0, 0.0]).collect();
        let out = VolTarget::default().apply(&m, &w).unwrap();
        assert!(out[100 * 3] > 0.0, "scaled, not cash: {}", out[100 * 3]);
    }

    type Strategy = Box<dyn Fn(&Market) -> Vec<f64>>;

    fn strategies() -> Vec<(&'static str, Strategy)> {
        let all = keys(&["eq", "bond", "gold"]);
        let a = all.clone();
        let b = all.clone();
        let c = all.clone();
        let d = all.clone();
        let e = all.clone();
        vec![
            (
                "static",
                Box::new(|m| {
                    StaticMix {
                        weights: mix(&[("eq", 0.6), ("bond", 0.4)]),
                    }
                    .weights(m)
                    .unwrap()
                }),
            ),
            (
                "trend",
                Box::new(|m| {
                    TrendFilter {
                        weights: mix(&[("eq", 0.7), ("gold", 0.3)]),
                        period: 100,
                        fallback: Some("bond".into()),
                    }
                    .weights(m)
                    .unwrap()
                }),
            ),
            (
                "momentum",
                Box::new(move |m| {
                    DualMomentum {
                        universe: a.clone(),
                        lookback: 120,
                        top_k: 2,
                        fallback: Some("bond".into()),
                        ..Default::default()
                    }
                    .weights(m)
                    .unwrap()
                }),
            ),
            (
                "cross_sectional",
                Box::new(move |m| {
                    CrossSectional {
                        universe: b.clone(),
                        lookback: 63,
                        skip: 21,
                        top_k: 2,
                        abs_filter: true,
                        weighting: Weighting::InverseVol,
                        ..Default::default()
                    }
                    .weights(m)
                    .unwrap()
                }),
            ),
            (
                "cs_reversal",
                Box::new(move |m| {
                    CrossSectional {
                        universe: c.clone(),
                        lookback: 21,
                        reversal: true,
                        every: Every::Quarterly,
                        ..Default::default()
                    }
                    .weights(m)
                    .unwrap()
                }),
            ),
            (
                "inverse_vol",
                Box::new(move |m| {
                    RiskWeights {
                        universe: d.clone(),
                        lookback: 60,
                        every: Every::Monthly,
                    }
                    .inverse_vol(m)
                    .unwrap()
                }),
            ),
            (
                "risk_parity",
                Box::new(move |m| {
                    RiskWeights {
                        universe: e.clone(),
                        lookback: 120,
                        every: Every::Monthly,
                    }
                    .risk_parity(m)
                    .unwrap()
                }),
            ),
            (
                "vol_overlay",
                Box::new(|m| {
                    let w = StaticMix {
                        weights: mix(&[("eq", 1.0)]),
                    }
                    .weights(m)
                    .unwrap();
                    VolTarget::default().apply(m, &w).unwrap()
                }),
            ),
        ]
    }

    /// Changing prices after bar t never changes the weights at or before t.
    #[test]
    fn strategies_are_causal_and_valid() {
        let full = market(900);
        let cut = 611;
        let mut changed = full.clone();
        for p in &mut changed.prices[(cut + 1) * 3..] {
            *p *= 1.37;
        }
        let prefix = Market {
            dates: full.dates[..cut + 1].to_vec(),
            prices: full.prices[..(cut + 1) * 3].to_vec(),
            cash_rate: Some(vec![0.02; cut + 1]),
            ..full.clone()
        };
        for (name, f) in strategies() {
            let w = f(&full);
            assert!(w.iter().any(|x| *x > 0.0), "{name}: never invested");
            assert!(w[..(cut + 1) * 3] == f(&prefix)[..], "{name}: prefix");
            let wc = f(&changed);
            assert!(
                w[..(cut + 1) * 3] == wc[..(cut + 1) * 3],
                "{name}: later prices"
            );
            assert!(w.iter().all(|x| *x >= 0.0), "{name}: negative weight");
            assert!(
                w.chunks(3).all(|r| r.iter().sum::<f64>() <= 1.0 + 1e-9),
                "{name}: leverage"
            );
        }
    }

    #[test]
    fn erc_equalises_risk_with_negative_correlation() {
        let cov = [0.04, -0.008, 0.0, -0.008, 0.01, 0.002, 0.0, 0.002, 0.0225];
        let w = equal_risk_contribution(&cov, 500, 1e-12);
        let rc: Vec<f64> = (0..3)
            .map(|i| w[i] * (0..3).map(|j| cov[i * 3 + j] * w[j]).sum::<f64>())
            .collect();
        let total: f64 = rc.iter().sum();
        assert!(
            rc.iter().all(|r| (r / total - 1.0 / 3.0).abs() < 1e-8),
            "{rc:?}"
        );
    }
}
