//! Checks log densities and gradients against Meridian 2.3.0. See `reference/density.py`.

use meridian::holdout::{HeldOutPeriod, Holdout};
use meridian::model::{MediaEffects, Model, ModelSpec};
use meridian::prior::Prior;
use meridian::transform::{Decay, Knots};
use serde_json::Value;

mod sample_data;
use sample_data::{
    CONTROLS, holdout, load, load_frequency, load_funnel, load_treatments, set_treatment_options,
};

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

/// Covers the map to the unbounded space, which the reference does not.
#[test]
fn unbounded_gradient_matches_finite_differences() {
    for name in ["national", "geo_options", "organic", "organic_frequency", "treatment_options"] {
        let model = case(name);
        let q: Vec<f64> = (0..model.dim()).map(|i| (i as f64 * 0.7).sin() * 0.5).collect();
        let mut grad = vec![0.0; q.len()];
        let mut unused = vec![0.0; q.len()];
        model.log_density(&q, &mut grad);
        for i in 0..q.len() {
            let h = 1e-5;
            let mut at = |x: f64| {
                let mut q = q.clone();
                q[i] = x;
                model.log_density(&q, &mut unused)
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
