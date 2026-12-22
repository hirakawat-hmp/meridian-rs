//! Checks the exploration of the data against Meridian 2.3.0. See `reference/eda.py`.

use meridian::data::InputData;
use meridian::eda::{Check, Eda, Kind, Severity, check_priors, explore};
use meridian::model::{Model, ModelSpec};
use meridian::prior::Prior;
use meridian::transform::Knots;
use serde_json::Value;

mod sample_data;
use sample_data::{CONTROLS, load, load_frequency, load_treatments, set_treatment_options};

/// The same changes as in the reference.
fn broken() -> InputData {
    let mut data = load(true, true, 5);
    let (n, n_media) = (data.times.len(), data.media_times.len());
    data.channels[1].media = data.channels[0].media.iter().map(|x| 2.0 * x).collect();
    data.controls[0].values[3 * n..4 * n].fill(4.0);
    for i in 5 * n..6 * n {
        data.controls[1].values[i] = 3.0 * data.controls[0].values[i] + 1.0;
    }
    data.channels[2].spend[3..6].fill(0.0);
    data.channels[3].media[n_media + 10..n_media + 12].fill(0.0);
    data.kpi[7 * n..8 * n].fill(5.0);
    data
}

/// All numbers in nested arrays, in order.
fn flat(v: &Value) -> Vec<f64> {
    match v {
        Value::Array(items) => items.iter().flat_map(flat).collect(),
        v => vec![v.as_f64().unwrap_or(f64::NAN)],
    }
}

#[track_caller]
fn check(what: &str, ours: &[f64], theirs: &[f64]) {
    assert_eq!(ours.len(), theirs.len(), "{what}");
    for (i, (a, b)) in ours.iter().zip(theirs).enumerate() {
        // The reference has no value for exact collinearity either.
        let same = (a - b).abs() <= 1e-9 * b.abs().max(1.0) || (!a.is_finite() && b.is_nan());
        assert!(same, "{what}[{i}] is {a}, expected {b}");
    }
}

fn names(v: &Value) -> Vec<&str> {
    v.as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect()
}

fn check_level(name: &str, eda: &Eda, expected: &Value) {
    assert_eq!(eda.variables, names(&expected["variables"]), "{name}");
    let ours: Vec<f64> = eda.correlation.iter().flat_map(|p| p.value.concat()).collect();
    check(&format!("{name} correlation"), &ours, &flat(&expected["correlation"]));
    let ours: Vec<f64> = eda.vif.iter().flat_map(|p| p.value.clone()).collect();
    check(&format!("{name} VIF"), &ours, &flat(&expected["vif"]));

    let variability = expected["variability"].as_array().unwrap();
    for (kind, expected) in [Kind::Kpi, Kind::Input, Kind::Reach, Kind::Frequency].iter().zip(variability) {
        let ours: Vec<_> = eda.variability.iter().filter(|v| v.kind == *kind).collect();
        let what = format!("{name} {kind:?}");
        check(&what, &ours.iter().map(|v| v.sd).collect::<Vec<_>>(), &flat(&expected["sd"]));
        let usual: Vec<f64> = ours.iter().map(|v| v.sd_without_outliers).collect();
        check(&what, &usual, &flat(&expected["sd_without_outliers"]));
        let outliers: Vec<f64> = ours.iter().flat_map(|v| v.outliers.iter().map(|o| o.1)).collect();
        check(&what, &[outliers.len() as f64], &flat(&expected["n_outliers"]));
        check(&what, &[outliers.iter().sum()], &flat(&expected["outlier_sum"]));
    }

    let cost = &eda.cost_per_unit;
    let ours: Vec<f64> = cost.iter().map(|c| c.cost.iter().flatten().sum()).collect();
    check(&format!("{name} cost"), &ours, &flat(&expected["total_cost_per_unit"]));
    let count = |n: usize| [n as f64];
    let outliers = cost.iter().map(|c| c.outliers.len()).sum();
    check(&format!("{name} cost outliers"), &count(outliers), &flat(&expected["n_cost_outliers"]));
    let inconsistent = cost.iter().map(|c| c.inconsistent.len()).sum();
    check(&format!("{name} inconsistent"), &count(inconsistent), &flat(&expected["n_inconsistent"]));

    let mut ours: Vec<Vec<&str>> = eda
        .findings
        .iter()
        .map(|f| {
            let cause = match f.check {
                Check::KpiVariability | Check::Variability => "VARIABILITY",
                Check::Correlation | Check::Multicollinearity => "MULTICOLLINEARITY",
                Check::Outliers | Check::CostOutliers => "OUTLIER",
                Check::SpendWithoutMedia => "INCONSISTENT_DATA",
            };
            vec![cause, if f.severity == Severity::Fail { "FAIL" } else { "REVIEW" }]
        })
        .collect();
    ours.sort_unstable();
    let theirs: Vec<_> = expected["findings"].as_array().unwrap().iter().map(names).collect();
    assert_eq!(ours, theirs, "{name}: {:#?}", eda.findings);
}

#[test]
fn checks_match_meridian() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/eda.json");
    let cases: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    for (name, expected) in cases.as_object().unwrap() {
        let mut spec = ModelSpec::default();
        let data = match name.as_str() {
            "national" => load(false, true, 0),
            "frequency" => {
                spec.knots = Knots::Count(10);
                load_frequency(false)
            }
            "organic_frequency" => load_frequency(true),
            "broken" => {
                spec.population_scaled_controls = vec![CONTROLS[1].into()];
                broken()
            }
            "national_treatment" => load_treatments(false, 0, 1),
            "treatments" => {
                set_treatment_options(&mut spec);
                load_treatments(true, 5, 2)
            }
            _ => panic!("unknown case {name}"),
        };
        let eda = explore(&data, &spec).unwrap();
        check(name, &[eda.kpi_sd], &flat(&expected["kpi_sd"]));
        check(name, &[eda.n_parameters as f64], &flat(&expected["n_parameters"]));
        if data.is_national() {
            check_level(name, &eda, &expected["national"]);
            continue;
        }
        check_level(name, &eda, &expected["geo"]);
        // Only the controls of the geo view are scaled by population.
        let national = explore(&data.aggregate_geos(), &ModelSpec::default()).unwrap();
        check_level(&format!("{name}, national"), &national, &expected["national"]);
        for s in &eda.geo_statistics {
            let what = format!("{name} {}", s.variable);
            let v = &s.variable;
            check(&what, &[s.r_squared_geo, s.r_squared_time], &flat(&expected["r_squared"][v]));
            check(&what, &[s.population_correlation], &flat(&expected["population"][v]));
            if let Some(raw) = s.raw_population_correlation {
                check(&what, &[raw], &flat(&expected["raw_population"][v]));
            }
        }
    }
}

#[test]
fn automatic_knots_match_meridian() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/knots.json");
    let cases: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    for (name, expected) in cases.as_object().unwrap() {
        let data = match name.as_str() {
            "national" => load(false, true, 0),
            "geo" => load(true, true, 5),
            geo => {
                let mut data = load(true, true, 0);
                let (g, n) = (geo.parse::<usize>().unwrap(), data.times.len());
                data.kpi = data.kpi[g * n..][..n].repeat(data.geos.len());
                data
            }
        };
        let expected = serde_json::from_value(expected.clone()).unwrap();
        assert_eq!(Knots::Automatic.choose(&data).unwrap(), Knots::At(expected), "{name}");
    }
    let mut data = load(false, true, 0);
    data.times.truncate(8);
    assert!(Knots::Automatic.choose(&data).is_err());
}

#[test]
fn total_baseline_can_be_kept_positive() {
    let data = load_treatments(true, 5, 1);
    let mut spec = ModelSpec { knots: Knots::Count(10), ..Default::default() };
    let negative = |spec: &ModelSpec| {
        check_priors(&Model::new(&data, spec).unwrap(), 1000, 1).unwrap().negative_baseline_probability
    };
    assert!(negative(&spec) > 0.0);
    spec.positive_total_baseline = true;
    assert_eq!(negative(&spec), 0.0);
    spec.priors.knot_values = vec![Prior::Normal { mean: 1.0, sd: 5.0 }];
    assert!(Model::new(&data, &spec).is_err());
}

/// The mean of the ROI prior and of the contribution prior are known.
#[test]
fn prior_contributions_follow_the_priors() {
    let data = load_frequency(true);
    let model = Model::new(&data, &ModelSpec { knots: Knots::Count(10), ..Default::default() }).unwrap();
    let check = check_priors(&model, 4000, 1).unwrap();
    let revenue: f64 = data.kpi.iter().zip(data.revenue_per_kpi.as_ref().unwrap()).map(|(k, r)| k * r).sum();
    // ROI is LogNormal(0.2, 0.9), contribution Beta(1, 99).
    let (roi, roi_sd) = (0.605f64.exp(), 0.605f64.exp() * (0.81f64.exp() - 1.0).sqrt());
    for (i, (name, ours)) in check.contributions.iter().enumerate() {
        let (mean, sd) = match data.channels.get(i) {
            Some(c) => {
                let share = c.spend.iter().sum::<f64>() / revenue;
                (roi * share, roi_sd * share)
            }
            None => (0.01, 0.01),
        };
        assert!((ours - mean).abs() < 4.0 * sd / 4000f64.sqrt(), "{name}: {ours}, expected {mean}");
    }
    assert!((0.0..=1.0).contains(&check.negative_baseline_probability));
}
