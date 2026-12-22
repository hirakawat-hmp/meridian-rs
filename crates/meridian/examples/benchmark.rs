//! Fits the models that `reference/benchmark.py` describes in a JSON file, one after the
//! other, and writes the draws to another: `benchmark IN.json OUT.json`

use std::fs::File;
use std::time::Instant;

use meridian::data::{Columns, InputData};
use meridian::model::{Model, ModelSpec, PARAMETERS};
use meridian::sample::{SampleSettings, sample_posterior};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
struct Task {
    csv: String,
    seed: u64,
    models: Vec<Stage>,
}

#[derive(Deserialize)]
struct Stage {
    columns: Columns,
    spec: ModelSpec,
}

/// Memory of this process in MB, `VmRSS` now or `VmHWM` at its highest. Linux only.
fn memory(field: &str) -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with(field))?;
    Some(line.split_whitespace().nth(1)?.parse::<f64>().ok()? / 1024.0)
}

fn main() -> meridian::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let [_, input, output] = &args[..] else { return Err("usage: benchmark IN.json OUT.json".into()) };
    let task: Task = serde_json::from_reader(File::open(input)?)?;
    let models = task
        .models
        .iter()
        .map(|m| Model::new(&InputData::from_csv(File::open(&task.csv)?, &m.columns)?, &m.spec))
        .collect::<meridian::Result<Vec<_>>>()?;
    let loaded = memory("VmRSS");

    let settings = SampleSettings { seed: task.seed, ..Default::default() };
    let mut fits = vec![];
    for model in &models {
        let start = Instant::now();
        let chains = sample_posterior(model, &settings)?;
        fits.push((start.elapsed().as_secs_f64(), chains));
    }
    let peak = memory("VmHWM");

    let mut stages = vec![];
    for (model, (seconds, chains)) in models.iter().zip(&fits) {
        let mut draws = serde_json::Map::new();
        for name in PARAMETERS.iter().filter(|p| !p.ends_with("_dev")) {
            let range = model.range(name).ok_or("unknown parameter")?;
            if !range.is_empty() {
                // [chain][draw][element]
                let values: Vec<Vec<&[f64]>> =
                    chains.iter().map(|c| c.draws.iter().map(|d| &d[range.clone()]).collect()).collect();
                draws.insert(name.to_string(), json!(values));
            }
        }
        let divergences: usize = chains.iter().map(|c| c.n_divergent).sum();
        stages.push(json!({ "seconds": seconds, "divergences": divergences, "draws": draws }));
    }
    let out = json!({ "loaded_mb": loaded, "peak_mb": peak, "stages": stages });
    serde_json::to_writer(File::create(output)?, &out)?;
    Ok(())
}
