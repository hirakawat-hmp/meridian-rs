//! Checks analysis and optimization against Meridian 2.3.0. See `reference/analysis.py`.

use meridian::analysis::{
    Analyzer, ChangingEffect, OrganicMetrics, PaidMetrics, Scenario, Scope, SpendOutcome, Stat,
};
use meridian::data::Channel;
use meridian::health::{Check, Status, review};
use meridian::holdout::{HeldOutPeriod, Holdout};
use meridian::model::{MediaEffects, Model, ModelSpec, PriorType};
use meridian::optimize::{Goal, ModelShare, Optimization, Options, optimize, optimize_together};
use meridian::plan::Plan;
use meridian::prior::Prior;
use meridian::sample::ChainDraws;
use meridian::transform::{Decay, Knots};
use serde_json::Value;

mod sample_data;
use sample_data::{
    changepoints, holdout, load, load_frequency, load_funnel, load_treatments, set_treatment_options,
};

const MEDIATOR: &str = "BrandedGQV_control";

fn reference() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/analysis.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// All numbers in nested arrays, in order.
fn flat(v: &Value) -> Vec<f64> {
    match v {
        Value::Array(items) => items.iter().flat_map(flat).collect(),
        v => vec![v.as_f64().unwrap_or(f64::NAN)],
    }
}

fn chains(model: &Model, chains: &Value) -> Vec<ChainDraws> {
    let draw = |parameters: &Value| {
        let mut theta = model.constrain(&vec![0.0; model.dim()]);
        for (name, values) in parameters.as_object().unwrap() {
            theta[model.range(name).unwrap()].copy_from_slice(&flat(values));
        }
        theta
    };
    let chain = |draws: &Value| ChainDraws {
        draws: draws.as_array().unwrap().iter().map(draw).collect(),
        ..Default::default()
    };
    chains.as_array().unwrap().iter().map(chain).collect()
}

#[track_caller]
fn check(what: &str, ours: &[f64], theirs: &Value) {
    check_within(what, ours, theirs, 1e-7);
}

#[track_caller]
fn check_within(what: &str, ours: &[f64], theirs: &Value, tolerance: f64) {
    let theirs = flat(theirs);
    assert_eq!(ours.len(), theirs.len(), "{what}");
    for (i, (a, b)) in ours.iter().zip(&theirs).enumerate() {
        let same = (a - b).abs() <= tolerance * b.abs().max(1e-6) || (a.is_nan() && b.is_nan());
        assert!(same, "{what}[{i}] is {a}, expected {b}");
    }
}

fn list(stats: impl IntoIterator<Item = Stat>) -> Vec<f64> {
    stats.into_iter().flat_map(|s| [s.mean, s.median, s.ci_low, s.ci_high]).collect()
}

fn check_analysis(name: &str, a: &Analyzer, scope: &Scope, expected: &Value) {
    let nan = Stat { mean: f64::NAN, median: f64::NAN, ci_low: f64::NAN, ci_high: f64::NAN };
    let n_paid = expected["paid"]["roi"].as_array().unwrap().len() - 1;
    let paid = a.paid_metrics(scope, &vec![Scenario::default(); n_paid]).unwrap();
    let stat = |key: &str, f: &dyn Fn(&PaidMetrics) -> Option<Stat>| {
        let ours = list(paid.iter().map(|p| f(p).unwrap_or(nan)));
        check(&format!("{name} {key}"), &ours, &expected["paid"][key]);
    };
    stat("incremental_outcome", &|p| Some(p.incremental_outcome));
    stat("pct_of_contribution", &|p| Some(p.pct_of_contribution));
    stat("roi", &|p| Some(p.roi));
    stat("cpik", &|p| Some(p.cpik));
    stat("mroi", &|p| p.mroi);
    stat("mcpik", &|p| p.mcpik);
    stat("effectiveness", &|p| p.effectiveness);
    let number = |key: &str, f: &dyn Fn(&PaidMetrics) -> f64| {
        check(&format!("{name} {key}"), &paid.iter().map(f).collect::<Vec<_>>(), &expected["spend"][key]);
    };
    number("spend", &|p| p.spend);
    number("pct_of_spend", &|p| p.pct_of_spend);
    number("impressions", &|p| p.impressions);
    number("pct_of_impressions", &|p| p.pct_of_impressions);
    number("cpm", &|p| p.cpm);

    let unpaid = |key: &str, ours: Vec<OrganicMetrics>| {
        let Some(expected) = expected.get(key) else { return assert!(ours.is_empty()) };
        for (what, stat) in [
            ("incremental_outcome", (|o| o.incremental_outcome) as fn(&OrganicMetrics) -> Stat),
            ("pct_of_contribution", |o| o.pct_of_contribution),
            ("effectiveness", |o| o.effectiveness),
        ] {
            check(&format!("{name} {key} {what}"), &list(ours.iter().map(stat)), &expected[what]);
        }
    };
    unpaid("organic", a.organic_metrics(scope).unwrap());
    unpaid("treatments", a.treatment_metrics(scope).unwrap());

    let baseline = a.baseline(scope).unwrap();
    check("baseline", &list([baseline.outcome]), &expected["baseline"]["baseline_outcome"]);
    check(
        "baseline share",
        &list([baseline.pct_of_contribution]),
        &expected["baseline"]["pct_of_contribution"],
    );
    check("negative baseline", &[baseline.negative_probability], &expected["negative_baseline"]);

    let curves = a.response_curves(scope, &[0.0, 0.5, 1.7]).unwrap();
    let points = || (0..3).flat_map(|k| curves.iter().map(move |c| c.points[k]));
    check("curve spend", &points().map(|p| p.0).collect::<Vec<_>>(), &expected["curves"]["spend"]);
    let outcomes: Vec<f64> = points().flat_map(|p| [p.1.mean, p.1.ci_low, p.1.ci_high]).collect();
    check("curve outcome", &outcomes, &expected["curves"]["outcome"]);

    // Any mix of spends: on the grid as in the metrics, and in between on the line.
    let grid = a.spend_grid(scope, &[0.0, 0.5, 1.0, 1.7]).unwrap();
    let mix: Vec<f64> = (0..n_paid).map(|m| [1.7, 0.5, 1.0][m % 3]).collect();
    let scenarios: Vec<_> = mix.iter().map(|x| Scenario { multiplier: *x, frequency: None }).collect();
    let exact = a.paid_metrics(scope, &scenarios).unwrap();
    for (row, exact) in grid.at(&mix).unwrap().iter().zip(&exact) {
        let numbers = |spend: f64, outcome: Stat, roi: Stat| {
            [spend, outcome.mean, outcome.ci_low, outcome.ci_high, roi.mean, roi.ci_low, roi.ci_high]
        };
        let row = numbers(row.spend, row.incremental_outcome, row.roi);
        let exact = numbers(exact.spend, exact.incremental_outcome, exact.roi);
        assert!(row.iter().zip(exact).all(|(a, b)| (a / b - 1.0).abs() < 1e-9), "{row:?} {exact:?}");
    }
    let mean = |x: f64| grid.at(&vec![x; n_paid]).unwrap()[0].incremental_outcome.mean;
    assert!((mean(0.25) / (mean(0.5) / 2.0) - 1.0).abs() < 1e-9);
    assert!(grid.at(&vec![1.8; n_paid]).is_err());

    let target = |goal: &str| expected["targets"][goal].as_f64().unwrap();
    for (key, goal) in [
        ("fixed", Goal::FixedBudget(None)),
        ("roi", Goal::TargetRoi(target("roi"))),
        ("mroi", Goal::TargetMroi(target("mroi"))),
    ] {
        let options = Options { goal, scope: scope.clone(), ..Default::default() };
        let result = optimize(a, &options).unwrap();
        check_budget(&format!("{name} {key}"), &result, &expected["optimize"][key]);
    }
}

fn check_budget(name: &str, result: &Optimization, expected: &Value) {
    for (when, metrics) in [("before", &result.before), ("after", &result.after)] {
        let (metrics, expected) = (&metrics[..metrics.len() - 1], &expected[when]);
        let what = format!("{name} {when}");
        check(&what, &metrics.iter().map(|m| m.spend).collect::<Vec<_>>(), &expected["spend"]);
        check(&what, &list(metrics.iter().map(|m| m.incremental_outcome)), &expected["outcome"]);
        check(&what, &list(metrics.iter().map(|m| m.roi)), &expected["roi"]);
    }
}

fn check_health(a: &Analyzer, expected: &Value) {
    let health = review(a).unwrap();
    for (name, highest) in &health.rhat {
        if let Some(theirs) = expected["rhat"].get(name) {
            check(name, &[*highest], theirs);
        }
    }
    let statuses = expected["status"].as_object().unwrap();
    assert_eq!(health.checks.len(), statuses.len(), "{:?}", health.checks);
    for result in &health.checks {
        let key = match result.check {
            Check::Convergence => "ConvergenceCheck",
            Check::Baseline => "BaselineCheck",
            Check::PosteriorPredictive => "BayesianPPPCheck",
            Check::GoodnessOfFit => "GoodnessOfFitCheck",
            Check::PriorPosteriorShift => "PriorPosteriorShiftCheck",
            Check::RoiConsistency => "ROIConsistencyCheck",
            Check::ImplausibleRoi => "ImplausibleROICheck",
            Check::HighVariance => "HighVarianceCheck",
            Check::PotentialBias => "PotentialBiasCheck",
        };
        let status = |s| format!("{s:?}").to_uppercase();
        assert_eq!(status(result.status), statuses[key].as_str().unwrap(), "{result:?}");
        if result.check == Check::PosteriorPredictive {
            check(key, &[result.value.unwrap()], &expected["p_value"]);
        }
        if !result.channels.is_empty() {
            let theirs = &expected["channels"][key];
            for (ours, theirs) in result.channels.iter().zip(theirs["status"].as_array().unwrap()) {
                assert_eq!(status(ours.status), theirs.as_str().unwrap(), "{key}: {ours:?}");
            }
            let ours: Vec<f64> = result.channels.iter().map(|c| c.value.unwrap_or(f64::NAN)).collect();
            check(key, &ours, &theirs["value"]);
        }
    }
    check("health score", &[health.score], &expected["score"]);

    let accuracy = a.predictive_accuracy(&Scope::default()).unwrap();
    let fits = std::iter::once(accuracy.all).chain(accuracy.holdout.iter().flat_map(|h| [h.train, h.test]));
    let ours: Vec<f64> =
        fits.flat_map(|f| [f.geo, f.national]).flat_map(|a| [a.r_squared, a.mape, a.wmape]).collect();
    check("accuracy", &ours, &expected["accuracy"]);
    let series = a.time_series(&Scope::default()).unwrap();
    let ours: Vec<f64> =
        series.iter().flat_map(|p| [p.expected.mean, p.expected.ci_low, p.expected.ci_high]).collect();
    check("expected outcome", &ours, &expected["expected"]);
    check("actual outcome", &series.iter().map(|p| p.actual).collect::<Vec<_>>(), &expected["actual"]);
}

#[test]
fn full_funnel_matches_meridian() {
    let expected = &reference()["funnel"];
    let mut spec = ModelSpec { knots: Knots::Count(36), ..Default::default() };
    let stage_1 = Model::new(&load_funnel(1), &spec).unwrap();
    spec.unsaturated_channels = vec![MEDIATOR.into()];
    spec.population_scaled_controls = vec!["GenericGQV_control".into()];
    let stage_2 = Model::new(&load_funnel(2), &spec).unwrap();
    let draws_1 = chains(&stage_1, &expected["draws"][0]);
    let draws_2 = chains(&stage_2, &expected["draws"][1]);
    let funnel =
        Analyzer::new(&stage_2, &draws_2).unwrap().with_mediator(MEDIATOR, &stage_1, &draws_1).unwrap();
    check_analysis("funnel", &funnel, &Scope::default(), expected);
    check_health(&Analyzer::new(&stage_2, &draws_2).unwrap(), &expected["health"]);

    let scope = Scope { confidence_level: 0.8, ..Default::default() };
    let rows = funnel.roi_decomposition(&scope).unwrap();
    let ours: Vec<f64> = rows
        .iter()
        .flat_map(|r| [r.indirect, r.remaining, r.total])
        .flat_map(|s| [s.mean, s.ci_low, s.ci_high])
        .collect();
    check("ROI decomposition", &ours, &expected["roi_decomposition"]);

    let decay = funnel.adstock_decay(0.8);
    for (i, part) in ["indirect", "remaining", "total"].into_iter().enumerate() {
        let n_lags = decay[0].len();
        let by_lag = (0..n_lags).flat_map(|t| decay.iter().map(move |channel| &channel[t]));
        let ours = list(by_lag.map(|d| [d.indirect, d.remaining, d.total][i]));
        check(&format!("{part} decay"), &ours, &expected["adstock_decay"][i]);
    }
}

/// The other order of the transformations, normal effects, media before the first KPI, and
/// some geos and dates only.
#[test]
fn single_model_matches_meridian() {
    let expected = &reference()["single"];
    let mut spec = ModelSpec {
        knots: Knots::Count(10),
        media_effects: MediaEffects::Normal,
        hill_before_adstock: true,
        max_lag: 12,
        adstock_decay: vec![Decay::Geometric, Decay::Binomial, Decay::Geometric, Decay::Binomial],
        ..Default::default()
    };
    spec.priors.slope_m = Some(vec![Prior::LogNormal { mu: 0.2, sigma: 0.4 }]);
    let model = Model::new(&load(true, true, 5), &spec).unwrap();
    let draws = chains(&model, &expected["draws"][0]);
    let date = |i: usize| expected["times"][i].as_str().map(String::from);
    let scope = Scope {
        geos: Some(vec!["Geo3".into(), "Geo17".into()]),
        start: date(0),
        end: date(1),
        use_kpi: false,
        confidence_level: 0.8,
    };
    let a = Analyzer::new(&model, &draws).unwrap();
    check_analysis("single", &a, &scope, expected);

    let prior = |mu| Prior::LogNormal { mu, sigma: 0.3 };
    spec.priors.roi_m = Some([-3.0, 0.2, 3.0, 0.2].map(prior).into());
    let model = Model::new(&load(true, true, 5), &spec).unwrap();
    check_health(&Analyzer::new(&model, &draws).unwrap(), &expected["health"]);
}

#[test]
fn treatments_match_meridian() {
    let expected = &reference()["treatments"];
    let mut spec = ModelSpec { knots: Knots::Count(10), ..Default::default() };
    set_treatment_options(&mut spec);
    let model = Model::new(&load_treatments(true, 5, 2), &spec).unwrap();
    let draws = chains(&model, &expected["draws"][0]);
    let date = |i: usize| expected["times"][i].as_str().map(String::from);
    let geos = Some(vec!["Geo3".into(), "Geo17".into()]);
    let scope = Scope { geos, start: date(0), end: date(1), ..Default::default() };
    let a = Analyzer::new(&model, &draws).unwrap();
    check_analysis("treatments", &a, &scope, expected);
}

#[test]
fn changepoints_match_meridian() {
    let expected = &reference()["changepoints"];
    let by_channel: &[(&str, &[&str])] =
        &[("Channel1", &["2021-09-06", "2023-01-02"]), ("Channel3", &["2022-02-07"])];
    let spec =
        ModelSpec { knots: Knots::Count(10), changepoints: changepoints(by_channel), ..Default::default() };
    let model = Model::new(&load(true, true, 5), &spec).unwrap();
    let draws = chains(&model, &expected["draws"][0]);
    let date = |i: usize| expected["times"][i].as_str().map(String::from);
    let scope = Scope { start: date(0), end: date(1), ..Default::default() };
    let a = Analyzer::new(&model, &draws).unwrap();
    // Budgets are of the latest effect, and the rest is of that of each date.
    check_analysis("changepoints", &a, &scope, expected);
    check_health(&a, &expected["health"]);
    for (key, effect) in
        [("history", ChangingEffect::History), ("on", ChangingEffect::On("2021-09-06".into()))]
    {
        let options = Options { effect, scope: scope.clone(), ..Default::default() };
        check_budget(key, &optimize(&a, &options).unwrap(), &expected["effects"][key]);
    }
}

/// The reference's `plan`.
#[test]
fn plan_matches_meridian() {
    let expected = &reference()["plan"];
    let changes = changepoints(&[("Channel1", &["2023-01-02"])]);
    let spec = ModelSpec { knots: Knots::Count(10), changepoints: changes, ..Default::default() };
    let data = load_frequency(false);
    let model = Model::new(&data, &spec).unwrap();
    let draws = chains(&model, &expected["draws"][0]);
    let part = |x: &[f64], scale: f64| -> Vec<f64> {
        x.chunks(data.times.len()).flat_map(|geo| geo[40..60].iter().map(move |x| x * scale)).collect()
    };
    let scales = [(1.5, 1.2), (0.5, 0.6), (1.0, 1.1), (2.0, 1.5)];
    let plan = Plan {
        times: serde_json::from_value(expected["times"].clone()).unwrap(),
        channels: (data.channels.iter().zip(scales))
            .map(|(c, (media, spend))| Channel {
                name: c.name.clone(),
                media: part(&c.media, media),
                frequency: c.frequency.as_ref().map(|f| part(f, 0.8)),
                spend: part(&c.spend, spend),
            })
            .collect(),
        revenue_per_kpi: data.revenue_per_kpi.as_ref().map(|r| part(r, 1.1)),
    };
    let a = Analyzer::new(&model, &draws).unwrap();
    let best = Options {
        scope: Scope { start: Some(plan.times[4].clone()), ..Default::default() },
        plan: Some(plan),
        ..Default::default()
    };
    let planned = Options {
        goal: Goal::FixedBudget(Some(1e5)),
        scope: Scope { geos: Some(vec!["Geo3".into(), "Geo17".into()]), ..Default::default() },
        optimize_frequency: false,
        ..best.clone()
    };
    for (key, options) in [("best_frequency", &best), ("planned_frequency", &planned)] {
        check_budget(key, &optimize(&a, options).unwrap(), &expected["optimize"][key]);
    }
    let history = Options { effect: ChangingEffect::History, ..best };
    assert!(optimize(&a, &history).unwrap_err().to_string().contains("no effect of the past"));
}

/// The reference's `several`. Meridian reads outcomes from lines between points of the curves.
#[test]
fn budget_over_models_matches_meridian() {
    let expected = &reference()["several"];
    let spec = ModelSpec { knots: Knots::Count(10), ..Default::default() };
    let fitted = [false, true, false].iter().zip(expected["draws"].as_array().unwrap());
    let fitted: Vec<_> = fitted
        .map(|(organic, draws)| {
            let model = Model::new(&load_frequency(*organic), &spec).unwrap();
            let draws = chains(&model, draws);
            (model, draws)
        })
        .collect();
    let analyzers = fitted.iter().map(|(model, draws)| Analyzer::new(model, draws).unwrap());
    let mut models: Vec<_> = ["A", "B", "C"].map(String::from).into_iter().zip(analyzers).collect();

    let date = |i: usize| expected["times"][i].as_str().map(String::from);
    let part = Scope { start: date(0), end: date(1), ..Default::default() };
    let past = Options { optimize_frequency: false, ..Default::default() };
    let budget = Options { goal: Goal::FixedBudget(Some(8e7)), scope: part.clone(), ..past.clone() };
    let limit = Some(vec![0.3]);
    let roi =
        Options { goal: Goal::TargetRoi(3.5), max_decrease: limit.clone(), max_increase: limit, ..past };
    let best = Options { scope: part, max_frequency: Some(6.0), ..Default::default() };
    for (key, options) in [("budget", &budget), ("roi", &roi), ("best_frequency", &best)] {
        let result = optimize_together(&models, options).unwrap();
        for (when, rows) in [("before", &result.before), ("after", &result.after)] {
            let theirs = &expected["optimize"][key][when];
            let names: Vec<_> = rows.iter().map(|r| r.channel.as_str()).collect();
            assert_eq!(serde_json::json!(names[..4]), theirs["channels"]);
            let same = |field: &str, ours: Vec<f64>, tolerance: f64| {
                check_within(&format!("{key} {when} {field}"), &ours, &theirs[field], tolerance);
            };
            let rows = &rows[..4];
            same("spend", rows.iter().map(|r| r.spend).collect(), 1e-9);
            let of_model = |row: fn(&SpendOutcome) -> f64| -> Vec<f64> {
                let in_model = |m: &ModelShare, name: &str| {
                    let rows = if when == "before" { &m.before } else { &m.after };
                    rows.iter().find(|r| r.channel == name).map_or(0.0, row)
                };
                result.models.iter().flat_map(|m| names[..4].iter().map(move |n| in_model(m, n))).collect()
            };
            same("model_spend", of_model(|r| r.spend), 1e-9);
            // Meridian's has the best frequency before the optimization too.
            if (key, when) != ("best_frequency", "before") {
                same("incremental_outcome", rows.iter().map(|r| r.incremental_outcome).collect(), 1e-6);
                same("roi", rows.iter().map(|r| r.roi).collect(), 1e-6);
                same("mroi", rows.iter().map(|r| r.mroi.unwrap()).collect(), 1e-4);
                same("model_outcome", of_model(|r| r.incremental_outcome.mean), 1e-6);
            }
        }
    }

    let other = Model::new(&load(true, true, 0), &spec).unwrap();
    let draws =
        vec![ChainDraws { draws: vec![other.constrain(&vec![0.0; other.dim()])], ..Default::default() }];
    models[1] = ("D".into(), Analyzer::new(&other, &draws).unwrap());
    let error = optimize_together(&models, &budget).unwrap_err().to_string();
    assert!(error.contains("`Channel3` has a frequency in only some"), "{error}");
}

#[test]
fn holdout_matches_meridian() {
    let expected = &reference()["holdout"];
    let spec = ModelSpec { knots: Knots::Count(10), holdout: Some(holdout()), ..Default::default() };
    let model = Model::new(&load(true, true, 0), &spec).unwrap();
    let draws = chains(&model, &expected["draws"][0]);
    check_health(&Analyzer::new(&model, &draws).unwrap(), &expected["health"]);
}

/// Only the channels with an ROI prior have ROI checks.
#[test]
fn health_with_other_priors_matches_meridian() {
    let expected = &reference()["prior_types"];
    let (roi, mroi) = (PriorType::Roi, PriorType::Mroi);
    let types = vec![roi, roi, roi, mroi];
    let mut spec = ModelSpec { knots: Knots::Count(10), paid_prior_types: types, ..Default::default() };
    let prior = |mu| Prior::LogNormal { mu, sigma: 0.3 };
    spec.priors.roi_m = Some([-3.0, 0.2, 3.0, 0.2].map(prior).into());
    let model = Model::new(&load_frequency(false), &spec).unwrap();
    let draws = chains(&model, &expected["draws"][0]);
    check_health(&Analyzer::new(&model, &draws).unwrap(), &expected["health"]);
}

#[test]
fn rejects_a_holdout_that_does_not_fit() {
    let data = load(true, true, 0);
    let error = |holdout| {
        let spec = ModelSpec { holdout: Some(holdout), ..Default::default() };
        Model::new(&data, &spec).err().unwrap().to_string()
    };
    let period = |geo: Option<&str>, start: Option<&str>, end: Option<&str>| {
        let geos = geo.map(|g| vec![g.to_string()]);
        Holdout::Periods(vec![HeldOutPeriod { geos, start: start.map(Into::into), end: end.map(Into::into) }])
    };
    let random = |ratio| Holdout::Random { ratio, seed: 0, balanced: false };
    for (holdout, message) in [
        (Holdout::Periods(vec![]), "no periods"),
        (period(None, None, None), "nothing to fit"),
        (period(Some("Geo99"), None, None), "`Geo99`"),
        // Between two dates of the data.
        (period(None, Some("2021-03-02"), None), "`2021-03-02`"),
        (period(None, Some("2021-08-30"), Some("2021-03-01")), "ends before it starts"),
        (random(0.001), "holds out nothing"),
        (random(1.0), "between 0 and 1"),
        (random(f64::NAN), "between 0 and 1"),
    ] {
        let error = error(holdout);
        assert!(error.contains(message), "{error}");
    }
}

#[test]
fn frequency_matches_meridian() {
    let expected = &reference()["frequency"];
    let spec = ModelSpec { knots: Knots::Count(10), ..Default::default() };
    let model = Model::new(&load_frequency(false), &spec).unwrap();
    let draws = chains(&model, &expected["draws"][0]);
    let a = Analyzer::new(&model, &draws).unwrap();
    let scope = Scope::default();
    check_analysis("frequency", &a, &scope, expected);
    check_health(&a, &expected["health"]);

    let expected = &expected["optimal_frequency"];
    let curves = a.frequency_curves(&scope, None).unwrap();
    assert_eq!(curves.len(), 1);
    let (curve, best) = (&curves[0], &curves[0].at_optimal);
    check("optimal frequency", &[curve.optimal], &expected["optimal_frequency"]);
    check("frequencies", &curve.points.iter().map(|p| p.0).collect::<Vec<_>>(), &expected["frequency"]);
    for (key, stats) in [
        ("roi", curve.points.iter().map(|p| p.1).collect()),
        ("optimized_incremental_outcome", vec![best.incremental_outcome]),
        ("optimized_effectiveness", vec![best.effectiveness.unwrap()]),
        ("optimized_roi", vec![best.roi]),
        ("optimized_mroi_by_reach", vec![best.mroi.unwrap()]),
        ("optimized_mroi_by_frequency", vec![curve.mroi_by_frequency]),
        ("optimized_cpik", vec![best.cpik]),
    ] {
        check(key, &list(stats), &expected[key]);
    }
}

/// Meridian gives REVIEW without channels then. Without revenue it leaves the check out.
#[test]
fn a_model_without_controls_is_to_review() {
    for (revenue, expected) in [(true, Some(Status::Review)), (false, None)] {
        let mut data = load(true, revenue, 0);
        data.controls.clear();
        let model = Model::new(&data, &ModelSpec { knots: Knots::Count(3), ..Default::default() }).unwrap();
        let draws: Vec<_> = (0..4).map(|i| model.constrain(&vec![0.1 * i as f64; model.dim()])).collect();
        let chains = [ChainDraws { draws, ..Default::default() }];
        let health = review(&Analyzer::new(&model, &chains).unwrap()).unwrap();
        let bias = health.checks.iter().find(|c| c.check == Check::PotentialBias);
        assert_eq!(bias.map(|c| c.status), expected);
        assert!(bias.is_none_or(|c| c.channels.is_empty() && c.value.is_none()));
    }
}

#[test]
fn rejects_a_mediator_that_does_not_fit() {
    let spec = ModelSpec { knots: Knots::Count(3), ..Default::default() };
    let stage_1 = Model::new(&load_funnel(1), &spec).unwrap();
    let stage_2 = Model::new(&load_funnel(2), &spec).unwrap();
    let draws = |model: &Model| {
        vec![ChainDraws { draws: vec![model.constrain(&vec![0.0; model.dim()])], ..Default::default() }]
    };
    let (draws_1, draws_2) = (draws(&stage_1), draws(&stage_2));
    let error = |name| {
        let funnel = Analyzer::new(&stage_2, &draws_2).unwrap().with_mediator(name, &stage_1, &draws_1);
        funnel.err().unwrap().to_string()
    };
    assert!(error("AwarenessVideo").contains("must be an organic channel"));
    assert!(error(MEDIATOR).contains("unsaturated_channels"));
}
