//! Posterior sampling with NUTS.

use std::collections::HashMap;

use nuts_rs::rand::{Rng, RngExt, SeedableRng, rngs::StdRng};
use nuts_rs::{Chain, CpuLogpFunc, CpuMath, CpuMathError, DiagNutsSettings, HasDims, LogpError, Settings};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::model::{Model, Pass};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct SampleSettings {
    pub n_chains: usize,
    /// Draws used to tune the sampler, then discarded.
    pub n_tune: usize,
    pub n_keep: usize,
    pub target_accept: f64,
    pub seed: u64,
}

impl Default for SampleSettings {
    fn default() -> Self {
        // Meridian's own target acceptance probability.
        SampleSettings { n_chains: 4, n_tune: 1000, n_keep: 4000, target_accept: 0.85, seed: 0 }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChainDraws {
    /// Full parameter vectors; see [`Model::range`].
    pub draws: Vec<Vec<f64>>,
    /// Divergent transitions among `draws`.
    pub n_divergent: usize,
    /// How the sampler got to each of `draws`. Not saved.
    #[serde(skip)]
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Copy)]
pub struct Step {
    pub diverging: bool,
    pub step_size: f64,
    /// Evaluations of the density.
    pub n_steps: u64,
}

/// Runs the chains in parallel, one thread each.
pub fn sample_posterior(model: &Model, settings: &SampleSettings) -> Result<Vec<ChainDraws>> {
    sample_posterior_while(model, settings, &|| true)
}

/// Like [`sample_posterior`], but calls `go_on` after every draw of every chain, those of the
/// tuning included. Stops with an error once it returns `false`.
pub fn sample_posterior_while(
    model: &Model,
    settings: &SampleSettings,
    go_on: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<ChainDraws>> {
    if settings.n_chains == 0 || settings.n_keep == 0 {
        return Err("at least one chain and one draw are needed".into());
    }
    if !(settings.target_accept > 0.0 && settings.target_accept < 1.0) {
        return Err("the target acceptance probability must be between 0 and 1".into());
    }
    std::thread::scope(|scope| {
        let chains: Vec<_> = (0..settings.n_chains)
            .map(|chain| scope.spawn(move || run_chain(model, settings, chain as u64, go_on)))
            .collect();
        chains.into_iter().map(|c| c.join().map_err(|_| "a sampling thread panicked")?).collect()
    })
}

fn run_chain(
    model: &Model,
    settings: &SampleSettings,
    chain: u64,
    go_on: &(dyn Fn() -> bool + Sync),
) -> Result<ChainDraws> {
    let mut nuts = DiagNutsSettings { num_tune: settings.n_tune as u64, ..Default::default() };
    nuts.adapt_options.step_size_settings.target_accept = settings.target_accept;
    let mut rng = StdRng::seed_from_u64(settings.seed.wrapping_add(chain << 32));
    let mut sampler = nuts.new_chain(chain, CpuMath::new(Density(model, Pass::default())), &mut rng)?;

    // Like Stan, start at a random point of the unbounded space.
    let mut attempts = 0;
    loop {
        let start: Vec<f64> = (0..model.dim()).map(|_| rng.random_range(-2.0..2.0)).collect();
        match sampler.set_position(&start) {
            Ok(()) => break,
            Err(e) if attempts == 100 => return Err(format!("no valid starting point: {e}").into()),
            Err(_) => attempts += 1,
        }
    }

    for _ in 0..settings.n_tune {
        sampler.draw()?;
        check_go_on(go_on)?;
    }
    let mut out = ChainDraws { draws: Vec::with_capacity(settings.n_keep), ..Default::default() };
    for _ in 0..settings.n_keep {
        let (q, progress) = sampler.draw()?;
        out.draws.push(model.constrain(&q));
        out.n_divergent += usize::from(progress.diverging);
        out.steps.push(Step {
            diverging: progress.diverging,
            step_size: progress.step_size,
            n_steps: progress.num_steps,
        });
        check_go_on(go_on)?;
    }
    Ok(out)
}

fn check_go_on(go_on: &dyn Fn() -> bool) -> Result<()> {
    if go_on() { Ok(()) } else { Err("the sampling was stopped".into()) }
}

struct Density<'a>(&'a Model, Pass);

/// The density is not finite. The sampler treats this as a divergence.
#[derive(Debug)]
struct NotFinite;

impl std::fmt::Display for NotFinite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the log density is not finite")
    }
}

impl std::error::Error for NotFinite {}

impl LogpError for NotFinite {
    fn is_recoverable(&self) -> bool {
        true
    }
}

impl HasDims for Density<'_> {
    fn dim_sizes(&self) -> HashMap<String, u64> {
        HashMap::from([("unconstrained_parameter".into(), self.0.dim() as u64)])
    }
}

impl CpuLogpFunc for Density<'_> {
    type LogpError = NotFinite;
    type FlowParameters = ();
    type ExpandedVector = Vec<f64>;

    fn dim(&self) -> usize {
        self.0.dim()
    }

    fn logp(&mut self, position: &[f64], gradient: &mut [f64]) -> std::result::Result<f64, NotFinite> {
        let lp = self.0.log_density(position, gradient, &mut self.1);
        if lp.is_finite() && gradient.iter().all(|g| g.is_finite()) { Ok(lp) } else { Err(NotFinite) }
    }

    fn expand_vector<R: Rng + ?Sized>(
        &mut self,
        _rng: &mut R,
        array: &[f64],
    ) -> std::result::Result<Vec<f64>, CpuMathError> {
        Ok(array.to_vec())
    }
}
