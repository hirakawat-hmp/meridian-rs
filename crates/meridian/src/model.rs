//! The Meridian model: scaled data, parameters, and the posterior log density
//! with its gradient.

use std::collections::BTreeMap;
use std::ops::Range;

use nuts_rs::rand::{SeedableRng, rngs::StdRng};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

mod coordinates;
mod export;
use coordinates::Coordinates;
pub use export::Variable;

use crate::Result;
use crate::data::{InputData, Media, Series, mean};
use crate::holdout::{Holdout, by_period};
use crate::plan::Plan;
use crate::prior::{Prior, ln_normal_tail};
use crate::sample::ChainDraws;
use crate::transform::{
    Decay, KnotWeight, Knots, adstock, adstock_back, decay_weights, dot, hill_all, hill_back, sum,
};

/// How a channel's coefficient varies between geos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MediaEffects {
    LogNormal,
    Normal,
}

/// The value of a non-media treatment that its effect is measured against.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TreatmentBaseline {
    /// The lowest one in the data.
    Min,
    /// The highest one in the data.
    Max,
    /// Per capita, if the treatment is scaled by population.
    Value(f64),
}

/// What the prior on the effect of a channel or non-media treatment is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PriorType {
    /// `roi_m`. Only for paid channels.
    Roi,
    /// The ROI of 1% more media, `mroi_m`. Only for paid channels.
    Mroi,
    /// The share of the total outcome: `contribution_m`, `contribution_om` or `contribution_n`.
    Contribution,
    /// The mean coefficient: `beta_m`, `beta_om` or `gamma_n`.
    Coefficient,
}

/// Dates that the ROI prior of some channels is about, such as those of an experiment.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct CalibrationPeriod {
    /// Paid channels. `None` is all of them.
    pub channels: Option<Vec<String>>,
    /// First and last date, inclusive. `None` is that of the media data.
    pub start: Option<String>,
    pub end: Option<String>,
}

/// Model settings. The defaults are those of Meridian.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ModelSpec {
    pub priors: Priors,
    /// Ignored in a national model, which has a single coefficient per channel.
    pub media_effects: MediaEffects,
    /// Always so for channels with a frequency, whose Hill applies to the frequency.
    pub hill_before_adstock: bool,
    pub max_lag: usize,
    /// Ignored in a national model.
    pub unique_sigma_for_each_geo: bool,
    pub knots: Knots,
    /// The geo whose intercept is 0. Defaults to the most populous one.
    pub baseline_geo: Option<String>,
    /// One for all channels, or one per channel: the paid ones, then the organic ones.
    pub adstock_decay: Vec<Decay>,
    /// Channels whose effect is linear, without Hill saturation.
    pub unsaturated_channels: Vec<String>,
    /// Controls to divide by population before standardizing.
    pub population_scaled_controls: Vec<String>,
    /// Non-media treatments to divide by population before standardizing.
    pub population_scaled_treatments: Vec<String>,
    /// By non-media treatment. `min` for those left out.
    pub treatment_baselines: BTreeMap<String, TreatmentBaseline>,
    /// One for all paid channels, or one per channel. So are those of organic channels and
    /// non-media treatments, which are `contribution` or `coefficient`.
    pub paid_prior_types: Vec<PriorType>,
    pub organic_prior_types: Vec<PriorType>,
    pub treatment_prior_types: Vec<PriorType>,
    /// `priors.roi_m` is the ROI of the media and spend on these dates alone. For channels that
    /// no period is for, it is that of all dates.
    pub roi_calibration: Vec<CalibrationPeriod>,
    /// By paid channel, the dates from which its effect may be another one than before.
    pub changepoints: BTreeMap<String, Vec<String>>,
    /// Of the channels with changepoints, also in a national model.
    pub changepoint_effects: MediaEffects,
    /// Rules out that the baseline is negative in total. It may still be in some geos or on some
    /// dates. `priors.knot_values` must be one normal distribution around 0.
    pub positive_total_baseline: bool,
    /// KPI data to leave out of the fit, to see how well the model predicts it.
    pub holdout: Option<Holdout>,
}

impl Default for ModelSpec {
    fn default() -> Self {
        ModelSpec {
            priors: Priors::default(),
            media_effects: MediaEffects::LogNormal,
            hill_before_adstock: false,
            max_lag: 8,
            unique_sigma_for_each_geo: false,
            knots: Knots::Default,
            baseline_geo: None,
            adstock_decay: vec![Decay::Geometric],
            unsaturated_channels: vec![],
            population_scaled_controls: vec![],
            population_scaled_treatments: vec![],
            treatment_baselines: BTreeMap::new(),
            paid_prior_types: vec![PriorType::Roi],
            organic_prior_types: vec![PriorType::Contribution],
            treatment_prior_types: vec![PriorType::Contribution],
            roi_calibration: vec![],
            changepoints: BTreeMap::new(),
            changepoint_effects: MediaEffects::LogNormal,
            positive_total_baseline: false,
            holdout: None,
        }
    }
}

/// Each field has one prior for all of its elements, or one per element.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Priors {
    pub knot_values: Vec<Prior>,
    pub tau_g_excl_baseline: Vec<Prior>,
    pub sigma: Vec<Prior>,
    pub alpha_m: Vec<Prior>,
    /// `None` for this, the slope and those of organic media is Meridian's default,
    /// which differs for channels with a frequency.
    pub ec_m: Option<Vec<Prior>>,
    pub slope_m: Option<Vec<Prior>>,
    pub eta_m: Vec<Prior>,
    /// `None` is `LogNormal(0.2, 0.9)`. If revenue per KPI is unknown, it is
    /// instead a prior under which all media drive 40% ± 20% of the KPI.
    pub roi_m: Option<Vec<Prior>>,
    /// `None` is `LogNormal(0, 0.5)`, which needs revenue per KPI.
    pub mroi_m: Option<Vec<Prior>>,
    /// Share of the total outcome that each paid channel drives.
    pub contribution_m: Vec<Prior>,
    /// Mean over geos of the coefficient, or of its logarithm if the effects are log-normal.
    pub beta_m: Vec<Prior>,
    pub alpha_om: Vec<Prior>,
    pub ec_om: Option<Vec<Prior>>,
    pub slope_om: Option<Vec<Prior>>,
    pub eta_om: Vec<Prior>,
    /// Share of the total outcome that each organic channel drives.
    pub contribution_om: Vec<Prior>,
    pub beta_om: Vec<Prior>,
    pub gamma_c: Vec<Prior>,
    pub xi_c: Vec<Prior>,
    /// Share of the total outcome that each non-media treatment drives. May be negative.
    pub contribution_n: Vec<Prior>,
    /// Mean over geos of the coefficient of each standardized non-media treatment.
    pub gamma_n: Vec<Prior>,
    pub xi_n: Vec<Prior>,
    /// How much the effect of each channel with changepoints differs between them.
    pub zeta_m: Vec<Prior>,
}

impl Default for Priors {
    fn default() -> Self {
        let alpha = vec![Prior::Uniform { low: 0.0, high: 1.0 }];
        let eta = vec![Prior::HalfNormal { sd: 1.0 }];
        let contribution = vec![Prior::Beta { a: 1.0, b: 99.0 }];
        let beta = vec![Prior::HalfNormal { sd: 5.0 }];
        Priors {
            knot_values: vec![Prior::Normal { mean: 0.0, sd: 5.0 }],
            tau_g_excl_baseline: vec![Prior::Normal { mean: 0.0, sd: 5.0 }],
            sigma: vec![Prior::HalfNormal { sd: 5.0 }],
            alpha_m: alpha.clone(),
            ec_m: None,
            slope_m: None,
            eta_m: eta.clone(),
            roi_m: None,
            mroi_m: None,
            contribution_m: contribution.clone(),
            beta_m: beta.clone(),
            alpha_om: alpha,
            ec_om: None,
            slope_om: None,
            eta_om: eta,
            contribution_om: contribution,
            beta_om: beta,
            gamma_c: vec![Prior::Normal { mean: 0.0, sd: 5.0 }],
            xi_c: vec![Prior::HalfNormal { sd: 5.0 }],
            contribution_n: vec![Prior::TruncatedNormal { mean: 0.0, sd: 0.1, low: -1.0, high: 1.0 }],
            gamma_n: vec![Prior::Normal { mean: 0.0, sd: 5.0 }],
            xi_n: vec![Prior::HalfNormal { sd: 5.0 }],
            zeta_m: vec![Prior::HalfNormal { sd: 0.5 }],
        }
    }
}

const DEFAULT_ROI: Prior = Prior::LogNormal { mu: 0.2, sigma: 0.9 };
/// A marginal ROI prior is about this much more media, as in Meridian.
const MROI_FACTOR: f64 = 1.01;

// Parameter blocks, by their position in `PARAMETERS`. A block of a paid channel
// parameter is followed by that of the organic channels, so channel `m`, counting
// both, is at `offsets[block] + m`.
const KNOTS: usize = 0;
const TAU: usize = 1;
const SIGMA: usize = 2;
const ALPHA: usize = 3;
const EC: usize = 5;
const SLOPE: usize = 7;
const ETA: usize = 9;
/// What the prior type of each channel is about.
const EFFECT: usize = 11;
const GAMMA: usize = 13;
const XI: usize = 14;
const BETA_DEV: usize = 15;
const GAMMA_DEV: usize = 17;
const TREATMENT: usize = 18;
const TREATMENT_XI: usize = 19;
const TREATMENT_DEV: usize = 20;
const ZETA: usize = 21;
const VARPHI: usize = 22;

/// Names as in Meridian. `beta_gm_dev` and `beta_gom_dev` are `[channel][geo]`
/// and `gamma_gc_dev` is `[control][geo]`, as is `gamma_gn_dev` by treatment.
/// `zeta_m` and `varphi_m`, `[channel][interval]`, only have the channels with changepoints.
/// `roi_m`, `contribution_om` and `contribution_n` hold what the [`PriorType`] of
/// each channel or treatment is about, whatever it is.
pub const PARAMETERS: [&str; 23] = [
    "knot_values",
    "tau_g_excl_baseline",
    "sigma",
    "alpha_m",
    "alpha_om",
    "ec_m",
    "ec_om",
    "slope_m",
    "slope_om",
    "eta_m",
    "eta_om",
    "roi_m",
    "contribution_om",
    "gamma_c",
    "xi_c",
    "beta_gm_dev",
    "beta_gom_dev",
    "gamma_gc_dev",
    "contribution_n",
    "xi_n",
    "gamma_gn_dev",
    "zeta_m",
    "varphi_m",
];

#[derive(Debug, Clone)]
pub struct Model {
    /// The fitted model, if this one is that model on the dates of a plan.
    pub(crate) fitted: Option<Box<Model>>,
    pub data: InputData,
    /// With automatic knots chosen.
    spec: ModelSpec,
    pub(crate) n_geos: usize,
    pub(crate) n_times: usize,
    pub(crate) n_media_times: usize,
    pub(crate) max_lag: usize,
    hill_before_adstock: bool,
    /// By channel.
    normal_effects: Vec<bool>,
    /// By channel, the times between its changepoints: all of them if it has none.
    intervals: Vec<Vec<Range<usize>>>,
    baseline_geo: usize,
    knots: Vec<KnotWeight>,
    decay: Vec<Decay>,
    /// Whether each channel has Hill saturation.
    saturates: Vec<bool>,
    /// `[channel]`, each `[geo][media_time]`. Paid channels come first.
    pub(crate) media: Vec<Vec<f64>>,
    /// By channel, then by non-media treatment.
    prior_types: Vec<PriorType>,
    /// The media that the prior compares `media` with. `None` is no media.
    prior_media: Vec<Option<Vec<f64>>>,
    /// Media per capita of each channel is divided by this.
    pub(crate) media_scale: Vec<f64>,
    /// `[control]`, each `[geo][time]`
    controls: Vec<Vec<f64>>,
    treatments: Vec<Treatment>,
    total_outcome: f64,
    /// `[geo][time]`
    kpi: Vec<f64>,
    /// Whether each KPI value is left out of the likelihood, `[geo][time]`.
    pub(crate) held_out: Option<Vec<bool>>,
    pub(crate) kpi_mean: f64,
    pub(crate) kpi_sd: f64,
    /// Outcome per unit of the scaled KPI, `[geo][time]`.
    outcome_scale: Vec<f64>,
    /// Incremental outcome per unit of ROI, marginal ROI or contribution, by channel.
    effect_unit: Vec<f64>,
    baseline_limit: Option<BaselineLimit>,
    /// Prior of every parameter element, by position.
    priors: Vec<Prior>,
    pub(crate) has_custom_roi_prior: bool,
    /// Positions of the sampled elements.
    free: Vec<usize>,
    /// Block `i` is at `offsets[i]..offsets[i + 1]`.
    offsets: [usize; PARAMETERS.len() + 1],
    coordinates: Coordinates,
}

/// Keeps the baseline positive in total. In the total, the knots only count by how far they are in
/// one direction. As in Meridian, the knots are rotated so that this is the first of them, whose
/// prior is cut off where the total would be 0.
#[derive(Debug, Clone)]
struct BaselineLimit {
    /// Of length 1.
    direction: Vec<f64>,
    /// How much the total rises per unit in the direction.
    norm: f64,
    /// Of the prior of all knots.
    sd: f64,
}

impl BaselineLimit {
    fn new(priors: &[Prior], knots: &[KnotWeight], outcome_scale: &[f64]) -> Result<Self> {
        let Prior::Normal { mean: 0.0, sd } = priors[0] else {
            return Err("for a positive total baseline, `knot_values` must be normal with mean 0".into());
        };
        if priors.iter().any(|p| *p != priors[0]) {
            return Err("for a positive total baseline, `knot_values` must be the same for all knots".into());
        }
        let mut direction = vec![0.0; priors.len()];
        for (scale, k) in outcome_scale.iter().zip(knots.iter().cycle()) {
            direction[k.left] += k.left_weight * scale;
            direction[k.right] += (1.0 - k.left_weight) * scale;
        }
        let norm = dot(&direction, &direction).sqrt();
        if outcome_scale.iter().any(|x| *x < 0.0) || norm <= 0.0 || !norm.is_finite() {
            return Err("a positive total baseline needs a KPI that varies, of positive value".into());
        }
        direction.iter_mut().for_each(|x| *x /= norm);
        Ok(BaselineLimit { direction, norm, sd })
    }

    /// Turns knots to rotated ones, and back: a reflection that swaps the direction and the first
    /// axis.
    fn rotate(&self, x: &mut [f64]) {
        let mut normal = self.direction.clone();
        normal[0] -= 1.0;
        let squares = dot(&normal, &normal);
        if squares > 0.0 {
            let scale = -2.0 * dot(&normal, x) / squares;
            add_scaled(x, scale, &normal);
        }
    }

    /// Of the first rotated knot.
    fn prior(&self, low: f64) -> Prior {
        // The upper end is as in Meridian: as good as none.
        let margin = 50.0 * self.sd;
        Prior::TruncatedNormal { mean: 0.0, sd: self.sd, low, high: (low + margin).max(margin) }
    }
}

impl Model {
    pub fn new(data: &InputData, spec: &ModelSpec) -> Result<Self> {
        data.validate()?;
        let (n_geos, n_times, n_media_times) = (data.geos.len(), data.times.len(), data.media_times.len());
        let (n_paid, n_organic, n_controls) =
            (data.channels.len(), data.organic_media.len(), data.controls.len());
        let n_channels = n_paid + n_organic;
        let channel_names = data.channel_names();
        let national = data.is_national();
        let chosen_knots = spec.knots.choose(data)?;
        let (n_knots, knots) = chosen_knots.weights(n_times, national)?;

        let baseline_geo = match &spec.baseline_geo {
            Some(name) => {
                data.geos.iter().position(|g| g == name).ok_or_else(|| format!("no geo named `{name}`"))?
            }
            // The first of the largest, as argmax does.
            None => (0..n_geos)
                .rev()
                .max_by(|a, b| data.population[*a].total_cmp(&data.population[*b]))
                .unwrap_or(0),
        };
        let decay = match spec.adstock_decay.len() {
            1 => vec![spec.adstock_decay[0]; n_channels],
            n if n == n_channels => spec.adstock_decay.clone(),
            n => return Err(format!("{n} adstock decay functions for {n_channels} channels").into()),
        };

        let mut prior_types = vec![];
        for (what, types, n) in [
            ("paid_prior_types", &spec.paid_prior_types, n_paid),
            ("organic_prior_types", &spec.organic_prior_types, n_organic),
            ("treatment_prior_types", &spec.treatment_prior_types, data.non_media_treatments.len()),
        ] {
            if types.len() != 1 && types.len() != n {
                return Err(format!("{} in `{what}`, expected 1 or {n}", types.len()).into());
            }
            prior_types.extend(types.iter().cycle().take(n));
        }
        let calibrated = calibrated_dates(data, &spec.roi_calibration)?;
        let intervals = intervals(data, &spec.changepoints, &chosen_knots.times(n_times, national)?)?;
        if let Some(m) = (0..n_paid).find(|&m| calibrated[m].is_some() && intervals[m].len() > 1) {
            let name = channel_names[m];
            return Err(format!("`{name}` cannot have both changepoints and an ROI calibration").into());
        }
        let spend: Vec<f64> = data.channels.iter().map(|c| c.spend.iter().sum()).collect();
        let calibrated_spend = |m: usize, dates: &Vec<bool>| -> f64 {
            let kpi_dates = &dates[n_media_times - n_times..];
            data.channels[m]
                .spend
                .iter()
                .zip(kpi_dates.iter().cycle())
                .filter(|(_, d)| **d)
                .map(|(x, _)| x)
                .sum()
        };
        let mut effect_unit: Vec<f64> = (0..n_paid)
            .map(|m| calibrated[m].as_ref().map_or(spend[m], |dates| calibrated_spend(m, dates)))
            .collect();

        let used = n_media_times.min(n_times + spec.max_lag);
        for (m, Media { name, units, frequency }) in data.media().enumerate() {
            let has_effect =
                |i: usize| i % n_media_times >= n_media_times - used && frequency.is_none_or(|f| f[i] > 0.0);
            let mut active = units.iter().enumerate().filter(|(i, x)| **x > 0.0 && has_effect(*i)).peekable();
            if active.peek().is_none() {
                return Err(format!(
                    "media of `{name}` is 0 on every date that can affect the KPI; drop the channel"
                )
                .into());
            }
            let Some(Some(dates)) = calibrated.get(m) else { continue };
            if prior_types[m] != PriorType::Roi {
                return Err(format!("`{name}` has an ROI calibration, but no ROI prior").into());
            }
            if effect_unit[m] == 0.0 || !active.any(|(i, _)| dates[i % n_media_times]) {
                return Err(format!(
                    "`{name}` has no media or no spend on the dates of its ROI calibration, so it has no ROI there"
                )
                .into());
            }
        }

        if let Some(name) = spec.unsaturated_channels.iter().find(|n| !channel_names.contains(&n.as_str())) {
            return Err(format!("no channel named `{name}`").into());
        }
        let saturates =
            channel_names.iter().map(|n| spec.unsaturated_channels.iter().all(|u| u != n)).collect();

        let (media, media_scale): (Vec<Vec<f64>>, Vec<f64>) =
            data.media().map(|m| scale_media(data, m.units)).unzip();
        let compared = |(m, media): (usize, &Vec<f64>)| {
            if prior_types[m] == PriorType::Mroi {
                return Some(media.iter().map(|x| x * MROI_FACTOR).collect());
            }
            let dates = calibrated.get(m)?.as_ref()?;
            Some(media.iter().zip(dates.iter().cycle()).map(|(x, d)| if *d { 0.0 } else { *x }).collect())
        };
        let prior_media = media.iter().enumerate().map(compared).collect();
        let controls = scale_series(data, &data.controls, &spec.population_scaled_controls)?;
        let controls: Vec<Vec<f64>> = controls.into_iter().map(|(x, ..)| x).collect();
        let (kpi, kpi_mean, kpi_sd) = scale_kpi(data);
        if kpi_sd == 0.0 {
            return Err("the KPI per capita is constant".into());
        }
        let outcome_scale: Vec<f64> = (0..n_geos * n_times)
            .map(|i| {
                data.revenue_per_kpi.as_ref().map_or(1.0, |r| r[i]) * data.population[i / n_times] * kpi_sd
            })
            .collect();
        let total_outcome: f64 = match &data.revenue_per_kpi {
            Some(r) => dot(&data.kpi, r),
            None => data.kpi.iter().sum(),
        };
        let treatments = scale_treatments(data, spec, &outcome_scale)?;
        effect_unit.resize(n_channels, total_outcome);
        for (unit, prior_type) in effect_unit.iter_mut().zip(&prior_types) {
            match prior_type {
                PriorType::Roi => {}
                // Negative, as is the outcome of the media less that of more media.
                PriorType::Mroi => *unit *= 1.0 - MROI_FACTOR,
                PriorType::Contribution | PriorType::Coefficient => *unit = total_outcome,
            }
        }

        let series = data.controls.iter().chain(&data.non_media_treatments).map(|c| c.name.as_str());
        let named = series.zip(controls.iter().chain(treatments.iter().map(|t| &t.values)));
        for (name, values) in named.chain(channel_names.iter().copied().zip(&media)) {
            check_variation(name, values, n_geos, !national && n_knots == n_times)?;
        }

        // Priors.
        let p = &spec.priors;
        let (paid_types, other_types) = prior_types.split_at(n_paid);
        let (organic_types, treatment_types) = other_types.split_at(n_organic);
        let all_roi = paid_types.iter().all(|t| *t == PriorType::Roi);
        for (name, given, prior_type) in
            [("roi_m", &p.roi_m, PriorType::Roi), ("mroi_m", &p.mroi_m, PriorType::Mroi)]
        {
            let has_default = data.revenue_per_kpi.is_some() || all_roi;
            if given.is_none() && !has_default && paid_types.contains(&prior_type) {
                return Err(format!(
                    "set the prior of `{name}`: without revenue per KPI, there is no default for it here"
                )
                .into());
            }
        }
        use PriorType::{Coefficient, Contribution};
        let default = Priors::default();
        let has_custom_roi_prior = p.roi_m.as_ref().is_some_and(|roi| {
            let mut by_channel = paid_types.iter().zip(roi.iter().cycle());
            by_channel.any(|(t, prior)| *t == PriorType::Roi && *prior != DEFAULT_ROI)
        });
        let default_roi = [default_roi_prior(data, &spend)];
        let roi = p.roi_m.as_deref().unwrap_or(&default_roi);
        let mroi = p.mroi_m.as_deref().unwrap_or(&[Prior::LogNormal { mu: 0.0, sigma: 0.5 }]);
        let fixed_0 = [Prior::Fixed(0.0)];
        let deviation = if national { fixed_0 } else { [Prior::Normal { mean: 0.0, sd: 1.0 }] };
        let geo_only = |prior: &'_ [Prior]| if national { fixed_0.to_vec() } else { prior.to_vec() };
        let n_sigma = if spec.unique_sigma_for_each_geo { n_geos } else { 1 };
        // Defaults for media and for frequency.
        let ec = [
            Prior::TruncatedNormal { mean: 0.8, sd: 0.8, low: 0.1, high: 10.0 },
            Prior::ShiftedLogNormal { mu: 0.7, sigma: 0.4, shift: 0.1 },
        ];
        let slope = [Prior::Fixed(1.0), Prior::LogNormal { mu: 0.7, sigma: 0.4 }];
        let mut paid: Vec<bool> = data.media().map(|m| m.frequency.is_some()).collect();
        let organic = paid.split_off(n_paid);
        let default_hill = |given: &Option<Vec<Prior>>, default: [Prior; 2], has_frequency: &[bool]| {
            let by_channel = || has_frequency.iter().map(|f| default[usize::from(*f)]).collect();
            given.clone().unwrap_or_else(by_channel)
        };
        let any = (f64::NEG_INFINITY, f64::INFINITY);
        let positive = (0.0, f64::INFINITY);
        let normal_effects: Vec<bool> = intervals
            .iter()
            .map(|i| match i.len() {
                // Without variation between geos, both kinds of effects are the same model.
                1 => national || spec.media_effects == MediaEffects::Normal,
                _ => spec.changepoint_effects == MediaEffects::Normal,
            })
            .collect();
        let effect_range = |normal: &bool| if *normal { any } else { positive };
        let effect_ranges: Vec<_> = normal_effects.iter().map(effect_range).collect();
        let changing: Vec<usize> = intervals.iter().map(Vec::len).filter(|n| *n > 1).collect();
        let paid_effects = priors_by_type(
            paid_types,
            &effect_ranges[..n_paid],
            &[
                (PriorType::Roi, "roi_m", roi, p.roi_m.is_some()),
                (PriorType::Mroi, "mroi_m", mroi, p.mroi_m.is_some()),
                (
                    Contribution,
                    "contribution_m",
                    &p.contribution_m,
                    p.contribution_m != default.contribution_m,
                ),
                (Coefficient, "beta_m", &p.beta_m, p.beta_m != default.beta_m),
            ],
        )?;
        let organic_effects = priors_by_type(
            organic_types,
            &effect_ranges[n_paid..],
            &[
                (
                    Contribution,
                    "contribution_om",
                    &p.contribution_om,
                    p.contribution_om != default.contribution_om,
                ),
                (Coefficient, "beta_om", &p.beta_om, p.beta_om != default.beta_om),
            ],
        )?;
        let treatment_effects = priors_by_type(
            treatment_types,
            &vec![any; treatments.len()],
            &[
                (
                    Contribution,
                    "contribution_n",
                    &p.contribution_n,
                    p.contribution_n != default.contribution_n,
                ),
                (Coefficient, "gamma_n", &p.gamma_n, p.gamma_n != default.gamma_n),
            ],
        )?;
        // In the order of `PARAMETERS`: priors, number of elements, allowed range.
        let blocks: [(Vec<Prior>, usize, (f64, f64)); PARAMETERS.len()] = [
            (p.knot_values.clone(), n_knots, any),
            (p.tau_g_excl_baseline.clone(), n_geos - 1, any),
            (p.sigma.clone(), n_sigma, positive),
            (p.alpha_m.clone(), n_paid, (0.0, 1.0)),
            (p.alpha_om.clone(), n_organic, (0.0, 1.0)),
            (default_hill(&p.ec_m, ec, &paid), n_paid, positive),
            (default_hill(&p.ec_om, ec, &organic), n_organic, positive),
            (default_hill(&p.slope_m, slope, &paid), n_paid, positive),
            (default_hill(&p.slope_om, slope, &organic), n_organic, positive),
            (geo_only(&p.eta_m), n_paid, positive),
            (geo_only(&p.eta_om), n_organic, positive),
            (paid_effects, n_paid, any),
            (organic_effects, n_organic, any),
            (p.gamma_c.clone(), n_controls, any),
            (geo_only(&p.xi_c), n_controls, positive),
            (deviation.to_vec(), n_paid * n_geos, any),
            (deviation.to_vec(), n_organic * n_geos, any),
            (deviation.to_vec(), n_controls * n_geos, any),
            (treatment_effects, treatments.len(), any),
            (geo_only(&p.xi_n), treatments.len(), positive),
            (deviation.to_vec(), treatments.len() * n_geos, any),
            (p.zeta_m.clone(), changing.len(), positive),
            (vec![Prior::Normal { mean: 0.0, sd: 1.0 }], changing.iter().sum(), any),
        ];
        let mut priors = vec![];
        let mut offsets = [0; PARAMETERS.len() + 1];
        for (i, (block, len, range)) in blocks.into_iter().enumerate() {
            let divisor = i == SIGMA || (EC..ETA).contains(&i);
            priors.extend(checked_priors(PARAMETERS[i], &block, len, range, divisor)?);
            offsets[i + 1] = priors.len();
        }
        let free = (0..priors.len()).filter(|&i| !matches!(priors[i], Prior::Fixed(_))).collect();
        let limit = || BaselineLimit::new(&priors[..n_knots], &knots, &outcome_scale);
        let baseline_limit = spec.positive_total_baseline.then(limit).transpose()?;

        let mut model = Model {
            fitted: None,
            data: data.clone(),
            spec: ModelSpec { knots: chosen_knots, ..spec.clone() },
            n_geos,
            n_times,
            n_media_times,
            max_lag: spec.max_lag,
            hill_before_adstock: spec.hill_before_adstock,
            normal_effects,
            intervals,
            baseline_geo,
            knots,
            decay,
            saturates,
            media,
            prior_types,
            prior_media,
            media_scale,
            controls,
            treatments,
            total_outcome,
            kpi,
            held_out: spec.holdout.as_ref().map(|h| h.mask(data)).transpose()?,
            kpi_mean,
            kpi_sd,
            outcome_scale,
            effect_unit,
            baseline_limit,
            priors,
            has_custom_roi_prior,
            free,
            offsets,
            coordinates: Coordinates::default(),
        };
        model.coordinates = Coordinates::new(&model);
        Ok(model)
    }

    /// This model with the paid media of a plan. It only knows the effect of paid channels: the rest
    /// of the outcome is unknown on dates to come. Media before the plan is left out.
    pub(crate) fn on(&self, plan: &Plan) -> Result<Model> {
        let n_times = plan.times.len();
        let nothing = vec![0.0; self.n_geos * n_times];
        let mut data = self.data.clone();
        data.times = plan.times.clone();
        data.media_times = plan.times.clone();
        data.kpi = nothing.clone();
        data.revenue_per_kpi = plan.revenue_per_kpi.clone();
        data.controls.clear();
        data.non_media_treatments.clear();
        for c in &mut data.channels {
            let planned = plan.channels.iter().find(|p| p.name == c.name);
            *c = planned.ok_or_else(|| format!("the plan lacks `{}`", c.name))?.clone();
        }
        for c in &mut data.organic_media {
            c.media = nothing.clone();
            c.frequency = c.frequency.as_ref().map(|_| nothing.clone());
        }
        let scaled =
            |(m, scale): (Media, &f64)| per_capita(&data, m.units).iter().map(|x| x / scale).collect();
        let media = data.media().zip(&self.media_scale).map(scaled).collect();
        let fitted = Some(Box::new(self.clone()));
        Ok(Model { fitted, data, n_times, n_media_times: n_times, media, ..self.clone() })
    }

    /// Number of sampled parameters.
    pub fn dim(&self) -> usize {
        self.free.len()
    }

    /// Number of parameters, including fixed ones.
    pub fn n_params(&self) -> usize {
        self.priors.len()
    }

    /// Where a parameter in [`PARAMETERS`] is in a parameter vector.
    pub fn range(&self, name: &str) -> Option<Range<usize>> {
        PARAMETERS.iter().position(|p| *p == name).map(|i| self.block(i))
    }

    fn block(&self, i: usize) -> Range<usize> {
        self.offsets[i]..self.offsets[i + 1]
    }

    pub(crate) fn is_sampled(&self, i: usize) -> bool {
        !matches!(self.priors[i], Prior::Fixed(_))
    }

    /// Prior of the ROI of paid channel `m`, if that is what its prior is about.
    pub(crate) fn roi_prior(&self, m: usize) -> Option<Prior> {
        (self.prior_types[m] == PriorType::Roi).then(|| self.priors[self.offsets[EFFECT] + m])
    }

    /// Whether the prior of non-media treatment `n` is on its coefficient.
    fn treatment_has_coefficient(&self, n: usize) -> bool {
        self.prior_types[self.media.len() + n] == PriorType::Coefficient
    }

    /// Maps the sampler's unbounded vector to a full parameter vector.
    pub fn constrain(&self, q: &[f64]) -> Vec<f64> {
        let mut theta = self.coordinates(q);
        self.to_parameters(&mut theta);
        theta
    }

    /// `q` within the support of each prior, with the fixed parameters.
    fn coordinates(&self, q: &[f64]) -> Vec<f64> {
        let mut theta: Vec<f64> =
            self.priors.iter().map(|p| if let Prior::Fixed(v) = p { *v } else { 0.0 }).collect();
        for (&i, &q) in self.free.iter().zip(q) {
            theta[i] = self.priors[i].constrain(q).0;
        }
        theta
    }

    /// Takes the gradient in the knots to the rotated ones, if the baseline has a limit. `q` is what
    /// the first one comes from. Returns the log Jacobian.
    fn limit_back(&self, theta: &[f64], q: f64, grad: &mut [f64]) -> f64 {
        let Some(limit) = &self.baseline_limit else { return 0.0 };
        // The first of the free parameters are the rotated knots, as knots are never fixed here.
        let mut d_rotated = grad[self.block(KNOTS)].to_vec();
        limit.rotate(&mut d_rotated);
        // The other parameters move the lowest value of the first one.
        add_scaled(grad, -d_rotated[0] / limit.norm, &self.total_baseline_backward(theta));
        d_rotated[0] = d_rotated[0] * q.exp() + 1.0;
        grad[self.block(KNOTS)].copy_from_slice(&d_rotated);
        q
    }

    /// With a limit on the baseline, takes the knots in `theta` for rotated ones, and rotates them
    /// back. `first` gives the first one, from what is in its place and its lowest value.
    fn place_knots(&self, theta: &mut [f64], first: impl FnOnce(&BaselineLimit, f64, f64) -> f64) {
        let Some(limit) = &self.baseline_limit else { return };
        let mut rotated = theta[self.block(KNOTS)].to_vec();
        theta[self.block(KNOTS)].fill(0.0);
        rotated[0] = first(limit, rotated[0], -self.total_baseline(theta) / limit.norm);
        limit.rotate(&mut rotated);
        theta[self.block(KNOTS)].copy_from_slice(&rotated);
    }

    /// The outcome without media, and with all treatments at their baseline.
    fn total_baseline(&self, theta: &[f64]) -> f64 {
        let center = self.kpi_mean / self.kpi_sd;
        let expected = self.expected_without_media(theta, true);
        expected.iter().zip(&self.outcome_scale).map(|(y, scale)| scale * (y + center)).sum()
    }

    /// The derivative of [`Self::total_baseline`] in all parameters but the knots.
    fn total_baseline_backward(&self, theta: &[f64]) -> Vec<f64> {
        let mut grad = vec![0.0; theta.len()];
        self.levels_backward(&self.outcome_scale, &mut grad);
        self.series_backward(theta, &self.outcome_scale, true, &mut grad);
        grad[self.block(KNOTS)].fill(0.0);
        grad
    }

    /// Parameter vectors drawn from the priors.
    pub fn sample_prior(&self, n_draws: usize, seed: u64) -> ChainDraws {
        let mut rng = StdRng::seed_from_u64(seed);
        let mut draw = || {
            let mut theta: Vec<f64> = self.priors.iter().map(|p| p.sample(&mut rng)).collect();
            self.place_knots(&mut theta, |limit, _, low| limit.prior(low).sample(&mut rng));
            theta
        };
        ChainDraws { draws: (0..n_draws).map(|_| draw()).collect(), ..Default::default() }
    }

    /// Log posterior density of the unbounded vector `q`, up to a constant.
    /// Overwrites `grad` with the gradient.
    pub fn log_density(&self, q: &[f64], grad: &mut [f64]) -> f64 {
        let mut theta = self.coordinates(q);
        let (channels, expected) = self.to_parameters(&mut theta);
        let mut d_theta = vec![0.0; theta.len()];
        let mut lp = self.posterior(&theta, &channels, expected, &mut d_theta, Some(q));
        lp += self.controls_back(&theta, &mut d_theta);
        for ((&i, &q), g) in self.free.iter().zip(q).zip(grad) {
            let (_, dx, ln_dx, d_ln_dx) = self.priors[i].constrain(q);
            lp += ln_dx;
            *g = d_theta[i] * dx + d_ln_dx;
        }
        lp
    }

    /// Log posterior density of a full parameter vector, up to a constant.
    /// Overwrites `grad` with the gradient, which is only meaningful for
    /// parameters that are not fixed.
    pub fn log_posterior(&self, theta: &[f64], grad: &mut [f64]) -> f64 {
        let channels = self.channels(theta);
        let expected = self.expected(theta, &channels);
        self.posterior(theta, &channels, expected, grad, None)
    }

    fn channels(&self, theta: &[f64]) -> Vec<ChannelPass> {
        (0..self.media.len()).map(|m| self.channel_forward(m, theta)).collect()
    }

    /// The scaled KPI, `[geo][time]`.
    fn expected(&self, theta: &[f64], channels: &[ChannelPass]) -> Vec<f64> {
        let mut expected = self.expected_without_media(theta, false);
        for (m, c) in channels.iter().enumerate() {
            for ((_, times), beta) in self.cells(m).zip(&c.beta) {
                add_scaled(&mut expected[times.clone()], *beta, &c.transformed.output[times]);
            }
        }
        expected
    }

    /// The log posterior given the forward pass. With `q`, the gradient is in the coordinates of
    /// the intercepts and geo effects, and the Jacobian of a limit on the baseline is added.
    fn posterior(
        &self,
        theta: &[f64],
        channels: &[ChannelPass],
        expected: Vec<f64>,
        grad: &mut [f64],
        q: Option<&[f64]>,
    ) -> f64 {
        let (n_geos, n_times) = (self.n_geos, self.n_times);
        let mut lp = 0.0;
        for ((g, prior), x) in grad.iter_mut().zip(&self.priors).zip(theta) {
            let (l, d) = prior.log_density(*x);
            lp += l;
            *g = d;
        }
        if let Some(limit) = &self.baseline_limit {
            // What the limit leaves of the prior depends on the other parameters.
            let above = self.total_baseline(theta) / limit.norm;
            let low = dot(&limit.direction, &theta[self.block(KNOTS)]) - above;
            let (ln_left, hazard) = ln_normal_tail(low / limit.sd);
            lp -= ln_left;
            add_scaled(grad, -hazard / (limit.sd * limit.norm), &self.total_baseline_backward(theta));
        }

        // Likelihood. `d` is its derivative in the expected KPI.
        let mut d = expected;
        for g in 0..n_geos {
            let s = self.offsets[SIGMA] + if self.block(SIGMA).len() > 1 { g } else { 0 };
            let precision = theta[s].powi(-2);
            let d = &mut d[g * n_times..][..n_times];
            d.iter_mut().zip(&self.kpi[g * n_times..]).for_each(|(d, y)| *d = y - *d);
            let mut n = n_times as f64;
            if let Some(held_out) = &self.held_out {
                for (d, _) in d.iter_mut().zip(&held_out[g * n_times..]).filter(|(_, held_out)| **held_out) {
                    *d = 0.0;
                    n -= 1.0;
                }
            }
            let squares = dot(d, d);
            d.iter_mut().for_each(|d| *d *= precision);
            lp -= 0.5 * squares * precision + n * theta[s].ln();
            grad[s] += (squares * precision - n) / theta[s];
        }

        // Backward pass.
        self.levels_backward(&d, grad);
        if let Some(q) = q {
            lp += self.limit_back(theta, q[0], grad);
            self.levels_back(&mut d, grad);
        }
        self.series_backward(theta, &d, false, grad);
        for (m, c) in channels.iter().enumerate() {
            self.channel_backward(m, theta, c, &d, grad);
        }
        lp
    }

    /// Adds the intercepts' and geo effects' part of [`Self::expected_without_media`] to the
    /// gradient, given the derivative `d` in it.
    fn levels_backward(&self, d: &[f64], grad: &mut [f64]) {
        let (n_geos, n_times) = (self.n_geos, self.n_times);
        let mut d_mu = vec![0.0; n_times];
        for g in 0..n_geos {
            let d_g = &d[g * n_times..][..n_times];
            add_scaled(&mut d_mu, 1.0, d_g);
            if let Some(i) = self.tau_index(g) {
                grad[self.offsets[TAU] + i] += sum(d_g);
            }
        }
        for (k, d) in self.knots.iter().zip(&d_mu) {
            grad[self.offsets[KNOTS] + k.left] += k.left_weight * d;
            grad[self.offsets[KNOTS] + k.right] += (1.0 - k.left_weight) * d;
        }
    }

    /// As [`Self::levels_backward`], but for the controls and non-media treatments.
    fn series_backward(&self, theta: &[f64], d: &[f64], at_baseline: bool, grad: &mut [f64]) {
        let (n_geos, n_times) = (self.n_geos, self.n_times);
        for (c, control) in self.controls.iter().enumerate() {
            for g in 0..n_geos {
                let dev = self.offsets[GAMMA_DEV] + c * n_geos + g;
                let d_gamma = dot(&d[g * n_times..][..n_times], &control[g * n_times..]);
                grad[self.offsets[GAMMA] + c] += d_gamma;
                grad[self.offsets[XI] + c] += d_gamma * theta[dev];
                grad[dev] += d_gamma * theta[self.offsets[XI] + c];
            }
        }
        for (n, treatment) in self.treatments.iter().enumerate() {
            let xi = theta[self.offsets[TREATMENT_XI] + n];
            let d_gamma: Vec<f64> = (0..n_geos)
                .map(|g| {
                    let d_g = &d[g * n_times..][..n_times];
                    if at_baseline {
                        sum(d_g) * treatment.baseline
                    } else {
                        dot(d_g, &treatment.values[g * n_times..])
                    }
                })
                .collect();
            let total: f64 = d_gamma.iter().sum();
            // Only a contribution makes the mean depend on the rest.
            let d_mean = if self.treatment_has_coefficient(n) {
                grad[self.offsets[TREATMENT] + n] += total;
                0.0
            } else {
                let d_mean = total / treatment.unit_outcome.iter().sum::<f64>();
                grad[self.offsets[TREATMENT] + n] += d_mean * self.total_outcome;
                d_mean
            };
            for (g, d_gamma) in d_gamma.iter().enumerate() {
                let dev = self.offsets[TREATMENT_DEV] + n * n_geos + g;
                let d_effect = d_gamma - d_mean * treatment.unit_outcome[g];
                grad[self.offsets[TREATMENT_XI] + n] += d_effect * theta[dev];
                grad[dev] += d_effect * xi;
            }
        }
    }

    /// The scaled KPI from the intercepts, controls and non-media treatments, `[geo][time]`.
    /// The treatments are as in the data, or all at their baseline.
    pub(crate) fn expected_without_media(&self, theta: &[f64], at_baseline: bool) -> Vec<f64> {
        let (n_geos, n_times) = (self.n_geos, self.n_times);
        let tau = &theta[self.block(TAU)];
        let mu = self.intercepts(&theta[self.block(KNOTS)]);
        let mut expected = Vec::with_capacity(n_geos * n_times);
        for g in 0..n_geos {
            let tau_g = self.tau_index(g).map_or(0.0, |i| tau[i]);
            expected.extend(mu.iter().map(|m| m + tau_g));
        }
        for (c, control) in self.controls.iter().enumerate() {
            for g in 0..n_geos {
                let gamma = theta[self.offsets[GAMMA] + c]
                    + theta[self.offsets[XI] + c] * theta[self.offsets[GAMMA_DEV] + c * n_geos + g];
                add_scaled(&mut expected[g * n_times..][..n_times], gamma, &control[g * n_times..]);
            }
        }
        for (n, treatment) in self.treatments.iter().enumerate() {
            let coefficients = self.treatment_coefficients(n, theta);
            for (g, (out, gamma)) in expected.chunks_mut(n_times).zip(coefficients).enumerate() {
                if at_baseline {
                    out.iter_mut().for_each(|o| *o += gamma * treatment.baseline);
                } else {
                    add_scaled(out, gamma, &treatment.values[g * n_times..]);
                }
            }
        }
        expected
    }

    /// Of each time period.
    fn intercepts(&self, knot_values: &[f64]) -> Vec<f64> {
        self.knots
            .iter()
            .map(|k| k.left_weight * knot_values[k.left] + (1.0 - k.left_weight) * knot_values[k.right])
            .collect()
    }

    /// By geo. As for media with normal effects, the contribution fixes their mean.
    fn treatment_coefficients(&self, n: usize, theta: &[f64]) -> Vec<f64> {
        let unit_outcome = &self.treatments[n].unit_outcome;
        let xi = theta[self.offsets[TREATMENT_XI] + n];
        let dev = &theta[self.offsets[TREATMENT_DEV] + n * self.n_geos..][..self.n_geos];
        let effect = theta[self.offsets[TREATMENT] + n];
        let mean = if self.treatment_has_coefficient(n) {
            effect
        } else {
            (effect * self.total_outcome - xi * dot(unit_outcome, dev)) / unit_outcome.iter().sum::<f64>()
        };
        dev.iter().map(|z| mean + xi * z).collect()
    }

    /// What non-media treatment `n` adds to the outcome over its baseline, given the outcome
    /// per unit of the scaled KPI, `[geo][time]`.
    pub(crate) fn treatment_outcome(&self, n: usize, theta: &[f64], weights: &[f64]) -> f64 {
        let unit_outcome = self.treatments[n].outcome_by_geo(weights, self.n_times);
        dot(&unit_outcome, &self.treatment_coefficients(n, theta))
    }

    fn tau_index(&self, geo: usize) -> Option<usize> {
        (geo != self.baseline_geo).then(|| geo - usize::from(geo > self.baseline_geo))
    }

    /// Whether Hill comes before adstock for channel `m`.
    pub(crate) fn hill_first(&self, m: usize) -> bool {
        self.hill_before_adstock || self.frequency(m).is_some()
    }

    pub(crate) fn frequency(&self, m: usize) -> Option<&[f64]> {
        self.data.media().nth(m)?.frequency
    }

    /// Adstock and Hill of channel `m`, in its order, for media and frequency
    /// `[geo][media_time]`.
    pub(crate) fn transform(
        &self,
        m: usize,
        theta: &[f64],
        media: &[f64],
        frequency: Option<&[f64]>,
    ) -> Transformed {
        let (n_geos, n_times) = (self.n_geos, self.n_times);
        let (ec, slope) = (theta[self.offsets[EC] + m], theta[self.offsets[SLOPE] + m]);
        let (weights, d_weights) = self.decay_weights(m, theta, self.n_media_times);
        let adstocked = |media: &[f64]| -> Vec<f64> {
            let mut out = vec![0.0; n_geos * n_times];
            for (media, out) in media.chunks(self.n_media_times).zip(out.chunks_mut(n_times)) {
                adstock(media, &weights, out);
            }
            out
        };
        let saturated = |xs: &[f64]| -> Vec<f64> {
            if self.saturates[m] { hill_all(xs, ec, slope) } else { xs.to_vec() }
        };
        let (intermediate, output) = if self.hill_first(m) {
            let mut x = saturated(frequency.unwrap_or(media));
            if frequency.is_some() {
                x.iter_mut().zip(media).for_each(|(x, reach)| *x *= reach);
            }
            let out = adstocked(&x);
            (x, out)
        } else {
            let x = adstocked(media);
            let out = saturated(&x);
            (x, out)
        };
        Transformed { weights, d_weights, intermediate, output }
    }

    /// Adstock weights of channel `m` for a series of `n_dates`, and their derivatives in alpha.
    pub(crate) fn decay_weights(&self, m: usize, theta: &[f64], n_dates: usize) -> (Vec<f64>, Vec<f64>) {
        decay_weights(self.decay[m], theta[self.offsets[ALPHA] + m], (self.max_lag + 1).min(n_dates))
    }

    pub(crate) fn saturates(&self, m: usize) -> bool {
        self.saturates[m]
    }

    /// `(ec, slope)` of channel `m`, or `None` if its effect is linear.
    pub(crate) fn hill_parameters(&self, m: usize, theta: &[f64]) -> Option<(f64, f64)> {
        self.saturates[m].then(|| (theta[self.offsets[EC] + m], theta[self.offsets[SLOPE] + m]))
    }

    /// The parts of `[geo][time]` in which channel `m` has one coefficient: each geo, by interval.
    /// With each, its geo.
    fn cells(&self, m: usize) -> impl Iterator<Item = (usize, Range<usize>)> {
        let (intervals, n_times) = (&self.intervals[m], self.n_times);
        (0..self.n_geos)
            .flat_map(move |g| intervals.iter().map(move |t| (g, g * n_times + t.start..g * n_times + t.end)))
    }

    /// Positions of the first `varphi_m` of channel `m` and of its `zeta_m`, if it has any.
    fn changes(&self, m: usize) -> Option<(usize, usize)> {
        let before = self.intervals[..m].iter().map(Vec::len).filter(|n| *n > 1);
        let (count, total) = before.fold((0, 0), |(count, total), n| (count + 1, total + n));
        let changes = self.intervals[m].len() > 1;
        changes.then(|| (self.offsets[VARPHI] + total, self.offsets[ZETA] + count))
    }

    pub(crate) fn has_changepoints(&self) -> bool {
        self.intervals.iter().any(|i| i.len() > 1)
    }

    /// `beta` of a [`ChannelPass`] for each `[geo][time]`: that of the time itself, or of the time
    /// `of` for all.
    pub(crate) fn coefficients(&self, m: usize, beta: &[f64], of: Option<usize>) -> Vec<f64> {
        let intervals = &self.intervals[m];
        // A plan may have more dates than the fitted model, whose dates these are.
        let last = intervals.len() - 1;
        let interval = |t: usize| intervals.partition_point(|i| i.end <= of.unwrap_or(t)).min(last);
        let by_time: Vec<usize> = (0..self.n_times).map(interval).collect();
        beta.chunks(intervals.len()).flat_map(|beta| by_time.iter().map(|k| beta[*k])).collect()
    }

    pub(crate) fn channel_forward(&self, m: usize, theta: &[f64]) -> ChannelPass {
        let n_geos = self.n_geos;
        let at = |block: usize| theta[self.offsets[block] + m];
        let transform = |media: &Vec<f64>| self.transform(m, theta, media, self.frequency(m));
        let transformed = transform(&self.media[m]);
        if let Some(fitted) = &self.fitted {
            return ChannelPass { transformed, ..fitted.channel_forward(m, theta) };
        }
        let eta = at(ETA);
        let dev = &theta[self.offsets[BETA_DEV] + m * n_geos..][..n_geos];
        let varphi = self.changes(m).map_or(vec![0.0], |(first, zeta)| {
            theta[first..][..self.intervals[m].len()].iter().map(|z| theta[zeta] * z).collect()
        });
        // Around the mean coefficient, by cell.
        let effects = dev.iter().flat_map(|z| varphi.iter().map(move |change| eta * z + change));
        if self.prior_types[m] == PriorType::Coefficient {
            let effects = effects.map(|e| at(EFFECT) + e);
            let beta =
                if self.normal_effects[m] { effects.collect() } else { effects.map(f64::exp).collect() };
            return ChannelPass { transformed, compared: None, unit_outcome: vec![], beta };
        }

        // The ROI or contribution fixes the total incremental outcome, which sets the coefficients.
        let compared = self.prior_media[m].as_ref().map(transform);
        let outcome = at(EFFECT) * self.effect_unit[m];
        let by_cell = |t: &Transformed| -> Vec<f64> {
            self.cells(m).map(|(_, i)| dot(&t.output[i.clone()], &self.outcome_scale[i])).collect()
        };
        let mut unit_outcome = by_cell(&transformed);
        if let Some(t) = &compared {
            add_scaled(&mut unit_outcome, -1.0, &by_cell(t));
        }
        let beta = if self.normal_effects[m] {
            let effects: Vec<f64> = effects.collect();
            let mean = (outcome - dot(&unit_outcome, &effects)) / unit_outcome.iter().sum::<f64>();
            effects.iter().map(|e| mean + e).collect()
        } else {
            let effects: Vec<f64> = effects.map(f64::exp).collect();
            let scale = outcome / dot(&unit_outcome, &effects);
            effects.iter().map(|e| scale * e).collect()
        };
        ChannelPass { transformed, compared, unit_outcome, beta }
    }

    /// Adds the channel's part of the gradient, given the derivative `d` of the
    /// log density in the expected KPI.
    fn channel_backward(&self, m: usize, theta: &[f64], c: &ChannelPass, d: &[f64], grad: &mut [f64]) {
        let n_geos = self.n_geos;
        let (roi, eta) = (theta[self.offsets[EFFECT] + m], theta[self.offsets[ETA] + m]);
        let dev = &theta[self.offsets[BETA_DEV] + m * n_geos..][..n_geos];
        let d_beta: Vec<f64> =
            self.cells(m).map(|(_, i)| dot(&d[i.clone()], &c.transformed.output[i])).collect();

        // Through the coefficients, to ROI, the effects around the mean and the unit outcomes.
        let mut d_unit = vec![0.0; d_beta.len()];
        let mut d_effects = vec![0.0; d_beta.len()];
        if self.prior_types[m] == PriorType::Coefficient {
            for (k, d_effect) in d_effects.iter_mut().enumerate() {
                *d_effect = if self.normal_effects[m] { d_beta[k] } else { d_beta[k] * c.beta[k] };
            }
            grad[self.offsets[EFFECT] + m] += d_effects.iter().sum::<f64>();
        } else if self.normal_effects[m] {
            let total: f64 = c.unit_outcome.iter().sum();
            let d_mean = d_beta.iter().sum::<f64>() / total;
            grad[self.offsets[EFFECT] + m] += d_mean * self.effect_unit[m];
            for k in 0..d_beta.len() {
                // With the shared mean's response.
                d_effects[k] = d_beta[k] - d_mean * c.unit_outcome[k];
                d_unit[k] = -d_mean * c.beta[k];
            }
        } else {
            // beta = roi * effect_unit * e / sum(unit * e) with e = exp(effect)
            let outcome = roi * self.effect_unit[m];
            let d_log_scale = dot(&d_beta, &c.beta);
            grad[self.offsets[EFFECT] + m] += d_log_scale / roi;
            for k in 0..d_beta.len() {
                let per_outcome = d_log_scale * c.beta[k] / outcome;
                d_effects[k] = d_beta[k] * c.beta[k] - per_outcome * c.unit_outcome[k];
                d_unit[k] = -per_outcome;
            }
        }
        let (n_intervals, changes) = (self.intervals[m].len(), self.changes(m));
        for (k, ((g, _), d_effect)) in self.cells(m).zip(&d_effects).enumerate() {
            grad[self.offsets[ETA] + m] += d_effect * dev[g];
            grad[self.offsets[BETA_DEV] + m * n_geos + g] += d_effect * eta;
            if let Some((first, zeta)) = changes {
                let varphi = first + k % n_intervals;
                grad[zeta] += d_effect * theta[varphi];
                grad[varphi] += d_effect * theta[zeta];
            }
        }

        // To the transformed media, then back through Hill and adstock.
        let mut d_media = Vec::with_capacity(d.len());
        for ((_, i), (beta, d_unit)) in self.cells(m).zip(c.beta.iter().zip(&d_unit)) {
            let scale = &self.outcome_scale[i.clone()];
            d_media.extend(d[i].iter().zip(scale).map(|(d, s)| d * beta + d_unit * s));
        }
        self.transform_backward(m, theta, &self.media[m], &c.transformed, d_media, grad);
        if let (Some(media), Some(transformed)) = (&self.prior_media[m], &c.compared) {
            let scale = self.cells(m).map(|(_, i)| &self.outcome_scale[i]).zip(&d_unit);
            let d_media = scale.flat_map(|(scale, d_unit)| scale.iter().map(move |s| -d_unit * s)).collect();
            self.transform_backward(m, theta, media, transformed, d_media, grad);
        }
    }

    /// Adds to the gradient what the parameters of [`Model::transform`] do through its output,
    /// given the derivative `d_media` in the output.
    fn transform_backward(
        &self,
        m: usize,
        theta: &[f64],
        media: &[f64],
        transformed: &Transformed,
        mut d_media: Vec<f64>,
        grad: &mut [f64],
    ) {
        let n_times = self.n_times;
        let (ec, slope) = (theta[self.offsets[EC] + m], theta[self.offsets[SLOPE] + m]);
        let slope_is_free = !matches!(self.priors[self.offsets[SLOPE] + m], Prior::Fixed(_));
        let mut d_hill = |xs: &[f64], d_out: &mut [f64]| {
            if !self.saturates[m] {
                return;
            }
            grad[self.offsets[SLOPE] + m] += hill_back(xs, ec, slope, slope_is_free, d_out);
            // Hill depends on `x / ec` alone.
            grad[self.offsets[EC] + m] -= dot(d_out, xs) / ec;
        };
        let mut d_weights = vec![0.0; transformed.weights.len()];
        if self.hill_first(m) {
            let mut d_saturated = vec![0.0; transformed.intermediate.len()];
            for ((x, d_media), d_saturated) in transformed
                .intermediate
                .chunks(self.n_media_times)
                .zip(d_media.chunks(n_times))
                .zip(d_saturated.chunks_mut(self.n_media_times))
            {
                adstock_back(x, &transformed.weights, d_media, &mut d_weights, Some(d_saturated));
            }
            if let Some(frequency) = self.frequency(m) {
                d_saturated.iter_mut().zip(media).for_each(|(d, reach)| *d *= reach);
                d_hill(frequency, &mut d_saturated);
            } else {
                d_hill(media, &mut d_saturated);
            }
        } else {
            d_hill(&transformed.intermediate, &mut d_media);
            for (media, d_media) in media.chunks(self.n_media_times).zip(d_media.chunks(n_times)) {
                adstock_back(media, &transformed.weights, d_media, &mut d_weights, None);
            }
        }
        grad[self.offsets[ALPHA] + m] += dot(&d_weights, &transformed.d_weights);
    }
}

/// A non-media treatment, standardized.
#[derive(Debug, Clone)]
struct Treatment {
    /// `[geo][time]`
    values: Vec<f64>,
    baseline: f64,
    /// Outcome over the baseline per unit of coefficient, by geo.
    unit_outcome: Vec<f64>,
}

impl Treatment {
    fn outcome_by_geo(&self, weights: &[f64], n_times: usize) -> Vec<f64> {
        let geos = self.values.chunks(n_times).zip(weights.chunks(n_times));
        geos.map(|(x, w)| x.iter().zip(w).map(|(x, w)| (x - self.baseline) * w).sum()).collect()
    }
}

pub(crate) struct Transformed {
    weights: Vec<f64>,
    d_weights: Vec<f64>,
    /// The input of the second transformation.
    pub intermediate: Vec<f64>,
    /// `[geo][time]`
    pub output: Vec<f64>,
}

/// What the backward pass of a channel needs from its forward pass.
pub(crate) struct ChannelPass {
    pub transformed: Transformed,
    /// Of `Model::prior_media`.
    compared: Option<Transformed>,
    /// Outcome per unit of coefficient that the prior is about, as `beta`: that of all media, or its
    /// difference from `compared`. Empty for a prior on the coefficient.
    unit_outcome: Vec<f64>,
    /// `[geo][interval]`, of [`Model::cells`].
    pub beta: Vec<f64>,
}

fn add_scaled(out: &mut [f64], scale: f64, x: &[f64]) {
    out.iter_mut().zip(x).for_each(|(o, x)| *o += scale * x);
}

fn per_capita(data: &InputData, values: &[f64]) -> Vec<f64> {
    let n = values.len() / data.geos.len();
    values.iter().enumerate().map(|(i, v)| v / data.population[i / n]).collect()
}

/// Media per capita divided by its median where there is any, and that median.
pub(crate) fn scale_media(data: &InputData, units: &[f64]) -> (Vec<f64>, f64) {
    let mut scaled = per_capita(data, units);
    let used: Vec<f64> = scaled.iter().copied().filter(|v| *v != 0.0).collect();
    let median = if used.is_empty() { 1.0 } else { median(used) };
    scaled.iter_mut().for_each(|v| *v /= median);
    (scaled, median)
}

/// Standardized, with the mean and standard deviation before. Those in `by_population` are
/// divided by population first.
pub(crate) fn scale_series(
    data: &InputData,
    series: &[Series],
    by_population: &[String],
) -> Result<Vec<(Vec<f64>, f64, f64)>> {
    if let Some(name) = by_population.iter().find(|n| series.iter().all(|c| c.name != **n)) {
        return Err(format!("no variable of this kind named `{name}` to scale by population").into());
    }
    let scale = |c: &Series| {
        let scaled = by_population.contains(&c.name).then(|| per_capita(data, &c.values));
        standardize(scaled.unwrap_or_else(|| c.values.clone()))
    };
    Ok(series.iter().map(scale).collect())
}

/// By paid channel, whether its ROI prior is about each media date. `None` if it is about all.
fn calibrated_dates(data: &InputData, periods: &[CalibrationPeriod]) -> Result<Vec<Option<Vec<bool>>>> {
    let channels: Vec<String> = data.channels.iter().map(|c| c.name.clone()).collect();
    let named = periods.iter().map(|p| (&p.channels, &p.start, &p.end));
    let mask = by_period("the ROI calibration", named, &channels, &data.media_times)?;
    let some_only = |dates: &[bool]| dates.contains(&true) && dates.contains(&false);
    Ok(mask.chunks(data.media_times.len()).map(|dates| some_only(dates).then(|| dates.to_vec())).collect())
}

/// By channel, the times between its changepoints.
fn intervals(
    data: &InputData,
    changepoints: &BTreeMap<String, Vec<String>>,
    knots: &[usize],
) -> Result<Vec<Vec<Range<usize>>>> {
    if let Some(name) = changepoints.keys().find(|n| data.channels.iter().all(|c| c.name != **n)) {
        return Err(format!("no paid channel named `{name}` for its changepoints").into());
    }
    let n_times = data.times.len();
    let mut seen = vec![];
    let mut of = |channel: Media| -> Result<Vec<Range<usize>>> {
        let mut starts = vec![0];
        if let Some(dates) = changepoints.get(channel.name) {
            for date in dates {
                let start = data.times.iter().position(|t| t == date);
                starts.push(start.ok_or_else(|| format!("no KPI on `{date}`, a changepoint"))?);
            }
            starts.sort_unstable();
            if dates.is_empty() || dates.len() == n_times - 1 || starts.windows(2).any(|w| w[0] == w[1]) {
                return Err(format!(
                    "the changepoints of `{}` must be different dates after the first one, and not all of them",
                    channel.name
                )
                .into());
            }
            for start in &starts[1..] {
                if data.is_national() && (seen.contains(start) || knots.len() > 1 && knots.contains(start)) {
                    return Err(format!(
                        "the changepoint on {} is on a knot or that of another channel, \
                         which a national model cannot tell apart",
                        data.times[*start]
                    )
                    .into());
                }
                seen.push(*start);
            }
        }
        starts.push(n_times);
        Ok(starts.windows(2).map(|w| w[0]..w[1]).collect())
    };
    data.media().map(&mut of).collect()
}

fn scale_treatments(data: &InputData, spec: &ModelSpec, outcome_scale: &[f64]) -> Result<Vec<Treatment>> {
    let all = &data.non_media_treatments;
    if let Some(name) = spec.treatment_baselines.keys().find(|n| all.iter().all(|t| t.name != **n)) {
        return Err(format!("no non-media treatment named `{name}`").into());
    }
    let scaled = scale_series(data, all, &spec.population_scaled_treatments)?;
    let treatment = |(t, (values, mean, sd)): (&Series, (Vec<f64>, f64, f64))| {
        let baseline = match spec.treatment_baselines.get(&t.name).unwrap_or(&TreatmentBaseline::Min) {
            TreatmentBaseline::Min => values.iter().copied().fold(f64::INFINITY, f64::min),
            TreatmentBaseline::Max => values.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            TreatmentBaseline::Value(v) => (v - mean) / sd,
        };
        let mut out = Treatment { values, baseline, unit_outcome: vec![] };
        out.unit_outcome = out.outcome_by_geo(outcome_scale, data.times.len());
        out
    };
    Ok(all.iter().zip(scaled).map(treatment).collect())
}

/// The scaled KPI, and the mean and standard deviation of the KPI per capita.
pub(crate) fn scale_kpi(data: &InputData) -> (Vec<f64>, f64, f64) {
    standardize(per_capita(data, &data.kpi))
}

fn median(mut x: Vec<f64>) -> f64 {
    x.sort_by(f64::total_cmp);
    let mid = x.len() / 2;
    if x.len() % 2 == 1 { x[mid] } else { (x[mid - 1] + x[mid]) / 2.0 }
}

fn sd(x: &[f64]) -> f64 {
    let m = mean(x);
    (x.iter().map(|v| (v - m) * (v - m)).sum::<f64>() / x.len() as f64).sqrt()
}

/// Returns the values with mean 0 and standard deviation 1, and the original mean and
/// standard deviation.
fn standardize(mut x: Vec<f64>) -> (Vec<f64>, f64, f64) {
    let (m, sd) = (mean(&x), sd(&x));
    x.iter_mut().for_each(|v| *v = if sd == 0.0 { 0.0 } else { (*v - m) / sd });
    (x, m, sd)
}

/// Rejects variables that the geo or time effects would absorb.
fn check_variation(name: &str, values: &[f64], n_geos: usize, knot_per_time: bool) -> Result<()> {
    const MIN_SD: f64 = 1e-4;
    let n = values.len() / n_geos;
    if values.chunks(n).all(|geo| sd(geo) < MIN_SD) {
        return Err(format!("`{name}` does not vary over time; drop it").into());
    }
    let across_geos = |t: usize| sd(&values.iter().skip(t).step_by(n).copied().collect::<Vec<_>>());
    if knot_per_time && (0..n).all(|t| across_geos(t) < MIN_SD) {
        return Err(format!("`{name}` does not vary across geos; use fewer knots or drop it").into());
    }
    Ok(())
}

/// `priors` for each of `n` elements.
fn checked_priors(
    name: &str,
    priors: &[Prior],
    n: usize,
    (low, high): (f64, f64),
    is_divisor: bool,
) -> Result<Vec<Prior>> {
    if n > 0 && priors.len() != 1 && priors.len() != n {
        return Err(format!("{} priors for `{name}`, expected 1 or {n}", priors.len()).into());
    }
    for prior in priors {
        let (a, b) = prior.support();
        let zero = is_divisor && *prior == Prior::Fixed(0.0);
        if !prior.is_valid() || a < low || b > high || zero {
            return Err(format!("the prior of `{name}` is invalid or outside its range: {prior:?}").into());
        }
    }
    Ok(priors.iter().copied().cycle().take(n).collect())
}

/// For each element, the prior that is for its type. `ranges` are not for coefficients.
/// The last value of `priors` is whether they were set.
fn priors_by_type(
    types: &[PriorType],
    ranges: &[(f64, f64)],
    priors: &[(PriorType, &str, &[Prior], bool)],
) -> Result<Vec<Prior>> {
    if let Some((_, name, ..)) = priors.iter().find(|p| p.3 && !types.is_empty() && !types.contains(&p.0)) {
        return Err(format!(
            "`{name}` is set, but the prior types do not use it: change them, or leave it out"
        )
        .into());
    }
    let of = |(i, t): (usize, &PriorType)| {
        let of_type = priors.iter().find(|p| p.0 == *t);
        let (_, name, priors, _) =
            of_type.ok_or("`roi` and `mroi` priors are only for paid channels, which have spend")?;
        let any = (f64::NEG_INFINITY, f64::INFINITY);
        let range = if *t == PriorType::Coefficient { any } else { ranges[i] };
        // With log-normal effects, the gradient divides by the others.
        Ok(checked_priors(name, priors, types.len(), range, range.0 == 0.0)?[i])
    };
    types.iter().enumerate().map(of).collect()
}

fn default_roi_prior(data: &InputData, spend: &[f64]) -> Prior {
    if data.revenue_per_kpi.is_some() {
        return DEFAULT_ROI;
    }
    let kpi: f64 = data.kpi.iter().sum();
    let mean = 0.4 * kpi / spend.iter().sum::<f64>();
    let sd = 0.2 * kpi / dot(spend, spend).sqrt();
    let variance = (sd * sd / (mean * mean)).ln_1p();
    Prior::LogNormal { mu: mean.ln() - variance / 2.0, sigma: variance.sqrt() }
}
