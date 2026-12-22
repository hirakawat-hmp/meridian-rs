//! Fits the national or geo sample data with default settings and prints the
//! draws as JSON. Used by `reference/posterior.py`.

use std::time::Instant;

use meridian::model::{Model, ModelSpec};
use meridian::sample::{SampleSettings, sample_posterior};
use serde_json::json;

#[path = "../tests/sample_data/mod.rs"]
mod sample_data;

fn main() -> meridian::Result<()> {
    let geo = match std::env::args().nth(1).as_deref() {
        Some("geo") => true,
        Some("national") => false,
        _ => return Err("usage: fit national|geo".into()),
    };
    let model = Model::new(&sample_data::load(geo, true, 0), &ModelSpec::default())?;
    let start = Instant::now();
    let chains = sample_posterior(&model, &SampleSettings { seed: 1, ..Default::default() })?;
    let mut out = json!({ "seconds": start.elapsed().as_secs_f64() });
    eprintln!("Rust divergences: {}", chains.iter().map(|c| c.n_divergent).sum::<usize>());
    for name in ["roi_m", "alpha_m", "ec_m", "eta_m", "gamma_c", "sigma"] {
        let range = model.range(name).ok_or("unknown parameter")?;
        // [chain][draw][element]
        let draws: Vec<Vec<&[f64]>> =
            chains.iter().map(|c| c.draws.iter().map(|d| &d[range.clone()]).collect()).collect();
        out[name] = json!(draws);
    }
    println!("{out}");
    Ok(())
}
