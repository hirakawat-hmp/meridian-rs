//! What a fitted model says about each channel: incremental outcome, ROI, response
//! curves and the baseline. A mediator model turns this into a full-funnel analysis.

use std::ops::Range;

use crate::Result;
use crate::data::mean;
use crate::model::{Model, dot};
use crate::sample::ChainDraws;
use crate::transform::{adstock, adstock_back};

/// Spend increase that marginal ROI is measured with.
const MARGINAL_INCREASE: f64 = 0.01;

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

/// Summary of a quantity over the draws.
#[derive(Debug, Clone, Copy)]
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
        let quantile = |p: f64| {
            let at = p * (draws.len() - 1) as f64;
            let (low, high) = (draws[at.floor() as usize], draws[at.ceil() as usize]);
            low + (high - low) * at.fract()
        };
        Stat {
            mean,
            median: quantile(0.5),
            ci_low: quantile((1.0 - confidence_level) / 2.0),
            ci_high: quantile((1.0 + confidence_level) / 2.0),
        }
    }
}

#[derive(Debug, Clone)]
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
    /// Percentage of the expected outcome.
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

#[derive(Debug, Clone)]
pub struct OrganicMetrics {
    pub channel: String,
    pub incremental_outcome: Stat,
    /// Percentage of the expected outcome.
    pub pct_of_contribution: Stat,
    pub effectiveness: Stat,
}

/// Expected outcome with all media at 0.
#[derive(Debug, Clone, Copy)]
pub struct Baseline {
    pub outcome: Stat,
    /// Percentage of the expected outcome.
    pub pct_of_contribution: Stat,
    pub negative_probability: f64,
}

#[derive(Debug, Clone)]
pub struct ResponseCurve {
    pub channel: String,
    /// Spend and incremental outcome.
    pub points: Vec<(f64, Stat)>,
}

/// A channel's quantity split by path. Without mediators, all of it is remaining.
#[derive(Debug, Clone)]
pub struct Decomposition {
    pub channel: String,
    /// Through the mediators.
    pub indirect: Stat,
    /// Estimated in the final-stage model itself.
    pub remaining: Stat,
    pub total: Stat,
}

pub struct Analyzer<'a> {
    pub(crate) model: &'a Model,
    chain_lengths: Vec<usize>,
    draws: Vec<&'a [f64]>,
    mediators: Vec<Mediator<'a>>,
}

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
        Ok(Analyzer { model, chain_lengths, draws, mediators: vec![] })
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
        if self.model.saturates(channel) {
            return Err(format!("the mediator `{name}` must be in `unsaturated_channels`").into());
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

    /// All paid channels, then their total. `multipliers` scales the media and spend of each.
    pub fn paid_metrics(&self, scope: &Scope, multipliers: &[f64]) -> Result<Vec<PaidMetrics>> {
        let data = &self.model.data;
        let n = data.channels.len();
        if multipliers.len() != n || multipliers.iter().any(|m| !m.is_finite() || *m < 0.0) {
            return Err(format!("expected {n} multipliers of at least 0").into());
        }
        let selected = self.selected(scope)?;
        let mut spend = self.spend(&selected);
        let mut impressions = self.impressions(&selected);
        for (m, multiplier) in multipliers.iter().enumerate() {
            spend[m] *= multiplier;
            impressions[m] *= multiplier;
        }
        impressions.truncate(n);
        let expected = self.mean_expected_outcome(scope)?;

        // [draw][channel], each the total and marginal outcome.
        let outcomes = |scope: &Scope| -> Result<Vec<Vec<(f64, f64)>>> {
            let weights = self.weights(scope)?;
            Ok(self.per_draw(|i| {
                let one = |(paths, m): (Paths, &f64)| {
                    let outcome = paths.outcome(*m);
                    (outcome, paths.outcome(m * (1.0 + MARGINAL_INCREASE)) - outcome)
                };
                self.paid_paths(i, &weights).into_iter().zip(multipliers).map(one).collect()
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
        let weights = self.weights(scope)?;
        let impressions = self.impressions(&self.selected(scope)?);
        let expected = self.mean_expected_outcome(scope)?;
        let rows = self.model.data.organic_media.iter().enumerate().map(|(i, c)| {
            let m = n_paid + i;
            let draws = self.per_draw(|i| path(self.model, self.draws[i], m, &weights).outcome(1.0));
            let stat =
                |divisor: f64| Stat::new(draws.iter().map(|d| d / divisor).collect(), scope.confidence_level);
            OrganicMetrics {
                channel: c.name.clone(),
                incremental_outcome: stat(1.0),
                pct_of_contribution: stat(expected / 100.0),
                effectiveness: stat(impressions[m]),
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

    /// Incremental outcome when a channel's historical spend is multiplied by each of
    /// `multipliers`, with its media spread over geos and dates as before.
    pub fn response_curves(&self, scope: &Scope, multipliers: &[f64]) -> Result<Vec<ResponseCurve>> {
        let weights = self.weights(scope)?;
        let spend = self.spend(&self.selected(scope)?);
        // [draw][channel][multiplier]
        let outcomes = self.per_draw(|i| {
            let curve = |p: &Paths| multipliers.iter().map(|m| p.outcome(*m)).collect::<Vec<_>>();
            self.paid_paths(i, &weights).iter().map(curve).collect::<Vec<_>>()
        });
        let curve = |(m, spend): (usize, &f64)| ResponseCurve {
            channel: self.model.data.channels[m].name.clone(),
            points: multipliers
                .iter()
                .enumerate()
                .map(|(k, multiplier)| {
                    let draws = outcomes.iter().map(|o| o[m][k]).collect();
                    (spend * multiplier, Stat::new(draws, scope.confidence_level))
                })
                .collect(),
        };
        Ok(spend.iter().enumerate().map(curve).collect())
    }

    /// ROI of each paid channel, split into its effect through the mediators and the rest.
    pub fn roi_decomposition(&self, scope: &Scope) -> Result<Vec<Decomposition>> {
        let weights = self.weights(scope)?;
        let spend = self.spend(&self.selected(scope)?);
        let effects = self.per_draw(|i| {
            let split = |p: &Paths| (p.indirect_outcome(1.0), p.remaining.outcome(1.0));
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
            let beta = model.channel_forward(m, theta).beta;
            let out = model.transform(m, theta, &pulse(model, m)).output;
            out.iter().enumerate().map(|(i, x)| x * beta[i / model.n_times]).collect()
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

    /// Mean incremental outcome of each paid channel at each of its `multipliers`.
    pub(crate) fn mean_outcomes(&self, scope: &Scope, multipliers: &[Vec<f64>]) -> Result<Vec<Vec<f64>>> {
        let weights = self.weights(scope)?;
        let zero = || multipliers.iter().map(|m| vec![0.0; m.len()]).collect::<Vec<_>>();
        let add = |sum: &mut [Vec<f64>], more: &[Vec<f64>], scale: f64| {
            for (sum, more) in sum.iter_mut().flatten().zip(more.iter().flatten()) {
                *sum += more * scale;
            }
        };
        let sums = parallel(self.draws.len(), |range| {
            let mut sum = zero();
            for i in range {
                for ((sum, paths), multipliers) in
                    sum.iter_mut().zip(self.paid_paths(i, &weights)).zip(multipliers)
                {
                    sum.iter_mut().zip(multipliers).for_each(|(s, m)| *s += paths.outcome(*m));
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
        let total = |media: &[f64]| {
            let geos = media.chunks(model.n_media_times).zip(selected.chunks(model.n_times));
            geos.flat_map(|(x, s)| x[first..].iter().zip(s)).filter(|(_, s)| **s).map(|(x, _)| x).sum()
        };
        model.data.media().map(|(_, media)| total(media)).collect()
    }

    /// Outcome in scope per unit of the scaled KPI, `[geo][time]`.
    fn weights(&self, scope: &Scope) -> Result<Vec<f64>> {
        let (model, data) = (self.model, &self.model.data);
        let revenue = data.revenue_per_kpi.as_ref().filter(|_| !scope.use_kpi);
        let weight = |(i, selected): (usize, bool)| {
            let value = revenue.map_or(1.0, |r| r[i]) * data.population[i / model.n_times] * model.kpi_sd;
            if selected { value } else { 0.0 }
        };
        Ok(self.selected(scope)?.into_iter().enumerate().map(weight).collect())
    }

    fn per_draw<T: Send>(&self, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
        parallel(self.draws.len(), |range| range.map(&f).collect::<Vec<_>>()).into_iter().flatten().collect()
    }

    fn paid_paths(&self, draw: usize, weights: &[f64]) -> Vec<Paths> {
        let mediated: Vec<_> =
            self.mediators.iter().map(|m| (m, self.mediator_weights(m, draw, weights))).collect();
        let paths = |m: usize| {
            let indirect = mediated.iter().filter_map(|(mediator, weights)| {
                Some(path(mediator.model, mediator.draws[draw], mediator.paid[m]?, weights))
            });
            Paths { remaining: path(self.model, self.draws[draw], m, weights), indirect: indirect.collect() }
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
        pull_through_adstock(weights, n_times, n_times, &decay, &coefficients)
    }

    /// Expected outcome of a draw, given the observed media or none.
    fn expected_outcome(&self, draw: usize, weights: &[f64], with_media: bool) -> f64 {
        let is_mediator = |m: usize| self.mediators.iter().any(|x| x.channel == m);
        let own = expected_outcome(self.model, self.draws[draw], weights, |m| with_media && !is_mediator(m));
        // The mediator is what its own model expects. As in Meridian, organic media there
        // stays as observed.
        let through = self.mediators.iter().map(|x| {
            let weights = self.mediator_weights(x, draw, weights);
            let n_paid = x.model.data.channels.len();
            expected_outcome(x.model, x.draws[draw], &weights, |m| with_media || m >= n_paid)
        });
        own + through.sum::<f64>()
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

fn expected_outcome(model: &Model, theta: &[f64], weights: &[f64], includes: impl Fn(usize) -> bool) -> f64 {
    let center = model.kpi_mean / model.kpi_sd;
    let fixed: f64 =
        model.expected_without_media(theta).iter().zip(weights).map(|(y, w)| w * (y + center)).sum();
    let channels = (0..model.media.len()).filter(|m| includes(*m));
    fixed + channels.map(|m| path(model, theta, m, weights).outcome(1.0)).sum::<f64>()
}

/// Weights of the input of an adstock, given those of its output times `coefficients` by geo.
fn pull_through_adstock(
    weights: &[f64],
    n_times: usize,
    n_media_times: usize,
    decay: &[f64],
    coefficients: &[f64],
) -> Vec<f64> {
    let mut out = vec![0.0; coefficients.len() * n_media_times];
    let (no_media, mut unused) = (vec![0.0; n_media_times], vec![0.0; decay.len()]);
    for ((out, weights), c) in out.chunks_mut(n_media_times).zip(weights.chunks(n_times)).zip(coefficients) {
        let scaled: Vec<f64> = weights.iter().map(|w| w * c).collect();
        adstock_back(&no_media, decay, &scaled, &mut unused, Some(out));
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
    fn indirect_outcome(&self, multiplier: f64) -> f64 {
        self.indirect.iter().map(|p| p.outcome(multiplier)).sum()
    }

    fn outcome(&self, multiplier: f64) -> f64 {
        self.remaining.outcome(multiplier) + self.indirect_outcome(multiplier)
    }
}

/// Outcome as a function of a multiplier `k` of the media:
/// `sum(w * k^s * x / (k^s * x + ec))`, or `k * sum(w * x)` if linear.
enum Path {
    Linear(f64),
    Saturating { x: Vec<f64>, w: Vec<f64>, ec: f64, slope: f64 },
}

fn path(model: &Model, theta: &[f64], m: usize, weights: &[f64]) -> Path {
    let pass = model.channel_forward(m, theta);
    let n_times = model.n_times;
    // The input of the last step that is not linear, and its weights.
    let (x, w) = if model.hill_before_adstock {
        let (decay, _) = model.decay_weights(m, theta, model.n_media_times);
        let w = pull_through_adstock(weights, n_times, model.n_media_times, &decay, &pass.beta);
        (&model.media[m], w)
    } else {
        let w = weights.iter().enumerate().map(|(i, w)| w * pass.beta[i / n_times]).collect();
        (&pass.transformed.intermediate, w)
    };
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
    fn outcome(&self, multiplier: f64) -> f64 {
        const LANES: usize = 8;
        if multiplier == 0.0 {
            return 0.0;
        }
        match self {
            Path::Linear(total) => multiplier * total,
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
