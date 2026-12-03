//! Forward plans from today's portfolio: which plan leaves the most after
//! tax?
//!
//! Every plan starts from the book's tax lots and is valued after selling
//! everything at the horizon. Future prices are windows of the daily returns
//! of each column's source (a registry key or `own:<security>`), all drawn on
//! the same bars, so correlations stay and every plan sees the same futures.
//!
//! Everything that would come from disk is an input here: the source prices, the
//! registry metadata (`SourceMeta`), bond yields and today's cash rate. The
//! bootstrap draw is an input too (`Draw`): its RNG lives with the caller.
//!
//! Scenarios shift each source's daily returns by a constant so that their
//! mean log return is the scenario's ("neutral": by asset class, bonds at
//! today's yield; a leveraged `msci_*_Lx` source moves by L x the shift of
//! its 1x index), computed on exactly the bars drawn from. A leveraged source
//! whose financing rate is given also borrows at today's rate instead of the
//! sampled bars' mean (`refinance`).

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;

use serde::de::{self, Deserializer, Visitor};
use serde::Deserialize;

use crate::date::Date;
use crate::engine::{
    simulate, Credit, CreditEventKind, Market, NewMoney, PerAsset, RebalanceRule, SimConfig,
    SimResult, Stage, Switch,
};
use crate::holdings::Book;
use crate::pension::{net_monthly_raised, PensionPoints};
use crate::tax::AssetType;
use crate::tree::Strategy;

/// Annual log return of the "neutral" scenario by asset class. Equity: a
/// long-run world equity return in EUR; gold and crypto: no premium over
/// inflation (neither has cash flows). Bonds: today's yield (an input).
pub fn neutral_log_return(class: AssetClass) -> Option<f64> {
    match class {
        AssetClass::Equity => Some(0.055),
        AssetClass::Gold | AssetClass::Crypto => Some(0.025),
        AssetClass::Bond => None,
    }
}

/// Lending value (Beleihungswert) per asset class; leveraged products get
/// `CrashCredit::ltv_leveraged`, an own history counts as equity.
pub fn lending_value(class: AssetClass) -> f64 {
    match class {
        AssetClass::Equity => 0.7,
        AssetClass::Gold => 0.6,
        AssetClass::Bond => 0.8,
        AssetClass::Crypto => 0.0,
    }
}

/// Cost of a column whose source is an own price history.
pub const OWN_COST_BPS: f64 = 10.0;
/// A price gap is carried forward at most this many bars (registry
/// `MAX_FFILL_DAYS`).
const MAX_FFILL: usize = 5;
const OWN: &str = "own:";

// --- metadata ---------------------------------------------------------------

#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetClass {
    Equity,
    Bond,
    Gold,
    Crypto,
}

/// What the registry knows about a source.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct SourceMeta {
    pub asset_class: AssetClass,
    pub leverage: f64,
    /// One-way trading cost in basis points.
    pub cost_bps: f64,
    pub tax_type: AssetType,
    /// The 1x index of a leveraged source; None: from an `msci_<region>_Lx`
    /// key.
    #[serde(default)]
    pub underlying: Option<String>,
}

/// Registry key -> metadata.
pub type Registry = BTreeMap<String, SourceMeta>;

/// How a held security is simulated.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct SecurityRow {
    pub security: String,
    /// Registry key; "own": its own price history; "": not simulated.
    pub proxy: String,
    pub tax_type: AssetType,
}

// --- dates ------------------------------------------------------------------

fn is_weekday(d: Date) -> bool {
    d.weekday() < 5
}

fn month_end(year: i32, month: u8) -> Date {
    let next = if month == 12 {
        Date::new(year + 1, 1, 1)
    } else {
        Date::new(year, month + 1, 1)
    };
    next.expect("valid month").add_days(-1)
}

/// `d` plus `years` years, 29 February to 28 February.
fn add_years(d: Date, years: u32) -> Date {
    let year = d.year + years as i32;
    let day = d.day.min(month_end(year, d.month).day);
    Date {
        year,
        month: d.month,
        day,
    }
}

/// "YYYY-MM" (its first day) or "YYYY-MM-DD".
fn month_or_date(s: &str) -> Result<Date, String> {
    if s.len() == 7 {
        return format!("{s}-01").parse();
    }
    s.parse()
}

/// The business days from `as_of` to `as_of` + `years` (both included).
pub fn future_dates(as_of: Date, years: u32) -> Vec<Date> {
    let end = add_years(as_of, years).days();
    (as_of.days()..=end)
        .map(Date::from_days)
        .filter(|d| is_weekday(*d))
        .collect()
}

/// Bar 0 and the first bar of each new calendar month.
fn month_starts(dates: &[Date]) -> Vec<usize> {
    (0..dates.len())
        .filter(|&t| {
            t == 0 || (dates[t].year, dates[t].month) != (dates[t - 1].year, dates[t - 1].month)
        })
        .collect()
}

// --- price frames -----------------------------------------------------------

/// Prices by date, one column per series, NaN where a series has no price.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Frame {
    /// Strictly increasing.
    pub dates: Vec<Date>,
    pub columns: Vec<String>,
    /// One vector per column, as long as `dates`.
    pub data: Vec<Vec<f64>>,
}

impl Frame {
    fn validate(&self, what: &str) -> Result<(), String> {
        if self.columns.len() != self.data.len()
            || self.data.iter().any(|c| c.len() != self.dates.len())
        {
            return Err(format!("{what}: one column per name, one value per date"));
        }
        if self.dates.windows(2).any(|w| w[0] >= w[1]) {
            return Err(format!("{what}: dates must be strictly increasing"));
        }
        Ok(())
    }

    fn select(&self, names: &[String], what: &str) -> Result<Frame, String> {
        let data = names
            .iter()
            .map(|n| {
                self.columns
                    .iter()
                    .position(|c| c == n)
                    .map(|i| self.data[i].clone())
                    .ok_or_else(|| format!("{what} have no column {n:?}"))
            })
            .collect::<Result<_, _>>()?;
        Ok(Frame {
            dates: self.dates.clone(),
            columns: names.to_vec(),
            data,
        })
    }

    fn rows(&self, keep: impl Fn(usize) -> bool) -> Frame {
        let idx: Vec<usize> = (0..self.dates.len()).filter(|&t| keep(t)).collect();
        Frame {
            dates: idx.iter().map(|&t| self.dates[t]).collect(),
            columns: self.columns.clone(),
            data: self
                .data
                .iter()
                .map(|c| idx.iter().map(|&t| c[t]).collect())
                .collect(),
        }
    }

    /// Weekdays only, a gap carried forward at most MAX_FFILL bars, then
    /// every row with a missing price dropped.
    fn weekday_ffill_dropna(&self) -> Frame {
        let mut f = self.rows(|t| is_weekday(self.dates[t]));
        for col in &mut f.data {
            let (mut last, mut run) = (f64::NAN, 0);
            for x in col.iter_mut() {
                if x.is_nan() {
                    run += 1;
                    if run <= MAX_FFILL {
                        *x = last;
                    }
                } else {
                    last = *x;
                    run = 0;
                }
            }
        }
        let full = f.clone();
        full.rows(|t| f.data.iter().all(|c| !c[t].is_nan()))
    }

    /// Registry `load_prices`: the series of `names` on the union of their
    /// dates, cleaned.
    fn load(&self, names: &[String]) -> Result<Frame, String> {
        let f = self.select(names, "source prices")?;
        let g = f.rows(|t| f.data.iter().any(|c| !c[t].is_nan()));
        Ok(g.weekday_ffill_dropna())
    }

    /// Rows on dates in both frames; `self`'s columns first.
    fn inner_join(&self, other: &Frame) -> Frame {
        let (mut a, mut b) = (Vec::new(), Vec::new());
        let (mut i, mut j) = (0, 0);
        while i < self.dates.len() && j < other.dates.len() {
            match self.dates[i].cmp(&other.dates[j]) {
                std::cmp::Ordering::Less => i += 1,
                std::cmp::Ordering::Greater => j += 1,
                std::cmp::Ordering::Equal => {
                    a.push(i);
                    b.push(j);
                    i += 1;
                    j += 1;
                }
            }
        }
        let pick = |c: &Vec<f64>, idx: &[usize]| idx.iter().map(|&t| c[t]).collect::<Vec<f64>>();
        Frame {
            dates: a.iter().map(|&t| self.dates[t]).collect(),
            columns: self.columns.iter().chain(&other.columns).cloned().collect(),
            data: self
                .data
                .iter()
                .map(|c| pick(c, &a))
                .chain(other.data.iter().map(|c| pick(c, &b)))
                .collect(),
        }
    }
}

fn pct_change(prices: &[f64]) -> Vec<f64> {
    let mut out = vec![f64::NAN; prices.len()];
    for t in 1..prices.len() {
        out[t] = prices[t] / prices[t - 1] - 1.0;
    }
    out
}

// --- universe ---------------------------------------------------------------

/// Daily simple returns per source on common bars.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Returns {
    pub dates: Vec<Date>,
    pub data: BTreeMap<String, Vec<f64>>,
}

impl Returns {
    fn get(&self, source: &str) -> Result<&[f64], String> {
        self.data
            .get(source)
            .map(Vec::as_slice)
            .ok_or_else(|| format!("no returns for source {source:?}"))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Universe {
    /// Held securities that are simulated, then new registry assets.
    pub columns: Vec<String>,
    /// Per column: registry key or "own:<security>".
    pub source: Vec<String>,
    /// Per source over the sample window.
    pub returns: Returns,
    /// The 1x index of each leveraged source whose index is not a source
    /// itself, on `returns.dates` (NaN where it has no return); for neutral
    /// and target scenarios.
    pub underlying: BTreeMap<String, Vec<f64>>,
    pub prices_now: Vec<f64>,
    pub tax_types: Vec<AssetType>,
    /// Registry entries of the sources.
    pub meta: Registry,
    /// Held securities that are not simulated.
    pub excluded: Vec<String>,
}

impl Universe {
    pub fn sample(&self) -> String {
        match (self.returns.dates.first(), self.returns.dates.last()) {
            (Some(a), Some(b)) => format!("{a}..{b}"),
            _ => String::new(),
        }
    }
}

/// Columns for the forward simulation: every held security with a proxy
/// (an own history needs `own_prices`), a finite price now and a positive
/// value, plus `new_assets` (registry keys) a plan may buy.
///
/// `source_prices`: EUR closes per registry key, NaN where a series has no
/// price (the raw series, cleaned here as the registry's `load_prices`);
/// include the 1x index of a leveraged key for scenarios that shift it.
/// `own_prices`: closes per held security (raw: weekends and gaps allowed).
pub fn build_universe(
    book: &Book,
    securities: &[SecurityRow],
    new_assets: &[String],
    registry: &Registry,
    source_prices: &Frame,
    own_prices: Option<&Frame>,
    sample_start: Option<Date>,
) -> Result<Universe, String> {
    source_prices.validate("source prices")?;
    if let Some(own) = own_prices {
        own.validate("own prices")?;
    }
    let have_own = |s: &str| own_prices.is_some_and(|f| f.columns.iter().any(|c| c == s));
    let (mut columns, mut source, mut tax_types) = (Vec::new(), Vec::new(), Vec::new());
    let mut excluded = Vec::new();
    for pos in &book.positions {
        let row = securities
            .iter()
            .find(|r| r.security == pos.security)
            .ok_or_else(|| format!("{} is not in the securities table", pos.security))?;
        let sim = !row.proxy.is_empty()
            && (row.proxy != "own" || have_own(&pos.security))
            && book
                .prices_now
                .get(&pos.security)
                .is_some_and(|p| p.is_finite())
            && pos.value > 0.0;
        if !sim {
            excluded.push(pos.security.clone());
            continue;
        }
        columns.push(pos.security.clone());
        source.push(if row.proxy == "own" {
            format!("{OWN}{}", pos.security)
        } else {
            row.proxy.clone()
        });
        tax_types.push(row.tax_type.clone());
    }
    let mut prices_now: Vec<f64> = columns.iter().map(|c| book.prices_now[c]).collect();
    for k in new_assets {
        let meta = registry
            .get(k)
            .ok_or_else(|| format!("{k} is not a registry key"))?;
        match columns.iter().position(|c| c == k) {
            Some(i) => {
                source[i] = k.clone();
                prices_now[i] = 100.0;
                tax_types[i] = meta.tax_type.clone();
            }
            None => {
                columns.push(k.clone());
                source.push(k.clone());
                prices_now.push(100.0);
                tax_types.push(meta.tax_type.clone());
            }
        }
    }

    let mut keys: Vec<String> = source
        .iter()
        .filter(|s| !s.starts_with(OWN))
        .cloned()
        .collect();
    keys.sort();
    keys.dedup();
    let mut meta = Registry::new();
    for k in &keys {
        let m = registry
            .get(k)
            .ok_or_else(|| format!("{k} is not a registry key"))?;
        meta.insert(k.clone(), m.clone());
    }
    let mut frame = if keys.is_empty() {
        Frame::default()
    } else {
        source_prices.load(&keys)?
    };
    let own: Vec<String> = source
        .iter()
        .filter(|s| s.starts_with(OWN))
        .cloned()
        .collect();
    if !own.is_empty() {
        let names: Vec<String> = own.iter().map(|s| s[OWN.len()..].to_string()).collect();
        let mut extra = own_prices
            .expect("own columns exist only with own prices")
            .select(&names, "own prices")?;
        extra.columns = own;
        let joined = if frame.dates.is_empty() {
            extra
        } else {
            extra.inner_join(&frame)
        };
        frame = joined.weekday_ffill_dropna();
    }
    if let Some(s) = sample_start {
        frame = frame.rows(|t| frame.dates[t] >= s);
    }
    if frame.dates.len() < 2 {
        return Err(format!(
            "the sources {:?} have fewer than two common bars",
            frame.columns
        ));
    }
    let dates = frame.dates[1..].to_vec();
    let data = frame
        .columns
        .iter()
        .zip(&frame.data)
        .map(|(c, p)| (c.clone(), pct_change(p)[1..].to_vec()))
        .collect();

    let mut underlying = BTreeMap::new();
    for src in &keys {
        let (Some(base), _) = underlying_of(src, &meta) else {
            continue;
        };
        if keys.contains(&base) || underlying.contains_key(&base) {
            continue;
        }
        if !source_prices.columns.contains(&base) {
            continue;
        }
        let f = source_prices.load(std::slice::from_ref(&base))?;
        let r = pct_change(&f.data[0]);
        let on: BTreeMap<Date, f64> = f.dates.iter().copied().zip(r).collect();
        let aligned = dates
            .iter()
            .map(|d| on.get(d).copied().unwrap_or(f64::NAN))
            .collect();
        underlying.insert(base, aligned);
    }

    Ok(Universe {
        columns,
        source,
        returns: Returns { dates, data },
        underlying,
        prices_now,
        tax_types,
        meta,
        excluded,
    })
}

// --- scenarios --------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Default, Deserialize)]
#[serde(try_from = "ScenarioRepr")]
pub enum Scenario {
    /// The returns as sampled.
    #[default]
    Historical,
    /// Mean log returns by asset class (`neutral_log_return`), bonds at the
    /// given yield, leveraged sources with their 1x index.
    Neutral,
    /// Annual mean log return per source.
    Targets(BTreeMap<String, f64>),
    /// Per source: the returns' deviations scaled to the annual volatility
    /// `sigma`, then shifted to the annual mean log return `mu` (the same
    /// swings in shape, other numbers: "what if equity only earned 3 %").
    Parametric {
        mu: BTreeMap<String, f64>,
        sigma: BTreeMap<String, f64>,
    },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ScenarioRepr {
    Name(String),
    Targets(BTreeMap<String, f64>),
    Parametric {
        mu: BTreeMap<String, f64>,
        sigma: BTreeMap<String, f64>,
    },
}

impl TryFrom<ScenarioRepr> for Scenario {
    type Error = String;
    fn try_from(r: ScenarioRepr) -> Result<Self, String> {
        match r {
            ScenarioRepr::Name(n) if n == "historical" => Ok(Scenario::Historical),
            ScenarioRepr::Name(n) if n == "neutral" => Ok(Scenario::Neutral),
            ScenarioRepr::Name(n) => Err(format!("unknown scenario {n:?}")),
            ScenarioRepr::Targets(t) => Ok(Scenario::Targets(t)),
            ScenarioRepr::Parametric { mu, sigma } => {
                if let Some((k, s)) = sigma.iter().find(|(_, s)| s.is_nan() || **s <= 0.0) {
                    return Err(format!("scenario: sigma of {k} must be > 0, got {s}"));
                }
                Ok(Scenario::Parametric { mu, sigma })
            }
        }
    }
}

/// The sampled returns (only bars inside `periods`, inclusive, if given),
/// shifted per source so that their mean log return is the scenario's: the
/// shift is computed on exactly the bars the futures are drawn from.
/// `bond_yields`: today's yield (decimal) per bond source, for "neutral".
/// `financing`: the financing rate of leveraged sources (absent: no refinance).
pub fn scenario_returns(
    uni: &Universe,
    scenario: &Scenario,
    bond_yields: &BTreeMap<String, f64>,
    financing: &BTreeMap<String, Rates>,
    periods: Option<&[(Date, Date)]>,
) -> Result<Returns, String> {
    let r = &uni.returns;
    let keep: Vec<bool> = match periods.filter(|p| !p.is_empty()) {
        None => vec![true; r.dates.len()],
        Some(ps) => {
            let keep: Vec<bool> = r
                .dates
                .iter()
                .map(|d| ps.iter().any(|(a, b)| a <= d && d <= b))
                .collect();
            let n = keep.iter().filter(|k| **k).count();
            if n < 250 {
                return Err(format!(
                    "periods {ps:?} cover only {n} bars of the sample {}",
                    uni.sample()
                ));
            }
            keep
        }
    };
    let cut = |v: &[f64]| -> Vec<f64> {
        v.iter()
            .zip(&keep)
            .filter(|(_, k)| **k)
            .map(|(x, _)| *x)
            .collect()
    };
    let mut out = Returns {
        dates: cut_dates(&r.dates, &keep),
        data: r.data.iter().map(|(k, v)| (k.clone(), cut(v))).collect(),
    };
    // Bar density (weekdays per year) of the whole sample, also right for
    // disjoint periods.
    let span = (r.dates[r.dates.len() - 1].days() - r.dates[0].days()) as f64 / 365.25;
    let bars_per_year = r.dates.len() as f64 / span;
    let targets = match scenario {
        Scenario::Historical => return Ok(out),
        Scenario::Neutral => neutral_targets(out.data.keys(), &uni.meta, bond_yields)?,
        Scenario::Targets(t) => t.clone(),
        Scenario::Parametric { mu, sigma } => {
            for (col, s) in sigma {
                let v = out
                    .data
                    .get_mut(col)
                    .ok_or_else(|| format!("scenario: no source {col:?}"))?;
                let x: Vec<f64> = v.iter().copied().filter(|x| !x.is_nan()).collect();
                let mean = x.iter().sum::<f64>() / x.len() as f64;
                let sd = (x.iter().map(|y| (y - mean).powi(2)).sum::<f64>() / x.len() as f64)
                    .sqrt()
                    * bars_per_year.sqrt();
                let k = s / sd;
                v.iter_mut().for_each(|y| *y = mean + k * (*y - mean));
            }
            mu.clone()
        }
    };
    let shift: BTreeMap<String, f64> = out
        .data
        .iter()
        .filter_map(|(c, v)| {
            targets
                .get(c)
                .map(|t| (c.clone(), shift_for(v, *t, bars_per_year)))
        })
        .collect();
    let mut add = BTreeMap::new();
    for col in out.data.keys() {
        if let Some(d) = shift.get(col) {
            add.insert(col.clone(), *d);
            continue;
        }
        let (Some(base), lev) = underlying_of(col, &uni.meta) else {
            continue;
        };
        let Some(target) = targets.get(&base) else {
            continue;
        };
        let d = match shift.get(&base) {
            Some(d) => *d,
            None => {
                let base_r = uni.underlying.get(&base).ok_or_else(|| {
                    format!("{col} is shifted with {base}: its prices are needed")
                })?;
                shift_for(&cut(base_r), *target, bars_per_year)
            }
        };
        let refi = match financing.get(col) {
            Some(rates) => refinance(rates, &out.dates)
                .ok_or_else(|| format!("financing of {col} starts after the sample"))?,
            None => 0.0,
        };
        add.insert(col.clone(), lev * d + (lev - 1.0) * refi / bars_per_year);
    }
    for (col, d) in add {
        for x in out.data.get_mut(&col).expect("a column") {
            *x += d;
        }
    }
    Ok(out)
}

/// An annual rate (decimal) on its own dates, ascending: the financing
/// rate of a leveraged source.
#[derive(Clone, Debug, PartialEq, Default, Deserialize)]
pub struct Rates {
    pub dates: Vec<Date>,
    pub rate: Vec<f64>,
}

/// Annual return a leveraged source gains when it borrows at today's rate
/// (mean of the rates in the last 30 days) instead of the mean over `bars` (each bar: the
/// last rate on or before it): its 1x index is re-centred on the scenario, its
/// financing is not part of that. None if no bar has a rate.
pub fn refinance(rates: &Rates, bars: &[Date]) -> Option<f64> {
    let (dates, rate): (Vec<Date>, Vec<f64>) = rates
        .dates
        .iter()
        .zip(&rates.rate)
        .filter(|(_, r)| r.is_finite())
        .map(|(d, r)| (*d, *r))
        .unzip();
    let sampled: Vec<f64> = bars
        .iter()
        .filter_map(|b| {
            let i = dates.partition_point(|d| d <= b);
            (i > 0).then(|| rate[i - 1])
        })
        .collect();
    if sampled.is_empty() {
        return None;
    }
    let since = dates[dates.len() - 1].days() - 30;
    let last = &rate[dates.partition_point(|d| d.days() <= since)..];
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    Some(mean(&sampled) - mean(last))
}

fn cut_dates(dates: &[Date], keep: &[bool]) -> Vec<Date> {
    dates
        .iter()
        .zip(keep)
        .filter(|(_, k)| **k)
        .map(|(d, _)| *d)
        .collect()
}

/// Neutral annual log return per source; for each leveraged source also its
/// 1x index (equity), with which it is shifted.
pub fn neutral_targets<'a>(
    sources: impl Iterator<Item = &'a String> + Clone,
    meta: &Registry,
    bond_yields: &BTreeMap<String, f64>,
) -> Result<BTreeMap<String, f64>, String> {
    let equity = neutral_log_return(AssetClass::Equity).expect("equity");
    let mut out = BTreeMap::new();
    for col in sources.clone() {
        if col.starts_with(OWN) {
            out.insert(col.clone(), equity);
            continue;
        }
        let m = meta
            .get(col)
            .ok_or_else(|| format!("{col} is not a registry key"))?;
        if m.asset_class == AssetClass::Bond {
            let y = bond_yields
                .get(col)
                .ok_or_else(|| format!("no bond yield for {col}"))?;
            out.insert(col.clone(), y.ln_1p());
        } else if m.leverage == 1.0 {
            out.insert(
                col.clone(),
                neutral_log_return(m.asset_class).expect("not a bond"),
            );
        }
    }
    for col in sources {
        if let (Some(base), _) = underlying_of(col, meta) {
            out.entry(base).or_insert(equity);
        }
    }
    Ok(out)
}

/// The 1x index and leverage of a leveraged source: its `underlying`, else
/// from an `msci_<region>_<L>x[_variant]` key; (None, 1) for anything else.
pub fn underlying_of(source: &str, meta: &Registry) -> (Option<String>, f64) {
    match meta.get(source) {
        Some(m) if m.leverage != 1.0 && m.underlying.is_some() => {
            (m.underlying.clone(), m.leverage)
        }
        Some(m) if m.leverage != 1.0 => match msci_region(source) {
            Some(region) => (Some(format!("{region}_1x")), m.leverage),
            None => (None, 1.0),
        },
        _ => (None, 1.0),
    }
}

/// `msci_<region>` of `^(msci_.+?)_\d+x(_[a-z]+)?$`.
fn msci_region(key: &str) -> Option<&str> {
    let rest = key.strip_prefix("msci_")?;
    let tail = |s: &str| -> bool {
        let Some(s) = s.strip_prefix('_') else {
            return false;
        };
        let digits = s.bytes().take_while(u8::is_ascii_digit).count();
        let Some(s) = s[digits..].strip_prefix('x').filter(|_| digits > 0) else {
            return false;
        };
        s.is_empty()
            || s.strip_prefix('_')
                .is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_lowercase()))
    };
    (1..rest.len())
        .filter(|&i| rest.is_char_boundary(i))
        .find(|&i| tail(&rest[i..]))
        .map(|i| &key[..5 + i])
}

/// Additive daily shift d with mean(log(1 + r + d)) * bars_per_year =
/// target (NaN returns ignored); Newton from the log-mean guess.
pub fn shift_for(r: &[f64], target_log: f64, bars_per_year: f64) -> f64 {
    let x: Vec<f64> = r.iter().copied().filter(|v| !v.is_nan()).collect();
    let n = x.len() as f64;
    let goal = target_log / bars_per_year;
    let mut d = goal - x.iter().map(|v| v.ln_1p()).sum::<f64>() / n;
    for _ in 0..50 {
        let f = x.iter().map(|v| (v + d).ln_1p()).sum::<f64>() / n - goal;
        d -= f / (x.iter().map(|v| 1.0 / (1.0 + v + d)).sum::<f64>() / n);
        if f.abs() < 1e-14 {
            break;
        }
    }
    d
}

// --- futures ----------------------------------------------------------------

/// `window` with `block` (consecutive bars, e.g. a crisis of the history)
/// in from bar `at` on, the rest of the window after it, cut to its length.
pub fn splice_window(window: &[usize], at: usize, block: Range<usize>) -> Vec<usize> {
    if at >= window.len() {
        return window.to_vec();
    }
    let mut out: Vec<usize> = window[..at]
        .iter()
        .copied()
        .chain(block)
        .chain(window[at..].iter().copied())
        .collect();
    out.truncate(window.len());
    out
}

/// One number for every column or one per column.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Cost {
    One(f64),
    PerColumn(BTreeMap<String, f64>),
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct FuturesSpec {
    pub years: u32,
    pub scenario: Scenario,
    pub periods: Option<Vec<(Date, Date)>>,
    pub bond_yields: BTreeMap<String, f64>,
    /// Financing rate per leveraged source, for `refinance`.
    pub financing: BTreeMap<String, Rates>,
    /// Annual cash rate, held over the horizon (today's rate).
    pub cash_rate: f64,
    /// bps; None: each column's source cost (`cost_of`).
    pub cost_bps: Option<Cost>,
    /// Sample bars (unshifted) before the start, for rules and signals.
    pub history_bars: usize,
}

impl Default for FuturesSpec {
    fn default() -> Self {
        FuturesSpec {
            years: 10,
            scenario: Scenario::Historical,
            periods: None,
            bond_yields: BTreeMap::new(),
            financing: BTreeMap::new(),
            cash_rate: 0.0,
            cost_bps: None,
            history_bars: 260,
        }
    }
}

/// Which bars of the scenario returns each future path replays.
pub enum Draw<'a> {
    /// Given windows of indices into the scenario returns (each T - 1 long).
    Windows(&'a [Vec<usize>]),
    /// `n_paths` windows from `resample(n)`, one resample of 0..n-1 (the
    /// stationary bootstrap), concatenated while shorter than T - 1.
    Bootstrap {
        n_paths: usize,
        resample: &'a mut dyn FnMut(usize) -> Vec<usize>,
    },
    /// Every consecutive window, one starting every `step` bars (the real
    /// history; windows overlap).
    Rolling { step: usize },
}

/// `n_paths` windows of `length` indices into 0..n, each from resamples of
/// 0..n concatenated.
pub fn bootstrap_windows(
    n: usize,
    length: usize,
    n_paths: usize,
    resample: &mut dyn FnMut(usize) -> Vec<usize>,
) -> Vec<Vec<usize>> {
    let reps = length.div_ceil(n.max(1));
    (0..n_paths)
        .map(|_| {
            let mut idx: Vec<usize> = (0..reps).flat_map(|_| resample(n)).collect();
            idx.truncate(length);
            idx
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct FuturesInfo {
    pub start_value: f64,
    pub years: u32,
    pub scenario: Scenario,
    pub sample: String,
    pub n_paths: usize,
    pub periods: Option<Vec<(Date, Date)>>,
    /// Rolling windows: the date of each window's first return.
    pub window_starts: Option<Vec<Date>>,
}

/// Simulated futures shared by every plan (paired comparison).
#[derive(Clone, Debug, PartialEq)]
pub struct Futures {
    pub dates: Vec<Date>,
    pub columns: Vec<String>,
    pub cash_rate: Vec<f64>,
    /// Per path: T x N prices, row-major; row 0 is today's prices.
    pub paths: Vec<Vec<f64>>,
    pub shares0: Vec<f64>,
    pub current_w: Vec<f64>,
    pub start_value: f64,
    /// Per column, bps.
    pub cost_bps: Vec<f64>,
    pub month_starts: Vec<usize>,
    pub info: FuturesInfo,
    /// H x N prices of the sample's last H bars before the start (unshifted),
    /// ending one return before today's prices.
    pub history: Vec<f64>,
    pub history_dates: Vec<Date>,
}

/// Cost of a column by its source: the registry's, an own history 10 bps.
pub fn cost_of(source: &str, meta: &Registry) -> Result<f64, String> {
    if source.starts_with(OWN) {
        return Ok(OWN_COST_BPS);
    }
    meta.get(source)
        .map(|m| m.cost_bps)
        .ok_or_else(|| format!("{source} is not a registry key"))
}

/// Future price paths of uni's columns from book.as_of (each starting at
/// today's price), and the sample's last bars before it.
pub fn futures(
    book: &Book,
    uni: &Universe,
    spec: &FuturesSpec,
    draw: Draw,
) -> Result<Futures, String> {
    if book.cash < 0.0 {
        return Err(format!(
            "cash balance {:.2} EUR < 0: the export is probably incomplete \
             (set the cash to the balance shown by the broker)",
            book.cash
        ));
    }
    let returns = scenario_returns(
        uni,
        &spec.scenario,
        &spec.bond_yields,
        &spec.financing,
        spec.periods.as_deref(),
    )?;
    let dates = future_dates(book.as_of, spec.years);
    let (t_n, n) = (dates.len(), uni.columns.len());
    let p0 = &uni.prices_now;
    let cost_bps = match &spec.cost_bps {
        None => uni
            .source
            .iter()
            .map(|s| cost_of(s, &uni.meta))
            .collect::<Result<_, _>>()?,
        Some(Cost::One(x)) => vec![*x; n],
        Some(Cost::PerColumn(m)) => uni
            .columns
            .iter()
            .map(|c| {
                m.get(c)
                    .copied()
                    .ok_or_else(|| format!("no cost_bps for {c}"))
            })
            .collect::<Result<_, _>>()?,
    };
    let ledger = &book.ledger;
    let shares0: Vec<f64> = uni
        .columns
        .iter()
        .map(|c| ledger.index_of(c).map_or(0.0, |a| ledger.holdings(a)))
        .collect();
    let value0: Vec<f64> = shares0.iter().zip(p0).map(|(s, p)| s * p).collect();
    let start_value = value0.iter().sum::<f64>() + book.cash;
    let cols: Vec<&[f64]> = uni
        .source
        .iter()
        .map(|s| returns.get(s))
        .collect::<Result<_, _>>()?;
    let n_r = returns.dates.len();
    let len = t_n - 1;
    let (windows, starts) = match draw {
        Draw::Windows(w) => {
            if let Some(bad) = w
                .iter()
                .find(|w| w.len() != len || w.iter().any(|&i| i >= n_r))
            {
                return Err(format!(
                    "a window has {} indices (needs {len}, each < {n_r})",
                    bad.len()
                ));
            }
            (w.to_vec(), None)
        }
        Draw::Bootstrap { n_paths, resample } => {
            (bootstrap_windows(n_r, len, n_paths, resample), None)
        }
        Draw::Rolling { step } => {
            if n_r < len {
                return Err(format!("the sample has {n_r} bars, a window needs {len}"));
            }
            let first: Vec<usize> = (0..=n_r - len).step_by(step.max(1)).collect();
            let w = first.iter().map(|&a| (a..a + len).collect()).collect();
            (w, Some(first.iter().map(|&a| returns.dates[a]).collect()))
        }
    };
    let paths = windows
        .iter()
        .map(|idx| {
            let mut growth = vec![1.0; n];
            let mut prices = Vec::with_capacity(t_n * n);
            prices.extend(p0.iter());
            for &k in idx {
                for i in 0..n {
                    growth[i] *= 1.0 + cols[i][k];
                    prices.push(p0[i] * growth[i]);
                }
            }
            prices
        })
        .collect();

    let full: Vec<&[f64]> = uni
        .source
        .iter()
        .map(|s| uni.returns.get(s))
        .collect::<Result<_, _>>()?;
    let n_full = uni.returns.dates.len();
    let h = spec.history_bars.min(n_full);
    let mut back = vec![1.0; h * n];
    for i in 0..n {
        let mut acc = 1.0;
        for k in (0..h).rev() {
            acc *= 1.0 + full[i][n_full - h + k];
            back[k * n + i] = acc;
        }
    }
    let history = (0..h * n).map(|j| p0[j % n] / back[j]).collect();
    let mut history_dates = Vec::with_capacity(h);
    let mut day = dates[0].days();
    while history_dates.len() < h {
        day -= 1;
        if is_weekday(Date::from_days(day)) {
            history_dates.push(Date::from_days(day));
        }
    }
    history_dates.reverse();

    Ok(Futures {
        cash_rate: vec![spec.cash_rate; t_n],
        month_starts: month_starts(&dates),
        info: FuturesInfo {
            start_value,
            years: spec.years,
            scenario: spec.scenario.clone(),
            sample: uni.sample(),
            n_paths: windows.len(),
            periods: spec.periods.clone(),
            window_starts: starts,
        },
        dates,
        columns: uni.columns.clone(),
        paths,
        current_w: value0.iter().map(|v| v / start_value).collect(),
        shares0,
        start_value,
        cost_bps,
        history,
        history_dates,
    })
}

// --- plans ------------------------------------------------------------------

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transition {
    /// Hold what is there; new money at today's weights; no sales.
    #[default]
    Keep,
    /// Rebalance to the target at once, then within the band.
    Now,
    /// The target in equal monthly steps over `months`, then within the band.
    Gradual,
    /// Never sell; new money buys what is below its target.
    Contributions,
}

/// A number ("inf" allowed) for every column, or one per column (columns
/// left out never trigger).
#[derive(Clone, Debug, PartialEq)]
pub enum Bands {
    One(f64),
    PerColumn(BTreeMap<String, f64>),
}

struct Num(f64);

impl<'de> Deserialize<'de> for Num {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = Num;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a number or \"inf\"")
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Num, E> {
                Ok(Num(v))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Num, E> {
                Ok(Num(v as f64))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Num, E> {
                Ok(Num(v as f64))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Num, E> {
                match v {
                    "inf" => Ok(Num(f64::INFINITY)),
                    _ => Err(E::custom(format!(
                        "expected a number or \"inf\", got {v:?}"
                    ))),
                }
            }
        }
        d.deserialize_any(V)
    }
}

impl<'de> Deserialize<'de> for Bands {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            One(Num),
            PerColumn(BTreeMap<String, Num>),
        }
        Ok(match Repr::deserialize(d)? {
            Repr::One(x) => Bands::One(x.0),
            Repr::PerColumn(m) => Bands::PerColumn(m.into_iter().map(|(k, v)| (k, v.0)).collect()),
        })
    }
}

/// The capital an income phase needs, in EUR of the start date.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Capital {
    Fixed(f64),
    /// A step function of the date (e.g. of the age then: a longer income
    /// phase needs more): each entry holds from its date on, the first also
    /// before it. Sorted by date.
    ByDate(Vec<(Date, f64)>),
}

impl Capital {
    pub fn at(&self, d: Date) -> f64 {
        match self {
            Capital::Fixed(x) => *x,
            Capital::ByDate(steps) => steps
                .iter()
                .take_while(|(from, _)| *from <= d)
                .last()
                .or(steps.first())
                .map_or(f64::NAN, |(_, x)| *x),
        }
    }
}

/// Live off the depot once it can carry it (engine `Switch`): on each month
/// start, once the after-tax value reaches `capital`, switch to `target`
/// (the sales taxed), stop saving and withdraw `monthly_net` each month, the
/// tax on the sales on top. Amounts in EUR of the start date, grown with
/// `inflation` p.a.
///
/// `pension`: a net monthly pension in EUR of the start date, paid from
/// `pension_from` ("YYYY-MM"; None: from the start) and raised by
/// `pension_growth` every 1 July after the start (Rentenanpassung, also
/// before it is paid). It lowers the withdrawal; a pension above the need is
/// not saved.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct IncomeGoal {
    pub target: BTreeMap<String, f64>,
    pub capital: Capital,
    #[serde(default = "default_monthly_net")]
    pub monthly_net: f64,
    #[serde(default = "default_inflation")]
    pub inflation: f64,
    #[serde(default)]
    pub pension: f64,
    #[serde(default)]
    pub pension_from: Option<String>,
    #[serde(default)]
    pub pension_growth: f64,
}

fn default_monthly_net() -> f64 {
    2000.0
}

fn default_inflation() -> f64 {
    0.02
}

fn years_since(d: Date, d0: Date) -> f64 {
    (d.days() - d0.days()) as f64 / 365.25
}

/// The 1 Julys after `d0`, up to and including `d`.
fn julys_between(d0: Date, d: Date) -> i32 {
    (d0.year..=d.year)
        .filter(|&y| {
            let july = Date::new(y, 7, 1).expect("1 July");
            d0 < july && july <= d
        })
        .count() as i32
}

impl IncomeGoal {
    pub fn switch(
        &self,
        dates: &[Date],
        month_starts: &[usize],
        target: Vec<f64>,
    ) -> Result<Switch, String> {
        let t_n = dates.len();
        let grow = |t: usize| (1.0 + self.inflation).powf(years_since(dates[t], dates[0]));
        let mut required = vec![None; t_n];
        let mut withdraw = vec![0.0; t_n];
        for &t in month_starts {
            required[t] = Some(self.capital.at(dates[t]) * grow(t));
        }
        let from = self
            .pension_from
            .as_deref()
            .map(month_or_date)
            .transpose()?;
        for &t in month_starts.iter().skip(1) {
            withdraw[t] = self.monthly_net * grow(t);
            if self.pension != 0.0 && from.is_none_or(|f| dates[t] >= f) {
                let paid = self.pension
                    * (1.0 + self.pension_growth).powi(julys_between(dates[0], dates[t]));
                withdraw[t] = (withdraw[t] - paid).max(0.0);
            }
        }
        Ok(Switch {
            required,
            weights: target,
            withdraw,
        })
    }
}

/// A causal rule mapping prices (history + path) to target weights per bar.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    Leverage(LeverageRule),
    /// A strategy tree (its own rebalance rule is not used: the plan's band
    /// is). Leveraged columns read their own prices as signals.
    Tree(Strategy),
}

impl Rule {
    /// T x N weights for T x N `prices`; row t uses prices up to t.
    pub fn weights(
        &self,
        prices: &[f64],
        dates: &[Date],
        columns: &[String],
    ) -> Result<Vec<f64>, String> {
        match self {
            Rule::Leverage(r) => r.weights(prices, dates, columns),
            Rule::Tree(s) => s.weights(&Market {
                dates: dates.to_vec(),
                asset_keys: columns.to_vec(),
                prices: prices.to_vec(),
                cash_rate: None,
                signal_prices: None,
                start: 0,
                end: None,
            }),
        }
    }
}

/// Net salary until the end of `until` ("YYYY-MM"), raised by `growth` a
/// year; what is left after `spending_monthly` is saved. After it the depot
/// pays the spending (grown with the plan's inflation) less the pension.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Salary {
    pub net_monthly: f64,
    pub spending_monthly: f64,
    pub until: String,
    #[serde(default)]
    pub growth: f64,
}

/// A home, counted in the wealth; sold in `sale` ("YYYY-MM"), its value
/// less `sale_cost` goes into the depot that month, tax-free (owner-occupied).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Home {
    pub value: f64,
    #[serde(default)]
    pub growth: f64,
    #[serde(default)]
    pub sale: Option<String>,
    #[serde(default)]
    pub sale_cost: f64,
}

/// Who the plan is for. Amounts in EUR of the start date.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// "YYYY-MM".
    pub born: String,
    #[serde(default = "life_expectancy")]
    pub life_expectancy: f64,
    #[serde(default)]
    pub salary: Option<Salary>,
    #[serde(default)]
    pub pension: Option<PensionPoints>,
    #[serde(default)]
    pub home: Option<Home>,
    /// Name -> "YYYY-MM", for phases that start at an event.
    #[serde(default)]
    pub events: BTreeMap<String, String>,
}

fn life_expectancy() -> f64 {
    90.0
}

impl Profile {
    /// The named months: the user's, plus `salary_end` (the month after the
    /// salary's last), `pension_start` and `home_sale`.
    pub fn events(&self) -> Result<BTreeMap<String, Date>, String> {
        let mut out = BTreeMap::new();
        for (k, v) in &self.events {
            out.insert(k.clone(), month_or_date(v)?);
        }
        if let Some(s) = &self.salary {
            let last = month_or_date(&s.until)?;
            out.insert(
                "salary_end".into(),
                month_end(last.year, last.month).add_days(1),
            );
        }
        if let Some(p) = &self.pension {
            out.insert("pension_start".into(), month_or_date(&p.start)?);
        }
        if let Some(sale) = self.home.as_ref().and_then(|h| h.sale.as_deref()) {
            out.insert("home_sale".into(), month_or_date(sale)?);
        }
        Ok(out)
    }

    /// Age in years on `d`.
    pub fn age_at(&self, d: Date) -> Result<f64, String> {
        Ok(years_since(d, month_or_date(&self.born)?))
    }
}

/// The profile's net pension paid at each bar (0 before its start), raised
/// every 1 July after the start date.
fn pension_paid(plan: &Plan, dates: &[Date]) -> Result<Vec<f64>, String> {
    let Some(p) = plan.profile.as_ref().and_then(|pr| pr.pension.as_ref()) else {
        return Ok(vec![0.0; dates.len()]);
    };
    let from = month_or_date(&p.start)?;
    dates
        .iter()
        .map(|&d| {
            if d < from {
                return Ok(0.0);
            }
            let raised = (1.0 + p.growth).powi(julys_between(dates[0], d));
            // a known net amount is raised as it is
            match p.net_monthly {
                Some(net) => Ok(net * raised),
                None => net_monthly_raised(p, dates[0], raised),
            }
        })
        .collect()
}

/// Money in from a home sale per bar (on the first month start from the
/// sale's month).
fn home_sale(plan: &Plan, dates: &[Date], month_starts: &[usize]) -> Result<Vec<f64>, String> {
    let mut out = vec![0.0; dates.len()];
    let Some(h) = plan.profile.as_ref().and_then(|pr| pr.home.as_ref()) else {
        return Ok(out);
    };
    if let Some(sale) = &h.sale {
        let from = month_or_date(sale)?;
        if let Some(&t) = month_starts.iter().skip(1).find(|&&t| dates[t] >= from) {
            out[t] = h.value
                * (1.0 + h.growth).powf(years_since(dates[t], dates[0]))
                * (1.0 - h.sale_cost);
        }
    }
    Ok(out)
}

/// When a phase starts, tested on month starts: from a month ("YYYY-MM")
/// on, once the after-tax value reaches a capital (EUR of the start date,
/// grown with the plan's inflation), or from a profile event's month on.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    Date(String),
    Capital(f64),
    Event(String),
}

/// How a phase gets from the holdings before it to its own.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shift {
    /// Rebalance at once, then within the band.
    #[default]
    Now,
    /// In equal monthly steps over `months`, then within the band.
    Gradual { months: u32 },
    /// Never sell; new money buys what is below its target.
    Contributions,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Holding {
    /// Today's weights.
    Current,
    Mix(BTreeMap<String, f64>),
    /// Every change of its targets is traded.
    Rule(Rule),
}

/// A part of the plan's timeline. The first starts at once; each later one
/// at its trigger, after the one before it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Phase {
    pub name: String,
    #[serde(default)]
    pub start: Option<Trigger>,
    pub holding: Holding,
    #[serde(default)]
    pub shift: Shift,
    /// Net monthly need paid from the depot from here on (EUR of the start
    /// date, grown with the inflation); saving stops.
    #[serde(default)]
    pub withdraw: Option<f64>,
    /// Monthly saving from here on; None: the plan's savings go on.
    #[serde(default)]
    pub savings: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct Plan {
    /// Column -> weight; None: keep today's weights.
    pub target: Option<BTreeMap<String, f64>>,
    pub transition: Transition,
    pub months: u32,
    pub band: Option<f64>,
    /// Drift bands above / below the target; None: `band`.
    pub band_up: Option<Bands>,
    pub band_down: Option<Bands>,
    pub new_money: NewMoney,
    pub monthly_savings: f64,
    /// Last month with an instalment ("YYYY-MM"); None: all.
    pub savings_until: Option<String>,
    /// (first month "YYYY-MM", new monthly amount), in order.
    pub savings_changes: Vec<(String, f64)>,
    /// Fill the Sparer-Pauschbetrag each December.
    pub harvest: bool,
    /// Replaces the target; every change of its target is traded.
    pub rule: Option<Rule>,
    pub credit: Option<CrashCredit>,
    pub income: Option<IncomeGoal>,
    /// Notgroschen: EUR of the start cash kept outside the depot (not
    /// invested, no interest, never withdrawn), added to the liquidation value.
    pub reserve: f64,
    /// Replace `target`, `rule`, `transition` and `income`.
    pub phases: Vec<Phase>,
    /// Grows the phases' capitals and withdrawals.
    pub inflation: f64,
    /// Salary, pension, home and events; needs `phases`.
    pub profile: Option<Profile>,
}

impl Default for Plan {
    fn default() -> Self {
        Plan {
            target: None,
            transition: Transition::Keep,
            months: 12,
            band: Some(0.05),
            band_up: None,
            band_down: None,
            new_money: NewMoney::Target,
            monthly_savings: 0.0,
            savings_until: None,
            savings_changes: Vec::new(),
            harvest: false,
            rule: None,
            credit: None,
            income: None,
            reserve: 0.0,
            phases: Vec::new(),
            inflation: default_inflation(),
            profile: None,
        }
    }
}

/// Whether the first phase runs as a stage from the first bar: one that
/// does not sell (the plan's base then holds today's weights, so its bands
/// can serve the later phases), that withdraws, or a rule that does not
/// switch at once (the base run has no gradual shift into a rule).
fn first_is_stage(p: &Phase) -> bool {
    matches!(p.holding, Holding::Current)
        || p.shift == Shift::Contributions
        || p.withdraw.is_some()
        || matches!(
            (&p.holding, p.shift),
            (Holding::Rule(_), Shift::Gradual { .. })
        )
}

/// The plan the engine's base runs (the first phase unless it is a stage).
fn base_plan(plan: &Plan) -> Result<Plan, String> {
    let old: Vec<&str> = [
        ("target", plan.target.is_some()),
        ("rule", plan.rule.is_some()),
        ("income", plan.income.is_some()),
        ("transition", plan.transition != Transition::Keep),
    ]
    .into_iter()
    .filter_map(|(f, set)| set.then_some(f))
    .collect();
    if !old.is_empty() {
        return Err(format!("phases replace {}: drop them", old.join(", ")));
    }
    let first = &plan.phases[0];
    if first.start.is_some() {
        return Err(format!(
            "the first phase ({}) starts at once: drop its start",
            first.name
        ));
    }
    if first.savings.is_some() && plan.profile.as_ref().is_some_and(|pr| pr.salary.is_some()) {
        return Err(format!(
            "the first phase ({}) saves what the salary leaves: drop its savings, or change the saving in a later phase",
            first.name
        ));
    }
    let mut base = Plan {
        phases: Vec::new(),
        monthly_savings: first.savings.unwrap_or(plan.monthly_savings),
        ..plan.clone()
    };
    if first_is_stage(first) {
        return Ok(base);
    }
    match (&first.holding, first.shift) {
        (Holding::Rule(r), _) => base.rule = Some(r.clone()),
        (Holding::Mix(m), shift) => {
            base.target = Some(m.clone());
            (base.transition, base.months) = match shift {
                Shift::Gradual { months } => (Transition::Gradual, months),
                _ => (Transition::Now, plan.months),
            };
        }
        (Holding::Current, _) => unreachable!("a stage"),
    }
    Ok(base)
}

/// The engine stages of the plan's phases (with the first one if it is a
/// stage), on the path `prices`.
fn phase_stages(
    plan: &Plan,
    base: &Plan,
    fut: &Futures,
    prices: &[f64],
) -> Result<Vec<Stage>, String> {
    let (dates, ms, cols) = (&fut.dates, &fut.month_starts, &fut.columns);
    let (t_n, n) = (dates.len(), cols.len());
    let grow = |t: usize| (1.0 + plan.inflation).powf(years_since(dates[t], dates[0]));
    let saved = contributions(base, dates, ms)?.unwrap_or_else(|| vec![0.0; t_n]);
    let events = plan
        .profile
        .as_ref()
        .map_or_else(|| Ok(BTreeMap::new()), Profile::events)?;
    let pension = pension_paid(plan, dates)?;
    let sale = home_sale(plan, dates, ms)?;
    let mut before = saved.clone();
    let skip = usize::from(!first_is_stage(&plan.phases[0]));
    plan.phases
        .iter()
        .skip(skip)
        .map(|ph| {
            let mut required = vec![None; t_n];
            let from = match &ph.start {
                Some(Trigger::Date(m)) => Some(month_or_date(m)?),
                Some(Trigger::Event(e)) => Some(*events.get(e).ok_or_else(|| {
                    format!(
                        "phase {}: no profile event {e:?} (events: {:?})",
                        ph.name,
                        events.keys().collect::<Vec<_>>()
                    )
                })?),
                Some(Trigger::Capital(_)) | None => None,
            };
            for &t in ms {
                required[t] = match (&ph.start, from) {
                    (Some(Trigger::Capital(c)), _) => Some(c * grow(t)),
                    (_, Some(d)) if dates[t] < d => None,
                    _ => Some(f64::MIN),
                };
            }
            let weights = match &ph.holding {
                Holding::Current => fut
                    .current_w
                    .iter()
                    .copied()
                    .cycle()
                    .take(t_n * n)
                    .collect(),
                Holding::Mix(m) => vector(cols, m)?.into_iter().cycle().take(t_n * n).collect(),
                Holding::Rule(r) => rule_weights(r, fut, prices)?,
            };
            let flows = match (ph.withdraw, ph.savings) {
                // the one before goes on (saving or paying out)
                (None, None) => before.clone(),
                (w, s) => {
                    let mut f = sale.clone();
                    for &t in ms.iter().skip(1) {
                        f[t] += match w {
                            // a pension above the need is not saved
                            Some(x) => -(x * grow(t) - pension[t]).max(0.0),
                            None => s.unwrap_or(0.0),
                        };
                    }
                    f
                }
            };
            let rule = matches!(ph.holding, Holding::Rule(_));
            let sells = !matches!(ph.holding, Holding::Current) && ph.shift != Shift::Contributions;
            let (threshold, months) = match ph.shift {
                _ if !sells => (f64::INFINITY, 0),
                Shift::Gradual { months } => (1e-9, months),
                _ if rule => (1e-9, 0),
                _ => (0.0, 0),
            };
            before = flows.clone();
            Ok(Stage {
                required,
                weights,
                flows,
                months,
                threshold,
                sells,
                new_money: if ph.shift == Shift::Contributions {
                    NewMoney::Underweight
                } else {
                    NewMoney::Target
                },
            })
        })
        .collect()
}

/// Weights by name as a vector over `columns`; >= 0, summing to <= 1.
fn vector(columns: &[String], weights: &BTreeMap<String, f64>) -> Result<Vec<f64>, String> {
    let unknown: Vec<&String> = weights.keys().filter(|k| !columns.contains(k)).collect();
    if !unknown.is_empty() {
        return Err(format!("target names unknown columns {unknown:?}"));
    }
    let v: Vec<f64> = columns
        .iter()
        .map(|c| weights.get(c).copied().unwrap_or(0.0))
        .collect();
    if v.iter().sum::<f64>() > 1.0 + 1e-9 || v.iter().any(|w| *w < 0.0) {
        return Err("target weights must be >= 0 and sum to <= 1".into());
    }
    Ok(v)
}

fn bands(columns: &[String], b: &Option<Bands>) -> Result<Option<PerAsset>, String> {
    Ok(match b {
        None => None,
        Some(Bands::One(x)) => Some(PerAsset::One(*x)),
        Some(Bands::PerColumn(m)) => {
            let unknown: Vec<&String> = m.keys().filter(|k| !columns.contains(k)).collect();
            if !unknown.is_empty() {
                return Err(format!("bands name unknown columns {unknown:?}"));
            }
            Some(PerAsset::Each(
                columns
                    .iter()
                    .map(|c| m.get(c).copied().unwrap_or(f64::INFINITY))
                    .collect(),
            ))
        }
    })
}

/// The path's prices and dates preceded by the futures' history bars.
pub fn with_history(fut: &Futures, prices: &[f64]) -> (Vec<f64>, Vec<Date>) {
    let p = fut.history.iter().chain(prices).copied().collect();
    let d = fut
        .history_dates
        .iter()
        .chain(&fut.dates)
        .copied()
        .collect();
    (p, d)
}

/// The rule's targets on the path's bars, computed on history + path.
fn rule_weights(rule: &Rule, fut: &Futures, prices: &[f64]) -> Result<Vec<f64>, String> {
    let (p, d) = with_history(fut, prices);
    let w = rule.weights(&p, &d, &fut.columns)?;
    if w.len() != p.len() {
        return Err(format!(
            "rule returned {} weights, expected {}",
            w.len(),
            p.len()
        ));
    }
    Ok(w[w.len() - prices.len()..].to_vec())
}

/// Monthly instalments on the month starts after the first (until
/// `savings_until`), changed from each `savings_changes` month on.
fn contributions(
    plan: &Plan,
    dates: &[Date],
    month_starts: &[usize],
) -> Result<Option<Vec<f64>>, String> {
    if let Some(pr) = &plan.profile {
        return profile_contributions(plan, pr, dates, month_starts).map(Some);
    }
    if plan.monthly_savings == 0.0 && plan.savings_changes.is_empty() {
        return Ok(None);
    }
    let mut bars: Vec<usize> = month_starts.iter().skip(1).copied().collect();
    if let Some(until) = &plan.savings_until {
        let d = month_or_date(until)?;
        let last = month_end(d.year, d.month);
        bars.retain(|&t| dates[t] <= last);
    }
    let mut out = vec![0.0; dates.len()];
    for &t in &bars {
        out[t] = plan.monthly_savings;
    }
    for (month, amount) in &plan.savings_changes {
        let from = month_or_date(month)?;
        for &t in bars.iter().filter(|&&t| dates[t] >= from) {
            out[t] = *amount;
        }
    }
    Ok(Some(out))
}

/// With a profile: the salary's savings until it ends, then the spending less
/// the pension out of the depot (without a salary the plan's savings), plus
/// a home sale.
fn profile_contributions(
    plan: &Plan,
    pr: &Profile,
    dates: &[Date],
    month_starts: &[usize],
) -> Result<Vec<f64>, String> {
    let mut out = match &pr.salary {
        None => contributions(
            &Plan {
                profile: None,
                ..plan.clone()
            },
            dates,
            month_starts,
        )?
        .unwrap_or_else(|| vec![0.0; dates.len()]),
        Some(s) => {
            if plan.monthly_savings != 0.0
                || !plan.savings_changes.is_empty()
                || plan.savings_until.is_some()
            {
                return Err("the profile's salary sets the savings: drop monthly_savings, savings_changes and savings_until".into());
            }
            let end = pr.events()?["salary_end"];
            let pension = pension_paid(plan, dates)?;
            let mut out = vec![0.0; dates.len()];
            for &t in month_starts.iter().skip(1) {
                let y = years_since(dates[t], dates[0]);
                out[t] = if dates[t] < end {
                    (s.net_monthly - s.spending_monthly) * (1.0 + s.growth).powf(y)
                } else {
                    -(s.spending_monthly * (1.0 + plan.inflation).powf(y) - pension[t]).max(0.0)
                };
            }
            out
        }
    };
    for (o, x) in out.iter_mut().zip(home_sale(plan, dates, month_starts)?) {
        *o += x;
    }
    Ok(out)
}

/// One plan on one path (`prices`: T x N, as a path of `fut`).
pub fn run_plan(
    fut: &Futures,
    prices: &[f64],
    plan: &Plan,
    book: &Book,
    uni: &Universe,
    order_fee: f64,
) -> Result<SimResult, String> {
    let cols = &fut.columns;
    let (t_n, n) = (fut.dates.len(), cols.len());
    if prices.len() != t_n * n {
        return Err(format!("path has {} prices for {t_n} x {n}", prices.len()));
    }
    if !(0.0..=book.cash).contains(&plan.reserve) {
        return Err(format!(
            "reserve {:.2} must be >= 0 and at most the cash {:.2}",
            plan.reserve, book.cash
        ));
    }
    let base;
    let (plan, stages) = if plan.phases.is_empty() {
        if plan.profile.is_some() {
            return Err("a profile needs phases".into());
        }
        (plan, Vec::new())
    } else {
        base = base_plan(plan)?;
        let stages = phase_stages(plan, &base, fut, prices)?;
        (&base, stages)
    };
    let mut ledger = book.ledger.clone();
    for (c, tt) in cols.iter().zip(&uni.tax_types) {
        if ledger.index_of(c).is_none() {
            ledger.add_asset(c, tt.clone())?;
        }
    }
    let target = match &plan.target {
        None => fut.current_w.clone(),
        Some(t) => vector(cols, t)?,
    };
    let tile = |w: &[f64]| -> Vec<f64> { w.iter().copied().cycle().take(t_n * n).collect() };
    let with = |threshold: f64, band: Option<f64>| RebalanceRule {
        threshold,
        band,
        every: None,
    };
    let (weights, rebalance, new_money) = if let Some(rule) = &plan.rule {
        (
            rule_weights(rule, fut, prices)?,
            with(1e-9, plan.band),
            plan.new_money,
        )
    } else if plan.transition == Transition::Keep || plan.target.is_none() {
        (
            tile(&fut.current_w),
            // a phase plan's later phases rebalance within the band
            with(
                f64::INFINITY,
                if stages.is_empty() { None } else { plan.band },
            ),
            NewMoney::Target,
        )
    } else {
        match plan.transition {
            Transition::Now => (tile(&target), with(0.0, plan.band), plan.new_money),
            Transition::Gradual => {
                let mut w = tile(&target);
                let months = plan.months.max(1) as usize;
                let ms = &fut.month_starts;
                for (k, &a) in ms.iter().take(months).enumerate() {
                    let b = ms.get(k + 1).copied().unwrap_or(t_n);
                    let f = (k + 1) as f64 / months as f64;
                    for t in a..b {
                        for i in 0..n {
                            w[t * n + i] = fut.current_w[i] + f * (target[i] - fut.current_w[i]);
                        }
                    }
                }
                (w, with(1e-9, plan.band), plan.new_money)
            }
            Transition::Contributions => (
                tile(&target),
                with(f64::INFINITY, None),
                NewMoney::Underweight,
            ),
            Transition::Keep => unreachable!("handled above"),
        }
    };
    let credit = match &plan.credit {
        None => None,
        Some(cc) => {
            let (p, d) = with_history(fut, prices);
            Some(cc.engine_credit(&p, &d, cols, &uni.source, &uni.meta, &fut.cash_rate, t_n)?)
        }
    };
    let switch = match &plan.income {
        None => None,
        Some(g) => Some(g.switch(&fut.dates, &fut.month_starts, vector(cols, &g.target)?)?),
    };
    let market = Market {
        dates: fut.dates.clone(),
        asset_keys: cols.clone(),
        prices: prices.to_vec(),
        cash_rate: Some(fut.cash_rate.clone()),
        signal_prices: None,
        start: 0,
        end: None,
    };
    let config = SimConfig {
        rebalance,
        cost_bps: PerAsset::Each(fut.cost_bps.clone()),
        initial_capital: book.cash - plan.reserve,
        contributions: contributions(plan, &fut.dates, &fut.month_starts)?,
        initial_shares: Some(fut.shares0.clone()),
        order_fee,
        new_money,
        harvest_allowance: plan.harvest,
        band_up: bands(cols, &plan.band_up)?,
        band_down: bands(cols, &plan.band_down)?,
        credit,
        switch,
        stages,
    };
    simulate(&market, &weights, &config, Some(&mut ledger))
}

// --- running and summarising ------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct RunOptions {
    /// EUR per order (Trade Republic: 1 EUR, savings plans free).
    pub order_fee: f64,
    /// Report the years until the pre-tax value first reaches each level.
    pub hit_levels: Vec<f64>,
    /// Report the pre-tax value at each month start and the end.
    pub curves: bool,
}

impl Default for RunOptions {
    fn default() -> Self {
        RunOptions {
            order_fee: 1.0,
            hit_levels: Vec::new(),
            curves: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct CreditRow {
    pub draws: usize,
    pub margin_calls: usize,
    pub interest_paid: f64,
}

/// Years are since the start; NaN: never.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct IncomeRow {
    pub years_to_switch: f64,
    pub switch_value: f64,
    pub switch_tax: f64,
    pub shortfall: f64,
    pub years_to_shortfall: f64,
    /// The liquidation value in EUR of the start date.
    pub real_end_value: f64,
}

impl IncomeRow {
    /// The income started and no withdrawal fell short to the horizon.
    pub fn lasted(&self) -> bool {
        self.shortfall <= 0.0 && !self.years_to_switch.is_nan()
    }

    /// Years until the money ran out: the first shortfall, or 0 when the
    /// income never started; NaN: it lasted.
    pub fn years_lasting(&self) -> f64 {
        if self.years_to_switch.is_nan() {
            0.0
        } else {
            self.years_to_shortfall
        }
    }
}

/// One (path, plan).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct PlanRow {
    pub path: usize,
    pub plan: String,
    /// After selling everything at the horizon and paying that tax.
    pub liquidation_value: f64,
    pub paid_in: f64,
    pub tax_paid: f64,
    pub n_trades: usize,
    pub n_rebalances: usize,
    pub max_drawdown: f64,
    pub credit: Option<CreditRow>,
    pub income: Option<IncomeRow>,
    pub curve: Option<Vec<f64>>,
    /// Per `RunOptions::hit_levels`: years until reached, NaN: never.
    pub years_to: Vec<f64>,
    /// Per `Plan::phases`.
    pub phases: Vec<PhaseRow>,
    /// The profile's home at the horizon, unless sold by then.
    pub home_value: f64,
}

/// Years are since the start; NaN: never.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct PhaseRow {
    pub name: String,
    pub years_to_start: f64,
    /// The after-tax value when it started, and the tax on its sales.
    pub value_at_start: f64,
    pub tax_at_start: f64,
}

/// One row per (path, plan) for the paths `paths` of `fut`, path by path.
pub fn run_plans(
    fut: &Futures,
    book: &Book,
    uni: &Universe,
    plans: &[(String, Plan)],
    opts: &RunOptions,
    paths: Range<usize>,
) -> Result<Vec<PlanRow>, String> {
    let d0 = fut.dates[0];
    let years = |d: Option<Date>| d.map_or(f64::NAN, |d| years_since(d, d0));
    let mut rows = Vec::new();
    for path in paths {
        let prices = fut
            .paths
            .get(path)
            .ok_or_else(|| format!("no path {path} (of {})", fut.paths.len()))?;
        for (name, plan) in plans {
            let res = run_plan(fut, prices, plan, book, uni, opts.order_fee)?;
            let liquidation_value = res.liquidation_value + plan.reserve;
            let eq = &res.equity;
            let credit = res.credit.as_ref().map(|c| CreditRow {
                draws: c
                    .events
                    .iter()
                    .filter(|e| e.kind == CreditEventKind::Draw)
                    .count(),
                margin_calls: c.margin_calls,
                interest_paid: c.interest_paid,
            });
            // The first stage of a phase plan is its second phase, unless the
            // first one runs as a stage.
            let first = plan
                .phases
                .first()
                .map_or(0, |p| usize::from(first_is_stage(p)));
            let phases: Vec<PhaseRow> = plan
                .phases
                .iter()
                .enumerate()
                .map(
                    |(k, ph)| match (k + first).checked_sub(1).and_then(|j| res.stages.get(j)) {
                        Some(s) => PhaseRow {
                            name: ph.name.clone(),
                            years_to_start: years(s.date),
                            value_at_start: s.value,
                            tax_at_start: s.tax,
                        },
                        None => PhaseRow {
                            name: ph.name.clone(),
                            years_to_start: 0.0,
                            value_at_start: fut.start_value,
                            tax_at_start: 0.0,
                        },
                    },
                )
                .collect();
            // The income phase: the old goal's switch, the first phase that
            // withdraws, or the end of the profile's salary.
            let income_phase = plan.phases.iter().position(|p| p.withdraw.is_some());
            let salary_end = match plan.profile.as_ref().filter(|pr| pr.salary.is_some()) {
                Some(pr) => Some(pr.events()?["salary_end"]),
                None => None,
            };
            let last = *fut.dates.last().expect("a path has bars");
            let switch = match (&plan.income, income_phase, salary_end) {
                (Some(g), _, _) => res
                    .switch
                    .as_ref()
                    .map(|s| (s.date, s.value, s.tax, g.inflation)),
                (None, Some(k), _) => res
                    .stages
                    .get(k + first - 1)
                    .map(|s| (s.date, s.value, s.tax, plan.inflation)),
                (None, None, Some(end)) => Some((
                    (end <= last).then(|| fut.dates[fut.dates.partition_point(|d| *d < end)]),
                    f64::NAN,
                    0.0,
                    plan.inflation,
                )),
                _ => None,
            };
            let income = switch.map(|(date, value, tax, inflation)| IncomeRow {
                years_to_switch: years(date),
                switch_value: value,
                switch_tax: tax,
                shortfall: res.shortfall,
                years_to_shortfall: years(res.shortfall_date),
                real_end_value: liquidation_value / (1.0 + inflation).powf(years(Some(last))),
            });
            let home_value = match plan.profile.as_ref().and_then(|pr| pr.home.as_ref()) {
                Some(h)
                    if h.sale
                        .as_deref()
                        .map(month_or_date)
                        .transpose()?
                        .is_none_or(|d| d > last) =>
                {
                    h.value * (1.0 + h.growth).powf(years(Some(last)))
                }
                _ => 0.0,
            };
            let curve = opts.curves.then(|| {
                fut.month_starts
                    .iter()
                    .map(|&t| eq[t])
                    .chain(eq.last().copied())
                    .collect()
            });
            let years_to = opts
                .hit_levels
                .iter()
                .map(|&level| years(eq.iter().position(|v| *v >= level).map(|t| fut.dates[t])))
                .collect();
            rows.push(PlanRow {
                path,
                plan: name.clone(),
                liquidation_value,
                paid_in: res.flows.iter().sum(),
                tax_paid: res.total_tax,
                n_trades: res.n_trades,
                n_rebalances: res.n_rebalances,
                max_drawdown: res.net.max_drawdown,
                credit,
                income,
                curve,
                years_to,
                phases,
                home_value,
            });
        }
    }
    Ok(rows)
}

/// Futures, then every plan on every path (paired: each plan sees the same
/// futures).
pub fn compare_plans(
    book: &Book,
    uni: &Universe,
    plans: &[(String, Plan)],
    spec: &FuturesSpec,
    draw: Draw,
    opts: &RunOptions,
) -> Result<(FuturesInfo, Vec<PlanRow>), String> {
    let fut = futures(book, uni, spec, draw)?;
    let rows = run_plans(&fut, book, uni, plans, opts, 0..fut.paths.len())?;
    Ok((fut.info, rows))
}

/// The highest `plan.income.monthly_net` (EUR of the start date, grown with
/// the goal's inflation, the pension deducted) that at least `confidence` of
/// the paths of `fut` pay to the horizon: the income starts and no withdrawal
/// falls short. Bisection to `tol` EUR between 0 and an upper bound doubled
/// from start_value / 12; 0 if even nothing fails.
pub fn sustainable_withdrawal(
    fut: &Futures,
    book: &Book,
    uni: &Universe,
    plan: &Plan,
    confidence: f64,
    order_fee: f64,
    tol: f64,
) -> Result<f64, String> {
    let goal = plan
        .income
        .as_ref()
        .ok_or("sustainable_withdrawal needs a plan with an income goal")?;
    let opts = RunOptions {
        order_fee,
        ..RunOptions::default()
    };
    let lasts = |m: f64| -> Result<bool, String> {
        let p = Plan {
            income: Some(IncomeGoal {
                monthly_net: m,
                ..goal.clone()
            }),
            ..plan.clone()
        };
        let rows = run_plans(
            fut,
            book,
            uni,
            &[("p".into(), p)],
            &opts,
            0..fut.paths.len(),
        )?;
        let ok = rows
            .iter()
            .filter(|r| r.income.as_ref().is_some_and(IncomeRow::lasted))
            .count();
        Ok(ok as f64 / rows.len() as f64 >= confidence)
    };
    let (mut lo, mut hi) = (0.0, fut.start_value.max(1.0) / 12.0);
    if !lasts(lo)? {
        return Ok(0.0);
    }
    for _ in 0..60 {
        if !lasts(hi)? {
            break;
        }
        (lo, hi) = (hi, 2.0 * hi);
    }
    while hi - lo > tol {
        let mid = (lo + hi) / 2.0;
        if lasts(mid)? {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Ok(lo)
}

/// How long the money of a plan with an income goal lasts.
#[derive(Clone, Debug, PartialEq)]
pub struct Survival {
    pub plan: String,
    /// Per age asked for: the share of paths whose money lasts to it; NaN
    /// past the horizon.
    pub lasts_to: Vec<f64>,
    /// The median age at which the money runs out; None when at least half
    /// of the paths last to the horizon.
    pub median_depletion_age: Option<f64>,
}

/// Per plan with an income goal (sorted by name), from
/// `IncomeRow::years_lasting` of each path; `age` today. At the horizon the
/// share that lasts is that of `IncomeRow::lasted`.
pub fn survival(rows: &[PlanRow], horizon_years: f64, age: f64, ages: &[f64]) -> Vec<Survival> {
    let mut by_plan: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
    for r in rows {
        if let Some(i) = &r.income {
            by_plan.entry(&r.plan).or_default().push(i.years_lasting());
        }
    }
    by_plan
        .into_iter()
        .map(|(plan, y)| {
            let lasts_to = ages
                .iter()
                .map(|&a| {
                    if a - age > horizon_years {
                        return f64::NAN;
                    }
                    let n = y.iter().filter(|v| v.is_nan() || **v >= a - age).count();
                    n as f64 / y.len() as f64
                })
                .collect();
            // Never ran out = infinitely late; the median stays finite only
            // when more than half ran out.
            let mut v: Vec<f64> = y
                .iter()
                .map(|x| if x.is_nan() { f64::INFINITY } else { *x })
                .collect();
            v.sort_by(|a, b| a.partial_cmp(b).expect("no NaN"));
            let k = v.len() / 2;
            let m = if v.len() % 2 == 1 {
                v[k]
            } else {
                (v[k - 1] + v[k]) / 2.0
            };
            Survival {
                plan: plan.to_string(),
                lasts_to,
                median_depletion_age: m.is_finite().then_some(age + m),
            }
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct VsBenchmark {
    /// P(more than the benchmark on the same path).
    pub p_better: f64,
    pub median_gain: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlanSummary {
    pub plan: String,
    pub wealth_p5: f64,
    pub wealth_p50: f64,
    pub wealth_p95: f64,
    /// Of the median wealth on the start value plus the mean paid in.
    pub cagr_p50: f64,
    pub max_dd_p50: f64,
    pub max_dd_p5: f64,
    pub tax_paid_p50: f64,
    pub trades_p50: f64,
    pub vs_benchmark: Option<VsBenchmark>,
}

/// Linear-interpolated quantile, NaN ignored.
pub fn quantile(values: &[f64], q: f64) -> f64 {
    let mut v: Vec<f64> = values.iter().copied().filter(|x| !x.is_nan()).collect();
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(|a, b| a.partial_cmp(b).expect("no NaN"));
    let pos = q * (v.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = (lo + 1).min(v.len() - 1);
    v[lo] + (v[hi] - v[lo]) * (pos - lo as f64)
}

/// Per plan (sorted by name): percentiles of the after-tax wealth, its CAGR
/// on the start value (savings counted as paid in), and against
/// `benchmark` on the same paths.
pub fn summarise(
    rows: &[PlanRow],
    start_value: f64,
    years: f64,
    benchmark: &str,
) -> Vec<PlanSummary> {
    let mut by_plan: BTreeMap<&str, Vec<&PlanRow>> = BTreeMap::new();
    for r in rows {
        by_plan.entry(&r.plan).or_default().push(r);
    }
    let wealth = |g: &[&PlanRow]| -> BTreeMap<usize, f64> {
        g.iter().map(|r| (r.path, r.liquidation_value)).collect()
    };
    let bench = by_plan.get(benchmark).map(|g| wealth(g));
    by_plan
        .iter()
        .map(|(plan, g)| {
            let w: Vec<f64> = wealth(g).into_values().collect();
            let field = |f: fn(&PlanRow) -> f64| g.iter().map(|r| f(r)).collect::<Vec<f64>>();
            let paid: Vec<f64> = field(|r| r.paid_in);
            let base = start_value + paid.iter().sum::<f64>() / paid.len() as f64;
            let dd = field(|r| r.max_drawdown);
            let median = quantile(&w, 0.5);
            let vs_benchmark = bench.as_ref().filter(|_| *plan != benchmark).map(|b| {
                let diff: Vec<f64> = wealth(g)
                    .iter()
                    .filter_map(|(p, v)| b.get(p).map(|x| v - x))
                    .collect();
                VsBenchmark {
                    p_better: diff.iter().filter(|d| **d > 0.0).count() as f64 / diff.len() as f64,
                    median_gain: quantile(&diff, 0.5),
                }
            });
            PlanSummary {
                plan: plan.to_string(),
                wealth_p5: quantile(&w, 0.05),
                wealth_p50: median,
                wealth_p95: quantile(&w, 0.95),
                cagr_p50: (median / base).powf(1.0 / years) - 1.0,
                max_dd_p50: quantile(&dd, 0.5),
                max_dd_p5: quantile(&dd, 0.05),
                tax_paid_p50: quantile(&field(|r| r.tax_paid), 0.5),
                trades_p50: quantile(&field(|r| r.n_trades as f64), 0.5),
                vs_benchmark,
            }
        })
        .collect()
}

/// The sure wealth an investor with CRRA risk aversion `gamma` values as
/// much as the distribution `wealth` (gamma 1: geometric mean); wealth is
/// floored at 1e-9.
pub fn certainty_equivalent(wealth: &[f64], gamma: f64) -> f64 {
    let w: Vec<f64> = wealth.iter().map(|x| x.max(1e-9)).collect();
    let n = w.len() as f64;
    if (gamma - 1.0).abs() < 1e-12 {
        return (w.iter().map(|x| x.ln()).sum::<f64>() / n).exp();
    }
    let m = w.iter().map(|x| x.powf(1.0 - gamma)).sum::<f64>() / n;
    m.powf(1.0 / (1.0 - gamma))
}

// --- signals ----------------------------------------------------------------

fn column(prices: &[f64], columns: &[String], name: &str) -> Result<Vec<f64>, String> {
    let n = columns.len();
    let i = columns
        .iter()
        .position(|c| c == name)
        .ok_or_else(|| format!("signal {name:?} is not a column"))?;
    Ok(prices.iter().skip(i).step_by(n).copied().collect())
}

/// Mean of the last `w` values at each bar; NaN until `w` values exist.
fn rolling_mean(s: &[f64], w: usize) -> Vec<f64> {
    (0..s.len())
        .map(|t| {
            if w == 0 || t + 1 < w {
                f64::NAN
            } else {
                s[t + 1 - w..=t].iter().sum::<f64>() / w as f64
            }
        })
        .collect()
}

/// Sample standard deviation (ddof 1) of the last `w` values; NaN until `w`
/// values exist or if one of them is NaN.
fn rolling_std(s: &[f64], w: usize) -> Vec<f64> {
    (0..s.len())
        .map(|t| {
            if w == 0 || t + 1 < w {
                return f64::NAN;
            }
            let x = &s[t + 1 - w..=t];
            let m = x.iter().sum::<f64>() / w as f64;
            (x.iter().map(|v| (v - m) * (v - m)).sum::<f64>() / (w as f64 - 1.0)).sqrt()
        })
        .collect()
}

/// A Lombard credit line drawn once per crash of `signal`, invested like
/// new money, repaid from savings and by selling when the signal regains
/// the high it fell from, or after `max_years`.
///
/// An episode runs from a high of the signal until that high is regained.
/// The draw is armed on the first bar of an episode with a drawdown of at
/// least `drawdown` from the high while the high is at least `min_months`
/// old; it happens on that bar, or with `confirm_sma` on the first bar from
/// then on that closes above the signal's SMA. At most one draw per episode.
/// Size: `fraction` x the depot value, at most the lending value.
/// Rate: `rate` (flat), or the cash rate + `spread` (a variable rate).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct CrashCredit {
    pub drawdown: f64,
    pub min_months: u32,
    pub confirm_sma: Option<usize>,
    pub fraction: f64,
    pub max_years: f64,
    pub signal: String,
    pub ltv_leveraged: f64,
    pub rate: Option<f64>,
    pub spread: f64,
}

impl Default for CrashCredit {
    fn default() -> Self {
        CrashCredit {
            drawdown: 0.4,
            min_months: 0,
            confirm_sma: None,
            fraction: 0.2,
            max_years: 5.0,
            signal: "msci_world_1x".into(),
            ltv_leveraged: 0.0,
            rate: None,
            spread: 0.016,
        }
    }
}

impl CrashCredit {
    /// (draw, repay) per bar of `prices` (T x N), from prices up to each
    /// bar. Bars before `start` (history before the investor's start) only
    /// set the high and warm up the SMA: a crash under way at `start` can
    /// still be used.
    pub fn signals(
        &self,
        prices: &[f64],
        dates: &[Date],
        columns: &[String],
        start: usize,
    ) -> Result<(Vec<bool>, Vec<bool>), String> {
        let s = column(prices, columns, &self.signal)?;
        let t_n = s.len();
        let days: Vec<f64> = dates.iter().map(|d| d.days() as f64).collect();
        let above = match self.confirm_sma.filter(|w| *w > 0) {
            None => vec![true; t_n],
            Some(w) => {
                let sma = rolling_mean(&s, w);
                s.iter().zip(&sma).map(|(x, m)| x > m).collect()
            }
        };
        let (mut draw, mut repay) = (vec![false; t_n], vec![false; t_n]);
        let (mut peak, mut peak_bar) = (f64::NEG_INFINITY, 0);
        let (mut armed, mut drawn, mut open) = (false, false, false);
        let mut t_draw = 0;
        for t in 0..t_n {
            peak = peak.max(s[t]);
            if s[t] >= peak {
                peak_bar = t;
                repay[t] = open;
                armed = false;
                drawn = false;
                open = false;
                continue;
            }
            if t < start {
                continue;
            }
            if open && days[t] - days[t_draw] >= self.max_years * 365.25 {
                repay[t] = true;
                open = false;
            }
            if !drawn {
                let deep = 1.0 - s[t] / peak >= self.drawdown
                    && days[t] - days[peak_bar] >= self.min_months as f64 * 30.44;
                armed = armed || deep;
                if armed && above[t] {
                    draw[t] = true;
                    drawn = true;
                    open = true;
                    t_draw = t;
                }
            }
        }
        Ok((draw, repay))
    }

    /// Per source: an own history as equity, a leveraged product
    /// `ltv_leveraged`, else by asset class.
    pub fn lending_values(&self, sources: &[String], meta: &Registry) -> Vec<f64> {
        sources
            .iter()
            .map(|s| match meta.get(s) {
                None => lending_value(AssetClass::Equity),
                Some(m) if m.leverage != 1.0 => self.ltv_leveraged,
                Some(m) => lending_value(m.asset_class),
            })
            .collect()
    }

    /// The engine's Credit for the last `t_n` bars of `prices` (the path;
    /// the bars before it are history); `cash_rate` covers the path.
    #[allow(clippy::too_many_arguments)]
    pub fn engine_credit(
        &self,
        prices: &[f64],
        dates: &[Date],
        columns: &[String],
        sources: &[String],
        meta: &Registry,
        cash_rate: &[f64],
        t_n: usize,
    ) -> Result<Credit, String> {
        let (draw, repay) = self.signals(prices, dates, columns, dates.len() - t_n)?;
        let rate = match self.rate {
            Some(r) => PerAsset::One(r),
            None => PerAsset::Each(
                cash_rate[cash_rate.len() - t_n..]
                    .iter()
                    .map(|r| r + self.spread)
                    .collect(),
            ),
        };
        let k = draw.len() - t_n;
        Ok(Credit {
            draw: draw[k..].to_vec(),
            repay: repay[k..].to_vec(),
            fraction: self.fraction,
            ltv: PerAsset::Each(self.lending_values(sources, meta)),
            rate,
        })
    }
}

/// Equity sleeve at leverage L via the products in `equity` ((column,
/// leverage); L between two neighbours split between them, below the lowest
/// the rest of the sleeve in cash) plus fixed `diversifiers`.
///
/// L = `leverage` (static), or with `target_vol` clip(target_vol / realised
/// vol of `signal` over `lookback` bars, lo, hi); with `sma`, L is at most
/// `gate_leverage` while the signal is below its SMA. Decided on the first
/// bar of each month from prices up to that bar, rounded to `step` (half to
/// even), held to the next decision; `leverage` until the lookback is warm.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct LeverageRule {
    pub equity: Vec<(String, f64)>,
    pub sleeve: f64,
    pub diversifiers: Vec<(String, f64)>,
    pub signal: String,
    pub leverage: f64,
    pub target_vol: Option<f64>,
    pub lookback: usize,
    pub lo: f64,
    pub hi: f64,
    pub sma: Option<usize>,
    pub gate_leverage: f64,
    pub step: f64,
}

impl Default for LeverageRule {
    fn default() -> Self {
        LeverageRule {
            equity: vec![
                ("msci_world_1x".into(), 1.0),
                ("msci_world_2x".into(), 2.0),
                ("msci_world_3x".into(), 3.0),
            ],
            sleeve: 0.8,
            diversifiers: vec![("gold_eur".into(), 0.1), ("bund_10y_tr".into(), 0.1)],
            signal: "msci_world_1x".into(),
            leverage: 2.0,
            target_vol: None,
            lookback: 60,
            lo: 1.0,
            hi: 3.0,
            sma: None,
            gate_leverage: 1.0,
            step: 0.2,
        }
    }
}

impl LeverageRule {
    /// The leverage decided at each bar, before the monthly hold.
    pub fn leverage_at(&self, s: &[f64], dates: &[Date]) -> Vec<f64> {
        let t_n = s.len();
        let mut lev = vec![self.leverage; t_n];
        if let Some(tv) = self.target_vol {
            let lb = self.lookback;
            let r: Vec<f64> = (0..t_n)
                .map(|t| {
                    if t == 0 {
                        f64::NAN
                    } else {
                        s[t].ln() - s[t - 1].ln()
                    }
                })
                .collect();
            let sd = rolling_std(&r, lb);
            for t in 0..t_n {
                let span = if t >= lb && lb > 0 {
                    (dates[t].days() - dates[t - lb].days()) as f64
                } else {
                    f64::NAN
                };
                let vol = sd[t] * (lb as f64 * 365.25 / span).sqrt();
                let x = tv / vol;
                // np.clip propagates NaN
                let raw = if x.is_nan() {
                    x
                } else {
                    x.max(self.lo).min(self.hi)
                };
                if raw.is_finite() {
                    lev[t] = raw;
                }
            }
        }
        if let Some(w) = self.sma {
            let mean = rolling_mean(s, w);
            for t in 0..t_n {
                if s[t] < mean[t] {
                    lev[t] = lev[t].min(self.gate_leverage);
                }
            }
        }
        lev.iter()
            .map(|l| (l / self.step).round_ties_even() * self.step)
            .collect()
    }

    /// T x N weights for T x N `prices`.
    pub fn weights(
        &self,
        prices: &[f64],
        dates: &[Date],
        columns: &[String],
    ) -> Result<Vec<f64>, String> {
        let s = column(prices, columns, &self.signal)?;
        let lev = self.leverage_at(&s, dates);
        let mut out = Vec::with_capacity(prices.len());
        let mut held = (f64::NAN, Vec::new());
        for t in 0..s.len() {
            if (t == 0 || dates[t].month != dates[t - 1].month) && lev[t] != held.0 {
                held = (lev[t], self.weights_at(lev[t], columns)?);
            }
            out.extend_from_slice(&held.1);
        }
        Ok(out)
    }

    pub fn weights_at(&self, lev: f64, columns: &[String]) -> Result<Vec<f64>, String> {
        let idx = |c: &str| {
            columns
                .iter()
                .position(|x| x == c)
                .ok_or_else(|| format!("{c:?} is not a column"))
        };
        let mut w = vec![0.0; columns.len()];
        let mut prods = self.equity.clone();
        prods.sort_by(|a, b| a.1.partial_cmp(&b.1).expect("finite leverage"));
        let (first, last) = match (prods.first(), prods.last()) {
            (Some(f), Some(l)) => (f, l),
            _ => return Err("LeverageRule needs equity products".into()),
        };
        if lev <= first.1 {
            w[idx(&first.0)?] = self.sleeve * lev / first.1;
        } else if lev >= last.1 {
            w[idx(&last.0)?] = self.sleeve;
        } else {
            let k = prods.iter().filter(|p| p.1 < lev).count() - 1;
            let f = (lev - prods[k].1) / (prods[k + 1].1 - prods[k].1);
            w[idx(&prods[k].0)?] += self.sleeve * (1.0 - f);
            w[idx(&prods[k + 1].0)?] += self.sleeve * f;
        }
        for (c, x) in &self.diversifiers {
            w[idx(c)?] += x;
        }
        Ok(w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Date {
        s.parse().unwrap()
    }

    #[test]
    fn weekdays() {
        assert!(is_weekday(d("2025-01-03")) && !is_weekday(d("2025-01-04")));
    }

    #[test]
    fn future_dates_are_business_days_to_the_same_day_years_later() {
        let f = future_dates(d("2024-02-29"), 1);
        assert_eq!(
            (f[0], *f.last().unwrap()),
            (d("2024-02-29"), d("2025-02-28"))
        );
        assert!(f.iter().all(|x| is_weekday(*x)));
        assert_eq!(future_dates(d("2025-01-04"), 1)[0], d("2025-01-06"));
    }

    #[test]
    fn msci_region_follows_the_key_pattern() {
        assert_eq!(msci_region("msci_world_2x_usd"), Some("msci_world"));
        assert_eq!(
            msci_region("msci_north_america_3x"),
            Some("msci_north_america")
        );
        assert_eq!(msci_region("msci_world_2x_USD"), None);
        assert_eq!(msci_region("etf_cl2"), None);
    }

    #[test]
    fn bootstrap_windows_concatenate_resamples() {
        let mut calls = 0;
        let mut resample = |n: usize| {
            calls += 1;
            (0..n).rev().collect()
        };
        let w = bootstrap_windows(3, 7, 2, &mut resample);
        assert_eq!(w[0], vec![2, 1, 0, 2, 1, 0, 2]);
        assert_eq!(w.len(), 2);
        assert_eq!(calls, 6);
    }

    #[test]
    fn capital_by_date_is_a_step_function() {
        let c = Capital::ByDate(vec![(d("2026-01-01"), 1.0), (d("2027-01-01"), 2.0)]);
        assert_eq!(c.at(d("2025-06-01")), 1.0);
        assert_eq!(c.at(d("2026-12-31")), 1.0);
        assert_eq!(c.at(d("2027-01-01")), 2.0);
    }

    #[test]
    fn quantile_interpolates_linearly() {
        assert_eq!(quantile(&[4.0, 1.0, 3.0, 2.0], 0.5), 2.5);
        assert!((quantile(&[1.0, 2.0, 3.0, 4.0, 5.0], 0.05) - 1.2).abs() < 1e-12);
    }
}
