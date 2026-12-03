//! Tree-structured Parzen Estimator, a re-implementation of Optuna's default
//! `TPESampler` (independent sampling, maximisation), seeded and deterministic.
//! It does not reproduce Optuna's random streams; it is checked by properties.
//!
//! Per parameter, once `n_startup_trials` trials have finished: the finished
//! trials are split into the best `gamma(n) = min(ceil(0.1 n), 25)` ("below")
//! and the rest; each group's values become a Parzen estimator (truncated
//! normals at the observations plus a prior at the centre with the whole
//! range as sigma, Optuna's bandwidths and weights); `n_ei_candidates` draws
//! from the good estimator are scored by log l(x) - log g(x) and the best is
//! taken. Integer parameters with a step use discretised normals.
//!
//! ```
//! use quantifynance_search::tpe::Study;
//! let mut study = Study::new(1);
//! study.optimize(40, |t| {
//!     let x = t.suggest_float("x", 0.0, 1.0);
//!     -(x - 0.3) * (x - 0.3)
//! });
//! assert_eq!(study.n_trials(), 40);
//! assert!((study.best().unwrap().param("x").unwrap() - 0.3).abs() < 0.1);
//! ```

use quantifynance_core::metrics::{normal_cdf, normal_inv_cdf};
use quantifynance_core::rng::Rng;

const PRIOR_WEIGHT: f64 = 1.0;

/// A finished trial; integer parameters are stored as f64.
#[derive(Clone, Debug, PartialEq)]
pub struct FinishedTrial {
    pub number: usize,
    pub params: Vec<(String, f64)>,
    /// Non-finite: failed (ignored by the sampler and by `best`).
    pub value: f64,
}

impl FinishedTrial {
    pub fn param(&self, name: &str) -> Option<f64> {
        self.params.iter().find(|(k, _)| k == name).map(|(_, v)| *v)
    }
}

/// A maximisation study. `ask` a trial, suggest its parameters, `tell` it
/// the objective value; or `optimize` with a closure.
#[derive(Clone, Debug)]
pub struct Study {
    rng: Rng,
    trials: Vec<FinishedTrial>,
    pub n_startup_trials: usize,
    pub n_ei_candidates: usize,
}

impl Study {
    pub fn new(seed: u64) -> Self {
        Study {
            rng: Rng::new(seed),
            trials: Vec::new(),
            n_startup_trials: 10,
            n_ei_candidates: 24,
        }
    }

    pub fn ask(&mut self) -> Trial<'_> {
        Trial {
            study: self,
            params: Vec::new(),
        }
    }

    pub fn optimize(&mut self, n_trials: usize, mut objective: impl FnMut(&mut Trial) -> f64) {
        for _ in 0..n_trials {
            let mut trial = self.ask();
            let value = objective(&mut trial);
            trial.tell(value);
        }
    }

    /// Records a trial whose parameters came from an untold `ask` (several
    /// candidates evaluated in parallel).
    pub fn record(&mut self, params: Vec<(String, f64)>, value: f64) {
        let number = self.trials.len();
        self.trials.push(FinishedTrial {
            number,
            params,
            value,
        });
    }

    pub fn trials(&self) -> &[FinishedTrial] {
        &self.trials
    }

    pub fn n_trials(&self) -> usize {
        self.trials.len()
    }

    /// The trial with the highest finite value (the first on ties).
    pub fn best(&self) -> Option<&FinishedTrial> {
        self.trials.iter().filter(|t| t.value.is_finite()).fold(
            None,
            |best: Option<&FinishedTrial>, t| match best {
                Some(b) if b.value >= t.value => Some(b),
                _ => Some(t),
            },
        )
    }

    fn sample(&mut self, name: &str, d: Dist) -> f64 {
        let done: Vec<&FinishedTrial> =
            self.trials.iter().filter(|t| t.value.is_finite()).collect();
        if done.len() < self.n_startup_trials {
            return d.random(&mut self.rng);
        }
        let n_below = ((0.1 * done.len() as f64).ceil() as usize)
            .min(25)
            .min(done.len());
        let mut order: Vec<usize> = (0..done.len()).collect();
        order.sort_by(|&a, &b| done[b].value.partial_cmp(&done[a].value).unwrap());
        let (mut below, mut above) = (order[..n_below].to_vec(), order[n_below..].to_vec());
        below.sort_unstable();
        above.sort_unstable();
        let values = |group: &[usize]| -> Vec<f64> {
            group.iter().filter_map(|&i| done[i].param(name)).collect()
        };
        let good = Parzen::new(&values(&below), d);
        let bad = Parzen::new(&values(&above), d);
        let mut best = (f64::NEG_INFINITY, f64::NAN);
        for _ in 0..self.n_ei_candidates {
            let x = good.sample(&mut self.rng);
            let score = good.log_pdf(x) - bad.log_pdf(x);
            if score > best.0 || best.1.is_nan() {
                best = (score, x);
            }
        }
        best.1
    }
}

/// A trial being evaluated; it borrows its study until `tell`.
pub struct Trial<'a> {
    study: &'a mut Study,
    params: Vec<(String, f64)>,
}

impl Trial<'_> {
    /// Uniform prior on [lo, hi].
    pub fn suggest_float(&mut self, name: &str, lo: f64, hi: f64) -> f64 {
        self.suggest(name, Dist { lo, hi, step: None })
    }

    /// One of lo, lo + step, ..., up to hi.
    pub fn suggest_int(&mut self, name: &str, lo: i64, hi: i64, step: i64) -> i64 {
        assert!(
            step > 0 && hi >= lo,
            "suggest_int({name}): need step > 0 and hi >= lo"
        );
        let hi = lo + (hi - lo) / step * step;
        let d = Dist {
            lo: lo as f64,
            hi: hi as f64,
            step: Some(step as f64),
        };
        self.suggest(name, d).round() as i64
    }

    fn suggest(&mut self, name: &str, d: Dist) -> f64 {
        if let Some((_, v)) = self.params.iter().find(|(k, _)| k == name) {
            return *v;
        }
        let v = if d.hi > d.lo {
            self.study.sample(name, d)
        } else {
            d.lo
        };
        self.params.push((name.to_string(), v));
        v
    }

    pub fn params(&self) -> &[(String, f64)] {
        &self.params
    }

    pub fn tell(self, value: f64) {
        self.study.record(self.params, value);
    }
}

#[derive(Copy, Clone, Debug)]
struct Dist {
    lo: f64,
    hi: f64,
    step: Option<f64>,
}

impl Dist {
    fn random(&self, rng: &mut Rng) -> f64 {
        match self.step {
            None => self.lo + rng.uniform() * (self.hi - self.lo),
            Some(s) => {
                let n = ((self.hi - self.lo) / s).round() as usize + 1;
                self.lo + rng.below(n) as f64 * s
            }
        }
    }

    /// The continuous range the kernels live on (a step widens it by half a
    /// step on each side).
    fn range(&self) -> (f64, f64) {
        let h = self.step.map_or(0.0, |s| s / 2.0);
        (self.lo - h, self.hi + h)
    }
}

/// Weights of the observations, oldest first (Optuna `default_weights`).
fn default_weights(n: usize) -> Vec<f64> {
    if n < 25 {
        return vec![1.0; n];
    }
    let ramp = n - 25;
    let lo = 1.0 / n as f64;
    let mut w: Vec<f64> = (0..ramp)
        .map(|i| {
            if ramp == 1 {
                lo
            } else {
                lo + (1.0 - lo) * i as f64 / (ramp - 1) as f64
            }
        })
        .collect();
    w.extend(std::iter::repeat_n(1.0, 25));
    w
}

/// Mixture of truncated normals on `d` (observations plus the prior).
struct Parzen {
    d: Dist,
    weights: Vec<f64>,
    mus: Vec<f64>,
    sigmas: Vec<f64>,
    /// log of each kernel's mass on the range.
    log_mass: Vec<f64>,
}

impl Parzen {
    fn new(obs: &[f64], d: Dist) -> Self {
        let (lo, hi) = d.range();
        let prior_mu = 0.5 * (lo + hi);
        // Bandwidth: the larger gap to the sorted neighbours (prior included,
        // range ends as outer neighbours); the outermost kernels use their
        // inner gap only.
        let mut with_prior = obs.to_vec();
        with_prior.push(prior_mu);
        let mut order: Vec<usize> = (0..with_prior.len()).collect();
        order.sort_by(|&a, &b| with_prior[a].partial_cmp(&with_prior[b]).unwrap());
        let mut s = vec![lo];
        s.extend(order.iter().map(|&i| with_prior[i]));
        s.push(hi);
        let m = with_prior.len();
        let mut sorted_sigma: Vec<f64> = (0..m)
            .map(|i| (s[i + 1] - s[i]).max(s[i + 2] - s[i + 1]))
            .collect();
        if s.len() >= 4 {
            sorted_sigma[0] = s[2] - s[1];
            sorted_sigma[m - 1] = s[m] - s[m - 1];
        }
        let mut sigma = vec![0.0; m];
        for (k, &i) in order.iter().enumerate() {
            sigma[i] = sorted_sigma[k];
        }
        let min_sigma = (hi - lo) / 100f64.min(1.0 + (obs.len() + 1) as f64);
        let mut sigmas: Vec<f64> = sigma[..obs.len()]
            .iter()
            .map(|x| x.clamp(min_sigma, hi - lo))
            .collect();
        sigmas.push(hi - lo);
        let mut mus = obs.to_vec();
        mus.push(prior_mu);
        let mut weights = default_weights(obs.len());
        weights.push(PRIOR_WEIGHT);
        let total: f64 = weights.iter().sum();
        weights.iter_mut().for_each(|w| *w /= total);
        let log_mass = mus
            .iter()
            .zip(&sigmas)
            .map(|(mu, sigma)| log_gauss_mass((lo - mu) / sigma, (hi - mu) / sigma))
            .collect();
        Parzen {
            d,
            weights,
            mus,
            sigmas,
            log_mass,
        }
    }

    fn sample(&self, rng: &mut Rng) -> f64 {
        let u = rng.uniform();
        let mut acc = 0.0;
        let mut k = self.weights.len() - 1;
        for (i, w) in self.weights.iter().enumerate() {
            acc += w;
            if u < acc {
                k = i;
                break;
            }
        }
        let (lo, hi) = self.d.range();
        let (mu, sigma) = (self.mus[k], self.sigmas[k]);
        let z = truncnorm_draw((lo - mu) / sigma, (hi - mu) / sigma, rng.uniform());
        let x = mu + sigma * z;
        match self.d.step {
            None => x.clamp(self.d.lo, self.d.hi),
            Some(s) => (self.d.lo + ((x - self.d.lo) / s).round_ties_even() * s)
                .clamp(self.d.lo, self.d.hi),
        }
    }

    fn log_pdf(&self, x: f64) -> f64 {
        let terms: Vec<f64> = (0..self.mus.len())
            .map(|k| {
                let (mu, sigma, norm) = (self.mus[k], self.sigmas[k], self.log_mass[k]);
                let log_p = match self.d.step {
                    None => {
                        let z = (x - mu) / sigma;
                        -0.5 * z * z - 0.5 * (2.0 * std::f64::consts::PI).ln() - sigma.ln() - norm
                    }
                    Some(s) => {
                        log_gauss_mass((x - s / 2.0 - mu) / sigma, (x + s / 2.0 - mu) / sigma)
                            - norm
                    }
                };
                self.weights[k].ln() + log_p
            })
            .collect();
        let max = terms.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        if max == f64::NEG_INFINITY {
            return max;
        }
        max + terms.iter().map(|t| (t - max).exp()).sum::<f64>().ln()
    }
}

/// log(Phi(b) - Phi(a)) for a < b, computed in the tail where it is accurate.
fn log_gauss_mass(a: f64, b: f64) -> f64 {
    if b <= 0.0 {
        (normal_cdf(b) - normal_cdf(a)).ln()
    } else if a >= 0.0 {
        (normal_cdf(-a) - normal_cdf(-b)).ln()
    } else {
        (1.0 - normal_cdf(a) - normal_cdf(-b)).ln()
    }
}

/// The u-quantile of a standard normal truncated to [a, b], by the inverse
/// CDF on the side of zero where the tail probabilities are accurate.
fn truncnorm_draw(a: f64, b: f64, u: f64) -> f64 {
    let z = if a >= 0.0 {
        let (pa, pb) = (normal_cdf(-b), normal_cdf(-a));
        -normal_inv_cdf(pb - u * (pb - pa))
    } else {
        let (pa, pb) = (normal_cdf(a), normal_cdf(b));
        normal_inv_cdf(pa + u * (pb - pa))
    };
    z.clamp(a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(seed: u64, n: usize, startup: usize, f: &dyn Fn(&mut Trial) -> f64) -> Study {
        let mut s = Study::new(seed);
        s.n_startup_trials = startup;
        s.optimize(n, f);
        s
    }

    fn sphere(t: &mut Trial) -> f64 {
        let c = [0.3, 0.7, 0.1, 0.9, 0.5];
        -(0..5)
            .map(|i| {
                let x = t.suggest_float(&format!("x{i}"), 0.0, 1.0);
                (x - c[i]).powi(2)
            })
            .sum::<f64>()
    }

    fn bumpy(t: &mut Trial) -> f64 {
        // A global maximum among several local ones.
        let x = t.suggest_float("x", 0.0, 1.0);
        (12.0 * x).sin() * x - 0.2 * (x - 0.8).powi(2)
    }

    fn step_int(t: &mut Trial) -> f64 {
        let p = t.suggest_int("period", 50, 300, 10) as f64;
        let w = t.suggest_float("w", 0.0, 1.0);
        -((p - 170.0) / 100.0).powi(2) - (w - 0.25).powi(2)
    }

    /// Mean best value over seeds: TPE vs random search with the same budget.
    fn compare(f: &dyn Fn(&mut Trial) -> f64, n: usize) -> (f64, f64) {
        let seeds = 0..20;
        let tpe: f64 = seeds
            .clone()
            .map(|s| run(s, n, 10, f).best().unwrap().value)
            .sum::<f64>()
            / 20.0;
        let rnd: f64 = seeds
            .map(|s| run(s, n, n, f).best().unwrap().value)
            .sum::<f64>()
            / 20.0;
        (tpe, rnd)
    }

    #[test]
    fn beats_random_search_on_toy_functions() {
        let (tpe, rnd) = compare(&sphere, 100);
        assert!(
            tpe > 0.3 * rnd,
            "sphere: tpe regret {} vs random {}",
            -tpe,
            -rnd
        );
        let (tpe, rnd) = compare(&step_int, 40);
        assert!(
            tpe > 0.4 * rnd,
            "int: tpe regret {} vs random {}",
            -tpe,
            -rnd
        );
        let f = |x: f64| (12.0 * x).sin() * x - 0.2 * (x - 0.8).powi(2);
        let best = (0..=100_000)
            .map(|i| f(i as f64 / 1e5))
            .fold(f64::MIN, f64::max);
        let (tpe, rnd) = compare(&bumpy, 30);
        assert!(
            best - tpe < 0.4 * (best - rnd),
            "bumpy: tpe {tpe} vs random {rnd}"
        );
    }

    #[test]
    fn same_seed_same_trials_and_valid_values() {
        let a = run(4, 40, 10, &step_int);
        let b = run(4, 40, 10, &step_int);
        assert_eq!(a.trials(), b.trials());
        assert_ne!(a.trials(), run(5, 40, 10, &step_int).trials());
        assert_eq!(a.n_trials(), 40);
        for t in a.trials() {
            let p = t.param("period").unwrap();
            assert!((50.0..=300.0).contains(&p) && p % 10.0 == 0.0, "{p}");
            assert!((0.0..=1.0).contains(&t.param("w").unwrap()));
        }
    }

    #[test]
    fn failed_trials_are_ignored_and_ask_tell_works() {
        let mut s = Study::new(0);
        for k in 0..30 {
            let mut t = s.ask();
            let x = t.suggest_float("x", -1.0, 1.0);
            assert_eq!(t.suggest_float("x", -1.0, 1.0), x, "repeated suggest");
            t.tell(if k % 3 == 0 { f64::NAN } else { -x * x });
        }
        assert_eq!(s.n_trials(), 30);
        assert!(s.best().unwrap().value.is_finite());
    }

    #[test]
    fn truncated_normal_draws_stay_in_bounds_in_the_tails() {
        for (a, b) in [(-1.0, 1.0), (5.0, 9.0), (-40.0, -30.0), (-0.1, 60.0)] {
            for u in [0.0, 0.3, 0.999_999] {
                let z = truncnorm_draw(a, b, u);
                assert!((a..=b).contains(&z), "{a} {b} {u} -> {z}");
            }
            assert!(log_gauss_mass(a, b).is_finite(), "{a} {b}");
        }
    }
}
