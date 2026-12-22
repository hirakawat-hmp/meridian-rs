//! Checks of a fitted model: convergence, plausibility and fit.

use nuts_rs::rand::{RngExt, SeedableRng, rngs::StdRng};

use serde::Serialize;

use crate::Result;
use crate::analysis::{Analyzer, Scope};
use crate::data::mean;
use crate::eda::correlation;
use crate::model::PARAMETERS;
use crate::prior::normal_cdf;

/// Meridian's thresholds.
const MAX_RHAT: f64 = 1.2;
const MAX_RHAT_AT_ALL: f64 = 10.0;
const NEGATIVE_BASELINE: (f64, f64) = (0.2, 0.8);
const MIN_P_VALUE: f64 = 0.05;
const SHIFT_SIGNIFICANCE: f64 = 0.05;
const N_BOOTSTRAPS: usize = 1000;
const ROI_PRIOR_RANGE: (f64, f64) = (0.01, 0.99);
const ROI_BOUNDS: (f64, f64) = (0.5, 20.0);
const HDI_PROBABILITY: f64 = 0.8;
/// Width of the interval above relative to the median, under Meridian's default prior.
const PRIOR_RELATIVE_WIDTH: f64 = 2.0687;
const MIN_CORRELATION: f64 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pass,
    Review,
    Fail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    /// The highest R-hat of the sampled parameters. NaN with a single chain or draw.
    Convergence,
    /// Probability that the baseline is negative.
    Baseline,
    /// Two-sided p-value of the total outcome under the posterior predictive distribution.
    PosteriorPredictive,
    /// R² of the expected outcome by date. With a holdout, the lowest of that on all data, on
    /// the data of the fit and on the data held out.
    GoodnessOfFit,
    /// Share of the channels whose ROI the data says nothing about: the posterior is where
    /// the prior is.
    PriorPosteriorShift,
    /// Mean ROI by channel, which should not be in the far tail of a custom prior.
    RoiConsistency,
    /// Mean ROI by channel, which should be credible for the channel's share of spend.
    ImplausibleRoi,
    /// Uncertainty of the ROI by channel, relative to the prior and weighted by spend.
    HighVariance,
    /// Highest correlation of the media of a channel with a control in any geo. If it is
    /// low, the controls may lack a confounder.
    /// Without any controls, there is no value.
    PotentialBias,
}

#[derive(Debug, Clone, Serialize)]
pub struct CheckResult {
    pub check: Check,
    pub status: Status,
    /// `None` for a check that only has values by channel.
    pub value: Option<f64>,
    pub channels: Vec<ChannelResult>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChannelResult {
    pub channel: String,
    pub status: Status,
    /// `None` if the check has no single number.
    pub value: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Health {
    /// `Fail` if any check fails. Without convergence, the other checks mean little.
    pub status: Status,
    /// Meridian's summary of the checks, from 0 to 100.
    pub score: f64,
    /// Only the checks that apply to the model.
    pub checks: Vec<CheckResult>,
    /// The highest R-hat of each parameter that is sampled.
    pub rhat: Vec<(&'static str, f64)>,
}

/// Runs all checks, on all geos and dates.
pub fn review(analyzer: &Analyzer) -> Result<Health> {
    let model = analyzer.model;
    let data = &model.data;
    let scope = Scope::default();
    let overall = |check, status, value| CheckResult { check, status, value: Some(value), channels: vec![] };

    let rhat = rhat_by_parameter(analyzer);
    let max_rhat = rhat.iter().map(|r| r.1).fold(f64::NAN, f64::max);
    let converged = if max_rhat < MAX_RHAT { Status::Pass } else { Status::Fail };

    let negative = analyzer.baseline(&scope)?.negative_probability;
    let (review_at, fail_at) = NEGATIVE_BASELINE;
    let baseline = match negative {
        p if p > fail_at => Status::Fail,
        p if p >= review_at => Status::Review,
        _ => Status::Pass,
    };
    let p_value = posterior_predictive_p_value(analyzer)?;
    let accuracy = analyzer.predictive_accuracy(&scope)?;
    let r_squared = accuracy.all.national.r_squared;
    let parts = accuracy.holdout.iter().flat_map(|h| [h.train, h.test]);
    let lowest_r_squared = parts.map(|fit| fit.national.r_squared).fold(r_squared, f64::min);

    let mut checks = vec![
        overall(Check::Convergence, converged, max_rhat),
        overall(Check::Baseline, baseline, negative),
        overall(
            Check::PosteriorPredictive,
            if p_value >= MIN_P_VALUE { Status::Pass } else { Status::Fail },
            p_value,
        ),
        overall(
            Check::GoodnessOfFit,
            if lowest_r_squared > 0.0 { Status::Pass } else { Status::Review },
            lowest_r_squared,
        ),
    ];

    let roi_range = model.range("roi_m").expect("a known parameter");
    let rois: Vec<Vec<f64>> =
        roi_range.map(|i| analyzer.draws.iter().map(|d| d[i]).collect::<Vec<_>>()).collect();
    // Other channels have no ROI among their parameters.
    let with_roi: Vec<usize> = (0..rois.len()).filter(|m| model.roi_prior(*m).is_some()).collect();
    let by_channel = |check, channels: &[usize], f: &dyn Fn(usize) -> (bool, Option<f64>)| {
        let channel = |m: &usize| {
            let (passes, value) = f(*m);
            let status = if passes { Status::Pass } else { Status::Review };
            ChannelResult { channel: data.channels[*m].name.clone(), status, value }
        };
        let channels: Vec<_> = channels.iter().map(channel).collect();
        let status = channels.iter().map(|c| c.status).max().unwrap_or(Status::Pass);
        CheckResult { check, status, value: None, channels }
    };
    let failing = |result: &CheckResult| {
        let n = result.channels.iter().filter(|c| c.status != Status::Pass).count();
        n as f64 / result.channels.len() as f64
    };

    let mut not_shifted = None;
    if !with_roi.is_empty() {
        let mut shift = by_channel(Check::PriorPosteriorShift, &with_roi, &|m| {
            (model.roi_prior(m).is_some_and(|prior| is_shifted(prior, &rois[m])), None)
        });
        not_shifted = Some(failing(&shift));
        shift.value = not_shifted;
        checks.push(shift);
    }
    let mut inconsistent = None;
    if model.has_custom_roi_prior {
        let result = by_channel(Check::RoiConsistency, &with_roi, &|m| {
            let quantile = |p| model.roi_prior(m)?.quantile(p);
            let (low, high) = (quantile(ROI_PRIOR_RANGE.0), quantile(ROI_PRIOR_RANGE.1));
            let mean = mean(&rois[m]);
            (low.is_some_and(|q| mean >= q) && high.is_some_and(|q| mean <= q), Some(mean))
        });
        inconsistent = Some(failing(&result));
        checks.push(result);
    }
    if data.revenue_per_kpi.is_some() && !with_roi.is_empty() {
        let spend = analyzer.spend(&analyzer.selected(&scope)?);
        let total: f64 = spend.iter().sum();
        let share: Vec<f64> = spend.iter().map(|s| s / total).collect();
        checks.push(by_channel(Check::ImplausibleRoi, &with_roi, &|m| {
            let roi = mean(&rois[m]);
            let too_low = share[m] > 0.0 && roi / share[m] < ROI_BOUNDS.0;
            (roi * share[m] <= ROI_BOUNDS.1 && !too_low, Some(roi))
        }));
        checks.push(by_channel(Check::HighVariance, &with_roi, &|m| {
            let ratio = relative_width(&rois[m]) / PRIOR_RELATIVE_WIDTH * share[m];
            (ratio <= 1.0, Some(ratio))
        }));
    }
    if data.revenue_per_kpi.is_some() {
        if data.controls.is_empty() {
            let (check, status) = (Check::PotentialBias, Status::Review);
            checks.push(CheckResult { check, status, value: None, channels: vec![] });
        } else {
            let max = |m| max_control_correlation(analyzer, m);
            let all: Vec<usize> = (0..rois.len()).collect();
            checks
                .push(by_channel(Check::PotentialBias, &all, &|m| (max(m) >= MIN_CORRELATION, Some(max(m)))));
        }
    }

    let passing = |share: f64| 100.0 * (1.0 - share).powf(0.4);
    let scores = [
        (0.3, Some(100.0 * (1.0 - ((negative - review_at) / (fail_at - review_at)).clamp(0.0, 1.0)))),
        (0.3, Some(if p_value > MIN_P_VALUE { 100.0 } else { 0.0 })),
        (0.1, Some(100.0 / (1.0 + (-15.0 * (r_squared - 0.5)).exp()))),
        (0.15, not_shifted.map(passing)),
        (0.15, inconsistent.map(passing)),
    ];
    let used = || scores.iter().filter_map(|(weight, score)| Some((weight, (*score)?)));
    let score = used().map(|(w, s)| w * s).sum::<f64>() / used().map(|(w, _)| w).sum::<f64>();
    Ok(Health {
        status: checks.iter().map(|c| c.status).max().unwrap_or(Status::Pass),
        score: if max_rhat < MAX_RHAT_AT_ALL { score } else { 0.0 },
        checks,
        rhat,
    })
}

fn rhat_by_parameter(analyzer: &Analyzer) -> Vec<(&'static str, f64)> {
    let model = analyzer.model;
    let highest = |name: &&'static str| {
        let sampled = model.range(name)?.filter(|i| model.is_sampled(*i));
        let rhat = sampled.map(|i| {
            let mut rest = &analyzer.draws[..];
            let chains = analyzer.chain_lengths.iter().map(|n| {
                let (chain, others) = rest.split_at(*n);
                rest = others;
                chain.iter().map(|d| d[i]).collect::<Vec<_>>()
            });
            potential_scale_reduction(&chains.collect::<Vec<_>>())
        });
        Some((*name, rhat.reduce(f64::max)?))
    };
    PARAMETERS.iter().filter_map(highest).collect()
}

/// R-hat as TensorFlow Probability defines it: a ratio of variances, not of deviations.
fn potential_scale_reduction(chains: &[Vec<f64>]) -> f64 {
    let (n_chains, n_draws) = (chains.len() as f64, chains[0].len() as f64);
    let means: Vec<f64> = chains.iter().map(|c| mean(c)).collect();
    let within = mean(&chains.iter().map(|c| variance(c)).collect::<Vec<_>>());
    let total = (n_draws - 1.0) / n_draws * within + variance(&means);
    (n_chains + 1.0) / n_chains * total / within - (n_draws - 1.0) / (n_chains * n_draws)
}

/// With `n - 1`.
fn variance(x: &[f64]) -> f64 {
    let mean = mean(x);
    x.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (x.len() as f64 - 1.0)
}

/// How often a simulated total outcome is further from the mean prediction than the actual one.
fn posterior_predictive_p_value(analyzer: &Analyzer) -> Result<f64> {
    let model = analyzer.model;
    let weights = analyzer.weights(&Scope::default())?;
    let squares: Vec<f64> = weights.chunks(model.n_times).map(|w| w.iter().map(|w| w * w).sum()).collect();
    let sigma = model.range("sigma").expect("a known parameter");
    let predictions = analyzer.per_draw(|i| {
        let sigma = &analyzer.draws[i][sigma.clone()];
        let variance = squares.iter().enumerate().map(|(g, s)| sigma[g % sigma.len()].powi(2) * s);
        (analyzer.own_outcome(i, &weights).iter().sum::<f64>(), variance.sum::<f64>().sqrt())
    });
    let actual: f64 = analyzer.actual_outcome(&weights).iter().sum();
    let center = predictions.iter().map(|p| p.0).sum::<f64>() / predictions.len() as f64;
    let distance = (actual - center).abs();
    let tails = predictions.iter().map(|(mean, sd)| {
        normal_cdf((center - distance - mean) / sd) + normal_cdf((mean - center - distance) / sd)
    });
    Ok(tails.sum::<f64>() / predictions.len() as f64)
}

/// Whether the mean or a quartile of the draws is significantly on one side of the prior's.
fn is_shifted(prior: crate::prior::Prior, draws: &[f64]) -> bool {
    let quartiles = [0.25, 0.5, 0.75];
    let expected = [Some(prior.mean()), prior.quantile(0.25), prior.quantile(0.5), prior.quantile(0.75)];
    let mut sorted = draws.to_vec();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    // Any seed will do, and a fixed one gives the same answer each time.
    let mut rng = StdRng::seed_from_u64(42);
    let (mut above, mut below) = ([0usize; 4], [0usize; 4]);
    let mut resampled = Vec::with_capacity(n);
    for _ in 0..N_BOOTSTRAPS {
        let mut counts = vec![0usize; n];
        (0..n).for_each(|_| counts[rng.random_range(0..n)] += 1);
        resampled.clear();
        for (x, count) in sorted.iter().zip(counts) {
            resampled.extend(std::iter::repeat_n(*x, count));
        }
        let [q1, q2, q3] = quartiles.map(|p| crate::analysis::quantile(&resampled, p));
        for (i, x) in [mean(&resampled), q1, q2, q3].into_iter().enumerate() {
            above[i] += usize::from(expected[i].is_some_and(|e| x > e));
            below[i] += usize::from(expected[i].is_some_and(|e| x < e));
        }
    }
    let rare = |count: usize| (count as f64) < SHIFT_SIGNIFICANCE * N_BOOTSTRAPS as f64;
    (0..4).any(|i| expected[i].is_some() && (rare(above[i]) || rare(below[i])))
}

/// Width of the narrowest interval that holds most of the draws, relative to the median.
fn relative_width(draws: &[f64]) -> f64 {
    let mut sorted = draws.to_vec();
    sorted.sort_by(f64::total_cmp);
    let steps = (HDI_PROBABILITY * sorted.len() as f64).floor() as usize;
    let width =
        sorted[steps..].iter().zip(&sorted).map(|(high, low)| high - low).fold(f64::INFINITY, f64::min);
    let median = crate::analysis::quantile(&sorted, 0.5).abs();
    if median == 0.0 { 0.0 } else { width / median }
}

/// Between a channel's impressions and any control, in any geo.
fn max_control_correlation(analyzer: &Analyzer, m: usize) -> f64 {
    let model = analyzer.model;
    let media = model.data.media().nth(m).expect("a channel of the model");
    let impressions: Vec<f64> = match media.frequency {
        Some(f) => media.units.iter().zip(f).map(|(x, f)| x * f).collect(),
        None => media.units.to_vec(),
    };
    let by_geo =
        |values: &[f64]| -> Vec<Vec<f64>> { values.chunks(model.n_times).map(<[f64]>::to_vec).collect() };
    let impressions: Vec<&[f64]> =
        impressions.chunks(model.n_media_times).map(|x| &x[model.n_media_times - model.n_times..]).collect();
    model
        .data
        .controls
        .iter()
        .flat_map(|c| by_geo(&c.values).into_iter().zip(&impressions))
        .map(|(control, media)| correlation(media, &control).abs())
        .fold(f64::NAN, f64::max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rhat_grows_when_chains_disagree() {
        let chain = |shift: f64| (0..100).map(|i| (i * 37 % 100) as f64 + shift).collect::<Vec<_>>();
        let same = potential_scale_reduction(&[chain(0.0), chain(0.0)]);
        assert!((same - 0.99).abs() < 0.01, "{same}");
        assert!(potential_scale_reduction(&[chain(0.0), chain(50.0)]) > 2.0);
    }

    #[test]
    fn a_shift_of_the_mean_is_found() {
        let prior = crate::prior::Prior::Normal { mean: 0.0, sd: 1.0 };
        let draws: Vec<f64> = (1..1000).map(|i| prior.quantile(i as f64 / 1000.0).unwrap()).collect();
        assert!(!is_shifted(prior, &draws));
        assert!(is_shifted(prior, &draws.iter().map(|x| x + 0.3).collect::<Vec<_>>()));
    }
}
