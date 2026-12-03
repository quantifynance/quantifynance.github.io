//! The statutory pension from Entgeltpunkte, net of the retiree's health and
//! care insurance and of income tax by the Grundtarif, in EUR of `as_of`.
//!
//! Simplified on purpose: no splitting, no other income, no Soli or church
//! tax, the Rentenfreibetrag frozen at the start (as the law does), every
//! value at today's Rentenwert (later raises are the plan's pension growth).

use serde::Deserialize;

use crate::date::Date;

/// Values as of 2026-11 (sources: Rentenwertbestimmungsverordnung 2026,
/// 42.52 EUR from 1 July 2026; GKV 14.6 % / 2 + average Zusatzbeitrag 2.9 % /
/// 2 = 8.75 %; SPV 3.6 %, paid in full by the retiree).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PensionPoints {
    /// Entgeltpunkte so far.
    #[serde(default)]
    pub points: f64,
    /// Expected per year until `start`.
    #[serde(default)]
    pub points_per_year: f64,
    /// First month paid ("YYYY-MM").
    pub start: String,
    /// The month the pension would start without Abschlag; None: `start`.
    #[serde(default)]
    pub regular_start: Option<String>,
    #[serde(default = "rentenwert")]
    pub rentenwert: f64,
    /// Yearly raise (Rentenanpassung) every 1 July.
    #[serde(default = "growth")]
    pub growth: f64,
    #[serde(default = "kv_rate")]
    pub kv_rate: f64,
    #[serde(default = "pv_rate")]
    pub pv_rate: f64,
    /// The net amount if known (e.g. from the Renteninformation): replaces
    /// the computation from the points.
    #[serde(default)]
    pub net_monthly: Option<f64>,
}

fn rentenwert() -> f64 {
    42.52
}
fn growth() -> f64 {
    0.02
}
fn kv_rate() -> f64 {
    0.0875
}
fn pv_rate() -> f64 {
    0.036
}

/// Abschlag per month of an early start (§ 77 SGB VI).
const ABSCHLAG: f64 = 0.003;

fn month(s: &str) -> Result<Date, String> {
    format!("{}-01", s.get(..7).unwrap_or(s))
        .parse()
        .map_err(|e| format!("pension: {s:?} is not a month: {e}"))
}

fn months_between(a: Date, b: Date) -> i32 {
    (b.year - a.year) * 12 + b.month as i32 - a.month as i32
}

/// Monthly gross pension: the points at the start times the Rentenwert,
/// less the Abschlag of an early start.
pub fn gross_monthly(p: &PensionPoints, as_of: Date) -> Result<f64, String> {
    let start = month(&p.start)?;
    let regular = p
        .regular_start
        .as_deref()
        .map(month)
        .transpose()?
        .unwrap_or(start);
    let years = (months_between(as_of, start).max(0)) as f64 / 12.0;
    let points = p.points + p.points_per_year * years;
    let early = months_between(start, regular).max(0) as f64;
    Ok(points * p.rentenwert * (1.0 - ABSCHLAG * early).max(0.0))
}

/// Taxable share of a pension starting in `year` (§ 22 Nr. 1 EStG since the
/// Wachstumschancengesetz: +0.5 points a year from 2023, 100 % in 2058).
pub fn besteuerungsanteil(year: i32) -> f64 {
    match year {
        ..=2005 => 0.5,
        2006..=2020 => 0.5 + 0.02 * (year - 2005) as f64,
        2021 => 0.81,
        2022 => 0.82,
        _ => (0.825 + 0.005 * (year - 2023) as f64).min(1.0),
    }
}

/// Income tax by the Grundtarif of 2026 (§ 32a Abs. 1 EStG) on a yearly
/// taxable income, both rounded down to full EUR.
pub fn income_tax(zve: f64) -> f64 {
    let x = zve.max(0.0).floor();
    let tax = if x <= 12_348.0 {
        0.0
    } else if x <= 17_799.0 {
        let y = (x - 12_348.0) / 10_000.0;
        (914.51 * y + 1_400.0) * y
    } else if x <= 69_878.0 {
        let z = (x - 17_799.0) / 10_000.0;
        (173.10 * z + 2_397.0) * z + 1_034.87
    } else if x <= 277_825.0 {
        0.42 * x - 11_135.63
    } else {
        0.45 * x - 19_470.38
    };
    tax.floor()
}

/// Monthly net pension: gross less KV/PV and the income tax on the taxable
/// share (after the Werbungskosten and Sonderausgaben lump sums of 102 and
/// 36 EUR and the insurance as Vorsorgeaufwendungen).
pub fn net_monthly(p: &PensionPoints, as_of: Date) -> Result<f64, String> {
    if let Some(net) = p.net_monthly {
        return Ok(net);
    }
    net_monthly_raised(p, as_of, 1.0)
}

/// The net pension after its raises have grown the gross by `factor`: the
/// tax-free part stays what it was at the start (§ 22 EStG), so the raises
/// are taxed in full.
pub fn net_monthly_raised(p: &PensionPoints, as_of: Date, factor: f64) -> Result<f64, String> {
    let gross0 = gross_monthly(p, as_of)?;
    let gross = gross0 * factor;
    let insurance = gross * (p.kv_rate + p.pv_rate);
    let free = 12.0 * gross0 * (1.0 - besteuerungsanteil(month(&p.start)?.year));
    let zve = 12.0 * gross - free - 102.0 - 36.0 - 12.0 * insurance;
    Ok(gross - insurance - income_tax(zve) / 12.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(points: f64, start: &str) -> PensionPoints {
        PensionPoints {
            points,
            points_per_year: 0.0,
            start: start.into(),
            regular_start: None,
            rentenwert: rentenwert(),
            growth: growth(),
            kv_rate: kv_rate(),
            pv_rate: pv_rate(),
            net_monthly: None,
        }
    }

    fn today() -> Date {
        Date::new(2026, 11, 17).unwrap()
    }

    #[test]
    fn points_times_rentenwert() {
        assert!((gross_monthly(&p(30.0, "2040-01"), today()).unwrap() - 30.0 * 42.52).abs() < 1e-9);
        let mut more = p(30.0, "2036-11");
        more.points_per_year = 1.0;
        assert!((gross_monthly(&more, today()).unwrap() - 40.0 * 42.52).abs() < 1e-9);
    }

    #[test]
    fn early_start_costs_0_3_percent_per_month() {
        let mut early = p(40.0, "2038-01");
        early.regular_start = Some("2040-01".into());
        let g = gross_monthly(&early, today()).unwrap();
        assert!((g - 40.0 * 42.52 * (1.0 - 0.072)).abs() < 1e-9);
    }

    #[test]
    fn income_tax_follows_the_2026_tariff() {
        assert_eq!(income_tax(12_348.0), 0.0);
        // the first zone ends where the second's constant starts
        assert_eq!(income_tax(17_799.0), 1_034.0);
        assert_eq!(income_tax(100_000.0), 30_864.0);
        assert_eq!(income_tax(300_000.0), 115_529.0);
    }

    #[test]
    fn besteuerungsanteil_by_start_year() {
        assert_eq!(besteuerungsanteil(2005), 0.5);
        assert!((besteuerungsanteil(2020) - 0.8).abs() < 1e-12);
        assert!((besteuerungsanteil(2026) - 0.84).abs() < 1e-12);
        assert!((besteuerungsanteil(2058) - 1.0).abs() < 1e-12);
        assert_eq!(besteuerungsanteil(2070), 1.0);
    }

    #[test]
    fn raises_after_the_start_are_taxed_in_full() {
        let big = p(50.0, "2030-01");
        let (n1, n15) = (
            net_monthly(&big, today()).unwrap(),
            net_monthly_raised(&big, today(), 1.5).unwrap(),
        );
        assert_eq!(net_monthly_raised(&big, today(), 1.0).unwrap(), n1);
        assert!(
            n15 < 1.5 * n1 - 1.0,
            "the raise is taxed: {n15} vs {}",
            1.5 * n1
        );
        let small = p(10.0, "2030-01");
        let s1 = net_monthly(&small, today()).unwrap();
        assert!(
            (net_monthly_raised(&small, today(), 1.5).unwrap() - 1.5 * s1).abs() < 1e-9,
            "below the Grundfreibetrag"
        );
    }

    #[test]
    fn net_below_gross_and_taxed_by_start_year() {
        let soon = p(45.0, "2030-01");
        let late = p(45.0, "2055-01");
        let (g, n_soon, n_late) = (
            gross_monthly(&soon, today()).unwrap(),
            net_monthly(&soon, today()).unwrap(),
            net_monthly(&late, today()).unwrap(),
        );
        assert!(
            n_soon < g * (1.0 - 0.0875 - 0.036) + 1e-9,
            "insurance off the gross"
        );
        assert!(
            n_late < n_soon,
            "a later start is taxed on a larger share: {n_late} vs {n_soon}"
        );
        let mut known = p(45.0, "2030-01");
        known.net_monthly = Some(1234.0);
        assert_eq!(net_monthly(&known, today()).unwrap(), 1234.0);
        // a small pension stays below the Grundfreibetrag
        assert!(
            (net_monthly(&p(10.0, "2030-01"), today()).unwrap() - 10.0 * 42.52 * (1.0 - 0.1235))
                .abs()
                < 1e-9
        );
    }
}
