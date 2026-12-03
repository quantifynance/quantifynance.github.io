//! Typed mutation and crossover inside a template's open parts. Positions
//! are the Bool and Allocation nodes that fill an open node; comparisons and
//! latches are atoms whose numbers only change by parameter steps.
//! The template's fixed part never changes; its open numbers move within
//! their ranges. Without a template the whole tree is one open allocation.
//!
//! The numbers a search may move (`Number`) are the template's open numbers,
//! every number inside a fill (grammar ranges) and, without a template, the
//! rebalance band. A tree with its numbers blanked is its shape
//! (`Template::shape`); trees of one shape differ only in those numbers.

use quantifynance_core::engine::RebalanceRule;
use quantifynance_core::rng::Rng;
use quantifynance_core::tree::{Node, Param, ParamMut, Strategy, Ty};

use super::grammar::{
    const_range, float_in, int_in, node_within, random_rebalance, random_tree, GrammarConfig,
};

type Path = Vec<usize>;

/// Step of a parameter perturbation as a share of the range, before the
/// search shrinks it.
pub const SIGMA: f64 = 0.2;
/// BLX-alpha of the blend crossover of two parents of one shape.
const BLEND_ALPHA: f64 = 0.25;

fn is_atom(n: &Node) -> bool {
    matches!(n, Node::Compare { .. } | Node::Hysteresis { .. })
}

/// Paths of all Bool and Allocation nodes below `n` (prefixed by `path`),
/// `n` first.
fn positions(n: &Node, path: &mut Path, out: &mut Vec<(Path, Ty)>) {
    out.push((path.clone(), n.ty()));
    if is_atom(n) {
        return;
    }
    for (i, c) in n.children().into_iter().enumerate() {
        if c.ty() != Ty::Number {
            path.push(i);
            positions(c, path, out);
            path.pop();
        }
    }
}

fn get<'a>(n: &'a Node, path: &[usize]) -> &'a Node {
    path.iter().fold(n, |n, &i| n.children()[i])
}

fn get_mut<'a>(n: &'a mut Node, path: &[usize]) -> &'a mut Node {
    match path.split_first() {
        None => n,
        Some((&i, rest)) => get_mut(n.children_mut().swap_remove(i), rest),
    }
}

fn scale(p: usize, (lo, hi): (usize, usize), rng: &mut Rng) -> usize {
    let f = (0.8 * (rng.uniform() - 0.5)).exp();
    ((p as f64 * f).round() as usize).clamp(lo, hi.max(lo))
}

fn is_leaf(n: &Node) -> bool {
    matches!(
        n,
        Node::DualMomentum(_) | Node::CrossSectional(_) | Node::InverseVol(_) | Node::RiskParity(_)
    )
}

/// Perturb a ranking or risk leaf's lookback and top k (they are not
/// `Number`s: they belong to the tree's shape).
fn perturb_leaf(n: &mut Node, g: &GrammarConfig, rng: &mut Rng) {
    let lookback = g.ranges.lookback;
    match n {
        Node::DualMomentum(s) => {
            s.lookback = scale(s.lookback, lookback, rng);
            s.top_k = 1 + rng.below(s.universe.len());
        }
        Node::CrossSectional(s) => {
            s.lookback = scale(s.lookback, lookback, rng);
            s.top_k = 1 + rng.below(s.universe.len());
        }
        Node::InverseVol(s) | Node::RiskParity(s) => s.lookback = scale(s.lookback, lookback, rng),
        _ => {}
    }
}

/// `Number::index` of the rebalance band.
pub const BAND: usize = usize::MAX;

/// A number of a tree the search may move: a field of the node at `path`
/// (`index` into its `params_mut`, or `BAND`), its range, and whether it is
/// an integer or a weight.
#[derive(Clone, Debug, PartialEq)]
pub struct Number {
    pub path: Vec<usize>,
    pub index: usize,
    pub lo: f64,
    pub hi: f64,
    pub int: bool,
    pub weight: bool,
    /// Inside an open node's fill (not an open number of the template).
    pub fill: bool,
}

impl Number {
    /// The node path and field, e.g. "0.1:0", or "band".
    pub fn id(&self) -> String {
        if self.index == BAND {
            return "band".into();
        }
        let p: Vec<String> = self.path.iter().map(|i| i.to_string()).collect();
        format!("{}:{}", p.join("."), self.index)
    }

    /// `v` in [0, 1] over the range (0 for an empty range).
    pub fn norm(&self, v: f64) -> f64 {
        if self.hi > self.lo {
            ((v - self.lo) / (self.hi - self.lo)).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    pub fn denorm(&self, x: f64) -> f64 {
        let v = self.lo + x.clamp(0.0, 1.0) * (self.hi - self.lo);
        if self.int {
            v.round().clamp(self.lo, self.hi)
        } else {
            v.clamp(self.lo, self.hi)
        }
    }
}

impl Number {
    /// What the number is in `s`, e.g. "sma period of world", "weight gold".
    pub fn name(&self, s: &Strategy) -> String {
        if self.index == BAND {
            return "rebalance band".into();
        }
        let signal = |n: &Node| match n {
            Node::Signal { signal, asset, .. } => {
                Some(format!("{signal:?} of {asset}").to_lowercase())
            }
            _ => None,
        };
        match get(&s.root, &self.path) {
            Node::Signal { signal, asset, .. } => {
                format!("{signal:?} period of {asset}").to_lowercase()
            }
            Node::Const { .. } => {
                let parent = &self.path[..self.path.len().saturating_sub(1)];
                match get(&s.root, parent) {
                    Node::Compare { left, .. } => match signal(left) {
                        Some(x) => format!("threshold of {x}"),
                        None => "threshold".into(),
                    },
                    _ => "constant".into(),
                }
            }
            Node::Hysteresis { .. } => {
                ["band above (enter)", "band below (exit)"][self.index].into()
            }
            Node::Weights { mix } => format!("weight {}", mix[self.index].0),
            Node::VolTarget { .. } => ["vol target", "vol lookback"][self.index].into(),
            n => n.name().into(),
        }
    }
}

fn param_value(n: &Node, index: usize) -> f64 {
    match n {
        Node::Signal { period, .. } => period.get() as f64,
        Node::Const { value } => value.get(),
        Node::Hysteresis { enter, exit, .. } => [enter, exit][index].get(),
        Node::Weights { mix } => mix[index].1.get(),
        Node::VolTarget {
            target_vol,
            lookback,
            ..
        } => [target_vol.get(), lookback.get() as f64][index],
        _ => f64::NAN,
    }
}

/// The numbers of a fill below `n`, with the grammar's ranges; `hint` is the
/// threshold range of a constant compared with a signal.
fn fill_numbers(
    n: &Node,
    path: &mut Path,
    g: &GrammarConfig,
    hint: Option<(f64, f64)>,
    out: &mut Vec<Number>,
) {
    let mut push = |index: usize, (lo, hi): (f64, f64), int: bool, weight: bool| {
        out.push(Number {
            path: path.clone(),
            index,
            lo,
            hi,
            int,
            weight,
            fill: true,
        })
    };
    let period = (g.ranges.period.0 as f64, g.ranges.period.1 as f64);
    match n {
        Node::Signal { .. } => push(0, period, true, false),
        Node::Const { .. } => {
            if let Some(r) = hint.filter(|(lo, hi)| hi > lo) {
                push(0, r, false, false)
            }
        }
        Node::Hysteresis { .. } => {
            push(0, (0.0, 0.05), false, false);
            push(1, (0.0, 0.05), false, false);
        }
        Node::Weights { mix } => (0..mix.len()).for_each(|i| push(i, (0.0, 1.0), false, true)),
        Node::VolTarget { .. } => {
            push(0, (0.05, 0.4), false, false);
            let lb = g.ranges.lookback;
            push(1, (lb.0 as f64, lb.1 as f64), true, false);
        }
        _ => {}
    }
    let hint = match n {
        Node::Compare { left, .. } => match left.as_ref() {
            Node::Signal { signal, .. } => Some(const_range(*signal)),
            _ => None,
        },
        _ => None,
    };
    for (i, c) in n.children().into_iter().enumerate() {
        path.push(i);
        fill_numbers(c, path, g, hint, out);
        path.pop();
    }
}

/// Write `v` into the number's field (no checks).
fn write(s: &mut Strategy, num: &Number, v: f64) {
    if num.index == BAND {
        s.rebalance.band = Some(v);
        return;
    }
    match get_mut(&mut s.root, &num.path)
        .params_mut()
        .swap_remove(num.index)
    {
        ParamMut::Int(p) => *p = (v.round().max(0.0) as usize).into(),
        ParamMut::Float(p) => *p = v.into(),
    }
}

fn read(s: &Strategy, num: &Number) -> f64 {
    if num.index == BAND {
        return s.rebalance.band.unwrap_or(f64::NAN);
    }
    param_value(get(&s.root, &num.path), num.index)
}

/// Scale the weight numbers of each weights node down so the node's mix sums
/// to at most 1 (the engine rejects more).
fn cap_weights(s: &mut Strategy, nums: &[Number]) {
    let mut paths: Vec<&Path> = nums.iter().filter(|n| n.weight).map(|n| &n.path).collect();
    paths.dedup();
    for path in paths {
        let open: Vec<usize> = nums
            .iter()
            .filter(|n| n.weight && &n.path == path)
            .map(|n| n.index)
            .collect();
        let Node::Weights { mix } = get_mut(&mut s.root, path) else {
            continue;
        };
        let (mut fixed, mut moved) = (0.0, 0.0);
        for (i, (_, w)) in mix.iter().enumerate() {
            if open.contains(&i) {
                moved += w.get();
            } else {
                fixed += w.get();
            }
        }
        if fixed + moved > 1.0 && moved > 0.0 {
            let f = ((1.0 - fixed) / moved).max(0.0);
            for &i in &open {
                mix[i].1 = (mix[i].1.get() * f).into();
            }
        }
    }
}

/// An open node of the template: where its fill sits, its type and depth.
#[derive(Clone, Debug)]
struct Slot {
    path: Path,
    ty: Ty,
    depth: usize,
}

/// What the GP may change in a tree: the fills of the open nodes and the
/// open numbers of a template, plus the rebalance rule when there is no
/// template. The trees it makes are closed; their fixed part is the
/// template's, so a template path leads to the same node in each of them.
#[derive(Clone, Debug)]
pub struct Template {
    skeleton: Strategy,
    slots: Vec<Slot>,
    /// The open numbers (`fill` false).
    numbers: Vec<Number>,
    free_rebalance: bool,
}

impl Template {
    /// No template: the whole tree and its rebalance rule are open.
    pub fn free(g: &GrammarConfig) -> Template {
        Template {
            skeleton: Strategy {
                root: Node::Open {
                    ty: Ty::Allocation,
                    default: None,
                    max_depth: None,
                },
                rebalance: RebalanceRule::default(),
            },
            slots: vec![Slot {
                path: Vec::new(),
                ty: Ty::Allocation,
                depth: g.max_depth,
            }],
            numbers: Vec::new(),
            free_rebalance: true,
        }
    }

    /// An open node's depth defaults to the grammar's `max_depth` minus its
    /// own depth in the template. An open node of type number is refused:
    /// the grammar builds numbers only inside comparison templates.
    pub fn new(t: &Strategy, g: &GrammarConfig) -> Result<Template, String> {
        fn walk(
            n: &mut Node,
            path: &mut Path,
            g: &GrammarConfig,
            out: &mut Template,
        ) -> Result<(), String> {
            if let Node::Open { ty, max_depth, .. } = n {
                let depth = max_depth.unwrap_or(g.max_depth.saturating_sub(path.len()));
                let min = match ty {
                    Ty::Allocation => 1,
                    Ty::Bool => 2,
                    Ty::Number => {
                        return Err("the GP cannot fill an open number node; \
                                    open the number field or the whole condition instead"
                            .into())
                    }
                };
                if depth < min {
                    return Err(format!(
                        "an open {ty:?} node needs max_depth >= {min}, has {depth}"
                    ));
                }
                out.slots.push(Slot {
                    path: path.clone(),
                    ty: *ty,
                    depth,
                });
                return Ok(());
            }
            let weight = matches!(n, Node::Weights { .. });
            for (index, p) in n.params_mut().into_iter().enumerate() {
                let (lo, hi, int) = match p {
                    ParamMut::Int(p @ Param::Open(_)) => {
                        p.check("open number", |_| true)?;
                        let (lo, hi) = p.bounds();
                        (lo as f64, hi as f64, true)
                    }
                    ParamMut::Float(p @ Param::Open(_)) => {
                        p.check("open number", f64::is_finite)?;
                        let (lo, hi) = p.bounds();
                        (lo, hi, false)
                    }
                    _ => continue,
                };
                out.numbers.push(Number {
                    path: path.clone(),
                    index,
                    lo,
                    hi,
                    int,
                    weight,
                    fill: false,
                });
            }
            for (i, c) in n.children_mut().into_iter().enumerate() {
                path.push(i);
                walk(c, path, g, out)?;
                path.pop();
            }
            Ok(())
        }
        if t.root.ty() != Ty::Allocation {
            return Err("the template's root must be an allocation".into());
        }
        let mut out = Template {
            skeleton: t.clone(),
            slots: Vec::new(),
            numbers: Vec::new(),
            free_rebalance: false,
        };
        walk(&mut t.root.clone(), &mut Vec::new(), g, &mut out)?;
        Ok(out)
    }

    /// Whether the template has open nodes (else only numbers are open and
    /// every tree it makes has the template's shape).
    pub fn has_slots(&self) -> bool {
        !self.slots.is_empty()
    }

    /// The template with every open number fixed at its value (midpoint if
    /// none): the one shape of a template without open nodes.
    pub fn closed(&self) -> Strategy {
        let mut s = self.skeleton.clone();
        for num in &self.numbers {
            let v = match get_mut(&mut s.root, &num.path)
                .params_mut()
                .swap_remove(num.index)
            {
                ParamMut::Int(p) => p.get() as f64,
                ParamMut::Float(p) => p.get(),
            };
            write(&mut s, num, v);
        }
        s
    }

    /// The numbers of `s` (a tree this template made) the search may move:
    /// open numbers, then the fills' numbers slot by slot, then the band.
    pub fn numbers(&self, s: &Strategy, g: &GrammarConfig) -> Vec<Number> {
        let mut out = self.numbers.clone();
        for slot in &self.slots {
            fill_numbers(
                get(&s.root, &slot.path),
                &mut slot.path.clone(),
                g,
                None,
                &mut out,
            );
        }
        if self.free_rebalance && s.rebalance.band.is_some() {
            let (lo, hi) = g.ranges.band;
            out.push(Number {
                path: Vec::new(),
                index: BAND,
                lo,
                hi,
                int: false,
                weight: false,
                fill: true,
            });
        }
        out
    }

    /// Whether every number of `nums` (another tree's) has a place in `s`:
    /// `values`, `shape` and `with_values` would index out of a tree that
    /// does not fit.
    pub fn fits(s: &Strategy, nums: &[Number]) -> bool {
        nums.iter().all(|n| {
            if n.index == BAND {
                return s.rebalance.band.is_some();
            }
            let mut node = &s.root;
            for &i in &n.path {
                match node.children().get(i) {
                    Some(c) => node = c,
                    None => return false,
                }
            }
            node.clone().params_mut().len() > n.index
        })
    }

    pub fn values(s: &Strategy, nums: &[Number]) -> Vec<f64> {
        nums.iter().map(|n| read(s, n)).collect()
    }

    /// `s` with its numbers set to `values` (rounded, clamped to the ranges,
    /// each weights node's mix capped at a sum of 1).
    pub fn with_values(s: &Strategy, nums: &[Number], values: &[f64]) -> Strategy {
        let mut c = s.clone();
        for (n, v) in nums.iter().zip(values) {
            let v = if n.int { v.round() } else { *v };
            write(&mut c, n, v.clamp(n.lo, n.hi));
        }
        cap_weights(&mut c, nums);
        c
    }

    /// The tree with its numbers blanked: equal for trees that differ only
    /// in the numbers the search moves.
    pub fn shape(s: &Strategy, nums: &[Number]) -> String {
        let mut c = s.clone();
        for n in nums {
            write(&mut c, n, 0.0);
        }
        format!("{c:?}")
    }

    /// The template with random numbers in their ranges and random fills
    /// (ramped half-and-half: a random depth up to the slot's, grow or full).
    pub fn random(&self, g: &GrammarConfig, rng: &mut Rng) -> Strategy {
        let mut s = self.skeleton.clone();
        for num in &self.numbers {
            let v = if num.int {
                int_in(num.lo as usize, num.hi as usize, rng) as f64
            } else {
                float_in(num.lo, num.hi, rng)
            };
            write(&mut s, num, v);
        }
        for slot in &self.slots {
            let lo = if slot.ty == Ty::Bool { 2 } else { 1 };
            let depth = lo + rng.below(slot.depth.max(lo) - lo + 1);
            let full = rng.uniform() < 0.5;
            *get_mut(&mut s.root, &slot.path) = random_tree(g, slot.ty, depth, full, rng);
        }
        if self.free_rebalance {
            s.rebalance = random_rebalance(g, rng);
        }
        s
    }

    /// Each fill within the grammar and its slot's depth.
    pub fn within(&self, s: &Strategy, g: &GrammarConfig) -> bool {
        self.slots.iter().all(|slot| {
            let n = get(&s.root, &slot.path);
            node_within(n, g) && n.depth() <= slot.depth
        })
    }

    /// (slot, path, type) of the Bool and Allocation nodes in the fills.
    fn positions(&self, s: &Strategy) -> Vec<(usize, Path, Ty)> {
        let mut out = Vec::new();
        for (k, slot) in self.slots.iter().enumerate() {
            let mut pos = Vec::new();
            positions(get(&s.root, &slot.path), &mut slot.path.clone(), &mut pos);
            out.extend(pos.into_iter().map(|(p, t)| (k, p, t)));
        }
        out
    }

    fn subtree(&self, s: &mut Strategy, g: &GrammarConfig, rng: &mut Rng) {
        let pos = self.positions(s);
        if pos.is_empty() {
            return;
        }
        let (k, path, ty) = &pos[rng.below(pos.len())];
        let slot = &self.slots[*k];
        let budget = slot.depth.saturating_sub(path.len() - slot.path.len());
        *get_mut(&mut s.root, path) = random_tree(g, *ty, budget, false, rng);
    }

    /// One number moves by up to `sigma` of its range (a fill's weight moves
    /// and the node's other weights rescale to keep the sum), or a ranking
    /// leaf's lookback changes.
    fn param(&self, s: &mut Strategy, g: &GrammarConfig, sigma: f64, rng: &mut Rng) {
        let nums = self.numbers(s, g);
        let leaves: Vec<Path> = self
            .positions(s)
            .into_iter()
            .map(|(_, p, _)| p)
            .filter(|p| is_leaf(get(&s.root, p)))
            .collect();
        let n = nums.len() + leaves.len();
        if n == 0 {
            if self.free_rebalance {
                s.rebalance = random_rebalance(g, rng);
            }
            return;
        }
        let i = rng.below(n);
        let Some(num) = nums.get(i) else {
            return perturb_leaf(get_mut(&mut s.root, &leaves[i - nums.len()]), g, rng);
        };
        let old = read(s, num);
        let mut v =
            (old + sigma * (num.hi - num.lo) * (2.0 * rng.uniform() - 1.0)).clamp(num.lo, num.hi);
        if num.int {
            v = v.round();
        }
        write(s, num, v);
        if num.weight && num.fill {
            if let Node::Weights { mix } = get_mut(&mut s.root, &num.path) {
                // the mix's sum before the step, and that of the others
                let total: f64 = mix.iter().map(|(_, w)| w.get()).sum::<f64>() - v + old;
                let others = total - old;
                if others > 1e-12 {
                    let f = ((total - v) / others).max(0.0);
                    for (j, (_, w)) in mix.iter_mut().enumerate() {
                        if j != num.index {
                            *w = (w.get() * f).into();
                        }
                    }
                }
            }
        }
        cap_weights(s, &nums);
    }

    /// A node below a fill's root, of the slot's type, becomes the fill.
    fn hoist(&self, s: &mut Strategy, rng: &mut Rng) {
        let below: Vec<(usize, Path)> = self
            .positions(s)
            .into_iter()
            .filter(|(k, p, t)| p.len() > self.slots[*k].path.len() && *t == self.slots[*k].ty)
            .map(|(k, p, _)| (k, p))
            .collect();
        if !below.is_empty() {
            let (k, p) = &below[rng.below(below.len())];
            let sub = get(&s.root, p).clone();
            *get_mut(&mut s.root, &self.slots[*k].path) = sub;
        }
    }

    /// An inner node of a fill becomes a terminal of its type.
    fn shrink(&self, s: &mut Strategy, g: &GrammarConfig, rng: &mut Rng) {
        let inner: Vec<(Path, Ty)> = self
            .positions(s)
            .into_iter()
            .filter(|(_, p, _)| {
                let n = get(&s.root, p);
                !is_atom(n) && n.children().iter().any(|c| c.ty() != Ty::Number)
            })
            .map(|(_, p, t)| (p, t))
            .collect();
        if let Some((path, ty)) = (!inner.is_empty()).then(|| &inner[rng.below(inner.len())]) {
            let budget = if *ty == Ty::Bool { 2 } else { 1 };
            *get_mut(&mut s.root, path) = random_tree(g, *ty, budget, false, rng);
        }
    }

    /// `mutate_with` at the initial step `SIGMA`.
    pub fn mutate(&self, s: &Strategy, g: &GrammarConfig, rng: &mut Rng) -> Strategy {
        self.mutate_with(s, g, SIGMA, rng)
    }

    /// One of subtree replacement, parameter step (up to `sigma` of the
    /// range), hoist, shrink; the result stays within the grammar (the
    /// parent is returned after 10 misses).
    pub fn mutate_with(
        &self,
        s: &Strategy,
        g: &GrammarConfig,
        sigma: f64,
        rng: &mut Rng,
    ) -> Strategy {
        for _ in 0..10 {
            let mut c = s.clone();
            let u = rng.uniform();
            if u < 0.35 {
                self.subtree(&mut c, g, rng);
            } else if u < 0.75 {
                self.param(&mut c, g, sigma, rng);
            } else if u < 0.85 {
                self.hoist(&mut c, rng);
            } else {
                self.shrink(&mut c, g, rng);
            }
            if c != *s && self.within(&c, g) {
                return c;
            }
        }
        s.clone()
    }

    /// Parents of one shape blend their numbers (BLX-alpha, clamped to the
    /// ranges); others swap two subtrees of the same type from the same
    /// slot, and come back unchanged if no swap within the depth limit is
    /// found in 10 tries.
    pub fn crossover(
        &self,
        a: &Strategy,
        b: &Strategy,
        g: &GrammarConfig,
        rng: &mut Rng,
    ) -> (Strategy, Strategy) {
        let na = self.numbers(a, g);
        if !na.is_empty()
            && a != b
            && na == self.numbers(b, g)
            && Self::shape(a, &na) == Self::shape(b, &na)
        {
            return (blend(a, b, &na, rng), blend(b, a, &na, rng));
        }
        let (pa, pb) = (self.positions(a), self.positions(b));
        if pa.is_empty() {
            return (a.clone(), b.clone());
        }
        for _ in 0..10 {
            let (k, path_a, ty) = &pa[rng.below(pa.len())];
            let same: Vec<&Path> = pb
                .iter()
                .filter(|(j, _, t)| j == k && t == ty)
                .map(|(_, p, _)| p)
                .collect();
            if same.is_empty() {
                continue;
            }
            let path_b = same[rng.below(same.len())];
            let (mut ca, mut cb) = (a.clone(), b.clone());
            *get_mut(&mut ca.root, path_a) = get(&b.root, path_b).clone();
            *get_mut(&mut cb.root, path_b) = get(&a.root, path_a).clone();
            if self.within(&ca, g) && self.within(&cb, g) {
                return (ca, cb);
            }
        }
        (a.clone(), b.clone())
    }
}

/// `a` with each number drawn from the BLX-alpha interval of `a`'s and `b`'s.
fn blend(a: &Strategy, b: &Strategy, nums: &[Number], rng: &mut Rng) -> Strategy {
    let values: Vec<f64> = nums
        .iter()
        .map(|n| {
            let (x, y) = (read(a, n), read(b, n));
            let d = (x - y).abs();
            float_in(x.min(y) - BLEND_ALPHA * d, x.max(y) + BLEND_ALPHA * d, rng)
        })
        .collect();
    Template::with_values(a, nums, &values)
}

/// `Template::mutate` without a template.
pub fn mutate(s: &Strategy, g: &GrammarConfig, rng: &mut Rng) -> Strategy {
    Template::free(g).mutate(s, g, rng)
}

/// `Template::crossover` without a template.
pub fn crossover(
    a: &Strategy,
    b: &Strategy,
    g: &GrammarConfig,
    rng: &mut Rng,
) -> (Strategy, Strategy) {
    Template::free(g).crossover(a, b, g, rng)
}
