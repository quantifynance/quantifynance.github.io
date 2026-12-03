//! Plateaus instead of winners: an archive of every evaluated tree, the
//! robust score (mean score of a tree's neighbours of the same shape) and
//! regions (connected sets of trees whose robust score is close to the best).
//!
//! Numbers are normalised to [0, 1] by their range; neighbours are points of
//! the same shape within `radius` in the max-norm, the point itself
//! included. The neighbour sums (of the score, its square and every training
//! member's score) are kept up to date on every insert, so a robust score,
//! overall or per member, costs nothing to read.

use std::collections::HashMap;

use serde::Deserialize;

use quantifynance_core::tree::Strategy;

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RobustSpec {
    /// Neighbourhood radius, a share of each number's range (max-norm);
    /// None: per shape, see `auto_radius`.
    pub radius: Option<f64>,
    /// Neighbours (the point included) a robust score should rest on; the
    /// search asks for jittered copies of points with fewer.
    pub neighbours: usize,
    /// How far below the best robust score a region reaches; None: the
    /// larger of 0.5 pp (CAGR; else 5 % of the archive's spread of scores)
    /// and the shape's noise (`Archive::noise`).
    pub delta: Option<f64>,
}

impl Default for RobustSpec {
    fn default() -> Self {
        RobustSpec {
            radius: None,
            neighbours: 5,
            delta: None,
        }
    }
}

/// The radius that leaves about `k` neighbours per point when `budget`
/// points fall evenly on `d` numbers (the box of side 2r holds a share
/// (2r)^d), at least 0.1: 0.1 for up to 3 numbers, 0.19 for 6 at 1500.
pub fn auto_radius(d: usize, k: usize, budget: usize) -> f64 {
    if d == 0 || k == 0 || budget == 0 {
        return 0.1;
    }
    let share = k as f64 / budget.max(k) as f64;
    (0.5 * share.powf(1.0 / d as f64)).clamp(0.1, 0.5)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Point {
    pub shape: usize,
    pub strategy: Strategy,
    /// The numbers, in the shape's order, and normalised.
    pub values: Vec<f64>,
    pub norm: Vec<f64>,
    pub score: f64,
    pub dd: f64,
    pub sharpe: f64,
    /// Scores per training member (history first, then resampled).
    pub members: Vec<f64>,
    /// Sums over the neighbours: score, squared score, per member score
    /// and squared score; and their count.
    sum: f64,
    sum2: f64,
    msum: Vec<f64>,
    msum2: Vec<f64>,
    count: usize,
}

impl Point {
    pub fn robust(&self) -> f64 {
        self.sum / self.count as f64
    }

    pub fn neighbours(&self) -> usize {
        self.count
    }

    /// The neighbourhood mean of training member `m`'s score (NaN if the
    /// point has no such member).
    pub fn robust_member(&self, m: usize) -> f64 {
        self.msum.get(m).map_or(f64::NAN, |v| v / self.count as f64)
    }

    /// Standard deviation of the neighbours' scores (overall, or of member
    /// `m`); None below two neighbours.
    fn spread(&self, m: Option<usize>) -> Option<f64> {
        if self.count < 2 {
            return None;
        }
        let (s, s2) = match m {
            None => (self.sum, self.sum2),
            Some(m) => (*self.msum.get(m)?, *self.msum2.get(m)?),
        };
        let n = self.count as f64;
        Some(((s2 - s * s / n) / (n - 1.0)).max(0.0).sqrt())
    }
}

fn add(acc: &mut [f64], xs: &[f64], sq: bool) {
    for (a, x) in acc.iter_mut().zip(xs) {
        *a += if sq { x * x } else { *x };
    }
}

fn dist(a: &[f64], b: &[f64]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(x, y)| (x - y).abs())
        .fold(0.0, f64::max)
}

/// A connected set of points whose robust score is within `delta` of the
/// best of their shape.
#[derive(Clone, Debug, PartialEq)]
pub struct Component {
    /// Archive indices.
    pub members: Vec<usize>,
    /// Per number, the smallest and largest value among the members.
    pub lo: Vec<f64>,
    pub hi: Vec<f64>,
    /// The medoid (archive index): least summed distance to the others.
    pub centre: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Archive {
    /// A radius for every shape; None: `auto_radius` per shape.
    fixed: Option<f64>,
    k: usize,
    budget: usize,
    radii: Vec<f64>,
    points: Vec<Point>,
    shapes: Vec<String>,
    by_shape: Vec<Vec<usize>>,
    shape_index: HashMap<String, usize>,
}

impl Archive {
    /// One radius for every shape.
    pub fn new(radius: f64) -> Archive {
        Archive {
            fixed: Some(radius),
            ..Archive::default()
        }
    }

    /// `spec.radius`, or per shape `auto_radius` for `budget` trials.
    pub fn with(spec: &RobustSpec, budget: usize) -> Archive {
        Archive {
            fixed: spec.radius,
            k: spec.neighbours,
            budget,
            ..Archive::default()
        }
    }

    /// The neighbourhood radius of the shape's points.
    pub fn radius(&self, shape: usize) -> f64 {
        self.radii[shape]
    }

    pub fn points(&self) -> &[Point] {
        &self.points
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    pub fn shape_key(&self, shape: usize) -> &str {
        &self.shapes[shape]
    }

    pub fn shape_id(&self, key: &str) -> Option<usize> {
        self.shape_index.get(key).copied()
    }

    pub fn n_shapes(&self) -> usize {
        self.shapes.len()
    }

    /// Archive indices of the shape's points.
    pub fn of_shape(&self, shape: usize) -> &[usize] {
        &self.by_shape[shape]
    }

    /// Adds a point and updates every neighbour's robust score; returns its
    /// index.
    #[allow(clippy::too_many_arguments)]
    pub fn push(
        &mut self,
        shape: &str,
        strategy: Strategy,
        values: Vec<f64>,
        norm: Vec<f64>,
        score: f64,
        dd: f64,
        sharpe: f64,
        members: Vec<f64>,
    ) -> usize {
        let s = match self.shape_index.get(shape) {
            Some(&s) => s,
            None => {
                self.shapes.push(shape.to_string());
                self.by_shape.push(Vec::new());
                self.radii.push(
                    self.fixed
                        .unwrap_or_else(|| auto_radius(norm.len(), self.k, self.budget)),
                );
                self.shape_index
                    .insert(shape.to_string(), self.shapes.len() - 1);
                self.shapes.len() - 1
            }
        };
        let i = self.points.len();
        let r = self.radii[s];
        let (mut sum, mut sum2, mut count) = (score, score * score, 1);
        let mut msum = members.clone();
        let mut msum2: Vec<f64> = members.iter().map(|x| x * x).collect();
        for &j in &self.by_shape[s] {
            let q = &mut self.points[j];
            if dist(&q.norm, &norm) <= r {
                q.sum += score;
                q.sum2 += score * score;
                add(&mut q.msum, &members, false);
                add(&mut q.msum2, &members, true);
                q.count += 1;
                sum += q.score;
                sum2 += q.score * q.score;
                add(&mut msum, &q.members, false);
                add(&mut msum2, &q.members, true);
                count += 1;
            }
        }
        self.points.push(Point {
            shape: s,
            strategy,
            values,
            norm,
            score,
            dd,
            sharpe,
            members,
            sum,
            sum2,
            msum,
            msum2,
            count,
        });
        self.by_shape[s].push(i);
        i
    }

    /// The shape's best robust score among points with at least `k`
    /// neighbours (all points if none has).
    fn eligible(&self, shape: usize, k: usize) -> Vec<usize> {
        let pts = &self.by_shape[shape];
        let dense: Vec<usize> = pts
            .iter()
            .copied()
            .filter(|&i| self.points[i].count >= k)
            .collect();
        if dense.is_empty() {
            pts.clone()
        } else {
            dense
        }
    }

    /// The shape's best robust score (see `regions` for which points count).
    pub fn best_robust(&self, shape: usize, k: usize) -> f64 {
        self.eligible(shape, k)
            .iter()
            .map(|&i| self.points[i].robust())
            .fold(f64::NEG_INFINITY, f64::max)
    }

    /// The shape's points within the radius of `norm` (a place that need
    /// not be a point): their archive indices.
    pub fn around(&self, shape: usize, norm: &[f64]) -> Vec<usize> {
        let r = self.radii[shape];
        self.by_shape[shape]
            .iter()
            .copied()
            .filter(|&i| dist(&self.points[i].norm, norm) <= r)
            .collect()
    }

    /// Max-norm distance between two places of a shape.
    pub fn dist(a: &[f64], b: &[f64]) -> f64 {
        dist(a, b)
    }

    /// The shape's best neighbourhood mean of member `m` (as `best_robust`).
    pub fn best_member(&self, shape: usize, k: usize, m: usize) -> f64 {
        self.eligible(shape, k)
            .iter()
            .map(|&i| self.points[i].robust_member(m))
            .filter(|v| v.is_finite())
            .fold(f64::NEG_INFINITY, f64::max)
    }

    /// How far the most even point of the shape misses every era: the
    /// least, over points with at least `k` neighbours, of the largest
    /// (era best - depth - the point's neighbourhood mean of that era); 0 or
    /// less when some point is within depth of every era's best.
    pub fn era_slack(&self, shape: usize, k: usize, eras: &[(usize, f64)]) -> f64 {
        let best: Vec<f64> = eras
            .iter()
            .map(|&(m, _)| self.best_member(shape, k, m))
            .collect();
        self.eligible(shape, k)
            .iter()
            .map(|&i| {
                eras.iter()
                    .zip(&best)
                    .map(|(&(m, d), b)| b - d - self.points[i].robust_member(m))
                    .fold(f64::NEG_INFINITY, f64::max)
            })
            .filter(|v| v.is_finite())
            .fold(f64::INFINITY, f64::min)
    }

    /// The shape's noise: the median, over its points with at least `k`
    /// neighbours, of the spread of the neighbours' scores (overall, or of
    /// member `m`). On a plateau that spread is noise; slopes inflate it,
    /// the median damps that. 0 with too few neighbours.
    pub fn noise(&self, shape: usize, k: usize, m: Option<usize>) -> f64 {
        let mut sd: Vec<f64> = self.by_shape[shape]
            .iter()
            .filter(|&&i| self.points[i].count >= k.max(2))
            .filter_map(|&i| self.points[i].spread(m))
            .filter(|v| v.is_finite())
            .collect();
        if sd.is_empty() {
            return 0.0;
        }
        sd.sort_by(f64::total_cmp);
        sd[sd.len() / 2]
    }

    /// Points of the shape with robust score >= best - `delta` (counting
    /// only points with at least `k` neighbours when there are any), split
    /// into connected components over the neighbour graph; largest first.
    pub fn regions(&self, shape: usize, k: usize, delta: f64) -> Vec<Component> {
        self.regions_in(shape, k, delta, &[])
    }

    /// As `regions`, and for every (member, depth) of `eras` the point's
    /// neighbourhood mean of that member within depth of the shape's best.
    pub fn regions_in(
        &self,
        shape: usize,
        k: usize,
        delta: f64,
        eras: &[(usize, f64)],
    ) -> Vec<Component> {
        let pool = self.eligible(shape, k);
        let best = pool
            .iter()
            .map(|&i| self.points[i].robust())
            .fold(f64::NEG_INFINITY, f64::max);
        let era_best: Vec<f64> = eras
            .iter()
            .map(|&(m, _)| self.best_member(shape, k, m))
            .collect();
        let sel: Vec<usize> = pool
            .into_iter()
            .filter(|&i| {
                let p = &self.points[i];
                p.robust() >= best - delta
                    && eras
                        .iter()
                        .zip(&era_best)
                        .all(|(&(m, d), b)| p.robust_member(m) >= b - d)
            })
            .collect();
        let radius = self.radii[shape];
        let mut seen = vec![false; sel.len()];
        let mut out = Vec::new();
        for start in 0..sel.len() {
            if seen[start] {
                continue;
            }
            seen[start] = true;
            let mut comp = vec![start];
            let mut head = 0;
            while head < comp.len() {
                let a = &self.points[sel[comp[head]]].norm;
                head += 1;
                for (j, s) in seen.iter_mut().enumerate() {
                    if !*s && dist(a, &self.points[sel[j]].norm) <= radius {
                        *s = true;
                        comp.push(j);
                    }
                }
            }
            let members: Vec<usize> = comp.into_iter().map(|j| sel[j]).collect();
            out.push(self.component(members));
        }
        out.sort_by(|a, b| {
            b.members.len().cmp(&a.members.len()).then(
                self.points[b.centre]
                    .robust()
                    .total_cmp(&self.points[a.centre].robust()),
            )
        });
        out
    }

    fn component(&self, members: Vec<usize>) -> Component {
        let d = self.points[members[0]].values.len();
        let mut lo = vec![f64::INFINITY; d];
        let mut hi = vec![f64::NEG_INFINITY; d];
        for &i in &members {
            for (k, v) in self.points[i].values.iter().enumerate() {
                lo[k] = lo[k].min(*v);
                hi[k] = hi[k].max(*v);
            }
        }
        // the medoid; above a few thousand members the point nearest the
        // mean (the quadratic sum would stall a browser worker)
        let centre = if members.len() <= 2000 {
            *members
                .iter()
                .min_by(|&&a, &&b| {
                    let cost = |i: usize| {
                        members
                            .iter()
                            .map(|&j| dist(&self.points[i].norm, &self.points[j].norm))
                            .sum::<f64>()
                    };
                    cost(a).total_cmp(&cost(b))
                })
                .unwrap()
        } else {
            let mean: Vec<f64> = (0..d)
                .map(|k| {
                    members.iter().map(|&i| self.points[i].norm[k]).sum::<f64>()
                        / members.len() as f64
                })
                .collect();
            *members
                .iter()
                .min_by(|&&a, &&b| {
                    dist(&self.points[a].norm, &mean).total_cmp(&dist(&self.points[b].norm, &mean))
                })
                .unwrap()
        };
        Component {
            members,
            lo,
            hi,
            centre,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quantifynance_core::tree::Node;

    fn s() -> Strategy {
        Strategy {
            root: Node::Weights { mix: Vec::new() },
            rebalance: Default::default(),
        }
    }

    #[test]
    fn robust_score_is_the_neighbourhood_mean() {
        let mut a = Archive::new(0.1);
        for (x, score) in [(0.5, 1.0), (0.55, 3.0), (0.9, 10.0)] {
            a.push("s", s(), vec![x], vec![x], score, 0.0, 0.0, Vec::new());
        }
        let p = a.points();
        assert_eq!((p[0].robust(), p[0].neighbours()), (2.0, 2));
        assert_eq!((p[1].robust(), p[1].neighbours()), (2.0, 2));
        assert_eq!((p[2].robust(), p[2].neighbours()), (10.0, 1));
        a.push(
            "other",
            s(),
            vec![0.5],
            vec![0.5],
            100.0,
            0.0,
            0.0,
            Vec::new(),
        );
        assert_eq!(a.points()[0].robust(), 2.0, "shapes do not mix");
    }
}
