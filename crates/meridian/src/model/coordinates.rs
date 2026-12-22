//! The coordinates the sampler moves in. Intercepts, geo effects, controls and media can cancel
//! each other out, so their posterior is a long narrow ridge in the parameters themselves. These
//! coordinates are nearly independent instead. The Jacobian makes the posterior exactly the same.

use super::*;

#[derive(Debug, Clone, Default)]
pub(super) struct Coordinates {
    /// By control; `None` if gamma and its deviations stand for themselves.
    pilots: Vec<Option<Pilot>>,
    /// Whether the mean expected KPI by geo, relative to the baseline, stands for tau.
    geo_levels: bool,
    /// By knot, what a time period adds to the mean expected KPI around it, which stands for the
    /// knot value. 0 if the knot value stands for itself.
    knot_shares: Vec<f64>,
}

/// Rough coefficients of a control by geo, with their variances. They only affect the speed.
#[derive(Debug, Clone)]
struct Pilot {
    slopes: Vec<f64>,
    variances: Vec<f64>,
}

impl Pilot {
    /// Regresses the KPI on the control by geo, both without their geo and time means.
    fn new(kpi: &[f64], control: &[f64], n_times: usize) -> Pilot {
        let (y, x) = (without_means(kpi, n_times), without_means(control, n_times));
        let by_geo = y.chunks(n_times).zip(x.chunks(n_times)).map(|(y, x)| {
            // The 1 keeps both finite for a control that hardly varies.
            let xx = dot(x, x) + 1.0;
            let slope = dot(x, y) / xx;
            let squares: f64 = y.iter().zip(x).map(|(y, x)| (y - slope * x).powi(2)).sum();
            (slope, (squares / n_times as f64 / xx).max(1e-12))
        });
        let (slopes, variances) = by_geo.unzip();
        Pilot { slopes, variances }
    }
}

fn without_means(x: &[f64], n_times: usize) -> Vec<f64> {
    let mut x = x.to_vec();
    let n_geos = x.len() / n_times;
    if n_geos > 1 {
        let by_time = time_means(&x, n_times);
        x.chunks_mut(n_times).for_each(|x| add_scaled(x, -1.0, &by_time));
    }
    for x in x.chunks_mut(n_times) {
        let mean = mean(x);
        x.iter_mut().for_each(|x| *x -= mean);
    }
    x
}

/// Means over geos of `[geo][time]`.
fn time_means(x: &[f64], n_times: usize) -> Vec<f64> {
    let mut means = vec![0.0; n_times];
    let share = n_times as f64 / x.len() as f64;
    x.chunks(n_times).for_each(|x| add_scaled(&mut means, share, x));
    means
}

/// Relative to the baseline, equally uncertain geo means have covariance `I + 11'`.
/// Multiplies by its square root.
fn correlate(x: &mut [f64]) {
    let shift = ((x.len() as f64 + 1.0).sqrt() - 1.0) * mean(x);
    x.iter_mut().for_each(|x| *x += shift);
}

impl Coordinates {
    pub(super) fn new(model: &Model) -> Coordinates {
        let (n_geos, n_times) = (model.n_geos as f64, model.n_times as f64);
        let noise = without_means(&model.kpi, model.n_times);
        let noise = dot(&noise, &noise) / noise.len() as f64;
        // Whether data with this variance tell more than the prior. The 5 comes from timing fits.
        // Priors with bounds are out, as the coordinates cannot respect these.
        let data_wins = |i: usize, variance: f64| match model.priors[i] {
            Prior::Normal { sd, .. } => 5.0 * sd * sd > variance,
            _ => false,
        };

        let pilots = model.controls.iter().enumerate().map(|(c, control)| {
            let pilot = Pilot::new(&model.kpi, control, model.n_times);
            data_wins(model.offsets[GAMMA] + c, mean(&pilot.variances) / n_geos).then_some(pilot)
        });
        // A limit on the baseline has coordinates of its own for the knots.
        let use_levels = model.baseline_limit.is_none();
        let mut weights = vec![0.0; model.block(KNOTS).len()];
        for k in &model.knots {
            weights[k.left] += k.left_weight;
            weights[k.right] += 1.0 - k.left_weight;
        }
        let shares = model.block(KNOTS).zip(weights).map(|(i, weight)| {
            if use_levels && data_wins(i, noise / (n_geos * weight)) { 1.0 / weight } else { 0.0 }
        });
        Coordinates {
            pilots: pilots.collect(),
            geo_levels: model.n_geos > 1 && model.block(TAU).all(|i| data_wins(i, noise / n_times)),
            knot_shares: shares.collect(),
        }
    }
}

impl Model {
    /// Turns the coordinates in `theta` into the parameters. Also returns the pass through each
    /// channel and the expected KPI.
    pub(super) fn to_parameters(&self, theta: &mut [f64]) -> (Vec<ChannelPass>, Vec<f64>) {
        let (n_geos, n_times, shares) = (self.n_geos, self.n_times, &self.coordinates.knot_shares);
        // Given xi and the pilot, the posterior of gamma and its deviations is standard normal.
        for (c, pilot) in self.coordinates.pilots.iter().enumerate() {
            let Some(p) = pilot else { continue };
            let xi2 = theta[self.offsets[XI] + c].powi(2);
            let scale = ((xi2 + mean(&p.variances)) / n_geos as f64).sqrt();
            let gamma = mean(&p.slopes) + scale * theta[self.offsets[GAMMA] + c];
            theta[self.offsets[GAMMA] + c] = gamma;
            let xi = theta[self.offsets[XI] + c];
            let dev = &mut theta[self.offsets[GAMMA_DEV] + c * n_geos..][..n_geos];
            for ((dev, slope), variance) in dev.iter_mut().zip(&p.slopes).zip(&p.variances) {
                let total = xi2 + variance;
                *dev = xi * (slope - gamma) / total + (variance / total).sqrt() * *dev;
            }
        }

        let mut tau = theta[self.block(TAU)].to_vec();
        let mut knots = theta[self.block(KNOTS)].to_vec();
        theta[self.block(TAU)].fill(0.0);
        theta[self.block(KNOTS)].fill(0.0);
        let channels = self.channels(theta);
        let mut expected = self.expected(theta, &channels);
        if self.coordinates.geo_levels {
            correlate(&mut tau);
            let levels: Vec<f64> = expected.chunks(n_times).map(mean).collect();
            for (g, level) in levels.iter().enumerate() {
                if let Some(i) = self.tau_index(g) {
                    tau[i] -= level - levels[self.baseline_geo];
                }
            }
        }
        for (g, expected) in expected.chunks_mut(n_times).enumerate() {
            let tau = self.tau_index(g).map_or(0.0, |i| tau[i]);
            expected.iter_mut().for_each(|e| *e += tau);
        }
        for (k, mean) in self.knots.iter().zip(time_means(&expected, n_times)) {
            knots[k.left] -= k.left_weight * shares[k.left] * mean;
            knots[k.right] -= (1.0 - k.left_weight) * shares[k.right] * mean;
        }
        theta[self.block(TAU)].copy_from_slice(&tau);
        theta[self.block(KNOTS)].copy_from_slice(&knots);
        self.place_knots(theta, |_, q, low| low + q.exp());
        let intercepts = self.intercepts(&theta[self.block(KNOTS)]);
        expected.chunks_mut(n_times).for_each(|e| add_scaled(e, 1.0, &intercepts));
        (channels, expected)
    }

    /// Takes the gradients in tau and the knots to their coordinates, and adds to the derivative
    /// `d` in the expected KPI what the other parameters do through them.
    pub(super) fn levels_back(&self, d: &mut [f64], grad: &mut [f64]) {
        let (n_geos, n_times, shares) = (self.n_geos, self.n_times, &self.coordinates.knot_shares);
        let by_knot: Vec<f64> = grad[self.block(KNOTS)].iter().zip(shares).map(|(g, s)| g * s).collect();
        let by_time: Vec<f64> = self.intercepts(&by_knot).iter().map(|x| -x / n_geos as f64).collect();
        d.chunks_mut(n_times).for_each(|d| add_scaled(d, 1.0, &by_time));
        let total = sum(&by_time);
        grad[self.block(TAU)].iter_mut().for_each(|g| *g += total);
        if self.coordinates.geo_levels {
            let d_tau = &mut grad[self.block(TAU)];
            let total = sum(d_tau);
            for (g, d) in d.chunks_mut(n_times).enumerate() {
                let shift = self.tau_index(g).map_or(total, |i| -d_tau[i]) / n_times as f64;
                d.iter_mut().for_each(|d| *d += shift);
            }
            correlate(d_tau);
        }
    }

    /// Takes the gradient in the parameters of the controls to their coordinates. Adds that of the
    /// log Jacobian, which it returns.
    pub(super) fn controls_back(&self, theta: &[f64], grad: &mut [f64]) -> f64 {
        let n_geos = self.n_geos;
        let mut ln_jacobian = 0.0;
        for (c, pilot) in self.coordinates.pilots.iter().enumerate() {
            let Some(p) = pilot else { continue };
            let (gamma, xi) = (theta[self.offsets[GAMMA] + c], theta[self.offsets[XI] + c]);
            let (mut d_gamma, mut d_xi) = (0.0, 0.0);
            let dev = self.offsets[GAMMA_DEV] + c * n_geos;
            for (i, (slope, variance)) in (dev..).zip(p.slopes.iter().zip(&p.variances)) {
                let total = xi * xi + variance;
                let shift = (slope - gamma) / total;
                let scale = (variance / total).sqrt();
                d_gamma -= grad[i] * xi / total;
                d_xi += grad[i] * (shift * variance - xi * theta[i]) / total - xi / total;
                grad[i] *= scale;
                ln_jacobian += scale.ln();
            }
            let total = xi * xi + mean(&p.variances);
            let scale = (total / n_geos as f64).sqrt();
            d_gamma += grad[self.offsets[GAMMA] + c];
            grad[self.offsets[GAMMA] + c] = d_gamma * scale;
            grad[self.offsets[XI] + c] += d_xi + (d_gamma * (gamma - mean(&p.slopes)) + 1.0) * xi / total;
            ln_jacobian += scale.ln();
        }
        ln_jacobian
    }
}
