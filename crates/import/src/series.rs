//! Price series CSV: `date,<asset_key>...[,cash_rate][,financing_<key>...]`,
//! ISO dates ascending, EUR prices, empty cell = not listed yet (NaN),
//! `cash_rate` an annual decimal. `financing_<key>` columns (a leveraged
//! asset's financing rate, for plans) are not assets and are skipped here.

use quantifynance_core::date::Date;
use quantifynance_core::engine::Market;

use crate::table::Table;

pub fn parse_series(text: &str) -> Result<Market, String> {
    let t = Table::parse(text)?;
    if t.header.first().map(String::as_str) != Some("date") {
        return Err("the first column must be \"date\"".into());
    }
    let rate_col = t.column("cash_rate");
    let assets: Vec<usize> = (1..t.header.len())
        .filter(|&c| Some(c) != rate_col && !t.header[c].starts_with("financing_"))
        .collect();
    if assets.is_empty() {
        return Err("no asset columns".into());
    }
    let mut dates: Vec<Date> = Vec::with_capacity(t.rows.len());
    let mut prices = Vec::with_capacity(t.rows.len() * assets.len());
    let mut rate = Vec::new();
    for (i, row) in t.rows.iter().enumerate() {
        let line = i + 2;
        let d: Date = row[0]
            .trim()
            .parse()
            .map_err(|e| format!("line {line}: date {:?}: {e}", row[0]))?;
        if dates.last().is_some_and(|p| *p >= d) {
            return Err(format!("line {line}: dates must be ascending"));
        }
        dates.push(d);
        for &c in &assets {
            let cell = row[c].trim();
            let p = if cell.is_empty() {
                f64::NAN
            } else {
                match cell.parse::<f64>() {
                    Ok(p) if p > 0.0 && p.is_finite() => p,
                    _ => return Err(format!("line {line}, {}: bad price {cell:?}", t.header[c])),
                }
            };
            prices.push(p);
        }
        if let Some(c) = rate_col {
            let cell = row[c].trim();
            rate.push(if cell.is_empty() {
                0.0
            } else {
                cell.parse::<f64>()
                    .map_err(|_| format!("line {line}: bad cash_rate {cell:?}"))?
            });
        }
    }
    if dates.is_empty() {
        return Err("no data rows".into());
    }
    Ok(Market {
        dates,
        asset_keys: assets.iter().map(|&c| t.header[c].clone()).collect(),
        prices,
        cash_rate: rate_col.map(|_| rate),
        signal_prices: None,
        start: 0,
        end: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_assets_gaps_and_rate() {
        let m = parse_series(
            "date,world,btc,cash_rate,financing_btc\n2020-01-02,100,,0.01,-0.004\n2020-01-03,101.5,7000,,\n",
        )
        .unwrap();
        assert_eq!(m.asset_keys, ["world", "btc"]);
        assert_eq!(m.dates[1], Date::new(2020, 1, 3).unwrap());
        assert_eq!(m.prices[0], 100.0);
        assert!(m.prices[1].is_nan());
        assert_eq!(m.prices[2..], [101.5, 7000.0]);
        assert_eq!(m.cash_rate, Some(vec![0.01, 0.0]));
    }

    #[test]
    fn rejects_bad_input() {
        assert!(parse_series("day,a\n2020-01-01,1\n").is_err());
        assert!(parse_series("date,a\n2020-01-02,1\n2020-01-01,1\n")
            .unwrap_err()
            .contains("ascending"));
        assert!(parse_series("date,a\n2020-01-01,-1\n")
            .unwrap_err()
            .contains("bad price"));
        assert!(parse_series("date,cash_rate\n2020-01-01,0.01\n").is_err());
    }
}
