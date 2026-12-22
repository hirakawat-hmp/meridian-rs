//! Checks of the data before the fit, with the methods and thresholds of Meridian.

use serde::Serialize;

use crate::Result;
use crate::analysis::{Analyzer, Scope};
use crate::data::{InputData, mean};
use crate::model::{Model, ModelSpec, scale_kpi, scale_media, scale_series};
use crate::transform::dot;

const MAX_CORRELATION: f64 = 0.999;
const MAX_VIF: f64 = 1000.0;
/// Below this, a scaled variable counts as constant.
const MIN_SD: f64 = 1e-4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Look at it before the fit.
    Review,
    /// The model cannot be fitted to this data.
    Fail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    KpiVariability,
    Correlation,
    Multicollinearity,
    Variability,
    Outliers,
    /// Spend without media, or media without spend.
    SpendWithoutMedia,
    CostOutliers,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub check: Check,
    pub severity: Severity,
    /// The variables and geos concerned.
    pub message: String,
}

/// A statistic of one geo, or of all the data if `geo` is `None`.
#[derive(Debug, Clone, Serialize)]
pub struct Part<T> {
    pub geo: Option<String>,
    pub value: T,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Kpi,
    /// A control, a non-media treatment, or the impressions of a channel.
    Input,
    Reach,
    Frequency,
}

/// Variation over time of a scaled variable in one geo.
#[derive(Debug, Clone, Serialize)]
pub struct Variability {
    pub variable: String,
    pub kind: Kind,
    pub geo: String,
    pub sd: f64,
    /// NaN if fewer than two values are left.
    pub sd_without_outliers: f64,
    /// Date and value.
    pub outliers: Vec<(String, f64)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CostPerUnit {
    pub channel: String,
    pub geo: String,
    /// By date. `None` without media.
    pub cost: Vec<Option<f64>>,
    /// Dates with either spend or media alone.
    pub inconsistent: Vec<String>,
    /// Date and cost.
    pub outliers: Vec<(String, f64)>,
}

/// NaN for a constant variable.
#[derive(Debug, Clone, Serialize)]
pub struct GeoStatistics {
    pub variable: String,
    /// Adjusted R² of a regression on geo. Near 1, the variable hardly varies over time.
    pub r_squared_geo: f64,
    /// Adjusted R² of a regression on time. Near 1, the variable hardly varies between
    /// geos, which calls for fewer knots.
    pub r_squared_time: f64,
    /// Spearman correlation with population. High in a control: scale it by population.
    /// High in media: it may have been scaled by population before.
    pub population_correlation: f64,
    /// The same for media before scaling (reach, if there is a frequency). Expected to be
    /// positive.
    pub raw_population_correlation: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Eda {
    pub findings: Vec<Finding>,
    /// Channels, as impressions, then controls and non-media treatments.
    pub variables: Vec<String>,
    /// Between `variables`. NaN for a constant variable.
    pub correlation: Vec<Part<Vec<Vec<f64>>>>,
    /// Variance inflation factors of `variables`. NaN for a constant variable.
    pub vif: Vec<Part<Vec<f64>>>,
    /// Standard deviation of the scaled KPI.
    pub kpi_sd: f64,
    pub variability: Vec<Variability>,
    pub cost_per_unit: Vec<CostPerUnit>,
    /// Empty for national data.
    pub geo_statistics: Vec<GeoStatistics>,
    pub n_data_points: usize,
    pub n_parameters: usize,
    /// Their dates.
    pub knots: Vec<String>,
}

/// Runs all checks that need no model. For the national view of geo data, pass
/// [`InputData::aggregate_geos`].
pub fn explore(data: &InputData, spec: &ModelSpec) -> Result<Eda> {
    data.validate()?;
    let (n_geos, n_times, n_media_times) = (data.geos.len(), data.times.len(), data.media_times.len());
    let national = data.is_national();
    // The dates with a KPI.
    let recent = |values: &[f64]| -> Vec<f64> {
        values.chunks(n_media_times).flat_map(|geo| &geo[n_media_times - n_times..]).copied().collect()
    };
    let mut names: Vec<String> = vec![];
    let mut inputs = vec![];
    let mut units = vec![];
    let mut variability = vec![];
    let mut describe = |name: &str, kind: Kind, values: &[f64]| {
        for (geo, values) in data.geos.iter().zip(values.chunks(n_times)) {
            let (low, high) = outlier_bounds(values);
            let usual: Vec<f64> = values.iter().copied().filter(|v| (low..=high).contains(v)).collect();
            variability.push(Variability {
                variable: name.into(),
                kind,
                geo: geo.clone(),
                sd: sample_sd(values),
                sd_without_outliers: sample_sd(&usual),
                outliers: outliers(&data.times, values),
            });
        }
    };
    let (kpi, ..) = scale_kpi(data);
    describe("KPI", Kind::Kpi, &kpi);
    for m in data.media() {
        names.push(m.name.into());
        let (scaled, _) = scale_media(data, m.units);
        let mut raw = recent(m.units);
        if let Some(frequency) = m.frequency {
            let frequency = recent(frequency);
            describe(m.name, Kind::Reach, &recent(&scaled));
            describe(m.name, Kind::Frequency, &frequency);
            raw.iter_mut().zip(&frequency).for_each(|(x, f)| *x *= f);
            inputs.push(scale_media(data, &raw).0);
        } else {
            inputs.push(recent(&scaled));
        }
        units.push(raw);
    }
    for (series, by_population) in [
        (&data.controls, &spec.population_scaled_controls),
        (&data.non_media_treatments, &spec.population_scaled_treatments),
    ] {
        names.extend(series.iter().map(|c| c.name.clone()));
        inputs.extend(scale_series(data, series, by_population)?.into_iter().map(|(x, ..)| x));
    }
    names.iter().zip(&inputs).for_each(|(name, x)| describe(name, Kind::Input, x));

    let mut parts = vec![(None, 0..n_geos * n_times)];
    if !national {
        let geos = data.geos.iter().enumerate();
        parts.extend(geos.map(|(g, name)| (Some(name.clone()), g * n_times..(g + 1) * n_times)));
    }
    let (mut correlation, mut vif) = (vec![], vec![]);
    for (geo, range) in parts {
        let part: Vec<&[f64]> = inputs.iter().map(|x| &x[range.clone()]).collect();
        let matrix = correlation_matrix(&part);
        vif.push(Part { geo: geo.clone(), value: inflation_factors(&part, &matrix) });
        correlation.push(Part { geo, value: matrix });
    }

    let mut cost_per_unit = vec![];
    for (c, units) in data.channels.iter().zip(&units) {
        for (g, geo) in data.geos.iter().enumerate() {
            let (spend, units) = (&c.spend[g * n_times..][..n_times], &units[g * n_times..][..n_times]);
            let cost: Vec<f64> =
                spend.iter().zip(units).map(|(s, u)| if *u == 0.0 { f64::NAN } else { s / u }).collect();
            let inconsistent = (0..n_times).filter(|&t| (spend[t] > 0.0) != (units[t] > 0.0));
            cost_per_unit.push(CostPerUnit {
                channel: c.name.clone(),
                geo: geo.clone(),
                inconsistent: inconsistent.map(|t| data.times[t].clone()).collect(),
                outliers: outliers(&data.times, &cost),
                cost: cost.into_iter().map(|c| (!c.is_nan()).then_some(c)).collect(),
            });
        }
    }

    let by_geo_mean = |values: &[f64]| -> Vec<f64> { values.chunks(n_times).map(mean).collect() };
    let raw: Vec<Vec<f64>> = data.media().map(|m| recent(m.units)).collect();
    let geo_statistics = |(i, x): (usize, &Vec<f64>)| GeoStatistics {
        variable: names[i].clone(),
        r_squared_geo: adjusted_r_squared(x, n_geos, |i| i / n_times),
        r_squared_time: adjusted_r_squared(x, n_times, |i| i % n_times),
        population_correlation: spearman(&by_geo_mean(x), &data.population),
        raw_population_correlation: raw.get(i).map(|x| spearman(&by_geo_mean(x), &data.population)),
    };
    let geo_statistics =
        if national { vec![] } else { inputs.iter().enumerate().map(geo_statistics).collect() };

    let knots = spec.knots.choose(data)?.times(n_times, national)?;
    let mut eda = Eda {
        findings: vec![],
        correlation,
        vif,
        kpi_sd: sample_sd(&kpi),
        variability,
        cost_per_unit,
        geo_statistics,
        n_data_points: n_geos * n_times,
        n_parameters: n_geos - 1 + knots.len() + names.len(),
        knots: knots.into_iter().map(|t| data.times[t].clone()).collect(),
        variables: names,
    };
    // The lowest value is the baseline by default, so an unusually low one distorts the effect.
    let has_low_outlier = |x: &[f64]| x.iter().any(|v| *v < outlier_bounds(x).0);
    let treatments = data.non_media_treatments.iter();
    let low_baselines: Vec<&str> = treatments
        .zip(&inputs[inputs.len() - data.non_media_treatments.len()..])
        .filter(|(t, _)| !spec.treatment_baselines.contains_key(&t.name))
        .filter(|(_, x)| x.chunks(n_times).any(has_low_outlier))
        .map(|(t, _)| t.name.as_str())
        .collect();
    eda.findings = findings(&eda, &low_baselines);
    Ok(eda)
}

fn findings(eda: &Eda, low_baselines: &[&str]) -> Vec<Finding> {
    let mut out = vec![];
    let mut add = |check, severity, what: &str, mut items: Vec<String>| {
        items.dedup();
        if !items.is_empty() {
            out.push(Finding { check, severity, message: format!("{what}: {}", items.join(", ")) });
        }
    };
    let constant = (eda.kpi_sd < MIN_SD).then(|| "KPI".to_string());
    add(Check::KpiVariability, Severity::Fail, "constant", constant.into_iter().collect());

    // Whatever holds for all the data is not repeated by geo.
    let n = eda.variables.len();
    let pairs = |matrix: &[Vec<f64>]| -> Vec<(usize, usize)> {
        let all = (0..n).flat_map(|i| (i + 1..n).map(move |j| (i, j)));
        all.filter(|&(i, j)| matrix[i][j].abs() > MAX_CORRELATION).collect()
    };
    let inflated = |vif: &[f64]| -> Vec<usize> { (0..n).filter(|&i| vif[i] > MAX_VIF).collect() };
    let (all_pairs, all_inflated) = (pairs(&eda.correlation[0].value), inflated(&eda.vif[0].value));
    let place = |geo: &Option<String>| geo.as_ref().map_or(String::new(), |g| format!(" in {g}"));
    let (mut by_severity, mut vif_by_severity) = ([vec![], vec![]], [vec![], vec![]]);
    for part in &eda.correlation {
        for (i, j) in pairs(&part.value) {
            if part.geo.is_none() || !all_pairs.contains(&(i, j)) {
                let text = format!("{} and {}{}", eda.variables[i], eda.variables[j], place(&part.geo));
                by_severity[usize::from(part.geo.is_some())].push(text);
            }
        }
    }
    for part in &eda.vif {
        for i in inflated(&part.value) {
            if part.geo.is_none() || !all_inflated.contains(&i) {
                let text = format!("{}{}", eda.variables[i], place(&part.geo));
                vif_by_severity[usize::from(part.geo.is_some())].push(text);
            }
        }
    }
    let severities = [Severity::Fail, Severity::Review];
    for (severity, items) in severities.into_iter().zip(by_severity) {
        add(Check::Correlation, severity, "perfectly correlated", items);
    }
    for (severity, items) in severities.into_iter().zip(vif_by_severity) {
        add(Check::Multicollinearity, severity, "close to a linear combination of the others", items);
    }

    for (kind, what) in [
        (Kind::Kpi, "the scaled KPI"),
        (Kind::Input, "scaled media, controls and treatments"),
        (Kind::Reach, "scaled reach"),
        (Kind::Frequency, "frequency"),
    ] {
        let of_kind = || eda.variability.iter().filter(move |v| v.kind == kind);
        let text = |v: &Variability| format!("{} in {}", v.variable, v.geo);
        let constant = of_kind().filter(|v| v.sd_without_outliers < MIN_SD).map(text).collect();
        add(Check::Variability, Severity::Review, &format!("{what}, constant without outliers"), constant);
        let mut extreme: Vec<String> = of_kind().filter(|v| !v.outliers.is_empty()).map(text).collect();
        if kind == Kind::Input {
            let baseline = |name: &&str| format!("the baseline of {name} is as low as its outliers");
            extreme.extend(low_baselines.iter().map(baseline));
        }
        add(Check::Outliers, Severity::Review, &format!("outliers in {what}"), extreme);
    }
    let text = |c: &CostPerUnit| format!("{} in {}", c.channel, c.geo);
    let costs = || eda.cost_per_unit.iter();
    let inconsistent = costs().filter(|c| !c.inconsistent.is_empty()).map(text).collect();
    add(Check::SpendWithoutMedia, Severity::Review, "spend without media or the reverse", inconsistent);
    let extreme = costs().filter(|c| !c.outliers.is_empty()).map(text).collect();
    add(Check::CostOutliers, Severity::Review, "outliers in the cost per media unit", extreme);
    out
}

/// What the priors alone imply.
#[derive(Debug, Clone, Serialize)]
pub struct PriorCheck {
    /// If high, the priors give the media too much credit.
    pub negative_baseline_probability: f64,
    /// Channel and mean share of the total outcome.
    pub contributions: Vec<(String, f64)>,
}

pub fn check_priors(model: &Model, n_draws: usize, seed: u64) -> Result<PriorCheck> {
    let data = &model.data;
    let draws = [model.sample_prior(n_draws, seed)];
    let analyzer = Analyzer::new(model, &draws)?;
    let scope = Scope { use_kpi: data.revenue_per_kpi.is_none(), ..Default::default() };
    let total = data.revenue_per_kpi.as_ref().map_or_else(|| data.kpi.iter().sum(), |r| dot(&data.kpi, r));
    let paid = analyzer.paid_metrics(&scope, &vec![Default::default(); data.channels.len()])?;
    let mut unpaid = analyzer.organic_metrics(&scope)?;
    unpaid.extend(analyzer.treatment_metrics(&scope)?);
    // The last row of the paid channels is their total.
    let paid = paid[..data.channels.len()].iter().map(|p| (&p.channel, p.incremental_outcome.mean));
    let unpaid = unpaid.iter().map(|o| (&o.channel, o.incremental_outcome.mean));
    Ok(PriorCheck {
        negative_baseline_probability: analyzer.baseline(&scope)?.negative_probability,
        contributions: paid.chain(unpaid).map(|(name, outcome)| (name.clone(), outcome / total)).collect(),
    })
}

fn sample_sd(x: &[f64]) -> f64 {
    let m = mean(x);
    (x.iter().map(|v| (v - m) * (v - m)).sum::<f64>() / (x.len() as f64 - 1.0)).sqrt()
}

/// 1.5 interquartile ranges beyond the quartiles, ignoring NaN.
fn outlier_bounds(x: &[f64]) -> (f64, f64) {
    let mut x: Vec<f64> = x.iter().copied().filter(|v| !v.is_nan()).collect();
    if x.is_empty() {
        return (f64::NEG_INFINITY, f64::INFINITY);
    }
    x.sort_by(f64::total_cmp);
    let quantile = |p: f64| {
        let at = p * (x.len() - 1) as f64;
        let low = x[at.floor() as usize];
        low + (x[at.ceil() as usize] - low) * at.fract()
    };
    let (q1, q3) = (quantile(0.25), quantile(0.75));
    (q1 - 1.5 * (q3 - q1), q3 + 1.5 * (q3 - q1))
}

fn outliers(dates: &[String], x: &[f64]) -> Vec<(String, f64)> {
    let (low, high) = outlier_bounds(x);
    let extreme = dates.iter().zip(x).filter(|(_, v)| **v < low || **v > high);
    extreme.map(|(date, v)| (date.clone(), *v)).collect()
}

/// NaN if either is constant.
pub(crate) fn correlation(x: &[f64], y: &[f64]) -> f64 {
    // The mean of equal values is not exact.
    let constant = |x: &[f64]| x.iter().all(|v| *v == x[0]);
    if constant(x) || constant(y) {
        return f64::NAN;
    }
    let (mx, my) = (mean(x), mean(y));
    let sum = |f: &dyn Fn(f64, f64) -> f64| x.iter().zip(y).map(|(x, y)| f(x - mx, y - my)).sum::<f64>();
    sum(&|x, y| x * y) / (sum(&|x, _| x * x) * sum(&|_, y| y * y)).sqrt()
}

fn correlation_matrix(x: &[&[f64]]) -> Vec<Vec<f64>> {
    x.iter().map(|a| x.iter().map(|b| correlation(a, b)).collect()).collect()
}

/// `1 / (1 - R²)` of each variable, regressed on the others that vary.
fn inflation_factors(x: &[&[f64]], correlation: &[Vec<f64>]) -> Vec<f64> {
    let n = x.first().map_or(0, |x| x.len()) as f64;
    let varies = |i: &usize| sample_sd(x[*i]) * ((n - 1.0) / n).sqrt() >= MIN_SD;
    let varying: Vec<usize> = (0..x.len()).filter(varies).collect();
    let factor = |target: usize| {
        // Cholesky decomposition with the target last, whose pivot is then 1 - R².
        // Variables that the ones before them determine are left out.
        let others = varying.iter().copied().filter(|i| *i != target);
        let mut rows: Vec<(usize, Vec<f64>)> = vec![];
        let mut pivot = 1.0;
        for i in others.chain([target]) {
            let mut row: Vec<f64> = vec![];
            for (j, other) in &rows {
                let known = dot(&row, other);
                row.push((correlation[i][*j] - known) / other[row.len()]);
            }
            pivot = 1.0 - dot(&row, &row);
            if pivot > 1e-10 {
                row.push(pivot.sqrt());
                rows.push((i, row));
            }
        }
        if pivot > 1e-10 { 1.0 / pivot } else { f64::INFINITY }
    };
    (0..x.len()).map(|i| if varying.contains(&i) { factor(i) } else { f64::NAN }).collect()
}

/// Of a regression on the group that each element belongs to.
fn adjusted_r_squared(x: &[f64], n_groups: usize, group: impl Fn(usize) -> usize) -> f64 {
    if sample_sd(x) < MIN_SD {
        return f64::NAN;
    }
    let mut sums = vec![(0.0, 0.0); n_groups];
    for (i, x) in x.iter().enumerate() {
        let sum = &mut sums[group(i)];
        *sum = (sum.0 + x, sum.1 + 1.0);
    }
    let within: f64 =
        x.iter().enumerate().map(|(i, x)| (x - sums[group(i)].0 / sums[group(i)].1).powi(2)).sum();
    let n = x.len() as f64;
    1.0 - within / (n - n_groups as f64) / sample_sd(x).powi(2)
}

fn spearman(x: &[f64], y: &[f64]) -> f64 {
    // Ties share their average rank.
    let rank = |x: &[f64]| -> Vec<f64> {
        let below = |v: f64| x.iter().filter(|o| **o < v).count() as f64;
        let same = |v: f64| x.iter().filter(|o| **o == v).count() as f64;
        x.iter().map(|v| below(*v) + (same(*v) - 1.0) / 2.0).collect()
    };
    correlation(&rank(x), &rank(y))
}
