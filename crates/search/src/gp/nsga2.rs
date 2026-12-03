//! NSGA-II selection (Deb et al. 2002) over objectives to maximise.

fn dominates(a: &[f64], b: &[f64]) -> bool {
    a.iter().zip(b).all(|(x, y)| x >= y) && a.iter().zip(b).any(|(x, y)| x > y)
}

/// Non-dominated fronts, best first.
pub fn fronts(f: &[Vec<f64>]) -> Vec<Vec<usize>> {
    let n = f.len();
    let mut beaten_by = vec![0usize; n];
    let mut beats: Vec<Vec<usize>> = vec![Vec::new(); n];
    for i in 0..n {
        for j in 0..n {
            if dominates(&f[i], &f[j]) {
                beats[i].push(j);
            } else if dominates(&f[j], &f[i]) {
                beaten_by[i] += 1;
            }
        }
    }
    let mut out = Vec::new();
    let mut current: Vec<usize> = (0..n).filter(|&i| beaten_by[i] == 0).collect();
    while !current.is_empty() {
        let mut next = Vec::new();
        for &i in &current {
            for &j in &beats[i] {
                beaten_by[j] -= 1;
                if beaten_by[j] == 0 {
                    next.push(j);
                }
            }
        }
        next.sort_unstable();
        out.push(current);
        current = next;
    }
    out
}

/// Crowding distance of each member of `front` (same order); the extremes of
/// each objective get infinity.
#[allow(clippy::needless_range_loop)] // m is the objective, not an index into f
pub fn crowding(front: &[usize], f: &[Vec<f64>]) -> Vec<f64> {
    let k = front.len();
    let mut d = vec![0.0; k];
    if k == 0 {
        return d;
    }
    for m in 0..f[front[0]].len() {
        let mut order: Vec<usize> = (0..k).collect();
        order.sort_by(|&a, &b| f[front[a]][m].total_cmp(&f[front[b]][m]));
        let (lo, hi) = (f[front[order[0]]][m], f[front[order[k - 1]]][m]);
        d[order[0]] = f64::INFINITY;
        d[order[k - 1]] = f64::INFINITY;
        if hi > lo {
            for w in 1..k.saturating_sub(1) {
                d[order[w]] += (f[front[order[w + 1]]][m] - f[front[order[w - 1]]][m]) / (hi - lo);
            }
        }
    }
    d
}

/// Rank (front index) and crowding distance of every individual.
pub fn rank_and_crowding(f: &[Vec<f64>]) -> (Vec<usize>, Vec<f64>) {
    let mut rank = vec![0; f.len()];
    let mut crowd = vec![0.0; f.len()];
    for (r, front) in fronts(f).iter().enumerate() {
        for (&i, c) in front.iter().zip(crowding(front, f)) {
            rank[i] = r;
            crowd[i] = c;
        }
    }
    (rank, crowd)
}

/// The `k` survivors: whole fronts, the last one cut by crowding distance.
pub fn select(f: &[Vec<f64>], k: usize) -> Vec<usize> {
    let mut out = Vec::with_capacity(k);
    for front in fronts(f) {
        if out.len() + front.len() <= k {
            out.extend(&front);
        } else {
            let c = crowding(&front, f);
            let mut order: Vec<usize> = (0..front.len()).collect();
            order.sort_by(|&a, &b| c[b].total_cmp(&c[a]).then(a.cmp(&b)));
            out.extend(order.into_iter().take(k - out.len()).map(|i| front[i]));
        }
        if out.len() >= k {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fronts_of_hand_case() {
        // (1,1) beats (0,0); (2,0) and (0,2) and (1,1) are mutually non-dominated
        let f = vec![
            vec![1.0, 1.0],
            vec![0.0, 0.0],
            vec![2.0, 0.0],
            vec![0.0, 2.0],
        ];
        assert_eq!(fronts(&f), vec![vec![0, 2, 3], vec![1]]);
        let c = crowding(&[0, 2, 3], &f);
        assert!(c[1].is_infinite() && c[2].is_infinite());
        assert_eq!(c[0], 2.0);
        assert_eq!(select(&f, 3), vec![0, 2, 3]);
    }
}
