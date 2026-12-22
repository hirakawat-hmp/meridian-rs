use std::sync::atomic::{AtomicUsize, Ordering};

mod sample_data;

use meridian::model::{Model, ModelSpec};
use meridian::prior::Prior;
use meridian::sample::{SampleSettings, sample_posterior, sample_posterior_while};
use meridian::transform::Knots;

#[test]
fn sampling_is_reproducible_and_chains_differ() {
    let model = Model::new(&sample_data::load(false, true, 0), &ModelSpec::default()).unwrap();
    let settings = SampleSettings { n_chains: 2, n_tune: 100, n_keep: 20, ..Default::default() };
    let run = |settings| -> Vec<Vec<Vec<f64>>> {
        sample_posterior(&model, &settings).unwrap().into_iter().map(|c| c.draws).collect()
    };
    let draws = run(settings);
    assert_eq!(draws.len(), 2);
    for chain in &draws {
        assert_eq!(chain.len(), 20);
        assert!(chain.iter().all(|d| d.len() == model.n_params() && d.iter().all(|v| v.is_finite())));
        assert_ne!(chain[0], chain[19]);
    }
    assert_ne!(draws[0], draws[1]);
    assert_eq!(draws, run(settings));
    assert_ne!(draws, run(SampleSettings { seed: 1, ..settings }));
}

#[test]
fn rejects_a_channel_without_recent_media() {
    let mut data = sample_data::load(false, true, 20);
    // The first model date is index 20 and the lag is 8, so index 12 is the first that counts.
    data.channels[1].media.fill(0.0);
    data.channels[1].media[11] = 5.0;
    let error = Model::new(&data, &ModelSpec::default()).unwrap_err().to_string();
    assert!(error.contains("media of `Channel1` is 0 on every date"), "{error}");
    data.channels[1].media[12] = 5.0;
    let accepted = Model::new(&data, &ModelSpec::default());
    assert!(accepted.is_ok(), "{accepted:?}");
}

#[test]
fn sampling_can_be_stopped() {
    let model = Model::new(&sample_data::load(false, true, 0), &ModelSpec::default()).unwrap();
    let draws = AtomicUsize::new(0);
    let settings = SampleSettings { n_chains: 2, ..Default::default() };
    let go_on = || draws.fetch_add(1, Ordering::Relaxed) < 9;
    let error = sample_posterior_while(&model, &settings, &go_on).unwrap_err().to_string();
    assert!(error.contains("stopped"), "{error}");
    assert!(draws.into_inner() <= 11);
}

#[test]
fn settings_are_read_from_json() {
    let spec: ModelSpec = serde_json::from_str(
        r#"{"knots": {"count": 5}, "adstock_decay": ["binomial"],
            "priors": {"slope_m": [{"log_normal": {"mu": 0.2, "sigma": 0.4}}]}}"#,
    )
    .unwrap();
    assert_eq!(spec.knots, Knots::Count(5));
    assert_eq!(spec.priors.slope_m, Some(vec![Prior::LogNormal { mu: 0.2, sigma: 0.4 }]));
    assert_eq!(spec.max_lag, 8);
    let error = serde_json::from_str::<ModelSpec>(r#"{"knot": 5}"#).unwrap_err().to_string();
    assert!(error.contains("unknown field `knot`"), "{error}");
}
