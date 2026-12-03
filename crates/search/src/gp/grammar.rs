//! Which nodes a GP run may use, and random trees from them.
//!
//! Comparisons and hysteresis latches are generated as whole units from
//! templates (price vs its moving average, two averages, an oscillator vs a
//! threshold in its natural range), so no tree compares a price with an RSI.
//! The operators treat them as atoms and only perturb their parameters.

use serde::Deserialize;

use quantifynance_core::engine::{Every, RebalanceRule};
use quantifynance_core::rng::Rng;
use quantifynance_core::strategies::{CrossSectional, DualMomentum, RiskWeights, Weighting};
use quantifynance_core::tree::{Cmp, Node, SignalKind, Strategy, Ty};

/// Node kinds (`Node::name`) and signal kinds a run may use. `sum` is not in
/// the default: sums of random allocations mostly exceed 1, which the engine
/// rejects.
pub const DEFAULT_KINDS: &[&str] = &[
    "if",
    "vol_target",
    "weights",
    "dual_momentum",
    "cross_sectional",
    "inverse_vol",
    "risk_parity",
    "and",
    "or",
    "not",
    "compare",
    "hysteresis",
    "sma",
    "ema",
    "momentum",
    "vol",
    "drawdown",
    "rsi",
];

const SIGNALS: [(&str, SignalKind); 6] = [
    ("sma", SignalKind::Sma),
    ("ema", SignalKind::Ema),
    ("momentum", SignalKind::Momentum),
    ("vol", SignalKind::Vol),
    ("drawdown", SignalKind::Drawdown),
    ("rsi", SignalKind::Rsi),
];

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrammarConfig {
    pub assets: Vec<String>,
    #[serde(default = "default_kinds")]
    pub kinds: Vec<String>,
    #[serde(default = "default_depth")]
    pub max_depth: usize,
    #[serde(default)]
    pub ranges: Ranges,
}

fn default_kinds() -> Vec<String> {
    DEFAULT_KINDS.iter().map(|s| s.to_string()).collect()
}

fn default_depth() -> usize {
    5
}

/// Inclusive parameter ranges.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ranges {
    /// Signal periods (bars).
    pub period: (usize, usize),
    /// Lookbacks of the ranking, risk and vol-target leaves (bars).
    pub lookback: (usize, usize),
    /// Rebalance drift band.
    pub band: (f64, f64),
}

impl Default for Ranges {
    fn default() -> Self {
        Ranges {
            period: (5, 400),
            lookback: (20, 300),
            band: (0.02, 0.20),
        }
    }
}

impl GrammarConfig {
    pub fn allows(&self, kind: &str) -> bool {
        self.kinds.iter().any(|k| k == kind)
    }

    fn signals(&self) -> Vec<SignalKind> {
        SIGNALS
            .iter()
            .filter(|(name, _)| self.allows(name))
            .map(|(_, k)| *k)
            .collect()
    }

    fn averages(&self) -> Vec<SignalKind> {
        self.signals()
            .into_iter()
            .filter(|k| matches!(k, SignalKind::Sma | SignalKind::Ema))
            .collect()
    }

    /// Whether a Bool subtree fits in `budget` levels.
    fn bool_possible(&self, budget: usize) -> bool {
        budget >= 2
            && ((self.allows("compare") && !self.signals().is_empty())
                || (self.allows("hysteresis") && !self.averages().is_empty()))
    }

    fn alloc_terminals(&self) -> Vec<&'static str> {
        let mut t: Vec<&str> = [
            "weights",
            "dual_momentum",
            "cross_sectional",
            "inverse_vol",
            "risk_parity",
        ]
        .into_iter()
        .filter(|k| self.allows(k))
        .collect();
        if t.is_empty() {
            t.push("weights");
        }
        t
    }
}

fn pick<'a, T>(xs: &'a [T], rng: &mut Rng) -> &'a T {
    &xs[rng.below(xs.len())]
}

pub(crate) fn int_in(lo: usize, hi: usize, rng: &mut Rng) -> usize {
    lo + rng.below(hi - lo + 1)
}

pub(crate) fn float_in(lo: f64, hi: f64, rng: &mut Rng) -> f64 {
    lo + (hi - lo) * rng.uniform()
}

/// The threshold range a constant is compared with for `kind`.
pub fn const_range(kind: SignalKind) -> (f64, f64) {
    match kind {
        SignalKind::Momentum => (-0.2, 0.3),
        SignalKind::Vol => (0.05, 0.5),
        SignalKind::Drawdown => (-0.4, -0.02),
        SignalKind::Rsi => (20.0, 80.0),
        SignalKind::Sma | SignalKind::Ema => (0.0, 0.0),
    }
}

fn signal(kind: SignalKind, asset: &str, period: usize) -> Node {
    Node::Signal {
        signal: kind,
        asset: asset.to_string(),
        period: period.into(),
    }
}

fn price(asset: &str) -> Node {
    Node::Price {
        asset: asset.to_string(),
    }
}

fn random_compare(g: &GrammarConfig, rng: &mut Rng) -> Node {
    let kind = *pick(&g.signals(), rng);
    let a = pick(&g.assets, rng);
    let (lo, hi) = g.ranges.period;
    let p = int_in(lo, hi, rng);
    let op = if rng.uniform() < 0.5 {
        Cmp::Gt
    } else {
        Cmp::Lt
    };
    let (left, right) = match kind {
        SignalKind::Sma | SignalKind::Ema if rng.uniform() < 0.5 => (price(a), signal(kind, a, p)),
        SignalKind::Sma | SignalKind::Ema => {
            let q = int_in(lo, hi, rng);
            (
                signal(kind, a, p.min(q)),
                signal(kind, a, p.max(q).max(p.min(q) + 1)),
            )
        }
        _ => {
            let (clo, chi) = const_range(kind);
            (
                signal(kind, a, p),
                Node::Const {
                    value: float_in(clo, chi, rng).into(),
                },
            )
        }
    };
    Node::Compare {
        op,
        left: Box::new(left),
        right: Box::new(right),
    }
}

fn random_hysteresis(g: &GrammarConfig, rng: &mut Rng) -> Node {
    let kind = *pick(&g.averages(), rng);
    let a = pick(&g.assets, rng);
    let (lo, hi) = g.ranges.period;
    Node::Hysteresis {
        value: Box::new(price(a)),
        level: Box::new(signal(kind, a, int_in(lo, hi, rng))),
        enter: float_in(0.0, 0.05, rng).into(),
        exit: float_in(0.0, 0.05, rng).into(),
    }
}

/// Up to three assets, weights on a 5% grid summing to at most 1; sometimes
/// all cash.
pub fn random_weights(g: &GrammarConfig, rng: &mut Rng) -> Node {
    if rng.uniform() < 0.15 {
        return Node::Weights { mix: Vec::new() };
    }
    let mut pool = g.assets.clone();
    let k = 1 + rng.below(pool.len().min(3));
    let chosen: Vec<String> = (0..k).map(|_| pool.remove(rng.below(pool.len()))).collect();
    let raw: Vec<f64> = chosen.iter().map(|_| 0.05 + rng.uniform()).collect();
    let total = if rng.uniform() < 0.8 {
        1.0
    } else {
        float_in(0.3, 1.0, rng)
    };
    let s: f64 = raw.iter().sum();
    let mix = chosen
        .into_iter()
        .zip(raw)
        .map(|(a, r)| (a, (r / s * total * 20.0 + 1e-9).floor() / 20.0))
        .filter(|(_, w)| *w > 0.0)
        .map(|(a, w)| (a, w.into()))
        .collect();
    Node::Weights { mix }
}

fn universe(g: &GrammarConfig, rng: &mut Rng) -> Vec<String> {
    let k = if g.assets.len() < 2 {
        1
    } else {
        2 + rng.below(g.assets.len() - 1)
    };
    let mut pool = g.assets.clone();
    let mut out: Vec<String> = (0..k).map(|_| pool.remove(rng.below(pool.len()))).collect();
    out.sort_by_key(|a| g.assets.iter().position(|b| b == a));
    out
}

fn random_leaf(kind: &str, g: &GrammarConfig, rng: &mut Rng) -> Node {
    let (lo, hi) = g.ranges.lookback;
    let lookback = int_in(lo, hi, rng);
    match kind {
        "weights" => random_weights(g, rng),
        "dual_momentum" => {
            let universe = universe(g, rng);
            Node::DualMomentum(DualMomentum {
                top_k: 1 + rng.below(universe.len()),
                universe,
                lookback,
                abs_filter: rng.uniform() < 0.5,
                fallback: None,
                every: Every::Monthly,
            })
        }
        "cross_sectional" => {
            let universe = universe(g, rng);
            Node::CrossSectional(CrossSectional {
                top_k: 1 + rng.below(universe.len()),
                universe,
                lookback,
                skip: if rng.uniform() < 0.5 { 0 } else { 21 },
                weighting: if rng.uniform() < 0.5 {
                    Weighting::Equal
                } else {
                    Weighting::InverseVol
                },
                ..CrossSectional::default()
            })
        }
        "inverse_vol" | "risk_parity" => {
            let rw = RiskWeights {
                universe: universe(g, rng),
                lookback,
                every: Every::Monthly,
            };
            if kind == "inverse_vol" {
                Node::InverseVol(rw)
            } else {
                Node::RiskParity(rw)
            }
        }
        k => unreachable!("not a leaf: {k}"),
    }
}

/// A random subtree of type `ty` at most `budget` levels deep; `full` grows
/// every branch to the budget where the grammar allows it.
pub fn random_tree(g: &GrammarConfig, ty: Ty, budget: usize, full: bool, rng: &mut Rng) -> Node {
    match ty {
        Ty::Allocation => random_alloc(g, budget, full, rng),
        Ty::Bool => random_bool(g, budget, full, rng),
        Ty::Number => unreachable!("numbers are generated inside comparisons"),
    }
}

fn random_alloc(g: &GrammarConfig, budget: usize, full: bool, rng: &mut Rng) -> Node {
    let mut inner: Vec<&str> = Vec::new();
    if g.allows("if") && g.bool_possible(budget.saturating_sub(1)) {
        inner.push("if");
    }
    if budget >= 2 {
        inner.extend(["vol_target", "sum"].into_iter().filter(|k| g.allows(k)));
    }
    let terminal = inner.is_empty() || (!full && rng.uniform() < 0.5);
    if terminal {
        return random_leaf(pick(&g.alloc_terminals(), rng), g, rng);
    }
    let sub = |rng: &mut Rng| Box::new(random_alloc(g, budget - 1, full, rng));
    match *pick(&inner, rng) {
        "if" => Node::If {
            cond: Box::new(random_bool(g, budget - 1, full, rng)),
            then: sub(rng),
            otherwise: sub(rng),
        },
        "vol_target" => {
            let (lo, hi) = g.ranges.lookback;
            Node::VolTarget {
                inner: sub(rng),
                target_vol: float_in(0.05, 0.4, rng).into(),
                lookback: int_in(lo, hi, rng).into(),
                max_scale: 1.0,
                step: 0.05,
            }
        }
        _ => Node::Sum {
            items: vec![*sub(rng), *sub(rng)],
        },
    }
}

fn random_bool(g: &GrammarConfig, budget: usize, full: bool, rng: &mut Rng) -> Node {
    let mut atoms: Vec<&str> = Vec::new();
    if g.allows("compare") && !g.signals().is_empty() {
        atoms.push("compare");
    }
    if g.allows("hysteresis") && !g.averages().is_empty() {
        atoms.push("hysteresis");
    }
    let inner: Vec<&str> = if g.bool_possible(budget.saturating_sub(1)) {
        ["and", "or", "not"]
            .into_iter()
            .filter(|k| g.allows(k))
            .collect()
    } else {
        Vec::new()
    };
    if inner.is_empty() || (!full && rng.uniform() < 0.6) {
        return match *pick(&atoms, rng) {
            "compare" => random_compare(g, rng),
            _ => random_hysteresis(g, rng),
        };
    }
    let sub = |rng: &mut Rng| random_bool(g, budget - 1, full, rng);
    match *pick(&inner, rng) {
        "and" => Node::And {
            items: vec![sub(rng), sub(rng)],
        },
        "or" => Node::Or {
            items: vec![sub(rng), sub(rng)],
        },
        _ => Node::Not {
            item: Box::new(sub(rng)),
        },
    }
}

/// A random rebalance rule: 2% target-change threshold, a drift band.
pub fn random_rebalance(g: &GrammarConfig, rng: &mut Rng) -> RebalanceRule {
    RebalanceRule {
        threshold: 0.02,
        band: Some(float_in(g.ranges.band.0, g.ranges.band.1, rng)),
        every: None,
    }
}

/// Ramped half-and-half: a random depth in 1..=max_depth, grow or full.
pub fn random_strategy(g: &GrammarConfig, rng: &mut Rng) -> Strategy {
    let depth = 1 + rng.below(g.max_depth.max(1));
    let full = rng.uniform() < 0.5;
    Strategy {
        root: random_alloc(g, depth, full, rng),
        rebalance: random_rebalance(g, rng),
    }
}

/// Every node kind and signal allowed, every asset in the grammar, depth
/// within `max_depth`.
pub fn within(s: &Strategy, g: &GrammarConfig) -> bool {
    node_within(&s.root, g) && s.root.depth() <= g.max_depth
}

/// Every node kind and signal of the subtree allowed, every asset in the
/// grammar (an `open` node is not a kind of the grammar).
pub fn node_within(n: &Node, g: &GrammarConfig) -> bool {
    let asset_ok = |a: &String| g.assets.contains(a);
    let here = match n {
        Node::Price { asset } => asset_ok(asset),
        Node::Const { .. } => true,
        Node::Signal { signal, asset, .. } => {
            asset_ok(asset)
                && SIGNALS
                    .iter()
                    .any(|(name, k)| k == signal && g.allows(name))
        }
        Node::Weights { mix } => g.allows("weights") && mix.iter().all(|(a, _)| asset_ok(a)),
        Node::DualMomentum(s) => g.allows(n.name()) && s.universe.iter().all(asset_ok),
        Node::CrossSectional(s) => g.allows(n.name()) && s.universe.iter().all(asset_ok),
        Node::InverseVol(s) | Node::RiskParity(s) => {
            g.allows(n.name()) && s.universe.iter().all(asset_ok)
        }
        _ => g.allows(n.name()),
    };
    here && n.children().iter().all(|c| node_within(c, g))
}
