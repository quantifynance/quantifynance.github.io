//! Multi-asset simulation engine with the integrated tax ledger.
//!
//! Conventions:
//! - target weights act one bar later (decided at the close of t-1, filled at
//!   the close of t); the rest is cash earning `cash_rate` (credited a bar later);
//! - a rebalance (target change > threshold, drift beyond the band, calendar)
//!   takes precedence over cashflow trades and is sized so that the weights
//!   after fees equal the targets; sells before buys, buys capped by cash;
//! - the starting capital and new money are invested at the target weights:
//!   the capital at the first bar, new money at the bar after it arrives;
//! - a withdrawal sells pro rata to the current holdings on its bar;
//! - `initial_shares` starts from an existing portfolio (its lots must be in
//!   the ledger): nothing is bought at the start;
//! - `order_fee` (EUR) per order, except for investing new money;
//! - `harvest_allowance`: on each year's last bar, sell fund shares whose
//!   taxable gain fills the remaining allowance and buy them back at once;
//! - with a ledger, every buy, sale and year end goes through it and the tax
//!   is paid from cash at once; if cash is short, holdings are sold pro rata;
//! - `credit`: a Lombard credit line drawn and repaid on signals;
//! - `switch`: an income phase that starts once the after-tax value covers a
//!   requirement: new targets (rebalanced at once, the sales taxed), no more
//!   new money, and net withdrawals from then on.

use std::fmt;

use serde::de::{self, Deserializer, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};

use crate::date::Date;
use crate::metrics::{compute_all, Metrics};
use crate::tax::TaxLedger;

/// A margin call restores a cushion below the limit, otherwise every further
/// down day would trigger the next forced sale.
pub const MARGIN_RESTORE: f64 = 0.9;

/// One number for all assets, or one per asset (per bar for a credit rate).
/// Deserialises from a number, `"inf"`/`"-inf"`, or a list of those.
#[derive(Clone, Debug, PartialEq)]
pub enum PerAsset {
    One(f64),
    Each(Vec<f64>),
}

impl PerAsset {
    fn broadcast(&self, n: usize, what: &str) -> Result<Vec<f64>, String> {
        match self {
            PerAsset::One(x) => Ok(vec![*x; n]),
            PerAsset::Each(v) if v.len() == n => Ok(v.clone()),
            PerAsset::Each(v) => Err(format!("{what} has {} values for {n} assets", v.len())),
        }
    }
}

fn parse_special(s: &str) -> Option<f64> {
    match s {
        "inf" | "Infinity" => Some(f64::INFINITY),
        "-inf" | "-Infinity" => Some(f64::NEG_INFINITY),
        "nan" | "NaN" => Some(f64::NAN),
        _ => None,
    }
}

struct Num(f64);

impl<'de> Deserialize<'de> for Num {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match d.deserialize_any(PerAssetVisitor)? {
            PerAsset::One(x) => Ok(Num(x)),
            PerAsset::Each(_) => Err(de::Error::custom("expected a number, got a list")),
        }
    }
}

struct PerAssetVisitor;

impl<'de> Visitor<'de> for PerAssetVisitor {
    type Value = PerAsset;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a number, \"inf\", or a list of those")
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<PerAsset, E> {
        Ok(PerAsset::One(v))
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> Result<PerAsset, E> {
        Ok(PerAsset::One(v as f64))
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> Result<PerAsset, E> {
        Ok(PerAsset::One(v as f64))
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<PerAsset, E> {
        parse_special(v)
            .map(PerAsset::One)
            .ok_or_else(|| E::custom(format!("expected a number or \"inf\", got {v:?}")))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<PerAsset, A::Error> {
        let mut out = Vec::new();
        while let Some(Num(x)) = seq.next_element()? {
            out.push(x);
        }
        Ok(PerAsset::Each(out))
    }
}

impl<'de> Deserialize<'de> for PerAsset {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(PerAssetVisitor)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Every {
    Monthly,
    Quarterly,
    Yearly,
}

impl Every {
    pub(crate) fn period(self, d: Date) -> (i32, u8) {
        match self {
            Every::Monthly => (d.year, d.month),
            Every::Quarterly => (d.year, (d.month - 1) / 3),
            Every::Yearly => (d.year, 0),
        }
    }
}

/// When to trade back to the target; any trigger fires.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct RebalanceRule {
    /// The target changed by more than this since the last trade.
    pub threshold: f64,
    /// The actual weight drifted more than this from the target; None: never.
    pub band: Option<f64>,
    /// On the first bar of each calendar period (never on the first bar).
    pub every: Option<Every>,
}

impl Default for RebalanceRule {
    fn default() -> Self {
        RebalanceRule {
            threshold: 0.0,
            band: None,
            every: None,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NewMoney {
    /// At the target weights.
    #[default]
    Target,
    /// First into the assets below their target.
    Underweight,
}

/// A Lombard credit line, drawn and repaid on signals over the full history
/// (like target weights: a signal at bar t acts at t + 1).
///
/// - `draw`: borrow `fraction` x the depot value (holdings + cash), at most
///   the lending value `ltv . holdings`, if nothing is owed; the loan is
///   invested like new money (order fees apply).
/// - `repay`: sell holdings (as for a tax shortfall) to repay the whole loan.
/// - `rate`: annual borrowing rate, one number or one per bar. Interest
///   accrues like cash interest and is added to the loan; it is not
///   tax-deductible (§20(9) EStG) and never enters the ledger.
/// - While a loan is open, cash repays it at once (savings, sale proceeds)
///   and a cash shortfall (tax, withdrawals) is added to it. Margin call: if
///   the loan exceeds the lending value, the holding whose sale frees the
///   most lending room is sold until the loan is at `MARGIN_RESTORE` x the
///   lending value.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Credit {
    pub draw: Vec<bool>,
    pub repay: Vec<bool>,
    pub fraction: f64,
    pub ltv: PerAsset,
    pub rate: PerAsset,
}

/// Switch to an income phase once the depot can carry it (arrays over the
/// full history, like target weights).
///
/// - `required`: on bars where it is set, the after-tax liquidation value
///   (equity without a ledger) is compared with it; the first bar it is
///   reached is the switch, decided at that close;
/// - `weights`: the targets from the next bar on, rebalanced at once whatever
///   the rebalance rule (the sales go through the ledger);
/// - `withdraw` (EUR >= 0 per bar): paid out net from the bar after the
///   switch; the tax on the sales comes on top. New money stops. What the
///   depot cannot pay is the shortfall.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Switch {
    pub required: Vec<Option<f64>>,
    pub weights: Vec<f64>,
    pub withdraw: Vec<f64>,
}

/// A phase of the run (arrays over the full history): it starts on the first
/// bar its `required` is met, like `Switch`, and only after the stage before
/// it has started (at most one start per bar). From the next bar on:
///
/// - `weights` (T x N, one-bar lag like the target weights) replace the
///   targets; with `months` > 0 the targets move there from the ones held at
///   the start in equal steps, one per calendar month;
/// - `flows` (> 0 saved, < 0 withdrawn net) replace the contributions;
/// - `threshold` and `new_money` replace the run's; with `sells` the start is
///   rebalanced at once, without it the stage never sells (no rebalancing,
///   no bands, no calendar) and only its new money buys.
///
/// `required` of `f64::MIN` from a bar on starts the stage there.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Stage {
    pub required: Vec<Option<f64>>,
    pub weights: Vec<f64>,
    pub flows: Vec<f64>,
    #[serde(default)]
    pub months: u32,
    pub threshold: f64,
    pub sells: bool,
    pub new_money: NewMoney,
}

/// Everything about a run except market data, targets and the ledger
/// (the reference case `input` minus those).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct SimConfig {
    #[serde(deserialize_with = "null_default")]
    pub rebalance: RebalanceRule,
    /// Proportional cost (spread + commission) per trade in basis points.
    pub cost_bps: PerAsset,
    pub initial_capital: f64,
    /// Per bar over the full history: > 0 new money, < 0 withdrawals. With
    /// new money the account starts empty (initial_capital unused).
    pub contributions: Option<Vec<f64>>,
    /// Start from these holdings plus initial_capital in cash.
    pub initial_shares: Option<Vec<f64>>,
    pub order_fee: f64,
    pub new_money: NewMoney,
    pub harvest_allowance: bool,
    /// Drift band above / below the target; None: the rebalance band.
    pub band_up: Option<PerAsset>,
    pub band_down: Option<PerAsset>,
    pub credit: Option<Credit>,
    pub switch: Option<Switch>,
    pub stages: Vec<Stage>,
}

fn null_default<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(
    d: D,
) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

impl Default for SimConfig {
    fn default() -> Self {
        SimConfig {
            rebalance: RebalanceRule::default(),
            cost_bps: PerAsset::One(8.0),
            initial_capital: 100_000.0,
            contributions: None,
            initial_shares: None,
            order_fee: 0.0,
            new_money: NewMoney::Target,
            harvest_allowance: false,
            band_up: None,
            band_down: None,
            credit: None,
            switch: None,
            stages: Vec::new(),
        }
    }
}

/// Prices over the full history; `start..end` selects the simulated bars
#[derive(Clone, Debug, PartialEq)]
pub struct Market {
    pub dates: Vec<Date>,
    pub asset_keys: Vec<String>,
    /// T x N EUR prices, row-major.
    pub prices: Vec<f64>,
    /// Annual cash rate per bar (decimal); None: cash earns nothing.
    pub cash_rate: Option<Vec<f64>>,
    /// T x N prices the strategies' signals use (e.g. the 1x index of a 2x
    /// ETF; NaN before an asset is listed); None: `prices`. The engine
    /// ignores them.
    pub signal_prices: Option<Vec<f64>>,
    pub start: usize,
    pub end: Option<usize>,
}

impl Market {
    pub fn signals(&self) -> &[f64] {
        self.signal_prices.as_deref().unwrap_or(&self.prices)
    }

    /// One past the last bar of the window.
    pub fn window_end(&self) -> usize {
        self.end.unwrap_or(self.dates.len())
    }

    /// The same data with the window set to the bars dated in [start, end].
    pub fn between(&self, start: Date, end: Date) -> Market {
        Market {
            start: self.dates.partition_point(|d| *d < start),
            end: Some(self.dates.partition_point(|d| *d <= end)),
            ..self.clone()
        }
    }

    pub(crate) fn validate(&self) -> Result<(usize, usize), String> {
        let (t, n) = (self.dates.len(), self.asset_keys.len());
        if self.prices.len() != t * n {
            return Err(format!(
                "market: {} prices for {t} dates x {n} assets",
                self.prices.len()
            ));
        }
        if self
            .signal_prices
            .as_ref()
            .is_some_and(|s| s.len() != t * n)
        {
            return Err("market: signal_prices differ in shape from prices".into());
        }
        if let Some(r) = &self.cash_rate {
            if r.len() != t {
                return Err(format!(
                    "market: cash_rate has {} values for {t} dates",
                    r.len()
                ));
            }
        }
        let end = self.end.unwrap_or(t);
        if !(self.start < end && end <= t) {
            return Err(format!(
                "market: window {}..{end} outside the data (0..{t})",
                self.start
            ));
        }
        Ok((self.start, end))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Trade {
    /// Bar index within the window.
    pub bar: usize,
    pub date: Date,
    pub asset: usize,
    /// > 0 bought, < 0 sold.
    pub shares: f64,
    pub price: f64,
    pub fee: f64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CreditEventKind {
    Draw,
    Repay,
    MarginCall,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CreditEvent {
    pub bar: usize,
    pub date: Date,
    pub kind: CreditEventKind,
    /// The loan drawn, or the loan open when it is repaid or called.
    pub loan: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CreditResult {
    /// Still owed at the end (already subtracted from equity).
    pub debt: f64,
    pub interest_paid: f64,
    pub margin_calls: usize,
    pub events: Vec<CreditEvent>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SwitchResult {
    /// The bar the requirement was met (decided at its close); None: never.
    pub date: Option<Date>,
    /// The after-tax value then; NaN without a switch.
    pub value: f64,
    /// Tax paid on the bar after the switch (its rebalancing sales).
    pub tax: f64,
    /// Withdrawals the depot could not pay, and when that first happened.
    pub shortfall: f64,
    pub shortfall_date: Option<Date>,
}

/// Arrays cover the simulated window.
#[derive(Clone, Debug, PartialEq)]
pub struct SimResult {
    pub equity: Vec<f64>,
    /// New money (> 0) and withdrawals (< 0) per bar.
    pub flows: Vec<f64>,
    /// Tax cash change per bar (< 0 paid).
    pub tax_flows: Vec<f64>,
    pub trades: Vec<Trade>,
    pub n_trades: usize,
    pub n_rebalances: usize,
    pub total_tax: f64,
    /// After selling everything at the last close and paying that tax (the
    /// equity without a ledger), so buy-and-hold carries its deferred tax.
    pub liquidation_value: f64,
    /// Of the equity, time-weighted around the flows.
    pub net: Metrics,
    /// Time-weighted around flows and tax: the return before tax.
    pub gross: Metrics,
    pub credit: Option<CreditResult>,
    pub switch: Option<SwitchResult>,
    /// Per `SimConfig::stages` (the shortfall over the whole run).
    pub stages: Vec<SwitchResult>,
    /// Withdrawals the depot could not pay over the run, and when that first
    /// happened.
    pub shortfall: f64,
    pub shortfall_date: Option<Date>,
}

/// Cash, holdings and the ledger while the loop runs.
struct Book<'a> {
    shares: Vec<f64>,
    cash: f64,
    eps: Vec<f64>,
    order_fee: f64,
    trades: Vec<Trade>,
    tax_flows: Vec<f64>,
    tax: Option<&'a mut TaxLedger>,
    /// Ledger index of each asset.
    lidx: Vec<usize>,
    days: &'a [Date],
    /// The open credit loan.
    debt: f64,
}

impl Book<'_> {
    /// Buy (q > 0) or sell (q < 0) q shares of asset i at bar t.
    fn trade(&mut self, t: usize, i: usize, mut q: f64, price: f64, plan: bool) {
        // A sale meant to empty the position can miss it by rounding (cash
        // summed in another order); the dust left would cost a whole order
        // fee when sold later.
        if q < 0.0 && self.shares[i] + q <= 1e-9 * self.shares[i] {
            q = -self.shares[i];
        }
        let notional = q.abs() * price;
        let fee = notional * self.eps[i] + if plan { 0.0 } else { self.order_fee };
        self.shares[i] += q;
        self.cash += if q > 0.0 {
            -notional - fee
        } else {
            notional - fee
        };
        self.trades.push(Trade {
            bar: t,
            date: self.days[t],
            asset: i,
            shares: q,
            price,
            fee,
        });
        if let Some(tax) = self.tax.as_deref_mut() {
            let (a, d) = (self.lidx[i], self.days[t]);
            let due = if q > 0.0 {
                tax.buy(a, d, q.abs(), price, fee)
            } else {
                tax.sell(a, d, q.abs(), price, fee)
            };
            self.pay_tax(t, due);
        }
    }

    fn pay_tax(&mut self, t: usize, due: f64) {
        self.cash -= due;
        self.tax_flows[t] -= due;
    }

    fn values(&self, p: &[f64]) -> Vec<f64> {
        // an asset not listed yet has a NaN price and no shares: worth 0, not NaN
        self.shares
            .iter()
            .zip(p)
            .map(|(s, p)| if *s == 0.0 { 0.0 } else { s * p })
            .collect()
    }

    /// Sell `orders(x)` (asset, shares; the sales that raise x more cash)
    /// such that they also pay their own tax: x is their tax, a fixed point
    /// (the tax grows by at most ~26% of the extra sale), so one order suffices.
    fn paying_own_tax(
        &mut self,
        t: usize,
        p: &[f64],
        orders: impl Fn(&Self, f64) -> Vec<(usize, f64)>,
    ) {
        let mut x = 0.0;
        if let Some(tax) = self.tax.as_deref() {
            for _ in 0..50 {
                let mut ledger = tax.clone();
                let due: f64 = orders(self, x)
                    .into_iter()
                    .map(|(i, q)| {
                        let fee = q * p[i] * self.eps[i] + self.order_fee;
                        ledger.sell(self.lidx[i], self.days[t], q, p[i], fee)
                    })
                    .sum();
                if (due - x).abs() <= 1e-9 {
                    break;
                }
                x = due;
            }
        }
        for (i, q) in orders(self, x) {
            self.trade(t, i, -q, p[i], false);
        }
    }

    /// Raise `amount` of cash after fees and the sales' tax by selling
    /// holdings pro rata; with a fixed order fee from the largest holding
    /// only (one order).
    fn sell_pro_rata(&mut self, t: usize, amount: f64, p: &[f64]) {
        let values = self.values(p);
        let total: f64 = values.iter().sum();
        if amount <= 1e-9 || total <= 1e-9 {
            return;
        }
        if self.order_fee > 0.0 {
            let i = argmax(&values);
            let per_share = p[i] * (1.0 - self.eps[i]);
            self.paying_own_tax(t, p, |b, x| {
                vec![(i, b.shares[i].min((amount + x + b.order_fee) / per_share))]
            });
            return;
        }
        let net = total
            - values
                .iter()
                .zip(&self.eps)
                .map(|(v, e)| v * e)
                .sum::<f64>();
        let live: Vec<usize> = (0..values.len()).filter(|&i| values[i] > 0.0).collect();
        self.paying_own_tax(t, p, |b, x| {
            let frac = ((amount + x) / net).min(1.0);
            live.iter().map(|&i| (i, b.shares[i] * frac)).collect()
        });
    }

    /// Cash repays the open loan; a cash shortfall is borrowed.
    fn settle_loan(&mut self) {
        if self.debt > 0.0 {
            let pay = if self.cash < 0.0 {
                self.cash
            } else {
                self.cash.min(self.debt)
            };
            self.debt -= pay;
            self.cash -= pay;
        }
    }

    /// Sell while the loan exceeds the lending value; true if it did.
    fn margin_call(&mut self, t: usize, p: &[f64], ltv: &[f64]) -> bool {
        let lending = |v: &[f64]| v.iter().zip(ltv).map(|(v, l)| v * l).sum::<f64>();
        if self.debt <= lending(&self.values(p)) + 1e-6 {
            return false;
        }
        for _ in 0..10 {
            let values = self.values(p);
            let room = MARGIN_RESTORE * lending(&values);
            if self.debt <= room + 1e-6 || values.iter().sum::<f64>() <= 1e-9 {
                break;
            }
            let freed: Vec<f64> = values.iter().zip(ltv).map(|(v, l)| v * (1.0 - l)).collect();
            let i = argmax(&freed);
            let gap = self.debt - room + self.order_fee;
            let cut = 1.0 - self.eps[i] - MARGIN_RESTORE * ltv[i];
            self.paying_own_tax(t, p, |b, x| {
                vec![(i, b.shares[i].min((gap + x) / cut / p[i]))]
            });
            self.settle_loan();
        }
        true
    }

    /// Buy EUR `amounts` per asset, scaled down to `cash`.
    fn buy(&mut self, t: usize, amounts: &[f64], cash: f64, p: &[f64], plan: bool) {
        let cost: f64 = amounts
            .iter()
            .zip(&self.eps)
            .map(|(a, e)| a * (1.0 + e))
            .sum();
        if cost <= 1e-9 {
            return;
        }
        let scale = (cash.max(0.0) / cost).min(1.0);
        for i in 0..amounts.len() {
            // Not listed yet (NaN price): the money stays cash.
            if amounts[i] * scale > 1e-6 && p[i].is_finite() {
                self.trade(t, i, amounts[i] * scale / p[i], p[i], plan);
            }
        }
    }
}

fn argmax(v: &[f64]) -> usize {
    let mut best = 0;
    for (i, x) in v.iter().enumerate() {
        if *x > v[best] {
            best = i;
        }
    }
    best
}

/// Run `target_weights` (T x N over the full history, row-major, unlagged)
/// on the market's window. With `tax`, assets are matched to the ledger by
/// name; the ledger must already hold the lots of `initial_shares`.
pub fn simulate(
    market: &Market,
    target_weights: &[f64],
    config: &SimConfig,
    tax: Option<&mut TaxLedger>,
) -> Result<SimResult, String> {
    let (start, end) = market.validate()?;
    let n = market.asset_keys.len();
    let t_full = market.dates.len();
    if target_weights.len() != t_full * n {
        return Err(format!(
            "target_weights has {} values, prices are {t_full} x {n}",
            target_weights.len()
        ));
    }
    if target_weights.iter().any(|w| !w.is_finite()) {
        return Err("target weights contain NaN or inf".into());
    }
    if target_weights.iter().any(|w| *w < -1e-12)
        || target_weights
            .chunks(n.max(1))
            .any(|row| row.iter().sum::<f64>() > 1.0 + 1e-9)
    {
        return Err("target weights must be >= 0 and sum to <= 1 (no shorts, no leverage)".into());
    }
    if let Some(c) = &config.contributions {
        if c.len() != t_full {
            return Err(format!(
                "contributions has {} values for {t_full} dates",
                c.len()
            ));
        }
    }
    let t_n = end - start;
    let days = &market.dates[start..end];
    let price = |t: usize| &market.prices[(start + t) * n..(start + t + 1) * n];
    let accrual = |rate: &[f64]| {
        let mut out = vec![0.0; t_n];
        for t in 1..t_n {
            let gap = (days[t].days() - days[t - 1].days()) as f64;
            out[t] = rate[start + t - 1] * gap / 365.0;
        }
        out
    };
    if let Some(sw) = &config.switch {
        if sw.required.len() != t_full || sw.withdraw.len() != t_full || sw.weights.len() != n {
            return Err("switch arrays must cover the history and the N assets".into());
        }
        if sw.withdraw.iter().any(|x| *x < 0.0)
            || sw.weights.iter().any(|w| *w < -1e-12)
            || sw.weights.iter().sum::<f64>() > 1.0 + 1e-9
        {
            return Err("switch: withdraw >= 0, weights >= 0 summing to <= 1".into());
        }
        if !config.stages.is_empty() {
            return Err("give either a switch or stages".into());
        }
    }
    // The switch is the one-stage case.
    let legacy;
    let stages: &[Stage] = match &config.switch {
        Some(sw) => {
            legacy = [Stage {
                required: sw.required.clone(),
                weights: sw
                    .weights
                    .iter()
                    .copied()
                    .cycle()
                    .take(t_full * n)
                    .collect(),
                flows: sw.withdraw.iter().map(|x| -x).collect(),
                months: 0,
                threshold: config.rebalance.threshold,
                sells: true,
                new_money: config.new_money,
            }];
            &legacy
        }
        None => &config.stages,
    };
    for (k, st) in stages.iter().enumerate() {
        if st.required.len() != t_full || st.flows.len() != t_full || st.weights.len() != t_full * n
        {
            return Err(format!(
                "stage {k}: arrays must cover the history (weights T x N)"
            ));
        }
        if st
            .weights
            .chunks(n)
            .any(|w| w.iter().any(|x| *x < -1e-12) || w.iter().sum::<f64>() > 1.0 + 1e-9)
        {
            return Err(format!("stage {k}: weights >= 0 summing to <= 1"));
        }
    }
    let credit = match &config.credit {
        None => None,
        Some(c) => {
            if c.draw.len() != t_full || c.repay.len() != t_full {
                return Err("credit draw and repay must cover the history".into());
            }
            let ltv = c.ltv.broadcast(n, "credit ltv")?;
            let borrow = accrual(&c.rate.broadcast(t_full, "credit rate")?);
            Some((c, ltv, borrow))
        }
    };
    // Signals act a bar later, like target weights.
    let lagged = |s: &[bool], t: usize| start + t > 0 && s[start + t - 1];
    // One-bar lag; the first bar of the history keeps its own target. In a
    // stage (started on bar k < t), its weights, moved there over its months.
    let month_no = |d: Date| d.year * 12 + d.month as i32;
    let weights_into = |out: &mut [f64], t: usize, at: Option<(&Stage, usize, &[f64])>| {
        let r = (start + t).max(1) - 1;
        match at {
            None => out.copy_from_slice(&target_weights[r * n..(r + 1) * n]),
            Some((st, k, from)) => {
                let w = &st.weights[r * n..(r + 1) * n];
                let f = if st.months == 0 {
                    1.0
                } else {
                    let m = (month_no(days[t]) - month_no(days[k + 1])) as f64;
                    ((m + 1.0) / st.months as f64).min(1.0)
                };
                for i in 0..n {
                    out[i] = from[i] + f * (w[i] - from[i]);
                }
            }
        }
    };
    let contrib = |t: usize| config.contributions.as_ref().map_or(0.0, |c| c[start + t]);
    let eps: Vec<f64> = config
        .cost_bps
        .broadcast(n, "cost_bps")?
        .iter()
        .map(|c| c * 1e-4)
        .collect();
    let interest = market
        .cash_rate
        .as_ref()
        .map_or_else(|| vec![0.0; t_n], |r| accrual(r));
    let threshold = config.rebalance.threshold;
    let off = config
        .rebalance
        .band
        .filter(|b| *b >= 0.0)
        .unwrap_or(f64::INFINITY);
    let up = config
        .band_up
        .as_ref()
        .map_or(Ok(vec![off; n]), |b| b.broadcast(n, "band_up"))?;
    let down = config
        .band_down
        .as_ref()
        .map_or(Ok(vec![off; n]), |b| b.broadcast(n, "band_down"))?;
    let calendar = |t: usize| {
        t > 0
            && config
                .rebalance
                .every
                .is_some_and(|e| e.period(days[t]) != e.period(days[t - 1]))
    };
    let year_end = |t: usize| t + 1 < t_n && days[t + 1].year != days[t].year;

    let lidx = match tax.as_deref() {
        None => Vec::new(),
        Some(ledger) => market
            .asset_keys
            .iter()
            .map(|k| {
                ledger
                    .names
                    .iter()
                    .position(|x| x == k)
                    .ok_or_else(|| format!("asset {k:?} is not in the tax ledger"))
            })
            .collect::<Result<_, _>>()?,
    };

    let savings = (0..t_n).any(|t| contrib(t) > 0.0);
    let (shares, cash, mut deploy_next, mut last) = match &config.initial_shares {
        Some(init) => {
            if init.len() != n || init.iter().any(|s| *s < 0.0) {
                return Err("initial_shares must be N non-negative numbers".into());
            }
            if let Some(ledger) = tax.as_deref() {
                let differs = init
                    .iter()
                    .zip(&lidx)
                    .any(|(s, &a)| (ledger.holdings(a) - s).abs() > 1e-9 + 1e-9 * s.abs());
                if differs {
                    return Err("initial_shares differ from the ledger's lots".into());
                }
            }
            let cash = config.initial_capital;
            let start_value: Vec<f64> = init.iter().zip(price(0)).map(|(s, p)| s * p).collect();
            let total = cash + start_value.iter().sum::<f64>();
            let last: Vec<f64> = start_value.iter().map(|v| v / total).collect();
            (init.clone(), cash, 0.0, last)
        }
        None => {
            let cash = if savings { 0.0 } else { config.initial_capital };
            let mut w0 = vec![0.0; n];
            weights_into(&mut w0, 0, None);
            (vec![0.0; n], cash, cash, w0)
        }
    };
    let mut book = Book {
        shares,
        cash,
        eps,
        order_fee: config.order_fee,
        trades: Vec::new(),
        tax_flows: vec![0.0; t_n],
        tax,
        lidx,
        days,
        debt: 0.0,
    };
    let order_fee = config.order_fee;
    let mut pending_interest = 0.0;
    let mut equity = vec![0.0; t_n];
    let mut flows = vec![0.0; t_n];
    let mut n_rebalances = 0;
    let mut interest_paid = 0.0;
    let mut margin_calls = 0;
    let mut credit_events = Vec::new();
    // (bar, after-tax value) of each started stage; the weights held when
    // the last one started.
    let mut started: Vec<(usize, f64)> = Vec::new();
    let mut from = vec![0.0; n];
    let mut wbuf = vec![0.0; n];
    let mut waiting_listing = false;
    let (mut shortfall, mut shortfall_bar) = (0.0, None);

    for t in 0..t_n {
        let p = price(t);
        book.cash += pending_interest;
        if pending_interest > 0.0 {
            if let Some(ledger) = book.tax.as_deref_mut() {
                // Taxed at the next settlement, but booking it may open a new
                // year: that year-end's tax (the Vorabpauschale) is due now.
                let due = ledger.add_interest(days[t], pending_interest);
                book.pay_tax(t, due);
            }
        }
        pending_interest = if book.cash > 0.0 {
            book.cash * interest[t]
        } else {
            0.0
        };
        if let Some((_, _, borrow)) = &credit {
            if book.debt > 0.0 {
                interest_paid += book.debt * borrow[t];
                book.debt += book.debt * borrow[t];
            }
        }
        if let Some(ledger) = book.tax.as_deref_mut() {
            let marks: Vec<(usize, f64)> =
                book.lidx.iter().copied().zip(p.iter().copied()).collect();
            let due = ledger.mark(days[t], &marks);
            book.pay_tax(t, due);
        }

        let deploy = std::mem::replace(&mut deploy_next, 0.0);
        let mut withdraw = 0.0;
        let active = started
            .last()
            .map(|&(k, _)| (&stages[started.len() - 1], k));
        let new_money = active.map_or(config.new_money, |(st, _)| st.new_money);
        let c = match active {
            Some((st, _)) => st.flows[start + t],
            None => contrib(t),
        };
        if c > 0.0 {
            book.cash += c;
            flows[t] = c;
            deploy_next = c - c.min(book.debt); // savings repay first
        } else if c < 0.0 {
            let available = book.cash + book.values(p).iter().sum::<f64>();
            withdraw = (-c).min(available.max(0.0));
            book.cash -= withdraw;
            flows[t] = -withdraw;
            if -c - withdraw > 1e-6 {
                shortfall += -c - withdraw;
                shortfall_bar.get_or_insert(t);
            }
        }

        weights_into(&mut wbuf, t, active.map(|(st, k)| (st, k, &from[..])));
        let w = &wbuf[..];
        if let Some((c, ltv, _)) = &credit {
            book.settle_loan();
            if lagged(&c.repay, t) && book.debt > 0.0 {
                credit_events.push((t, CreditEventKind::Repay, book.debt));
                for _ in 0..5 {
                    // with an order fee: the next-largest holding
                    book.sell_pro_rata(t, book.debt - book.cash, p);
                    book.settle_loan();
                    if book.debt <= 1e-6 {
                        break;
                    }
                }
            }
            if lagged(&c.draw, t) && book.debt <= 1e-6 && w.iter().sum::<f64>() > 0.0 {
                let values = book.values(p);
                let held: f64 = values.iter().sum();
                let lending: f64 = values.iter().zip(ltv).map(|(v, l)| v * l).sum();
                let loan = (c.fraction * (book.cash + held)).min(lending);
                if loan > 1e-6 {
                    book.debt += loan;
                    book.cash += loan;
                    credit_events.push((t, CreditEventKind::Draw, loan));
                    let total = book.cash + held;
                    let wsum: f64 = w.iter().sum();
                    let amounts: Vec<f64> = match new_money {
                        NewMoney::Target => w.iter().map(|x| loan * x / wsum).collect(),
                        NewMoney::Underweight => underweight(&values, total, w, loan),
                    };
                    let orders = amounts.iter().filter(|a| **a != 0.0).count() as f64;
                    book.buy(t, &amounts, loan - order_fee * orders, p, false);
                }
            }
            if book.debt > 1e-6 && book.margin_call(t, p, ltv) {
                margin_calls += 1;
                credit_events.push((t, CreditEventKind::MarginCall, book.debt));
            }
        }

        let values = book.values(p);
        let total = book.cash + values.iter().sum::<f64>();
        let moved = w.iter().zip(&last).map(|(a, b)| (a - b).abs());
        // np.max propagates NaN (a zero-value start), and NaN > x is false.
        let threshold = active.map_or(threshold, |(st, _)| st.threshold);
        let mut reb = !moved.clone().any(f64::is_nan) && moved.into_iter().any(|d| d > threshold);
        reb = reb || calendar(t) || active.is_some_and(|(st, k)| st.sells && t == k + 1);
        // Money held back for an asset that was not listed yet goes in once it is.
        let unlisted = (0..n).any(|i| w[i] > 0.0 && !p[i].is_finite());
        if waiting_listing && !unlisted {
            reb = true;
            waiting_listing = false;
        }
        // A run-out depot is 0 up to rounding: its dust does not drift.
        if total > 1e-6 {
            reb = reb
                || (0..n).any(|i| {
                    values[i] / total - w[i] < -down[i] || values[i] / total - w[i] > up[i]
                });
        }

        if active.is_some_and(|(st, _)| !st.sells) {
            reb = false;
        }
        if (reb || deploy > 1e-6) && unlisted {
            waiting_listing = true;
        }
        if reb {
            n_rebalances += 1;
            let mut delta = rebalance_trades(&values, total, w, &book.eps);
            // An order whose fixed fee would exceed 2% of it is skipped,
            // unless it closes the position.
            let min_order = (50.0 * order_fee).max(1e-6);
            for i in 0..n {
                if delta[i].abs() < min_order && !(w[i] == 0.0 && values[i] > 0.0) {
                    delta[i] = 0.0;
                }
            }
            for i in 0..n {
                if delta[i] < 0.0 {
                    // A zero target sells every share (the division can leave dust).
                    let q = if w[i] == 0.0 {
                        -book.shares[i]
                    } else {
                        (delta[i] / p[i]).max(-book.shares[i])
                    };
                    book.trade(t, i, q, p[i], false);
                }
            }
            let buys: Vec<f64> = delta.iter().map(|d| d.max(0.0)).collect();
            let orders = buys.iter().filter(|b| **b != 0.0).count() as f64;
            book.buy(t, &buys, book.cash - order_fee * orders, p, false);
            last = w.to_vec();
        } else if deploy > 1e-6 && w.iter().sum::<f64>() > 0.0 {
            let amounts = match new_money {
                NewMoney::Target => w.iter().map(|x| deploy * x).collect(),
                NewMoney::Underweight => underweight(&values, total, w, deploy),
            };
            book.buy(t, &amounts, book.cash, p, true);
            last = w.to_vec();
        } else if withdraw > 1e-6 {
            // Sell what was withdrawn, keeping the weights.
            let vals = book.values(p);
            let sum: f64 = vals.iter().sum();
            if sum > 1e-9 {
                for i in 0..n {
                    let sell = (withdraw * vals[i] / sum).min(vals[i]);
                    if sell > 1e-6 {
                        book.trade(t, i, -sell / p[i], p[i], false);
                    }
                }
            }
        }

        if config.harvest_allowance && book.tax.is_some() && year_end(t) {
            for (i, &pi) in p.iter().enumerate() {
                let ledger = book.tax.as_deref().expect("checked");
                let room = ledger.allowance_room();
                let q = book.shares[i].min(ledger.shares_for_taxable_gain(book.lidx[i], pi, room));
                // Only when the tax saved later (~26% of room) beats the round trip.
                if q * pi * 2.0 * book.eps[i] + 2.0 * order_fee < 0.1 * room && q > 1e-9 {
                    book.trade(t, i, -q, pi, false);
                    book.trade(t, i, q, pi, false);
                }
            }
        }

        book.settle_loan();
        // With an order fee: the next-largest holding.
        for _ in 0..5 {
            if book.tax.is_none() || book.cash >= -1e-6 {
                break;
            }
            book.sell_pro_rata(t, -book.cash, p);
        }

        equity[t] = book.cash + book.values(p).iter().sum::<f64>() - book.debt;
        // Only where the pre-tax value reaches it can the after-tax one.
        let required = stages
            .get(started.len())
            .and_then(|st| st.required[start + t]);
        if let Some(req) = required.filter(|r| r.is_finite()) {
            if equity[t] >= req {
                let value = match book.tax.as_deref() {
                    None => equity[t],
                    Some(ledger) => liquidation(
                        ledger,
                        &book.lidx,
                        &book.shares,
                        p,
                        &book.eps,
                        book.cash - book.debt,
                        days[t],
                        order_fee,
                    ),
                };
                if value >= req {
                    started.push((t, value));
                    from.copy_from_slice(w);
                }
            }
        }
    }

    let last_bar = t_n - 1;
    let mut liquidation_value = equity[last_bar];
    if let Some(ledger) = book.tax.as_deref_mut() {
        liquidation_value = liquidation(
            ledger,
            &book.lidx,
            &book.shares,
            price(last_bar),
            &book.eps,
            book.cash - book.debt,
            days[last_bar],
            order_fee,
        );
        let due = ledger.finish(days[last_bar]);
        book.pay_tax(last_bar, due);
        equity[last_bar] -= due;
    }
    let total_tax = -book.tax_flows.iter().sum::<f64>();
    let cash_rate = market.cash_rate.as_ref().map(|r| &r[start..end]);
    let any = |v: &[f64]| v.iter().any(|x| *x != 0.0);
    let gross_flows: Vec<f64> = flows
        .iter()
        .zip(&book.tax_flows)
        .map(|(f, x)| f + x)
        .collect();
    let net = compute_all(&equity, days, cash_rate, any(&flows).then_some(&flows[..]));
    let gross = compute_all(
        &equity,
        days,
        cash_rate,
        any(&gross_flows).then_some(&gross_flows[..]),
    );
    let stages: Vec<SwitchResult> = (0..stages.len())
        .map(|j| {
            let at = started.get(j);
            SwitchResult {
                date: at.map(|&(k, _)| days[k]),
                value: at.map_or(f64::NAN, |&(_, v)| v),
                // a stage's sales are on the bar after it
                tax: at
                    .filter(|(k, _)| k + 1 < t_n)
                    .map_or(0.0, |&(k, _)| -book.tax_flows[k + 1]),
                shortfall,
                shortfall_date: shortfall_bar.map(|t| days[t]),
            }
        })
        .collect();
    let switch = config.switch.as_ref().map(|_| stages[0].clone());
    let credit = credit.map(|_| CreditResult {
        debt: book.debt,
        interest_paid,
        margin_calls,
        events: credit_events
            .into_iter()
            .map(|(bar, kind, loan)| CreditEvent {
                bar,
                date: days[bar],
                kind,
                loan,
            })
            .collect(),
    });
    Ok(SimResult {
        equity,
        flows,
        tax_flows: book.tax_flows,
        n_trades: book.trades.len(),
        trades: book.trades,
        n_rebalances,
        total_tax,
        liquidation_value,
        net,
        gross,
        credit,
        switch,
        stages: if config.switch.is_some() {
            Vec::new()
        } else {
            stages
        },
        shortfall,
        shortfall_date: shortfall_bar.map(|t| days[t]),
    })
}

/// Cash after selling everything at `prices` on a copy of the ledger and
/// paying the final tax.
#[allow(clippy::too_many_arguments)]
fn liquidation(
    ledger: &TaxLedger,
    lidx: &[usize],
    shares: &[f64],
    prices: &[f64],
    eps: &[f64],
    mut cash: f64,
    day: Date,
    order_fee: f64,
) -> f64 {
    let mut ledger = ledger.clone();
    for i in 0..shares.len() {
        if shares[i] > 0.0 {
            let notional = shares[i] * prices[i];
            let fee = notional * eps[i] + order_fee;
            cash += notional - fee;
            cash -= ledger.sell(lidx[i], day, shares[i], prices[i], fee);
        }
    }
    cash - ledger.finish(day)
}

/// EUR trade per asset so that after fees each weight equals its target.
/// The value after fees V solves V = total - sum(eps_i |w_i V - values_i|);
/// a fixed point that converges in a few steps (fees are tiny).
fn rebalance_trades(values: &[f64], total: f64, w: &[f64], eps: &[f64]) -> Vec<f64> {
    let mut v = total;
    for _ in 0..6 {
        v = total
            - (0..w.len())
                .map(|i| eps[i] * (w[i] * v - values[i]).abs())
                .sum::<f64>();
    }
    (0..w.len()).map(|i| w[i] * v - values[i]).collect()
}

/// Split `amount` over the assets below target (after it is invested), in
/// proportion to their shortfall; anything left goes at the targets.
fn underweight(values: &[f64], total: f64, w: &[f64], amount: f64) -> Vec<f64> {
    // total already includes the new cash
    let short: Vec<f64> = w
        .iter()
        .zip(values)
        .map(|(w, v)| (w * total - v).max(0.0))
        .collect();
    let need: f64 = short.iter().sum();
    if need >= amount {
        return short.iter().map(|s| amount * s / need).collect();
    }
    let wsum: f64 = w.iter().sum();
    short
        .iter()
        .zip(w)
        .map(|(s, w)| s + (amount - need) * w / wsum)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn market(prices: Vec<f64>, n: usize) -> Market {
        let t = prices.len() / n;
        let d0: Date = "2023-01-02".parse().unwrap();
        let dates = (0..t)
            .map(|k| Date {
                day: d0.day + k as u8,
                ..d0
            })
            .collect();
        Market {
            dates,
            asset_keys: (0..n).map(|i| format!("a{i}")).collect(),
            prices,
            cash_rate: None,
            signal_prices: None,
            start: 0,
            end: None,
        }
    }

    #[test]
    fn rebalance_weights_after_fees_equal_targets() {
        let values = [700.0, 300.0];
        let w = [0.5, 0.5];
        let eps = [0.001, 0.002];
        let d = rebalance_trades(&values, 1000.0, &w, &eps);
        let after: Vec<f64> = values.iter().zip(&d).map(|(v, d)| v + d).collect();
        let fees: f64 = d.iter().zip(&eps).map(|(d, e)| d.abs() * e).sum();
        let v = 1000.0 - fees;
        assert!((after[0] / v - 0.5).abs() < 1e-12 && (after[1] / v - 0.5).abs() < 1e-12);
    }

    #[test]
    fn rejects_leverage_and_bad_window() {
        let m = market(vec![1.0, 1.0, 1.0, 1.0], 2);
        let err = simulate(&m, &[0.6, 0.6, 0.5, 0.5], &SimConfig::default(), None).unwrap_err();
        assert!(err.contains("sum to <= 1"), "{err}");
        let m = Market { start: 2, ..m };
        assert!(simulate(&m, &[0.5; 4], &SimConfig::default(), None)
            .unwrap_err()
            .contains("window"));
    }

    #[test]
    fn buy_and_hold_tracks_prices_minus_entry_cost() {
        let m = market(vec![100.0, 110.0, 121.0], 1);
        let r = simulate(&m, &[1.0; 3], &SimConfig::default(), None).unwrap();
        assert_eq!(r.n_trades, 1);
        let held = 100_000.0 / 1.0008 / 100.0;
        assert!((r.equity[2] - held * 121.0).abs() < 1e-6, "{:?}", r.equity);
    }

    #[test]
    fn an_unlisted_asset_does_not_poison_equity() {
        let m = market(vec![100.0, f64::NAN, 110.0, 50.0, 121.0, 55.0], 2);
        let w = [1.0, 0.0, 1.0, 0.0, 1.0, 0.0];
        let r = simulate(&m, &w, &SimConfig::default(), None).unwrap();
        assert!(r.equity.iter().all(|x| x.is_finite()), "{:?}", r.equity);
        assert!(r.net.cagr.is_finite());
    }

    #[test]
    fn money_for_an_asset_listed_later_waits_in_cash() {
        let m = market(vec![f64::NAN, f64::NAN, 100.0, 120.0], 1);
        let r = simulate(&m, &[1.0; 4], &SimConfig::default(), None).unwrap();
        assert_eq!(r.equity[1], 100_000.0, "{:?}", r.equity);
        assert_eq!(r.n_trades, 1);
        assert!(
            (r.equity[3] / r.equity[2] - 1.2).abs() < 1e-9,
            "{:?}",
            r.equity
        );
    }
}
