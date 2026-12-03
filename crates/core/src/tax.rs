//! German tax ledger for one investor and many assets.
//! Assets are addressed by index (the order given to `new`).
//!
//! Every method that can trigger tax returns the tax cash change:
//! > 0 is withdrawn from the account, < 0 is refunded.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::date::Date;

pub const PRIVATE_SALE_FREIGRENZE: f64 = 1000.0;

/// How German tax treats one asset.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssetType {
    /// Part of fund income that is tax-free (equity fund 0.30, mixed 0.15).
    pub teilfreistellung_rate: f64,
    /// An investment fund that owes Vorabpauschale.
    pub vorab: bool,
    /// A private asset under §23 EStG (physical gold ETC, crypto).
    pub private_sale: bool,
    /// A single share (own loss pot, §20(6) EStG).
    pub stock: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaxPolicy {
    pub abgeltungsteuer_rate: f64,
    pub soli_rate_on_tax: f64,
    pub kirchensteuer_rate: f64,
    pub vorabpauschale_factor: f64,
}

impl Default for TaxPolicy {
    fn default() -> Self {
        TaxPolicy {
            abgeltungsteuer_rate: 0.25,
            soli_rate_on_tax: 0.055,
            kirchensteuer_rate: 0.0,
            vorabpauschale_factor: 0.7,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lot {
    pub shares: f64,
    pub cost_ps: f64,
    pub vorab_ps: f64,
    pub bought: Date,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SaleEvent {
    pub date: Date,
    pub year: i32,
    pub asset: usize,
    pub shares: f64,
    pub price: f64,
    pub realized_gain: f64,
    pub tax_free_gain: f64,
    pub tax: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VorabEvent {
    pub date: Date,
    pub year: i32,
    pub asset: usize,
    pub basiszins: f64,
    pub per_unit: f64,
    pub vorabpauschale_gross: f64,
    pub tax: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settlement {
    pub date: Date,
    pub year: i32,
    /// "interest" | "capital_gains" | "dividend" | "vorab" | "private_sale"
    pub kind: String,
    pub tax: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct YearSummary {
    pub year: i32,
    pub trade_count: u32,
    pub net_realized_gain: f64,
    pub stock_gain: f64,
    pub dividends_taxable: f64,
    pub vorabpauschale: f64,
    pub interest: f64,
    pub loss_carryforward_start: f64,
    pub taxable_income: f64,
    pub allowance_used: f64,
    pub loss_carryforward_end: f64,
    pub tax: f64,
    pub private_sale_gain: f64,
    pub private_sale_tax: f64,
}

/// Year-to-date pots.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Ytd {
    fund_gain: f64,
    fund_taxable: f64,
    vorab: f64,
    vorab_taxable: f64,
    interest: f64,
    interest_booked: f64,
    withheld: f64,
    private_gain: f64,
    trades: u32,
    stock_gain: f64,
    dividends_taxable: f64,
}

#[derive(Clone, Debug)]
pub struct TaxLedger {
    pub names: Vec<String>,
    pub assets: Vec<AssetType>,
    pub basiszins: BTreeMap<i32, f64>,
    pub policy: TaxPolicy,
    pub allowance: f64,
    pub personal_tax_rate: f64,
    pub lots: Vec<Vec<Lot>>,
    pub year: Option<i32>,
    pub loss_carry: f64,
    pub stock_loss_carry: f64,
    pub private_loss_carry: f64,
    pub sale_events: Vec<SaleEvent>,
    pub vorab_events: Vec<VorabEvent>,
    pub settlements: Vec<Settlement>,
    pub year_summaries: Vec<YearSummary>,
    year_first_price: Vec<BTreeMap<i32, f64>>,
    last_price: Vec<Option<f64>>,
    ytd: Ytd,
}

impl TaxLedger {
    /// `personal_tax_rate` for private sales; default 0.42 * 1.055.
    pub fn new(
        names: Vec<String>,
        assets: Vec<AssetType>,
        basiszins: BTreeMap<i32, f64>,
        allowance: f64,
        policy: TaxPolicy,
        personal_tax_rate: f64,
    ) -> Self {
        assert_eq!(names.len(), assets.len(), "one AssetType per name");
        let n = assets.len();
        TaxLedger {
            names,
            assets,
            basiszins,
            policy,
            allowance,
            personal_tax_rate,
            lots: vec![Vec::new(); n],
            year: None,
            loss_carry: 0.0,
            stock_loss_carry: 0.0,
            private_loss_carry: 0.0,
            sale_events: Vec::new(),
            vorab_events: Vec::new(),
            settlements: Vec::new(),
            year_summaries: Vec::new(),
            year_first_price: vec![BTreeMap::new(); n],
            last_price: vec![None; n],
            ytd: Ytd::default(),
        }
    }

    /// Once per bar before trading: closes finished years (posting their
    /// Vorabpauschale) and records prices `(asset, price)`.
    pub fn mark(&mut self, when: Date, prices: &[(usize, f64)]) -> f64 {
        let delta = self.advance_to(when);
        for &(k, p) in prices {
            self.year_first_price[k].entry(when.year).or_insert(p);
            self.last_price[k] = Some(p);
        }
        delta
    }

    pub fn buy(&mut self, asset: usize, when: Date, shares: f64, price: f64, fee: f64) -> f64 {
        let delta = self.advance_to(when);
        if shares > 0.0 {
            self.lots[asset].push(Lot {
                shares,
                cost_ps: (price * shares + fee) / shares,
                vorab_ps: 0.0,
                bought: when,
            });
        }
        delta
    }

    pub fn sell(&mut self, asset: usize, when: Date, shares: f64, price: f64, fee: f64) -> f64 {
        let mut delta = self.advance_to(when);
        if shares <= 0.0 {
            return delta;
        }
        // Interest is settled first, so reports attribute tax to its source.
        delta += self.settle(when, "interest", true);
        let a = &self.assets[asset];
        let (mut fund_gain, mut private_gain, mut exempt_gain) = (0.0, 0.0, 0.0);
        let mut remaining = shares;
        let lots = &mut self.lots[asset];
        while remaining > 1e-12 && !lots.is_empty() {
            let lot = &mut lots[0];
            let q = remaining.min(lot.shares);
            let gain = q * (price - lot.cost_ps - lot.vorab_ps) - fee * q / shares;
            if !a.private_sale {
                fund_gain += gain;
            } else if when > lot.bought.plus_one_year() {
                exempt_gain += gain;
            } else {
                private_gain += gain;
            }
            lot.shares -= q;
            remaining -= q;
            if lot.shares <= 1e-12 {
                lots.remove(0);
            }
        }
        if a.stock {
            self.ytd.stock_gain += fund_gain;
        } else {
            self.ytd.fund_gain += fund_gain;
            self.ytd.fund_taxable += (1.0 - a.teilfreistellung_rate) * fund_gain;
        }
        self.ytd.private_gain += private_gain;
        self.ytd.trades += 1;
        let before = self.ytd.withheld;
        delta += self.settle(when, "capital_gains", false);
        self.sale_events.push(SaleEvent {
            date: when,
            year: self.current_year(),
            asset,
            shares,
            price,
            realized_gain: fund_gain + private_gain + exempt_gain,
            tax_free_gain: exempt_gain,
            tax: self.ytd.withheld - before,
        });
        delta
    }

    /// Interest credited on `when`; taxed at the next settlement.
    pub fn add_interest(&mut self, when: Date, amount: f64) -> f64 {
        let delta = self.advance_to(when);
        self.ytd.interest += amount;
        delta
    }

    /// Dividend or fund distribution (gross EUR) paid on `when`.
    pub fn add_dividend(&mut self, asset: usize, when: Date, amount: f64) -> f64 {
        let delta = self.advance_to(when);
        self.ytd.dividends_taxable += (1.0 - self.assets[asset].teilfreistellung_rate) * amount;
        delta + self.settle(when, "dividend", false)
    }

    /// Tax of the final (partial) year; its Vorabpauschale is not charged.
    pub fn finish(&mut self, when: Date) -> f64 {
        if self.year.is_none() {
            return 0.0;
        }
        self.close_year(when)
    }

    /// Register a new asset; returns its index. Error if the name exists.
    pub fn add_asset(&mut self, name: &str, asset: AssetType) -> Result<usize, String> {
        if self.names.iter().any(|n| n == name) {
            return Err(format!("{name} is already in the ledger"));
        }
        self.names.push(name.to_string());
        self.assets.push(asset);
        self.lots.push(Vec::new());
        self.year_first_price.push(BTreeMap::new());
        self.last_price.push(None);
        Ok(self.assets.len() - 1)
    }

    /// Stock split / consolidation: shares x factor, same cost basis.
    pub fn split(&mut self, asset: usize, factor: f64) {
        for lot in &mut self.lots[asset] {
            lot.shares *= factor;
            lot.cost_ps /= factor;
            lot.vorab_ps /= factor;
        }
    }

    /// Taxable income that this year's allowance would still cover.
    pub fn allowance_room(&self) -> f64 {
        (self.allowance - self.income().max(0.0)).max(0.0)
    }

    /// Shares to sell (FIFO) so the taxable gain is `room` at `price`; all
    /// shares if even that realises less. Funds only.
    pub fn shares_for_taxable_gain(&self, asset: usize, price: f64, room: f64) -> f64 {
        let a = &self.assets[asset];
        if a.stock || a.private_sale || room <= 0.0 {
            return 0.0;
        }
        let (mut cum, mut q) = (0.0, 0.0);
        for lot in &self.lots[asset] {
            let per_share = (1.0 - a.teilfreistellung_rate) * (price - lot.cost_ps - lot.vorab_ps);
            if per_share > 0.0 && cum + per_share * lot.shares >= room {
                return q + (room - cum) / per_share;
            }
            cum += per_share * lot.shares;
            q += lot.shares;
        }
        q
    }

    pub fn holdings(&self, asset: usize) -> f64 {
        self.lots[asset].iter().map(|l| l.shares).sum()
    }

    fn current_year(&self) -> i32 {
        self.year.expect("ledger year is set once a date was seen")
    }

    fn income(&self) -> f64 {
        let y = &self.ytd;
        y.fund_taxable
            + y.vorab_taxable
            + y.interest_booked
            + y.dividends_taxable
            + (y.stock_gain + self.stock_loss_carry).max(0.0)
            + self.loss_carry
    }

    /// Abgeltungsteuer incl. Soli and church tax.
    fn tax_on_amount(&self, taxable: f64) -> f64 {
        if taxable <= 0.0 {
            return 0.0;
        }
        // § 32d Abs. 1 S. 3-4 EStG: church tax lowers the 25 % rate,
        // ESt = e / (4 + k) for the 25 % rate (no foreign tax q here).
        let p = &self.policy;
        let rate = p.abgeltungsteuer_rate / (1.0 + p.abgeltungsteuer_rate * p.kirchensteuer_rate);
        let base = taxable * rate;
        base + base * p.soli_rate_on_tax + base * p.kirchensteuer_rate
    }

    /// (tax due, allowance used) for the year to date.
    fn tax_due(&self) -> (f64, f64) {
        let income = self.income();
        if income <= 0.0 {
            return (0.0, 0.0);
        }
        let allowance_used = income.min(self.allowance);
        (self.tax_on_amount(income - allowance_used), allowance_used)
    }

    fn settle(&mut self, when: Date, kind: &str, book_interest: bool) -> f64 {
        if book_interest {
            self.ytd.interest_booked = self.ytd.interest;
        }
        let (due, _) = self.tax_due();
        let delta = due - self.ytd.withheld;
        if delta.abs() < 1e-9 {
            return 0.0;
        }
        self.ytd.withheld = due;
        self.settlements.push(Settlement {
            date: when,
            year: self.current_year(),
            kind: kind.to_string(),
            tax: delta,
        });
        delta
    }

    fn close_year(&mut self, when: Date) -> f64 {
        let delta = self.settle(when, "interest", true);
        let income = self.income();
        let (_, allowance_used) = self.tax_due();
        // Freigrenze on the year's own gain; below it the carried losses are
        // not consumed, above it they reduce what is taxed.
        let private_gain = self.ytd.private_gain;
        let mut private_tax = 0.0;
        if private_gain < PRIVATE_SALE_FREIGRENZE {
            self.private_loss_carry += private_gain.min(0.0);
        } else {
            let taxable = private_gain + self.private_loss_carry;
            self.private_loss_carry = taxable.min(0.0);
            private_tax = taxable.max(0.0) * self.personal_tax_rate;
        }
        let year = self.current_year();
        if private_tax != 0.0 {
            self.settlements.push(Settlement {
                date: when,
                year,
                kind: "private_sale".to_string(),
                tax: private_tax,
            });
        }
        let y = self.ytd;
        self.year_summaries.push(YearSummary {
            year,
            trade_count: y.trades,
            net_realized_gain: y.fund_gain,
            stock_gain: y.stock_gain,
            dividends_taxable: y.dividends_taxable,
            vorabpauschale: y.vorab,
            interest: y.interest_booked,
            loss_carryforward_start: self.loss_carry,
            taxable_income: income,
            allowance_used,
            loss_carryforward_end: income.min(0.0),
            tax: y.withheld,
            private_sale_gain: y.private_gain,
            private_sale_tax: private_tax,
        });
        self.loss_carry = income.min(0.0);
        self.stock_loss_carry = (y.stock_gain + self.stock_loss_carry).min(0.0);
        self.ytd = Ytd::default();
        delta + private_tax
    }

    fn vorabpauschale(&mut self, year: i32, when: Date) -> f64 {
        let basiszins = match self.basiszins.get(&year) {
            Some(&b) if b > 0.0 => b,
            _ => return 0.0,
        };
        let mut events = Vec::new();
        for k in 0..self.assets.len() {
            let a = &self.assets[k];
            let start_price = self.year_first_price[k].get(&year).copied().unwrap_or(0.0);
            let end_price = self.last_price[k].unwrap_or(0.0);
            if !a.vorab || self.lots[k].is_empty() || start_price == 0.0 || end_price == 0.0 {
                continue;
            }
            let per_unit = (start_price * basiszins * self.policy.vorabpauschale_factor)
                .min((end_price - start_price).max(0.0));
            if per_unit <= 0.0 {
                continue;
            }
            let mut total = 0.0;
            for lot in &mut self.lots[k] {
                let factor = if lot.bought.year < year {
                    1.0
                } else {
                    (13 - lot.bought.month as i32) as f64 / 12.0
                };
                lot.vorab_ps += per_unit * factor;
                total += lot.shares * per_unit * factor;
            }
            if total <= 0.0 {
                continue;
            }
            self.ytd.vorab += total;
            self.ytd.vorab_taxable += (1.0 - a.teilfreistellung_rate) * total;
            events.push(VorabEvent {
                date: when,
                year,
                asset: k,
                basiszins,
                per_unit,
                vorabpauschale_gross: total,
                tax: 0.0,
            });
        }
        if events.is_empty() {
            return 0.0;
        }
        let delta = self.settle(when, "vorab", false);
        let gross: f64 = events.iter().map(|e| e.vorabpauschale_gross).sum();
        for e in &mut events {
            e.tax = delta * e.vorabpauschale_gross / gross;
        }
        self.vorab_events.extend(events);
        delta
    }

    fn advance_to(&mut self, when: Date) -> f64 {
        let Some(mut year) = self.year else {
            self.year = Some(when.year);
            return 0.0;
        };
        let mut delta = 0.0;
        while when.year > year {
            delta += self.close_year(when);
            self.year = Some(year + 1);
            delta += self.vorabpauschale(year, when);
            year += 1;
        }
        delta
    }

    /// Settles the year's interest so far, as a sale would: the tax of the year in progress.
    pub fn settle_interest(&mut self, when: Date) -> f64 {
        self.settle(when, "interest", true)
    }

    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 0.25 * 1.055;

    fn d(s: &str) -> Date {
        s.parse().unwrap()
    }

    fn ledger(assets: Vec<AssetType>, allowance: f64) -> TaxLedger {
        let names = (0..assets.len()).map(|i| format!("a{i}")).collect();
        let basiszins = BTreeMap::from([(2023, 0.0255)]);
        TaxLedger::new(
            names,
            assets,
            basiszins,
            allowance,
            TaxPolicy::default(),
            0.42 * 1.055,
        )
    }

    fn fund(tf: f64) -> AssetType {
        AssetType {
            teilfreistellung_rate: tf,
            vorab: true,
            private_sale: false,
            stock: false,
        }
    }

    fn gold() -> AssetType {
        AssetType {
            teilfreistellung_rate: 0.0,
            vorab: false,
            private_sale: true,
            stock: false,
        }
    }

    fn stock() -> AssetType {
        AssetType {
            teilfreistellung_rate: 0.0,
            vorab: false,
            private_sale: false,
            stock: true,
        }
    }

    /// Buys 10 gold at 100 on 2022-03-01, sells them at `price` on `sold`,
    /// returns the ledger after `finish`.
    fn gold_round_trip(sold: &str, price: f64) -> TaxLedger {
        let mut l = ledger(vec![gold()], 1000.0);
        l.buy(0, d("2022-03-01"), 10.0, 100.0, 0.0);
        l.sell(0, d(sold), 10.0, price, 0.0);
        l.finish(d(sold));
        l
    }

    #[test]
    fn private_sale_exempt_only_after_more_than_one_year() {
        // 2023-03-01 is exactly one year (365 days) later: still taxable.
        let l = gold_round_trip("2023-03-01", 300.0);
        assert_eq!(l.sale_events[0].tax_free_gain, 0.0);
        let s = l.year_summaries.last().unwrap();
        assert_eq!(s.private_sale_gain, 2000.0);
        assert!((s.private_sale_tax - 2000.0 * l.personal_tax_rate).abs() < 1e-9);

        // Day 366: tax-free.
        let l = gold_round_trip("2023-03-02", 300.0);
        assert_eq!(l.sale_events[0].tax_free_gain, 2000.0);
        let s = l.year_summaries.last().unwrap();
        assert_eq!((s.private_sale_gain, s.private_sale_tax), (0.0, 0.0));
    }

    #[test]
    fn freigrenze_cliff_at_1000() {
        let below = gold_round_trip("2022-06-01", 199.999);
        assert!((below.year_summaries[0].private_sale_gain - 999.99).abs() < 1e-9);
        assert_eq!(below.year_summaries[0].private_sale_tax, 0.0);
        assert!(below.settlements.is_empty());

        let at = gold_round_trip("2022-06-01", 200.0);
        let tax = at.year_summaries[0].private_sale_tax;
        assert!((tax - 1000.0 * at.personal_tax_rate).abs() < 1e-9);
        assert_eq!(at.settlements.last().unwrap().kind, "private_sale");
    }

    #[test]
    fn freigrenze_below_keeps_loss_carry_unused() {
        let mut l = ledger(vec![gold()], 1000.0);
        l.buy(0, d("2022-03-01"), 10.0, 100.0, 0.0);
        l.sell(0, d("2022-04-01"), 10.0, 50.0, 0.0); // -500
        l.buy(0, d("2023-03-01"), 10.0, 100.0, 0.0);
        l.sell(0, d("2023-04-01"), 10.0, 190.0, 0.0); // +900 < Freigrenze
        l.finish(d("2023-12-29"));
        assert_eq!(l.private_loss_carry, -500.0);
        assert_eq!(l.year_summaries[1].private_sale_tax, 0.0);
    }

    #[test]
    fn vorab_cut_by_full_months_before_purchase() {
        let mut l = ledger(vec![fund(0.3)], 0.0);
        l.mark(d("2023-01-02"), &[(0, 100.0)]);
        l.buy(0, d("2023-04-15"), 10.0, 100.0, 0.0);
        l.mark(d("2023-12-29"), &[(0, 110.0)]);
        let tax = l.mark(d("2024-01-02"), &[(0, 111.0)]);

        let per_unit = 100.0 * 0.0255 * 0.7;
        let gross = 10.0 * per_unit * 9.0 / 12.0;
        let e = &l.vorab_events[0];
        assert_eq!(e.year, 2023);
        assert!((e.per_unit - per_unit).abs() < 1e-12);
        assert!((e.vorabpauschale_gross - gross).abs() < 1e-9);
        assert!((tax - 0.7 * gross * RATE).abs() < 1e-9);
        assert!((e.tax - tax).abs() < 1e-12);
        assert!((l.lots[0][0].vorab_ps - per_unit * 0.75).abs() < 1e-12);
        let s = &l.settlements[0];
        assert_eq!((s.kind.as_str(), s.year), ("vorab", 2024));
    }

    #[test]
    fn stock_losses_offset_only_stock_gains() {
        let mut l = ledger(vec![fund(0.0), stock()], 0.0);
        l.buy(1, d("2022-02-01"), 10.0, 100.0, 0.0);
        l.sell(1, d("2022-03-01"), 10.0, 50.0, 0.0); // stock -500
        l.buy(0, d("2022-02-01"), 10.0, 100.0, 0.0);
        let tax = l.sell(0, d("2022-04-01"), 10.0, 300.0, 0.0); // fund +2000
        assert!((tax - 2000.0 * RATE).abs() < 1e-9);
        l.finish(d("2022-12-30"));
        assert_eq!((l.loss_carry, l.stock_loss_carry), (0.0, -500.0));

        l.buy(1, d("2023-02-01"), 10.0, 100.0, 0.0);
        let tax = l.sell(1, d("2023-03-01"), 10.0, 130.0, 0.0); // stock +300
        assert_eq!(tax, 0.0);
        l.finish(d("2023-12-29"));
        assert!((l.stock_loss_carry + 200.0).abs() < 1e-9);
        assert_eq!(l.loss_carry, 0.0);
    }
}
