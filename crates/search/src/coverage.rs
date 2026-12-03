//! Even coverage of [0, 1]^d before refinement: the Kronecker sequence of
//! Roberts (2018), x_i = shift + i * alpha mod 1 with alpha the powers of
//! 1 / phi_d (phi_d the root of x^(d+1) = x + 1), seeded by its shift; and
//! the regular grid of `uniform` sampling ordered coarse to fine. Chosen
//! over Sobol: Sobol points fill dyadic boxes, and 200 of them left cells
//! of a 10 x 10 grid empty; the Kronecker sequence fills any grid evenly.

use quantifynance_core::rng::Rng;

#[derive(Clone, Debug)]
pub struct Kronecker {
    alpha: Vec<f64>,
    x: Vec<f64>,
}

impl Kronecker {
    pub fn new(dims: usize, seed: u64) -> Kronecker {
        let mut phi: f64 = 2.0;
        for _ in 0..100 {
            phi = (1.0 + phi).powf(1.0 / (dims as f64 + 1.0));
        }
        let mut rng = Rng::new(seed ^ 0x4b72);
        Kronecker {
            alpha: (1..=dims)
                .map(|k| (1.0 / phi).powi(k as i32).fract())
                .collect(),
            x: (0..dims).map(|_| rng.uniform()).collect(),
        }
    }

    pub fn next_point(&mut self) -> Vec<f64> {
        for (x, a) in self.x.iter_mut().zip(&self.alpha) {
            *x = (*x + a).fract();
        }
        self.x.clone()
    }
}

/// The regular grid over [0, 1]^d with `levels[k]` evenly spaced values on
/// axis k (both ends included; one level is the middle), coarse first: a
/// point comes as early as its finest coordinate allows (ends and the
/// middle first, then quarters, ...), lexicographic within a level of
/// detail.
pub fn grid(levels: &[usize]) -> Vec<Vec<f64>> {
    let details: Vec<Vec<u32>> = levels.iter().map(|&n| detail(n)).collect();
    let total: usize = levels.iter().product();
    let mut points: Vec<(u32, Vec<usize>)> = (0..total)
        .map(|mut k| {
            let mut idx = vec![0; levels.len()];
            for (j, &n) in levels.iter().enumerate().rev() {
                idx[j] = k % n;
                k /= n;
            }
            let d = idx.iter().zip(&details).map(|(&i, d)| d[i]).max();
            (d.unwrap_or(0), idx)
        })
        .collect();
    points.sort_by_key(|(d, _)| *d);
    points
        .into_iter()
        .map(|(_, idx)| {
            idx.iter()
                .zip(levels)
                .map(|(&i, &n)| {
                    if n <= 1 {
                        0.5
                    } else {
                        i as f64 / (n - 1) as f64
                    }
                })
                .collect()
        })
        .collect()
}

/// Up to `n` distinct points of the regular grid with `levels[k]` values on
/// axis k, for grids larger than the budget: the Kronecker sequence snapped
/// to the grid (each axis cut into `levels[k]` equal cells), so every level
/// of every axis is drawn about equally often. The coarse-first `grid` cut
/// to the budget tries only a few levels per axis in five or more numbers.
pub fn grid_sample(levels: &[usize], n: usize, seed: u64) -> Vec<Vec<f64>> {
    let mut points = Kronecker::new(levels.len(), seed);
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for _ in 0..n.saturating_mul(20) {
        if out.len() >= n {
            break;
        }
        let idx: Vec<usize> = points
            .next_point()
            .iter()
            .zip(levels)
            .map(|(x, &l)| ((x * l as f64) as usize).min(l.max(1) - 1))
            .collect();
        if seen.insert(idx.clone()) {
            out.push(
                idx.iter()
                    .zip(levels)
                    .map(|(&i, &l)| {
                        if l <= 1 {
                            0.5
                        } else {
                            i as f64 / (l - 1) as f64
                        }
                    })
                    .collect(),
            );
        }
    }
    out
}

/// Per level of an axis with `n` levels, the first d at which a dyadic
/// point k / 2^d rounds to it (the ends 0, the middle 1, quarters 2, ...).
fn detail(n: usize) -> Vec<u32> {
    let mut out = vec![u32::MAX; n];
    if n == 1 {
        out[0] = 0;
    }
    for d in 0..32 {
        if out.iter().all(|x| *x != u32::MAX) {
            break;
        }
        let m = 1u64 << d;
        for k in 0..=m {
            let i = (k as f64 / m as f64 * (n - 1) as f64).round() as usize;
            if out[i] == u32::MAX {
                out[i] = d;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_hits_every_cell_of_a_ten_by_ten_grid_after_200_points() {
        for (dims, seed) in [(2, 0), (2, 1), (3, 2), (6, 3)] {
            let mut s = Kronecker::new(dims, seed);
            let mut hit = [[false; 10]; 10];
            for _ in 0..200 {
                let p = s.next_point();
                assert!(p.iter().all(|x| (0.0..1.0).contains(x)));
                hit[(p[0] * 10.0) as usize][(p[1] * 10.0) as usize] = true;
            }
            assert!(hit.iter().flatten().all(|h| *h), "{dims} dims, seed {seed}");
        }
    }

    #[test]
    fn grid_is_complete_and_coarse_first() {
        let g = grid(&[5, 3]);
        assert_eq!(g.len(), 15);
        let mut sorted = g.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        sorted.dedup();
        assert_eq!(sorted.len(), 15);
        // the ends and the middle come before the quarters
        assert!(g[..9].iter().all(|p| [0.0, 0.5, 1.0].contains(&p[0])));
        assert_eq!(grid(&[1]), vec![vec![0.5]]);
    }

    #[test]
    fn a_grid_sample_draws_every_level_of_every_axis_evenly() {
        let levels = [18, 7, 7, 7, 6, 6];
        let g = grid_sample(&levels, 3000, 1);
        assert_eq!(g.len(), 3000);
        let mut seen = g.clone();
        seen.sort_by(|a, b| a.partial_cmp(b).unwrap());
        seen.dedup();
        assert_eq!(seen.len(), 3000, "distinct");
        for (k, &l) in levels.iter().enumerate() {
            let mut count = vec![0usize; l];
            for p in &g {
                count[(p[k] * (l - 1) as f64).round() as usize] += 1;
            }
            let even = 3000 / l;
            assert!(
                count
                    .iter()
                    .all(|&c| c * 10 >= even * 8 && c * 10 <= even * 12),
                "axis {k}: {count:?}"
            );
        }
    }
}
