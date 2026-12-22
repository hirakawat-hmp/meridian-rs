//! Priors from experiments against Meridian's, made by `reference/calibration.py`.

mod sample_data;

use meridian::calibration::{Experiment, roi_prior};
use meridian::model::ModelSpec;
use meridian::prior::Prior;
use meridian::transform::Decay;
use sample_data::load;
use serde_json::Value;

#[test]
fn priors_match_meridian() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/calibration.json");
    let reference: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let data = load(true, true, 0);
    let default = ModelSpec::default;
    let short_lag = ModelSpec { max_lag: 4, ..default() };
    let binomial = ModelSpec { adstock_decay: vec![Decay::Binomial], ..default() };
    let log_normal = Prior::LogNormal { mu: 0.2, sigma: 0.9 };
    let truncated = Prior::TruncatedNormal { mean: 1.0, sd: 1.0, low: 0.0, high: 3.0 };
    let cases = [
        ("one", default(), None, 0.5),
        ("several", short_lag, None, 0.7),
        ("weak", default(), None, 0.5),
        ("binomial", binomial, None, 0.3),
        ("log_normal_baseline", default(), Some(log_normal), 0.5),
        ("sure_baseline", default(), Some(Prior::LogNormal { mu: 0.2, sigma: 0.3 }), 0.5),
        ("normal_baseline", default(), Some(Prior::Normal { mean: 0.5, sd: 1.0 }), 0.5),
        ("truncated_baseline", default(), Some(truncated), 0.5),
        ("gamma_baseline", default(), Some(Prior::Gamma { shape: 2.0, rate: 1.5 }), 0.5),
    ];
    assert_eq!(cases.len(), reference.as_object().unwrap().len());
    for (name, spec, baseline, alpha) in cases {
        let expected = &reference[name];
        let experiments: Vec<Experiment> = serde_json::from_value(expected["experiments"].clone()).unwrap();
        let ours = roi_prior(&data, &spec, "Channel1", &experiments, baseline, alpha).unwrap();
        let close = |what: &str, a: f64, b: &Value| {
            let b = b.as_f64().unwrap();
            assert!((a - b).abs() <= 1e-7 * (1.0 + b.abs()), "{name} {what}: {a} vs {b}");
        };
        let (kind, parameters) = match ours.prior {
            Prior::LogNormal { mu, sigma } => ("LogNormal", [mu, sigma]),
            Prior::Gamma { shape, rate } => ("Gamma", [shape, rate]),
            Prior::Normal { mean, sd } => ("Normal", [mean, sd]),
            other => panic!("{name}: {other:?}"),
        };
        assert_eq!(kind, expected["kind"], "{name}");
        for (i, a) in parameters.into_iter().enumerate() {
            close("prior", a, &expected["parameters"][i]);
        }
        for (e, expected) in ours.experiments.iter().zip(expected["adjusted"].as_array().unwrap()) {
            let factors =
                [e.duration_factor, e.variance_for_duration, e.variance_for_spend, e.variance_for_age];
            for (i, a) in [e.roi, e.standard_error].into_iter().chain(factors).enumerate() {
                close("adjusted", a, &expected[i]);
            }
        }
    }

    let experiments = |change: &dyn Fn(&mut Experiment)| {
        let mut e: Vec<Experiment> = serde_json::from_value(reference["one"]["experiments"].clone()).unwrap();
        change(&mut e[0]);
        roi_prior(&data, &default(), "Channel1", &e, None, 0.5).unwrap_err().to_string()
    };
    assert!(experiments(&|e| e.estimate = -5.0).contains("negative effect"));
    assert!(experiments(&|e| e.standard_error = 0.0).contains("standard error"));
    assert!(experiments(&|e| e.spend = 1e12).contains("at most"));
    assert!(experiments(&|e| e.end = e.start.clone()).contains("after it starts"));
}
