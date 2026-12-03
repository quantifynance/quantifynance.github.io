//! A daily-reset leveraged fund projected back from its 1x index, the fund's cost gap fitted on the overlap
//! with the real ETF, and the two spliced into one traded series.

use serde::{Deserialize, Serialize};

use crate::date::Date;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LeverCurrency {
    Eur,
    Usd,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct LeverSpec {
    pub factor: f64,
    /// The currency the index is levered and financed in.
    pub currency: LeverCurrency,
    /// Annual decimal, as the gap: both are charged per day.
    pub ter: f64,
    pub gap: f64,
}

fn days_in_year(y: i32) -> f64 {
    let first = |y| Date::new(y, 1, 1).unwrap().days();
    (first(y + 1) - first(y)) as f64
}

/// Years from `a` to `b`, each calendar day counted in its own year's
/// length (365 or 366): a calendar-day series accrues day by day, a weekday
/// one the same over a weekend.
fn year_fraction(a: Date, b: Date) -> f64 {
    let mut out = 0.0;
    let mut from = a.days();
    for y in a.year..=b.year {
        let end = Date::new(y + 1, 1, 1).unwrap().days().min(b.days() + 1) - 1;
        let start = (from + 1).max(Date::new(y, 1, 1).unwrap().days());
        if end >= start {
            out += (end - start + 1) as f64 / days_in_year(y);
        }
        from = from.max(end);
    }
    out
}

/// Each bar f x the index return minus (f - 1) x the financing rate and the
/// costs, both accrued over the days since the previous bar; a bar below
/// -1/f wipes the fund out. `index` in the lever currency (NaN: no price
/// that day), `rate` the annual financing rate per bar in that currency,
/// `eur_per_usd` per bar to convert a USD lever into EUR (None: the result
/// stays in the lever currency). Prices start at 100 on the first finite
/// index bar, NaN where the index has none.
pub fn project(
    dates: &[Date],
    index: &[f64],
    rate: &[f64],
    eur_per_usd: Option<&[f64]>,
    spec: &LeverSpec,
) -> Result<Vec<f64>, String> {
    let n = dates.len();
    if index.len() != n || rate.len() != n || eur_per_usd.is_some_and(|x| x.len() != n) {
        return Err("leverage: dates, index, rate and FX differ in length".into());
    }
    if !(1.5..=3.0).contains(&spec.factor) {
        return Err(format!("leverage: factor {} outside 1.5 to 3", spec.factor));
    }
    if eur_per_usd.is_some() && spec.currency == LeverCurrency::Eur {
        return Err("leverage: an EUR lever needs no EUR/USD rate".into());
    }
    let bars: Vec<usize> = (0..n)
        .filter(|&t| index[t].is_finite() && index[t] > 0.0)
        .collect();
    if bars.len() < 2 {
        return Err("leverage: the index has fewer than two prices".into());
    }
    let mut gaps: Vec<i64> = bars
        .windows(2)
        .map(|w| dates[w[1]].days() - dates[w[0]].days())
        .collect();
    gaps.sort_unstable();
    if gaps[gaps.len() / 2] > 5 {
        return Err(
            "leverage: the index needs daily prices (a daily-reset fund loses to volatility day by day; weekly or monthly data hide it)"
                .into(),
        );
    }
    let f = spec.factor;
    let mut out = vec![f64::NAN; n];
    out[bars[0]] = 100.0;
    for w in bars.windows(2) {
        let (s, t) = (w[0], w[1]);
        if !rate[t].is_finite() {
            return Err(format!("leverage: no financing rate on {}", dates[t]));
        }
        let years = year_fraction(dates[s], dates[t]);
        let r1 = index[t] / index[s] - 1.0;
        let mut r = f * r1 - (f - 1.0) * rate[t] * years - (spec.ter + spec.gap) * years;
        if let Some(fx) = eur_per_usd {
            if !(fx[s].is_finite() && fx[t].is_finite()) {
                return Err(format!("leverage: no EUR/USD rate on {}", dates[t]));
            }
            r = (1.0 + r) * (fx[t] / fx[s]) - 1.0;
        }
        out[t] = out[s] * (1.0 + r).max(0.0);
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GapFit {
    /// Annual return by which the real fund trails the projection.
    pub gap: f64,
    /// Annualised standard deviation of the daily log differences.
    pub tracking_error: f64,
    /// Largest distance of the real fund from the projection with the gap.
    pub max_deviation: f64,
    pub years: f64,
}

/// The gap on the bars where both are priced: their log difference over
/// the overlap per year (the mean daily difference, annualised). `None`
/// below 60 overlapping bars. `dates` belong to both series.
pub fn fit_gap(dates: &[Date], projected: &[f64], real: &[f64]) -> Option<GapFit> {
    let ok = |x: f64| x.is_finite() && x > 0.0;
    let bars: Vec<usize> = (0..dates.len().min(projected.len()).min(real.len()))
        .filter(|&t| ok(projected[t]) && ok(real[t]))
        .collect();
    if bars.len() < 60 {
        return None;
    }
    let o = bars[0];
    let x = |t: usize| (real[t] / real[o]).ln() - (projected[t] / projected[o]).ln();
    let at = |t: usize| (dates[t].days() - dates[o].days()) as f64 / 365.25;
    let last = *bars.last().unwrap();
    let years = at(last);
    let gap = -x(last) / years;
    let diffs: Vec<f64> = bars.windows(2).map(|w| x(w[1]) - x(w[0])).collect();
    let mean = diffs.iter().sum::<f64>() / diffs.len() as f64;
    let var = diffs.iter().map(|d| (d - mean).powi(2)).sum::<f64>() / (diffs.len() - 1) as f64;
    let max_deviation = bars
        .iter()
        .map(|&t| (x(t) + gap * at(t)).exp_m1().abs())
        .fold(0.0, f64::max);
    Some(GapFit {
        gap,
        tracking_error: (var * diffs.len() as f64 / years).sqrt(),
        max_deviation,
        years,
    })
}

/// The real fund from its first to its last price, the projection before
/// and after it, scaled to meet the real price at each end (on the nearest
/// projected bar inside).
pub fn splice(projected: &[f64], real: &[f64]) -> Vec<f64> {
    let Some(join) = real.iter().position(|x| x.is_finite() && *x > 0.0) else {
        return projected.to_vec();
    };
    let Some(base) = (0..=join.min(projected.len().saturating_sub(1)))
        .rev()
        .find(|&t| projected[t].is_finite() && projected[t] > 0.0)
    else {
        return real.to_vec();
    };
    let scale = real[join] / projected[base];
    let end = real
        .iter()
        .rposition(|x| x.is_finite() && *x > 0.0)
        .unwrap();
    let after = (join..=end.min(projected.len().saturating_sub(1)))
        .rev()
        .find(|&t| projected[t].is_finite() && projected[t] > 0.0)
        .map_or(f64::NAN, |t| real[end] / projected[t]);
    projected[..join]
        .iter()
        .map(|p| p * scale)
        .chain(real[join..=end].iter().copied())
        .chain(projected.iter().skip(end + 1).map(|p| p * after))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rng::Rng;

    fn weekdays(n: usize) -> Vec<Date> {
        let mut d = Date::new(2020, 1, 1).unwrap();
        let mut out = Vec::new();
        while out.len() < n {
            if d.weekday() < 5 {
                out.push(d);
            }
            d = d.add_days(1);
        }
        out
    }

    const EUR2: LeverSpec = LeverSpec {
        factor: 2.0,
        currency: LeverCurrency::Eur,
        ter: 0.0,
        gap: 0.0,
    };

    #[test]
    fn monthly_series_rejected() {
        let dates: Vec<Date> = (1..=24)
            .map(|m| Date::new(2020 + (m - 1) / 12, ((m - 1) % 12 + 1) as u8, 1).unwrap())
            .collect();
        let index: Vec<f64> = (0..24).map(|i| 100.0 + i as f64).collect();
        let e = project(&dates, &index, &[0.01; 24], None, &EUR2).unwrap_err();
        assert!(e.contains("daily"), "{e}");
    }

    #[test]
    fn fit_gap_recovers_planted_gap() {
        let dates = weekdays(800);
        let mut rng = Rng::new(7);
        let projected: Vec<f64> = (0..800)
            .scan(100.0, |p, _| {
                *p *= 1.0 + 0.0004 + 0.02 * (rng.uniform() - 0.5);
                Some(*p)
            })
            .collect();
        let real: Vec<f64> = (0..800)
            .map(|t| {
                let years = (dates[t].days() - dates[0].days()) as f64 / 365.0;
                projected[t]
                    * 37.0
                    * (-0.008 * years).exp()
                    * (1.0 + 0.0005 * (rng.uniform() - 0.5))
            })
            .collect();
        let fit = fit_gap(&dates, &projected, &real).unwrap();
        assert!((fit.gap - 0.008).abs() < 0.0005, "{fit:?}");
        assert!(
            fit.tracking_error > 0.0 && fit.tracking_error < 0.01,
            "{fit:?}"
        );
        assert!(fit.max_deviation < 0.001, "{fit:?}");
        assert!(
            (fit.years - 799.0 * 7.0 / 5.0 / 365.0).abs() < 0.02,
            "{fit:?}"
        );
        assert!(fit_gap(&dates[..50], &projected[..50], &real[..50]).is_none());
    }

    #[test]
    fn splice_is_continuous_at_join() {
        let projected = [100.0, 102.0, 99.0, 101.0, 104.0, 103.0];
        let real = [f64::NAN, f64::NAN, f64::NAN, 50.0, 51.0, 52.0];
        let s = splice(&projected, &real);
        assert_eq!(&s[3..], &real[3..]);
        for t in 1..4 {
            assert!((s[t] / s[t - 1] - projected[t] / projected[t - 1]).abs() < 1e-12);
        }
        assert_eq!(splice(&projected, &[f64::NAN; 6]), projected.to_vec());
        // A fund that closed: the projection carries on from its last price.
        let p = [1.0, 2.0, 4.0, 8.0, 16.0];
        let r = [f64::NAN, 10.0, 20.0, f64::NAN, f64::NAN];
        assert_eq!(splice(&p, &r), vec![5.0, 10.0, 20.0, 40.0, 80.0]);
    }
}
