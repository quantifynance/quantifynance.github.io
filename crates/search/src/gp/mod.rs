//! Grammar GP over strategy trees, judged after German tax.
//!
//! Each tree is scored on the training window by three objectives, all
//! maximised: the rule search's objective (`score`; aggregated over the
//! training set, `bench::training_set`, when one is given), the net max
//! drawdown and minus the node count. The search adds a fourth, the robust
//! score (`robust`: the mean score of the tree's neighbours of the same
//! shape in the archive of every evaluation), refreshed as the archive
//! grows. Selection is NSGA-II (mu + lambda) with binary tournaments on rank
//! and crowding; identical trees are evaluated once. Up to 30 % of each
//! batch are jittered copies of population members whose robust score rests
//! on fewer than `RobustSpec::neighbours` points; the parameter step shrinks
//! from 0.2 to 0.05 of a number's range over the generations.
//!
//! Stage 2 (after the generations, or alone for a template without open
//! nodes) tunes the numbers of the best `SearchOptions::shapes` distinct
//! shapes (by robust score) round-robin: even coverage first (`coverage`,
//! or the grid of `Sampling::Uniform`), then TPE on the score; adaptive
//! batches keep up to 30 % for jittered neighbours of thin points. Nothing
//! flows back into the GP. `regions` gives, per shape, the connected sets of
//! points whose robust score is within `delta` of the best (`robust`); a
//! shape's region is stable once its centre moved less than half the radius
//! over two rounds.
//!
//! The loop is an ask/tell state (`GpState`) so the web app can evaluate
//! `pending()` on several workers (`evaluate_range` over index ranges gives
//! the same numbers however the population is split); `evolve` drives it
//! natively.
//!
//! An optional template (`GpConfig::template`, `tree` module) fixes part of
//! the tree: the GP fills only its open nodes and moves only its open
//! numbers, and every tree it returns is closed.

pub mod cpcv;
pub mod grammar;
pub mod nsga2;
pub mod ops;

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

use quantifynance_core::engine::{Market, SimResult};
use quantifynance_core::metrics::{deflated_sharpe_of_equity, growth_index};
use quantifynance_core::rng::Rng;
use quantifynance_core::tree::Strategy;

pub use grammar::{random_strategy, random_tree, within, GrammarConfig, Ranges};
pub use ops::{crossover, mutate, Number, Template};

use crate::bench::{aggregate, training_set, Aggregate, BenchSpec, TrainingSet, ERAS};
use crate::coverage::{grid, grid_sample, Kronecker};
use crate::robust::{Archive, RobustSpec};
use crate::tpe::Study;
use crate::{fold_markets, score, Fold, Objective, RunCosts, TestRun};

/// Objectives of a tree that the engine rejects (e.g. weights above 1).
const INVALID: f64 = -1e9;
/// Trials for PBO and SPA, spread over every generation of a search.
const OVERFIT_TRIALS: usize = 500;
/// Largest share of a batch spent on jittered neighbours.
const JITTER_SHARE: f64 = 0.3;
/// The parameter step at the last generation (from `ops::SIGMA` at the first).
const SIGMA_END: f64 = 0.05;

/// Which training members the score aggregates.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Members {
    /// The historical ones (window, eras, rolling starts); resampled paths
    /// are a separate KPI.
    #[default]
    History,
    All,
}

/// How stage 2 draws the numbers of a shape.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sampling {
    /// Kronecker coverage, then TPE, with jittered neighbours.
    #[default]
    Adaptive,
    /// A regular grid at `SearchOptions::step`, coarse first, nothing else
    /// (reproducible, for decision questions).
    Uniform,
}

/// The grid step of `Sampling::Uniform`: one share of every range, or an
/// absolute step per number (`Number::id`; others 0.1 of their range).
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(untagged)]
pub enum Step {
    Share(f64),
    Each(BTreeMap<String, f64>),
}

/// How the search looks for plateaus.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchOptions {
    pub robust: RobustSpec,
    pub sampling: Sampling,
    pub step: Option<Step>,
    /// Shapes tuned in stage 2 (0: none).
    pub shapes: usize,
    /// Trials per shape in stage 2.
    pub stage2_budget: usize,
    pub score_members: Members,
    /// The resampled members' aggregate as one more objective.
    pub resampled_objective: bool,
    /// For the default region depth (`RobustSpec::delta`).
    pub objective: Objective,
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions {
            robust: RobustSpec::default(),
            sampling: Sampling::Adaptive,
            step: None,
            shapes: 6,
            stage2_budget: 1500,
            score_members: Members::History,
            resampled_objective: false,
            objective: Objective::Cagr,
        }
    }
}

#[derive(Clone, Debug)]
pub struct GpConfig<'a> {
    pub grammar: GrammarConfig,
    /// A tree with open parts; None: the whole tree is open.
    pub template: Option<Strategy>,
    pub population: usize,
    pub generations: usize,
    pub costs: RunCosts<'a>,
    pub objective: Objective,
    pub max_dd: Option<f64>,
    /// Markets the objective is aggregated over (`bench::training_set`);
    /// empty: the training window alone.
    pub training: TrainingSet,
    pub aggregate: Aggregate,
    pub seed: u64,
    pub search: SearchOptions,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fitness {
    /// [objective, net max drawdown, -node count], all maximised, then the
    /// resampled aggregate with `SearchOptions::resampled_objective`; the
    /// search appends the robust score.
    pub objectives: Vec<f64>,
    /// Net Sharpe on the training window (for the deflated Sharpe).
    pub sharpe: f64,
    /// The aggregate over the resampled members (None without them).
    pub resampled: Option<f64>,
    /// The objective per training member, historical first.
    pub members: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Individual {
    pub strategy: Strategy,
    pub fitness: Fitness,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GenerationStats {
    pub generation: usize,
    /// Best first objective in the population.
    pub best: f64,
    pub front_size: usize,
    /// New evaluations this generation (cache misses).
    pub evaluated: usize,
    /// Jittered neighbours in the next batch.
    pub jittered: usize,
    /// 1: the GP's generations, 2: tuning the numbers of shapes.
    pub stage: u8,
}

/// Stage 2 of one shape.
#[derive(Clone, Debug)]
struct Tune {
    shape: String,
    base: Strategy,
    nums: Vec<Number>,
    /// Normalised points still to cover, in order.
    coverage: Vec<Vec<f64>>,
    next: usize,
    study: Study,
    asked: usize,
    budget: usize,
    centre: Option<Vec<f64>>,
    /// Rounds in a row the region's centre moved less than radius / 2.
    calm: usize,
}

/// A shape's regions: per component the interval of each number, its size,
/// its centre and the centre's scores.
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeRegions {
    pub shape: String,
    pub numbers: Vec<Number>,
    pub components: Vec<Region>,
    /// Evaluated trees of the shape.
    pub trials: usize,
    pub best_robust: f64,
    /// Tuned in stage 2.
    pub tuned: bool,
    pub stable: bool,
    /// Region depth and neighbourhood radius of the shape.
    pub delta: f64,
    pub radius: f64,
    /// The training members that are eras (indices into the labels), the
    /// depth and the shape's best robust score of each.
    pub eras: Vec<usize>,
    pub era_delta: Vec<f64>,
    pub era_best: Vec<f64>,
    /// Components of the points within delta overall and in every era;
    /// when there are none, of the most even points: every era within its
    /// depth plus `era_slack` of its best (overall depth not applied).
    pub every_era: Vec<Region>,
    /// 0 when `every_era` holds strictly, else how far the most even
    /// points miss (the eras disagree by about this much).
    pub era_slack: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    /// Per number, (lowest, highest) value in the component.
    pub intervals: Vec<(f64, f64)>,
    /// Per number, whether the interval reaches an edge of its range (a
    /// weight's 0 and 1 are natural edges and not flagged).
    pub limits: Vec<Option<Limit>>,
    pub size: usize,
    pub centre: Strategy,
    pub robust: f64,
    pub score: f64,
    pub dd: f64,
    /// The centre's robust score on each era (`ShapeRegions::eras`).
    pub eras: Vec<f64>,
    /// Within the era depth of each era's best.
    pub every_era: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    Low,
    High,
}

/// Where a given rule lies in the archive (`GpState::locate`).
#[derive(Clone, Debug, PartialEq)]
pub struct Located {
    pub shape: String,
    pub numbers: Vec<Number>,
    pub values: Vec<f64>,
    /// Archive points within the radius of the rule's numbers.
    pub neighbours: usize,
    /// Their mean score and per era (None without neighbours).
    pub robust: Option<f64>,
    pub eras: Vec<f64>,
    /// Share of the shape's points with a better robust score.
    pub rank: Option<f64>,
    /// The rule's own score if the search evaluated it.
    pub score: Option<f64>,
    /// The nearest region (index into the shape's components), whether the
    /// rule lies in it (within the radius of a member) and the numbers
    /// (indices) outside its intervals.
    pub region: Option<(usize, bool, Vec<usize>)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GpResult {
    /// The first non-dominated front, by first objective descending.
    pub front: Vec<Individual>,
    /// The front member with the best first objective.
    pub best: Individual,
    /// Of `best` on the training window, over every evaluated tree.
    pub deflated_sharpe: f64,
    pub n_evaluated: usize,
    pub history: Vec<GenerationStats>,
    /// Per bar (time-weighted) on the training window, one row per distinct
    /// return series: the best tree first, then up to `OVERFIT_TRIALS` valid
    /// trees spread over every generation, for `overfit::pbo` and the SPA test: both assume every
    /// tried variant, and the final population alone is the survivors of the
    /// selection. Copies of a tree (or trees that trade alike) would tie with
    /// the in-sample best and bias PBO up.
    pub returns: Vec<Vec<f64>>,
}

/// Simulate a strategy on the market's window, after tax.
pub fn run_strategy(s: &Strategy, m: &Market, costs: &RunCosts) -> Result<SimResult, String> {
    crate::run(m, &s.weights(m)?, s.rebalance.clone(), costs)
}

/// The objectives (see `Fitness`); the score aggregates the historical
/// members of the training set (all members with `Members::All`), the
/// resampled ones give `Fitness::resampled`.
pub fn fitness(s: &Strategy, train: &Market, cfg: &GpConfig) -> Fitness {
    let size = -(s.root.node_count() as f64);
    let extra = cfg.search.resampled_objective;
    let invalid = Fitness {
        objectives: [INVALID, INVALID, size, INVALID][..3 + usize::from(extra)].to_vec(),
        sharpe: f64::NAN,
        resampled: None,
        members: Vec::new(),
    };
    let Ok(res) = run_strategy(s, train, &cfg.costs) else {
        return invalid;
    };
    let scores = |ms: &[Market]| -> Result<Vec<f64>, String> {
        ms.iter()
            .map(|p| {
                Ok(score(
                    &run_strategy(s, p, &cfg.costs)?,
                    p,
                    cfg.objective,
                    cfg.max_dd,
                ))
            })
            .collect()
    };
    let (Ok(history), Ok(resampled)) = (
        scores(&cfg.training.history),
        scores(&cfg.training.resampled),
    ) else {
        return invalid;
    };
    let scored: Vec<f64> = match cfg.search.score_members {
        Members::History if !history.is_empty() => history.clone(),
        _ => [&history[..], &resampled[..]].concat(),
    };
    let objective = if scored.is_empty() {
        score(&res, train, cfg.objective, cfg.max_dd)
    } else {
        aggregate(&scored, cfg.aggregate)
    };
    let kpi = (!resampled.is_empty()).then(|| aggregate(&resampled, cfg.aggregate));
    let mdd = res.net.max_drawdown;
    let mut objectives = vec![objective, if mdd.is_finite() { mdd } else { INVALID }, size];
    if extra {
        objectives.push(kpi.filter(|k| k.is_finite()).unwrap_or(INVALID));
    }
    Fitness {
        objectives,
        sharpe: res.net.sharpe,
        resampled: kpi,
        members: [history, resampled].concat(),
    }
}

/// Fitness of `pop[range]`.
pub fn evaluate_range(
    pop: &[Strategy],
    range: Range<usize>,
    train: &Market,
    cfg: &GpConfig,
) -> Vec<Fitness> {
    pop[range].iter().map(|s| fitness(s, train, cfg)).collect()
}

fn key(s: &Strategy) -> String {
    format!("{s:?}")
}

/// The GP loop as ask (`pending`) / tell.
#[derive(Clone, Debug)]
pub struct GpState {
    grammar: GrammarConfig,
    template: Template,
    population: usize,
    generations: usize,
    rng: Rng,
    pop: Vec<Individual>,
    offspring: Vec<Strategy>,
    cache: HashMap<String, Fitness>,
    generation: usize,
    sharpes: Vec<f64>,
    /// Every valid evaluated tree, in evaluation order.
    tried: Vec<Strategy>,
    history: Vec<GenerationStats>,
    opts: SearchOptions,
    /// Every valid evaluation, the source of robust scores and regions.
    archive: Archive,
    /// Tree key -> archive index.
    archived: HashMap<String, usize>,
    seed: u64,
    stage: u8,
    tunes: Vec<Tune>,
    /// Per offspring in stage 2, the tune it belongs to.
    owners: Vec<usize>,
}

impl GpState {
    /// Generation 0 is the random initial population (fewer trees if the
    /// template leaves too little open); then `generations` rounds of
    /// offspring, then stage 2. A template without open nodes starts in
    /// stage 2 with its own shape.
    pub fn new(
        grammar: GrammarConfig,
        template: Option<&Strategy>,
        population: usize,
        generations: usize,
        seed: u64,
        opts: SearchOptions,
    ) -> Result<Self, String> {
        if population < 2 {
            return Err("population must be >= 2".into());
        }
        if grammar.assets.is_empty() {
            return Err("the grammar needs assets".into());
        }
        let template = match template {
            Some(t) => Template::new(t, &grammar)?,
            None => Template::free(&grammar),
        };
        let mut rng = Rng::new(seed ^ 0x6770);
        let mut offspring: Vec<Strategy> = Vec::new();
        for _ in 0..population * 20 {
            if offspring.len() == population || !template.has_slots() {
                break;
            }
            let s = template.random(&grammar, &mut rng);
            if !offspring.contains(&s) {
                offspring.push(s);
            }
        }
        let mut state = GpState {
            grammar,
            template,
            population,
            generations,
            rng,
            pop: Vec::new(),
            offspring,
            cache: HashMap::new(),
            generation: 0,
            sharpes: Vec::new(),
            tried: Vec::new(),
            history: Vec::new(),
            archive: Archive::with(&opts.robust, opts.stage2_budget.max(1)),
            archived: HashMap::new(),
            opts,
            seed,
            stage: 1,
            tunes: Vec::new(),
            owners: Vec::new(),
        };
        if !state.template.has_slots() {
            let closed = state.template.closed();
            state.start_stage2(vec![closed]);
        }
        Ok(state)
    }

    /// 1 during the generations, 2 while tuning shapes.
    pub fn stage(&self) -> u8 {
        self.stage
    }

    /// Per tuned shape: trials asked, the budget, whether its region is stable.
    pub fn stage2(&self) -> Vec<(String, usize, usize, bool)> {
        self.tunes
            .iter()
            .map(|t| (t.shape.clone(), t.asked, t.budget, t.calm >= 2))
            .collect()
    }

    /// Stage 2 over the shapes of `bases` (one tree each).
    fn start_stage2(&mut self, bases: Vec<Strategy>) {
        self.stage = 2;
        let budget = self.opts.stage2_budget.max(1);
        for (i, base) in bases.into_iter().enumerate() {
            let nums = self.numbers(&base);
            let d = nums.len();
            let seed = self.seed.wrapping_add(1 + i as u64);
            let (coverage, budget) = if d == 0 {
                (vec![Vec::new()], 1)
            } else {
                match self.opts.sampling {
                    Sampling::Uniform => {
                        let levels: Vec<usize> = nums.iter().map(|n| self.levels(n)).collect();
                        let total = levels.iter().try_fold(1usize, |t, &l| t.checked_mul(l));
                        let g = match total {
                            Some(t) if t <= budget => grid(&levels),
                            _ => grid_sample(&levels, budget, seed),
                        };
                        let b = g.len().min(budget);
                        (g, b)
                    }
                    Sampling::Adaptive => {
                        let mut points = Kronecker::new(d, seed);
                        let n = (budget / 3).max(1);
                        ((0..n).map(|_| points.next_point()).collect(), budget)
                    }
                }
            };
            self.tunes.push(Tune {
                shape: Template::shape(&base, &nums),
                base,
                nums,
                coverage,
                next: 0,
                study: Study::new(seed),
                asked: 0,
                budget,
                centre: None,
                calm: 0,
            });
        }
        self.next_batch();
    }

    /// Grid levels of a number under `Sampling::Uniform`.
    fn levels(&self, n: &Number) -> usize {
        let span = n.hi - n.lo;
        if span <= 0.0 {
            return 1;
        }
        let step = match &self.opts.step {
            Some(Step::Share(x)) => x * span,
            Some(Step::Each(m)) => m.get(&n.id()).copied().unwrap_or(0.1 * span),
            None => 0.1 * span,
        };
        let step = if n.int { step.max(1.0) } else { step };
        if step <= 0.0 || !step.is_finite() {
            return 1;
        }
        (span / step + 1e-9).floor() as usize + 1
    }

    /// The best distinct shapes of the archive by robust score, one tree
    /// each (its most robust), shapes without numbers left out.
    fn best_shapes(&self, k: usize) -> Vec<(usize, usize)> {
        let nb = self.opts.robust.neighbours;
        let mut shapes: Vec<(usize, f64, usize)> = (0..self.archive.n_shapes())
            .filter_map(|s| {
                let pts = self.archive.of_shape(s);
                let best = *pts.iter().max_by(|&&a, &&b| {
                    let p = self.archive.points();
                    p[a].robust().total_cmp(&p[b].robust())
                })?;
                (!self.archive.points()[best].norm.is_empty())
                    .then(|| (s, self.archive.best_robust(s, nb), best))
            })
            .collect();
        shapes.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        shapes.into_iter().take(k).map(|(s, _, i)| (s, i)).collect()
    }

    /// Round-robin over the shapes still within budget: each gets an equal
    /// share of a batch (population trees), first its coverage points, then
    /// TPE suggestions; adaptive batches keep up to 30 % for jittered
    /// neighbours of the shape's thin points.
    fn next_batch(&mut self) {
        let active: Vec<usize> = (0..self.tunes.len())
            .filter(|&t| self.tunes[t].asked < self.tunes[t].budget)
            .collect();
        self.offspring.clear();
        self.owners.clear();
        if active.is_empty() {
            return;
        }
        let chunk = self.population.div_ceil(active.len()).max(1);
        let mut jittered = 0;
        for t in active {
            let n = chunk.min(self.tunes[t].budget - self.tunes[t].asked);
            let mut batch: Vec<Strategy> = Vec::new();
            if self.opts.sampling == Sampling::Adaptive && n > 1 {
                if let Some(s) = self.archive.shape_id(&self.tunes[t].shape) {
                    let pts = self.archive.of_shape(s).to_vec();
                    batch = self.jitters(pts, (JITTER_SHARE * n as f64) as usize);
                    jittered += batch.len();
                }
            }
            let tune = &mut self.tunes[t];
            while batch.len() < n {
                let x = if tune.next < tune.coverage.len() {
                    tune.next += 1;
                    tune.coverage[tune.next - 1].clone()
                } else if self.opts.sampling == Sampling::Uniform {
                    break;
                } else {
                    let mut trial = tune.study.ask();
                    (0..tune.nums.len())
                        .map(|i| trial.suggest_float(&format!("x{i}"), 0.0, 1.0))
                        .collect()
                };
                let values: Vec<f64> = tune
                    .nums
                    .iter()
                    .zip(&x)
                    .map(|(n, x)| n.denorm(*x))
                    .collect();
                batch.push(Template::with_values(&tune.base, &tune.nums, &values));
            }
            if batch.len() < n {
                tune.budget = tune.asked + batch.len();
            }
            tune.asked += batch.len();
            self.owners.extend(std::iter::repeat_n(t, batch.len()));
            self.offspring.extend(batch);
        }
        if let Some(h) = self.history.last_mut() {
            h.jittered = jittered;
        }
    }

    /// After a stage-2 round: TPE learns the scores, each shape's region
    /// centre is compared with the last round's.
    fn learn(&mut self) {
        let offspring = std::mem::take(&mut self.offspring);
        for (s, &t) in offspring.iter().zip(&self.owners) {
            let f = &self.cache[&key(s)];
            let tune = &mut self.tunes[t];
            let params = Template::values(s, &tune.nums)
                .iter()
                .zip(&tune.nums)
                .enumerate()
                .map(|(i, (v, n))| (format!("x{i}"), n.norm(*v)))
                .collect();
            tune.study.record(params, f.objectives[0]);
        }
        self.offspring = offspring;
        let k = self.opts.robust.neighbours;
        for t in 0..self.tunes.len() {
            let Some(s) = self.archive.shape_id(&self.tunes[t].shape) else {
                continue;
            };
            let (h, delta) = (self.archive.radius(s), self.delta(s));
            let Some(c) = self.archive.regions(s, k, delta).into_iter().next() else {
                continue;
            };
            let centre = self.archive.points()[c.centre].norm.clone();
            let tune = &mut self.tunes[t];
            let moved = tune.centre.as_ref().map(|old| {
                old.iter()
                    .zip(&centre)
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0, f64::max)
            });
            tune.calm = match moved {
                Some(m) if m < h / 2.0 => tune.calm + 1,
                _ => 0,
            };
            tune.centre = Some(centre);
        }
    }

    /// The depth when the noise is lower: 0.5 pp for CAGR, else 5 % of the
    /// archive's spread of scores.
    fn floor_delta(&self) -> f64 {
        if self.opts.objective == Objective::Cagr {
            return 0.005;
        }
        let (lo, hi) = self
            .archive
            .points()
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
                (lo.min(p.score), hi.max(p.score))
            });
        if hi > lo {
            0.05 * (hi - lo)
        } else {
            0.0
        }
    }

    /// How far below a shape's best robust score its region reaches: as
    /// given, else the larger of `floor_delta` and the shape's noise.
    pub fn delta(&self, shape: usize) -> f64 {
        self.opts.robust.delta.unwrap_or_else(|| {
            self.floor_delta()
                .max(self.archive.noise(shape, self.opts.robust.neighbours, None))
        })
    }

    /// (member, depth) per era, when the shape's points carry era scores.
    fn era_depths(&self, shape: usize) -> Vec<(usize, f64)> {
        let have = self
            .archive
            .of_shape(shape)
            .first()
            .map_or(0, |&i| self.archive.points()[i].members.len());
        if have < ERAS.end {
            return Vec::new();
        }
        let k = self.opts.robust.neighbours;
        ERAS.map(|m| {
            let d = self.opts.robust.delta.unwrap_or_else(|| {
                self.floor_delta()
                    .max(self.archive.noise(shape, k, Some(m)))
            });
            (m, d)
        })
        .collect()
    }

    /// The archive's components of a shape as regions (`eras` as from
    /// `era_depths`, `best` the shape's best per era).
    fn as_regions(
        &self,
        comps: Vec<crate::robust::Component>,
        nums: &[Number],
        eras: &[(usize, f64)],
        best: &[f64],
    ) -> Vec<Region> {
        let pts = self.archive.points();
        comps
            .into_iter()
            .map(|c| {
                let p = &pts[c.centre];
                let era: Vec<f64> = eras.iter().map(|&(m, _)| p.robust_member(m)).collect();
                let limits = nums
                    .iter()
                    .enumerate()
                    .map(|(j, n)| {
                        let (Some(&lo), Some(&hi)) = (c.lo.get(j), c.hi.get(j)) else {
                            return None;
                        };
                        let tol = 0.01 * (n.hi - n.lo);
                        if n.hi <= n.lo {
                            None
                        } else if hi >= n.hi - tol && !(n.weight && n.hi >= 1.0) {
                            Some(Limit::High)
                        } else if lo <= n.lo + tol && !(n.weight && n.lo <= 0.0) {
                            Some(Limit::Low)
                        } else {
                            None
                        }
                    })
                    .collect();
                Region {
                    intervals: c.lo.iter().copied().zip(c.hi.iter().copied()).collect(),
                    limits,
                    size: c.members.len(),
                    centre: p.strategy.clone(),
                    robust: p.robust(),
                    score: p.score,
                    dd: p.dd,
                    every_era: era
                        .iter()
                        .zip(eras)
                        .zip(best)
                        .all(|((v, (_, d)), b)| *v >= b - d),
                    eras: era,
                }
            })
            .collect()
    }

    /// The regions of the tuned shapes (before stage 2: of the archive's
    /// best shapes), most robust shape first. The suggested rule is the
    /// centre of the first shape's first (largest) component.
    pub fn regions(&self) -> Vec<ShapeRegions> {
        let k = self.opts.robust.neighbours;
        let shapes: Vec<(usize, Option<&Tune>)> = if self.tunes.is_empty() {
            self.best_shapes(self.opts.shapes.max(1))
                .into_iter()
                .map(|(s, _)| (s, None))
                .collect()
        } else {
            self.tunes
                .iter()
                .filter_map(|t| self.archive.shape_id(&t.shape).map(|s| (s, Some(t))))
                .collect()
        };
        let pts = self.archive.points();
        let mut out: Vec<ShapeRegions> = shapes
            .into_iter()
            .map(|(s, tune)| {
                let first = &pts[self.archive.of_shape(s)[0]].strategy;
                let numbers = tune.map_or_else(|| self.numbers(first), |t| t.nums.clone());
                let delta = self.delta(s);
                let eras = self.era_depths(s);
                let best: Vec<f64> = eras
                    .iter()
                    .map(|&(m, _)| self.archive.best_member(s, k, m))
                    .collect();
                let components =
                    self.as_regions(self.archive.regions(s, k, delta), &numbers, &eras, &best);
                let (mut every_era, mut era_slack) = (Vec::new(), 0.0);
                if !eras.is_empty() {
                    let mut comps = self.archive.regions_in(s, k, delta, &eras);
                    if comps.is_empty() {
                        era_slack = self.archive.era_slack(s, k, &eras).max(0.0);
                        let wider: Vec<(usize, f64)> = eras
                            .iter()
                            .map(|&(m, d)| (m, d + era_slack + 1e-12))
                            .collect();
                        comps = self.archive.regions_in(s, k, f64::INFINITY, &wider);
                    }
                    every_era = self.as_regions(comps, &numbers, &eras, &best);
                }
                ShapeRegions {
                    shape: self.archive.shape_key(s).to_string(),
                    numbers,
                    components,
                    trials: self.archive.of_shape(s).len(),
                    best_robust: self.archive.best_robust(s, k),
                    tuned: tune.is_some(),
                    stable: tune.is_some_and(|t| t.calm >= 2),
                    delta,
                    radius: self.archive.radius(s),
                    eras: eras.iter().map(|e| e.0).collect(),
                    era_delta: eras.iter().map(|e| e.1).collect(),
                    era_best: best,
                    every_era,
                    era_slack,
                }
            })
            .collect();
        out.sort_by(|a, b| b.best_robust.total_cmp(&a.best_robust));
        out
    }

    /// The archive shape of `s` and its numbers; None when no evaluated
    /// tree has the shape.
    fn place(&self, s: &Strategy) -> Option<(usize, Vec<Number>)> {
        let a = &self.archive;
        (0..a.n_shapes()).find_map(|id| {
            let rep = &a.points()[*a.of_shape(id).first()?].strategy;
            let nums = self.numbers(rep);
            (Template::fits(s, &nums) && Template::shape(s, &nums) == a.shape_key(id))
                .then_some((id, nums))
        })
    }

    /// One number at a time moved over `steps` even values of its range
    /// and its own value, the others kept at `s`'s; the archive shape and,
    /// per trial, the number's index, its value as the tree holds it (a
    /// weights node is capped at a sum of 1, which scales its other weights)
    /// and the tree. Copies are left out. None when the shape of `s` is not
    /// in the archive.
    #[allow(clippy::type_complexity)]
    pub fn sweep(
        &self,
        s: &Strategy,
        steps: usize,
    ) -> Option<(usize, Vec<Number>, Vec<(usize, f64, Strategy)>)> {
        let (id, nums) = self.place(s)?;
        let base = Template::values(s, &nums);
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        let n_steps = steps.max(2);
        for (j, n) in nums.iter().enumerate() {
            let at = (0..n_steps)
                .map(|k| n.lo + (n.hi - n.lo) * k as f64 / (n_steps - 1) as f64)
                .chain([base[j]]);
            for x in at {
                let mut v = base.clone();
                v[j] = x;
                let t = Template::with_values(s, &nums, &v);
                if seen.insert((j, key(&t))) {
                    out.push((j, Template::values(&t, &nums)[j], t));
                }
            }
        }
        Some((id, nums, out))
    }

    /// Where `s` lies among the archive's points of its shape; None when no
    /// evaluated tree has its shape. Needs no evaluation of `s`.
    pub fn locate(&self, s: &Strategy) -> Option<Located> {
        let a = &self.archive;
        let (id, numbers) = self.place(s)?;
        let values = Template::values(s, &numbers);
        let norm: Vec<f64> = numbers
            .iter()
            .zip(&values)
            .map(|(n, v)| n.norm(*v))
            .collect();
        let near = a.around(id, &norm);
        let pts = a.points();
        let mean =
            |f: &dyn Fn(usize) -> f64| near.iter().map(|&i| f(i)).sum::<f64>() / near.len() as f64;
        let robust = (!near.is_empty()).then(|| mean(&|i| pts[i].score));
        let eras = if near.is_empty() {
            Vec::new()
        } else {
            self.era_depths(id)
                .iter()
                .map(|&(m, _)| mean(&|i| pts[i].members.get(m).copied().unwrap_or(f64::NAN)))
                .collect()
        };
        let shape_pts = a.of_shape(id);
        let rank = robust.map(|r| {
            shape_pts.iter().filter(|&&i| pts[i].robust() > r).count() as f64
                / shape_pts.len() as f64
        });
        let k = self.opts.robust.neighbours;
        let region = a
            .regions(id, k, self.delta(id))
            .iter()
            .enumerate()
            .map(|(c, comp)| {
                let d = comp
                    .members
                    .iter()
                    .map(|&i| Archive::dist(&pts[i].norm, &norm))
                    .fold(f64::INFINITY, f64::min);
                let outside = values
                    .iter()
                    .enumerate()
                    .filter(|&(j, v)| *v < comp.lo[j] - 1e-9 || *v > comp.hi[j] + 1e-9)
                    .map(|(j, _)| j)
                    .collect();
                (d, (c, d <= a.radius(id), outside))
            })
            .min_by(|x, y| x.0.total_cmp(&y.0))
            .map(|(_, r)| r);
        Some(Located {
            shape: a.shape_key(id).to_string(),
            numbers,
            values,
            neighbours: near.len(),
            robust,
            eras,
            rank,
            score: self.archived.get(&key(s)).map(|&i| pts[i].score),
            region,
        })
    }

    pub fn archive(&self) -> &Archive {
        &self.archive
    }

    /// The numbers the search moves in `s` (a tree of this search).
    pub fn numbers(&self, s: &Strategy) -> Vec<Number> {
        self.template.numbers(s, &self.grammar)
    }

    fn archive_push(&mut self, s: &Strategy, f: &Fitness) {
        if f.objectives[0] <= INVALID || !f.sharpe.is_finite() {
            return;
        }
        let nums = self.numbers(s);
        let values = Template::values(s, &nums);
        let norm = nums.iter().zip(&values).map(|(n, v)| n.norm(*v)).collect();
        let i = self.archive.push(
            &Template::shape(s, &nums),
            s.clone(),
            values,
            norm,
            f.objectives[0],
            f.objectives[1],
            f.sharpe,
            f.members.clone(),
        );
        self.archived.insert(key(s), i);
    }

    /// The three objectives of `f` and the tree's current robust score.
    fn with_robust(&self, s: &Strategy, f: &Fitness) -> Fitness {
        let robust = match self.archived.get(&key(s)) {
            Some(&i) => self.archive.points()[i].robust(),
            None => INVALID,
        };
        let base = 3 + usize::from(self.opts.resampled_objective);
        let mut objectives = f.objectives[..base].to_vec();
        objectives.push(robust);
        Fitness {
            objectives,
            ..f.clone()
        }
    }

    pub fn done(&self) -> bool {
        self.stage == 2 && self.offspring.is_empty()
    }

    /// The not yet evaluated offspring, each once, in a fixed order.
    pub fn pending(&self) -> Vec<Strategy> {
        let mut out: Vec<Strategy> = Vec::new();
        for s in &self.offspring {
            if !self.cache.contains_key(&key(s)) && !out.contains(s) {
                out.push(s.clone());
            }
        }
        out
    }

    /// The fitness of `pending()`, in its order; breeds the next offspring.
    pub fn tell(&mut self, fitness: Vec<Fitness>) -> Result<(), String> {
        let pending = self.pending();
        if fitness.len() != pending.len() {
            return Err(format!(
                "{} fitness values for {} pending trees",
                fitness.len(),
                pending.len()
            ));
        }
        for (s, f) in pending.iter().zip(fitness) {
            if f.sharpe.is_finite() {
                self.sharpes.push(f.sharpe);
                self.tried.push(s.clone());
            }
            self.archive_push(s, &f);
            self.cache.insert(key(s), f);
        }
        let mut combined = std::mem::take(&mut self.pop);
        for s in std::mem::take(&mut self.offspring) {
            if !combined.iter().any(|i| i.strategy == s) {
                let fitness = self.cache[&key(&s)].clone();
                combined.push(Individual {
                    strategy: s,
                    fitness,
                });
            }
        }
        for ind in &mut combined {
            ind.fitness = self.with_robust(&ind.strategy, &ind.fitness);
        }
        let f: Vec<Vec<f64>> = combined
            .iter()
            .map(|i| i.fitness.objectives.clone())
            .collect();
        let keep = nsga2::select(&f, self.population);
        self.pop = keep.into_iter().map(|i| combined[i].clone()).collect();
        self.history.push(GenerationStats {
            generation: self.generation,
            best: self
                .pop
                .iter()
                .map(|i| i.fitness.objectives[0])
                .fold(f64::NEG_INFINITY, f64::max),
            front_size: self.front().len(),
            evaluated: pending.len(),
            jittered: 0,
            stage: self.stage,
        });
        self.generation += 1;
        if self.stage == 2 {
            self.learn();
            self.next_batch();
        } else if self.generation <= self.generations {
            self.breed();
        } else {
            let bases: Vec<Strategy> = self
                .best_shapes(self.opts.shapes)
                .into_iter()
                .map(|(_, i)| self.archive.points()[i].strategy.clone())
                .collect();
            if bases.is_empty() {
                self.stage = 2;
                self.offspring.clear();
            } else {
                self.start_stage2(bases);
            }
        }
        Ok(())
    }

    fn breed(&mut self) {
        let f: Vec<Vec<f64>> = self
            .pop
            .iter()
            .map(|i| i.fitness.objectives.clone())
            .collect();
        let (rank, crowd) = nsga2::rank_and_crowding(&f);
        let n = self.pop.len();
        let tournament = |rng: &mut Rng| {
            let (a, b) = (rng.below(n), rng.below(n));
            if rank[a] < rank[b] || (rank[a] == rank[b] && crowd[a] >= crowd[b]) {
                a
            } else {
                b
            }
        };
        let progress = self.generation.saturating_sub(1) as f64 / self.generations.max(1) as f64;
        let sigma = ops::SIGMA - (ops::SIGMA - SIGMA_END) * progress.min(1.0);
        let members: Vec<usize> = self
            .pop
            .iter()
            .filter_map(|i| self.archived.get(&key(&i.strategy)).copied())
            .collect();
        let mut children = self.jitters(members, (JITTER_SHARE * self.population as f64) as usize);
        if let Some(h) = self.history.last_mut() {
            h.jittered = children.len();
        }
        while children.len() < self.population {
            let a = &self.pop[tournament(&mut self.rng)].strategy;
            if self.rng.uniform() < 0.6 {
                let b = &self.pop[tournament(&mut self.rng)].strategy;
                let (x, y) = self.template.crossover(a, b, &self.grammar, &mut self.rng);
                children.push(x);
                if children.len() < self.population {
                    children.push(y);
                }
            } else {
                children.push(
                    self.template
                        .mutate_with(a, &self.grammar, sigma, &mut self.rng),
                );
            }
        }
        self.offspring = children;
    }

    /// Up to `budget` jittered copies (each number uniform within the
    /// radius) of the archive points `of`, most robust first, whose robust
    /// score rests on fewer than `neighbours` points; trees already
    /// evaluated are skipped.
    fn jitters(&mut self, mut of: Vec<usize>, budget: usize) -> Vec<Strategy> {
        let k = self.opts.robust.neighbours;
        let mut out: Vec<Strategy> = Vec::new();
        {
            let pts = self.archive.points();
            of.retain(|&i| pts[i].neighbours() < k && !pts[i].norm.is_empty());
            of.sort_by(|&a, &b| pts[b].robust().total_cmp(&pts[a].robust()).then(a.cmp(&b)));
        }
        for p in of {
            let point = &self.archive.points()[p];
            let h = self.archive.radius(point.shape);
            let (s, norm, have) = (
                point.strategy.clone(),
                point.norm.clone(),
                point.neighbours(),
            );
            let nums = self.numbers(&s);
            for _ in have..k {
                if out.len() >= budget {
                    return out;
                }
                for _ in 0..5 {
                    let x: Vec<f64> = norm
                        .iter()
                        .zip(&nums)
                        .map(|(x, n)| n.denorm(x + h * (2.0 * self.rng.uniform() - 1.0)))
                        .collect();
                    let c = Template::with_values(&s, &nums, &x);
                    if !self.cache.contains_key(&key(&c)) && !out.contains(&c) {
                        out.push(c);
                        break;
                    }
                }
            }
        }
        out
    }

    /// The first non-dominated front over the rule's own objectives (not
    /// the robust score, which only steers selection: near copies of a tree
    /// differ in it), by first objective descending, one tree per objective
    /// vector (the most robust): equal points do not dominate each other,
    /// and trees differing only in what the objectives cannot see (e.g. the
    /// band of a single-asset holding) would otherwise fill the front.
    pub fn front(&self) -> Vec<Individual> {
        let base = 3 + usize::from(self.opts.resampled_objective);
        let own = |i: &Individual| i.fitness.objectives[..base].to_vec();
        let robust = |i: &Individual| i.fitness.objectives.last().copied().unwrap_or(INVALID);
        let f: Vec<Vec<f64>> = self.pop.iter().map(own).collect();
        let mut first: Vec<&Individual> = nsga2::fronts(&f)
            .first()
            .into_iter()
            .flatten()
            .map(|&i| &self.pop[i])
            .collect();
        first.sort_by(|a, b| robust(b).total_cmp(&robust(a)));
        let mut front: Vec<Individual> = Vec::new();
        for ind in first {
            if !front.iter().any(|j| own(j) == own(ind)) {
                front.push(ind.clone());
            }
        }
        front.sort_by(|a, b| b.fitness.objectives[0].total_cmp(&a.fitness.objectives[0]));
        front
    }

    /// Net Sharpe of every valid evaluated tree.
    pub fn sharpes(&self) -> &[f64] {
        &self.sharpes
    }

    pub fn n_evaluated(&self) -> usize {
        self.cache.len()
    }

    pub fn history(&self) -> &[GenerationStats] {
        &self.history
    }

    /// The front, its best member and that member's deflated Sharpe on
    /// `train` over every evaluated tree.
    pub fn result(&self, train: &Market, cfg: &GpConfig) -> Result<GpResult, String> {
        let front = self.front();
        let best = front.first().cloned().ok_or("the GP has not run")?;
        let res = run_strategy(&best.strategy, train, &cfg.costs)?;
        let rate = train
            .cash_rate
            .as_ref()
            .map(|r| &r[train.start..train.window_end()]);
        let dates = &train.dates[train.start..train.window_end()];
        let k = self.tried.len().min(OVERFIT_TRIALS);
        let mut returns: Vec<Vec<f64>> = Vec::new();
        // The pick first: PBO and SPA are about the rule the search chose.
        for r in std::iter::once(res.clone()).chain(
            (0..k)
                .map(|i| &self.tried[i * self.tried.len() / k])
                .filter_map(|s| run_strategy(s, train, &cfg.costs).ok()),
        ) {
            let flows = r.flows.iter().any(|x| *x != 0.0).then_some(&r.flows[..]);
            let bars: Vec<f64> = growth_index(&r.equity, flows)
                .windows(2)
                .map(|w| w[1] / w[0] - 1.0)
                .collect();
            if !returns.contains(&bars) {
                returns.push(bars);
            }
        }
        Ok(GpResult {
            deflated_sharpe: deflated_sharpe_of_equity(&res.equity, dates, rate, &self.sharpes),
            front,
            best,
            n_evaluated: self.n_evaluated(),
            history: self.history.clone(),
            returns,
        })
    }
}

/// Run the GP on `train`'s window; `on_generation` sees each generation.
pub fn evolve(
    train: &Market,
    cfg: &GpConfig,
    mut on_generation: impl FnMut(&GenerationStats),
) -> Result<GpResult, String> {
    if let Some(t) = &cfg.template {
        t.check(train)?;
    }
    let mut state = GpState::new(
        cfg.grammar.clone(),
        cfg.template.as_ref(),
        cfg.population,
        cfg.generations,
        cfg.seed,
        cfg.search.clone(),
    )?;
    while !state.done() {
        let pending = state.pending();
        let fit = evaluate_range(&pending, 0..pending.len(), train, cfg);
        state.tell(fit)?;
        on_generation(state.history().last().unwrap());
    }
    state.result(train, cfg)
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct GpFoldRow {
    pub fold: usize,
    pub train: String,
    pub test: String,
    pub best: Strategy,
    pub train_score: f64,
    pub deflated_sharpe: f64,
    pub n_evaluated: usize,
    pub front_size: usize,
    /// "chosen" first, then the benchmarks.
    pub runs: Vec<TestRun>,
}

fn span(m: &Market) -> String {
    let d = &m.dates[m.start..m.window_end()];
    format!("{}..{}", d[0], d[d.len() - 1])
}

fn test_run(name: &str, s: &Strategy, test: &Market, costs: &RunCosts) -> Result<TestRun, String> {
    let res = run_strategy(s, test, costs)?;
    let d = &test.dates[test.start..test.window_end()];
    let years = (d[d.len() - 1].days() - d[0].days()) as f64 / 365.25;
    Ok(TestRun {
        name: name.to_string(),
        cagr: (res.liquidation_value / res.equity[0]).powf(1.0 / years) - 1.0,
        sharpe: res.net.sharpe,
        max_drawdown: res.net.max_drawdown,
    })
}

/// Evolve on each fold's training window (seed + fold index) and run the
/// best tree unchanged on its test window, next to `benchmarks`. With
/// `bench` each fold scores on its own training set (the whole training
/// window, no holdout carved out of it); else on its training window alone
/// (`cfg.training` is ignored: built on another window, it could reach into
/// the fold's test period).
pub fn walk_forward(
    m: &Market,
    folds: &[Fold],
    cfg: &GpConfig,
    benchmarks: &[(String, Strategy)],
    bench: Option<&BenchSpec>,
) -> Result<Vec<GpFoldRow>, String> {
    let mut rows = Vec::new();
    for (k, fold) in folds.iter().enumerate() {
        let (train, test) = fold_markets(m, fold)?;
        let training = match bench {
            Some(b) => training_set(
                &train,
                &BenchSpec {
                    split: Some(fold.test_start),
                    seed: b.seed + k as u64,
                    ..b.clone()
                },
            ),
            None => TrainingSet::default(),
        };
        let fold_cfg = GpConfig {
            seed: cfg.seed + k as u64,
            training,
            ..cfg.clone()
        };
        let res = evolve(&train, &fold_cfg, |_| {})?;
        let mut runs = vec![test_run("chosen", &res.best.strategy, &test, &cfg.costs)?];
        for (name, s) in benchmarks {
            runs.push(test_run(name, s, &test, &cfg.costs)?);
        }
        rows.push(GpFoldRow {
            fold: k,
            train: span(&train),
            test: span(&test),
            train_score: res.best.fitness.objectives[0],
            best: res.best.strategy,
            deflated_sharpe: res.deflated_sharpe,
            n_evaluated: res.n_evaluated,
            front_size: res.front.len(),
            runs,
        });
    }
    Ok(rows)
}
