//! Checks log densities and gradients against Meridian 2.3.0. See `reference/density.py`.

use meridian::analysis::{Analyzer, Scenario, Scope};
use meridian::data::InputData;
use meridian::holdout::{HeldOutPeriod, Holdout};
use meridian::model::{CalibrationPeriod, MediaEffects, Model, ModelSpec, Pass, PriorType};
use meridian::prior::Prior;
use meridian::transform::{Decay, Knots};
use serde_json::{Value, json};

mod sample_data;
use sample_data::{
    CONTROLS, changepoints, holdout, load, load_frequency, load_funnel, load_total_spend, load_treatments,
    set_treatment_options,
};

fn calibration(channel: Option<&str>, start: &str, end: Option<&str>) -> CalibrationPeriod {
    CalibrationPeriod {
        channels: channel.map(|c| vec![c.into()]),
        start: Some(start.into()),
        end: end.map(String::from),
    }
}

/// The reference's `CALIBRATION`.
fn calibrations() -> Vec<CalibrationPeriod> {
    vec![
        calibration(Some("Channel1"), "2021-02-08", Some("2021-08-30")),
        calibration(Some("Channel2"), "2021-08-30", Some("2021-11-29")),
        calibration(Some("Channel2"), "2023-10-02", None),
    ]
}

fn case(name: &str) -> Model {
    let mut spec = ModelSpec { knots: Knots::Count(10), ..Default::default() };
    let sampled_slope = vec![Prior::LogNormal { mu: 0.2, sigma: 0.4 }];
    let mut data = (true, true, 0);
    match name {
        "national" => (data.0, spec.knots) = (false, Knots::Default),
        "geo" => spec.knots = Knots::Default,
        "geo_normal_effects" => {
            spec.media_effects = MediaEffects::Normal;
            spec.knots = Knots::At(vec![3, 40, 90, 150]);
        }
        "geo_no_revenue" => data.1 = false,
        "geo_options" => {
            data.2 = 5;
            spec.priors.slope_m = Some(sampled_slope);
            spec.hill_before_adstock = true;
            spec.max_lag = 12;
            spec.unique_sigma_for_each_geo = true;
            spec.baseline_geo = Some("Geo7".into());
            spec.adstock_decay = vec![Decay::Geometric, Decay::Binomial, Decay::Geometric, Decay::Binomial];
            spec.population_scaled_controls = vec![CONTROLS[1].into()];
        }
        "geo_sampled_slope" => spec.priors.slope_m = Some(sampled_slope),
        "organic" => return Model::new(&load_funnel(2), &spec).unwrap(),
        "organic_unsaturated" => {
            spec.media_effects = MediaEffects::Normal;
            spec.unsaturated_channels = vec!["BrandedGQV_control".into(), "AwarenessVideo".into()];
            let geometric = Decay::Geometric;
            spec.adstock_decay = vec![geometric, geometric, geometric, Decay::Binomial];
            spec.hill_before_adstock = true;
            spec.population_scaled_controls = vec!["GenericGQV_control".into()];
            return Model::new(&load_funnel(2), &spec).unwrap();
        }
        "frequency" => return Model::new(&load_frequency(false), &spec).unwrap(),
        "organic_frequency" => {
            spec.media_effects = MediaEffects::Normal;
            spec.adstock_decay = vec![Decay::Binomial];
            return Model::new(&load_frequency(true), &spec).unwrap();
        }
        "frequency_unsaturated" => {
            spec.unsaturated_channels = vec!["Channel3".into()];
            return Model::new(&load_frequency(false), &spec).unwrap();
        }
        "national_treatment" => {
            spec.knots = Knots::Default;
            return Model::new(&load_treatments(false, 0, 1), &spec).unwrap();
        }
        "treatment" => return Model::new(&load_treatments(true, 0, 1), &spec).unwrap(),
        "treatment_options" => {
            set_treatment_options(&mut spec);
            return Model::new(&load_treatments(true, 5, 2), &spec).unwrap();
        }
        "national_holdout" => {
            (data.0, spec.knots) = (false, Knots::Default);
            let period = |start: Option<&str>, end: Option<&str>| HeldOutPeriod {
                start: start.map(String::from),
                end: end.map(String::from),
                ..Default::default()
            };
            let periods = vec![period(None, Some("2021-03-01")), period(Some("2023-10-02"), None)];
            spec.holdout = Some(Holdout::Periods(periods));
        }
        "holdout" => {
            spec.unique_sigma_for_each_geo = true;
            spec.holdout = Some(holdout());
        }
        "national_calibration" => {
            (data.0, spec.knots) = (false, Knots::Default);
            spec.hill_before_adstock = true;
            spec.roi_calibration = vec![calibration(None, "2021-08-30", Some("2021-11-29"))];
        }
        "calibration" => {
            data.2 = 5;
            spec.priors.slope_m = Some(sampled_slope);
            spec.roi_calibration = calibrations();
        }
        "frequency_calibration" | "total_spend" => {
            spec.roi_calibration = calibrations();
            spec.roi_calibration.push(calibration(Some("Channel3"), "2022-01-03", Some("2022-06-27")));
            let data = if name == "total_spend" { load_total_spend() } else { load_frequency(false) };
            return Model::new(&data, &spec).unwrap();
        }
        "national_mroi" => {
            (data.0, spec.knots) = (false, Knots::Default);
            spec.paid_prior_types = vec![PriorType::Mroi];
        }
        "frequency_prior_types" => {
            // The last channel has a frequency, and the default for that.
            let slope = sampled_slope[0];
            let for_frequency = Prior::LogNormal { mu: 0.7, sigma: 0.4 };
            spec.priors.slope_m = Some(vec![slope, slope, slope, for_frequency]);
            let (contribution, mroi) = (PriorType::Contribution, PriorType::Mroi);
            spec.paid_prior_types = vec![contribution, contribution, contribution, mroi];
            return Model::new(&load_frequency(false), &spec).unwrap();
        }
        "coefficient" => {
            spec.paid_prior_types = vec![PriorType::Coefficient];
            spec.organic_prior_types = vec![PriorType::Coefficient];
            return Model::new(&load_frequency(true), &spec).unwrap();
        }
        "normal_coefficient" => {
            spec.media_effects = MediaEffects::Normal;
            spec.paid_prior_types = vec![PriorType::Coefficient];
            spec.treatment_prior_types = vec![PriorType::Coefficient];
            return Model::new(&load_treatments(true, 0, 1), &spec).unwrap();
        }
        "national_changepoints" => {
            (data.0, spec.knots) = (false, Knots::Default);
            spec.changepoints = changepoints(&[("Channel1", &["2023-01-02", "2022-01-03"])]);
            spec.paid_prior_types = vec![PriorType::Coefficient];
        }
        "changepoints" => {
            spec.media_effects = MediaEffects::Normal;
            spec.changepoints =
                changepoints(&[("Channel1", &["2022-01-03", "2023-01-02"]), ("Channel3", &["2022-06-27"])]);
            return Model::new(&load_frequency(false), &spec).unwrap();
        }
        "normal_changepoints" => {
            data.2 = 5;
            spec.hill_before_adstock = true;
            spec.changepoint_effects = MediaEffects::Normal;
            spec.changepoints =
                changepoints(&[("Channel0", &["2022-06-27"]), ("Channel2", &["2022-01-03", "2023-01-02"])]);
            spec.paid_prior_types = vec![PriorType::Mroi];
        }
        "positive_baseline" => {
            spec.positive_total_baseline = true;
            return Model::new(&load_treatments(true, 5, 1), &spec).unwrap();
        }
        _ => panic!("unknown case {name}"),
    }
    Model::new(&load(data.0, data.1, data.2), &spec).unwrap()
}

/// NaN for the elements that are fixed.
fn numbers(v: &Value) -> Vec<f64> {
    v.as_array().unwrap().iter().map(|v| v.as_f64().unwrap_or(f64::NAN)).collect()
}

#[test]
fn density_and_gradient_match_meridian() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/density.json");
    let cases: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    for (name, points) in cases.as_object().unwrap() {
        let model = case(name);
        let mut offset = None;
        for point in points.as_array().unwrap() {
            // Starts with the fixed parameters in place.
            let mut theta = model.constrain(&vec![0.0; model.dim()]);
            let parameters = point["theta"].as_object().unwrap();
            let sampled: usize = parameters.values().flat_map(numbers).filter(|v| !v.is_nan()).count();
            assert_eq!(sampled, model.dim(), "{name}");
            for (parameter, values) in parameters {
                let elements = theta[model.range(parameter).unwrap()].iter_mut().zip(numbers(values));
                elements.filter(|(_, v)| !v.is_nan()).for_each(|(x, v)| *x = v);
            }
            let mut grad = vec![0.0; model.n_params()];
            let lp = model.log_posterior(&theta, &mut grad);

            // The densities differ by a constant, the same at every point.
            let reference = point["log_density"].as_f64().unwrap();
            let offset = *offset.get_or_insert(reference - lp);
            let error = (reference - lp - offset).abs() / reference.abs();
            assert!(error < 1e-9, "{name}: log density is off by {error:e}");

            for (parameter, expected) in point["grad"].as_object().unwrap() {
                let expected = numbers(expected);
                let scale = expected.iter().fold(1.0, |a: f64, b| a.max(b.abs()));
                for (a, b) in
                    grad[model.range(parameter).unwrap()].iter().zip(&expected).filter(|(_, b)| !b.is_nan())
                {
                    let error = (a - b).abs() / scale;
                    assert!(error < 1e-8, "{name}: gradient of {parameter} is {a}, expected {b}");
                }
            }
        }
    }
}

/// Writes every case for `reference/export.py`, which loads it with Python and checks these numbers.
#[test]
#[ignore = "writes files for reference/export.py"]
fn write_for_python() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("export");
    std::fs::create_dir_all(&dir).unwrap();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/density.json");
    let cases: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    for name in cases.as_object().unwrap().keys() {
        let model = case(name);
        // Any parameters will do.
        let chains = [model.sample_prior(10, 1), model.sample_prior(10, 2)];
        std::fs::write(dir.join(format!("{name}.binpb")), model.to_python(&chains).unwrap()).unwrap();
        let analyzer = Analyzer::new(&model, &chains).unwrap();
        let scope = Scope::default();
        let as_before = vec![Scenario::default(); model.data.channels.len()];
        let numbers = json!({
            "paid": analyzer.paid_metrics(&scope, &as_before).unwrap(),
            "organic": analyzer.organic_metrics(&scope).unwrap(),
            "treatments": analyzer.treatment_metrics(&scope).unwrap(),
            "baseline": analyzer.baseline(&scope).unwrap(),
        });
        std::fs::write(dir.join(format!("{name}.json")), numbers.to_string()).unwrap();
    }
}

#[test]
fn rejects_a_calibration_that_does_not_fit() {
    let mut data = load(true, true, 5);
    let error = |data: &InputData, period: CalibrationPeriod| {
        let spec = ModelSpec { roi_calibration: vec![period], ..Default::default() };
        Model::new(data, &spec).err().unwrap().to_string()
    };
    let unknown = error(&data, calibration(Some("Channel9"), "2021-08-30", None));
    assert!(unknown.contains("`Channel9`"), "{unknown}");
    // Before the first KPI there is media, but no spend.
    let no_spend = error(&data, calibration(None, "2021-01-25", Some("2021-02-22")));
    assert!(no_spend.contains("`Channel0` has no media or no spend"), "{no_spend}");
    let n = data.media_times.len();
    data.channels[1].media.iter_mut().enumerate().filter(|(i, _)| i % n >= n - 3).for_each(|(_, x)| *x = 0.0);
    let no_media = error(&data, calibration(None, &data.times[n - 5 - 3].clone(), None));
    assert!(no_media.contains("`Channel1` has no media or no spend"), "{no_media}");
}

#[test]
fn rejects_prior_types_that_do_not_fit() {
    let error = |revenue: bool, set: &dyn Fn(&mut ModelSpec)| {
        let mut spec = ModelSpec::default();
        set(&mut spec);
        Model::new(&load(true, revenue, 0), &spec).err().unwrap().to_string()
    };
    let (roi, mroi) = (PriorType::Roi, PriorType::Mroi);
    let count = error(true, &|s| s.paid_prior_types = vec![roi, mroi]);
    assert!(count.contains("2 in `paid_prior_types`, expected 1 or 4"), "{count}");
    let calibration = error(true, &|s| {
        s.paid_prior_types = vec![mroi];
        s.roi_calibration = calibrations();
    });
    assert!(calibration.contains("`Channel1` has an ROI calibration, but no ROI prior"), "{calibration}");
    // Without revenue per KPI, the default ROI prior is made for all media together.
    let no_default = error(false, &|s| s.paid_prior_types = vec![roi, roi, PriorType::Contribution, roi]);
    assert!(no_default.contains("`roi_m`"), "{no_default}");
    let no_default = error(false, &|s| s.paid_prior_types = vec![mroi]);
    assert!(no_default.contains("`mroi_m`"), "{no_default}");
    let negative = error(true, &|s| {
        s.paid_prior_types = vec![mroi];
        s.priors.mroi_m = Some(vec![Prior::Normal { mean: 1.0, sd: 1.0 }]);
    });
    assert!(negative.contains("`mroi_m` is invalid or outside its range"), "{negative}");
    // Without its type, a prior would do nothing.
    let unused = error(true, &|s| s.priors.mroi_m = Some(vec![Prior::LogNormal { mu: 1.0, sigma: 0.5 }]));
    assert!(unused.contains("`mroi_m` is set, but the prior types do not use it"), "{unused}");
    let mut spec = ModelSpec::default();
    spec.priors.beta_om = vec![Prior::HalfNormal { sd: 1.0 }];
    let unused = Model::new(&load_funnel(2), &spec).err().unwrap().to_string();
    assert!(unused.contains("`beta_om` is set"), "{unused}");
    let spec = ModelSpec { organic_prior_types: vec![roi], ..Default::default() };
    let organic = Model::new(&load_funnel(2), &spec).err().unwrap().to_string();
    assert!(organic.contains("only for paid channels"), "{organic}");
}

#[test]
fn python_has_one_prior_type_for_a_kind_of_channel() {
    let (roi, mroi) = (PriorType::Roi, PriorType::Mroi);
    let spec = ModelSpec { paid_prior_types: vec![roi, mroi, roi, roi], ..Default::default() };
    let error = Model::new(&load(true, true, 0), &spec).unwrap().to_python(&[]).unwrap_err().to_string();
    assert!(error.contains("`Channel1` cannot have another one than `Channel0`"), "{error}");
}

#[test]
fn rejects_changepoints_that_do_not_fit() {
    let error = |geo: bool, set: &dyn Fn(&mut ModelSpec)| {
        let mut spec = ModelSpec { knots: Knots::At(vec![0, 49]), ..Default::default() };
        set(&mut spec);
        Model::new(&load(geo, true, 0), &spec).err().unwrap().to_string()
    };
    let one = |channel, dates| changepoints(&[(channel, dates)]);
    let unknown = error(true, &|s| s.changepoints = one("Channel9", &["2022-01-03"]));
    assert!(unknown.contains("`Channel9`"), "{unknown}");
    let no_date = error(true, &|s| s.changepoints = one("Channel1", &["2022-01-04"]));
    assert!(no_date.contains("no KPI on `2022-01-04`"), "{no_date}");
    for dates in [&["2021-01-25"][..], &["2022-01-03", "2022-01-03"], &[]] {
        let first = error(true, &|s| s.changepoints = one("Channel1", dates));
        assert!(first.contains("must be different dates after the first one"), "{first}");
    }
    let calibration = error(true, &|s| {
        s.changepoints = one("Channel1", &["2022-01-03"]);
        s.roi_calibration = calibrations();
    });
    assert!(calibration.contains("`Channel1` cannot have both"), "{calibration}");
    // The date of the second knot, then one of two channels.
    let knot = error(false, &|s| s.changepoints = one("Channel1", &["2022-01-03"]));
    assert!(knot.contains("is on a knot or that of another channel"), "{knot}");
    let shared = error(false, &|s| {
        s.changepoints = changepoints(&[("Channel0", &["2022-06-27"]), ("Channel1", &["2022-06-27"])]);
    });
    assert!(shared.contains("is on a knot or that of another channel"), "{shared}");
}

/// Covers the map to the unbounded space, which the reference does not.
#[test]
fn unbounded_gradient_matches_finite_differences() {
    for name in [
        "national",
        "geo",
        "geo_normal_effects",
        "geo_options",
        "organic",
        "organic_frequency",
        "treatment_options",
        "frequency_calibration",
        "frequency_prior_types",
        "coefficient",
        "changepoints",
        "normal_changepoints",
        "positive_baseline",
    ] {
        let model = case(name);
        let q: Vec<f64> = (0..model.dim()).map(|i| (i as f64 * 0.7).sin() * 0.5).collect();
        let mut grad = vec![0.0; q.len()];
        let mut unused = vec![0.0; q.len()];
        model.log_density(&q, &mut grad, &mut Pass::default());
        for i in 0..q.len() {
            let h = 1e-5;
            let mut at = |x: f64| {
                let mut q = q.clone();
                q[i] = x;
                model.log_density(&q, &mut unused, &mut Pass::default())
            };
            let slope = (at(q[i] + h) - at(q[i] - h)) / (2.0 * h);
            assert!(
                (slope - grad[i]).abs() < 1e-4 * (1.0 + slope.abs()),
                "{name} {i}: {} vs {slope}",
                grad[i]
            );
        }
    }
}
