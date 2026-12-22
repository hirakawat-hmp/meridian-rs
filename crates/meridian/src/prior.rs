//! Prior distributions and the map from the sampler's unbounded space.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use nuts_rs::rand::{Rng, RngExt};
use rand_distr::{Beta, Distribution, Gamma, StandardNormal};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Prior {
    /// A constant. The parameter is not sampled.
    Fixed(f64),
    Normal {
        mean: f64,
        sd: f64,
    },
    HalfNormal {
        sd: f64,
    },
    /// `mu` and `sigma` are the mean and standard deviation of the logarithm.
    LogNormal {
        mu: f64,
        sigma: f64,
    },
    /// A log-normal variable plus `shift`.
    ShiftedLogNormal {
        mu: f64,
        sigma: f64,
        shift: f64,
    },
    Uniform {
        low: f64,
        high: f64,
    },
    TruncatedNormal {
        mean: f64,
        sd: f64,
        low: f64,
        high: f64,
    },
    Beta {
        a: f64,
        b: f64,
    },
    /// Its mean is `shape / rate`.
    Gamma {
        shape: f64,
        rate: f64,
    },
}

impl Prior {
    pub(crate) fn is_valid(self) -> bool {
        match self {
            Prior::Fixed(v) => v.is_finite(),
            Prior::Normal { mean, sd } => mean.is_finite() && sd.is_finite() && sd > 0.0,
            Prior::HalfNormal { sd } => sd.is_finite() && sd > 0.0,
            Prior::LogNormal { mu, sigma } => mu.is_finite() && sigma.is_finite() && sigma > 0.0,
            Prior::ShiftedLogNormal { mu, sigma, shift } => {
                mu.is_finite() && sigma.is_finite() && sigma > 0.0 && shift.is_finite()
            }
            Prior::Uniform { low, high } => low.is_finite() && high.is_finite() && low < high,
            Prior::TruncatedNormal { mean, sd, low, high } => {
                mean.is_finite()
                    && sd.is_finite()
                    && sd > 0.0
                    && low.is_finite()
                    && high.is_finite()
                    && low < high
            }
            Prior::Beta { a, b } | Prior::Gamma { shape: a, rate: b } => {
                a.is_finite() && a > 0.0 && b.is_finite() && b > 0.0
            }
        }
    }

    pub(crate) fn support(self) -> (f64, f64) {
        match self {
            Prior::Fixed(v) => (v, v),
            Prior::Normal { .. } => (f64::NEG_INFINITY, f64::INFINITY),
            Prior::HalfNormal { .. } | Prior::LogNormal { .. } | Prior::Gamma { .. } => (0.0, f64::INFINITY),
            Prior::ShiftedLogNormal { shift, .. } => (shift, f64::INFINITY),
            Prior::Beta { .. } => (0.0, 1.0),
            Prior::Uniform { low, high } | Prior::TruncatedNormal { low, high, .. } => (low, high),
        }
    }

    /// Log density at `x` without its constant, and the derivative.
    pub(crate) fn log_density(self, x: f64) -> (f64, f64) {
        let normal = |x: f64, mean: f64, sd: f64| {
            let z = (x - mean) / sd;
            (-0.5 * z * z, -z / sd)
        };
        match self {
            Prior::Fixed(_) | Prior::Uniform { .. } => (0.0, 0.0),
            Prior::Normal { mean, sd } | Prior::TruncatedNormal { mean, sd, .. } => normal(x, mean, sd),
            Prior::HalfNormal { sd } => normal(x, 0.0, sd),
            Prior::LogNormal { mu, sigma } => {
                let (lp, d) = normal(x.ln(), mu, sigma);
                (lp - x.ln(), (d - 1.0) / x)
            }
            Prior::ShiftedLogNormal { mu, sigma, shift } => {
                Prior::LogNormal { mu, sigma }.log_density(x - shift)
            }
            Prior::Beta { a, b } => {
                ((a - 1.0) * x.ln() + (b - 1.0) * (-x).ln_1p(), (a - 1.0) / x - (b - 1.0) / (1.0 - x))
            }
            Prior::Gamma { shape, rate } => ((shape - 1.0) * x.ln() - rate * x, (shape - 1.0) / x - rate),
        }
    }

    pub(crate) fn mean(self) -> f64 {
        match self {
            Prior::Fixed(v) => v,
            Prior::Normal { mean, .. } => mean,
            Prior::HalfNormal { sd } => sd * std::f64::consts::FRAC_2_PI.sqrt(),
            Prior::LogNormal { mu, sigma } => (mu + sigma * sigma / 2.0).exp(),
            Prior::ShiftedLogNormal { mu, sigma, shift } => shift + (mu + sigma * sigma / 2.0).exp(),
            Prior::Uniform { low, high } => (low + high) / 2.0,
            Prior::TruncatedNormal { mean, sd, low, high } => {
                let (a, b) = ((low - mean) / sd, (high - mean) / sd);
                let density = |z: f64| (-0.5 * z * z).exp() / (2.0 * std::f64::consts::PI).sqrt();
                mean + sd * (density(a) - density(b)) / (normal_cdf(b) - normal_cdf(a))
            }
            Prior::Beta { a, b } => a / (a + b),
            Prior::Gamma { shape, rate } => shape / rate,
        }
    }

    pub(crate) fn sd(self) -> f64 {
        match self {
            Prior::Fixed(_) => 0.0,
            Prior::Normal { sd, .. } => sd,
            Prior::HalfNormal { sd } => sd * (1.0 - std::f64::consts::FRAC_2_PI).sqrt(),
            Prior::LogNormal { sigma, .. } => self.mean() * (sigma * sigma).exp_m1().sqrt(),
            Prior::ShiftedLogNormal { mu, sigma, .. } => Prior::LogNormal { mu, sigma }.sd(),
            Prior::Uniform { low, high } => (high - low) / 12f64.sqrt(),
            Prior::TruncatedNormal { mean, sd, low, high } => {
                let (a, b) = ((low - mean) / sd, (high - mean) / sd);
                let within = normal_cdf(b) - normal_cdf(a);
                let density = |z: f64| (-0.5 * z * z).exp() / (2.0 * std::f64::consts::PI).sqrt() / within;
                let (from_a, from_b) = (density(a), density(b));
                sd * (1.0 + a * from_a - b * from_b - (from_a - from_b).powi(2)).sqrt()
            }
            Prior::Beta { a, b } => (a * b / (a + b + 1.0)).sqrt() / (a + b),
            Prior::Gamma { shape, rate } => shape.sqrt() / rate,
        }
    }

    /// `None` for a beta prior, which nothing needs the quantiles of.
    pub(crate) fn quantile(self, p: f64) -> Option<f64> {
        Some(match self {
            Prior::Fixed(v) => v,
            Prior::Normal { mean, sd } => mean + sd * normal_quantile(p),
            Prior::HalfNormal { sd } => sd * normal_quantile((1.0 + p) / 2.0),
            Prior::LogNormal { mu, sigma } => (mu + sigma * normal_quantile(p)).exp(),
            Prior::ShiftedLogNormal { mu, sigma, shift } => shift + (mu + sigma * normal_quantile(p)).exp(),
            Prior::Uniform { low, high } => low + p * (high - low),
            Prior::TruncatedNormal { mean, sd, low, high } => {
                let (a, b) = (normal_cdf((low - mean) / sd), normal_cdf((high - mean) / sd));
                mean + sd * normal_quantile(a + p * (b - a))
            }
            Prior::Beta { .. } => return None,
            Prior::Gamma { shape, rate } => {
                let (mut low, mut high) = (0.0, shape + 1.0);
                while gamma_cdf(shape, high) < p {
                    high *= 2.0;
                }
                for _ in 0..80 {
                    let middle = (low + high) / 2.0;
                    if gamma_cdf(shape, middle) < p { low = middle } else { high = middle }
                }
                low / rate
            }
        })
    }

    /// Only for valid priors.
    pub(crate) fn sample(self, rng: &mut impl Rng) -> f64 {
        let mut normal = |mean: f64, sd: f64| mean + sd * rng.sample::<f64, _>(StandardNormal);
        match self {
            Prior::Fixed(v) => v,
            Prior::Normal { mean, sd } => normal(mean, sd),
            Prior::HalfNormal { sd } => normal(0.0, sd).abs(),
            Prior::LogNormal { mu, sigma } => normal(mu, sigma).exp(),
            Prior::ShiftedLogNormal { mu, sigma, shift } => shift + normal(mu, sigma).exp(),
            Prior::Uniform { low, high } => rng.random_range(low..high),
            // Rejection, from whichever of the normal and the uniform fits better.
            Prior::TruncatedNormal { mean, sd, low, high } => {
                if (low - sd..=high + sd).contains(&mean) && high - low > sd {
                    loop {
                        let x = mean + sd * rng.sample::<f64, _>(StandardNormal);
                        if (low..=high).contains(&x) {
                            return x;
                        }
                    }
                }
                let highest = self.log_density(mean.clamp(low, high)).0;
                loop {
                    let x = rng.random_range(low..high);
                    if rng.random::<f64>().ln() < self.log_density(x).0 - highest {
                        return x;
                    }
                }
            }
            Prior::Beta { a, b } => Beta::new(a, b).expect("a valid prior").sample(rng),
            Prior::Gamma { shape, rate } => Gamma::new(shape, 1.0 / rate).expect("a valid prior").sample(rng),
        }
    }

    /// Maps unbounded `q` into the support. Returns `(x, dx/dq, ln dx/dq, d(ln dx/dq)/dq)`.
    pub(crate) fn constrain(self, q: f64) -> (f64, f64, f64, f64) {
        match self.support() {
            (low, high) if low.is_finite() && high.is_finite() => {
                let p = 1.0 / (1.0 + (-q).exp());
                // ln p(1-p), written to stay finite when p rounds to 0 or 1.
                let ln_pq = -q.abs() - 2.0 * (-q.abs()).exp().ln_1p();
                let width = high - low;
                (low + width * p, width * ln_pq.exp(), width.ln() + ln_pq, 1.0 - 2.0 * p)
            }
            (low, _) if low.is_finite() => (low + q.exp(), q.exp(), q, 1.0),
            _ => (q, 1.0, 0.0, 0.0),
        }
    }
}

pub(crate) fn normal_cdf(z: f64) -> f64 {
    0.5 * libm::erfc(-z / std::f64::consts::SQRT_2)
}

/// The logarithm of the probability above `z`, and the density at `z` over that probability.
pub(crate) fn ln_normal_tail(z: f64) -> (f64, f64) {
    let ln_density = -0.5 * z * z - 0.5 * (2.0 * std::f64::consts::PI).ln();
    if z < 30.0 {
        let above = normal_cdf(-z);
        return (above.ln(), ln_density.exp() / above);
    }
    // Before the probability rounds to 0.
    let series = 1.0 - z.powi(-2) + 3.0 * z.powi(-4);
    (ln_density + (series / z).ln(), z / series)
}

/// For a rate of 1.
fn gamma_cdf(shape: f64, x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    let (mut term, mut sum, mut n) = (1.0, 1.0, shape);
    while term > 1e-17 * sum {
        n += 1.0;
        term *= x / n;
        sum += term;
    }
    ((shape * x.ln() - x - libm::lgamma(shape + 1.0)).exp() * sum).min(1.0)
}

fn normal_quantile(p: f64) -> f64 {
    let (mut low, mut high) = (-40.0, 40.0);
    for _ in 0..80 {
        let middle = (low + high) / 2.0;
        if normal_cdf(middle) < p { low = middle } else { high = middle }
    }
    low
}

#[cfg(test)]
mod tests {
    use nuts_rs::rand::{SeedableRng, rngs::StdRng};

    use super::*;

    #[test]
    fn samples_follow_the_density() {
        let priors = [
            Prior::HalfNormal { sd: 5.0 },
            Prior::ShiftedLogNormal { mu: 0.7, sigma: 0.4, shift: 0.1 },
            Prior::TruncatedNormal { mean: 0.8, sd: 0.8, low: 0.1, high: 10.0 },
            Prior::TruncatedNormal { mean: 5.0, sd: 1.0, low: 0.0, high: 3.0 },
            Prior::TruncatedNormal { mean: 0.2, sd: 4.0, low: 0.0, high: 1.0 },
            Prior::Beta { a: 1.0, b: 99.0 },
            Prior::Gamma { shape: 3.0, rate: 2.0 },
        ];
        let mut rng = StdRng::seed_from_u64(1);
        for p in priors {
            // Mean and variance from the density, over the unbounded space.
            let (mut total, mut first, mut second) = (0.0, 0.0, 0.0);
            for i in -40_000..40_000 {
                let (x, _, ln_dx, _) = p.constrain(i as f64 * 1e-3);
                let weight = (p.log_density(x).0 + ln_dx).exp();
                if weight.is_finite() {
                    total += weight;
                    first += weight * x;
                    second += weight * x * x;
                }
            }
            let (mean, variance) = (first / total, second / total - (first / total).powi(2));
            let n = 100_000;
            let ours = (0..n).map(|_| p.sample(&mut rng)).sum::<f64>() / n as f64;
            assert!((ours - mean).abs() < 4.0 * (variance / n as f64).sqrt(), "{p:?}: {ours} vs {mean}");
            assert!((p.mean() - mean).abs() < 1e-6 * mean.abs(), "{p:?}: {} vs {mean}", p.mean());
            assert!(
                (p.sd() / variance.sqrt() - 1.0).abs() < 1e-5,
                "{p:?}: {} vs {}",
                p.sd(),
                variance.sqrt()
            );
            let Some(quantile) = p.quantile(0.3) else { continue };
            let below = (0..n).filter(|_| p.sample(&mut rng) < quantile).count() as f64 / n as f64;
            assert!((below - 0.3).abs() < 4.0 * (0.21 / n as f64).sqrt(), "{p:?}: {below}");
        }
    }

    #[test]
    fn gamma_with_a_shape_of_1_is_exponential() {
        let gamma = Prior::Gamma { shape: 1.0, rate: 2.0 };
        for p in [0.01f64, 0.5, 0.999] {
            let expected = -(-p).ln_1p() / 2.0;
            assert!((gamma.quantile(p).unwrap() - expected).abs() < 1e-12, "{p}");
        }
    }

    #[test]
    fn tail_is_smooth() {
        let h = 1e-5;
        for z in [-3.0, 0.0, 8.0, 29.9999999, 30.0, 60.0] {
            let slope = (ln_normal_tail(z + h).0 - ln_normal_tail(z - h).0) / (2.0 * h);
            let hazard = ln_normal_tail(z).1;
            assert!((slope + hazard).abs() < 2e-3 * (1.0 + hazard), "{z}: {slope}, {hazard}");
        }
    }

    #[test]
    fn derivatives_match_finite_differences() {
        let priors = [
            Prior::Normal { mean: 1.0, sd: 2.0 },
            Prior::HalfNormal { sd: 5.0 },
            Prior::LogNormal { mu: 0.2, sigma: 0.9 },
            Prior::Uniform { low: 0.0, high: 1.0 },
            Prior::TruncatedNormal { mean: 0.8, sd: 0.8, low: 0.1, high: 10.0 },
            Prior::ShiftedLogNormal { mu: 0.7, sigma: 0.4, shift: 0.1 },
            Prior::Beta { a: 2.0, b: 9.0 },
            Prior::Gamma { shape: 3.0, rate: 2.0 },
        ];
        let h = 1e-6;
        for p in priors {
            for q in [-3.0, -0.5, 0.0, 1.2] {
                let (x, dx, ln_dx, d_ln_dx) = p.constrain(q);
                let (up, _, ln_up, _) = p.constrain(q + h);
                let (down, _, ln_down, _) = p.constrain(q - h);
                let slope = (p.log_density(x + h).0 - p.log_density(x - h).0) / (2.0 * h);
                assert!(((up - down) / (2.0 * h) - dx).abs() < 1e-6 * (1.0 + dx), "{p:?}");
                assert!((dx.ln() - ln_dx).abs() < 1e-9, "{p:?}");
                assert!(((ln_up - ln_down) / (2.0 * h) - d_ln_dx).abs() < 1e-6, "{p:?}");
                assert!((slope - p.log_density(x).1).abs() < 1e-3, "{p:?}");
            }
        }
    }
}
