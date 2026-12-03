//! Descriptive analysis of one equity curve for the evaluation view:
//! drawdown, calendar years, rolling windows, volatility, exposure,
//! benchmark-relative and tail risk, today's money, and percentiles across
//! simulated paths. Returns are simple returns of the
//! equity as given (no new money: a backtest has none).

use crate::date::Date;
use crate::metrics::periods_per_year;
use crate::plan::quantile;

/// Equity over its running peak, minus 1 (<= 0).
pub fn drawdown(equity: &[f64]) -> Vec<f64> {
    let mut peak = f64::NEG_INFINITY;
    equity
        .iter()
        .map(|&x| {
            peak = peak.max(x);
            if peak > 0.0 {
                x / peak - 1.0
            } else {
                0.0
            }
        })
        .collect()
}

/// Return per calendar year, from the last bar of the year before (the
/// first bar for the first year) to the year's last bar; the first and last
/// year cover only the part inside the data.
pub fn calendar_years(equity: &[f64], dates: &[Date]) -> Vec<(i32, f64)> {
    let mut out = Vec::new();
    let mut base = 0;
    for t in 1..equity.len() {
        if t + 1 == equity.len() || dates[t + 1].year != dates[t].year {
            out.push((dates[t].year, equity[t] / equity[base] - 1.0));
            base = t;
        }
    }
    out
}

/// Total returns over every window of `years` calendar years (one per start
/// bar, ending at the first bar on or after the same date `years` later).
#[derive(Clone, Debug, PartialEq)]
pub struct Rolling {
    pub years: u32,
    pub windows: usize,
    pub worst: f64,
    pub median: f64,
    pub best: f64,
    /// Share of windows with a negative total return.
    pub share_losing: f64,
}

/// None when the data is shorter than one window.
pub fn rolling(equity: &[f64], dates: &[Date], years: u32) -> Option<Rolling> {
    let later = |d: Date| (0..years).fold(d, |d, _| d.plus_one_year());
    let mut returns = Vec::new();
    let mut j = 0;
    for i in 0..equity.len() {
        let target = later(dates[i]);
        while j < dates.len() && dates[j] < target {
            j += 1;
        }
        if j == dates.len() {
            break;
        }
        returns.push(equity[j] / equity[i] - 1.0);
    }
    if returns.is_empty() {
        return None;
    }
    let worst = returns.iter().copied().fold(f64::INFINITY, f64::min);
    let best = returns.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    Some(Rolling {
        years,
        windows: returns.len(),
        worst,
        median: quantile(&returns, 0.5),
        best,
        share_losing: returns.iter().filter(|r| **r < 0.0).count() as f64 / returns.len() as f64,
    })
}

/// Annualised sample standard deviation of the bar returns (annualised by
/// the observed bars per year, like `metrics`).
pub fn volatility(equity: &[f64], dates: &[Date]) -> f64 {
    let r: Vec<f64> = equity.windows(2).map(|w| w[1] / w[0] - 1.0).collect();
    if r.len() < 2 {
        return 0.0;
    }
    let m = r.iter().sum::<f64>() / r.len() as f64;
    let var = r.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / (r.len() - 1) as f64;
    (var * periods_per_year(equity.len(), dates)).sqrt()
}

fn mean(x: &[f64]) -> f64 {
    x.iter().sum::<f64>() / x.len() as f64
}

/// Sample standard deviation (n - 1).
fn sd(x: &[f64]) -> f64 {
    let m = mean(x);
    (x.iter().map(|v| (v - m) * (v - m)).sum::<f64>() / (x.len() - 1) as f64).sqrt()
}

/// Beta of the bar returns `r` on the benchmark's `b` (same bars) and the
/// annualised alpha, mean(r) - beta * mean(b) a bar times bars a year (no
/// cash rate subtracted).
pub fn beta_alpha(r: &[f64], b: &[f64], bars_per_year: f64) -> (f64, f64) {
    let (mr, mb) = (mean(r), mean(b));
    let cov: f64 = r.iter().zip(b).map(|(x, y)| (x - mr) * (y - mb)).sum();
    let var: f64 = b.iter().map(|y| (y - mb) * (y - mb)).sum();
    let beta = cov / var;
    (beta, (mr - beta * mb) * bars_per_year)
}

/// Annualised standard deviation of the bar return differences r - b.
pub fn tracking_error(r: &[f64], b: &[f64], bars_per_year: f64) -> f64 {
    let d: Vec<f64> = r.iter().zip(b).map(|(x, y)| x - y).collect();
    sd(&d) * bars_per_year.sqrt()
}

/// Annualised mean of r - b over the tracking error.
pub fn information_ratio(r: &[f64], b: &[f64], bars_per_year: f64) -> f64 {
    let d: Vec<f64> = r.iter().zip(b).map(|(x, y)| x - y).collect();
    mean(&d) * bars_per_year / tracking_error(r, b, bars_per_year)
}

/// Historical value at risk and conditional value at risk of one bar at
/// `level` (e.g. 0.95), as positive losses: minus the (1 - level) quantile,
/// and minus the mean of the returns at or below it.
pub fn var_cvar(r: &[f64], level: f64) -> (f64, f64) {
    let q = quantile(r, 1.0 - level);
    let tail: Vec<f64> = r.iter().copied().filter(|x| *x <= q).collect();
    (-q, -mean(&tail))
}

/// Per bar, the annualised volatility of the last `window_bars` bar returns
/// (annualised as `volatility`); NaN until the window is full.
pub fn rolling_volatility(equity: &[f64], dates: &[Date], window_bars: usize) -> Vec<f64> {
    let r: Vec<f64> = equity.windows(2).map(|w| w[1] / w[0] - 1.0).collect();
    let ppy = periods_per_year(equity.len(), dates);
    (0..equity.len())
        .map(|t| {
            if window_bars < 2 || t < window_bars {
                f64::NAN
            } else {
                sd(&r[t - window_bars..t]) * ppy.sqrt()
            }
        })
        .collect()
}

/// In money of the first date: each value divided by (1 + inflation) to the
/// years since then (days / 365.25).
pub fn deflate(values: &[f64], dates: &[Date], inflation: f64) -> Vec<f64> {
    values
        .iter()
        .zip(dates)
        .map(|(v, d)| v / (1.0 + inflation).powf((d.days() - dates[0].days()) as f64 / 365.25))
        .collect()
}

/// Invested share per window bar: the summed target weights the engine
/// holds on that bar (row t - 1 of the T x N `weights`, row 0 on bar 0).
pub fn exposure(weights: &[f64], n: usize, start: usize, end: usize) -> Vec<f64> {
    (start..end)
        .map(|t| {
            let r = t.max(1) - 1;
            weights[r * n..(r + 1) * n].iter().sum()
        })
        .collect()
}

/// A drawdown of the benchmark deeper than the threshold: from its peak
/// bar to the trough and to the first bar back at the peak (None: not
/// recovered by the end of the data).
#[derive(Clone, Debug, PartialEq)]
pub struct Crisis {
    pub peak: usize,
    pub trough: usize,
    pub recovery: Option<usize>,
    /// Trough over peak, minus 1 (< 0).
    pub depth: f64,
    pub name: Option<&'static str>,
}

/// (year, month)
type Month = (i32, u8);

/// Known crises, matched by the trough's date.
const CRISES: [(&str, Month, Month); 7] = [
    ("Black Monday", (1987, 10), (1988, 6)),
    ("Dot-com crash", (2000, 6), (2003, 6)),
    ("Financial crisis", (2008, 1), (2009, 12)),
    ("Euro crisis", (2011, 6), (2012, 6)),
    ("Crypto winter 2018", (2018, 1), (2019, 3)),
    ("Covid crash", (2020, 2), (2020, 12)),
    ("2022 bear market", (2022, 1), (2023, 3)),
];

/// Every drawdown of `prices` deeper than `threshold` (0.2 = 20 %), peak to
/// recovery or to the end, named when its trough falls in a known crisis.
/// NaN bars (not listed yet) are skipped.
pub fn crisis_windows(prices: &[f64], dates: &[Date], threshold: f64) -> Vec<Crisis> {
    let mut out = Vec::new();
    let mut peak: Option<usize> = None;
    let mut trough = 0;
    let close = |peak: usize, trough: usize, recovery: Option<usize>| {
        let depth = prices[trough] / prices[peak] - 1.0;
        (depth < -threshold).then(|| {
            let d = dates[trough];
            let name = CRISES
                .iter()
                .find(|(_, a, b)| *a <= (d.year, d.month) && (d.year, d.month) <= *b)
                .map(|c| c.0);
            Crisis {
                peak,
                trough,
                recovery,
                depth,
                name,
            }
        })
    };
    for (t, &x) in prices.iter().enumerate() {
        if !x.is_finite() {
            continue;
        }
        match peak {
            Some(p) if x < prices[p] => {
                if x < prices[trough] {
                    trough = t;
                }
            }
            _ => {
                if let Some(p) = peak.filter(|p| trough != *p) {
                    out.extend(close(p, trough, Some(t)));
                }
                peak = Some(t);
                trough = t;
            }
        }
    }
    if let Some(p) = peak.filter(|p| trough != *p) {
        out.extend(close(p, trough, None));
    }
    out
}

/// Per quantile in `qs`, the quantile across `paths` (equal lengths) at each
/// index of `at`.
pub fn path_quantiles(paths: &[Vec<f64>], at: &[usize], qs: &[f64]) -> Vec<Vec<f64>> {
    let mut out = vec![Vec::with_capacity(at.len()); qs.len()];
    let mut column = Vec::with_capacity(paths.len());
    for &t in at {
        column.clear();
        column.extend(paths.iter().map(|p| p[t]));
        for (o, q) in out.iter_mut().zip(qs) {
            o.push(quantile(&column, *q));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn days(n: usize, from: Date) -> Vec<Date> {
        (0..n).map(|k| from.add_days(k as i64)).collect()
    }

    #[test]
    fn drawdown_from_the_running_peak() {
        let dd = drawdown(&[100.0, 120.0, 90.0, 130.0, 117.0]);
        let want = [0.0, 0.0, -0.25, 0.0, -0.1];
        assert!(dd.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-12));
    }

    #[test]
    fn calendar_years_chain_from_year_ends() {
        let d = |y, m, day| Date::new(y, m, day).unwrap();
        let dates = [
            d(2020, 6, 1),
            d(2020, 12, 31),
            d(2021, 6, 1),
            d(2021, 12, 31),
            d(2022, 3, 1),
        ];
        let eq = [100.0, 110.0, 99.0, 121.0, 133.1];
        let years = calendar_years(&eq, &dates);
        let want = [(2020, 0.1), (2021, 0.1), (2022, 0.1)];
        assert_eq!(years.len(), 3);
        for ((y, r), (wy, wr)) in years.iter().zip(want) {
            assert_eq!(*y, wy);
            assert!((r - wr).abs() < 1e-12, "{y}: {r}");
        }
        let prod: f64 = years.iter().map(|(_, r)| 1.0 + r).product();
        assert!((prod - eq[4] / eq[0]).abs() < 1e-12);
    }

    #[test]
    fn rolling_windows_end_a_calendar_year_later() {
        // Daily bars over three years, growing 10 % a year then falling.
        let dates = days(3 * 365 + 1, Date::new(2019, 1, 1).unwrap());
        let eq: Vec<f64> = (0..dates.len())
            .map(|t| {
                if t <= 730 {
                    1.1f64.powf(t as f64 / 365.0)
                } else {
                    1.21 * 0.999f64.powi(t as i32 - 730)
                }
            })
            .collect();
        let r = rolling(&eq, &dates, 1).unwrap();
        // Starts 2019-01-01 .. 2021-12-31 that end on or before the last bar.
        let last = dates[dates.len() - 1];
        let n = dates.iter().filter(|d| d.plus_one_year() <= last).count();
        assert_eq!(r.windows, n);
        assert!((r.best - 0.1).abs() < 1e-3, "{}", r.best);
        assert!(r.worst < -0.2 && r.share_losing > 0.0 && r.share_losing < 1.0);
        assert!(rolling(&eq, &dates, 5).is_none());
    }

    #[test]
    fn volatility_of_alternating_returns() {
        // +1 %, -1 % on 365.25 bars a year: std = 0.01 * sqrt(n / (n - 1)).
        let mut eq = vec![1.0];
        for k in 0..1000 {
            let last = eq[eq.len() - 1];
            eq.push(last * if k % 2 == 0 { 1.01 } else { 0.99 });
        }
        let dates = days(eq.len(), Date::new(2000, 1, 1).unwrap());
        let ppy = 1000.0 / (1000.0 / 365.25);
        let r: Vec<f64> = eq.windows(2).map(|w| w[1] / w[0] - 1.0).collect();
        let m = r.iter().sum::<f64>() / 1000.0;
        let sd = (r.iter().map(|x| (x - m).powi(2)).sum::<f64>() / 999.0).sqrt();
        assert!((volatility(&eq, &dates) - sd * f64::sqrt(ppy)).abs() < 1e-12);
    }

    #[test]
    fn exposure_lags_the_target_by_one_bar() {
        // 4 bars x 2 assets.
        let w = [0.5, 0.5, 0.0, 0.0, 1.0, 0.0, 0.2, 0.3];
        assert_eq!(exposure(&w, 2, 0, 4), vec![1.0, 1.0, 0.0, 1.0]);
        assert_eq!(exposure(&w, 2, 2, 4), vec![0.0, 1.0]);
    }

    #[test]
    fn crisis_windows_finds_each_drawdown_beyond_threshold() {
        // 100 -> 70 (-30 %) -> back to 100 at bar 4; dip to 90 (-10 %);
        // new peak 120 at bar 7 -> 84 (-30 %) and no recovery.
        let p = [
            100.0, 85.0, 70.0, 90.0, 100.0, 90.0, 110.0, 120.0, 100.0, 84.0, 100.0,
        ];
        let dates = days(p.len(), Date::new(2015, 1, 1).unwrap());
        let c = crisis_windows(&p, &dates, 0.2);
        assert_eq!(c.len(), 2, "{c:?}");
        assert_eq!((c[0].peak, c[0].trough, c[0].recovery), (0, 2, Some(4)));
        assert!((c[0].depth + 0.3).abs() < 1e-12);
        assert_eq!((c[1].peak, c[1].trough, c[1].recovery), (7, 9, None));
        assert!((c[1].depth + 0.3).abs() < 1e-12);
        assert!(c.iter().all(|x| x.name.is_none()));
    }

    #[test]
    fn crisis_names_match_known_dates() {
        let d = |y, m, day| Date::new(y, m, day).unwrap();
        let dates = [
            d(2007, 10, 1),
            d(2009, 3, 1),
            d(2013, 1, 1),
            d(2020, 2, 19),
            d(2020, 3, 23),
            d(2021, 1, 1),
        ];
        let p = [100.0, 50.0, 101.0, 120.0, 80.0, 130.0];
        let names: Vec<_> = crisis_windows(&p, &dates, 0.2)
            .iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(names, vec![Some("Financial crisis"), Some("Covid crash")]);
    }

    #[test]
    fn path_quantiles_per_step() {
        let paths: Vec<Vec<f64>> = (0..11).map(|k| vec![1.0, k as f64]).collect();
        let q = path_quantiles(&paths, &[0, 1], &[0.1, 0.5, 0.9]);
        assert_eq!(q, vec![vec![1.0, 1.0], vec![1.0, 5.0], vec![1.0, 9.0]]);
    }

    /// Alternating +1 % / -1 % on top of `base`.
    fn wiggle(base: &[f64]) -> Vec<f64> {
        base.iter()
            .enumerate()
            .map(|(k, b)| b + if k % 2 == 0 { 0.01 } else { -0.01 })
            .collect()
    }

    #[test]
    fn beta_of_benchmark_is_one_alpha_zero() {
        let b: Vec<f64> = (0..500)
            .map(|k| ((k * 37 % 11) as f64 - 5.0) / 300.0)
            .collect();
        let (beta, alpha) = beta_alpha(&b, &b, 252.0);
        assert!((beta - 1.0).abs() < 1e-12 && alpha.abs() < 1e-12);
        let r: Vec<f64> = b.iter().map(|x| 2.0 * x + 0.0002).collect();
        let (beta, alpha) = beta_alpha(&r, &b, 252.0);
        assert!((beta - 2.0).abs() < 1e-12, "{beta}");
        assert!((alpha - 0.0002 * 252.0).abs() < 1e-12, "{alpha}");
    }

    #[test]
    fn tracking_error_zero_for_identical() {
        let b: Vec<f64> = (0..300).map(|k| (k % 7) as f64 / 1000.0).collect();
        assert_eq!(tracking_error(&b, &b, 252.0), 0.0);
        // Differences +-1 % on 300 bars: sd 0.01 * sqrt(300 / 299).
        let r = wiggle(&b);
        let want = 0.01 * (300.0f64 / 299.0).sqrt() * 252f64.sqrt();
        assert!((tracking_error(&r, &b, 252.0) - want).abs() < 1e-12);
    }

    #[test]
    fn information_ratio_is_excess_over_tracking_error() {
        let b = vec![0.0; 300];
        let r: Vec<f64> = wiggle(&b).iter().map(|x| x + 0.001).collect();
        let te = 0.01 * (300.0f64 / 299.0).sqrt() * 252f64.sqrt();
        let ir = information_ratio(&r, &b, 252.0);
        assert!((ir - 0.001 * 252.0 / te).abs() < 1e-9, "{ir}");
    }

    #[test]
    fn var_cvar_on_known_sample() {
        // -10 %, -9 %, ..., +9 %: the 10 % quantile is -8.1 % (linear), the
        // two returns at or below it average -9.5 %.
        let r: Vec<f64> = (0..20).map(|k| (k as f64 - 10.0) / 100.0).rev().collect();
        let (var, cvar) = var_cvar(&r, 0.9);
        assert!((var - 0.081).abs() < 1e-12, "{var}");
        assert!((cvar - 0.095).abs() < 1e-12, "{cvar}");
    }

    #[test]
    fn rolling_volatility_warms_up_then_matches_the_window() {
        let mut eq = vec![1.0];
        for k in 0..400 {
            let last = eq[eq.len() - 1];
            eq.push(last * if k % 2 == 0 { 1.01 } else { 0.99 });
        }
        let dates = days(eq.len(), Date::new(2000, 1, 1).unwrap());
        let v = rolling_volatility(&eq, &dates, 100);
        assert_eq!(v.len(), eq.len());
        assert!(v[..100].iter().all(|x| x.is_nan()));
        let ppy = periods_per_year(eq.len(), &dates);
        let r: Vec<f64> = eq.windows(2).map(|w| w[1] / w[0] - 1.0).collect();
        let w = &r[r.len() - 100..];
        let m = w.iter().sum::<f64>() / 100.0;
        let sd = (w.iter().map(|x| (x - m).powi(2)).sum::<f64>() / 99.0).sqrt();
        assert!((v[eq.len() - 1] - sd * ppy.sqrt()).abs() < 1e-12);
    }

    #[test]
    fn deflate_divides_by_the_price_level_since_the_start() {
        let d = |y, m, day| Date::new(y, m, day).unwrap();
        let dates = [d(2020, 1, 1), d(2024, 1, 1)]; // 1461 days: 4 years
        let real = deflate(&[100.0, 100.0], &dates, 0.02);
        assert_eq!(real[0], 100.0);
        assert!((real[1] - 100.0 / 1.02f64.powi(4)).abs() < 1e-12);
    }
}
