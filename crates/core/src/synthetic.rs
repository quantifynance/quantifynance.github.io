//! Synthetic markets for the bench: possible futures after the window that
//! history did not produce. The history up to the window end stays real
//! (signals warm up on it), then `years` of generated bars follow on the
//! calendar of `bootstrap::future_dates`; the window of each result is the
//! last real bar plus the generated bars, like `bootstrap::resampled_future`.
//!
//! - `Parametric`: multivariate Student-t log returns with the window's
//!   mean and covariance (all assets and their signal prices jointly).
//! - `RegimeSwitch`: two states, calm and turbulent (the first asset's
//!   21-bar volatility below or above its median), a Markov chain with the
//!   transition rates seen in the window; each bar is drawn from the
//!   window's bars of the current state.
//! - `Stagnation`: the window's returns from a random start, wrapping, all
//!   shifted by the same log return so the first asset earns `annual`.
//! - `Wraparound`: the window's returns from a random start, wrapping
//!   around the end, each used once while `years` fits in the window.
//!
//! The cash rate stays at the window's last rate (wraparound and
//! stagnation: the rate of each drawn bar).

use serde::{Deserialize, Serialize};

use crate::bootstrap::{future_dates, resampled_future};
use crate::date::Date;
use crate::engine::Market;
use crate::rng::Rng;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Synthetic {
    Parametric { years: u32, nu: f64 },
    RegimeSwitch { years: u32 },
    Stagnation { years: u32, annual: f64 },
    Wraparound { years: u32 },
}

impl Synthetic {
    pub fn name(&self) -> String {
        match self {
            Synthetic::Parametric { years, nu } => format!("Student-t ({nu} df), {years} y"),
            Synthetic::RegimeSwitch { years } => format!("Calm and turbulent regimes, {years} y"),
            Synthetic::Stagnation { years, annual } => {
                format!("Stagnation at {:.0}% a year, {years} y", annual * 100.0)
            }
            Synthetic::Wraparound { years } => format!("History from a random start, {years} y"),
        }
    }

    pub fn years(&self) -> u32 {
        match self {
            Synthetic::Parametric { years, .. }
            | Synthetic::RegimeSwitch { years }
            | Synthetic::Stagnation { years, .. }
            | Synthetic::Wraparound { years } => *years,
        }
    }
}

/// `n` markets of kind `s` after `m`'s window.
pub fn synthetic_paths(
    m: &Market,
    s: &Synthetic,
    n: usize,
    rng: &mut Rng,
) -> Result<Vec<Market>, String> {
    if m.window_end() < m.start + 2 {
        return Err("synthetic: the window has no bar returns".into());
    }
    let cols = Columns::of(m);
    let returns = cols.rets.len();
    if returns < 30 {
        return Err(format!(
            "synthetic: the window has {returns} bar returns with every asset listed, 30 or more needed"
        ));
    }
    let last = m.dates[m.window_end() - 1];
    let until = (0..s.years()).fold(last, |d, _| d.plus_one_year());
    let horizon = future_dates(m).take_while(|d| *d <= until).count();
    if horizon == 0 {
        return Err("synthetic: years must be > 0".into());
    }
    let mut out = Vec::with_capacity(n);
    match s {
        Synthetic::Wraparound { .. } => {
            for _ in 0..n {
                let k0 = rng.below(returns);
                let idx: Vec<usize> = (0..horizon)
                    .map(|k| cols.bars[(k0 + k) % returns])
                    .collect();
                out.push(resampled_future(m, &idx));
            }
        }
        Synthetic::Stagnation { annual, .. } => {
            if *annual <= -1.0 {
                return Err("synthetic: stagnation return must be above -100%".into());
            }
            let span = (future_dates(m).nth(horizon - 1).unwrap().days() - last.days()) as f64;
            let target = (1.0 + annual).ln() * span / 365.25;
            for _ in 0..n {
                let k0 = rng.below(returns);
                let rows: Vec<usize> = (0..horizon).map(|k| (k0 + k) % returns).collect();
                let mut r: Vec<Vec<f64>> = rows.iter().map(|&j| cols.rets[j].clone()).collect();
                let drift: f64 = r.iter().map(|x| x[0]).sum::<f64>();
                let shift = (target - drift) / horizon as f64;
                r.iter_mut().flatten().for_each(|x| *x += shift);
                let rate = cols.drawn_rate(m, &rows);
                out.push(append(m, &cols, &r, rate));
            }
        }
        Synthetic::Parametric { nu, .. } => {
            if nu.is_nan() || *nu <= 2.0 {
                return Err("synthetic: Student-t degrees of freedom must be > 2".into());
            }
            let fit = Gaussian::fit(&cols.rets, &cols.live);
            for _ in 0..n {
                let r: Vec<Vec<f64>> = (0..horizon)
                    .map(|_| {
                        let w = 2.0 * gamma(nu / 2.0, rng);
                        fit.draw(((nu - 2.0) / w).sqrt(), rng)
                    })
                    .collect();
                out.push(append(m, &cols, &r, cols.last_rate(m, horizon)));
            }
        }
        Synthetic::RegimeSwitch { .. } => {
            let states = regimes(&cols.rets);
            let pick: [Vec<usize>; 2] = [0, 1].map(|s| {
                let v: Vec<usize> = (0..returns).filter(|t| states[*t] == s).collect();
                if v.is_empty() {
                    (0..returns).collect()
                } else {
                    v
                }
            });
            let stay = [0, 1].map(|s| {
                let from = states[..returns - 1].iter().filter(|x| **x == s).count();
                let kept = states.windows(2).filter(|w| w[0] == s && w[1] == s).count();
                if from == 0 {
                    1.0
                } else {
                    kept as f64 / from as f64
                }
            });
            for _ in 0..n {
                let mut state = states[returns - 1];
                let rows: Vec<usize> = (0..horizon)
                    .map(|_| {
                        if rng.uniform() >= stay[state] {
                            state = 1 - state;
                        }
                        pick[state][rng.below(pick[state].len())]
                    })
                    .collect();
                let r: Vec<Vec<f64>> = rows.iter().map(|&j| cols.rets[j].clone()).collect();
                out.push(append(m, &cols, &r, cols.last_rate(m, horizon)));
            }
        }
    }
    Ok(out)
}

/// The window's log returns per bar over the asset prices, then the signal
/// prices if any; `live`: columns with a finite price at the window end.
/// Only bars where every live column has a finite return are kept (an asset
/// listed inside the window would otherwise carry NaN into every path);
/// `bars[k]`: the window bar return of row k.
struct Columns {
    rets: Vec<Vec<f64>>,
    bars: Vec<usize>,
    live: Vec<bool>,
}

impl Columns {
    fn of(m: &Market) -> Columns {
        let (s, e, n) = (m.start, m.window_end(), m.asset_keys.len());
        let series: Vec<&[f64]> = std::iter::once(&m.prices[..])
            .chain(m.signal_prices.as_deref())
            .collect();
        let at = |t: usize| -> Vec<f64> {
            series
                .iter()
                .flat_map(|p| p[t * n..(t + 1) * n].iter().copied())
                .collect()
        };
        let live: Vec<bool> = at(e - 1).iter().map(|x| x.is_finite()).collect();
        let (bars, rets) = (s..e - 1)
            .map(|t| {
                let r: Vec<f64> = at(t)
                    .iter()
                    .zip(at(t + 1))
                    .map(|(a, b)| (b / a).ln())
                    .collect();
                (t - s, r)
            })
            .filter(|(_, r)| r.iter().zip(&live).all(|(x, l)| !l || x.is_finite()))
            .unzip();
        Columns { rets, bars, live }
    }

    fn last_rate(&self, m: &Market, horizon: usize) -> Option<Vec<f64>> {
        let e = m.window_end();
        m.cash_rate.as_ref().map(|r| vec![r[e - 1]; horizon])
    }

    fn drawn_rate(&self, m: &Market, rows: &[usize]) -> Option<Vec<f64>> {
        m.cash_rate
            .as_ref()
            .map(|r| rows.iter().map(|&j| r[m.start + self.bars[j]]).collect())
    }
}

/// `m` up to its window end, then one bar per row of log returns `r`
/// (columns as in `Columns`) on the dates of `future_dates`.
fn append(m: &Market, cols: &Columns, r: &[Vec<f64>], rate: Option<Vec<f64>>) -> Market {
    let (e, n) = (m.window_end(), m.asset_keys.len());
    let mut dates: Vec<Date> = m.dates[..e].to_vec();
    dates.extend(future_dates(m).take(r.len()));
    let path = |prices: &[f64], offset: usize| {
        let mut out = prices[..e * n].to_vec();
        for row in r {
            let prev = out.len() - n;
            for i in 0..n {
                let x = if cols.live[offset + i] {
                    out[prev + i] * row[offset + i].exp()
                } else {
                    f64::NAN
                };
                out.push(x);
            }
        }
        out
    };
    let cash_rate = rate.map(|drawn| {
        let full = m.cash_rate.as_ref().unwrap();
        let mut out = full[..e - 1].to_vec();
        out.extend(drawn);
        out.push(out[out.len() - 1]);
        out
    });
    Market {
        dates,
        asset_keys: m.asset_keys.clone(),
        prices: path(&m.prices, 0),
        cash_rate,
        signal_prices: m.signal_prices.as_deref().map(|p| path(p, n)),
        start: e - 1,
        end: None,
    }
}

/// Mean and Cholesky factor of the covariance of the live columns.
struct Gaussian {
    live: Vec<usize>,
    width: usize,
    mean: Vec<f64>,
    chol: Vec<Vec<f64>>,
}

impl Gaussian {
    fn fit(rets: &[Vec<f64>], live: &[bool]) -> Gaussian {
        let idx: Vec<usize> = (0..live.len()).filter(|c| live[*c]).collect();
        let rows: Vec<Vec<f64>> = rets
            .iter()
            .map(|r| idx.iter().map(|&c| r[c]).collect::<Vec<f64>>())
            .collect();
        let k = idx.len();
        let t = rows.len() as f64;
        let mean: Vec<f64> = (0..k)
            .map(|c| rows.iter().map(|r| r[c]).sum::<f64>() / t)
            .collect();
        let mut cov = vec![vec![0.0; k]; k];
        for r in &rows {
            for a in 0..k {
                for b in 0..k {
                    cov[a][b] += (r[a] - mean[a]) * (r[b] - mean[b]) / (t - 1.0);
                }
            }
        }
        Gaussian {
            live: idx,
            width: live.len(),
            mean,
            chol: cholesky(&cov),
        }
    }

    /// One row of log returns: mean + scale x L z (NaN in dead columns).
    fn draw(&self, scale: f64, rng: &mut Rng) -> Vec<f64> {
        let z: Vec<f64> = (0..self.mean.len()).map(|_| normal(rng)).collect();
        let mut row = vec![f64::NAN; self.width];
        for (a, &c) in self.live.iter().enumerate() {
            let lz: f64 = (0..=a).map(|b| self.chol[a][b] * z[b]).sum();
            row[c] = self.mean[a] + scale * lz;
        }
        row
    }
}

/// Lower Cholesky factor; a pivot that is not positive (perfectly
/// correlated columns, e.g. an asset and its own signal price) is set to 0.
fn cholesky(a: &[Vec<f64>]) -> Vec<Vec<f64>> {
    let k = a.len();
    let mut l = vec![vec![0.0; k]; k];
    for i in 0..k {
        for j in 0..=i {
            let s: f64 = (0..j).map(|p| l[i][p] * l[j][p]).sum();
            if i == j {
                l[i][i] = (a[i][i] - s).max(0.0).sqrt();
            } else if l[j][j] > 0.0 {
                l[i][j] = (a[i][j] - s) / l[j][j];
            }
        }
    }
    l
}

fn normal(rng: &mut Rng) -> f64 {
    let u = 1.0 - rng.uniform();
    (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * rng.uniform()).cos()
}

/// Gamma(shape, 1) by Marsaglia and Tsang (2000); shape < 1 boosted.
fn gamma(shape: f64, rng: &mut Rng) -> f64 {
    if shape < 1.0 {
        return gamma(shape + 1.0, rng) * (1.0 - rng.uniform()).powf(1.0 / shape);
    }
    let d = shape - 1.0 / 3.0;
    let c = 1.0 / (9.0 * d).sqrt();
    loop {
        let x = normal(rng);
        let v = (1.0 + c * x).powi(3);
        if v <= 0.0 {
            continue;
        }
        let u = 1.0 - rng.uniform();
        if u.ln() < 0.5 * x * x + d - d * v + d * v.ln() {
            return d * v;
        }
    }
}

/// 1 where the first column's trailing 21-bar volatility is above its
/// median over the window, else 0.
fn regimes(rets: &[Vec<f64>]) -> Vec<usize> {
    const W: usize = 21;
    let x: Vec<f64> = rets
        .iter()
        .map(|r| if r[0].is_finite() { r[0] } else { 0.0 })
        .collect();
    let vol: Vec<f64> = (0..x.len())
        .map(|t| {
            let w = &x[t.saturating_sub(W - 1)..=t];
            let m = w.iter().sum::<f64>() / w.len() as f64;
            w.iter().map(|v| (v - m).powi(2)).sum::<f64>() / w.len() as f64
        })
        .collect();
    let mut sorted = vol.clone();
    sorted.sort_by(f64::total_cmp);
    let median = sorted[sorted.len() / 2];
    vol.iter().map(|v| usize::from(*v > median)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Daily bars from 2023-01-01, two assets with random log returns
    /// (mean 0.0004 / 0.0001, sd 0.01 / 0.004), a cash rate.
    fn market(bars: usize, seed: u64) -> Market {
        let mut rng = Rng::new(seed);
        let d0 = Date::new(2023, 1, 1).unwrap();
        let mut p = [100.0, 50.0];
        let mut prices = Vec::new();
        for t in 0..bars {
            if t > 0 {
                p[0] *= (0.0004 + 0.01 * normal(&mut rng)).exp();
                p[1] *= (0.0001 + 0.004 * normal(&mut rng)).exp();
            }
            prices.extend(p);
        }
        Market {
            dates: (0..bars).map(|k| d0.add_days(k as i64)).collect(),
            asset_keys: vec!["a".into(), "b".into()],
            prices,
            cash_rate: Some((0..bars).map(|t| 0.01 + t as f64 * 1e-6).collect()),
            signal_prices: None,
            start: 0,
            end: None,
        }
    }

    fn window_logs(m: &Market, i: usize) -> Vec<f64> {
        let n = m.asset_keys.len();
        (m.start..m.window_end() - 1)
            .map(|t| (m.prices[(t + 1) * n + i] / m.prices[t * n + i]).ln())
            .collect()
    }

    fn mean_sd(x: &[f64]) -> (f64, f64) {
        let m = x.iter().sum::<f64>() / x.len() as f64;
        let v = x.iter().map(|v| (v - m).powi(2)).sum::<f64>() / (x.len() - 1) as f64;
        (m, v.sqrt())
    }

    #[test]
    fn parametric_matches_target_moments() {
        let m = market(1500, 1);
        let s = Synthetic::Parametric { years: 2, nu: 5.0 };
        let paths = synthetic_paths(&m, &s, 200, &mut Rng::new(2)).unwrap();
        for i in 0..2 {
            let (want_m, want_sd) = mean_sd(&window_logs(&m, i));
            let all: Vec<f64> = paths.iter().flat_map(|p| window_logs(p, i)).collect();
            let (got_m, got_sd) = mean_sd(&all);
            assert!(
                (got_sd / want_sd - 1.0).abs() < 0.03,
                "{i}: sd {got_sd} vs {want_sd}"
            );
            assert!(
                (got_m - want_m).abs() < 0.05 * want_sd,
                "{i}: mean {got_m} vs {want_m}"
            );
        }
        // Fat tails: more than the normal 0.27 % of bars beyond 3 sd.
        let all: Vec<f64> = paths.iter().flat_map(|p| window_logs(p, 0)).collect();
        let (mu, sd) = mean_sd(&all);
        let tails = all.iter().filter(|x| (*x - mu).abs() > 3.0 * sd).count() as f64;
        assert!(
            tails / all.len() as f64 > 0.006,
            "{}",
            tails / all.len() as f64
        );
    }

    #[test]
    fn wraparound_keeps_every_return_once() {
        // 731 daily bars to 2024-12-31: 730 returns; two years on is 730 days.
        let m = market(731, 3);
        let s = Synthetic::Wraparound { years: 2 };
        let p = &synthetic_paths(&m, &s, 1, &mut Rng::new(4)).unwrap()[0];
        assert_eq!(p.window_end() - p.start - 1, 730);
        assert_eq!(&p.dates[..731], &m.dates[..]);
        let sorted = |mut v: Vec<f64>| {
            v.sort_by(f64::total_cmp);
            v
        };
        let (a, b) = (sorted(window_logs(&m, 0)), sorted(window_logs(p, 0)));
        assert!(a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-12));
    }

    #[test]
    fn stagnation_period_has_target_return() {
        let m = market(1500, 5);
        let s = Synthetic::Stagnation {
            years: 3,
            annual: 0.01,
        };
        for p in synthetic_paths(&m, &s, 5, &mut Rng::new(6)).unwrap() {
            let (a, e) = (p.start, p.window_end() - 1);
            let years = (p.dates[e].days() - p.dates[a].days()) as f64 / 365.25;
            let total = p.prices[e * 2] / p.prices[a * 2];
            assert!((total - 1.01f64.powf(years)).abs() < 1e-9, "{total}");
            assert!((years - 3.0).abs() < 0.01);
        }
    }

    #[test]
    fn deterministic_in_seed() {
        let m = market(600, 7);
        let kinds = [
            Synthetic::Parametric { years: 1, nu: 4.0 },
            Synthetic::RegimeSwitch { years: 1 },
            Synthetic::Stagnation {
                years: 1,
                annual: 0.0,
            },
            Synthetic::Wraparound { years: 1 },
        ];
        for s in &kinds {
            let run = |seed| synthetic_paths(&m, s, 3, &mut Rng::new(seed)).unwrap();
            let (a, b, c) = (run(1), run(1), run(2));
            assert_eq!(a, b, "{s:?}");
            assert_ne!(a, c, "{s:?}");
            let p = &a[0];
            assert_eq!(p.prices.len(), p.dates.len() * 2);
            assert_eq!(p.cash_rate.as_ref().unwrap().len(), p.dates.len());
            assert!(p.prices.iter().all(|x| x.is_finite() && *x > 0.0));
        }
    }

    #[test]
    fn asset_listed_inside_the_window_stays_finite() {
        // "a" is listed from bar 300 on, "b" throughout: no kind may draw
        // a bar from before the listing.
        let mut m = market(1500, 8);
        (0..300).for_each(|t| m.prices[t * 2] = f64::NAN);
        let kinds = [
            Synthetic::Parametric { years: 3, nu: 5.0 },
            Synthetic::RegimeSwitch { years: 3 },
            Synthetic::Stagnation {
                years: 3,
                annual: 0.01,
            },
            Synthetic::Wraparound { years: 3 },
        ];
        for s in &kinds {
            for p in synthetic_paths(&m, s, 20, &mut Rng::new(9)).unwrap() {
                let future = &p.prices[p.start * 2..];
                assert!(future.iter().all(|x| x.is_finite()), "{s:?}");
            }
        }
    }
}
