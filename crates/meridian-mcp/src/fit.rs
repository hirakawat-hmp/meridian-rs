//! Fitting in a process of its own, which outlives the MCP server.

use std::fs::{self, File};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use meridian::analysis::{Analyzer, Scope};
use meridian::data::{Columns, InputData, OrganicChannel, Series};
use meridian::health::{Check, Status, review};
use meridian::model::{Model, ModelSpec};
use meridian::sample::{ChainDraws, SampleSettings, sample_posterior_while};
use rusqlite::params;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::dataset::Dataset;
use crate::error::{Error, Result};
use crate::process;
use crate::store::{NOW, Store, from_json, new_id};

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Spec {
    /// The model of the KPI. What is left out has Meridian's default.
    pub model: ModelSpec,
    /// Also fits a model of a brand metric that paid media drives and that in turn drives
    /// the KPI, such as branded search.
    pub full_funnel: Option<FullFunnel>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FullFunnel {
    /// The brand metric: the name of a channel in `organic_media` of the mapping. Its own
    /// effect is made linear.
    pub mediator: String,
    /// The paid channels that drive it.
    pub channels: Vec<String>,
    /// The controls of its model, out of those in the mapping.
    #[serde(default)]
    pub controls: Vec<String>,
    /// How to model it.
    #[serde(default)]
    pub model: ModelSpec,
}

/// The models of a dataset under a spec.
struct Models {
    main: Model,
    mediator: Option<(String, Model)>,
}

impl Models {
    fn new(data: &InputData, spec: &Spec) -> Result<Self> {
        let mut main = spec.model.clone();
        let mediator = match &spec.full_funnel {
            Some(funnel) => {
                if !main.changepoints.is_empty() || !funnel.model.changepoints.is_empty() {
                    return Err(Error::invalid("a full-funnel model cannot have changepoints"));
                }
                if !main.unsaturated_channels.contains(&funnel.mediator) {
                    main.unsaturated_channels.push(funnel.mediator.clone());
                }
                let model = Model::new(&mediator_data(data, funnel)?, &funnel.model)?;
                Some((funnel.mediator.clone(), model))
            }
            None => None,
        };
        Ok(Models { main: Model::new(data, &main)?, mediator })
    }
}

/// The dataset with the mediator as its KPI.
pub fn mediator_data(data: &InputData, funnel: &FullFunnel) -> Result<InputData> {
    fn pick<T: Clone>(all: &[T], names: &[String], name: impl Fn(&T) -> &String) -> Result<Vec<T>> {
        if let Some(missing) = names.iter().find(|n| !all.iter().any(|x| name(x) == *n)) {
            return Err(Error::invalid(format!(
                "full_funnel names `{missing}`, which is not in the dataset"
            )));
        }
        Ok(all.iter().filter(|x| names.contains(name(x))).cloned().collect())
    }
    let mediator = std::slice::from_ref(&funnel.mediator);
    let mediator = pick(&data.organic_media, mediator, |c: &OrganicChannel| &c.name)?;
    let (n_media, n) = (data.media_times.len(), data.times.len());
    Ok(InputData {
        // Without the earlier dates that have media alone.
        kpi: mediator[0].media.chunks(n_media).flat_map(|geo| &geo[n_media - n..]).copied().collect(),
        revenue_per_kpi: None,
        controls: pick(&data.controls, &funnel.controls, |c: &Series| &c.name)?,
        channels: pick(&data.channels, &funnel.channels, |c| &c.name)?,
        organic_media: vec![],
        // shortcut: only the KPI has treatments, until someone needs them for the mediator too.
        non_media_treatments: vec![],
        ..data.clone()
    })
}

/// Starts a process that fits, and waits until it runs.
pub fn start(
    store: &Store,
    dataset_id: &str,
    name: &str,
    spec: &Spec,
    sampling: &SampleSettings,
) -> Result<Value> {
    let models = Models::new(&Dataset::load(store, dataset_id)?.data()?, spec)?;
    let n_models = 1 + usize::from(models.mediator.is_some());
    let total = n_models * sampling.n_chains * (sampling.n_tune + sampling.n_keep);
    let busy = |id: String| {
        let mut e = Error::new("busy", format!("the run `{id}` has not finished; wait for it or cancel it"));
        e.details = json!({ "run_id": id });
        e
    };
    if let Some(id) = store.active_run()? {
        return Err(busy(id));
    }
    let id = new_id();
    let inserted = store.db.execute(
        &format!(
            "INSERT INTO runs (id, dataset_id, name, spec_json, sampling_json, status, total, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'starting', ?6, {NOW})"
        ),
        params![
            id,
            dataset_id,
            name,
            serde_json::to_string(spec)?,
            serde_json::to_string(sampling)?,
            total as i64
        ],
    );
    if let Err(e) = inserted {
        // Another process may have started one in between.
        return Err(store.active_run()?.map_or(e.into(), busy));
    }
    if let Err(e) = process::spawn(store, &["worker", &id], &format!("runs/{id}.log")) {
        finish(store, &id, "failed", Some("the process could not be started"))?;
        return Err(e);
    }
    let started = Instant::now();
    loop {
        let status: String =
            store.db.query_row("SELECT status FROM runs WHERE id = ?1", [&id], |r| r.get(0))?;
        if status != "starting" || started.elapsed() > Duration::from_secs(10) {
            return Ok(json!({ "run_id": id, "status": status }));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Asks a run to stop. Its process sees that within a second.
pub fn cancel(store: &Store, id: &str) -> Result<()> {
    store.db.execute("UPDATE runs SET cancel_requested = 1 WHERE id = ?1", [id])?;
    Ok(())
}

fn finish(store: &Store, id: &str, status: &str, error: Option<&str>) -> Result<()> {
    store.db.execute(
        &format!(
            "UPDATE runs SET status = ?2, error = ?3, phase = NULL, finished_at = {NOW}
             WHERE id = ?1 AND status IN ('starting', 'running')"
        ),
        params![id, status, error],
    )?;
    Ok(())
}

/// What the process of a run does.
pub fn work(id: &str) -> Result<()> {
    let store = Store::open()?;
    let lock = store
        .lock(&format!("runs/{id}.lock"))?
        .ok_or_else(|| Error::new("busy", "the run has a process already"))?;
    let sql = "UPDATE runs SET status = 'running' WHERE id = ?1 AND status = 'starting'";
    if store.db.execute(sql, [id])? == 0 {
        return Err(Error::invalid(format!("there is no run `{id}` to start")));
    }
    let cancelled = Arc::new(AtomicBool::new(false));
    let outcome = fit(&store, id, &cancelled);
    match &outcome {
        Ok(()) => {}
        Err(_) if cancelled.load(Relaxed) => finish(&store, id, "cancelled", None)?,
        Err(e) => finish(&store, id, "failed", Some(&e.message))?,
    }
    drop(lock);
    outcome
}

fn fit(store: &Store, id: &str, cancelled: &Arc<AtomicBool>) -> Result<()> {
    let sql = "SELECT dataset_id, spec_json, sampling_json FROM runs WHERE id = ?1";
    let read = |r: &rusqlite::Row| Ok((r.get(0)?, r.get(1)?, r.get(2)?));
    let (dataset_id, spec, sampling): (String, String, String) = store.find("run", sql, id, read)?;
    let (spec, sampling) = (from_json::<Spec>(&spec)?, from_json::<SampleSettings>(&sampling)?);
    let dataset = Dataset::load(store, &dataset_id)?;
    let models = Models::new(&dataset.data()?, &spec)?;

    let done = Arc::new(AtomicUsize::new(0));
    // Ends with the process.
    std::thread::spawn({
        let (done, cancelled, id) = (done.clone(), cancelled.clone(), id.to_string());
        let store = Store::open()?;
        move || loop {
            std::thread::sleep(Duration::from_millis(500));
            let sql =
                "UPDATE runs SET done = ?2 WHERE id = ?1 AND status = 'running' RETURNING cancel_requested";
            // Tried again soon.
            if let Ok(true) = store.db.query_row(sql, params![id, done.load(Relaxed) as i64], |r| r.get(0)) {
                cancelled.store(true, Relaxed);
            }
        }
    });
    let phase = |name: &str| store.db.execute("UPDATE runs SET phase = ?2 WHERE id = ?1", [id, name]);
    let go_on = || {
        done.fetch_add(1, Relaxed);
        !cancelled.load(Relaxed)
    };
    let mediator = match models.mediator {
        Some((name, model)) => {
            phase("sampling the model of the mediator")?;
            let chains = sample_posterior_while(&model, &sampling, &go_on)?;
            Some((name, model, chains))
        }
        None => None,
    };
    phase("sampling")?;
    let chains = sample_posterior_while(&models.main, &sampling, &go_on)?;
    phase("summarizing")?;
    let fitted = Fitted { mapping: dataset.mapping, model: models.main, chains, mediator };
    let summary = fitted.summary()?;
    let file =
        ModelFile { chains: fitted.chains, mediator_chains: fitted.mediator.map(|(_, _, chains)| chains) };

    let model_id = new_id();
    let (path, partial) = (format!("models/{model_id}.json"), format!("models/{model_id}.partial"));
    let mut out = std::io::BufWriter::new(File::create(store.home.join(&partial))?);
    serde_json::to_writer(&mut out, &file)?;
    out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    fs::rename(store.home.join(partial), store.home.join(&path))?;
    let registration = store.db.unchecked_transaction()?;
    registration.execute(
        &format!("INSERT INTO models VALUES (?1, ?2, ?3, ?4, {NOW})"),
        [&model_id, id, &path, &summary.to_string()],
    )?;
    registration.execute(
        &format!(
            "UPDATE runs SET status = 'succeeded', phase = NULL, done = total, finished_at = {NOW} WHERE id = ?1"
        ),
        [id],
    )?;
    Ok(registration.commit()?)
}

/// The rest is in the rows of the run and its dataset.
#[derive(Serialize, Deserialize)]
struct ModelFile {
    chains: Vec<ChainDraws>,
    mediator_chains: Option<Vec<ChainDraws>>,
}

pub struct Fitted {
    /// Of its dataset.
    pub mapping: Columns,
    pub model: Model,
    pub chains: Vec<ChainDraws>,
    pub mediator: Option<(String, Model, Vec<ChainDraws>)>,
}

impl Fitted {
    pub fn load(store: &Store, model_id: &str) -> Result<Self> {
        let sql = "SELECT m.file, r.dataset_id, r.spec_json
                   FROM models m JOIN runs r ON r.id = m.run_id WHERE m.id = ?1";
        let read = |r: &rusqlite::Row| Ok((r.get(0)?, r.get(1)?, r.get(2)?));
        let (file, dataset_id, spec): (String, String, String) = store.find("model", sql, model_id, read)?;
        let dataset = Dataset::load(store, &dataset_id)?;
        let models = Models::new(&dataset.data()?, &from_json(&spec)?)?;
        let file: ModelFile = serde_json::from_slice(&fs::read(store.home.join(file))?)?;
        let mediator = models.mediator.zip(file.mediator_chains).map(|((n, m), chains)| (n, m, chains));
        Ok(Fitted { mapping: dataset.mapping, model: models.main, chains: file.chains, mediator })
    }

    /// Without any draws.
    pub fn before_fit(store: &Store, dataset_id: &str, spec: &Spec) -> Result<Self> {
        let dataset = Dataset::load(store, dataset_id)?;
        let models = Models::new(&dataset.data()?, spec)?;
        let mediator = models.mediator.map(|(name, model)| (name, model, vec![]));
        Ok(Fitted { mapping: dataset.mapping, model: models.main, chains: vec![], mediator })
    }

    /// Of the whole funnel, if there is one.
    pub fn analyzer(&self) -> Result<Analyzer<'_>> {
        let main = Analyzer::new(&self.model, &self.chains)?;
        Ok(match &self.mediator {
            Some((name, model, chains)) => main.with_mediator(name, model, chains)?,
            None => main,
        })
    }

    /// Every model on its own, that of the KPI first.
    pub fn stages(&self) -> Result<Vec<(&str, Analyzer<'_>)>> {
        let mut out = vec![("kpi", Analyzer::new(&self.model, &self.chains)?)];
        if let Some((name, model, chains)) = &self.mediator {
            out.push((name.as_str(), Analyzer::new(model, chains)?));
        }
        Ok(out)
    }

    fn summary(&self) -> Result<Value> {
        let analyzer = self.analyzer()?;
        let as_before = vec![Default::default(); analyzer.paid_channels().len()];
        let paid = analyzer.paid_metrics(&Scope::default(), &as_before)?;
        let roi = |p: &meridian::analysis::PaidMetrics| json!({ "channel": p.channel, "mean": p.roi.mean, "ci_low": p.roi.ci_low, "ci_high": p.roi.ci_high });
        let mut warnings = vec![];
        let mut max_rhat = f64::NAN;
        for (stage, analyzer) in self.stages()? {
            let health = review(&analyzer)?;
            max_rhat = health.rhat.iter().map(|r| r.1).fold(max_rhat, f64::max);
            for check in health.checks.iter().filter(|c| c.status != Status::Pass) {
                let what = match check.check {
                    Check::Convergence => "the chains did not converge, so do not use the results",
                    Check::Baseline => "the baseline may be negative: media may get too much credit",
                    Check::PosteriorPredictive => "the total outcome is unlikely under the model",
                    Check::GoodnessOfFit => "the fit is worse than the average",
                    Check::PriorPosteriorShift => "the ROI of some channels comes from the prior alone",
                    Check::RoiConsistency => "the ROI of some channels is in the tail of its prior",
                    Check::ImplausibleRoi => "the ROI of some channels is implausible for their spend",
                    Check::HighVariance => "the ROI of some channels with much spend is very uncertain",
                    Check::PotentialBias if check.channels.is_empty() => {
                        "there are no controls: a confounder may be missing"
                    }
                    Check::PotentialBias => {
                        "some channels correlate with no control: a confounder may be missing"
                    }
                };
                warnings.push(json!({ "model": stage, "status": check.status, "message": what }));
            }
        }
        let divergences = |chains: &[ChainDraws]| chains.iter().map(|c| c.n_divergent).sum::<usize>();
        Ok(json!({
            "roi": paid.iter().map(roi).collect::<Vec<_>>(),
            "max_rhat": max_rhat,
            "n_divergent": divergences(&self.chains)
                + self.mediator.as_ref().map_or(0, |(_, _, chains)| divergences(chains)),
            "warnings": warnings,
        }))
    }
}
