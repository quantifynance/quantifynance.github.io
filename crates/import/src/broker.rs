//! Broker exports -> one normalised transaction table
//! (`quantifynance_core::holdings::Transaction`, sorted by day and, within a
//! day, by `Kind::order`).
//!
//! The Trade Republic format follows the export introduced in 2026 (app:
//! Profil -> Kontoauszüge -> Transaktionsexport; 23 columns, comma or
//! semicolon separated); the event types are those handled by Portfolio
//! Performance's importer (TradeRepublicCSVExtractor). Rows that only move
//! cash (transfers, card payments, saveback, gifts) are kind `cash`.

use std::collections::{BTreeMap, BTreeSet};

use quantifynance_core::date::Date;
use quantifynance_core::holdings::{Kind, Transaction};
use serde::{Deserialize, Serialize};

use crate::table::Table;

const TR_REQUIRED: [&str; 13] = [
    "datetime",
    "account_type",
    "category",
    "type",
    "asset_class",
    "name",
    "symbol",
    "shares",
    "price",
    "amount",
    "fee",
    "tax",
    "currency",
];
const TR_DIVIDEND: [&str; 3] = ["DIVIDEND", "DISTRIBUTION", "DIVIDEND_EQUIVALENT_PAYMENT"];
const TR_VORAB: [&str; 2] = ["EARNINGS", "PRE_DETERMINED_TAX_BASE"];
const TR_TAX: [&str; 3] = ["TAX_OPTIMIZATION", "TAX", "SEC_ACCOUNT"];
// Removal of a position by a corporate action; its cash arrives in a CASH row
// (FINAL_MATURITY, TILG) of the same security, booked separately.
const TR_REMOVAL: [&str; 3] = ["REDEMPTION", "FINAL_MATURITY", "WARRANT_EXERCISE"];
const TR_REDEMPTION_CASH: [&str; 4] = [
    "FINAL_MATURITY",
    "TILG",
    "EARLY_REDEMPTION",
    "LIQUIDATION_PROCEEDS",
];

/// Trade Republic transaction export for one account ("DEFAULT"; a child's
/// depot is "JUNIOR"). Amounts must be in EUR (the export converts).
pub fn read_trade_republic(text: &str, account: &str) -> Result<Vec<Transaction>, String> {
    let t = Table::parse(text)?;
    let missing = t.missing(&TR_REQUIRED);
    if !missing.is_empty() {
        return Err(format!(
            "not a Trade Republic transaction export (missing {missing:?})"
        ));
    }
    let col = |name: &str| t.column(name).expect("checked above");
    let get = |r: &Vec<String>, name: &str| r[col(name)].clone();
    let rows: Vec<&Vec<String>> = t
        .rows
        .iter()
        .filter(|r| r[col("account_type")] == account)
        .collect();
    if rows.is_empty() {
        return Err(format!("no rows for account {account:?}"));
    }
    let other: BTreeSet<String> = rows
        .iter()
        .map(|r| get(r, "currency"))
        .filter(|c| c != "EUR" && !c.is_empty())
        .collect();
    if !other.is_empty() {
        return Err(format!(
            "amounts in {other:?}; only EUR accounts are supported"
        ));
    }

    let mut out = Vec::with_capacity(rows.len());
    let mut types = Vec::with_capacity(rows.len());
    for r in &rows {
        let shares = number(&r[col("shares")])?;
        let amount = number(&r[col("amount")])?;
        let fee = number(&r[col("fee")])?;
        let tax = number(&r[col("tax")])?;
        let (cat, typ) = (get(r, "category"), get(r, "type"));
        let is = |c: &str, list: &[&str]| cat == c && list.contains(&typ.as_str());
        let trade_buy = (cat == "TRADING" && typ == "BUY") || typ == "PRIVATE_MARKET_BUY";
        let trade_sell = (cat == "TRADING" && typ == "SELL") || typ == "PRIVATE_MARKET_SELL";
        let free = cat == "DELIVERY" && typ == "FREE_RECEIPT";
        // Negative shares: TR books a position out (worthless knock-out, or a
        // transfer to another depot). Booked as a sale at 0, i.e. its cost is
        // realised as a loss; for a transfer out that loss is wrong.
        let free_out = free && shares < 0.0;
        let interest = cat == "CASH" && typ == "INTEREST_PAYMENT";
        let mut kind = Kind::Cash;
        if (trade_buy || free) && !free_out {
            kind = Kind::Buy;
        }
        if trade_sell || free_out {
            kind = Kind::Sell;
        }
        if is("CASH", &TR_DIVIDEND) {
            kind = Kind::Dividend;
        }
        if is("CASH", &TR_VORAB) {
            kind = Kind::Vorab;
        }
        if is("CASH", &TR_TAX) {
            kind = Kind::Tax;
        }
        if interest {
            kind = Kind::Interest;
        }
        if is("CORPORATE_ACTION", &TR_REMOVAL) {
            kind = Kind::Sell;
        }
        if is("CORPORATE_ACTION", &["SPLIT"]) {
            kind = Kind::Split;
        }
        out.push(Transaction {
            date: utc_day(&r[col("datetime")])?,
            kind,
            security: get(r, "symbol"),
            name: get(r, "name"),
            asset_class: get(r, "asset_class"),
            // A split's shares keep their sign (< 0: a reverse split).
            shares: if kind == Kind::Split {
                shares
            } else {
                shares.abs()
            },
            price: number(&r[col("price")])?,
            gross: if is("CASH", &TR_DIVIDEND) || interest {
                amount
            } else {
                0.0
            },
            fee: -fee,
            tax: -tax,
            cash: amount + fee + tax,
        });
        types.push((cat, typ));
    }
    let unknown: BTreeSet<&str> = types
        .iter()
        .filter(|(c, t)| {
            c == "CORPORATE_ACTION" && !TR_REMOVAL.contains(&t.as_str()) && t != "SPLIT"
        })
        .map(|(_, t)| t.as_str())
        .collect();
    if !unknown.is_empty() {
        return Err(format!("unsupported corporate actions {unknown:?}"));
    }

    // A redemption's price comes from its cash rows: the payout after fees,
    // before withheld tax (0 if nothing was paid: a knocked-out warrant is a
    // total loss).
    let mut redeemed: BTreeMap<String, f64> = BTreeMap::new();
    for (t, (cat, typ)) in out.iter().zip(&types) {
        if cat == "CASH" && TR_REDEMPTION_CASH.contains(&typ.as_str()) {
            *redeemed.entry(t.security.clone()).or_insert(0.0) += t.cash + t.tax;
        }
    }
    for (t, (cat, typ)) in out.iter_mut().zip(&types) {
        if cat == "CORPORATE_ACTION" && TR_REMOVAL.contains(&typ.as_str()) {
            t.price = redeemed.get(&t.security).copied().unwrap_or(0.0) / t.shares;
        }
    }
    finish(out)
}

/// A plain CSV for any broker or a depot transfer. Columns (`name`,
/// `asset_class`, `fee`, `tax`, `amount` optional):
///
/// - date: booking date, YYYY-MM-DD
/// - kind: buy | sell | dividend | interest | vorab | tax | cash (deposit > 0,
///   withdrawal < 0) | split
/// - security: ISIN, or the ticker for crypto
/// - name: free text; asset_class: STOCK | FUND | CRYPTO | BOND | (empty for cash)
/// - shares: number of shares (buy, sell; split: shares added, < 0 reverse split)
/// - price: EUR per share before fees (buy, sell)
/// - fee: EUR, >= 0; tax: EUR withheld by the broker, > 0 paid
/// - amount: EUR gross for dividend/interest, EUR for cash rows
///
/// A lot moved from another broker is a `buy` with its original date and
/// purchase price, so its holding period and cost basis survive.
pub fn read_generic(text: &str) -> Result<Vec<Transaction>, String> {
    let t = Table::parse(text)?;
    let missing = t.missing(&["date", "kind", "security", "shares", "price"]);
    if !missing.is_empty() {
        return Err(format!("missing columns {missing:?}"));
    }
    let field = |r: &Vec<String>, name: &str| t.column(name).map(|i| r[i].clone());
    let mut rows = Vec::with_capacity(t.rows.len());
    for r in &t.rows {
        let num = |name: &str| number(&field(r, name).unwrap_or_default());
        rows.push((
            r,
            [
                num("shares")?,
                num("price")?,
                num("fee")?,
                num("tax")?,
                num("amount")?,
            ],
        ));
    }
    let kinds: Vec<String> = t
        .rows
        .iter()
        .map(|r| field(r, "kind").unwrap().trim().to_lowercase())
        .collect();
    let bad: BTreeSet<&str> = kinds
        .iter()
        .filter(|k| Kind::parse(k).is_none())
        .map(String::as_str)
        .collect();
    if !bad.is_empty() {
        return Err(format!("unknown kinds {bad:?}"));
    }
    let mut out = Vec::with_capacity(rows.len());
    for ((r, [shares, price, fee, tax, amount]), kind) in rows.into_iter().zip(&kinds) {
        let kind = Kind::parse(kind).expect("checked above");
        let notional = shares.abs() * price;
        let flow = match kind {
            Kind::Buy => -notional,
            Kind::Sell => notional,
            Kind::Dividend | Kind::Interest | Kind::Cash => amount,
            _ => 0.0,
        };
        let security = field(r, "security").unwrap();
        out.push(Transaction {
            date: booking_day(&field(r, "date").unwrap())?,
            kind,
            security: security.trim().to_string(),
            name: field(r, "name").unwrap_or(security),
            asset_class: field(r, "asset_class").unwrap_or_default().to_uppercase(),
            shares: if kind == Kind::Split {
                shares
            } else {
                shares.abs()
            },
            price,
            gross: if matches!(kind, Kind::Dividend | Kind::Interest) {
                amount
            } else {
                0.0
            },
            fee,
            tax,
            cash: flow - fee - tax,
        });
    }
    finish(out)
}

fn finish(mut out: Vec<Transaction>) -> Result<Vec<Transaction>, String> {
    let trades = || {
        out.iter()
            .filter(|t| matches!(t.kind, Kind::Buy | Kind::Sell))
    };
    if trades().any(|t| t.shares <= 0.0) {
        return Err("buy/sell rows without shares".into());
    }
    if trades().any(|t| t.security.is_empty()) {
        return Err("buy/sell rows without a security".into());
    }
    out.sort_by_key(|t| (t.date, t.kind.order()));
    Ok(out)
}

/// Shares held of one security after all bookings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Holding {
    pub security: String,
    pub name: String,
    pub asset_class: String,
    pub shares: f64,
}

/// Shares held per security after all rows, sorted by security (a quick
/// check against the broker's depot view); name and asset class from the
/// security's last row.
pub fn positions(tx: &[Transaction]) -> Vec<Holding> {
    let mut held: BTreeMap<&str, Holding> = BTreeMap::new();
    for t in tx {
        let sign = match t.kind {
            Kind::Buy | Kind::Split => 1.0,
            Kind::Sell => -1.0,
            _ => 0.0,
        };
        let h = held.entry(&t.security).or_insert_with(|| Holding {
            security: t.security.clone(),
            name: String::new(),
            asset_class: String::new(),
            shares: 0.0,
        });
        h.name.clone_from(&t.name);
        h.asset_class.clone_from(&t.asset_class);
        h.shares += sign * t.shares;
    }
    held.into_values()
        .filter(|h| h.shares.abs() > 1e-9)
        .collect()
}

/// "" is 0, and so is NaN.
fn number(s: &str) -> Result<f64, String> {
    let t = s.trim();
    if t.is_empty() {
        return Ok(0.0);
    }
    let v: f64 = t
        .parse()
        .map_err(|_| format!("Unable to parse string {s:?}"))?;
    Ok(if v.is_nan() { 0.0 } else { v })
}

/// `YYYY-MM-DD`, optionally followed by a time (ignored).
fn booking_day(s: &str) -> Result<Date, String> {
    let (day, rest) = s.trim().split_at_checked(10).unwrap_or((s, ""));
    if !(rest.is_empty() || rest.starts_with(['T', ' '])) {
        return Err(format!("date must be YYYY-MM-DD, got {s:?}"));
    }
    day.parse()
}

/// The UTC day of an ISO 8601 timestamp: `YYYY-MM-DD[(T| )HH:MM[:SS[.f]]]`
/// with `Z`, `±HH:MM`, `±HHMM`, `±HH` or no offset (then UTC).
fn utc_day(s: &str) -> Result<Date, String> {
    let bad = || format!("not an ISO 8601 date/time: {s:?}");
    let s = s.trim();
    let (day, rest) = s.split_at_checked(10).unwrap_or((s, ""));
    let day: Date = day.parse().map_err(|_| bad())?;
    if rest.is_empty() {
        return Ok(day);
    }
    let rest = rest.strip_prefix(['T', ' ']).ok_or_else(bad)?;
    let split = rest.find(['Z', 'z', '+', '-']).unwrap_or(rest.len());
    let (time, offset) = rest.split_at(split);
    let digits = |x: &str| -> Result<i64, String> {
        if x.len() == 2 && x.bytes().all(|b| b.is_ascii_digit()) {
            Ok(x.parse().unwrap())
        } else {
            Err(bad())
        }
    };
    let mut hms = time.split(':');
    let hour = digits(hms.next().unwrap_or(""))?;
    let minute = digits(hms.next().ok_or_else(bad)?)?;
    if let Some(sec) = hms.next() {
        let (whole, frac) = sec.split_once('.').unwrap_or((sec, "0"));
        digits(whole)?;
        if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return Err(bad());
        }
    }
    if hms.next().is_some() || hour > 23 || minute > 59 {
        return Err(bad());
    }
    let shift = match offset {
        "" | "Z" | "z" => 0,
        _ => {
            let sign = if offset.starts_with('-') { -1 } else { 1 };
            let o = offset[1..].replace(':', "");
            let (h, m) = o.split_at_checked(2).ok_or_else(bad)?;
            sign * (digits(h)? * 60 + if m.is_empty() { 0 } else { digits(m)? })
        }
    };
    Ok(day.add_days((hour * 60 + minute - shift).div_euclid(1440)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(s: &str) -> String {
        utc_day(s).unwrap().to_string()
    }

    #[test]
    fn utc_day_converts_the_offset() {
        assert_eq!(day("2023-01-02T09:00:00.000Z"), "2023-01-02");
        assert_eq!(day("2023-01-02T00:30:00+01:00"), "2023-01-01");
        assert_eq!(day("2023-01-01T00:30:00+0100"), "2022-12-31");
        assert_eq!(day("2023-12-31T23:30-01"), "2024-01-01");
        assert_eq!(day("2024-02-28 22:00:00-05:00"), "2024-02-29");
        assert_eq!(day("2023-01-02T10:00:00"), "2023-01-02");
        assert_eq!(day("2023-01-02"), "2023-01-02");
        for bad in [
            "2023-01-02T25:00Z",
            "2023-01-02X10:00",
            "2023-01-02T10:00:0",
            "02.01.2023",
        ] {
            assert!(utc_day(bad).is_err(), "{bad}");
        }
    }
}
