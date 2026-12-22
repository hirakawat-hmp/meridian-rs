//! What a fitted model says about each channel: incremental outcome, ROI, response
//! curves and the baseline. A mediator model turns this into a full-funnel analysis.

use std::collections::HashMap;
use std::ops::Range;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::data::{Media, mean};
use crate::model::Model;
use crate::plan::Plan;
use crate::sample::ChainDraws;
use crate::transform::{adstock, adstock_back, dot, hill};

/// Spend increase that marginal ROI is measured with.
pub(crate) const MARGINAL_INCREASE: f64 = 0.01;

/// What to measure. The default is revenue over all geos and dates.
#[derive(Debug, Clone)]
pub struct Scope {
    /// `None` is all geos.
    pub geos: Option<Vec<String>>,
    /// First and last date, inclusive. Media before `start` still counts through its lag.
    pub start: Option<String>,
    pub end: Option<String>,
    /// Measure the KPI rather than revenue. Implied if the revenue per KPI is unknown.
    pub use_kpi: bool,
    pub confidence_level: f64,
}

impl Default for Scope {
    fn default() -> Self {
        Scope { geos: None, start: None, end: None, use_kpi: false, confidence_level: 0.9 }
    }
}

/// How much of a paid channel's media to run. The default is as in the past.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scenario {
    /// Scales past spend and impressions, at the same cost and with the same spread over
    /// geos and dates.
    pub multiplier: f64,
    /// Impressions per person reached, everywhere the same. `None` is as in the past.
    pub frequency: Option<f64>,
}

impl Default for Scenario {
    fn default() -> Self {
        Scenario { multiplier: 1.0, frequency: None }
    }
}

/// Summary of a quantity over the draws.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Stat {
    pub mean: f64,
    pub median: f64,
    pub ci_low: f64,
    pub ci_high: f64,
}

impl Stat {
    fn new(mut draws: Vec<f64>, confidence_level: f64) -> Stat {
        let mean = mean(&draws);
        draws.sort_by(f64::total_cmp);
        Stat {
            mean,
            median: quantile(&draws, 0.5),
            ci_low: quantile(&draws, (1.0 - confidence_level) / 2.0),
            ci_high: quantile(&draws, (1.0 + confidence_level) / 2.0),
        }
    }
}

/// Interpolates between the elements of `sorted`.
pub(crate) fn quantile(sorted: &[f64], p: f64) -> f64 {
    let at = p * (sorted.len() - 1) as f64;
    let (low, high) = (sorted[at.floor() as usize], sorted[at.ceil() as usize]);
    low + (high - low) * at.fract()
}

#[derive(Debug, Clone, Serialize)]
pub struct PaidMetrics {
    pub channel: String,
    pub spend: f64,
    /// Share of all paid channels, in percent.
    pub pct_of_spend: f64,
    pub impressions: f64,
    /// Share of all paid channels, in percent.
    pub pct_of_impressions: f64,
    /// Spend per 1000 impressions.
    pub cpm: f64,
    pub incremental_outcome: Stat,
    /// Percentage of the expected outcome. NaN for a plan.
    pub pct_of_contribution: Stat,
    pub roi: Stat,
    /// Spend per incremental unit of KPI.
    pub cpik: Stat,
    /// `None` for the total, as are the next two: they depend on how the channels share.
    pub mroi: Option<Stat>,
    pub mcpik: Option<Stat>,
    /// Incremental outcome per impression.
    pub effectiveness: Option<Stat>,
}

/// Of an organic channel or a non-media treatment.
#[derive(Debug, Clone, Serialize)]
pub struct OrganicMetrics {
    pub channel: String,
    pub incremental_outcome: Stat,
    /// Percentage of the expected outcome.
    pub pct_of_contribution: Stat,
    /// Incremental outcome per unit of the media or treatment.
    pub effectiveness: Stat,
}

/// Expected outcome with all media at 0 and all non-media treatments at their baseline.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Baseline {
    pub outcome: Stat,
    /// Percentage of the expected outcome.
    pub pct_of_contribution: Stat,
    pub negative_probability: f64,
}

/// The outcome of all geos in scope on one date.
#[derive(Debug, Clone, Serialize)]
pub struct TimePoint {
    pub time: String,
    pub actual: f64,
    pub expected: Stat,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Accuracy {
    pub r_squared: f64,
    pub mape: f64,
    /// Weighted by the actual outcome.
    pub wmape: f64,
}

/// How close the mean expected outcome is to the actual one.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct PredictiveAccuracy {
    #[serde(flatten)]
    pub all: Fit,
    /// `None` for a model without a holdout.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub holdout: Option<HoldoutFit>,
}

/// NaN without any data in scope.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct HoldoutFit {
    /// On the data of the fit.
    pub train: Fit,
    /// On the data held out from it.
    pub test: Fit,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Fit {
    /// Over each geo and date.
    pub geo: Accuracy,
    /// Over the dates, for the total of the geos.
    pub national: Accuracy,
}

/// How the ROI of a channel depends on frequency, for the impressions of the past.
#[derive(Debug, Clone, Serialize)]
pub struct FrequencyCurve {
    pub channel: String,
    /// Frequency and ROI.
    pub points: Vec<(f64, Stat)>,
    /// The past average per person reached.
    pub current: f64,
    /// The frequency with the highest mean ROI.
    pub optimal: f64,
    pub at_optimal: PaidMetrics,
    /// Marginal ROI of a higher frequency at the same reach. The one in `at_optimal` is
    /// that of a higher reach.
    pub mroi_by_frequency: Stat,
}

#[derive(Debug, Clone, Serialize)]
pub struct ResponseCurve {
    pub channel: String,
    /// Spend and incremental outcome.
    pub points: Vec<(f64, Stat)>,
}

/// What each draw expects of each paid channel at several spends, so that any mix of spends
/// can be looked up at once.
#[derive(Debug, Clone)]
pub struct SpendGrid {
    pub channels: Vec<String>,
    /// Past spend by channel.
    pub spend: Vec<f64>,
    /// Ascending, and applied to the past spend.
    pub multipliers: Vec<f64>,
    /// `[draw][channel][multiplier]`
    outcomes: Vec<Vec<Vec<f64>>>,
    confidence_level: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SpendOutcome {
    pub channel: String,
    pub spend: f64,
    pub incremental_outcome: Stat,
    pub roi: Stat,
}

impl SpendGrid {
    /// All paid channels, then their total, with one multiplier per channel. Between the
    /// multipliers of the grid, outcomes are interpolated linearly.
    pub fn at(&self, multipliers: &[f64]) -> Result<Vec<SpendOutcome>> {
        let n = self.channels.len();
        let grid = &self.multipliers;
        let position = |x: &f64| {
            let k = grid.partition_point(|g| g < x);
            match grid.get(k)? {
                g if g == x => Some((k, k, 0.0)),
                g if k > 0 => Some((k - 1, k, (x - grid[k - 1]) / (g - grid[k - 1]))),
                _ => None,
            }
        };
        let at: Option<Vec<_>> = multipliers.iter().map(position).collect();
        let Some(at) = at.filter(|at| at.len() == n) else {
            let (low, high) = (grid.first(), grid.last());
            return Err(format!("expected {n} multipliers from {low:?} to {high:?}").into());
        };
        let draws: Vec<Vec<f64>> = self
            .outcomes
            .iter()
            .map(|o| o.iter().zip(&at).map(|(o, (a, b, t))| o[*a] + (o[*b] - o[*a]) * t).collect())
            .collect();
        let row = |channel: &str, range: Range<usize>| {
            let spend: f64 = range.clone().map(|m| self.spend[m] * multipliers[m]).sum();
            let total: Vec<f64> = draws.iter().map(|d| d[range.clone()].iter().sum()).collect();
            SpendOutcome {
                channel: channel.into(),
                spend,
                roi: Stat::new(total.iter().map(|o| o / spend).collect(), self.confidence_level),
                incremental_outcome: Stat::new(total, self.confidence_level),
            }
        };
        let mut rows: Vec<_> = self.channels.iter().enumerate().map(|(m, c)| row(c, m..m + 1)).collect();
        rows.push(row(ALL_CHANNELS, 0..n));
        Ok(rows)
    }
}

/// A channel's quantity split by path. Without mediators, all of it is remaining.
#[derive(Debug, Clone, Serialize)]
pub struct Decomposition {
    pub channel: String,
    /// Through the mediators.
    pub indirect: Stat,
    /// Estimated in the final-stage model itself.
    pub remaining: Stat,
    pub total: Stat,
}

/// From 1 to below `highest`, as in Meridian.
pub(crate) fn frequency_grid(highest: f64) -> Vec<f64> {
    let n_steps = ((highest - 1.0) / 0.1).ceil().max(1.0) as usize;
    (0..n_steps).map(|i| 1.0 + i as f64 * 0.1).collect()
}

/// Which effect the channels with changepoints have.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChangingEffect {
    /// That of the last changepoint on all dates, as if it will last.
    #[default]
    Latest,
    /// That of each date, as in the past.
    History,
    /// That of this date on all dates.
    On(String),
}

#[derive(Clone)]
pub struct Analyzer<'a> {
    /// The date whose effects apply to all dates. `None` is that of each date itself.
    effects_of: Option<usize>,
    pub(crate) model: &'a Model,
    pub(crate) chain_lengths: Vec<usize>,
    pub(crate) draws: Vec<&'a [f64]>,
    mediators: Vec<Mediator<'a>>,
}

#[derive(Clone)]
struct Mediator<'a> {
    /// Its position among the channels of the final-stage model.
    channel: usize,
    model: &'a Model,
    draws: Vec<&'a [f64]>,
    /// For each paid channel of the final-stage model, its position in this one.
    paid: Vec<Option<usize>>,
}

fn flatten(chains: &[ChainDraws]) -> (Vec<usize>, Vec<&[f64]>) {
    let draws = chains.iter().flat_map(|c| c.draws.iter().map(Vec::as_slice)).collect();
    (chains.iter().map(|c| c.draws.len()).collect(), draws)
}

impl<'a> Analyzer<'a> {
    pub fn new(model: &'a Model, chains: &'a [ChainDraws]) -> Result<Self> {
        let (chain_lengths, draws) = flatten(chains);
        if draws.is_empty() || draws.iter().any(|d| d.len() != model.n_params()) {
            return Err("the draws are empty or from another model".into());
        }
        Ok(Analyzer { effects_of: None, model, chain_lengths, draws, mediators: vec![] })
    }

    /// By default, the effect is [`ChangingEffect::History`].
    pub fn with_effect(mut self, effect: &ChangingEffect) -> Result<Self> {
        let times = &self.model.data.times;
        self.effects_of = match effect {
            ChangingEffect::Latest => Some(times.len() - 1),
            ChangingEffect::History => None,
            ChangingEffect::On(date) => {
                let time = times.iter().position(|t| t == date);
                Some(time.ok_or_else(|| format!("no KPI on `{date}`"))?)
            }
        };
        Ok(self)
    }

    /// The models of this one on the dates of a plan, for [`Self::with_models`].
    pub(crate) fn models_on(&self, plan: &Plan) -> Result<Vec<Model>> {
        if self.effects_of.is_none() && self.model.has_changepoints() {
            return Err(
                "a plan has no effect of the past on each date; use the latest or that of a date".into()
            );
        }
        std::iter::once(self.model)
            .chain(self.mediators.iter().map(|m| m.model))
            .map(|m| m.on(plan))
            .collect()
    }

    /// With the same draws, and with one model for this one and for each mediator.
    pub(crate) fn with_models<'b>(&self, models: &'b [Model]) -> Analyzer<'b>
    where
        'a: 'b,
    {
        let mut out: Analyzer<'b> = self.clone();
        out.model = &models[0];
        out.mediators.iter_mut().zip(&models[1..]).for_each(|(m, model)| m.model = model);
        out
    }

    pub fn paid_channels(&self) -> Vec<&'a str> {
        self.model.data.channels.iter().map(|c| c.name.as_str()).collect()
    }

    /// Adds the model of a brand-equity variable: its KPI is what this model has as the
    /// organic channel `name`. Effects of paid channels through it are then included.
    pub fn with_mediator(mut self, name: &str, model: &'a Model, chains: &'a [ChainDraws]) -> Result<Self> {
        let (data, stage_1) = (&self.model.data, &model.data);
        let channel = data
            .channel_names()
            .iter()
            .position(|n| *n == name)
            .filter(|c| *c >= data.channels.len())
            .ok_or_else(|| format!("the mediator `{name}` must be an organic channel of the final model"))?;
        if self.model.frequency(channel).is_some() {
            return Err(format!("the mediator `{name}` cannot have a frequency").into());
        }
        if self.model.saturates(channel) {
            return Err(format!("the mediator `{name}` must be in `unsaturated_channels`").into());
        }
        if self.model.has_changepoints() || model.has_changepoints() {
            return Err("full-funnel models cannot have changepoints".into());
        }
        if self.mediators.iter().any(|m| m.channel == channel) {
            return Err(format!("the mediator `{name}` has two models").into());
        }
        if data.geos != stage_1.geos || data.times != stage_1.times {
            return Err(format!("the model of `{name}` has other geos or dates").into());
        }
        let position = |name: &str| stage_1.channels.iter().position(|c| c.name == name);
        let paid: Vec<_> = data.channels.iter().map(|c| position(&c.name)).collect();
        if paid.iter().flatten().count() < stage_1.channels.len() {
            return Err(format!("the model of `{name}` has a paid channel the final model lacks").into());
        }
        let (lengths, draws) = flatten(chains);
        if lengths != self.chain_lengths || draws.iter().any(|d| d.len() != model.n_params()) {
            return Err(format!("the draws of `{name}` differ in number or are from another model").into());
        }
        self.mediators.push(Mediator { channel, model, draws, paid });
        Ok(self)
    }

    /// All paid channels, then their total. Shares of the outcome
    /// are of what is expected with the media of the past.
    pub fn paid_metrics(&self, scope: &Scope, scenarios: &[Scenario]) -> Result<Vec<PaidMetrics>> {
        let data = &self.model.data;
        let n = data.channels.len();
        if scenarios.len() != n || scenarios.iter().any(|s| !s.multiplier.is_finite() || s.multiplier < 0.0) {
            return Err(format!("expected {n} multipliers of at least 0").into());
        }
        for (m, frequency) in scenarios.iter().enumerate().filter_map(|(m, s)| Some((m, s.frequency?))) {
            if self.model.frequency(m).is_none() || !frequency.is_finite() || frequency <= 0.0 {
                let name = &data.channels[m].name;
                return Err(format!("`{name}` cannot run at a frequency of {frequency}").into());
            }
        }
        let selected = self.selected(scope)?;
        let mut spend = self.spend(&selected);
        let mut impressions = self.impressions(&selected);
        for (m, scenario) in scenarios.iter().enumerate() {
            spend[m] *= scenario.multiplier;
            impressions[m] *= scenario.multiplier;
        }
        impressions.truncate(n);
        // Unknown on the dates of a plan.
        let expected =
            if self.model.fitted.is_some() { f64::NAN } else { self.mean_expected_outcome(scope)? };

        // [draw][channel], each the total and marginal outcome.
        let outcomes = |scope: &Scope| -> Result<Vec<Vec<(f64, f64)>>> {
            let weights = self.weights(scope)?;
            Ok(self.per_draw(|i| {
                let one = |(paths, s): (Paths, &Scenario)| {
                    let outcome = paths.outcome(*s);
                    let more = Scenario { multiplier: s.multiplier * (1.0 + MARGINAL_INCREASE), ..*s };
                    (outcome, paths.outcome(more) - outcome)
                };
                self.paid_paths(i, &weights).into_iter().zip(scenarios).map(one).collect()
            }))
        };
        let outcome = outcomes(scope)?;
        let kpi = outcomes(&Scope { use_kpi: true, ..scope.clone() })?;
        let stat = |f: &dyn Fn(usize) -> f64| {
            Stat::new((0..self.draws.len()).map(f).collect(), scope.confidence_level)
        };
        let (all_spend, all_impressions): (f64, f64) = (spend.iter().sum(), impressions.iter().sum());
        let row = |channel: &str, range: Range<usize>| {
            let total = |outcome: &[Vec<(f64, f64)>], i: usize| -> f64 {
                outcome[i][range.clone()].iter().map(|o| o.0).sum()
            };
            let one = (range.len() == 1 && channel != ALL_CHANNELS).then_some(range.start);
            let spend: f64 = spend[range.clone()].iter().sum();
            let impressions: f64 = impressions[range.clone()].iter().sum();
            let extra = spend * MARGINAL_INCREASE;
            PaidMetrics {
                channel: channel.into(),
                spend,
                pct_of_spend: spend / all_spend * 100.0,
                impressions,
                pct_of_impressions: impressions / all_impressions * 100.0,
                cpm: spend / impressions * 1000.0,
                incremental_outcome: stat(&|i| total(&outcome, i)),
                pct_of_contribution: stat(&|i| total(&outcome, i) / expected * 100.0),
                roi: stat(&|i| total(&outcome, i) / spend),
                cpik: stat(&|i| spend / total(&kpi, i)),
                mroi: one.map(|m| stat(&|i| outcome[i][m].1 / extra)),
                mcpik: one.map(|m| stat(&|i| extra / kpi[i][m].1)),
                effectiveness: one.map(|_| stat(&|i| total(&outcome, i) / impressions)),
            }
        };
        let mut rows: Vec<_> =
            data.channels.iter().enumerate().map(|(m, c)| row(&c.name, m..m + 1)).collect();
        rows.push(row(ALL_CHANNELS, 0..n));
        Ok(rows)
    }

    /// The effect of each organic channel in the final-stage model.
    pub fn organic_metrics(&self, scope: &Scope) -> Result<Vec<OrganicMetrics>> {
        let n_paid = self.model.data.channels.len();
        let impressions = self.impressions(&self.selected(scope)?);
        let names = self.model.data.organic_media.iter().map(|c| c.name.as_str());
        let organic = names.zip(impressions[n_paid..].iter().copied()).collect();
        self.unpaid_metrics(scope, organic, |i, theta, weights| {
            path(self.model, theta, n_paid + i, weights, None).outcome(Scenario::default())
        })
    }

    /// What each non-media treatment adds over its baseline. Negative if it lowers the outcome.
    pub fn treatment_metrics(&self, scope: &Scope) -> Result<Vec<OrganicMetrics>> {
        let selected = self.selected(scope)?;
        let total = |x: &[f64]| x.iter().zip(&selected).filter(|(_, s)| **s).map(|(x, _)| x).sum();
        let all = self.model.data.non_media_treatments.iter();
        let treatments = all.map(|t| (t.name.as_str(), total(&t.values))).collect();
        self.unpaid_metrics(scope, treatments, |n, theta, weights| {
            self.model.treatment_outcome(n, theta, weights)
        })
    }

    /// `of` has the name and total units of each. `outcome` takes its position, a draw and the
    /// outcome per unit of the scaled KPI.
    fn unpaid_metrics(
        &self,
        scope: &Scope,
        of: Vec<(&str, f64)>,
        outcome: impl Fn(usize, &[f64], &[f64]) -> f64 + Sync,
    ) -> Result<Vec<OrganicMetrics>> {
        let weights = self.weights(scope)?;
        let expected = self.mean_expected_outcome(scope)?;
        let rows = of.into_iter().enumerate().map(|(i, (name, units))| {
            let draws = self.per_draw(|draw| outcome(i, self.draws[draw], &weights));
            let stat =
                |divisor: f64| Stat::new(draws.iter().map(|d| d / divisor).collect(), scope.confidence_level);
            OrganicMetrics {
                channel: name.into(),
                incremental_outcome: stat(1.0),
                pct_of_contribution: stat(expected / 100.0),
                effectiveness: stat(units),
            }
        });
        Ok(rows.collect())
    }

    pub fn baseline(&self, scope: &Scope) -> Result<Baseline> {
        let weights = self.weights(scope)?;
        let draws = self.per_draw(|i| self.expected_outcome(i, &weights, false));
        let expected = self.mean_expected_outcome(scope)?;
        let negative = draws.iter().filter(|d| **d < 0.0).count();
        Ok(Baseline {
            negative_probability: negative as f64 / draws.len() as f64,
            pct_of_contribution: Stat::new(
                draws.iter().map(|d| d / expected * 100.0).collect(),
                scope.confidence_level,
            ),
            outcome: Stat::new(draws, scope.confidence_level),
        })
    }

    /// The fit of the model. A mediator counts as observed.
    pub fn time_series(&self, scope: &Scope) -> Result<Vec<TimePoint>> {
        let (weights, selected) = (self.weights(scope)?, self.selected(scope)?);
        let expected = self.per_draw(|i| self.by_time(&self.own_outcome(i, &weights)));
        let actual = self.by_time(&self.actual_outcome(&weights));
        let in_scope = |t: &usize| selected.iter().skip(*t).step_by(self.model.n_times).any(|s| *s);
        let point = |t: usize| TimePoint {
            time: self.model.data.times[t].clone(),
            actual: actual[t],
            expected: Stat::new(expected.iter().map(|e| e[t]).collect(), scope.confidence_level),
        };
        Ok((0..self.model.n_times).filter(in_scope).map(point).collect())
    }

    /// A mediator counts as observed.
    pub fn predictive_accuracy(&self, scope: &Scope) -> Result<PredictiveAccuracy> {
        let (weights, selected) = (self.weights(scope)?, self.selected(scope)?);
        let n_draws = self.draws.len() as f64;
        let expected = parallel(self.draws.len(), |range| {
            let mut sum = vec![0.0; weights.len()];
            for i in range {
                sum.iter_mut().zip(self.own_outcome(i, &weights)).for_each(|(s, y)| *s += y / n_draws);
            }
            sum
        });
        let expected: Vec<f64> = (0..weights.len()).map(|i| expected.iter().map(|e| e[i]).sum()).collect();
        let actual = self.actual_outcome(&weights);
        let accuracy = |actual: &[f64], expected: &[f64], used: &dyn Fn(usize) -> bool| {
            let pairs: Vec<_> =
                (0..actual.len()).filter(|i| used(*i)).map(|i| (actual[i], expected[i])).collect();
            let average = |f: &dyn Fn(f64, f64) -> f64| {
                pairs.iter().map(|(a, e)| f(*a, *e)).sum::<f64>() / pairs.len() as f64
            };
            let mean = average(&|a, _| a);
            Accuracy {
                r_squared: 1.0 - average(&|a, e| (a - e).powi(2)) / average(&|a, _| (a - mean).powi(2)),
                mape: average(&|a, e| ((a - e) / a).abs()),
                wmape: average(&|a, e| (a - e).abs()) / mean,
            }
        };
        let n_times = self.model.n_times;
        let fit = |used: &dyn Fn(usize) -> bool| {
            let used: Vec<bool> = selected.iter().enumerate().map(|(i, s)| *s && used(i)).collect();
            let only = |x: &[f64]| -> Vec<f64> {
                x.iter().zip(&used).map(|(x, used)| if *used { *x } else { 0.0 }).collect()
            };
            let (actual, expected) = (only(&actual), only(&expected));
            Fit {
                geo: accuracy(&actual, &expected, &|i| used[i]),
                national: accuracy(&self.by_time(&actual), &self.by_time(&expected), &|t| {
                    used.iter().skip(t).step_by(n_times).any(|s| *s)
                }),
            }
        };
        let holdout = self.model.held_out.as_ref();
        Ok(PredictiveAccuracy {
            all: fit(&|_| true),
            holdout: holdout.map(|h| HoldoutFit { train: fit(&|i| !h[i]), test: fit(&|i| h[i]) }),
        })
    }

    /// Incremental outcome when a channel's historical spend is multiplied by each of
    /// `multipliers`, with its media spread over geos and dates as before.
    pub fn response_curves(&self, scope: &Scope, multipliers: &[f64]) -> Result<Vec<ResponseCurve>> {
        let grid = self.spend_grid(scope, multipliers)?;
        let curve = |(m, spend): (usize, &f64)| ResponseCurve {
            channel: grid.channels[m].clone(),
            points: multipliers
                .iter()
                .enumerate()
                .map(|(k, multiplier)| {
                    let draws = grid.outcomes.iter().map(|o| o[m][k]).collect();
                    (spend * multiplier, Stat::new(draws, scope.confidence_level))
                })
                .collect(),
        };
        Ok(grid.spend.iter().enumerate().map(curve).collect())
    }

    /// `multipliers` must ascend for `SpendGrid::at`.
    pub fn spend_grid(&self, scope: &Scope, multipliers: &[f64]) -> Result<SpendGrid> {
        let weights = self.weights(scope)?;
        let outcomes = self.per_draw(|i| {
            let curve = |p: &Paths| {
                multipliers
                    .iter()
                    .map(|m| p.outcome(Scenario { multiplier: *m, frequency: None }))
                    .collect::<Vec<_>>()
            };
            self.paid_paths(i, &weights).iter().map(curve).collect::<Vec<_>>()
        });
        Ok(SpendGrid {
            channels: self.paid_channels().into_iter().map(String::from).collect(),
            spend: self.spend(&self.selected(scope)?),
            multipliers: multipliers.to_vec(),
            outcomes,
            confidence_level: scope.confidence_level,
        })
    }

    /// The best frequency of each paid channel that has one and runs in the scope, out of `grid`.
    /// By default the grid goes from 1 to the highest frequency in the data in steps of 0.1.
    pub fn frequency_curves(&self, scope: &Scope, grid: Option<&[f64]>) -> Result<Vec<FrequencyCurve>> {
        let weights = self.weights(scope)?;
        let selected = self.selected(scope)?;
        let spend = self.spend(&selected);
        // Of the past, even for a plan.
        let model = self.model.fitted.as_deref().unwrap_or(self.model);
        let with_frequency = (0..spend.len()).filter_map(|m| Some((m, model.frequency(m)?)));
        let highest = with_frequency.clone().flat_map(|(_, f)| f).fold(0.0, |a: f64, f| a.max(*f));
        let grid = match grid {
            Some(grid) => grid.to_vec(),
            None => frequency_grid(highest),
        };
        if grid.is_empty() || grid.iter().any(|f| !f.is_finite() || *f <= 0.0) {
            return Err("frequencies must be greater than 0".into());
        }
        // Reach and impressions on the dates in scope.
        let delivered = |m: usize| {
            let c = &self.model.data.channels[m];
            let earlier = self.model.n_media_times - self.model.n_times;
            let (mut reach, mut impressions) = (0.0, 0.0);
            for (i, _) in selected.iter().enumerate().filter(|(_, s)| **s) {
                let i = i + (i / self.model.n_times + 1) * earlier;
                reach += c.media[i];
                impressions += c.media[i] * c.frequency.as_ref().map_or(1.0, |f| f[i]);
            }
            (reach, impressions)
        };
        let runs = |m: &usize| spend[*m] > 0.0 && delivered(*m).1 > 0.0;
        let channels: Vec<usize> = with_frequency.map(|(m, _)| m).filter(runs).collect();
        if channels.is_empty() {
            return Ok(vec![]);
        }
        // [draw], each the paths of `channels` alone. Those of all channels fill gigabytes.
        let paths = self.per_draw(|i| {
            let all = self.paid_paths(i, &weights).into_iter().enumerate();
            all.filter(|(m, _)| channels.contains(m)).collect::<HashMap<_, _>>()
        });
        let roi = |m: usize, scenario: Scenario, less: Scenario, spend: f64| {
            let draw = |p: &HashMap<usize, Paths>| (p[&m].outcome(scenario) - p[&m].outcome(less)) / spend;
            Stat::new(paths.iter().map(draw).collect(), scope.confidence_level)
        };
        let nothing = Scenario { multiplier: 0.0, frequency: None };
        let at = |frequency: f64| Scenario { multiplier: 1.0, frequency: Some(frequency) };
        let mut scenarios = vec![Scenario::default(); spend.len()];
        let mut curves = vec![];
        for &m in &channels {
            let points: Vec<_> = grid.iter().map(|&f| (f, roi(m, at(f), nothing, spend[m]))).collect();
            let best = points.iter().copied().reduce(|a, b| if b.1.mean > a.1.mean { b } else { a });
            let (optimal, _) = best.ok_or("the grid is empty")?;
            scenarios[m] = at(optimal);
            curves.push((m, points, optimal));
        }
        let metrics = self.paid_metrics(scope, &scenarios)?;
        let curve = |(m, points, optimal): (usize, Vec<(f64, Stat)>, f64)| {
            // The same reach at a higher frequency has more impressions.
            let more = Scenario {
                multiplier: 1.0 + MARGINAL_INCREASE,
                frequency: Some(optimal * (1.0 + MARGINAL_INCREASE)),
            };
            let (reach, impressions) = delivered(m);
            FrequencyCurve {
                channel: self.model.data.channels[m].name.clone(),
                points,
                current: impressions / reach,
                optimal,
                at_optimal: metrics[m].clone(),
                mroi_by_frequency: roi(m, more, at(optimal), spend[m] * MARGINAL_INCREASE),
            }
        };
        Ok(curves.into_iter().map(curve).collect())
    }

    /// ROI of each paid channel, split into its effect through the mediators and the rest.
    pub fn roi_decomposition(&self, scope: &Scope) -> Result<Vec<Decomposition>> {
        let weights = self.weights(scope)?;
        let spend = self.spend(&self.selected(scope)?);
        let effects = self.per_draw(|i| {
            let split = |p: &Paths| {
                (p.indirect_outcome(Scenario::default()), p.remaining.outcome(Scenario::default()))
            };
            self.paid_paths(i, &weights).iter().map(split).collect::<Vec<_>>()
        });
        let rows = self.model.data.channels.iter().zip(spend).enumerate().map(|(m, (c, spend))| {
            let split = effects.iter().map(|e| (e[m].0 / spend, e[m].1 / spend));
            decomposition(&c.name, split, scope.confidence_level)
        });
        Ok(rows.collect())
    }

    /// How the KPI effect of a small amount of media at one time spreads over the following
    /// periods, as shares of its total. `[paid channel][lag]`
    pub fn adstock_decay(&self, confidence_level: f64) -> Vec<Vec<Decomposition>> {
        const PULSE: f64 = 0.01;
        let model = self.model;
        let mediator_lag = self.mediators.iter().map(|m| m.model.max_lag).max().unwrap_or(0);
        let n_lags = (model.max_lag + mediator_lag + 1).min(model.n_times);
        let pulse = |model: &Model, m: usize| -> Vec<f64> {
            let first = model.n_media_times - model.n_times;
            let mut out = vec![0.0; model.media[m].len()];
            let geos = out.chunks_mut(model.n_media_times).zip(model.media[m].chunks(model.n_media_times));
            geos.for_each(|(out, media)| out[first] = PULSE * mean(media));
            out
        };
        // The scaled KPI of a model, `[geo][time]`.
        let effect = |model: &Model, theta: &[f64], m: usize| -> Vec<f64> {
            // One effect on all dates, so that the shares are those of the adstock.
            let beta = model.coefficients(m, &model.channel_forward(m, theta).beta, Some(model.n_times - 1));
            // Reach varies, at the average frequency.
            let frequency = model.frequency(m).map(|f| {
                let geos = f.chunks(model.n_media_times);
                geos.flat_map(|f| vec![mean(f); f.len()]).collect::<Vec<_>>()
            });
            let out = model.transform(m, theta, &pulse(model, m), frequency.as_deref()).output;
            out.iter().zip(beta).map(|(x, beta)| x * beta).collect()
        };
        let by_lag = |kpi: &[f64]| -> Vec<f64> {
            let geos = || kpi.chunks(model.n_times).zip(&model.data.population);
            (0..n_lags).map(|t| geos().map(|(x, population)| x[t] * population).sum()).collect()
        };
        let rows = model.data.channels.iter().enumerate().map(|(m, c)| {
            // [draw][lag], each the indirect and remaining share.
            let shares = self.per_draw(|i| {
                let remaining = by_lag(&effect(model, self.draws[i], m));
                let mut indirect = vec![0.0; n_lags];
                for mediator in &self.mediators {
                    let Some(stage_1_m) = mediator.paid[m] else { continue };
                    let kpi = effect(mediator.model, mediator.draws[i], stage_1_m);
                    let (weights, coefficients) = self.mediator_effect(mediator, i);
                    let mut out = vec![0.0; kpi.len()];
                    let geos = kpi.chunks(model.n_times).zip(out.chunks_mut(model.n_times));
                    for ((kpi, out), coefficient) in geos.zip(coefficients) {
                        adstock(kpi, &weights, out);
                        out.iter_mut().for_each(|o| *o *= coefficient);
                    }
                    indirect.iter_mut().zip(by_lag(&out)).for_each(|(a, b)| *a += b);
                }
                let total: f64 = indirect.iter().chain(&remaining).sum();
                let share = |(a, b): (f64, f64)| (a / total, b / total);
                indirect.into_iter().zip(remaining).map(share).collect::<Vec<_>>()
            });
            (0..n_lags)
                .map(|t| decomposition(&c.name, shares.iter().map(|s| s[t]), confidence_level))
                .collect()
        });
        rows.collect()
    }

    /// The highest slope of the saturation curves of a paid channel, over the draws.
    pub(crate) fn highest_slope(&self, m: usize) -> f64 {
        let slope = |model: &Model, theta: &[f64], m: usize| model.hill_parameters(m, theta).map(|(_, s)| s);
        let own = self.draws.iter().filter_map(|theta| slope(self.model, theta, m));
        let indirect = self.mediators.iter().filter_map(|x| Some((x, x.paid[m]?)));
        let indirect = indirect.flat_map(|(x, m)| x.draws.iter().filter_map(move |t| slope(x.model, t, m)));
        own.chain(indirect).fold(1.0, f64::max)
    }

    /// Mean incremental outcome of each paid channel in each of its `scenarios`.
    pub(crate) fn mean_outcomes(&self, scope: &Scope, scenarios: &[Vec<Scenario>]) -> Result<Vec<Vec<f64>>> {
        let weights = self.weights(scope)?;
        let zero = || scenarios.iter().map(|s| vec![0.0; s.len()]).collect::<Vec<_>>();
        let add = |sum: &mut [Vec<f64>], more: &[Vec<f64>], scale: f64| {
            for (sum, more) in sum.iter_mut().flatten().zip(more.iter().flatten()) {
                *sum += more * scale;
            }
        };
        let sums = parallel(self.draws.len(), |range| {
            let mut sum = zero();
            for i in range {
                for ((sum, paths), scenarios) in
                    sum.iter_mut().zip(self.paid_paths(i, &weights)).zip(scenarios)
                {
                    sum.iter_mut().zip(scenarios).for_each(|(sum, s)| *sum += paths.outcome(*s));
                }
            }
            sum
        });
        let mut out = zero();
        sums.iter().for_each(|sum| add(&mut out, sum, 1.0 / self.draws.len() as f64));
        Ok(out)
    }

    /// Whether each `[geo][time]` is in scope.
    pub(crate) fn selected(&self, scope: &Scope) -> Result<Vec<bool>> {
        if !(scope.confidence_level > 0.0 && scope.confidence_level < 1.0) {
            return Err("the confidence level must be between 0 and 1".into());
        }
        let data = &self.model.data;
        if let Some(name) = scope.geos.iter().flatten().find(|g| !data.geos.contains(g)) {
            return Err(format!("no geo named `{name}`").into());
        }
        if let Some(date) = [&scope.start, &scope.end].into_iter().flatten().find(|d| !data.times.contains(d))
        {
            return Err(format!("no KPI on `{date}`").into());
        }
        let in_time = |t: &String| {
            scope.start.as_ref().is_none_or(|s| t >= s) && scope.end.as_ref().is_none_or(|e| t <= e)
        };
        let selected: Vec<bool> = data
            .geos
            .iter()
            .flat_map(|g| {
                let in_geo = scope.geos.as_ref().is_none_or(|geos| geos.contains(g));
                data.times.iter().map(move |t| in_geo && in_time(t))
            })
            .collect();
        if selected.contains(&true) { Ok(selected) } else { Err("no geo or date is selected".into()) }
    }

    /// Spend of each paid channel.
    pub(crate) fn spend(&self, selected: &[bool]) -> Vec<f64> {
        let total = |spend: &[f64]| spend.iter().zip(selected).filter(|(_, s)| **s).map(|(x, _)| x).sum();
        self.model.data.channels.iter().map(|c| total(&c.spend)).collect()
    }

    /// Media units of each channel.
    fn impressions(&self, selected: &[bool]) -> Vec<f64> {
        let model = self.model;
        let first = model.n_media_times - model.n_times;
        let total = |media: Media| -> f64 {
            let at = |(i, _): (usize, _)| {
                let i = i / model.n_times * model.n_media_times + first + i % model.n_times;
                media.units[i] * media.frequency.map_or(1.0, |f| f[i])
            };
            selected.iter().enumerate().filter(|(_, s)| **s).map(at).sum()
        };
        model.data.media().map(total).collect()
    }

    /// Outcome in scope per unit of the scaled KPI, `[geo][time]`.
    pub(crate) fn weights(&self, scope: &Scope) -> Result<Vec<f64>> {
        let (model, data) = (self.model, &self.model.data);
        let revenue = data.revenue_per_kpi.as_ref().filter(|_| !scope.use_kpi);
        let weight = |(i, selected): (usize, bool)| {
            let value = revenue.map_or(1.0, |r| r[i]) * data.population[i / model.n_times] * model.kpi_sd;
            if selected { value } else { 0.0 }
        };
        Ok(self.selected(scope)?.into_iter().enumerate().map(weight).collect())
    }

    pub(crate) fn per_draw<T: Send>(&self, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
        parallel(self.draws.len(), |range| range.map(&f).collect::<Vec<_>>()).into_iter().flatten().collect()
    }

    fn paid_paths(&self, draw: usize, weights: &[f64]) -> Vec<Paths> {
        let mediated: Vec<_> =
            self.mediators.iter().map(|m| (m, self.mediator_weights(m, draw, weights))).collect();
        let paths = |m: usize| {
            let indirect = mediated.iter().filter_map(|(mediator, weights)| {
                Some(path(mediator.model, mediator.draws[draw], mediator.paid[m]?, weights, None))
            });
            Paths {
                remaining: path(self.model, self.draws[draw], m, weights, self.effects_of),
                indirect: indirect.collect(),
            }
        };
        (0..self.model.data.channels.len()).map(paths).collect()
    }

    /// Adstock weights of the mediator, and its effect on this model's scaled KPI per unit
    /// of the scaled KPI of its own model, by geo.
    fn mediator_effect(&self, mediator: &Mediator, draw: usize) -> (Vec<f64>, Vec<f64>) {
        let (model, stage_1, m) = (self.model, mediator.model, mediator.channel);
        // Only dates with a KPI have a modeled mediator, so its adstock starts there.
        let (weights, _) = model.decay_weights(m, self.draws[draw], model.n_times);
        let beta = model.channel_forward(m, self.draws[draw]).beta;
        let populations = stage_1.data.population.iter().zip(&model.data.population);
        let coefficients = beta
            .iter()
            .zip(populations)
            .map(|(beta, (p1, p2))| beta * stage_1.kpi_sd * p1 / (p2 * model.media_scale[m]))
            .collect();
        (weights, coefficients)
    }

    /// Turns weights of this model's scaled KPI into those of the mediator's.
    fn mediator_weights(&self, mediator: &Mediator, draw: usize, weights: &[f64]) -> Vec<f64> {
        let n_times = self.model.n_times;
        let (decay, coefficients) = self.mediator_effect(mediator, draw);
        let scaled: Vec<f64> =
            weights.iter().enumerate().map(|(i, w)| w * coefficients[i / n_times]).collect();
        pull_through_adstock(&scaled, n_times, n_times, &decay)
    }

    /// Expected outcome of a draw, given the observed media and treatments or the baseline.
    fn expected_outcome(&self, draw: usize, weights: &[f64], with_media: bool) -> f64 {
        let is_mediator = |m: usize| self.mediators.iter().any(|x| x.channel == m);
        let own =
            expected_outcome(self.model, self.draws[draw], weights, !with_media, self.effects_of, |m| {
                with_media && !is_mediator(m)
            });
        // The mediator is what its own model expects. As in Meridian, organic media there
        // stays as observed. So do treatments.
        let through = self.mediators.iter().map(|x| {
            let weights = self.mediator_weights(x, draw, weights);
            let n_paid = x.model.data.channels.len();
            expected_outcome(x.model, x.draws[draw], &weights, false, None, |m| with_media || m >= n_paid)
        });
        own + through.sum::<f64>()
    }

    /// Expected outcome of this model alone, `[geo][time]`.
    pub(crate) fn own_outcome(&self, draw: usize, weights: &[f64]) -> Vec<f64> {
        let (model, theta) = (self.model, self.draws[draw]);
        let mut y = model.expected_without_media(theta, false);
        for m in 0..model.media.len() {
            let c = model.channel_forward(m, theta);
            let beta = model.coefficients(m, &c.beta, self.effects_of);
            for ((y, x), beta) in y.iter_mut().zip(&c.transformed.output).zip(beta) {
                *y += beta * x;
            }
        }
        let center = model.kpi_mean / model.kpi_sd;
        y.iter().zip(weights).map(|(y, w)| w * (y + center)).collect()
    }

    /// `[geo][time]`
    pub(crate) fn actual_outcome(&self, weights: &[f64]) -> Vec<f64> {
        let (data, model) = (&self.model.data, self.model);
        let per_kpi = |i: usize| weights[i] / (data.population[i / model.n_times] * model.kpi_sd);
        data.kpi.iter().enumerate().map(|(i, kpi)| kpi * per_kpi(i)).collect()
    }

    /// Sums `[geo][time]` over the geos.
    fn by_time(&self, values: &[f64]) -> Vec<f64> {
        let mut out = vec![0.0; self.model.n_times];
        for geo in values.chunks(self.model.n_times) {
            out.iter_mut().zip(geo).for_each(|(o, x)| *o += x);
        }
        out
    }

    fn mean_expected_outcome(&self, scope: &Scope) -> Result<f64> {
        let weights = self.weights(scope)?;
        Ok(mean(&self.per_draw(|i| self.expected_outcome(i, &weights, true))))
    }
}

pub const ALL_CHANNELS: &str = "All Paid Channels";

fn decomposition(
    channel: &str,
    draws: impl Iterator<Item = (f64, f64)> + Clone,
    confidence_level: f64,
) -> Decomposition {
    Decomposition {
        channel: channel.into(),
        indirect: Stat::new(draws.clone().map(|d| d.0).collect(), confidence_level),
        remaining: Stat::new(draws.clone().map(|d| d.1).collect(), confidence_level),
        total: Stat::new(draws.map(|d| d.0 + d.1).collect(), confidence_level),
    }
}

/// Runs `f` on consecutive parts of `0..n`, one thread each.
fn parallel<T: Send>(n: usize, f: impl Fn(Range<usize>) -> T + Sync) -> Vec<T> {
    let n_threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(n);
    let part = |i: usize| i * n / n_threads..(i + 1) * n / n_threads;
    let (f, part) = (&f, &part);
    std::thread::scope(|scope| {
        let threads: Vec<_> = (0..n_threads).map(|i| scope.spawn(move || f(part(i)))).collect();
        threads.into_iter().map(|t| t.join().expect("an analysis thread panicked")).collect()
    })
}

fn expected_outcome(
    model: &Model,
    theta: &[f64],
    weights: &[f64],
    at_baseline: bool,
    effects_of: Option<usize>,
    includes: impl Fn(usize) -> bool,
) -> f64 {
    let center = model.kpi_mean / model.kpi_sd;
    let fixed: f64 = model
        .expected_without_media(theta, at_baseline)
        .iter()
        .zip(weights)
        .map(|(y, w)| w * (y + center))
        .sum();
    let channels = (0..model.media.len()).filter(|m| includes(*m));
    let outcome = |m| path(model, theta, m, weights, effects_of).outcome(Scenario::default());
    fixed + channels.map(outcome).sum::<f64>()
}

/// Weights of the input of an adstock, given those of its output.
fn pull_through_adstock(weights: &[f64], n_times: usize, n_media_times: usize, decay: &[f64]) -> Vec<f64> {
    let mut out = vec![0.0; weights.len() / n_times * n_media_times];
    let (no_media, mut unused) = (vec![0.0; n_media_times], vec![0.0; decay.len()]);
    for (out, weights) in out.chunks_mut(n_media_times).zip(weights.chunks(n_times)) {
        adstock_back(&no_media, decay, weights, &mut unused, Some(out));
    }
    out
}

/// A channel's effect in one draw. Paths through mediators are functions of its media too,
/// because a mediator's own effect is linear.
struct Paths {
    remaining: Path,
    indirect: Vec<Path>,
}

impl Paths {
    fn indirect_outcome(&self, scenario: Scenario) -> f64 {
        self.indirect.iter().map(|p| p.outcome(scenario)).sum()
    }

    fn outcome(&self, scenario: Scenario) -> f64 {
        self.remaining.outcome(scenario) + self.indirect_outcome(scenario)
    }
}

/// Outcome as a function of a multiplier `k` of the media:
/// `sum(w * k^s * x / (k^s * x + ec))`, or `k * sum(w * x)` if linear.
enum Path {
    Linear(f64),
    /// Linear in reach. Impressions at another frequency reach `impressions / frequency`.
    Frequency {
        past: f64,
        per_saturation: f64,
        hill: Option<(f64, f64)>,
    },
    Saturating {
        x: Vec<f64>,
        w: Vec<f64>,
        ec: f64,
        slope: f64,
    },
}

/// `effects_of` is as in [`Analyzer`].
fn path(model: &Model, theta: &[f64], m: usize, weights: &[f64], effects_of: Option<usize>) -> Path {
    let pass = model.channel_forward(m, theta);
    let beta = model.coefficients(m, &pass.beta, effects_of);
    let w: Vec<f64> = weights.iter().zip(beta).map(|(w, beta)| w * beta).collect();
    // The input of the last step that is not linear, and its weights.
    let (x, w) = if model.hill_first(m) {
        let (decay, _) = model.decay_weights(m, theta, model.n_media_times);
        (&model.media[m], pull_through_adstock(&w, model.n_times, model.n_media_times, &decay))
    } else {
        (&pass.transformed.intermediate, w)
    };
    if let Some(frequency) = model.frequency(m) {
        let impressions: Vec<f64> = x.iter().zip(frequency).map(|(reach, f)| reach * f).collect();
        return Path::Frequency {
            past: dot(&pass.transformed.intermediate, &w),
            per_saturation: dot(&impressions, &w),
            hill: model.hill_parameters(m, theta),
        };
    }
    match model.hill_parameters(m, theta) {
        None => Path::Linear(dot(x, &w)),
        Some((ec, slope)) => {
            let power = |x: f64| if slope == 1.0 { x } else { x.powf(slope) };
            let used = x.iter().zip(w).filter(|(x, w)| **x != 0.0 && *w != 0.0);
            let (x, w) = used.map(|(x, w)| (power(*x), w)).unzip();
            Path::Saturating { x, w, ec: power(ec), slope }
        }
    }
}

impl Path {
    fn outcome(&self, Scenario { multiplier, frequency }: Scenario) -> f64 {
        const LANES: usize = 8;
        if multiplier == 0.0 {
            return 0.0;
        }
        match self {
            Path::Linear(total) => multiplier * total,
            Path::Frequency { past, per_saturation, hill: parameters } => match frequency {
                None => multiplier * past,
                Some(f) => {
                    let saturation = parameters.map_or(f, |(ec, slope)| hill(f, ec, slope));
                    multiplier * per_saturation * saturation / f
                }
            },
            Path::Saturating { x, w, ec, slope } => {
                let ec = ec / if *slope == 1.0 { multiplier } else { multiplier.powf(*slope) };
                // Separate sums let the compiler use SIMD; the optimizer spends its time here.
                let mut sums = [0.0; LANES];
                let (xs, ws) = (x.chunks_exact(LANES), w.chunks_exact(LANES));
                let rest: f64 =
                    xs.remainder().iter().zip(ws.remainder()).map(|(x, w)| w * x / (x + ec)).sum();
                for (x, w) in xs.zip(ws) {
                    for i in 0..LANES {
                        sums[i] += w[i] * x[i] / (x[i] + ec);
                    }
                }
                rest + sums.iter().sum::<f64>()
            }
        }
    }
}
