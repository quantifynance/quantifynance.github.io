//! Strategies as typed expression trees (JSON): the format shared by the
//! click editor, the agent's tools and the GP genome.
//!
//! A node is a `Number` (one value per bar), a `Bool` (one per bar) or an
//! `Allocation` (target weights per bar over the market's assets, cash the
//! rest). Values at bar t use signal prices up to t only, like the strategies
//! the leaves wrap; the engine acts on row t at t + 1. A comparison with a
//! NaN (warm-up, not listed yet) is unknown; `and`/`or`/`not` keep unknown
//! as unknown (Kleene logic), and `if` takes the else branch on unknown.
//!
//! A tree may have open parts for the GP to fill (a template): a number
//! field given as `{"min", "max", "value"?}` instead of a number, and an
//! `open` node of a declared type. A backtest runs a template as is: an open
//! number takes its `value`, else the midpoint of its range; an open node
//! its `default` node, else nothing (no weights, i.e. cash; an unknown
//! condition; a NaN number).

use serde::{Deserialize, Serialize};

use crate::date::Date;
use crate::engine::{Market, RebalanceRule};
use crate::strategies::{rolling_mean, CrossSectional, DualMomentum, RiskWeights, VolTarget};

/// A tree plus when to trade back to its targets.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Strategy {
    pub root: Node,
    #[serde(default)]
    pub rebalance: RebalanceRule,
}

impl Strategy {
    pub fn check(&self, m: &Market) -> Result<(), String> {
        expect(&self.root, m, Ty::Allocation)
    }

    /// T x N target weights over the full history, for `engine::simulate`.
    pub fn weights(&self, m: &Market) -> Result<Vec<f64>, String> {
        self.root.weights(m)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ty {
    Bool,
    Number,
    Allocation,
}

/// A number field of a node: fixed (a plain JSON number) or open.
#[derive(Copy, Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Param<T> {
    Fixed(T),
    Open(Range<T>),
}

/// An open number: the GP moves it within `min..=max`.
#[derive(Copy, Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Range<T> {
    pub min: T,
    pub max: T,
    /// What a backtest uses; default the midpoint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<T>,
}

pub trait Scalar: Copy + PartialOrd + std::fmt::Debug {
    fn mid(lo: Self, hi: Self) -> Self;
}

impl Scalar for f64 {
    fn mid(lo: f64, hi: f64) -> f64 {
        0.5 * (lo + hi)
    }
}

impl Scalar for usize {
    fn mid(lo: usize, hi: usize) -> usize {
        lo.min(hi) + lo.abs_diff(hi) / 2
    }
}

impl<T> From<T> for Param<T> {
    fn from(v: T) -> Self {
        Param::Fixed(v)
    }
}

impl<T: Scalar> Param<T> {
    pub fn get(&self) -> T {
        match self {
            Param::Fixed(v) => *v,
            Param::Open(r) => r.value.unwrap_or_else(|| T::mid(r.min, r.max)),
        }
    }

    /// `(v, v)` for a fixed number.
    pub fn bounds(&self) -> (T, T) {
        match self {
            Param::Fixed(v) => (*v, *v),
            Param::Open(r) => (r.min, r.max),
        }
    }

    pub fn is_open(&self) -> bool {
        matches!(self, Param::Open(_))
    }

    /// `min <= value <= max`, and `ok` holds over the range (the conditions
    /// are intervals, so both ends suffice).
    pub fn check(&self, what: &str, ok: impl Fn(T) -> bool) -> Result<(), String> {
        let (lo, hi) = self.bounds();
        let v = self.get();
        if !(lo <= v && v <= hi) {
            return Err(format!("{what}: {v:?} outside {lo:?}..={hi:?}"));
        }
        if !(ok(lo) && ok(hi)) {
            return Err(format!("{what}, got {self:?}"));
        }
        Ok(())
    }
}

/// A number field of a node, for the GP's operators.
pub enum ParamMut<'a> {
    Int(&'a mut Param<usize>),
    Float(&'a mut Param<f64>),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalKind {
    /// Simple moving average.
    Sma,
    /// Exponential moving average, alpha = 2 / (period + 1), seeded with the
    /// SMA of the first full window; a NaN restarts the seeding.
    Ema,
    /// Return over `period` bars.
    Momentum,
    /// Annualised sample volatility of the last `period` log returns, scaled
    /// by the bars a year the window's calendar span shows (about 252 for
    /// exchange days, 365 for crypto that trades every day).
    Vol,
    /// Price over its maximum of the last `period` bars, minus 1 (<= 0).
    Drawdown,
    /// Relative strength index (0..100) from the mean gain and loss of the
    /// last `period` changes (Cutler); 50 when both are 0.
    Rsi,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Cmp {
    Gt,
    Lt,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Node {
    // Number
    /// The asset's signal price.
    Price {
        asset: String,
    },
    Signal {
        signal: SignalKind,
        asset: String,
        period: Param<usize>,
    },
    Const {
        value: Param<f64>,
    },
    /// The market's annual cash rate per bar (decimal).
    Rate,
    // Bool
    Compare {
        op: Cmp,
        left: Box<Node>,
        right: Box<Node>,
    },
    And {
        items: Vec<Node>,
    },
    Or {
        items: Vec<Node>,
    },
    Not {
        item: Box<Node>,
    },
    /// On once `value > level * (1 + enter)`, off once
    /// `value < level * (1 - exit)`; starts off; on a NaN it is unknown and
    /// starts off again afterwards.
    Hysteresis {
        value: Box<Node>,
        level: Box<Node>,
        enter: Param<f64>,
        exit: Param<f64>,
    },
    // Allocation
    /// Constant weights; an empty mix is all cash.
    Weights {
        mix: Vec<(String, Param<f64>)>,
    },
    /// Element-wise sum of allocations (must stay <= 1 for the engine).
    Sum {
        items: Vec<Node>,
    },
    If {
        cond: Box<Node>,
        then: Box<Node>,
        otherwise: Box<Node>,
    },
    DualMomentum(DualMomentum),
    CrossSectional(CrossSectional),
    InverseVol(RiskWeights),
    RiskParity(RiskWeights),
    /// Scales `inner` to a volatility target (`strategies::VolTarget`).
    VolTarget {
        inner: Box<Node>,
        #[serde(default = "vt_target")]
        target_vol: Param<f64>,
        #[serde(default = "vt_lookback")]
        lookback: Param<usize>,
        #[serde(default = "vt_max_scale")]
        max_scale: f64,
        #[serde(default = "vt_step")]
        step: f64,
    },
    /// A part left for the GP: a subtree of type `ty` at most `max_depth`
    /// levels deep (default: what the grammar's depth leaves at this
    /// position). `default` is what a backtest uses until it is filled.
    Open {
        #[serde(rename = "type")]
        ty: Ty,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<Box<Node>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_depth: Option<usize>,
    },
}

fn vt_target() -> Param<f64> {
    VolTarget::default().target_vol.into()
}
fn vt_lookback() -> Param<usize> {
    VolTarget::default().lookback.into()
}
fn vt_max_scale() -> f64 {
    VolTarget::default().max_scale
}
fn vt_step() -> f64 {
    VolTarget::default().step
}

enum Val {
    Num(Vec<f64>),
    /// None: unknown.
    Bool(Vec<Option<bool>>),
    Alloc(Vec<f64>),
}

fn expect(node: &Node, m: &Market, ty: Ty) -> Result<(), String> {
    let got = node.check(m)?;
    if got == ty {
        Ok(())
    } else {
        Err(format!(
            "{} gives {got:?} where {ty:?} is needed",
            node.name()
        ))
    }
}

fn asset(m: &Market, key: &str) -> Result<usize, String> {
    m.asset_keys
        .iter()
        .position(|k| k == key)
        .ok_or_else(|| format!("unknown asset {key:?}"))
}

fn universe(m: &Market, keys: &[String], lookback: usize) -> Result<(), String> {
    if keys.is_empty() {
        return Err("the universe needs assets".into());
    }
    if lookback < 1 {
        return Err("lookback must be >= 1".into());
    }
    keys.iter().try_for_each(|k| asset(m, k).map(|_| ()))
}

fn top_k(k: usize, fallback: Result<Option<usize>, String>) -> Result<(), String> {
    fallback?;
    if k < 1 {
        return Err("top_k must be >= 1".into());
    }
    Ok(())
}

impl Node {
    /// The `kind` tag.
    pub fn name(&self) -> &'static str {
        match self {
            Node::Price { .. } => "price",
            Node::Signal { .. } => "signal",
            Node::Const { .. } => "const",
            Node::Rate => "rate",
            Node::Compare { .. } => "compare",
            Node::And { .. } => "and",
            Node::Or { .. } => "or",
            Node::Not { .. } => "not",
            Node::Hysteresis { .. } => "hysteresis",
            Node::Weights { .. } => "weights",
            Node::Sum { .. } => "sum",
            Node::If { .. } => "if",
            Node::DualMomentum(_) => "dual_momentum",
            Node::CrossSectional(_) => "cross_sectional",
            Node::InverseVol(_) => "inverse_vol",
            Node::RiskParity(_) => "risk_parity",
            Node::VolTarget { .. } => "vol_target",
            Node::Open { .. } => "open",
        }
    }

    /// The node's own number fields, in a fixed order.
    pub fn params_mut(&mut self) -> Vec<ParamMut<'_>> {
        match self {
            Node::Signal { period, .. } => vec![ParamMut::Int(period)],
            Node::Const { value } => vec![ParamMut::Float(value)],
            Node::Hysteresis { enter, exit, .. } => {
                vec![ParamMut::Float(enter), ParamMut::Float(exit)]
            }
            Node::Weights { mix } => mix.iter_mut().map(|(_, w)| ParamMut::Float(w)).collect(),
            Node::VolTarget {
                target_vol,
                lookback,
                ..
            } => vec![ParamMut::Float(target_vol), ParamMut::Int(lookback)],
            _ => Vec::new(),
        }
    }

    /// No open node and no open number in the subtree.
    pub fn is_closed(&self) -> bool {
        let open = match self {
            Node::Signal { period, .. } => period.is_open(),
            Node::Const { value } => value.is_open(),
            Node::Hysteresis { enter, exit, .. } => enter.is_open() || exit.is_open(),
            Node::Weights { mix } => mix.iter().any(|(_, w)| w.is_open()),
            Node::VolTarget {
                target_vol,
                lookback,
                ..
            } => target_vol.is_open() || lookback.is_open(),
            Node::Open { .. } => true,
            _ => false,
        };
        !open && self.children().iter().all(|c| c.is_closed())
    }

    pub fn children(&self) -> Vec<&Node> {
        match self {
            Node::Compare { left, right, .. } => vec![left, right],
            Node::And { items } | Node::Or { items } | Node::Sum { items } => {
                items.iter().collect()
            }
            Node::Not { item } => vec![item],
            Node::Hysteresis { value, level, .. } => vec![value, level],
            Node::If {
                cond,
                then,
                otherwise,
            } => vec![cond, then, otherwise],
            Node::VolTarget { inner, .. } => vec![inner],
            _ => Vec::new(),
        }
    }

    pub fn children_mut(&mut self) -> Vec<&mut Node> {
        match self {
            Node::Compare { left, right, .. } => vec![left, right],
            Node::And { items } | Node::Or { items } | Node::Sum { items } => {
                items.iter_mut().collect()
            }
            Node::Not { item } => vec![item],
            Node::Hysteresis { value, level, .. } => vec![value, level],
            Node::If {
                cond,
                then,
                otherwise,
            } => vec![cond, then, otherwise],
            Node::VolTarget { inner, .. } => vec![inner],
            _ => Vec::new(),
        }
    }

    pub fn ty(&self) -> Ty {
        match self {
            Node::Price { .. } | Node::Signal { .. } | Node::Const { .. } | Node::Rate => {
                Ty::Number
            }
            Node::Compare { .. }
            | Node::And { .. }
            | Node::Or { .. }
            | Node::Not { .. }
            | Node::Hysteresis { .. } => Ty::Bool,
            Node::Open { ty, .. } => *ty,
            _ => Ty::Allocation,
        }
    }

    pub fn node_count(&self) -> usize {
        1 + self
            .children()
            .iter()
            .map(|c| c.node_count())
            .sum::<usize>()
    }

    pub fn depth(&self) -> usize {
        1 + self.children().iter().map(|c| c.depth()).max().unwrap_or(0)
    }

    /// The node's type after checking the subtree: child types, assets of
    /// the market, periods and lookbacks, non-empty lists, and the leaves'
    /// parameters (what would otherwise only fail in a backtest).
    pub fn check(&self, m: &Market) -> Result<Ty, String> {
        match self {
            Node::Price { asset: a } => asset(m, a).map(|_| ()),
            Node::Signal {
                signal,
                asset: a,
                period,
            } => {
                asset(m, a)?;
                let min = if *signal == SignalKind::Vol { 2 } else { 1 };
                period.check(&format!("{signal:?} period must be >= {min}"), |p| p >= min)
            }
            Node::Const { value } => value.check("const", |_| true),
            Node::Rate => match m.cash_rate {
                Some(_) => Ok(()),
                None => Err("rate: the market has no cash rate".into()),
            },
            Node::Compare { left, right, .. } => {
                expect(left, m, Ty::Number)?;
                expect(right, m, Ty::Number)
            }
            Node::Hysteresis {
                value,
                level,
                enter,
                exit,
            } => {
                for p in [enter, exit] {
                    p.check("hysteresis enter and exit must be >= 0", |x| {
                        x >= 0.0 && x.is_finite()
                    })?;
                }
                expect(value, m, Ty::Number)?;
                expect(level, m, Ty::Number)
            }
            Node::And { items } | Node::Or { items } => {
                if items.is_empty() {
                    return Err(format!("{} needs items", self.name()));
                }
                items.iter().try_for_each(|i| expect(i, m, Ty::Bool))
            }
            Node::Not { item } => expect(item, m, Ty::Bool),
            Node::Weights { mix } => mix.iter().try_for_each(|(k, w)| {
                asset(m, k)?;
                w.check(&format!("weight of {k:?} must be finite and >= 0"), |w| {
                    w >= 0.0 && w.is_finite()
                })
            }),
            Node::Sum { items } => {
                if items.is_empty() {
                    return Err("sum needs items".into());
                }
                items.iter().try_for_each(|i| expect(i, m, Ty::Allocation))
            }
            Node::If {
                cond,
                then,
                otherwise,
            } => {
                expect(cond, m, Ty::Bool)?;
                expect(then, m, Ty::Allocation)?;
                expect(otherwise, m, Ty::Allocation)
            }
            Node::DualMomentum(s) => {
                universe(m, &s.universe, s.lookback)?;
                top_k(
                    s.top_k,
                    s.fallback.as_deref().map(|f| asset(m, f)).transpose(),
                )
            }
            Node::CrossSectional(s) => {
                universe(m, &s.universe, s.lookback)?;
                top_k(s.top_k, Ok(None))
            }
            Node::InverseVol(s) | Node::RiskParity(s) => universe(m, &s.universe, s.lookback),
            Node::VolTarget {
                inner,
                target_vol,
                lookback,
                max_scale,
                step,
            } => {
                let msg =
                    "vol_target needs target_vol > 0, lookback >= 2, 0 < max_scale <= 1, step >= 0";
                target_vol.check(msg, |v| v > 0.0)?;
                lookback.check(msg, |l| l >= 2)?;
                if !(*max_scale > 0.0 && *max_scale <= 1.0 && *step >= 0.0) {
                    return Err(msg.into());
                }
                expect(inner, m, Ty::Allocation)
            }
            Node::Open { ty, default, .. } => match default {
                Some(d) if !d.is_closed() => Err("an open node's default must be closed".into()),
                Some(d) => expect(d, m, *ty),
                None => Ok(()),
            },
        }?;
        Ok(self.ty())
    }

    /// T x N target weights of an allocation tree over the full history.
    pub fn weights(&self, m: &Market) -> Result<Vec<f64>, String> {
        expect(self, m, Ty::Allocation)?;
        match self.eval(m)? {
            Val::Alloc(w) => Ok(w),
            _ => unreachable!("checked"),
        }
    }

    /// One value per bar of a number tree over the full history.
    pub fn series(&self, m: &Market) -> Result<Vec<f64>, String> {
        expect(self, m, Ty::Number)?;
        match self.eval(m)? {
            Val::Num(x) => Ok(x),
            _ => unreachable!("checked"),
        }
    }

    /// One value per bar of a condition over the full history (None: unknown).
    pub fn bools(&self, m: &Market) -> Result<Vec<Option<bool>>, String> {
        expect(self, m, Ty::Bool)?;
        match self.eval(m)? {
            Val::Bool(x) => Ok(x),
            _ => unreachable!("checked"),
        }
    }

    fn eval(&self, m: &Market) -> Result<Val, String> {
        let (t_n, n) = (m.dates.len(), m.asset_keys.len());
        let num = |node: &Node| -> Result<_, String> {
            Ok(match node.eval(m)? {
                Val::Num(x) => x,
                _ => unreachable!("checked"),
            })
        };
        let boolean = |node: &Node| -> Result<_, String> {
            Ok(match node.eval(m)? {
                Val::Bool(x) => x,
                _ => unreachable!("checked"),
            })
        };
        let alloc = |node: &Node| -> Result<_, String> {
            Ok(match node.eval(m)? {
                Val::Alloc(x) => x,
                _ => unreachable!("checked"),
            })
        };
        Ok(match self {
            Node::Price { asset: a } => Val::Num(column(m, asset(m, a)?)),
            Node::Signal {
                signal,
                asset: a,
                period,
            } => Val::Num(signal_series(
                *signal,
                &column(m, asset(m, a)?),
                &m.dates,
                period.get(),
            )?),
            Node::Const { value } => Val::Num(vec![value.get(); t_n]),
            Node::Rate => Val::Num(m.cash_rate.clone().expect("checked")),
            Node::Compare { op, left, right } => {
                let (l, r) = (num(left)?, num(right)?);
                Val::Bool(
                    l.iter()
                        .zip(&r)
                        .map(|(a, b)| {
                            (!a.is_nan() && !b.is_nan()).then(|| match op {
                                Cmp::Gt => a > b,
                                Cmp::Lt => a < b,
                            })
                        })
                        .collect(),
                )
            }
            Node::And { items } | Node::Or { items } => {
                // Kleene: `and` is false if any item is false, true if all
                // are true, else unknown; `or` the other way round.
                let all = matches!(self, Node::And { .. });
                let mut out = vec![Some(all); t_n];
                for item in items {
                    for (o, b) in out.iter_mut().zip(boolean(item)?) {
                        *o = match (*o, b) {
                            (Some(x), _) if x != all => Some(x),
                            (_, Some(y)) if y != all => Some(y),
                            (Some(_), Some(_)) => Some(all),
                            _ => None,
                        };
                    }
                }
                Val::Bool(out)
            }
            Node::Not { item } => {
                Val::Bool(boolean(item)?.into_iter().map(|b| b.map(|b| !b)).collect())
            }
            Node::Hysteresis {
                value,
                level,
                enter,
                exit,
            } => {
                let (v, l) = (num(value)?, num(level)?);
                Val::Bool(hysteresis(&v, &l, enter.get(), exit.get(), None))
            }
            Node::Weights { mix } => {
                let mut row = vec![0.0; n];
                for (k, w) in mix {
                    row[asset(m, k)?] += w.get();
                }
                Val::Alloc(row.repeat(t_n))
            }
            Node::Sum { items } => {
                let mut out = vec![0.0; t_n * n];
                for item in items {
                    for (o, w) in out.iter_mut().zip(alloc(item)?) {
                        *o += w;
                    }
                }
                Val::Alloc(out)
            }
            Node::If {
                cond,
                then,
                otherwise,
            } => {
                let (c, a, b) = (boolean(cond)?, alloc(then)?, alloc(otherwise)?);
                let mut out = b;
                for (t, on) in c.iter().enumerate() {
                    if *on == Some(true) {
                        out[t * n..(t + 1) * n].copy_from_slice(&a[t * n..(t + 1) * n]);
                    }
                }
                Val::Alloc(out)
            }
            Node::DualMomentum(s) => Val::Alloc(s.weights(m)?),
            Node::CrossSectional(s) => Val::Alloc(s.weights(m)?),
            Node::InverseVol(s) => Val::Alloc(s.inverse_vol(m)?),
            Node::RiskParity(s) => Val::Alloc(s.risk_parity(m)?),
            Node::VolTarget {
                inner,
                target_vol,
                lookback,
                max_scale,
                step,
            } => Val::Alloc(
                VolTarget {
                    target_vol: target_vol.get(),
                    lookback: lookback.get(),
                    max_scale: *max_scale,
                    step: *step,
                }
                .apply(m, &alloc(inner)?)?,
            ),
            Node::Open { ty, default, .. } => match (default, ty) {
                (Some(d), _) => d.eval(m)?,
                (None, Ty::Allocation) => Val::Alloc(vec![0.0; t_n * n]),
                (None, Ty::Bool) => Val::Bool(vec![None; t_n]),
                (None, Ty::Number) => Val::Num(vec![f64::NAN; t_n]),
            },
        })
    }
}

/// The latch of `Node::Hysteresis` over `value` and `level`. With `check`,
/// it only moves on the bars marked true and repeats its last output on the
/// others.
pub fn hysteresis(
    value: &[f64],
    level: &[f64],
    enter: f64,
    exit: f64,
    check: Option<&[bool]>,
) -> Vec<Option<bool>> {
    let mut on = false;
    let mut last = None;
    value
        .iter()
        .zip(level)
        .enumerate()
        .map(|(t, (v, l))| {
            if check.is_some_and(|c| !c[t]) {
                return last;
            }
            last = if v.is_nan() || l.is_nan() {
                on = false;
                None
            } else {
                on = if on {
                    *v >= l * (1.0 - exit)
                } else {
                    *v > l * (1.0 + enter)
                };
                Some(on)
            };
            last
        })
        .collect()
}

fn column(m: &Market, i: usize) -> Vec<f64> {
    let n = m.asset_keys.len();
    m.signals().iter().skip(i).step_by(n).copied().collect()
}

/// One signal over a price series (NaN in the warm-up).
pub fn signal_series(
    kind: SignalKind,
    x: &[f64],
    dates: &[Date],
    period: usize,
) -> Result<Vec<f64>, String> {
    if period < 1 {
        return Err(format!("period must be >= 1, got {period}"));
    }
    if dates.len() != x.len() {
        return Err(format!("{} prices but {} dates", x.len(), dates.len()));
    }
    let t_n = x.len();
    let mut out = vec![f64::NAN; t_n];
    match kind {
        SignalKind::Sma => return rolling_mean(x, period),
        SignalKind::Ema => {
            let alpha = 2.0 / (period as f64 + 1.0);
            let mut run = 0;
            for t in 0..t_n {
                if x[t].is_nan() {
                    run = 0;
                    continue;
                }
                run += 1;
                if run == period {
                    out[t] = x[t + 1 - period..=t].iter().sum::<f64>() / period as f64;
                } else if run > period {
                    out[t] = alpha * x[t] + (1.0 - alpha) * out[t - 1];
                }
            }
        }
        SignalKind::Momentum => {
            for t in period..t_n {
                out[t] = x[t] / x[t - period] - 1.0;
            }
        }
        SignalKind::Vol => {
            for (t, o) in out.iter_mut().enumerate().skip(period) {
                let r: Vec<f64> = (t - period..t).map(|s| (x[s + 1] / x[s]).ln()).collect();
                let mean = r.iter().sum::<f64>() / period as f64;
                let var =
                    r.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / (period as f64 - 1.0);
                let span = (dates[t].days() - dates[t - period].days()) as f64;
                *o = (var * period as f64 * 365.25 / span).sqrt();
            }
        }
        SignalKind::Drawdown => {
            for t in period - 1..t_n {
                let w = &x[t + 1 - period..=t];
                if w.iter().all(|v| !v.is_nan()) {
                    out[t] = x[t] / w.iter().copied().fold(f64::NEG_INFINITY, f64::max) - 1.0;
                }
            }
        }
        SignalKind::Rsi => {
            for (t, o) in out.iter_mut().enumerate().skip(period) {
                let (mut gain, mut loss) = (0.0, 0.0);
                for s in t - period..t {
                    let d = x[s + 1] - x[s];
                    if d > 0.0 {
                        gain += d;
                    } else {
                        loss -= d;
                    }
                }
                *o = if gain.is_nan() || loss.is_nan() {
                    f64::NAN
                } else if gain + loss == 0.0 {
                    50.0
                } else {
                    100.0 * gain / (gain + loss)
                };
            }
        }
    }
    Ok(out)
}
