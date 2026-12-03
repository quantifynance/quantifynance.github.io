//! Combinatorial purged cross-validation of the search itself (López de
//! Prado 2018, ch. 12): the training part is cut into `groups` blocks; every
//! choice of `test_groups` of them is one split, the search runs on the
//! other blocks and its best tree on the chosen ones. The test blocks of the
//! splits join into C(groups - 1, test_groups - 1) complete histories, each
//! out of sample in every block. A history is one run: the depot carries over
//! from block to block, each block's pick setting the targets on its bars, and
//! everything is sold once, at the end.

use serde::{Deserialize, Serialize};

use quantifynance_core::bootstrap::{common_bars, resampled_portfolio_with};
use quantifynance_core::engine::{Market, RebalanceRule};
use quantifynance_core::metrics::{compute_all, growth_index};
use quantifynance_core::tree::Strategy;

use super::{evolve, GpConfig};
use crate::bench::{training_set, BenchSpec};
use crate::{RunCosts, TestRun};

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Cpcv {
    pub groups: usize,
    pub test_groups: usize,
    /// Share of the training part's bars dropped from the start of a
    /// training block that follows a test block (serial correlation).
    pub embargo: f64,
}

impl Default for Cpcv {
    fn default() -> Self {
        Cpcv {
            groups: 6,
            test_groups: 2,
            embargo: 0.01,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CpcvSplit {
    pub split: usize,
    /// The test blocks (0-based).
    pub test: Vec<usize>,
    pub best: Strategy,
    pub train_score: f64,
    pub deflated_sharpe: f64,
    pub n_evaluated: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CpcvPath {
    pub path: usize,
    /// The split whose pick ran in each block.
    pub splits: Vec<usize>,
    /// "chosen" first, then the benchmarks.
    pub runs: Vec<TestRun>,
}

/// The test blocks of every split, in lexicographic order.
pub fn splits(groups: usize, k: usize) -> Vec<Vec<usize>> {
    fn rec(from: usize, n: usize, k: usize, cur: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        if cur.len() == k {
            out.push(cur.clone());
            return;
        }
        for g in from..n {
            cur.push(g);
            rec(g + 1, n, k, cur, out);
            cur.pop();
        }
    }
    let mut out = Vec::new();
    rec(0, groups, k, &mut Vec::new(), &mut out);
    out
}

/// Bar edges of the blocks over the window: `groups` + 1 indices.
fn edges(m: &Market, groups: usize) -> Vec<usize> {
    let (s, e) = (m.start, m.window_end());
    (0..=groups).map(|g| s + (e - s) * g / groups).collect()
}

fn check(m: &Market, c: &Cpcv) -> Result<(), String> {
    if c.test_groups == 0 || c.test_groups >= c.groups {
        return Err(format!(
            "cpcv: test_groups must be in 1..{}, got {}",
            c.groups, c.test_groups
        ));
    }
    if (m.window_end() - m.start) / c.groups < 60 {
        return Err(format!(
            "cpcv: the training part is too short for {} blocks",
            c.groups
        ));
    }
    Ok(())
}

/// The training blocks of a split joined into one history: the window's
/// first dates carry the bar returns of the training blocks in order, each
/// block after a test block without its first `embargo` bars.
fn training_market(m: &Market, c: &Cpcv, test: &[usize]) -> Market {
    let ed = edges(m, c.groups);
    let s = m.start;
    let embargo = ((m.window_end() - s) as f64 * c.embargo).round() as usize;
    let mut idx = Vec::new();
    for g in (0..c.groups).filter(|g| !test.contains(g)) {
        let skip = if g > 0 && test.contains(&(g - 1)) {
            embargo
        } else {
            0
        };
        let (a, b) = (ed[g] + skip, ed[g + 1] - 1);
        idx.extend((a.min(b)..b).map(|t| t - s));
    }
    // Only the years every asset shares (`bootstrap::common_bars`): a block
    // before an asset listed would leave it in cash for the whole history.
    let common = common_bars(m);
    if common.len() < m.window_end() - s - 1 {
        idx.retain(|j| common.binary_search(j).is_ok());
    }
    let joined = Market {
        end: Some(s + idx.len() + 1),
        ..m.clone()
    };
    resampled_portfolio_with(&joined, &idx)
}

/// Bar returns of the targets `w` (T x N) over `m`'s window, time-weighted;
/// the last one includes the tax if everything is sold at the end.
fn window_returns(
    m: &Market,
    w: &[f64],
    rebalance: RebalanceRule,
    costs: &RunCosts,
) -> Result<Vec<f64>, String> {
    let res = crate::run(m, w, rebalance, costs)?;
    let flows = res
        .flows
        .iter()
        .any(|x| *x != 0.0)
        .then_some(&res.flows[..]);
    let mut r: Vec<f64> = growth_index(&res.equity, flows)
        .windows(2)
        .map(|w| w[1] / w[0] - 1.0)
        .collect();
    if let (Some(last), Some(eq)) = (r.last_mut(), res.equity.last()) {
        if *eq > 0.0 {
            *last = (1.0 + *last) * res.liquidation_value / eq - 1.0;
        }
    }
    Ok(r)
}

/// Split `only` of `m`'s window (the training part): the search on its
/// training blocks (with `bench`, on their training set, no holdout carved
/// out; seeds + split index) and its best tree on each test block.
pub fn split(
    m: &Market,
    c: &Cpcv,
    cfg: &GpConfig,
    bench: Option<&BenchSpec>,
    only: usize,
) -> Result<CpcvSplit, String> {
    check(m, c)?;
    let test = splits(c.groups, c.test_groups)
        .into_iter()
        .nth(only)
        .ok_or_else(|| format!("cpcv: no split {only}"))?;
    let train = training_market(m, c, &test);
    let training = match bench {
        Some(b) => training_set(
            &train,
            &BenchSpec {
                split: Some(train.dates[train.window_end() - 1].add_days(1)),
                seed: b.seed + only as u64,
                ..b.clone()
            },
        ),
        None => Default::default(),
    };
    let cfg = GpConfig {
        seed: cfg.seed + only as u64,
        training,
        ..cfg.clone()
    };
    let res = evolve(&train, &cfg, |_| {})?;
    Ok(CpcvSplit {
        split: only,
        test,
        train_score: res.best.fitness.objectives[0],
        best: res.best.strategy,
        deflated_sharpe: res.deflated_sharpe,
        n_evaluated: res.n_evaluated,
    })
}

/// The complete histories: path j takes in block g the pick of the j-th
/// split that tests g. Each path is one run over the whole window, the
/// targets of block g's pick on its bars (signals on the real history
/// before), so only what the next pick wants differently is traded and the
/// deferred tax stays deferred; each benchmark is one plain run.
/// Known limit: a path rebalances by its first block's pick's rule.
pub fn paths(
    m: &Market,
    c: &Cpcv,
    done: &[CpcvSplit],
    benchmarks: &[(String, Strategy)],
    costs: &RunCosts,
) -> Result<Vec<CpcvPath>, String> {
    check(m, c)?;
    let all = splits(c.groups, c.test_groups);
    if done.len() != all.len()
        || done
            .iter()
            .enumerate()
            .any(|(k, d)| d.split != k || d.test != all[k])
    {
        return Err(format!("cpcv: expected the {} splits in order", all.len()));
    }
    let ed = edges(m, c.groups);
    let (s, e) = (m.start, m.window_end());
    let n = m.asset_keys.len();
    let measure = |name: &str, r: &[f64]| {
        debug_assert_eq!(r.len(), e - s - 1);
        let mut eq = vec![1.0];
        for x in r {
            eq.push(eq.last().unwrap() * (1.0 + x));
        }
        let rate = m.cash_rate.as_ref().map(|r| &r[s..e]);
        let k = compute_all(&eq, &m.dates[s..e], rate, None);
        TestRun {
            name: name.to_string(),
            cagr: k.cagr,
            sharpe: k.sharpe,
            max_drawdown: k.max_drawdown,
        }
    };
    let bench_runs: Vec<Vec<f64>> = benchmarks
        .iter()
        .map(|(_, st)| window_returns(m, &st.weights(m)?, st.rebalance.clone(), costs))
        .collect::<Result<_, _>>()?;
    let pick_weights: Vec<Vec<f64>> = done
        .iter()
        .map(|d| d.best.weights(m))
        .collect::<Result<_, _>>()?;
    let n_paths = all.iter().filter(|t| t.contains(&0)).count();
    (0..n_paths)
        .map(|j| {
            let picks: Vec<(usize, usize)> = (0..c.groups)
                .map(|g| {
                    let k = (0..all.len())
                        .filter(|k| all[*k].contains(&g))
                        .nth(j)
                        .unwrap();
                    (k, all[k].iter().position(|x| *x == g).unwrap())
                })
                .collect();
            let mut w = pick_weights[picks[0].0].clone();
            for (g, &(k, _)) in picks.iter().enumerate().skip(1) {
                let rows = ed[g] * n..ed[g + 1] * n;
                w[rows.clone()].copy_from_slice(&pick_weights[k][rows]);
            }
            let first = done[picks[0].0].best.rebalance.clone();
            let mut runs = vec![measure("chosen", &window_returns(m, &w, first, costs)?)];
            for ((name, _), r) in benchmarks.iter().zip(&bench_runs) {
                runs.push(measure(name, r));
            }
            Ok(CpcvPath {
                path: j,
                splits: picks.iter().map(|p| p.0).collect(),
                runs,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use quantifynance_core::date::Date;

    /// One asset whose bar t returns 1e-5 * (t + 1): each return names its bar.
    fn market(n: usize) -> Market {
        let mut p = vec![100.0];
        for t in 1..n {
            p.push(p[t - 1] * (1.0 + 1e-5 * t as f64));
        }
        let d0 = Date::new(2000, 1, 3).unwrap();
        Market {
            dates: (0..n).map(|t| d0.add_days(t as i64)).collect(),
            asset_keys: vec!["a".into()],
            prices: p,
            cash_rate: None,
            signal_prices: None,
            start: 50,
            end: Some(n - 30),
        }
    }

    #[test]
    fn every_block_is_tested_once_per_path() {
        let all = splits(6, 2);
        assert_eq!(all.len(), 15);
        for g in 0..6 {
            assert_eq!(all.iter().filter(|t| t.contains(&g)).count(), 5);
        }
    }

    #[test]
    fn a_split_trains_only_on_its_training_blocks_after_the_embargo() {
        let m = market(1300);
        let c = Cpcv::default();
        let test = [1, 4];
        let ed = edges(&m, 6);
        let embargo = ((m.window_end() - m.start) as f64 * c.embargo).round() as usize;
        let joined = training_market(&m, &c, &test);
        let (s, e) = (joined.start, joined.window_end());
        let bars: Vec<usize> = (s..e - 1)
            .map(|t| ((joined.prices[t + 1] / joined.prices[t] - 1.0) / 1e-5).round() as usize - 1)
            .collect();
        for t in &bars {
            let g = (0..6).find(|g| ed[*g] <= *t && *t < ed[g + 1]).unwrap();
            assert!(!test.contains(&g), "bar {t} of test block {g}");
            if test.contains(&(g.wrapping_sub(1))) {
                assert!(*t >= ed[g] + embargo, "bar {t} inside the embargo");
            }
        }
        assert_eq!(
            bars.len(),
            (0..6)
                .filter(|g| !test.contains(g))
                .map(|g| ed[g + 1] - ed[g] - 1)
                .sum::<usize>()
                - 2 * embargo
        );
        assert_eq!(joined.dates[s], m.dates[m.start]);
    }
}
