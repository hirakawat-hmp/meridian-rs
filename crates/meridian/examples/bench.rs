//! Times the gradient and the fit of the geo sample data, to notice when they slow down.
//! Run it on an idle machine: `cargo run --release --example bench`

use std::hint::black_box;
use std::time::Instant;

use meridian::model::{Model, ModelSpec, Pass};
use meridian::sample::{SampleSettings, sample_posterior};

#[path = "../tests/sample_data/mod.rs"]
mod sample_data;

fn main() -> meridian::Result<()> {
    for (name, data) in
        [("geo", sample_data::load(true, true, 0)), ("frequency", sample_data::load_frequency(false))]
    {
        let model = Model::new(&data, &ModelSpec::default())?;
        let q: Vec<f64> = (0..model.dim()).map(|i| (i as f64 * 0.7).sin() * 0.5).collect();
        let mut grad = vec![0.0; q.len()];
        let mut pass = Pass::default();
        // The fastest of several runs is the least disturbed by other programs.
        let run = |_| {
            let start = Instant::now();
            for _ in 0..500 {
                black_box(model.log_density(black_box(&q), &mut grad, &mut pass));
            }
            start.elapsed().as_secs_f64() / 500.0
        };
        let fastest = (0..10).map(run).fold(f64::INFINITY, f64::min);
        println!("{name}: {:.1} µs per gradient", fastest * 1e6);
    }
    let model = Model::new(&sample_data::load(true, true, 0), &ModelSpec::default())?;
    let start = Instant::now();
    sample_posterior(&model, &SampleSettings { seed: 1, ..Default::default() })?;
    println!("geo: {:.1} s per fit, 4 chains of 5,000 draws", start.elapsed().as_secs_f64());
    Ok(())
}
