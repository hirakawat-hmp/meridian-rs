//! The sampler's coordinates must not change the posterior: its density in them is the density
//! of the parameters times the Jacobian, here from finite differences.

use meridian::data::InputData;
use meridian::holdout::Holdout;
use meridian::model::{CalibrationPeriod, MediaEffects, Model, ModelSpec, Pass, PriorType};
use meridian::prior::Prior;
use meridian::transform::Knots;

mod sample_data;
use sample_data::{
    changepoints, holdout, load, load_frequency, load_funnel, load_treatments, set_treatment_options,
};

fn ln_det(mut a: Vec<Vec<f64>>) -> f64 {
    let mut ln_det = 0.0;
    for i in 0..a.len() {
        let pivot = (i..a.len()).max_by(|x, y| a[*x][i].abs().total_cmp(&a[*y][i].abs())).unwrap();
        a.swap(i, pivot);
        ln_det += a[i][i].abs().ln();
        let (done, rest) = a.split_at_mut(i + 1);
        for row in rest {
            let factor = row[i] / done[i][i];
            row.iter_mut().zip(&done[i]).for_each(|(x, p)| *x -= factor * p);
        }
    }
    ln_det
}

fn check(name: &str, data: &InputData, change: impl Fn(&mut ModelSpec)) {
    let mut spec = ModelSpec { knots: Knots::Count(9), ..Default::default() };
    change(&mut spec);
    let model = Model::new(data, &spec).unwrap();
    let n = model.dim();
    let mut offset = None;
    for point in 0..3 {
        let q: Vec<f64> = (0..n).map(|i| ((i * 7 + point * 131) as f64 * 1.7).sin() * 1.5).collect();
        let theta = model.constrain(&q);
        let h = 1e-5;
        let jacobian: Vec<Vec<f64>> = (0..n)
            .map(|i| {
                let at = |x: f64| {
                    let mut q = q.clone();
                    q[i] = x;
                    model.constrain(&q)
                };
                let (up, down) = (at(q[i] + h), at(q[i] - h));
                up.iter().zip(down).map(|(up, down)| (up - down) / (2.0 * h)).collect()
            })
            .collect();
        // Fixed parameters do not move, so without them the matrix is square.
        let moves: Vec<bool> = (0..theta.len()).map(|p| jacobian.iter().any(|row| row[p] != 0.0)).collect();
        assert_eq!(moves.iter().filter(|m| **m).count(), n, "{name}");
        let keep = |row: Vec<f64>| row.into_iter().zip(&moves).filter(|(_, m)| **m).map(|(x, _)| x).collect();
        let jacobian = jacobian.into_iter().map(keep).collect();

        let mut unused = vec![0.0; theta.len()];
        let expected = model.log_posterior(&theta, &mut unused) + ln_det(jacobian);
        let difference = model.log_density(&q, &mut unused[..n], &mut Pass::default()) - expected;
        let offset = *offset.get_or_insert(difference);
        assert!((difference - offset).abs() < 1e-5, "{name}: off by {:e}", difference - offset);
    }
}

#[test]
fn the_posterior_is_unchanged() {
    let normal = |sd: f64| Prior::Normal { mean: 0.0, sd };
    let geo = load(true, true, 0);
    check("national", &load(false, true, 0), |_| ());
    check("organic", &load_funnel(2), |_| ());
    check("frequency", &load_frequency(true), |_| ());
    check("geo", &geo, |s| s.baseline_geo = Some("Geo7".into()));
    check("narrow tau", &geo, |s| s.priors.tau_g_excl_baseline = vec![normal(0.001)]);
    check("narrow gamma", &geo, |s| s.priors.gamma_c = vec![normal(0.001), normal(5.0)]);
    check("fixed gamma", &geo, |s| s.priors.gamma_c = vec![Prior::Fixed(0.3)]);
    check("positive gamma", &geo, |s| s.priors.gamma_c = vec![Prior::HalfNormal { sd: 1.0 }]);
    check("mixed knots", &geo, |s| {
        s.priors.knot_values = vec![normal(5.0); 9];
        s.priors.knot_values[2] = normal(0.001);
        s.priors.knot_values[4] = Prior::Fixed(0.3);
        s.priors.knot_values[6] = Prior::HalfNormal { sd: 1.0 };
    });
    check("treatment", &load_treatments(true, 0, 1), |_| ());
    check("national treatment", &load_treatments(false, 0, 1), |_| ());
    check("treatment options", &load_treatments(true, 0, 2), set_treatment_options);
    check("holdout", &geo, |s| s.holdout = Some(holdout()));
    check("random holdout", &geo, |s| {
        s.holdout = Some(Holdout::Random { ratio: 0.2, seed: 0, balanced: true });
    });
    check("calibration", &geo, |s| {
        s.roi_calibration =
            vec![CalibrationPeriod { start: Some("2022-01-03".into()), ..Default::default() }];
    });
    check("mroi and contribution", &geo, |s| {
        let (mroi, contribution) = (PriorType::Mroi, PriorType::Contribution);
        s.paid_prior_types = vec![mroi, contribution, contribution, mroi];
    });
    check("coefficient", &load_treatments(true, 0, 1), |s| {
        s.paid_prior_types = vec![PriorType::Coefficient];
        s.treatment_prior_types = vec![PriorType::Coefficient];
    });
    for effects in [MediaEffects::LogNormal, MediaEffects::Normal] {
        check("changepoints", &geo, |s| {
            s.changepoints = changepoints(&[("Channel1", &["2022-01-03", "2023-01-02"])]);
            s.changepoint_effects = effects;
        });
    }
    check("automatic knots", &geo, |s| s.knots = Knots::Automatic);
    check("positive baseline", &load_treatments(true, 0, 1), |s| s.positive_total_baseline = true);
}

/// Where the prior says more than the data, or has bounds, the sampler moves the parameter itself.
#[test]
fn some_parameters_stand_for_themselves() {
    let narrow = Prior::Normal { mean: 0.0, sd: 0.001 };
    let mut spec = ModelSpec { knots: Knots::Count(3), ..Default::default() };
    spec.priors.tau_g_excl_baseline = vec![narrow];
    spec.priors.gamma_c = vec![narrow, Prior::HalfNormal { sd: 1.0 }];
    spec.priors.knot_values =
        vec![narrow, Prior::HalfNormal { sd: 1.0 }, Prior::Uniform { low: -1.0, high: 1.0 }];
    let model = Model::new(&load(true, true, 0), &spec).unwrap();
    let at_0 = model.constrain(&vec![0.0; model.dim()]);
    for i in 0..model.dim() {
        let mut q = vec![0.0; model.dim()];
        q[i] = 1.0;
        let moved = model.constrain(&q).iter().zip(&at_0).filter(|(a, b)| a != b).count();
        assert_eq!(moved, 1);
    }
}
