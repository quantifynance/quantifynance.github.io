//! Performance metrics of an equity curve.
//!
//! - Time is measured on the calendar: years = (last date - first date) /
//!   365.25; the annualisation factor is the observed number of bars per year.
//! - `flows[t]` is new money added at the start of bar t; returns are
//!   time-weighted, r_t = (E_t - flows_t) / E_{t-1} - 1. `irr` is the
//!   money-weighted return of the same cash flows.
//! - `cash_rate[t]` is the annual rate on cash from bar t to t+1, the
//!   risk-free rate for Sharpe and Sortino.

use serde::{Deserialize, Serialize};

use crate::date::Date;

const TRADING_DAYS_PER_YEAR: f64 = 252.0;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Metrics {
    pub cagr: f64,
    pub sharpe: f64,
    pub sortino: f64,
    /// Of the time-weighted index, a negative fraction.
    pub max_drawdown: f64,
    pub calmar: f64,
    /// NaN when the cash flows have no root in (-99%, 1000%).
    pub irr: f64,
}

/// All metrics of `equity` on `dates` (same length).
pub fn compute_all(
    equity: &[f64],
    dates: &[Date],
    cash_rate: Option<&[f64]>,
    flows: Option<&[f64]>,
) -> Metrics {
    let index = growth_index(equity, flows);
    let excess = excess_returns(equity, dates, cash_rate, flows);
    let ppy = periods_per_year(equity.len(), dates);
    let cagr = cagr_of(&index, equity.len(), dates);
    let max_drawdown = max_drawdown_of(&index);
    Metrics {
        cagr,
        sharpe: sharpe(&excess, ppy),
        sortino: sortino(&excess, ppy),
        max_drawdown,
        calmar: if max_drawdown == 0.0 {
            0.0
        } else {
            cagr / max_drawdown.abs()
        },
        irr: irr(equity, dates, flows),
    }
}

/// Probability that the true Sharpe exceeds the best of `n_trials` lucky
/// draws (Bailey & López de Prado 2014, "The Deflated Sharpe Ratio").
///
/// Sharpe inputs are per bar (not annualised); `kurtosis` is the raw (not
/// excess) kurtosis of the selected strategy's returns; `sr_variance` is the
/// variance of the per-bar Sharpe across all trials evaluated.
pub fn deflated_sharpe_ratio(
    sr: f64,
    n_obs: usize,
    skew: f64,
    kurtosis: f64,
    n_trials: usize,
    sr_variance: f64,
) -> f64 {
    if n_obs < 3 {
        return f64::NAN;
    }
    let sr0 = if n_trials > 1 && sr_variance > 0.0 {
        use std::f64::consts::EULER_GAMMA;
        let n = n_trials as f64;
        sr_variance.sqrt()
            * ((1.0 - EULER_GAMMA) * normal_inv_cdf(1.0 - 1.0 / n)
                + EULER_GAMMA * normal_inv_cdf(1.0 - 1.0 / (n * std::f64::consts::E)))
    } else {
        0.0
    };
    let denom = 1.0 - skew * sr + (kurtosis - 1.0) / 4.0 * sr * sr;
    if denom <= 0.0 {
        return f64::NAN;
    }
    normal_cdf((sr - sr0) * ((n_obs - 1) as f64).sqrt() / denom.sqrt())
}

/// Deflated Sharpe of one equity curve (no external flows) given the
/// annualised Sharpe of every trial evaluated in the search that chose it
/// (non-finite ones are ignored).
pub fn deflated_sharpe_of_equity(
    equity: &[f64],
    dates: &[Date],
    cash_rate: Option<&[f64]>,
    trial_sharpes: &[f64],
) -> f64 {
    let excess = excess_returns(equity, dates, cash_rate, None);
    let n = excess.len();
    if n < 3 {
        return f64::NAN;
    }
    let m = mean(&excess);
    let ss: f64 = excess.iter().map(|x| (x - m) * (x - m)).sum();
    let std1 = (ss / (n - 1) as f64).sqrt();
    if std1 == 0.0 {
        return f64::NAN;
    }
    let std0 = (ss / n as f64).sqrt();
    let z: Vec<f64> = excess.iter().map(|x| (x - m) / std0).collect();
    let ppy = periods_per_year(equity.len(), dates);
    // Trial Sharpes are annualised; the DSR works per bar.
    let trials: Vec<f64> = trial_sharpes
        .iter()
        .filter(|s| s.is_finite())
        .map(|s| s / ppy.sqrt())
        .collect();
    let sr_variance = if trials.len() > 1 {
        let tm = mean(&trials);
        trials.iter().map(|x| (x - tm) * (x - tm)).sum::<f64>() / (trials.len() - 1) as f64
    } else {
        0.0
    };
    deflated_sharpe_ratio(
        m / std1,
        n,
        mean(&z.iter().map(|x| x.powi(3)).collect::<Vec<_>>()),
        mean(&z.iter().map(|x| x.powi(4)).collect::<Vec<_>>()),
        trials.len(),
        sr_variance,
    )
}

/// Standard normal CDF.
pub fn normal_cdf(x: f64) -> f64 {
    0.5 * erfc(-x / std::f64::consts::SQRT_2)
}

/// Complementary error function, to a few 1e-15 relative for x >= 0.
fn erfc(x: f64) -> f64 {
    if x.is_nan() {
        return f64::NAN;
    }
    if x < 0.0 {
        return 2.0 - erfc(-x);
    }
    if x < 1.5 {
        // erf(x) = 2/sqrt(pi) exp(-x^2) sum_n (2x^2)^n x / (1*3*...*(2n+1)):
        // all terms positive, so no cancellation.
        let (mut term, mut sum, mut k) = (x, x, 0.0);
        while term > 1e-17 * sum {
            k += 1.0;
            term *= 2.0 * x * x / (2.0 * k + 1.0);
            sum += term;
        }
        return 1.0 - std::f64::consts::FRAC_2_SQRT_PI * (-x * x).exp() * sum;
    }
    // Continued fraction erfc(x) = exp(-x^2)/sqrt(pi) / (x + (1/2)/(x + 1/(x + (3/2)/(x + ...)))).
    let mut f = x;
    for k in (1..=150).rev() {
        f = x + (k as f64 / 2.0) / f;
    }
    (-x * x).exp() / (std::f64::consts::PI.sqrt() * f)
}

/// Inverse standard normal CDF (Wichura 1988, AS241).
pub fn normal_inv_cdf(p: f64) -> f64 {
    if !(p > 0.0 && p < 1.0) {
        return match p {
            0.0 => f64::NEG_INFINITY,
            1.0 => f64::INFINITY,
            _ => f64::NAN,
        };
    }
    let poly = |c: &[f64; 8], r: f64| c.iter().fold(0.0, |acc, k| acc * r + k);
    let q = p - 0.5;
    if q.abs() <= 0.425 {
        let r = 0.180625 - q * q;
        return poly(&CENTRAL_NUM, r) * q / poly(&CENTRAL_DEN, r);
    }
    let r = (-(if q <= 0.0 { p } else { 1.0 - p }).ln()).sqrt();
    let x = if r <= 5.0 {
        poly(&NEAR_NUM, r - 1.6) / poly(&NEAR_DEN, r - 1.6)
    } else {
        poly(&TAIL_NUM, r - 5.0) / poly(&TAIL_DEN, r - 5.0)
    };
    if q < 0.0 {
        -x
    } else {
        x
    }
}

const CENTRAL_NUM: [f64; 8] = [
    2509.0809287301227,
    33430.57558358813,
    67265.7709270087,
    45921.95393154987,
    13731.69376550946,
    1971.5909503065513,
    133.14166789178438,
    3.3871328727963665,
];
const CENTRAL_DEN: [f64; 8] = [
    5226.495278852854,
    28729.085735721943,
    39307.89580009271,
    21213.794301586597,
    5394.196021424751,
    687.1870074920579,
    42.31333070160091,
    1.0,
];
const NEAR_NUM: [f64; 8] = [
    0.0007745450142783414,
    0.022723844989269184,
    0.2417807251774506,
    1.2704582524523684,
    3.6478483247632045,
    5.769497221460691,
    4.630337846156546,
    1.4234371107496835,
];
const NEAR_DEN: [f64; 8] = [
    1.0507500716444169e-09,
    0.0005475938084995345,
    0.015198666563616457,
    0.14810397642748008,
    0.6897673349851,
    1.6763848301838038,
    2.053191626637759,
    1.0,
];
const TAIL_NUM: [f64; 8] = [
    2.0103343992922881e-07,
    2.7115555687434876e-05,
    0.0012426609473880784,
    0.026532189526576124,
    0.29656057182850487,
    1.7848265399172913,
    5.463784911164114,
    6.657904643501103,
];
const TAIL_DEN: [f64; 8] = [
    2.0442631033899397e-15,
    1.421511758316446e-07,
    1.8463183175100548e-05,
    0.0007868691311456133,
    0.014875361290850615,
    0.1369298809227358,
    0.599832206555888,
    1.0,
];

fn years(n: usize, dates: &[Date]) -> f64 {
    if dates.len() >= 2 {
        let days = dates[dates.len() - 1].days() - dates[0].days();
        return (days as f64 / 365.25).max(1e-9);
    }
    ((n as f64 - 1.0) / TRADING_DAYS_PER_YEAR).max(1e-9)
}

pub fn periods_per_year(n: usize, dates: &[Date]) -> f64 {
    if dates.len() < 2 {
        return TRADING_DAYS_PER_YEAR;
    }
    (n as f64 - 1.0) / years(n, dates)
}

/// Time-weighted returns per bar (length T-1).
fn bar_returns(equity: &[f64], flows: Option<&[f64]>) -> Vec<f64> {
    (1..equity.len())
        .map(|t| {
            let prev = equity[t - 1];
            let cur = equity[t] - flows.map_or(0.0, |f| f[t]);
            if prev > 0.0 {
                cur / prev - 1.0
            } else {
                0.0
            }
        })
        .collect()
}

fn excess_returns(
    equity: &[f64],
    dates: &[Date],
    cash_rate: Option<&[f64]>,
    flows: Option<&[f64]>,
) -> Vec<f64> {
    let mut r = bar_returns(equity, flows);
    if let Some(rate) = cash_rate {
        for (t, x) in r.iter_mut().enumerate() {
            let gap = (dates[t + 1].days() - dates[t].days()) as f64;
            *x -= rate[t] * gap / 365.0;
        }
    }
    r
}

/// Time-weighted wealth index from equity[0] (the equity itself without flows).
pub fn growth_index(equity: &[f64], flows: Option<&[f64]>) -> Vec<f64> {
    if flows.is_none() || equity.is_empty() {
        return equity.to_vec();
    }
    let mut growth = 1.0;
    let mut out = vec![equity[0]];
    for r in bar_returns(equity, flows) {
        growth *= 1.0 + r;
        out.push(equity[0] * growth);
    }
    out
}

fn cagr_of(index: &[f64], n: usize, dates: &[Date]) -> f64 {
    if index.len() < 2 {
        return 0.0;
    }
    let (first, last) = (index[0], index[index.len() - 1]);
    if first <= 0.0 || last <= 0.0 {
        return if first > 0.0 { -1.0 } else { 0.0 };
    }
    (last / first).powf(1.0 / years(n, dates)) - 1.0
}

fn mean(x: &[f64]) -> f64 {
    x.iter().sum::<f64>() / x.len() as f64
}

fn sharpe(excess: &[f64], ppy: f64) -> f64 {
    if excess.len() < 2 {
        return 0.0;
    }
    let m = mean(excess);
    let var = excess.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / (excess.len() - 1) as f64;
    let std = var.sqrt();
    if std == 0.0 || !std.is_finite() {
        return 0.0;
    }
    m / std * ppy.sqrt()
}

/// Risk is the root-mean-square of the negative excess returns.
fn sortino(excess: &[f64], ppy: f64) -> f64 {
    if excess.len() < 2 {
        return 0.0;
    }
    // Downside deviation over all bars (Sortino & van der Meer 1991), not
    // over the negative bars only.
    if !excess.iter().any(|x| *x < 0.0) {
        return 0.0;
    }
    let down: Vec<f64> = excess.iter().map(|x| x.min(0.0).powi(2)).collect();
    let dd = mean(&down).sqrt();
    if dd == 0.0 {
        return 0.0;
    }
    mean(excess) / dd * ppy.sqrt()
}

fn max_drawdown_of(index: &[f64]) -> f64 {
    if index.len() < 2 {
        return 0.0;
    }
    let mut peak = f64::NEG_INFINITY;
    let mut worst = f64::INFINITY;
    for &x in index {
        peak = peak.max(x);
        let dd = if peak > 0.0 { (x - peak) / peak } else { 0.0 };
        worst = worst.min(dd);
    }
    worst
}

/// Money-weighted annual return of -equity[0], -flows[1..], +equity[T-1],
/// by bisection; the CAGR without flows.
pub fn irr(equity: &[f64], dates: &[Date], flows: Option<&[f64]>) -> f64 {
    let n = equity.len();
    if n < 2 {
        return 0.0;
    }
    let Some(flows) = flows.filter(|f| f[1..].iter().any(|x| *x != 0.0)) else {
        return cagr_of(equity, n, dates);
    };
    let mut amounts: Vec<f64> = flows.iter().map(|f| -f).collect();
    amounts[0] = -equity[0];
    amounts[n - 1] += equity[n - 1];
    let cash: Vec<(f64, f64)> = amounts
        .iter()
        .enumerate()
        .filter(|(_, a)| **a != 0.0)
        .map(|(t, a)| {
            let years = if dates.len() == n {
                (dates[t].days() - dates[0].days()) as f64 / 365.25
            } else {
                t as f64 / TRADING_DAYS_PER_YEAR
            };
            (*a, years)
        })
        .collect();
    let npv = |rate: f64| -> f64 { cash.iter().map(|(a, y)| a / (1.0 + rate).powf(*y)).sum() };
    let (mut lo, mut hi) = (-0.99, 10.0);
    if npv(lo) * npv(hi) > 0.0 {
        return f64::NAN;
    }
    for _ in 0..200 {
        let mid = 0.5 * (lo + hi);
        if npv(lo) * npv(mid) <= 0.0 {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    0.5 * (lo + hi)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_cdf_and_inverse_match_reference_values() {
        // 0.5 * math.erfc(-x / sqrt(2)) and statistics.NormalDist().inv_cdf
        for (x, p) in [
            (-8.0, 6.22096057427182e-16),
            (-5.0, 2.866515718791945e-07),
            (-3.6, 0.000159108590157534),
            (-3.5, 0.00023262907903552502),
            (-2.0, 0.022750131948179216),
            (-1.0, 0.15865525393145705),
            (0.0, 0.5),
            (0.5, 0.691462461274013),
            (1.96, 0.9750021048517795),
            (3.4, 0.9996630707343231),
            (6.0, 0.9999999990134123),
        ] {
            let got = normal_cdf(x);
            assert!(
                (got - p).abs() <= 1e-14 * p.max(1e-300) + 1e-16,
                "{x}: {got} vs {p}"
            );
        }
        for (p, x) in [
            (1e-10, -6.361340902404057),
            (0.01, -2.3263478740408408),
            (0.3, -0.5244005127080408),
            (0.5, 0.0),
            (0.975, 1.9599639845400534),
            (0.999999, 4.753424308817086),
        ] {
            assert!((normal_inv_cdf(p) - x).abs() < 1e-14, "{p}");
        }
    }
}
