//! Block-resampled market histories (stationary bootstrap of the bars), and a
//! regime-aware variant (`regime_draw`) that keeps bull and
//! bear phases whole.

use crate::analysis::crisis_windows;
use crate::date::Date;
use crate::engine::Market;
use crate::rng::Rng;

/// One stationary-bootstrap resample of 0..n-1 (Politis & Romano 1994).
///
/// Blocks start at a uniform random index and have geometric lengths with
/// mean `mean_block`; a block that runs past the end wraps to the start.
pub fn stationary_bootstrap_indices(n: usize, mean_block: f64, rng: &mut Rng) -> Vec<usize> {
    stationary_bootstrap_draw(n, n, mean_block, rng)
}

/// `len` indices into 0..n drawn like `stationary_bootstrap_indices`
/// (the same draws when `len` = n).
pub fn stationary_bootstrap_draw(
    n: usize,
    len: usize,
    mean_block: f64,
    rng: &mut Rng,
) -> Vec<usize> {
    if n == 0 {
        return Vec::new();
    }
    let new_block: Vec<bool> = (0..len)
        .map(|t| t == 0 || rng.uniform() < 1.0 / mean_block)
        .collect();
    let n_blocks = new_block.iter().filter(|b| **b).count();
    let starts: Vec<usize> = (0..n_blocks).map(|_| rng.below(n)).collect();
    let mut out = Vec::with_capacity(len);
    let (mut block, mut begin) = (0, 0);
    for (t, new) in new_block.iter().enumerate() {
        if *new && t > 0 {
            block += 1;
            begin = t;
        }
        out.push((starts[block] + t - begin) % n);
    }
    out
}

/// The window's bar returns (indices into its e - s - 1) on which every
/// column priced at the window end, assets and signal prices, has a price on
/// both bars: the years all of them share. Resampling draws only these, so
/// an asset listed inside the window takes part in every resampled history
/// instead of sitting in cash; a series that ended before the window end
/// does not narrow them (it stays unpriced once a bar it lacks is drawn).
/// All bars when no bar qualifies.
pub fn common_bars(m: &Market) -> Vec<usize> {
    let (s, e, n) = (m.start, m.window_end(), m.asset_keys.len());
    let series: Vec<&[f64]> = std::iter::once(&m.prices[..])
        .chain(m.signal_prices.as_deref())
        .collect();
    let live: Vec<(usize, usize)> = series
        .iter()
        .enumerate()
        .flat_map(|(k, p)| {
            (0..n)
                .filter(move |i| p[(e - 1) * n + i].is_finite())
                .map(move |i| (k, i))
        })
        .collect();
    let bars: Vec<usize> = (s..e - 1)
        .filter(|t| {
            live.iter().all(|&(k, i)| {
                series[k][t * n + i].is_finite() && series[k][(t + 1) * n + i].is_finite()
            })
        })
        .map(|t| t - s)
        .collect();
    if bars.is_empty() {
        (0..e - s - 1).collect()
    } else {
        bars
    }
}

/// `len` bar indices drawn like `stationary_bootstrap_draw`, from the
/// window's `common_bars` only.
pub fn common_draw(m: &Market, len: usize, mean_block: f64, rng: &mut Rng) -> Vec<usize> {
    let bars = common_bars(m);
    stationary_bootstrap_draw(bars.len(), len, mean_block, rng)
        .into_iter()
        .map(|k| bars[k])
        .collect()
}

/// `market` with the bars of its window replaced by one block-resampled
/// path of its `common_bars`: all assets' returns, their signal prices'
/// returns and the cash rate are drawn on the same bars, so cross-asset
/// correlation is kept. History before the window stays real (signals warm
/// up on it); bars after the window are dropped.
pub fn resampled_portfolio(market: &Market, mean_block: f64, rng: &mut Rng) -> Market {
    let (s, e) = (market.start, market.window_end());
    let idx = common_draw(market, e - s - 1, mean_block, rng);
    resampled_portfolio_with(market, &idx)
}

/// `resampled_portfolio` with given indices into the window's e - s - 1
/// bar returns.
pub fn resampled_portfolio_with(market: &Market, idx: &[usize]) -> Market {
    let (s, e) = (market.start, market.window_end());
    let n = market.asset_keys.len();
    assert_eq!(
        idx.len(),
        e - s - 1,
        "one index per bar return of the window"
    );
    let path = |prices: &[f64]| {
        let mut out = prices[..e * n].to_vec();
        for i in 0..n {
            // An asset listed after the window start starts the path at its
            // first price (only the scale; the returns are drawn).
            let base = (s..prices.len() / n)
                .map(|t| prices[t * n + i])
                .find(|p| p.is_finite())
                .unwrap_or(f64::NAN);
            out[s * n + i] = base;
            let mut growth = 1.0;
            for (k, &j) in idx.iter().enumerate() {
                growth *= prices[(s + 1 + j) * n + i] / prices[(s + j) * n + i];
                out[(s + 1 + k) * n + i] = base * growth;
            }
        }
        out
    };
    let cash_rate = market.cash_rate.as_ref().map(|rate| {
        let mut out = rate[..e].to_vec();
        for (k, &j) in idx.iter().enumerate() {
            out[s + k] = rate[s + j];
        }
        out
    });
    Market {
        dates: market.dates[..e].to_vec(),
        asset_keys: market.asset_keys.clone(),
        prices: path(&market.prices),
        cash_rate,
        signal_prices: market.signal_prices.as_deref().map(path),
        start: s,
        end: Some(e),
    }
}

/// Per bar return of the window (e - s - 1 of them), whether it lies in a
/// bear phase of column `asset`: from the peak to the trough of a fall
/// deeper than `threshold`, as `analysis::crisis_windows` finds them; the
/// rest is bull. The labels look ahead: they shape resampled paths, never a
/// rule's input.
pub fn bear_returns(m: &Market, asset: usize, threshold: f64) -> Vec<bool> {
    let (s, e, n) = (m.start, m.window_end(), m.asset_keys.len());
    let prices: Vec<f64> = (s..e).map(|t| m.prices[t * n + asset]).collect();
    let mut bear = vec![false; (e - s).saturating_sub(1)];
    for c in crisis_windows(&prices, &m.dates[s..e], threshold) {
        bear[c.peak..c.trough].iter_mut().for_each(|b| *b = true);
    }
    bear
}

/// Lengths of the runs of `true` (bears) and of `false` (bulls) in `bear`.
fn run_lengths(bear: &[bool]) -> (Vec<usize>, Vec<usize>) {
    let (mut bears, mut bulls) = (Vec::new(), Vec::new());
    let mut k = 0;
    while k < bear.len() {
        let run = bear[k..].iter().take_while(|b| **b == bear[k]).count();
        if bear[k] { &mut bears } else { &mut bulls }.push(run);
        k += run;
    }
    (bears, bulls)
}

/// `len` indices into the window's bar returns drawn phase by phase: bull
/// and bear phases alternate (the first is bear with the share of bear
/// bars), each phase as long as an observed phase of its type (picked at
/// random, times 0.8..1.2), filled with stationary-bootstrap blocks of mean
/// `mean_block` drawn from that type's `common_bars` only. Long falls stay
/// long and bulls stay bulls; only the order inside a phase is new. Without
/// a bear (or a bull) phase it is `common_draw`.
pub fn regime_draw(
    m: &Market,
    bear: &[bool],
    len: usize,
    mean_block: f64,
    rng: &mut Rng,
) -> Vec<usize> {
    let bars = common_bars(m);
    let pool = |b: bool| -> Vec<usize> {
        bars.iter()
            .copied()
            .filter(|&j| bear.get(j) == Some(&b))
            .collect()
    };
    let (bear_pool, bull_pool) = (pool(true), pool(false));
    let (bears, bulls) = run_lengths(bear);
    if bear_pool.is_empty() || bull_pool.is_empty() || bears.is_empty() || bulls.is_empty() {
        return common_draw(m, len, mean_block, rng);
    }
    let share = bear_pool.len() as f64 / bars.len() as f64;
    let mut in_bear = rng.uniform() < share;
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        let (lengths, from) = if in_bear {
            (&bears, &bear_pool)
        } else {
            (&bulls, &bull_pool)
        };
        let phase = (lengths[rng.below(lengths.len())] as f64 * (0.8 + 0.4 * rng.uniform()))
            .round()
            .max(1.0) as usize;
        let take = phase.min(len - out.len());
        out.extend(
            stationary_bootstrap_draw(from.len(), take, mean_block, rng)
                .into_iter()
                .map(|k| from[k]),
        );
        in_bear = !in_bear;
    }
    out
}

/// `resampled_portfolio` with the bar returns drawn by `regime_draw`.
pub fn regime_resampled_portfolio(
    market: &Market,
    bear: &[bool],
    mean_block: f64,
    rng: &mut Rng,
) -> Market {
    let (s, e) = (market.start, market.window_end());
    let idx = regime_draw(market, bear, e - s - 1, mean_block, rng);
    resampled_portfolio_with(market, &idx)
}

/// A possible future after the window: the whole history up to the window
/// end stays real (signals warm up on it), then `idx.len()` bar returns
/// drawn from the window (indices into its e - s - 1 bar returns) follow
/// its last bar, all assets and the cash rate on the same bars. The window
/// of the result is the last real bar plus the drawn bars. Future dates
/// repeat the window's gaps between bars in order, so every path shares one
/// calendar of the data's frequency.
pub fn resampled_future(market: &Market, idx: &[usize]) -> Market {
    let (s, e) = (market.start, market.window_end());
    let n = market.asset_keys.len();
    let mut dates = market.dates[..e].to_vec();
    dates.extend(future_dates(market).take(idx.len()));
    let path = |prices: &[f64]| {
        let mut out = prices[..e * n].to_vec();
        for &j in idx {
            let row = out.len() - n;
            for i in 0..n {
                out.push(out[row + i] * prices[(s + 1 + j) * n + i] / prices[(s + j) * n + i]);
            }
        }
        out
    };
    let cash_rate = market.cash_rate.as_ref().map(|rate| {
        let mut out = rate[..e - 1].to_vec();
        out.extend(idx.iter().map(|&j| rate[s + j]));
        out.push(out[out.len() - 1]);
        out
    });
    Market {
        dates,
        asset_keys: market.asset_keys.clone(),
        prices: path(&market.prices),
        cash_rate,
        signal_prices: market.signal_prices.as_deref().map(path),
        start: e - 1,
        end: None,
    }
}

/// The calendar of `resampled_future`: the window's gaps between bars,
/// repeated, from its last bar on.
pub fn future_dates(market: &Market) -> impl Iterator<Item = Date> + '_ {
    let (s, e) = (market.start, market.window_end());
    let gaps = market.dates[s..e]
        .windows(2)
        .map(|w| w[1].days() - w[0].days());
    gaps.cycle().scan(market.dates[e - 1], |d, gap| {
        *d = d.add_days(gap);
        Some(*d)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1000 bars up, a 500-bar fall of 39 %, 999 bars up.
    fn one_fall() -> Market {
        let mut p = 100.0;
        let prices: Vec<f64> = (0..2500)
            .map(|t| {
                if t > 0 {
                    p *= if (1001..=1500).contains(&t) {
                        0.999
                    } else {
                        1.0005
                    };
                }
                p
            })
            .collect();
        Market {
            dates: (0..2500)
                .map(|t| Date::new(2000, 1, 3).unwrap().add_days(t))
                .collect(),
            asset_keys: vec!["a".into()],
            prices,
            cash_rate: None,
            signal_prices: None,
            start: 0,
            end: None,
        }
    }

    #[test]
    fn regime_paths_keep_the_long_fall_long() {
        let m = one_fall();
        let bear = bear_returns(&m, 0, 0.2);
        assert_eq!(bear.iter().filter(|b| **b).count(), 500);
        for seed in 0..30 {
            let idx = regime_draw(&m, &bear, 2499, 20.0, &mut Rng::new(seed));
            assert_eq!(idx.len(), 2499);
            let labels: Vec<bool> = idx.iter().map(|&j| bear[j]).collect();
            let (bears, bulls) = run_lengths(&labels);
            assert!(bears.iter().any(|&n| n >= 250), "seed {seed}: {bears:?}");
            let last = labels[labels.len() - 1];
            let complete = |runs: &[usize], is_bear: bool| -> Vec<usize> {
                let k = runs.len() - usize::from(last == is_bear);
                runs[..k].to_vec()
            };
            assert!(complete(&bears, true)
                .iter()
                .all(|n| (400..=600).contains(n)));
            assert!(complete(&bulls, false)
                .iter()
                .all(|n| (799..=1200).contains(n)));
            let r = regime_resampled_portfolio(&m, &bear, 20.0, &mut Rng::new(seed));
            let falling = r.prices.windows(2).fold((0, 0), |(run, best), w| {
                let run = if w[1] < w[0] { run + 1 } else { 0 };
                (run, best.max(run))
            });
            assert!(falling.1 >= 250, "seed {seed}: {}", falling.1);
            assert_eq!(
                r.prices,
                regime_resampled_portfolio(&m, &bear, 20.0, &mut Rng::new(seed)).prices
            );
        }
    }

    #[test]
    fn indices_are_wrapping_blocks_of_the_mean_length() {
        let mut rng = Rng::new(3);
        let n = 20_000;
        let idx = stationary_bootstrap_indices(n, 50.0, &mut rng);
        assert_eq!(idx.len(), n);
        assert!(idx.iter().all(|i| *i < n));
        let breaks = idx.windows(2).filter(|w| w[1] != (w[0] + 1) % n).count();
        let mean_len = n as f64 / (breaks + 1) as f64;
        assert!((40.0..60.0).contains(&mean_len), "{mean_len}");
    }

    #[test]
    fn an_asset_listed_late_takes_part_in_every_resampled_history() {
        let t_n = 400;
        let dates: Vec<Date> = (0..t_n)
            .map(|t| Date::new(2000, 1, 3).unwrap().add_days(t as i64))
            .collect();
        let mut prices = Vec::new();
        for t in 0..t_n {
            prices.push(100.0 * (1.0 + 0.001 * (t % 7) as f64));
            prices.push(if t < 250 {
                f64::NAN
            } else {
                50.0 + (t % 5) as f64
            });
        }
        let m = Market {
            dates,
            asset_keys: vec!["a".into(), "b".into()],
            prices,
            cash_rate: None,
            signal_prices: None,
            start: 0,
            end: None,
        };
        assert!(common_bars(&m).iter().all(|j| *j >= 250));
        let mut rng = Rng::new(1);
        for _ in 0..5 {
            let r = resampled_portfolio(&m, 20.0, &mut rng);
            assert!(
                (0..t_n).all(|t| r.prices[t * 2 + 1].is_finite()),
                "b priced on every bar"
            );
            assert_eq!(r.prices[1], 50.0, "b starts at its first price");
        }
    }

    #[test]
    fn a_future_continues_the_last_bar_with_drawn_returns() {
        let d0 = Date::new(2020, 1, 6).unwrap();
        // Bars Mon, Tue, Fri, Mon; two assets; window = bars 1..4.
        let dates = vec![d0, d0.add_days(1), d0.add_days(4), d0.add_days(7)];
        let prices = vec![1.0, 10.0, 2.0, 10.0, 4.0, 5.0, 2.0, 10.0];
        let m = Market {
            dates: dates.clone(),
            asset_keys: vec!["a".into(), "b".into()],
            prices,
            cash_rate: Some(vec![0.01, 0.02, 0.03, 0.04]),
            signal_prices: None,
            start: 1,
            end: None,
        };
        // Window returns: j=0 (2 -> 4, 10 -> 5), j=1 (4 -> 2, 5 -> 10).
        let f = resampled_future(&m, &[1, 1, 0]);
        assert_eq!((f.start, f.window_end()), (3, 7));
        assert_eq!(&f.dates[..4], &dates[..]);
        let gaps: Vec<i64> = f.dates[3..]
            .windows(2)
            .map(|w| w[1].days() - w[0].days())
            .collect();
        assert_eq!(gaps, vec![3, 3, 3]);
        assert_eq!(&f.prices[8..], &[1.0, 20.0, 0.5, 40.0, 1.0, 20.0]);
        assert_eq!(
            f.cash_rate.unwrap(),
            vec![0.01, 0.02, 0.03, 0.03, 0.03, 0.02, 0.02]
        );
        let mut a = Rng::new(9);
        let mut b = Rng::new(9);
        let long = stationary_bootstrap_draw(50, 500, 5.0, &mut a);
        assert_eq!(long.len(), 500);
        assert!(long.iter().all(|i| *i < 50));
        assert_eq!(
            stationary_bootstrap_draw(50, 50, 5.0, &mut b),
            stationary_bootstrap_indices(50, 5.0, &mut Rng::new(9))
        );
    }
}
