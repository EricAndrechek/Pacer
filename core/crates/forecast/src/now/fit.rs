//! Least squares that never gives a column a negative rate, on sums kept as hours come.
//!
//! What is kept is the sums of the normal equations: for hours `h` with weights `w`, columns
//! `a` and rises `r`, `Σ w a aᵀ`, `Σ w a r`, `Σ w a` and `Σ w r`. Any rule is a choice of
//! columns made of those (a sum of some, or one alone), so each is fitted from the same sums
//! without walking the hours again. Weights only need to be right against each other: the
//! fit and the share of a rise that it explains are the same whatever they are multiplied by.

/// The sums, of `n` columns.
#[derive(Debug, Clone, Default)]
pub struct Sums {
    n: usize,
    /// `Σ w a aᵀ`, a row after another.
    aa: Vec<f64>,
    /// `Σ w a r`.
    ar: Vec<f64>,
    /// `Σ w a`.
    a: Vec<f64>,
    /// `Σ w r`.
    r: f64,
}

impl Sums {
    /// Room for at least `n` columns; a column that was not there was 0 in every hour.
    pub fn widen(&mut self, n: usize) {
        if n <= self.n {
            return;
        }
        let mut aa = vec![0.0; n * n];
        for i in 0..self.n {
            aa[i * n..i * n + self.n].copy_from_slice(&self.aa[i * self.n..(i + 1) * self.n]);
        }
        self.aa = aa;
        self.ar.resize(n, 0.0);
        self.a.resize(n, 0.0);
        self.n = n;
    }

    /// Adds an hour with weight `w`, or takes one away with `-w`.
    pub fn add(&mut self, w: f64, a: &[f64], r: f64) {
        self.widen(a.len());
        let n = self.n;
        for (i, ai) in a.iter().enumerate() {
            if *ai == 0.0 {
                continue;
            }
            let row = &mut self.aa[i * n..i * n + a.len()];
            for (cell, aj) in row.iter_mut().zip(a) {
                *cell += w * ai * aj;
            }
            self.ar[i] += w * ai * r;
            self.a[i] += w * ai;
        }
        self.r += w * r;
    }

    /// The rise of all hours, weighted.
    pub fn rise(&self) -> f64 {
        self.r
    }

    /// Of the columns that `combos` makes, each a sum of these columns with these factors:
    /// the rates, never negative. `fixed` is a combination at a rate already known, taken off
    /// the rise first.
    pub fn fit(&self, combos: &[Combo], fixed: Option<(&Combo, f64)>) -> Vec<f64> {
        let k = combos.len();
        let dot = |x: &Combo, y: &Combo| -> f64 {
            let mut sum = 0.0;
            for (i, fi) in x {
                for (j, fj) in y {
                    if *i < self.n && *j < self.n {
                        sum += fi * fj * self.aa[i * self.n + j];
                    }
                }
            }
            sum
        };
        let mut g = vec![0.0; k * k];
        let mut c = vec![0.0; k];
        for (i, x) in combos.iter().enumerate() {
            for (j, y) in combos.iter().enumerate() {
                g[i * k + j] = dot(x, y);
            }
            c[i] = x
                .iter()
                .filter(|(i, _)| *i < self.n)
                .map(|(i, f)| f * self.ar[*i])
                .sum();
            if let Some((fixed, rate)) = fixed {
                c[i] -= rate * dot(x, fixed);
            }
        }
        nnls(&g, &c, k)
    }

    /// `Σ w a` of a combination.
    pub fn total(&self, combo: &Combo) -> f64 {
        combo
            .iter()
            .filter(|(i, _)| *i < self.n)
            .map(|(i, f)| f * self.a[*i])
            .sum()
    }
}

/// A column made of others: each with its factor.
pub type Combo = Vec<(usize, f64)>;

/// Lawson and Hanson's active set, on the normal equations `g x = c` of `k` columns.
pub fn nnls(g: &[f64], c: &[f64], k: usize) -> Vec<f64> {
    let mut x = vec![0.0; k];
    if k == 0 {
        return x;
    }
    let scale = (0..k).map(|i| g[i * k + i].abs()).fold(0.0, f64::max);
    if scale <= 0.0 || !scale.is_finite() {
        return x;
    }
    let tolerance = 1e-12 * scale.max(1.0);
    let mut passive = vec![false; k];
    let gradient = |x: &[f64]| -> Vec<f64> {
        (0..k)
            .map(|i| c[i] - (0..k).map(|j| g[i * k + j] * x[j]).sum::<f64>())
            .collect()
    };
    for _ in 0..3 * k + 3 {
        let w = gradient(&x);
        let next = (0..k)
            .filter(|i| !passive[*i] && w[*i] > tolerance)
            .max_by(|a, b| w[*a].total_cmp(&w[*b]));
        let Some(next) = next else { break };
        passive[next] = true;
        for _ in 0..3 * k + 3 {
            let z = solve(g, c, k, &passive);
            let is_positive = (0..k).all(|i| !passive[i] || z[i] > 0.0);
            if is_positive {
                x = z;
                break;
            }
            // Back to where the first rate that would go negative reaches 0.
            let alpha = (0..k)
                .filter(|i| passive[*i] && z[*i] <= 0.0)
                .map(|i| x[i] / (x[i] - z[i]))
                .fold(1.0, f64::min);
            for i in 0..k {
                x[i] += alpha * (z[i] - x[i]);
                if passive[i] && x[i] <= tolerance {
                    passive[i] = false;
                    x[i] = 0.0;
                }
            }
        }
    }
    x.iter_mut().for_each(|rate| *rate = rate.max(0.0));
    x
}

/// `g x = c` on the passive columns, the rest 0. A column that is all but a sum of others
/// gets a little more on its diagonal, so that it still has an answer.
fn solve(g: &[f64], c: &[f64], k: usize, passive: &[bool]) -> Vec<f64> {
    let on: Vec<usize> = (0..k).filter(|i| passive[*i]).collect();
    let m = on.len();
    let mut a = vec![0.0; m * (m + 1)];
    for (r, i) in on.iter().enumerate() {
        for (s, j) in on.iter().enumerate() {
            a[r * (m + 1) + s] = g[i * k + j];
        }
        a[r * (m + 1) + r] *= 1.0 + 1e-10;
        a[r * (m + 1) + m] = c[*i];
    }
    // Gaussian elimination with the largest pivot.
    for col in 0..m {
        let pivot = (col..m)
            .max_by(|x, y| {
                a[x * (m + 1) + col]
                    .abs()
                    .total_cmp(&a[y * (m + 1) + col].abs())
            })
            .unwrap_or(col);
        if pivot != col {
            for s in 0..=m {
                a.swap(col * (m + 1) + s, pivot * (m + 1) + s);
            }
        }
        let p = a[col * (m + 1) + col];
        if p.abs() < 1e-300 {
            continue;
        }
        for r in 0..m {
            if r == col {
                continue;
            }
            let f = a[r * (m + 1) + col] / p;
            if f == 0.0 {
                continue;
            }
            for s in col..=m {
                a[r * (m + 1) + s] -= f * a[col * (m + 1) + s];
            }
        }
    }
    let mut x = vec![0.0; k];
    for (r, i) in on.iter().enumerate() {
        let p = a[r * (m + 1) + r];
        x[*i] = if p.abs() < 1e-300 {
            0.0
        } else {
            a[r * (m + 1) + m] / p
        };
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fitted(hours: &[(&[f64], f64)], combos: &[Combo]) -> Vec<f64> {
        let mut sums = Sums::default();
        for (a, r) in hours {
            sums.add(1.0, a, *r);
        }
        sums.fit(combos, None)
    }

    #[test]
    fn rates_that_fit_exactly_are_found() {
        // r = 2 a0 + 0.5 a1
        let hours: &[(&[f64], f64)] = &[(&[1.0, 0.0], 2.0), (&[0.0, 2.0], 1.0), (&[1.0, 2.0], 3.0)];
        let rates = fitted(hours, &[vec![(0, 1.0)], vec![(1, 1.0)]]);
        assert!((rates[0] - 2.0).abs() < 1e-9 && (rates[1] - 0.5).abs() < 1e-9);
    }

    #[test]
    fn no_rate_is_negative() {
        // The second column only ever comes with less rise: alone it would be negative.
        let hours: &[(&[f64], f64)] = &[(&[1.0, 0.0], 2.0), (&[1.0, 1.0], 1.0), (&[2.0, 1.0], 3.0)];
        let rates = fitted(hours, &[vec![(0, 1.0)], vec![(1, 1.0)]]);
        assert_eq!(rates[1], 0.0);
        assert!(rates[0] > 0.0);
    }

    #[test]
    fn an_hour_taken_away_is_as_if_it_never_came() {
        let mut sums = Sums::default();
        sums.add(1.0, &[1.0, 0.0], 2.0);
        sums.add(3.0, &[5.0], 1.0);
        sums.add(-3.0, &[5.0], 1.0);
        let rates = sums.fit(&[vec![(0, 1.0)]], None);
        assert!((rates[0] - 2.0).abs() < 1e-9);
        assert!(
            (sums.total(&vec![(0, 1.0)]) - 1.0).abs() < 1e-9 && (sums.rise() - 2.0).abs() < 1e-9
        );
    }

    #[test]
    fn a_column_that_is_a_copy_of_another_still_has_an_answer() {
        let hours: &[(&[f64], f64)] = &[(&[1.0, 1.0], 2.0), (&[2.0, 2.0], 4.0)];
        let rates = fitted(hours, &[vec![(0, 1.0)], vec![(1, 1.0)]]);
        assert!((rates[0] + rates[1] - 2.0).abs() < 1e-6, "{rates:?}");
    }
}
