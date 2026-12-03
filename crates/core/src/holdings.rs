//! The real portfolio from broker bookings: every transaction is replayed
//! through a `TaxLedger` (FIFO lots, Vorabpauschale from year-start/year-end
//! prices, the share and private-sale pots), so the ledger's state at
//! `as_of` is what the broker's Verlustverrechnungstopf should be, and
//! `tax_check` compares the ledger's withholding per year with the broker's.
//!
//! Prices are an input (per security: dated closes); downloading them
//! is I/O and stays outside the core.
//! Without a usable quote a security is valued at its last trade price.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::date::Date;
use crate::tax::{AssetType, TaxLedger, TaxPolicy};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Buy,
    Sell,
    Dividend,
    Interest,
    Vorab,
    Tax,
    Cash,
    Split,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "buy" => Kind::Buy,
            "sell" => Kind::Sell,
            "dividend" => Kind::Dividend,
            "interest" => Kind::Interest,
            "vorab" => Kind::Vorab,
            "tax" => Kind::Tax,
            "cash" => Kind::Cash,
            "split" => Kind::Split,
            _ => return None,
        })
    }

    /// Rank within one booking day: buys first, sales last (so a sale on
    /// the day of a purchase finds the shares).
    pub fn order(self) -> u8 {
        match self {
            Kind::Buy => 0,
            Kind::Split => 1,
            Kind::Dividend | Kind::Interest | Kind::Vorab => 2,
            Kind::Tax | Kind::Cash => 3,
            Kind::Sell => 4,
        }
    }
}

/// One booking, normalised. Amounts in EUR.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transaction {
    /// Booking day (UTC).
    pub date: Date,
    pub kind: Kind,
    /// ISIN, or the ticker for crypto; "" for cash.
    pub security: String,
    pub name: String,
    /// STOCK | FUND | CRYPTO | BOND | DERIVATIVE | ""
    pub asset_class: String,
    /// > 0 for buy/sell; for a split the shares added (< 0: reverse split).
    pub shares: f64,
    /// Per share (buy/sell).
    pub price: f64,
    /// Gross dividend or interest (a correction is negative).
    pub gross: f64,
    pub fee: f64,
    /// Withheld by the broker (> 0 paid, < 0 refunded).
    pub tax: f64,
    /// Effect on the cash account.
    pub cash: f64,
}

/// Dated closes per security, ascending by date.
pub type Prices = BTreeMap<String, Vec<(Date, f64)>>;

/// One open tax lot, valued at `as_of`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LotRow {
    pub security: String,
    pub bought: Date,
    pub shares: f64,
    pub cost_ps: f64,
    pub vorab_ps: f64,
    pub price: f64,
    pub value: f64,
    pub taxable_gain: f64,
    /// Private-sale assets: first day a sale is tax-free.
    pub tax_free_from: Option<Date>,
}

/// One security held; `Book::positions` is sorted by value, descending.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub security: String,
    pub shares: f64,
    pub price: f64,
    pub value: f64,
    pub cost: f64,
    pub taxable_gain: f64,
    /// Extra tax (this year, incl. a private-sale year-end charge) if only
    /// this position were sold at `as_of`.
    pub tax_if_sold_now: f64,
    pub weight: f64,
}

/// Tax withheld in one year: by the broker vs by the ledger (private-sale
/// tax, paid with the tax return, is not in it).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaxCheck {
    pub year: i32,
    pub broker: f64,
    pub ledger: f64,
    pub difference: f64,
}

#[derive(Clone, Debug)]
pub struct Book {
    pub as_of: Date,
    pub cash: f64,
    pub ledger: TaxLedger,
    pub lots: Vec<LotRow>,
    pub positions: Vec<Position>,
    pub tax_check: Vec<TaxCheck>,
    pub prices_now: BTreeMap<String, f64>,
}

const PERSONAL_TAX_RATE: f64 = 0.42 * 1.055;

/// A portfolio of only cash (a fresh start), for plans that buy from zero.
pub fn cash_book(cash: f64, as_of: Date, basiszins: BTreeMap<i32, f64>, allowance: f64) -> Book {
    let mut ledger = TaxLedger::new(
        Vec::new(),
        Vec::new(),
        basiszins,
        allowance,
        TaxPolicy::default(),
        PERSONAL_TAX_RATE,
    );
    ledger.mark(as_of, &[]);
    Book {
        as_of,
        cash,
        ledger,
        lots: Vec::new(),
        positions: Vec::new(),
        tax_check: Vec::new(),
        prices_now: BTreeMap::new(),
    }
}

/// Books every transaction up to `as_of` into a TaxLedger whose assets are
/// `securities` (name, tax type; in this order).
///
/// `allowance`: the Freistellungsauftrag at this broker. Prices for the
/// Vorabpauschale and today's value come from `prices` where available,
/// otherwise from the last trade. `personal_tax_rate` (private sales):
/// Default 0.42 x 1.055.
pub fn replay(
    tx: &[Transaction],
    securities: &[(String, AssetType)],
    basiszins: BTreeMap<i32, f64>,
    prices: &Prices,
    as_of: Date,
    allowance: f64,
    personal_tax_rate: f64,
) -> Result<Book, String> {
    let tx: Vec<&Transaction> = tx.iter().filter(|t| t.date <= as_of).collect();
    let mut ledger = TaxLedger::new(
        Vec::new(),
        Vec::new(),
        basiszins,
        allowance,
        TaxPolicy::default(),
        personal_tax_rate,
    );
    for (name, asset) in securities {
        ledger.add_asset(name, asset.clone())?;
    }
    let mut unknown: Vec<&str> = tx
        .iter()
        .filter(|t| {
            matches!(
                t.kind,
                Kind::Buy | Kind::Sell | Kind::Split | Kind::Dividend
            ) && ledger.index_of(&t.security).is_none()
        })
        .map(|t| t.security.as_str())
        .collect();
    unknown.sort();
    unknown.dedup();
    if !unknown.is_empty() {
        return Err(format!(
            "securities table lacks {unknown:?}: run guess_securities again"
        ));
    }
    let first = tx
        .iter()
        .map(|t| t.date)
        .min()
        .ok_or_else(|| format!("no transactions up to {as_of}"))?;

    // Finite quotes of the ledger's securities, by asset index.
    let quotes: BTreeMap<usize, Vec<(Date, f64)>> = prices
        .iter()
        .filter_map(|(s, series)| {
            let mut q: Vec<(Date, f64)> = series
                .iter()
                .copied()
                .filter(|(_, p)| p.is_finite())
                .collect();
            q.sort_by_key(|&(d, _)| d);
            Some((ledger.index_of(s)?, q))
        })
        .collect();
    let mut last_trade: BTreeMap<usize, (Date, f64)> = BTreeMap::new();
    let mut days: Vec<Date> = tx.iter().map(|t| t.date).collect();
    days.extend(year_marks(first, as_of));
    days.sort();
    days.dedup();
    let mut by_day: BTreeMap<Date, Vec<&Transaction>> = BTreeMap::new();
    for t in &tx {
        by_day.entry(t.date).or_default().push(t);
    }
    let mut model_tax: BTreeMap<i32, f64> = BTreeMap::new();
    let mut book_settlements = |ledger: &TaxLedger, before: usize| {
        for st in &ledger.settlements[before..] {
            if st.kind != "private_sale" {
                *model_tax.entry(st.year).or_insert(0.0) += st.tax;
            }
        }
    };

    for day in days {
        let before = ledger.settlements.len();
        let marks: Vec<(usize, f64)> = prices_on(day, &quotes, &last_trade).into_iter().collect();
        ledger.mark(day, &marks);
        for t in by_day.get(&day).map(Vec::as_slice).unwrap_or_default() {
            let k = ledger.index_of(&t.security);
            match t.kind {
                Kind::Buy => {
                    let k = k.expect("checked above");
                    ledger.buy(k, day, t.shares, t.price, t.fee);
                    last_trade.insert(k, (day, t.price));
                }
                Kind::Sell => {
                    let k = k.expect("checked above");
                    let held = ledger.holdings(k);
                    if t.shares > held + 1e-6 {
                        return Err(format!(
                            "{day}: sells {} {} but holds {held}",
                            t.shares, t.security
                        ));
                    }
                    ledger.sell(k, day, t.shares, t.price, t.fee);
                    last_trade.insert(k, (day, t.price));
                }
                Kind::Split => {
                    let k = k.expect("checked above");
                    let held = ledger.holdings(k);
                    if held > 0.0 {
                        let factor = (held + t.shares) / held;
                        if factor <= 0.0 {
                            return Err(format!(
                                "{day}: split of {} leaves {} shares",
                                t.security,
                                held + t.shares
                            ));
                        }
                        ledger.split(k, factor);
                        if let Some(trade) = last_trade.get_mut(&k) {
                            trade.1 /= factor;
                        }
                    }
                }
                Kind::Dividend => {
                    ledger.add_dividend(k.expect("checked above"), day, t.gross);
                }
                Kind::Interest => {
                    ledger.add_interest(day, t.gross);
                }
                Kind::Vorab | Kind::Tax | Kind::Cash => {}
            }
        }
        book_settlements(&ledger, before);
    }

    // The year in progress: interest not yet settled is settled now (as at a sale).
    let before = ledger.settlements.len();
    ledger.settle_interest(as_of);
    book_settlements(&ledger, before);

    let now = prices_on(as_of, &quotes, &last_trade);
    let lots = lots_table(&ledger, &now);
    let positions = positions(&ledger, &lots, &now, as_of);
    let mut broker: BTreeMap<i32, f64> = BTreeMap::new();
    for t in &tx {
        *broker.entry(t.date.year).or_insert(0.0) += t.tax;
    }
    let mut years: Vec<i32> = broker.keys().chain(model_tax.keys()).copied().collect();
    years.sort();
    years.dedup();
    let tax_check = years
        .into_iter()
        .map(|year| {
            let broker = broker.get(&year).copied().unwrap_or(0.0);
            let ledger = model_tax.get(&year).copied().unwrap_or(0.0);
            TaxCheck {
                year,
                broker,
                ledger,
                difference: ledger - broker,
            }
        })
        .collect();
    let prices_now = now
        .iter()
        .map(|(&k, &p)| (ledger.names[k].clone(), p))
        .collect();
    Ok(Book {
        as_of,
        cash: tx.iter().map(|t| t.cash).sum(),
        ledger,
        lots,
        positions,
        tax_check,
        prices_now,
    })
}

/// First and last business day (Mon-Fri) of every year, within [first, last].
fn year_marks(first: Date, last: Date) -> Vec<Date> {
    let mut out = Vec::new();
    for y in first.year..=last.year {
        let mut start = Date {
            year: y,
            month: 1,
            day: 1,
        };
        while start.weekday() >= 5 {
            start = start.add_days(1);
        }
        let mut end = Date {
            year: y,
            month: 12,
            day: 31,
        };
        while end.weekday() >= 5 {
            end = end.add_days(-1);
        }
        out.extend(
            [start, end]
                .into_iter()
                .filter(|d| first <= *d && *d <= last),
        );
    }
    out
}

/// Price per asset on `day`: the last trade, replaced by the last quote up
/// to `day` unless that quote is stale (older than 14 days: delisted) and a
/// later trade exists.
fn prices_on(
    day: Date,
    quotes: &BTreeMap<usize, Vec<(Date, f64)>>,
    last_trade: &BTreeMap<usize, (Date, f64)>,
) -> BTreeMap<usize, f64> {
    let mut out: BTreeMap<usize, f64> = last_trade.iter().map(|(&k, &(_, p))| (k, p)).collect();
    for (&k, series) in quotes {
        let n = series.partition_point(|&(d, _)| d <= day);
        let Some(&(quoted, price)) = n.checked_sub(1).map(|i| &series[i]) else {
            continue;
        };
        let fresh = day.days() - quoted.days() <= 14;
        if fresh
            || last_trade
                .get(&k)
                .is_none_or(|&(traded, _)| quoted >= traded)
        {
            out.insert(k, price);
        }
    }
    out
}

fn lots_table(ledger: &TaxLedger, now: &BTreeMap<usize, f64>) -> Vec<LotRow> {
    let mut rows = Vec::new();
    for (k, lots) in ledger.lots.iter().enumerate() {
        let private = ledger.assets[k].private_sale;
        let price = now.get(&k).copied().unwrap_or(f64::NAN);
        for lot in lots.iter().filter(|l| l.shares > 1e-12) {
            rows.push(LotRow {
                security: ledger.names[k].clone(),
                bought: lot.bought,
                shares: lot.shares,
                cost_ps: lot.cost_ps,
                vorab_ps: lot.vorab_ps,
                price,
                value: lot.shares * price,
                taxable_gain: lot.shares * (price - lot.cost_ps - lot.vorab_ps),
                tax_free_from: private.then(|| lot.bought.plus_one_year().add_days(1)),
            });
        }
    }
    rows
}

fn positions(
    ledger: &TaxLedger,
    lots: &[LotRow],
    now: &BTreeMap<usize, f64>,
    as_of: Date,
) -> Vec<Position> {
    let mut by_security: BTreeMap<&str, Position> = BTreeMap::new();
    for lot in lots {
        let p = by_security
            .entry(&lot.security)
            .or_insert_with(|| Position {
                security: lot.security.clone(),
                shares: 0.0,
                price: lot.price,
                value: 0.0,
                cost: 0.0,
                taxable_gain: 0.0,
                tax_if_sold_now: 0.0,
                weight: 0.0,
            });
        p.shares += lot.shares;
        p.value += lot.value;
        p.cost += lot.shares * lot.cost_ps;
        p.taxable_gain += lot.taxable_gain;
    }
    let mut out: Vec<Position> = by_security.into_values().collect();
    let total: f64 = out.iter().map(|p| p.value).sum();
    for p in &mut out {
        let k = ledger.index_of(&p.security).expect("lot of a ledger asset");
        let price = now.get(&k).copied().unwrap_or(f64::NAN);
        p.tax_if_sold_now = tax_if_sold(ledger, k, p.shares, price, as_of);
        p.weight = p.value / total;
    }
    out.sort_by(|a, b| match (a.value.is_nan(), b.value.is_nan()) {
        (false, false) => b.value.total_cmp(&a.value),
        (x, y) => x.cmp(&y),
    });
    out
}

/// Extra tax (this year, incl. a private-sale year-end charge) if only this
/// position were sold on `as_of`.
fn tax_if_sold(ledger: &TaxLedger, asset: usize, shares: f64, price: f64, as_of: Date) -> f64 {
    if !price.is_finite() {
        return f64::NAN;
    }
    let mut base = ledger.clone();
    let mut test = ledger.clone();
    test.sell(asset, as_of, shares, price, 0.0) + test.finish(as_of) - base.finish(as_of)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Date {
        s.parse().unwrap()
    }

    #[test]
    fn year_marks_skip_weekends_and_clip() {
        // 2022-01-01 is a Saturday, 2022-12-31 a Saturday.
        let m = year_marks(d("2021-06-01"), d("2023-01-02"));
        let s: Vec<String> = m.iter().map(|d| d.to_string()).collect();
        assert_eq!(s, ["2021-12-31", "2022-01-03", "2022-12-30", "2023-01-02"]);
    }

    #[test]
    fn stale_quote_yields_only_to_a_later_trade() {
        let quotes = BTreeMap::from([
            (0, vec![(d("2023-06-01"), 80.0)]),
            (1, vec![(d("2023-06-01"), 80.0)]),
        ]);
        let trades = BTreeMap::from([(0, (d("2023-01-02"), 50.0)), (1, (d("2024-05-02"), 40.0))]);
        let now = prices_on(d("2024-06-28"), &quotes, &trades);
        assert_eq!(now, BTreeMap::from([(0, 80.0), (1, 40.0)]));
        let now = prices_on(d("2023-06-15"), &quotes, &trades);
        assert_eq!(now[&0], 80.0);
    }
}
