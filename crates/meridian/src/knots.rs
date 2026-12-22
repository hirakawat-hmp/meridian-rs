//! Automatic choice of the knots: a linear spline of the KPI over time, whose knots an adaptive
//! ridge removes (Goepp et al. 2018, "Spline regression with automatic knot selection").

use crate::Result;
use crate::data::{InputData, mean};
use crate::model::scale_kpi;
use crate::transform::{KnotWeight, Knots};

const N_PENALTIES: usize = 100;
const MAX_ITERATIONS: usize = 1000;
const EPSILON: f64 = 1e-5;
const TOLERANCE: f64 = 1e-6;

/// Time indices of the knots, in order.
pub(crate) fn select(data: &InputData) -> Result<Vec<usize>> {
    let (n_geos, n_times) = (data.geos.len(), data.times.len());
    let n_variables = data.media().count() + data.non_media_treatments.len() + data.controls.len();
    // Without the last one, some degrees of freedom are left.
    let candidates: Vec<usize> = (1..n_times.saturating_sub(2)).collect();
    if candidates.len() <= n_variables {
        return Err(format!(
            "{n_times} dates are too few to choose knots with {n_variables} variables; give their number"
        )
        .into());
    }
    let max_knots = candidates.len() - n_variables;
    let mut kpi = scale_kpi(data).0;
    for geo in kpi.chunks_mut(n_times) {
        let center = mean(geo);
        geo.iter_mut().for_each(|y| *y -= center);
    }

    let full = Spline::new(&kpi, n_times, &candidates)?;
    let n_coefficients = candidates.len() + 2;
    let variance = full.squared_error(&kpi, &full.fit(0.0, &[])) / (n_geos * n_times - n_coefficients) as f64;

    let mut best: Option<(f64, Vec<usize>)> = None;
    let mut weights = vec![1.0; candidates.len()];
    let mut before = vec![1.0; candidates.len()];
    let mut penalties = (0..N_PENALTIES)
        .map(|i| 10f64.powf(-1.0 + 3.0 * i as f64 / (N_PENALTIES - 1) as f64) / (n_geos as f64).sqrt());
    let mut penalty = penalties.next();
    for _ in 0..MAX_ITERATIONS {
        let Some(value) = penalty else { break };
        let bends = full.fit(value, &weights);
        let bends = bends.windows(3).map(|c| (c[0] - 2.0 * c[1] + c[2]).powi(2));
        // Near 1 for a knot to keep, near 0 for one to drop.
        let mut selection = vec![];
        for (weight, bend) in weights.iter_mut().zip(bends) {
            *weight = 1.0 / (bend + EPSILON * EPSILON);
            selection.push(*weight * bend);
        }
        let change = before.iter().zip(&selection).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        if change < TOLERANCE {
            let kept = candidates.iter().zip(&selection).filter(|(_, s)| **s > 0.99);
            let kept: Vec<usize> = kept.map(|(t, _)| *t).collect();
            if kept.len() <= max_knots {
                let spline = Spline::new(&kpi, n_times, &kept)?;
                let error = spline.squared_error(&kpi, &spline.fit(0.0, &[]));
                let aic = 2.0 * (kept.len() + 2) as f64 + error / variance;
                // The strongest penalty, if several are as good.
                if best.as_ref().is_none_or(|(lowest, _)| aic <= *lowest) {
                    best = Some((aic, kept));
                }
            }
            penalty = penalties.next();
        }
        before = selection;
    }
    match best {
        Some((_, kept)) if penalty.is_none() && kept.is_empty() => Ok(vec![0]),
        Some((_, kept)) if penalty.is_none() => Ok([vec![0], kept, vec![n_times - 1]].concat()),
        _ => Err("found no knots that fit the KPI; give their number".into()),
    }
}

/// Least squares on lines between the first date, `knots` and the last date.
struct Spline {
    /// By time.
    weights: Vec<KnotWeight>,
    /// The normal equations: the main diagonal and the two above it by row, and the right side.
    matrix: Vec<[f64; 3]>,
    right: Vec<f64>,
}

impl Spline {
    /// `kpi` is `[geo][time]`.
    fn new(kpi: &[f64], n_times: usize, knots: &[usize]) -> Result<Self> {
        let knots = Knots::At([&[0], knots, &[n_times - 1]].concat());
        let (n, weights) = knots.weights(n_times, false)?;
        let (mut matrix, mut right) = (vec![[0.0; 3]; n], vec![0.0; n]);
        for (i, y) in kpi.iter().enumerate() {
            let k = weights[i % n_times];
            let other = 1.0 - k.left_weight;
            matrix[k.left][0] += k.left_weight * k.left_weight;
            matrix[k.right][0] += other * other;
            matrix[k.left][1] += k.left_weight * other;
            right[k.left] += k.left_weight * y;
            right[k.right] += other * y;
        }
        Ok(Spline { weights, matrix, right })
    }

    fn squared_error(&self, kpi: &[f64], at_knots: &[f64]) -> f64 {
        let line =
            |k: &KnotWeight| k.left_weight * at_knots[k.left] + (1.0 - k.left_weight) * at_knots[k.right];
        kpi.iter().zip(self.weights.iter().cycle()).map(|(y, k)| (y - line(k)).powi(2)).sum()
    }

    /// The values at the knots, with a penalty on how much the line bends at each inner one.
    fn fit(&self, penalty: f64, weights: &[f64]) -> Vec<f64> {
        let (mut a, mut x) = (self.matrix.clone(), self.right.clone());
        const BEND: [f64; 3] = [1.0, -2.0, 1.0];
        for (k, w) in weights.iter().enumerate() {
            for i in 0..3 {
                for j in i..3 {
                    a[k + i][j - i] += penalty * w * BEND[i] * BEND[j];
                }
            }
        }
        let n = x.len();
        for i in 0..n {
            for j in 1..3.min(n - i) {
                let factor = a[i][j] / a[i][0];
                for k in j..3 {
                    a[i + j][k - j] -= factor * a[i][k];
                }
                x[i + j] -= factor * x[i];
            }
        }
        for i in (0..n).rev() {
            let known: f64 = (1..3.min(n - i)).map(|j| a[i][j] * x[i + j]).sum();
            x[i] = (x[i] - known) / a[i][0];
        }
        x
    }
}
