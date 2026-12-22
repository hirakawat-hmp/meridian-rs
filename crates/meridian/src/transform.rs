//! Knots, adstock and Hill, each with the backward pass its gradient needs.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::data::InputData;
use crate::{Result, knots};

/// Time effects interpolate linearly between knots.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Knots {
    /// One knot in a national model, one per time period in a geo model.
    Default,
    /// This many, equally spaced.
    Count(usize),
    /// At these time indices.
    At(Vec<usize>),
    /// As many as the KPI calls for, where it bends.
    Automatic,
}

/// The two knots around a time period and the weight of the left one.
#[derive(Debug, Clone, Copy)]
pub struct KnotWeight {
    pub left: usize,
    pub right: usize,
    pub left_weight: f64,
}

impl Knots {
    /// These knots, with automatic ones chosen.
    pub fn choose(&self, data: &InputData) -> Result<Knots> {
        Ok(match self {
            Knots::Automatic => Knots::At(knots::select(data)?),
            other => other.clone(),
        })
    }

    /// Time indices of the knots, in order.
    pub(crate) fn times(&self, n_times: usize, is_national: bool) -> Result<Vec<usize>> {
        Ok(match self {
            Knots::Automatic => return Err("automatic knots must be chosen first".into()),
            Knots::Default if is_national => vec![0],
            Knots::Default => (0..n_times).collect(),
            Knots::Count(n) => {
                if *n < 1 || *n > n_times || (is_national && *n == n_times && n_times > 1) {
                    return Err(format!(
                        "{n} knots for {n_times} time periods; use at least 1 and {} the number of periods",
                        if is_national { "fewer than" } else { "at most" }
                    )
                    .into());
                }
                let step = (n_times - 1) as f64 / (*n as f64 - 1.0).max(1.0);
                (0..*n)
                    .map(|i| if i > 0 && i == n - 1 { n_times - 1 } else { (i as f64 * step) as usize })
                    .collect()
            }
            Knots::At(at) => {
                let mut at = at.clone();
                at.sort_unstable();
                if at.is_empty() || at.windows(2).any(|w| w[0] == w[1]) || at[at.len() - 1] >= n_times {
                    return Err(format!("knots must be unique time indices below {n_times}").into());
                }
                at
            }
        })
    }

    /// Returns the number of knots and the weights of each time period.
    pub fn weights(&self, n_times: usize, is_national: bool) -> Result<(usize, Vec<KnotWeight>)> {
        let at = self.times(n_times, is_national)?;
        let weights = (0..n_times)
            .map(|t| {
                let right = at.partition_point(|&k| k < t);
                if right == at.len() {
                    KnotWeight { left: right - 1, right: right - 1, left_weight: 1.0 }
                } else if at[right] == t || right == 0 {
                    KnotWeight { left: right, right, left_weight: 1.0 }
                } else {
                    let (a, b) = (at[right - 1], at[right]);
                    KnotWeight { left: right - 1, right, left_weight: (b - t) as f64 / (b - a) as f64 }
                }
            })
            .collect();
        Ok((at.len(), weights))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Decay {
    Geometric,
    Binomial,
}

/// Normalized adstock weights by lag, and their derivatives in `alpha`.
pub fn decay_weights(decay: Decay, alpha: f64, window: usize) -> (Vec<f64>, Vec<f64>) {
    let (mut w, mut dw): (Vec<f64>, Vec<f64>) = (0..window)
        .map(|lag| match decay {
            Decay::Geometric if lag == 0 => (1.0, 0.0),
            Decay::Geometric => {
                let previous = alpha.powi(lag as i32 - 1);
                (previous * alpha, lag as f64 * previous)
            }
            Decay::Binomial => {
                let base = 1.0 - lag as f64 / window as f64;
                let w = base.powf(1.0 / alpha - 1.0);
                (w, if w == 0.0 { 0.0 } else { -w * base.ln() / (alpha * alpha) })
            }
        })
        .unzip();
    let (sum, dsum) = (w.iter().sum::<f64>(), dw.iter().sum::<f64>());
    for (w, dw) in w.iter_mut().zip(&mut dw) {
        *w /= sum;
        *dw = (*dw - *w * dsum) / sum;
    }
    (w, dw)
}

/// Stops at the end of the shorter one.
pub(crate) fn dot(a: &[f64], b: &[f64]) -> f64 {
    sum_by(a, b, |a, b| a * b)
}

pub(crate) fn sum(x: &[f64]) -> f64 {
    sum_by(x, x, |x, _| x)
}

fn sum_by(a: &[f64], b: &[f64], f: impl Fn(f64, f64) -> f64) -> f64 {
    // Separate sums let the compiler use SIMD.
    const LANES: usize = 8;
    let n = a.len().min(b.len());
    let (a, b) = (a[..n].chunks_exact(LANES), b[..n].chunks_exact(LANES));
    let rest: f64 = a.remainder().iter().zip(b.remainder()).map(|(a, b)| f(*a, *b)).sum();
    let mut sums = [0.0; LANES];
    for (a, b) in a.zip(b) {
        for i in 0..LANES {
            sums[i] += f(a[i], b[i]);
        }
    }
    rest + sums.iter().sum::<f64>()
}

/// Adstock of one geo. `out` covers the last `out.len()` periods of `media`, and
/// media before the first period counts as 0.
pub fn adstock(media: &[f64], weights: &[f64], out: &mut [f64]) {
    out.fill(0.0);
    let start = media.len() - out.len();
    for (lag, w) in weights.iter().enumerate() {
        let skip = lag.saturating_sub(start);
        if skip >= out.len() {
            break;
        }
        for (o, x) in out[skip..].iter_mut().zip(&media[start + skip - lag..]) {
            *o += w * x;
        }
    }
}

/// Backward pass of [`adstock`]: adds to the gradients of the weights and, if
/// given, of the media.
pub fn adstock_back(
    media: &[f64],
    weights: &[f64],
    d_out: &[f64],
    d_weights: &mut [f64],
    mut d_media: Option<&mut [f64]>,
) {
    let start = media.len() - d_out.len();
    for (lag, w) in weights.iter().enumerate() {
        let skip = lag.saturating_sub(start);
        if skip >= d_out.len() {
            break;
        }
        let from = start + skip - lag;
        d_weights[lag] += dot(&d_out[skip..], &media[from..]);
        if let Some(d_media) = d_media.as_deref_mut() {
            for (dx, d) in d_media[from..].iter_mut().zip(&d_out[skip..]) {
                *dx += w * d;
            }
        }
    }
}

/// `x^slope / (x^slope + ec^slope)`
pub fn hill(x: f64, ec: f64, slope: f64) -> f64 {
    let r = if slope == 1.0 { x / ec } else { (x / ec).powf(slope) };
    // An infinite ratio is full saturation.
    if r.is_infinite() { 1.0 } else { r / (1.0 + r) }
}

/// [`hill`] of every element. The slope is tested once, outside the loop, because the
/// compiler otherwise computes the power for all elements and then ignores it.
pub fn hill_all(xs: &[f64], ec: f64, slope: f64) -> Vec<f64> {
    if slope == 1.0 {
        xs.iter().map(|x| x / (x + ec)).collect()
    } else {
        xs.iter().map(|x| hill(*x, ec, slope)).collect()
    }
}

/// Backward pass of [`hill_all`]: multiplies each of `d_out` by the derivative in `x` and
/// returns the gradient of the slope, or 0 if the slope is not free.
pub fn hill_back(xs: &[f64], ec: f64, slope: f64, slope_is_free: bool, d_out: &mut [f64]) -> f64 {
    if slope == 1.0 && !slope_is_free {
        for (x, d) in xs.iter().zip(d_out) {
            *d *= ec / ((x + ec) * (x + ec));
        }
        return 0.0;
    }
    let mut d_slope = 0.0;
    for (x, d) in xs.iter().zip(d_out) {
        // shortcut: 0 at x = 0, where a slope below 1 is infinitely steep. Upstream gets NaN there;
        // revisit if a channel with a sampled slope has long runs without media.
        if *x <= 0.0 {
            *d = 0.0;
            continue;
        }
        let h = hill(*x, ec, slope);
        let spread = *d * h * (1.0 - h);
        if slope_is_free {
            d_slope += spread * (x / ec).ln();
        }
        *d = spread * slope / x;
    }
    d_slope
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knot_weights_interpolate() {
        let (n, w) = Knots::At(vec![4, 1]).weights(6, false).unwrap();
        assert_eq!(n, 2);
        let left: Vec<f64> = w.iter().map(|w| if w.left == 0 { w.left_weight } else { 0.0 }).collect();
        let expected = [1.0, 1.0, 2.0 / 3.0, 1.0 / 3.0, 0.0, 0.0];
        assert!(left.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-12), "{left:?}");
        assert_eq!(Knots::Default.weights(6, true).unwrap().0, 1);
        assert_eq!(Knots::Default.weights(6, false).unwrap().0, 6);
        assert!(Knots::Count(6).weights(6, true).is_err());
        assert!(Knots::Count(7).weights(6, false).is_err());
        assert!(Knots::At(vec![6]).weights(6, false).is_err());
    }

    #[test]
    fn adstock_uses_history_and_pads_with_zeros() {
        let weights = [0.5, 0.3, 0.2];
        let mut out = [0.0; 2];
        adstock(&[1.0, 2.0, 4.0, 8.0], &weights, &mut out);
        assert!((out[0] - (4.0 * 0.5 + 2.0 * 0.3 + 1.0 * 0.2)).abs() < 1e-12);
        assert!((out[1] - (8.0 * 0.5 + 4.0 * 0.3 + 2.0 * 0.2)).abs() < 1e-12);
        let mut out = [0.0; 2];
        adstock(&[1.0, 2.0], &weights, &mut out);
        assert!((out[0] - 0.5).abs() < 1e-12 && (out[1] - 1.3).abs() < 1e-12);
    }
}
