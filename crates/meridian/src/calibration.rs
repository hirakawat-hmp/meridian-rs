//! A prior for the ROI of a channel from experiments.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::data::{InputData, KpiType, day_number};
use crate::model::ModelSpec;
use crate::prior::Prior;
use crate::transform::{Decay, decay_weights};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Experiment {
    /// Incremental revenue per unit of spend, or incremental KPI if `kpi_type` is `non_revenue`.
    pub estimate: f64,
    pub standard_error: f64,
    /// What `estimate` counts.
    pub kpi_type: KpiType,
    /// Spend of the channel during the experiment, in all.
    pub spend: f64,
    /// First day, as yyyy-mm-dd.
    pub start: String,
    /// Last day, as yyyy-mm-dd.
    pub end: String,
    /// Added to the factor of the estimate.
    #[serde(default)]
    pub estimate_adjustment: f64,
    /// Added to the share by which the variance grows.
    #[serde(default)]
    pub variance_adjustment: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoiPrior {
    pub prior: Prior,
    /// One per experiment.
    pub experiments: Vec<Adjusted>,
}

/// An experiment as evidence for the ROI of all dates.
#[derive(Debug, Clone, Serialize)]
pub struct Adjusted {
    pub roi: f64,
    pub standard_error: f64,
    /// Factor of the estimate, for the effect after the end of the experiment.
    pub duration_factor: f64,
    /// Shares by which the variance grows: for the effect after the end, for spend per day that
    /// differs from that of the data, and for the time since the experiment.
    pub variance_for_duration: f64,
    pub variance_for_spend: f64,
    pub variance_for_age: f64,
}

/// Turns experiments on a paid channel into a prior for its ROI. `baseline` is what was believed
/// before them, by default any positive ROI alike. `alpha` is the expected adstock decay.
pub fn roi_prior(
    data: &InputData,
    spec: &ModelSpec,
    channel: &str,
    experiments: &[Experiment],
    baseline: Option<Prior>,
    alpha: f64,
) -> Result<RoiPrior> {
    let m = data.channels.iter().position(|c| c.name == channel);
    let m = m.ok_or_else(|| format!("`{channel}` is not a paid channel"))?;
    let per_kpi = data.revenue_per_kpi.as_ref().ok_or("a prior from experiments needs revenue per KPI")?;
    let per_kpi = per_kpi.iter().sum::<f64>() / per_kpi.len() as f64;
    if experiments.is_empty() {
        return Err("at least one experiment is needed".into());
    }
    if !(0.0..=1.0).contains(&alpha) {
        return Err("alpha must be between 0 and 1".into());
    }
    if baseline.is_some_and(|b| !b.is_valid() || matches!(b, Prior::Fixed(_))) {
        return Err("the baseline prior is not valid".into());
    }
    let decay = *spec.adstock_decay.get(m).or(spec.adstock_decay.first()).ok_or("adstock_decay is empty")?;
    let day = |date: &str| day_number(date).ok_or_else(|| format!("`{date}` is not a date"));
    let days = data.times.iter().map(|t| day(t)).collect::<std::result::Result<Vec<_>, _>>()?;
    let (Some(first), Some(last)) = (days.first(), days.last()) else {
        return Err("the data has no dates".into());
    };
    // Months differ in length.
    let interval = ((last - first) as f64 / (days.len() - 1).max(1) as f64).round_ties_even().max(1.0);
    let total: f64 = data.channels[m].spend.iter().sum();
    let daily = total / ((last - first) as f64 + interval);

    let adjust = |e: &Experiment| -> Result<Adjusted> {
        let (start, end) = (day(&e.start)?, day(&e.end)?);
        if start >= end {
            return Err("an experiment must end after it starts".into());
        }
        if !(e.spend > 0.0 && e.spend <= total) {
            let message =
                format!("the spend of an experiment must be above 0 and at most {total}, all of `{channel}`");
            return Err(message.into());
        }
        let revenue = if e.kpi_type == KpiType::Revenue { 1.0 } else { per_kpi };
        // As Meridian counts them, without the last day.
        let duration = (end - start) as f64;
        let captured = captured(decay, alpha, spec.max_lag, (duration / interval).round_ties_even());
        let ratio = e.spend / duration / daily;
        // Half as good after 52 weeks.
        let weeks = (last - end).max(0) as f64 / 7.0;
        let (duration_factor, variance_for_duration) = (1.0 / captured, (1.0 / captured - 1.0).max(0.0));
        let (variance_for_spend, variance_for_age) =
            (ratio.max(1.0 / ratio) - 1.0, (weeks / 52.0).exp2() - 1.0);
        let growth =
            1.0 + variance_for_duration + variance_for_spend + variance_for_age + e.variance_adjustment;
        let out = Adjusted {
            roi: (duration_factor + e.estimate_adjustment) * e.estimate * revenue,
            standard_error: e.standard_error * revenue * growth.sqrt(),
            duration_factor,
            variance_for_duration,
            variance_for_spend,
            variance_for_age,
        };
        if !(e.standard_error > 0.0
            && out.standard_error > 0.0
            && out.standard_error.is_finite()
            && out.roi.is_finite())
        {
            return Err("the standard error of an experiment must be above 0, also once adjusted".into());
        }
        if e.estimate + 1.96 * e.standard_error < 0.0 || out.roi + 1.96 * out.standard_error < 0.0 {
            return Err(
                "an experiment found a negative effect, which a prior on a positive ROI cannot hold".into()
            );
        }
        Ok(out)
    };
    let experiments = experiments.iter().map(adjust).collect::<Result<Vec<_>>>()?;
    let prior = merge(&experiments, baseline)?;
    Ok(RoiPrior { prior, experiments })
}

/// Share of the effect of media that falls within `periods` of it. Above 1 for a geometric decay if
/// the experiment is longer than the lags of the model.
fn captured(decay: Decay, alpha: f64, max_lag: usize, periods: f64) -> f64 {
    if periods == 0.0 {
        return 1e-6;
    }
    if alpha == 0.0 {
        return 1.0;
    }
    let periods = periods as usize;
    let share = match decay {
        Decay::Geometric => {
            let sum = |n: usize| (0..n).map(|lag| alpha.powi(lag as i32)).sum::<f64>();
            sum(periods) / sum(max_lag + 1)
        }
        Decay::Binomial => {
            decay_weights(decay, alpha, max_lag + 1).0.iter().take(periods).sum::<f64>().min(1.0)
        }
    };
    share.max(1e-6)
}

/// The prior that is closest to the baseline updated by the experiments.
fn merge(experiments: &[Adjusted], baseline: Option<Prior>) -> Result<Prior> {
    let normals = experiments.iter().map(|e| Prior::Normal { mean: e.roi, sd: e.standard_error });
    let parts: Vec<Prior> = baseline.into_iter().chain(normals).collect();
    let (low_end, high_end) = baseline.map_or((0.0, f64::INFINITY), Prior::support);
    // The points and their weights, which add up to 1.
    let grid = |low: f64, high: f64, n: usize| -> Result<(Vec<f64>, Vec<f64>)> {
        let x: Vec<f64> = (0..n).map(|i| low + (high - low) * i as f64 / (n - 1) as f64).collect();
        let ln_density = |&x: &f64| {
            if x > low_end && x < high_end {
                parts.iter().map(|p| p.log_density(x).0).sum()
            } else {
                f64::NEG_INFINITY
            }
        };
        let lp: Vec<f64> = x.iter().map(ln_density).collect();
        let highest = lp.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        if !highest.is_finite() {
            return Err("the baseline prior and the experiments contradict each other".into());
        }
        let density: Vec<f64> = lp.iter().map(|lp| (lp - highest).exp()).collect();
        let total: f64 = density.iter().sum();
        Ok((x, density.iter().map(|d| d / total).collect()))
    };
    let reach = |sign: f64| parts.iter().map(move |p| p.mean() + sign * 5.0 * p.sd());
    let (low, high) =
        (reach(-1.0).fold(f64::INFINITY, f64::min), reach(1.0).fold(f64::NEG_INFINITY, f64::max));
    let (x, weights) = grid(low, high, 2000)?;
    let mut below = 0.0;
    let cumulative: Vec<f64> = (weights.iter())
        .map(|w| {
            below += w;
            below
        })
        .collect();
    let at = |p: f64| x[cumulative.partition_point(|c| *c < p).min(x.len() - 1)];
    let (x, weights) = grid(at(0.001), at(0.999), 10_000)?;

    let mean_of = |f: &dyn Fn(f64) -> f64| x.iter().zip(&weights).map(|(x, w)| w * f(*x)).sum::<f64>();
    let mean = mean_of(&|x| x);
    let sd = mean_of(&|x| (x - mean).powi(2)).sqrt();
    let normal = (low_end < 0.0).then(|| (Prior::Normal { mean, sd }, entropy_of_normal(sd)));
    // The others have no place for negative values, unless these weigh next to nothing.
    let negative: f64 = x.iter().zip(&weights).filter(|(x, _)| **x <= 0.0).map(|(_, w)| w).sum();
    let positive = |f: &dyn Fn(f64) -> f64| mean_of(&|x| if x > 0.0 { f(x) } else { 0.0 }) / (1.0 - negative);
    let (mean, mean_ln) = (positive(&|x| x), positive(&f64::ln));
    let sigma = positive(&|x| (x.ln() - mean_ln).powi(2)).sqrt();
    let penalty = |loss: f64| (1.0 - negative) * loss + 1e10 * negative;
    let log_normal = (Prior::LogNormal { mu: mean_ln, sigma }, penalty(mean_ln + entropy_of_normal(sigma)));
    let gap = mean.ln() - mean_ln;
    // ln a - digamma(a) falls from infinity to 0.
    let (mut few, mut many) = (0.25 / gap, 1.0 / gap);
    for _ in 0..80 {
        let middle = (few + many) / 2.0;
        if middle.ln() - digamma(middle) > gap { few = middle } else { many = middle }
    }
    let (shape, rate) = (few, few / mean);
    let loss = libm::lgamma(shape) - shape * rate.ln() - (shape - 1.0) * mean_ln + rate * mean;
    let gamma = (Prior::Gamma { shape, rate }, penalty(loss));
    let candidates = normal.into_iter().chain([log_normal, gamma]);
    let best =
        candidates.filter(|(p, loss)| p.is_valid() && loss.is_finite()).min_by(|a, b| a.1.total_cmp(&b.1));
    Ok(best.ok_or("no prior fits the experiments")?.0)
}

/// Mean of minus the log density of a normal variable.
fn entropy_of_normal(sd: f64) -> f64 {
    sd.ln() + 0.5 * (2.0 * std::f64::consts::PI).ln() + 0.5
}

fn digamma(mut x: f64) -> f64 {
    let mut out = 0.0;
    while x < 10.0 {
        out -= 1.0 / x;
        x += 1.0;
    }
    let y = x.powi(-2);
    out + x.ln()
        - 0.5 / x
        - y * (1.0 / 12.0 - y * (1.0 / 120.0 - y * (1.0 / 252.0 - y * (1.0 / 240.0 - y / 132.0))))
}
