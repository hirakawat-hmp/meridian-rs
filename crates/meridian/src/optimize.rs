//! Budget optimization: the split of spend across paid channels with the highest
//! incremental outcome.

use std::f64::consts::PI;

use serde::Serialize;

use crate::Result;
use crate::analysis::{
    ALL_CHANNELS, Analyzer, ChangingEffect, MARGINAL_INCREASE, PaidMetrics, Scenario, Scope, SpendOutcome,
    frequency_grid,
};
use crate::data::Channel;
use crate::plan::Plan;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Goal {
    /// Keep the total, by default the historical spend in scope.
    FixedBudget(Option<f64>),
    /// Spend as much as keeps the total ROI at this value or more.
    TargetRoi(f64),
    /// Spend as much as keeps the marginal ROI at this value or more.
    TargetMroi(f64),
}

#[derive(Debug, Clone)]
pub struct Options {
    pub goal: Goal,
    /// Media to optimize in place of that of the past. "Past" then means the plan, here and in the
    /// result.
    pub plan: Option<Plan>,
    pub scope: Scope,
    /// Of the channels with changepoints, before and after optimization.
    pub effect: ChangingEffect,
    /// Share of the budget by channel before optimization. `None` is as in the past.
    pub allocation: Option<Vec<f64>>,
    /// How far each channel's spend may fall and rise, as a fraction of its spend before
    /// optimization. One for all channels, or one per channel. `None` is 0.3 for a fixed
    /// budget and 1 otherwise.
    pub max_decrease: Option<Vec<f64>>,
    pub max_increase: Option<Vec<f64>>,
    /// Spend is rounded to a power of 10 that is about this fraction of the budget.
    pub tolerance: f64,
    /// Also move channels that have a frequency to their best one.
    pub optimize_frequency: bool,
    /// The highest frequency to consider. `None` is the highest in the data.
    pub max_frequency: Option<f64>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            goal: Goal::FixedBudget(None),
            plan: None,
            scope: Scope::default(),
            effect: ChangingEffect::default(),
            allocation: None,
            max_decrease: None,
            max_increase: None,
            tolerance: 1e-4,
            optimize_frequency: true,
            max_frequency: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Optimization {
    /// Each paid channel, then their total.
    pub before: Vec<PaidMetrics>,
    pub after: Vec<PaidMetrics>,
    /// The best frequency by paid channel, if it was optimized.
    pub frequency: Vec<Option<f64>>,
    /// Channels whose outcome falls at some higher spend, so that a better split may
    /// exist. Happens only with normal media effects.
    pub non_monotonic: Vec<String>,
}

/// Of a channel in all models together. Without a credible interval, because the draws of one
/// model do not belong to those of another.
#[derive(Debug, Clone, Serialize)]
pub struct JointMetrics {
    pub channel: String,
    pub spend: f64,
    /// Share of all paid channels, in percent.
    pub pct_of_spend: f64,
    /// The mean, as are the next two.
    pub incremental_outcome: f64,
    pub roi: f64,
    /// `None` for the total.
    pub mroi: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct JointOptimization {
    /// Each paid channel of any model, then their total.
    pub before: Vec<JointMetrics>,
    pub after: Vec<JointMetrics>,
    /// The best frequency by paid channel, if it was optimized.
    pub frequency: Vec<Option<f64>>,
    /// As in [`Optimization`].
    pub non_monotonic: Vec<String>,
    pub models: Vec<ModelShare>,
}

/// The part of one model: each of its paid channels, then their total.
#[derive(Debug, Clone, Serialize)]
pub struct ModelShare {
    pub model: String,
    pub before: Vec<SpendOutcome>,
    pub after: Vec<SpendOutcome>,
}

/// Media is assumed to cost the same per unit at any spend and to keep its past spread
/// over geos and dates.
pub fn optimize(analyzer: &Analyzer, options: &Options) -> Result<Optimization> {
    let mut analyzer = analyzer.clone().with_effect(&options.effect)?;
    let models = options.plan.as_ref().map(|plan| analyzer.models_on(plan)).transpose()?;
    if let Some(models) = &models {
        analyzer = analyzer.with_models(models);
    }
    let together = Together::new(vec![analyzer], options)?;
    let split = together.best_split(options)?;
    let metrics = |scenarios| together.analyzers[0].paid_metrics(&options.scope, scenarios);
    Ok(Optimization {
        before: metrics(&split.before)?,
        after: metrics(&split.after)?,
        frequency: split.after.iter().map(|s| s.frequency).collect(),
        non_monotonic: split.non_monotonic,
    })
}

/// Splits one budget over the channels of several models, such as one per country. Channels
/// are the same if they have the same name. Each model keeps its past share of the spend on
/// a channel, and channels with a frequency get one that is best for all models together.
/// The models must not share spend, and must have the same currency.
pub fn optimize_together(models: &[(String, Analyzer)], options: &Options) -> Result<JointOptimization> {
    let (first_name, first) = models.first().ok_or("give at least one model")?;
    if options.plan.is_some() {
        return Err("a plan is for one model alone".into());
    }
    for (name, a) in models {
        let (data, first) = (&a.model.data, &first.model.data);
        if data.times != first.times {
            return Err(format!("`{name}` is fitted on other dates than `{first_name}`").into());
        }
        if !options.scope.use_kpi && data.revenue_per_kpi.is_some() != first.revenue_per_kpi.is_some() {
            return Err(format!("only one of `{name}` and `{first_name}` knows the revenue per KPI").into());
        }
    }
    let analyzers = models.iter().map(|(_, a)| a.clone().with_effect(&options.effect));
    let together = Together::new(analyzers.collect::<Result<_>>()?, options)?;
    let split = together.best_split(options)?;
    let by_model = |scenarios: &[Scenario]| -> Result<Vec<Vec<SpendOutcome>>> {
        let one = |(a, at): (&Analyzer, &Vec<usize>)| {
            let own: Vec<_> = at.iter().map(|&m| scenarios[m]).collect();
            let row = |p: PaidMetrics| SpendOutcome {
                channel: p.channel,
                spend: p.spend,
                incremental_outcome: p.incremental_outcome,
                roi: p.roi,
            };
            Ok(a.paid_metrics(&options.scope, &own)?.into_iter().map(row).collect())
        };
        together.analyzers.iter().zip(&together.positions).map(one).collect()
    };
    let shares = by_model(&split.before)?.into_iter().zip(by_model(&split.after)?);
    Ok(JointOptimization {
        before: together.metrics(&split.before)?,
        after: together.metrics(&split.after)?,
        frequency: split.after.iter().map(|s| s.frequency).collect(),
        non_monotonic: split.non_monotonic,
        models: models
            .iter()
            .zip(shares)
            .map(|((name, _), (before, after))| ModelShare { model: name.clone(), before, after })
            .collect(),
    })
}

/// Models whose channels of the same name are moved as one.
struct Together<'a> {
    analyzers: Vec<Analyzer<'a>>,
    /// For each model, the position of its channels in the next two.
    positions: Vec<Vec<usize>>,
    channels: Vec<String>,
    /// Spend in scope.
    past: Vec<f64>,
    scope: &'a Scope,
}

struct Split {
    before: Vec<Scenario>,
    after: Vec<Scenario>,
    non_monotonic: Vec<String>,
}

impl<'a> Together<'a> {
    fn new(analyzers: Vec<Analyzer<'a>>, options: &'a Options) -> Result<Self> {
        let mut channels: Vec<&Channel> = vec![];
        let mut past = vec![];
        let mut positions = vec![];
        for a in &analyzers {
            let mut at = vec![];
            for (c, spend) in a.model.data.channels.iter().zip(a.spend(&a.selected(&options.scope)?)) {
                let m = channels.iter().position(|other| other.name == c.name).unwrap_or(channels.len());
                if m == channels.len() {
                    channels.push(c);
                    past.push(0.0);
                }
                if channels[m].frequency.is_some() != c.frequency.is_some() {
                    return Err(format!("`{}` has a frequency in only some of the models", c.name).into());
                }
                past[m] += spend;
                at.push(m);
            }
            positions.push(at);
        }
        let channels = channels.into_iter().map(|c| c.name.clone()).collect();
        Ok(Together { analyzers, positions, channels, past, scope: &options.scope })
    }

    /// Mean incremental outcome of each channel in each of its `scenarios`, over all models.
    fn outcomes(&self, scenarios: &[Vec<Scenario>]) -> Result<Vec<Vec<f64>>> {
        let mut sum: Vec<Vec<f64>> = scenarios.iter().map(|s| vec![0.0; s.len()]).collect();
        for (a, at) in self.analyzers.iter().zip(&self.positions) {
            let own: Vec<_> = at.iter().map(|&m| scenarios[m].clone()).collect();
            for (&m, outcomes) in at.iter().zip(a.mean_outcomes(self.scope, &own)?) {
                sum[m].iter_mut().zip(outcomes).for_each(|(sum, o)| *sum += o);
            }
        }
        Ok(sum)
    }

    /// The best frequency of each channel that has one and an effect in the scope, at past impressions.
    fn best_frequency(&self, highest: Option<f64>) -> Result<Vec<Option<f64>>> {
        let mut in_data = vec![None; self.channels.len()];
        for (a, at) in self.analyzers.iter().zip(&self.positions) {
            // Of the past, even for a plan.
            let model = a.model.fitted.as_deref().unwrap_or(a.model);
            for (own, &m) in at.iter().enumerate() {
                if let Some(f) = model.frequency(own) {
                    in_data[m] = Some(f.iter().copied().fold(in_data[m].unwrap_or(0.0), f64::max));
                }
            }
        }
        let grid = frequency_grid(highest.unwrap_or(in_data.iter().flatten().copied().fold(0.0, f64::max)));
        let at = |f: &f64| Scenario { multiplier: 1.0, frequency: Some(*f) };
        let scenarios: Vec<Vec<_>> = in_data
            .iter()
            .zip(&self.past)
            .map(|(f, past)| if f.is_some() && *past > 0.0 { grid.iter().map(at).collect() } else { vec![] })
            .collect();
        let best = |outcomes: Vec<f64>| {
            let points = grid.iter().copied().zip(outcomes);
            let best = points.reduce(|a, b| if b.1 > a.1 { b } else { a });
            best.filter(|(_, outcome)| *outcome != 0.0).map(|(f, _)| f)
        };
        Ok(self.outcomes(&scenarios)?.into_iter().map(best).collect())
    }

    /// All channels, then their total.
    fn metrics(&self, scenarios: &[Scenario]) -> Result<Vec<JointMetrics>> {
        let more = |s: &Scenario| Scenario { multiplier: s.multiplier * (1.0 + MARGINAL_INCREASE), ..*s };
        let outcomes = self.outcomes(&scenarios.iter().map(|s| vec![*s, more(s)]).collect::<Vec<_>>())?;
        let spend: Vec<f64> = self.past.iter().zip(scenarios).map(|(past, s)| past * s.multiplier).collect();
        let total: f64 = spend.iter().sum();
        let row = |channel: &str, spend: f64, outcome: f64, mroi| JointMetrics {
            channel: channel.into(),
            spend,
            pct_of_spend: spend / total * 100.0,
            incremental_outcome: outcome,
            roi: outcome / spend,
            mroi,
        };
        let mut rows: Vec<_> = (self.channels.iter().zip(&spend).zip(&outcomes))
            .map(|((name, spend), o)| {
                row(name, *spend, o[0], Some((o[1] - o[0]) / (spend * MARGINAL_INCREASE)))
            })
            .collect();
        rows.push(row(ALL_CHANNELS, total, outcomes.iter().map(|o| o[0]).sum(), None));
        Ok(rows)
    }

    fn best_split(&self, options: &Options) -> Result<Split> {
        let past = &self.past;
        let past_total: f64 = past.iter().sum();
        let (budget, default_change) = match options.goal {
            Goal::FixedBudget(budget) => (budget.unwrap_or(past_total), 0.3),
            Goal::TargetRoi(target) | Goal::TargetMroi(target) => {
                if !target.is_finite() || target <= 0.0 {
                    return Err("the target must be greater than 0".into());
                }
                (past_total, 1.0)
            }
        };
        if !budget.is_finite() || budget <= 0.0 {
            return Err("the budget must be greater than 0".into());
        }
        if !(options.tolerance > 0.0 && options.tolerance < 1.0) {
            return Err("the tolerance must be between 0 and 1".into());
        }
        let shares = match &options.allocation {
            Some(shares) => {
                if shares.len() != past.len() || shares.iter().any(|s| s.is_nan() || *s < 0.0) {
                    return Err(format!("expected {} shares of at least 0", past.len()).into());
                }
                if (shares.iter().sum::<f64>() - 1.0).abs() > 1e-3 {
                    return Err("the shares must sum to 1".into());
                }
                shares.clone()
            }
            None => past.iter().map(|s| s / past_total).collect(),
        };
        if let Some(m) = (0..past.len()).find(|&m| past[m] == 0.0 && shares[m] > 0.0) {
            let name = &self.channels[m];
            return Err(format!("`{name}` has no past spend, so its cost per media unit is unknown").into());
        }
        let change = |given: &Option<Vec<f64>>, highest: f64| -> Result<Vec<f64>> {
            let given = given.clone().unwrap_or(vec![default_change]);
            if given.len() != 1 && given.len() != past.len() {
                return Err(format!("expected 1 or {} spend limits", past.len()).into());
            }
            if given.iter().any(|c| !(0.0..=highest).contains(c)) {
                return Err(format!("spend limits must be between 0 and {highest}").into());
            }
            Ok((0..past.len()).map(|m| given[m % given.len()]).collect())
        };
        let decrease = change(&options.max_decrease, 1.0)?;
        let increase = change(&options.max_increase, f64::MAX)?;

        let step = step_size(budget, options.tolerance);
        let round = |spend: f64| (spend / step).round_ties_even() * step;
        let before: Vec<f64> = shares.iter().map(|s| round(s * budget)).collect();
        let grid: Vec<Vec<f64>> = (0..past.len())
            .map(|m| {
                let low = round((1.0 - decrease[m]) * shares[m] * budget);
                let high = round((1.0 + increase[m]) * shares[m] * budget);
                (0..=((high - low) / step).round() as usize).map(|i| low + i as f64 * step).collect()
            })
            .collect();
        let multiplier = |m: usize, spend: f64| if past[m] == 0.0 { 0.0 } else { spend / past[m] };
        let frequency = if options.optimize_frequency {
            self.best_frequency(options.max_frequency)?
        } else {
            vec![None; past.len()]
        };
        let at =
            |m: usize, spend: f64| Scenario { multiplier: multiplier(m, spend), frequency: frequency[m] };
        // A steeper curve bends too sharply for `interpolate`.
        let is_steep = |m: usize| {
            let own = |at: &Vec<usize>| at.iter().position(|other| *other == m);
            let slopes = self.analyzers.iter().zip(&self.positions);
            slopes.filter_map(|(a, at)| Some(a.highest_slope(own(at)?))).any(|slope| slope > 2.0)
        };
        let points: Vec<Vec<f64>> =
            (0..grid.len()).map(|m| if is_steep(m) { grid[m].clone() } else { points(&grid[m]) }).collect();
        let scenarios: Vec<Vec<Scenario>> =
            points.iter().enumerate().map(|(m, p)| p.iter().map(|s| at(m, *s)).collect()).collect();
        let outcomes = self.outcomes(&scenarios)?;
        let outcomes: Vec<Vec<f64>> = grid
            .iter()
            .zip(points.iter().zip(&outcomes))
            .map(|(grid, (points, outcomes))| interpolate(grid, points, outcomes))
            .collect();
        let after = hill_climb(&grid, &outcomes, options.goal, before.iter().sum());
        let as_before = |(m, s): (usize, &f64)| Scenario { multiplier: multiplier(m, *s), frequency: None };
        let falling = self.channels.iter().zip(&outcomes).filter(|(_, o)| falls(o));
        Ok(Split {
            before: before.iter().enumerate().map(as_before).collect(),
            after: after.iter().enumerate().map(|(m, s)| at(m, *s)).collect(),
            non_monotonic: falling.map(|(name, _)| name.clone()).collect(),
        })
    }
}

/// The power of 10 above `budget * tolerance`, and at least 1.
fn step_size(budget: f64, tolerance: f64) -> f64 {
    let tolerance = budget * tolerance;
    if tolerance < 1.0 { 1.0 } else { 10f64.powi(tolerance.log10() as i32 + 1) }
}

const N_POINTS: usize = 20;

/// Splits ascending spends where they double. An outcome curve only has singularities at a spend
/// of 0 or lower, or as far from 0 off the real line, so a polynomial fits each part to about
/// 1e-14 of the outcome.
fn parts(grid: &[f64]) -> impl Iterator<Item = &[f64]> {
    let mut rest = grid;
    std::iter::from_fn(move || {
        let low = *rest.first()?;
        let (part, more) = rest.split_at(rest.partition_point(|s| *s <= 2.0 * low));
        rest = more;
        Some(part)
    })
}

/// The spends to compute outcomes at, for [`interpolate`]: Chebyshev points of each part, or all
/// of a part that has few.
fn points(grid: &[f64]) -> Vec<f64> {
    let of = |part: &[f64]| {
        if part.len() <= N_POINTS {
            return part.to_vec();
        }
        let (low, high) = (part[0], part[part.len() - 1]);
        let cos = |i: usize| (PI * i as f64 / (N_POINTS - 1) as f64).cos();
        (0..N_POINTS).map(|i| (low + high) / 2.0 + (high - low) / 2.0 * cos(i)).collect()
    };
    parts(grid).flat_map(of).collect()
}

/// Outcomes at each spend in `grid`, given those at `points`.
fn interpolate(grid: &[f64], mut points: &[f64], mut outcomes: &[f64]) -> Vec<f64> {
    if points.len() == grid.len() {
        return outcomes.to_vec();
    }
    let mut out = Vec::with_capacity(grid.len());
    for part in parts(grid) {
        let (x, y);
        (x, points) = points.split_at(part.len().min(N_POINTS));
        (y, outcomes) = outcomes.split_at(x.len());
        out.extend(part.iter().map(|spend| {
            if let Some(i) = x.iter().position(|x| x == spend) {
                return y[i];
            }
            // The barycentric formula.
            let (mut above, mut below) = (0.0, 0.0);
            for (i, (x, y)) in x.iter().zip(y).enumerate() {
                let end = if i == 0 || i == N_POINTS - 1 { 0.5 } else { 1.0 };
                let weight = if i % 2 == 0 { end } else { -end } / (spend - x);
                above += weight * y;
                below += weight;
            }
            above / below
        }));
    }
    out
}

fn falls(outcomes: &[f64]) -> bool {
    let tolerance = 1e-5 * outcomes.iter().fold(0.0, |a: f64, o| a.max(o.abs()));
    let mut highest = f64::NEG_INFINITY;
    outcomes.iter().any(|o| {
        highest = highest.max(*o);
        highest - o > tolerance
    })
}

/// Starts from the lowest spend of every channel and keeps taking the step, of any size,
/// with the highest ROI. `[channel][grid point]`
fn hill_climb(grid: &[Vec<f64>], outcomes: &[Vec<f64>], goal: Goal, budget: f64) -> Vec<f64> {
    let n = grid.len();
    let mut at = vec![0; n];
    let mut end: Vec<usize> = grid.iter().map(Vec::len).collect();
    let roi = |m: usize, from: usize, to: usize| {
        (outcomes[m][to] - outcomes[m][from]) / (grid[m][to] - grid[m][from])
    };
    // ROIs are compared after rounding, so that noise does not decide between equal ones.
    let highest = (0..n)
        .flat_map(|m| (1..end[m]).map(move |i| (m, i)))
        .fold(0.0, |a: f64, (m, i)| a.max(roi(m, 0, i).abs()));
    let digits = if highest == 0.0 { 8 } else { 8.max(8 - highest.log10().floor() as i32) };
    let scale = 10f64.powi(digits);
    let rounded = |x: f64| (x * scale).round_ties_even() / scale;
    // Highest ROI of a step of channel `m`, and the first grid point that has it.
    let best = |m: usize, at: usize, end: usize| {
        (at + 1..end).map(|i| (rounded(roi(m, at, i)), i)).reduce(|a, b| if b.0 > a.0 { b } else { a })
    };
    let mut steps: Vec<_> = (0..n).map(|m| best(m, 0, end[m])).collect();
    // Of equal ROIs, the lowest grid point comes first, then the first channel.
    while let Some((m, (step_roi, to))) = steps
        .iter()
        .enumerate()
        .filter_map(|(m, s)| s.map(|s| (m, s)))
        .reduce(|a, b| if b.1.0 > a.1.0 || (b.1.0 == a.1.0 && b.1.1 < a.1.1) { b } else { a })
    {
        let from = std::mem::replace(&mut at[m], to);
        let total = |of: &[Vec<f64>]| -> f64 { of.iter().zip(&at).map(|(x, i)| x[*i]).sum() };
        let stop = match goal {
            Goal::FixedBudget(_) => total(grid) > budget,
            Goal::TargetRoi(target) => {
                let roi = total(outcomes) / total(grid);
                roi < target && step_roi < rounded(roi)
            }
            Goal::TargetMroi(target) => step_roi < target,
        };
        if stop {
            at[m] = from;
            if !matches!(goal, Goal::FixedBudget(_)) {
                break;
            }
            // Larger steps would exceed the budget too.
            end[m] = to;
        }
        steps[m] = best(m, at[m], end[m]);
    }
    grid.iter().zip(at).map(|(g, i)| g[i]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_is_a_power_of_ten() {
        assert_eq!(step_size(5_000.0, 1e-4), 1.0);
        assert_eq!(step_size(50_000.0, 1e-4), 10.0);
        assert_eq!(step_size(3_000_000.0, 1e-4), 1000.0);
    }

    #[test]
    fn interpolated_outcomes_are_exact() {
        let grid: Vec<f64> = (0..3000).map(f64::from).collect();
        let points = points(&grid);
        assert!(points.len() < 250);
        for slope in [0.5, 1.0, 1.5, 2.0] {
            for half_saturation in [0.01, 1.0, 30.0, 1000.0, 1e6] {
                let of = |spends: &[f64]| -> Vec<f64> {
                    spends.iter().map(|s| crate::transform::hill(*s, half_saturation, slope)).collect()
                };
                for (got, want) in interpolate(&grid, &points, &of(&points)).iter().zip(of(&grid)) {
                    assert!((got - want).abs() <= 2e-14 * want, "{slope} {half_saturation}: {got} {want}");
                }
            }
        }
    }

    #[test]
    fn climbs_to_the_best_split() {
        // Marginal outcomes per step: 5, 3, 1 and 4, 2, 1.
        let grid = vec![vec![0.0, 1.0, 2.0, 3.0]; 2];
        let outcomes = vec![vec![0.0, 5.0, 8.0, 9.0], vec![0.0, 4.0, 6.0, 7.0]];
        let run = |goal| hill_climb(&grid, &outcomes, goal, 3.0);
        assert_eq!(run(Goal::FixedBudget(None)), [2.0, 1.0]);
        assert_eq!(run(Goal::TargetMroi(2.0)), [2.0, 2.0]);
        assert_eq!(run(Goal::TargetRoi(4.0)), [2.0, 1.0]);
    }
}
