//! The securities table (one row per ISIN / crypto ticker): how a security
//! is taxed, which registry series models it in a simulation, and its price
//! symbol. `guess_securities` makes a first table from the bookings; the
//! user reviews it, saves it as CSV, edits and reloads it.
//!
//! - `tax_type`: key of `TAX_TYPES`
//! - `proxy`: registry key whose return history models the security ("own":
//!   its own price history; "": not simulated)
//! - `yahoo`: Yahoo symbol for prices ("" = unknown)

use std::collections::BTreeMap;

use quantifynance_core::holdings::{Kind, Transaction};
use quantifynance_core::tax::AssetType;
use serde::{Deserialize, Serialize};

use crate::table::{self, Table};

pub const SECURITY_COLUMNS: [&str; 6] = [
    "security",
    "name",
    "asset_class",
    "tax_type",
    "proxy",
    "yahoo",
];

/// One row of the securities table; `note` says what was guessed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Security {
    pub security: String,
    pub name: String,
    pub asset_class: String,
    pub tax_type: String,
    pub proxy: String,
    pub yahoo: String,
    pub note: String,
}

const fn asset(
    teilfreistellung_rate: f64,
    vorab: bool,
    private_sale: bool,
    stock: bool,
) -> AssetType {
    AssetType {
        teilfreistellung_rate,
        vorab,
        private_sale,
        stock,
    }
}

/// `tax_type` -> how German tax treats it.
pub const TAX_TYPES: [(&str, AssetType); 7] = [
    ("equity_fund", asset(0.30, true, false, false)),
    ("mixed_fund", asset(0.15, true, false, false)),
    ("bond_fund", asset(0.0, true, false, false)),
    ("stock", asset(0.0, false, false, true)),
    ("crypto", asset(0.0, false, true, false)),
    ("gold_etc", asset(0.0, false, true, false)),
    // Bonds held directly and other non-fund securities (ETNs, certificates).
    ("other", asset(0.0, false, false, false)),
];

pub fn tax_type(name: &str) -> Option<AssetType> {
    TAX_TYPES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, a)| a.clone())
}

/// (security, tax treatment) in table order: the input of `holdings::replay`.
pub fn asset_types(sec: &[Security]) -> Result<Vec<(String, AssetType)>, String> {
    sec.iter()
        .map(|s| {
            tax_type(&s.tax_type)
                .map(|a| (s.security.clone(), a))
                .ok_or_else(|| format!("{}: unknown tax_type {:?}", s.security, s.tax_type))
        })
        .collect()
}

// ISINs whose type cannot be read from the name.
const KNOWN: [(&str, [&str; 3]); 5] = [
    ("DE000A0S9GB0", ["gold_etc", "gold_eur", "4GLD.DE"]), // Xetra-Gold
    ("DE000EWG2LD7", ["gold_etc", "gold_eur", "EWG2.DE"]), // EUWAX Gold II
    (
        "FR0010755611",
        ["equity_fund", "msci_north_america_2x", "CL2.PA"],
    ), // Amundi MSCI USA 2x
    ("IE00B4L5Y983", ["equity_fund", "msci_world_1x", "EUNL.DE"]),
    ("IE00BK5BQT80", ["equity_fund", "msci_world_1x", "VWCE.DE"]),
];
const CRYPTO_PROXY: [(&str, &str); 2] = [("BTC", "btc_eur"), ("ETH", "eth_eur")];
// (pattern on the lower-case name, 1x proxy); first match wins. Patterns:
// alternatives split by `|`, `\b` a word boundary, `.` any character.
const REGION_PATTERNS: [(&str, &str); 5] = [
    (r"emerging|\bem\b|china|india", "msci_emerging_1x"),
    (
        r"europe|stoxx|\bdax\b|euro\b|germany|eurozone",
        "msci_europe_1x",
    ),
    (r"pacific|japan|asia|nikkei|topix", "msci_pacific_1x"),
    (
        r"s&p|usa|\bus\b|nasdaq|north america|dow",
        "msci_north_america_1x",
    ),
    (
        r"world|acwi|all.world|all country|global|ftse all",
        "msci_world_1x",
    ),
];
const BOND: &str = r"bond|anleihe|govt|government|treasury|aggregate|corp|staatsanl|rent";
const MONEY: &str = r"money market|geldmarkt|overnight|€str|estr|eonia|cash";
const LEVERAGED: &str = r"\b2x\b|leveraged|lev\b|daily 2";

/// A first securities table from the bookings (securities that were
/// bought, sold or split, sorted); review it before use.
pub fn guess_securities(tx: &[Transaction]) -> Vec<Security> {
    let mut last: BTreeMap<&str, &Transaction> = BTreeMap::new();
    for t in tx
        .iter()
        .filter(|t| matches!(t.kind, Kind::Buy | Kind::Sell | Kind::Split))
    {
        last.insert(&t.security, t);
    }
    last.into_iter()
        .map(|(sec, t)| {
            let class = t.asset_class.to_uppercase();
            let [tax_type, proxy, yahoo, note] = guess(sec, &t.name, &class);
            Security {
                security: sec.to_string(),
                name: t.name.clone(),
                asset_class: class,
                tax_type,
                proxy,
                yahoo,
                note,
            }
        })
        .collect()
}

/// (tax_type, proxy, yahoo, note)
fn guess(sec: &str, name: &str, class: &str) -> [String; 4] {
    let out = |t: &str, p: &str, y: &str, n: &str| [t, p, y, n].map(String::from);
    if let Some((_, [t, p, y])) = KNOWN.iter().find(|(isin, _)| *isin == sec) {
        return out(t, p, y, "known ISIN");
    }
    let low = name.to_lowercase();
    match class {
        "CRYPTO" => {
            let known = CRYPTO_PROXY.iter().find(|(c, _)| *c == sec);
            let note = if known.is_some() {
                ""
            } else {
                "altcoin modelled by BTC: understates its risk"
            };
            let proxy = known.map_or("btc_eur", |(_, p)| *p);
            out("crypto", proxy, &format!("{sec}-EUR"), note)
        }
        "STOCK" => {
            let proxy = region_of_isin(sec);
            let note = format!(
                "single share modelled by {proxy}: understates its own risk (or proxy=own)"
            );
            out("stock", proxy, "", &note)
        }
        "BOND" => out("other", "bund_2y_tr", "", "single bond modelled by 2y Bund"),
        "FUND" | "ETF" => {
            if low.contains("gold") {
                return out(
                    "gold_etc",
                    "gold_eur",
                    "",
                    "gold: physical ETC assumed; a gold *fund* is 'other'",
                );
            }
            if matches(MONEY, &low) {
                return out(
                    "bond_fund",
                    "bund_2y_tr",
                    "",
                    "money market modelled by 2y Bund",
                );
            }
            if matches(BOND, &low) {
                return out(
                    "bond_fund",
                    "bund_10y_tr",
                    "",
                    "bond fund modelled by 10y Bund",
                );
            }
            for (pattern, proxy) in REGION_PATTERNS {
                if matches(pattern, &low) {
                    let proxy = if matches(LEVERAGED, &low) {
                        proxy.replace("_1x", "_2x")
                    } else {
                        proxy.to_string()
                    };
                    return out("equity_fund", &proxy, "", "region from the name");
                }
            }
            out(
                "equity_fund",
                "msci_world_1x",
                "",
                "unknown fund: MSCI World assumed",
            )
        }
        _ => {
            let what = if class.is_empty() { "unknown" } else { class };
            out("other", "", "", &format!("{what}: not simulated"))
        }
    }
}

const ISIN_REGION: [(&str, &[&str]); 4] = [
    ("msci_north_america_1x", &["US", "CA", "BM"]),
    (
        "msci_europe_1x",
        &[
            "DE", "FR", "NL", "IT", "ES", "PT", "BE", "AT", "FI", "IE", "LU", "GB", "CH", "NO",
            "SE", "DK", "JE", "GG",
        ],
    ),
    ("msci_pacific_1x", &["JP", "AU", "HK", "SG", "NZ"]),
    (
        "msci_emerging_1x",
        &[
            "CN", "KY", "IN", "BR", "TW", "KR", "ZA", "MX", "ID", "TH", "MY", "CL", "PL", "TR",
        ],
    ),
];

fn region_of_isin(isin: &str) -> &'static str {
    let country: String = isin.chars().take(2).collect();
    ISIN_REGION
        .iter()
        .find(|(_, countries)| countries.contains(&country.as_str()))
        .map_or("msci_world_1x", |(proxy, _)| proxy)
}

/// Whether `pattern` occurs in `text` (the regex subset described at
/// `REGION_PATTERNS`).
fn matches(pattern: &str, text: &str) -> bool {
    let text: Vec<char> = text.chars().collect();
    let word = |i: usize| {
        text.get(i)
            .is_some_and(|c| c.is_alphanumeric() || *c == '_')
    };
    let boundary = |i: usize| (i > 0 && word(i - 1)) != word(i);
    pattern.split('|').any(|alt| {
        (0..=text.len()).any(|start| {
            let mut i = start;
            let mut p = alt.chars();
            while let Some(c) = p.next() {
                let ok = match c {
                    '\\' => {
                        let next = p.next();
                        debug_assert_eq!(next, Some('b'), "only \\b is supported");
                        boundary(i)
                    }
                    '.' => {
                        i += 1;
                        i <= text.len()
                    }
                    _ => {
                        i += 1;
                        text.get(i - 1) == Some(&c)
                    }
                };
                if !ok {
                    return false;
                }
            }
            true
        })
    })
}

/// The securities table from CSV text (columns `SECURITY_COLUMNS`, `note`
/// optional; comma or semicolon).
pub fn load_securities(text: &str) -> Result<Vec<Security>, String> {
    let t = Table::parse(text)?;
    let missing = t.missing(&SECURITY_COLUMNS);
    if !missing.is_empty() {
        return Err(format!("missing columns {missing:?}"));
    }
    let get = |r: &Vec<String>, c: &str| t.column(c).map(|i| r[i].clone()).unwrap_or_default();
    let sec: Vec<Security> = t
        .rows
        .iter()
        .map(|r| Security {
            security: get(r, "security"),
            name: get(r, "name"),
            asset_class: get(r, "asset_class"),
            tax_type: get(r, "tax_type"),
            proxy: get(r, "proxy"),
            yahoo: get(r, "yahoo"),
            note: get(r, "note"),
        })
        .collect();
    let mut bad: Vec<&str> = sec
        .iter()
        .map(|s| s.tax_type.as_str())
        .filter(|t| tax_type(t).is_none())
        .collect();
    bad.sort();
    bad.dedup();
    if !bad.is_empty() {
        let mut known: Vec<&str> = TAX_TYPES.iter().map(|(n, _)| *n).collect();
        known.sort();
        return Err(format!("unknown tax_type {bad:?} (use {known:?})"));
    }
    Ok(sec)
}

/// CSV text of the table (`SECURITY_COLUMNS` and `note`).
pub fn save_securities(sec: &[Security]) -> String {
    let mut header = SECURITY_COLUMNS.to_vec();
    header.push("note");
    let rows: Vec<Vec<&str>> = sec
        .iter()
        .map(|s| {
            vec![
                s.security.as_str(),
                &s.name,
                &s.asset_class,
                &s.tax_type,
                &s.proxy,
                &s.yahoo,
                &s.note,
            ]
        })
        .collect();
    table::write(&header, &rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pattern_subset() {
        assert!(matches(r"\bem\b", "msci em imi"));
        assert!(!matches(r"\bem\b", "emerging"));
        assert!(matches(r"euro\b", "stoxx euro 50"));
        assert!(!matches(r"euro\b", "europe"));
        assert!(matches(r"all.world", "ftse all-world"));
        assert!(matches(r"lev\b|x", "2x lev"));
        assert!(!matches(r"\b2x\b", "12x"));
        assert!(matches(r"€str", "amundi €str overnight"));
    }
}
