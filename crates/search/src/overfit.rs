//! Overfitting statistics over the trials of a search: the probability of
//! backtest overfitting by combinatorially symmetric cross-validation
//! (Bailey, Borwein, López de Prado, Zhu 2015) and Hansen's (2005) test for
//! superior predictive ability.

use quantifynance_core::bootstrap::stationary_bootstrap_indices;
use quantifynance_core::rng::Rng;

/// What PBO ranks the trials by in each half.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Perf {
    /// Mean log return: the compound growth a CAGR (or Calmar) search
    /// rewards, where a Sharpe ranking would prefer a calm rule that grows less.
    Growth,
    /// Sharpe ratio of the bar returns.
    Sharpe,
}

/// Probability of backtest overfitting (Bailey, Borwein, López de Prado,
/// Zhu 2015): `returns` is trials x bars, split into `groups` (even) blocks;
/// share of the C(groups, groups/2) splits in which the in-sample best by
/// `perf` ranks below the median out of sample; a rank exactly at the median
/// counts as overfit (λ <= 0). NaN with fewer than two trials or fewer bars
/// than groups.
pub fn pbo(returns: &[Vec<f64>], groups: usize, perf: Perf) -> f64 {
    let n = returns.len();
    let bars = returns.first().map_or(0, |r| r.len());
    if n < 2 || groups < 2 || groups % 2 == 1 || bars < groups {
        return f64::NAN;
    }
    // Per trial and group: count, sum, sum of squares, sum of log returns.
    let stats: Vec<Vec<[f64; 4]>> = returns
        .iter()
        .map(|r| {
            (0..groups)
                .map(|g| {
                    let part = &r[g * bars / groups..(g + 1) * bars / groups];
                    part.iter()
                        .filter(|x| x.is_finite())
                        .fold([0.0; 4], |a, x| {
                            [a[0] + 1.0, a[1] + x, a[2] + x * x, a[3] + x.ln_1p()]
                        })
                })
                .collect()
        })
        .collect();
    let score = |trial: usize, chosen: &[bool], inside: bool| {
        let [c, s, q, l] = (0..groups)
            .filter(|g| chosen[*g] == inside)
            .map(|g| stats[trial][g])
            .fold([0.0; 4], |a, x| {
                [a[0] + x[0], a[1] + x[1], a[2] + x[2], a[3] + x[3]]
            });
        let v = match perf {
            Perf::Growth => l / c,
            Perf::Sharpe => {
                let mean = s / c;
                let var = (q / c - mean * mean) * c / (c - 1.0);
                if var > 0.0 {
                    mean / var.sqrt()
                } else {
                    f64::NAN
                }
            }
        };
        if v.is_finite() {
            v
        } else {
            f64::NEG_INFINITY
        }
    };
    let (mut splits, mut overfit) = (0usize, 0usize);
    let mut chosen = vec![false; groups];
    for mask in 0u64..1 << groups {
        if mask.count_ones() as usize != groups / 2 {
            continue;
        }
        for (g, c) in chosen.iter_mut().enumerate() {
            *c = mask >> g & 1 == 1;
        }
        let best = (0..n)
            .map(|k| (k, score(k, &chosen, true)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap()
            .0;
        let oos: Vec<f64> = (0..n).map(|k| score(k, &chosen, false)).collect();
        let rank = oos.iter().filter(|x| **x < oos[best]).count() + 1;
        let omega = rank as f64 / (n + 1) as f64;
        splits += 1;
        if omega <= 0.5 {
            overfit += 1;
        }
    }
    overfit as f64 / splits as f64
}

/// Hansen (2005) SPA p-value that no strategy beats the benchmark;
/// `excess` is strategies x bars of (strategy - benchmark) returns, log
/// returns for a test of growth.
/// Consistent version: strategies far below zero are not recentred
/// (threshold sqrt(2 ln ln n)); the scale of each mean is estimated from
/// the same stationary-bootstrap resamples. NaN without bars.
pub fn spa_pvalue(excess: &[Vec<f64>], n_boot: usize, mean_block: f64, rng: &mut Rng) -> f64 {
    let bars = excess.first().map_or(0, |r| r.len());
    if excess.is_empty() || bars < 2 || n_boot == 0 {
        return f64::NAN;
    }
    let nf = bars as f64;
    let mean: Vec<f64> = excess.iter().map(|r| r.iter().sum::<f64>() / nf).collect();
    let boot: Vec<Vec<f64>> = (0..n_boot)
        .map(|_| {
            let idx = stationary_bootstrap_indices(bars, mean_block, rng);
            excess
                .iter()
                .map(|r| idx.iter().map(|&t| r[t]).sum::<f64>() / nf)
                .collect()
        })
        .collect();
    let omega: Vec<f64> = (0..excess.len())
        .map(|k| {
            let v = boot.iter().map(|b| (b[k] - mean[k]).powi(2)).sum::<f64>() / n_boot as f64;
            (nf * v).sqrt().max(1e-12)
        })
        .collect();
    let stat = |k: usize, x: f64| nf.sqrt() * x / omega[k];
    let observed = (0..excess.len())
        .map(|k| stat(k, mean[k]))
        .fold(0.0, f64::max);
    let threshold = -(2.0 * nf.ln().ln().max(0.0)).sqrt();
    let centre: Vec<f64> = (0..excess.len())
        .map(|k| {
            if stat(k, mean[k]) >= threshold {
                mean[k]
            } else {
                0.0
            }
        })
        .collect();
    let above = boot
        .iter()
        .filter(|b| {
            let t = (0..excess.len())
                .map(|k| stat(k, b[k] - centre[k]))
                .fold(0.0, f64::max);
            t >= observed
        })
        .count();
    above as f64 / n_boot as f64
}
