//! Runs Meridian's full-funnel notebook: fits both models, then prints the ROI split and
//! the best allocation of the same budget.

use std::time::Instant;

use meridian::analysis::{Analyzer, Scope};
use meridian::model::{Model, ModelSpec};
use meridian::optimize::{Options, optimize};
use meridian::sample::{SampleSettings, sample_posterior};
use meridian::transform::Knots;

#[path = "../tests/sample_data/mod.rs"]
#[allow(dead_code)]
mod sample_data;

const MEDIATOR: &str = "BrandedGQV_control";

fn main() -> meridian::Result<()> {
    let start = Instant::now();
    let done = |what: &str| println!("{what}: {:.0} s", start.elapsed().as_secs_f64());
    let mut spec = ModelSpec { knots: Knots::Count(36), ..Default::default() };
    let stage_1 = Model::new(&sample_data::load_funnel(1), &spec)?;
    spec.unsaturated_channels = vec![MEDIATOR.into()];
    spec.population_scaled_controls = vec!["GenericGQV_control".into()];
    let stage_2 = Model::new(&sample_data::load_funnel(2), &spec)?;

    let settings = SampleSettings { n_tune: 2000, n_keep: 500, ..Default::default() };
    let draws_1 = sample_posterior(&stage_1, &settings)?;
    let draws_2 = sample_posterior(&stage_2, &settings)?;
    for (stage, draws) in [(1, &draws_1), (2, &draws_2)] {
        println!("stage {stage} divergences: {}", draws.iter().map(|c| c.n_divergent).sum::<usize>());
    }
    done("fitted");

    let funnel = Analyzer::new(&stage_2, &draws_2)?.with_mediator(MEDIATOR, &stage_1, &draws_1)?;
    let scope = Scope { confidence_level: 0.8, ..Default::default() };
    println!("{:20}{:>10}{:>10}{:>10}  80% interval", "ROI", "indirect", "remaining", "total");
    for r in funnel.roi_decomposition(&scope)? {
        let (indirect, remaining, t) = (r.indirect.mean, r.remaining.mean, r.total);
        print!("{:20}{indirect:10.2}{remaining:10.2}{:10.2}", r.channel, t.mean);
        println!("  {:.2} to {:.2}", t.ci_low, t.ci_high);
    }
    println!("P(baseline < 0): {}", funnel.baseline(&scope)?.negative_probability);
    done("analyzed");

    let result = optimize(&funnel, &Options::default())?;
    println!("{:20}{:>14}{:>14}{:>16}{:>16}", "", "spend", "optimized", "outcome", "optimized");
    for (b, a) in result.before.iter().zip(&result.after) {
        let outcome = (b.incremental_outcome.mean, a.incremental_outcome.mean);
        println!("{:20}{:14.0}{:14.0}{:16.0}{:16.0}", b.channel, b.spend, a.spend, outcome.0, outcome.1);
    }
    done("optimized");
    Ok(())
}
