//! Overfitting statistics on planted cases: PBO (Bailey et al. 2015) and
//! Hansen's SPA test.

use quantifynance_core::rng::Rng;
use quantifynance_search::overfit::{pbo, spa_pvalue, Perf};

fn normal(rng: &mut Rng) -> f64 {
    let u = 1.0 - rng.uniform();
    (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * rng.uniform()).cos()
}

fn noise(rng: &mut Rng, trials: usize, bars: usize, mean: f64) -> Vec<Vec<f64>> {
    (0..trials)
        .map(|_| (0..bars).map(|_| mean + 0.01 * normal(rng)).collect())
        .collect()
}

#[test]
fn pbo_near_one_for_pure_noise_selection() {
    // No trial has an edge: the in-sample best is a coin flip out of sample,
    // so PBO is about 0.5 (Bailey et al.: 0.5 or above for pure selection).
    // One sample's PBO varies widely (all splits share the trials' full
    // sample luck): the mean over many samples.
    let mut rng = Rng::new(1);
    let samples = 30;
    let p = (0..samples)
        .map(|_| pbo(&noise(&mut rng, 20, 800, 0.0), 10, Perf::Growth))
        .sum::<f64>()
        / samples as f64;
    assert!(p > 0.4, "{p}");
}

#[test]
fn pbo_near_zero_for_one_dominant_trial() {
    let mut rng = Rng::new(2);
    let mut r = noise(&mut rng, 40, 2000, 0.0);
    r[7].iter_mut().for_each(|x| *x += 0.004);
    let p = pbo(&r, 16, Perf::Growth);
    assert!(p < 0.05, "{p}");
}

#[test]
fn pbo_ranks_by_growth_not_by_sharpe() {
    // A grows faster than B in both halves; by Sharpe the calm B wins the
    // first half and A the second, so a Sharpe ranking calls every split
    // overfit.
    let a = [0.1, -0.05, 0.1, -0.05, 0.03, 0.03, 0.031, 0.029].to_vec();
    let b = [0.01, 0.01, 0.011, 0.009, 0.01, 0.012, 0.008, 0.01].to_vec();
    let r = [a, b];
    assert_eq!(pbo(&r, 2, Perf::Growth), 0.0);
    assert_eq!(pbo(&r, 2, Perf::Sharpe), 1.0);
}

#[test]
fn spa_rejects_for_strong_edge() {
    let mut rng = Rng::new(3);
    let mut d = noise(&mut rng, 10, 2000, -0.0005);
    d[4].iter_mut().for_each(|x| *x += 0.0015);
    let p = spa_pvalue(&d, 500, 20.0, &mut Rng::new(4));
    assert!(p < 0.05, "{p}");
}

#[test]
fn spa_does_not_reject_for_noise() {
    let mut rng = Rng::new(5);
    let d = noise(&mut rng, 10, 2000, 0.0);
    let p = spa_pvalue(&d, 500, 20.0, &mut Rng::new(6));
    assert!(p > 0.1, "{p}");
}
