//! The tools that Claude sees.

use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use meridian::analysis::{Analyzer, ChangingEffect, Scope};
use meridian::calibration::{Experiment, roi_prior};
use meridian::data::{Channel, Columns, InputData};
use meridian::eda::{Eda, check_priors, explore};
use meridian::health::review;
use meridian::model::Model;
use meridian::optimize::{Goal, Options, optimize, optimize_together};
use meridian::plan::Plan;
use meridian::prior::Prior;
use meridian::sample::SampleSettings;
use meridian::transform::Knots;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::dashboard;
use crate::dataset::{self, Dataset};
use crate::error::{Error, Result};
use crate::fit::{self, Fitted, Spec, mediator_data};
use crate::report;
use crate::store::{Kind, Store, from_json};

const INSTRUCTIONS: &str = "\
Marketing mix modeling, all on this computer. Usual order: find_csv, preview_file, agree with the user on \
the KPI and the role of each column, register_dataset, run_eda, agree on the model, fit_model, get_run until \
it ends, get_results (kind health first: do not use results of a model that did not converge), then \
optimize_budget or create_report. If data must be reshaped, write a CSV whose name starts with `meridian-` with a script and \
pass its path. Never write data values into arguments.";
const OVER_HTTP: &str = "

This server is reached over HTTP and may run on another computer. It reads only its own inbox, so no path of \
the user's computer works. For a new or reshaped CSV, call open_dashboard and ask the user to drop the file on a \
page of the dashboard; find_csv then lists it. open_dashboard, create_report, create_eda_report and export_for_python return URLs: \
give them to the user. template_path cannot be used. If the browser asks to sign in, any user name works, and the password is the token of \
the server.";

#[derive(Clone)]
pub struct Server {
    router: ToolRouter<Self>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct PreviewFile {
    path: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RegisterDataset {
    /// Name of the project, such as a client or brand. Made if there is none of that name.
    project: String,
    path: String,
    /// What to call the dataset.
    name: String,
    mapping: Columns,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RunEda {
    dataset_id: String,
    #[serde(default)]
    spec: Spec,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct PriorFromExperiments {
    dataset_id: String,
    /// A paid channel.
    channel: String,
    experiments: Vec<Experiment>,
    /// What was believed about the ROI before. By default, any positive ROI alike.
    baseline: Option<Prior>,
    /// The expected adstock decay per period, from 0 to 1. 0.5 by default. Give the mean of
    /// `alpha_m` if the spec sets it.
    alpha: Option<f64>,
    /// The one to fit. Its `max_lag` and `adstock_decay` count.
    #[serde(default)]
    spec: Spec,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct FitModel {
    dataset_id: String,
    /// What to call the run and its model.
    name: String,
    #[serde(default)]
    spec: Spec,
    #[serde(default)]
    sampling: SampleSettings,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RunId {
    run_id: String,
}

/// First and last date of the data to use, as yyyy-mm-dd. Both are optional and inclusive.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Period {
    start: Option<String>,
    end: Option<String>,
}

impl From<Period> for Scope {
    fn from(p: Period) -> Self {
        Scope { start: p.start, end: p.end, ..Scope::default() }
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResultKind {
    /// Spend, contribution, ROI and marginal ROI by channel, the effect of non-media
    /// treatments, and the baseline.
    Channels,
    /// Incremental outcome by channel at 0 to 2 times the past spend.
    ResponseCurves,
    /// ROI by frequency and the best frequency, for channels with reach and frequency that ran in
    /// the period and geos.
    Frequency,
    /// ROI by channel, split into the effect through the brand metric and the rest, and the
    /// effect on that metric.
    FullFunnel,
    /// Actual and expected outcome by date, and the accuracy. With a holdout, also the accuracy
    /// on the data of the fit (`train`) and on the data held out from it (`test`).
    TimeSeries,
    /// Convergence and plausibility. Always of all dates.
    Health,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct GetResults {
    model_id: String,
    kind: ResultKind,
    #[serde(default)]
    period: Period,
    /// All geos by default. `health` is always of all.
    geos: Option<Vec<String>>,
}

/// How far spend may move, as a fraction of the spend before optimization.
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Bound {
    /// Leave out for all channels that have no bound of their own.
    channel: Option<String>,
    max_decrease: f64,
    max_increase: f64,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct OptimizeBudget {
    model_id: String,
    /// Further models that share the budget, such as those of other countries. Their spend must not
    /// overlap, and must be in the same currency. Channels of the same name are moved as one, and
    /// each model keeps its past share of them. The result is in means, split by model under
    /// `models`, and the defaults are bounds of 0.3 and the frequency of the past.
    #[serde(default)]
    other_model_ids: Vec<String>,
    /// A CSV of media or spend on dates to come, with the column names of the dataset. `before` is
    /// then what the plan is expected to bring, and `period` is of the plan.
    plan_path: Option<String>,
    #[serde(flatten)]
    optimize: Optimize,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Optimize {
    /// Total to split. Give at most one of `budget`, `target_roi` and `target_mroi`; without
    /// any, the past spend is split.
    budget: Option<f64>,
    /// Spend as much as keeps the total ROI at this value.
    target_roi: Option<f64>,
    /// Spend as much as keeps the marginal ROI at this value.
    target_mroi: Option<f64>,
    /// By default 0.3 both ways for a budget, and 1 for a target.
    #[serde(default)]
    bounds: Vec<Bound>,
    #[serde(default)]
    pub period: Period,
    /// The geos whose spend to split. All by default.
    pub geos: Option<Vec<String>>,
    /// Which effect the channels with `changepoints` have, before and after. `latest` by
    /// default: that of the last changepoint on all dates.
    #[serde(default)]
    pub changing_effect: ChangingEffect,
    /// Also move channels with reach and frequency to their best frequency. True by default.
    use_optimal_frequency: Option<bool>,
    max_frequency: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateReport {
    pub model_id: String,
    #[serde(default)]
    pub period: Period,
    /// All geos by default.
    pub geos: Option<Vec<String>>,
    /// Adds a budget proposal, with the arguments of optimize_budget. It is for the geos of the
    /// report.
    pub optimize: Option<Optimize>,
    /// The unit of all money in the data, such as `円`. Ask the user: without it, amounts
    /// have no unit.
    pub currency: Option<String>,
    /// What to call channels, treatments, controls and the KPI column in the report, by
    /// their name in the mapping. Without it, that name is used.
    #[serde(default)]
    pub names: BTreeMap<String, String>,
    /// An HTML file to use in place of the standard one. No PowerPoint file is made then.
    pub template_path: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateEdaReport {
    pub dataset_id: String,
    /// As in run_eda.
    #[serde(default)]
    pub spec: Spec,
    /// The unit of all money in the data, such as `円`. Ask the user: without it, amounts
    /// have no unit.
    pub currency: Option<String>,
    /// What to call channels, treatments, controls and the KPI column in the report, by
    /// their name in the mapping. Without it, that name is used.
    #[serde(default)]
    pub names: BTreeMap<String, String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportForPython {
    /// A fitted model, with its data, settings and draws. Either this or `dataset_id`.
    pub model_id: Option<String>,
    /// A dataset that is not fitted yet.
    pub dataset_id: Option<String>,
    /// As in run_eda. Only with `dataset_id`.
    pub spec: Option<Spec>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct OpenDashboard {
    /// The project to show. All of them if left out.
    project_id: Option<String>,
    /// Shows the scenario planner of this model instead.
    model_id: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ListItems {
    kind: Kind,
    project_id: Option<String>,
}

#[tool_router(router = tool_router)]
impl Server {
    #[tool(
        description = "Lists the newest CSV files that can be read: in the open project, the data folder and the inbox, and `meridian-*` ones in the downloads folder",
        annotations(read_only_hint = true)
    )]
    fn find_csv(&self) -> CallToolResult {
        answer(dataset::find)
    }

    #[tool(
        description = "Shows the columns, their types and ranges, and the first rows of a CSV file",
        annotations(read_only_hint = true)
    )]
    fn preview_file(&self, Parameters(args): Parameters<PreviewFile>) -> CallToolResult {
        answer(|store| dataset::preview(&dataset::allowed(store, &args.path, "csv")?))
    }

    #[tool(
        description = "Checks a CSV file with one row per geo and date and keeps a copy of it. If values have problems, nothing is registered and the problems are listed: correct the file and call again. For national data, leave geo and population out of the mapping"
    )]
    fn register_dataset(&self, Parameters(args): Parameters<RegisterDataset>) -> CallToolResult {
        answer(|store| {
            let path: PathBuf = dataset::allowed(store, &args.path, "csv")?;
            dataset::register(store, &args.project, &path, &args.name, &args.mapping)
        })
    }

    #[tool(
        description = "Checks a dataset before the fit, for the given spec: correlations, variability, outliers, costs, and what the priors alone imply",
        annotations(read_only_hint = true)
    )]
    fn run_eda(&self, Parameters(args): Parameters<RunEda>) -> CallToolResult {
        answer(|store| eda(Dataset::load(store, &args.dataset_id)?.data()?, args.spec))
    }

    #[tool(
        description = "Turns the results of experiments on a paid channel, such as a geo holdout or a lift test, into a prior on its ROI. It changes nothing: put the prior into roi_m of the spec, at the place of the channel, with the default for the others, since a single prior counts for all channels. Older and shorter experiments, and those at other levels of spend, count less",
        annotations(read_only_hint = true)
    )]
    fn prior_from_experiments(&self, Parameters(args): Parameters<PriorFromExperiments>) -> CallToolResult {
        answer(|store| {
            let data = Dataset::load(store, &args.dataset_id)?.data()?;
            let (spec, alpha) = (&args.spec.model, args.alpha.unwrap_or(0.5));
            Ok(to_json(&roi_prior(&data, spec, &args.channel, &args.experiments, args.baseline, alpha)?))
        })
    }

    #[tool(
        description = "Starts to fit a model and returns its run_id at once. It takes from a minute to some tens of minutes and goes on if Claude is closed. One run at a time. Agree on the spec with the user first. With geo data, the default of a knot per date often fails to converge: about one knot a month, such as {\"count\": 36} for three years, is a good start"
    )]
    fn fit_model(&self, Parameters(args): Parameters<FitModel>) -> CallToolResult {
        answer(|store| fit::start(store, &args.dataset_id, &args.name, &args.spec, &args.sampling))
    }

    #[tool(
        description = "Progress of a run and, once it has succeeded, its model_id and a summary. Waits up to 30 seconds for the run to end, so call it again right away if it has not",
        annotations(read_only_hint = true)
    )]
    fn get_run(&self, Parameters(args): Parameters<RunId>) -> CallToolResult {
        answer(|store| {
            let started = Instant::now();
            loop {
                let run = run_status(store, &args.run_id)?;
                let active = matches!(run["status"].as_str(), Some("starting" | "running"));
                if !active || started.elapsed() > Duration::from_secs(30) {
                    return Ok(run);
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        })
    }

    #[tool(description = "Stops a run that has not finished. Nothing of it is kept")]
    fn cancel_run(&self, Parameters(args): Parameters<RunId>) -> CallToolResult {
        answer(|store| {
            fit::cancel(store, &args.run_id)?;
            run_status(store, &args.run_id)
        })
    }

    #[tool(
        description = "Results of a model. Values come with a mean, a median and a 90% credible interval. Outcomes are revenue, or the KPI if revenue per KPI is unknown",
        annotations(read_only_hint = true)
    )]
    fn get_results(&self, Parameters(args): Parameters<GetResults>) -> CallToolResult {
        let scope = Scope { geos: args.geos, ..args.period.into() };
        answer(|store| results(&Fitted::load(store, &args.model_id)?, args.kind, &scope))
    }

    #[tool(
        description = "Splits a budget over the paid channels for the highest incremental outcome, or finds the spend that meets a target ROI. With a plan_path, does so for a plan of dates to come, and forecasts what the plan brings. With other_model_ids, splits one budget over several models. The split rests on mean response, so it comes without uncertainty of its own",
        annotations(read_only_hint = true)
    )]
    fn optimize_budget(&self, Parameters(args): Parameters<OptimizeBudget>) -> CallToolResult {
        answer(|store| {
            let fitted = Fitted::load(store, &args.model_id)?;
            let plan = args.plan_path.map(|path| -> Result<Plan> {
                let file = std::fs::File::open(dataset::allowed(store, &path, "csv")?)?;
                Ok(Plan::from_csv(file, &fitted.mapping, &fitted.model.data)?)
            });
            let plan = plan.transpose()?;
            if args.other_model_ids.is_empty() {
                return budget(&fitted, args.optimize, plan);
            }
            let mut models = vec![(args.model_id, fitted)];
            for id in args.other_model_ids {
                if models.iter().any(|(other, _)| *other == id) {
                    return Err(Error::invalid(format!("the model {id} is given twice")));
                }
                let fitted = Fitted::load(store, &id)?;
                models.push((id, fitted));
            }
            joint_budget(&models, args.optimize, plan)
        })
    }

    #[tool(
        description = "Writes a report of a model twice, with the same pages: as one HTML file that works offline, and as a PowerPoint file whose texts, tables and shapes can be edited. Returns both paths. For another look, copy reports/template.html from the Meridian folder into the project, change it, and pass it as template_path. Its scripts can read the results, so never use a template from someone the user does not trust"
    )]
    fn create_report(&self, Parameters(args): Parameters<CreateReport>) -> CallToolResult {
        answer(|store| report::create(store, args))
    }

    #[tool(
        description = "Writes a report of a dataset before the fit, from the same checks as run_eda with the same spec: trends, outliers, correlations, costs and what the priors imply. As create_report, it returns the paths of an HTML and a PowerPoint file"
    )]
    fn create_eda_report(&self, Parameters(args): Parameters<CreateEdaReport>) -> CallToolResult {
        answer(|store| report::create_eda(store, args))
    }

    #[tool(
        description = "Writes a model, or a dataset before the fit, as a file that Google's Python package reads, to look at the data and the results there without fitting again. A full funnel gives one file for each of its two models, and Python knows no link between them. In Python 3.10 or later: `pip install \"google-meridian[schema]==2.3.0\"`, then `from meridian.schema.serde import meridian_serde` and `mmm = meridian_serde.load_meridian(path)`. `mmm.input_data` has the data, and `Analyzer`, `Summarizer` and the rest take `mmm` as usual"
    )]
    fn export_for_python(&self, Parameters(args): Parameters<ExportForPython>) -> CallToolResult {
        answer(|store| report::export(store, args))
    }

    #[tool(
        description = "Opens the dashboard in the user's browser: projects, progress of runs, reports, and a place to drop CSV files. With a model_id, opens its scenario planner, where the user moves the spend of each channel with sliders and sees the expected outcome. It runs on this computer alone and stays when Claude closes"
    )]
    fn open_dashboard(&self, Parameters(args): Parameters<OpenDashboard>) -> CallToolResult {
        answer(|store| dashboard::open(store, args.project_id.as_deref(), args.model_id.as_deref()))
    }

    #[tool(
        description = "Lists projects, datasets, runs, models or reports, newest first",
        annotations(read_only_hint = true)
    )]
    fn list_items(&self, Parameters(args): Parameters<ListItems>) -> CallToolResult {
        answer(|store| Ok(json!({ "items": store.list(args.kind, args.project_id.as_deref())? })))
    }
}

/// For the model of the KPI, then for that of the mediator.
pub fn eda(data: InputData, spec: Spec) -> Result<Value> {
    Ok(json!({ "models": eda_stages(data, spec)?.into_iter().map(|(out, _)| out).collect::<Vec<_>>() }))
}

/// What `eda` tells of each model, and all there is behind it.
pub fn eda_stages(data: InputData, spec: Spec) -> Result<Vec<(Value, Eda)>> {
    let mut names = vec!["kpi".to_string()];
    let mut inputs = vec![(data, spec.model)];
    if let Some(funnel) = spec.full_funnel {
        names.push(funnel.mediator.clone());
        inputs.push((mediator_data(&inputs[0].0, &funnel)?, funnel.model));
    }
    let stage = |(name, (data, spec)): (String, (InputData, _))| {
        let eda = explore(&data, &spec)?;
        let mut out = json!({
            "model": name,
            "findings": to_json(&eda.findings),
            "n_data_points": eda.n_data_points,
            "n_parameters": eda.n_parameters,
        });
        if spec.knots == Knots::Automatic {
            out["knots"] = json!(eda.knots);
        }
        // Without this the priors cannot be checked, and the findings tell why.
        if let Ok(model) = Model::new(&data, &spec) {
            out["priors"] = to_json(&check_priors(&model, 500, 0)?);
        }
        Ok((out, eda))
    };
    names.into_iter().zip(inputs).map(stage).collect()
}

pub fn run_status(store: &Store, id: &str) -> Result<Value> {
    store.active_run()?;
    let sql = "SELECT r.status, r.phase, r.done, r.total, r.error, m.id, m.summary_json
               FROM runs r LEFT JOIN models m ON m.run_id = r.id WHERE r.id = ?1";
    let read = |r: &rusqlite::Row| {
        let out = json!({
            "status": r.get::<_, String>(0)?,
            "phase": r.get::<_, Option<String>>(1)?,
            "done": r.get::<_, i64>(2)?,
            "total": r.get::<_, i64>(3)?,
            "error": r.get::<_, Option<String>>(4)?,
            "model_id": r.get::<_, Option<String>>(5)?,
        });
        Ok((out, r.get::<_, Option<String>>(6)?))
    };
    let (mut out, summary) = store.find("run", sql, id, read)?;
    if let Some(summary) = summary {
        out["summary"] = from_json(&summary)?;
    }
    Ok(out)
}

pub fn results(fitted: &Fitted, kind: ResultKind, scope: &Scope) -> Result<Value> {
    let analyzer = fitted.analyzer()?;
    Ok(match kind {
        ResultKind::Channels => json!({
            "paid": to_json(&analyzer.paid_metrics(scope, &vec![Default::default(); analyzer.paid_channels().len()])?),
            "organic": to_json(&analyzer.organic_metrics(scope)?),
            "treatments": to_json(&analyzer.treatment_metrics(scope)?),
            "baseline": to_json(&analyzer.baseline(scope)?),
        }),
        ResultKind::ResponseCurves => {
            let multipliers: Vec<f64> = (0..=10).map(|i| f64::from(i) / 5.0).collect();
            json!({ "curves": to_json(&analyzer.response_curves(scope, &multipliers)?) })
        }
        ResultKind::Frequency => {
            let curves = analyzer.frequency_curves(scope, None)?;
            if fitted.model.data.channels.iter().all(|c| c.frequency.is_none()) {
                return Err(Error::invalid("no paid channel of this model has a frequency"));
            }
            json!({ "channels": to_json(&curves) })
        }
        ResultKind::FullFunnel => {
            let Some((name, model, chains)) = &fitted.mediator else {
                return Err(Error::invalid("this model was fitted without `full_funnel`"));
            };
            let on_mediator = Analyzer::new(model, chains)?;
            let as_before = vec![Default::default(); on_mediator.paid_channels().len()];
            json!({
                "roi": to_json(&analyzer.roi_decomposition(scope)?),
                "mediator": { "name": name, "paid": to_json(&on_mediator.paid_metrics(scope, &as_before)?) },
            })
        }
        ResultKind::TimeSeries => json!({
            "accuracy": to_json(&analyzer.predictive_accuracy(scope)?),
            "dates": to_json(&analyzer.time_series(scope)?),
        }),
        ResultKind::Health => {
            let mut models = vec![];
            for (name, analyzer) in fitted.stages()? {
                models.push(json!({ "model": name, "health": to_json(&review(&analyzer)?) }));
            }
            json!({ "models": models })
        }
    })
}

pub fn budget(fitted: &Fitted, args: Optimize, plan: Option<Plan>) -> Result<Value> {
    let analyzer = fitted.analyzer()?;
    let options = Options { plan, ..options(args, &analyzer.paid_channels())? };
    Ok(to_json(&optimize(&analyzer, &options)?))
}

fn joint_budget(models: &[(String, Fitted)], mut args: Optimize, plan: Option<Plan>) -> Result<Value> {
    // The defaults of Meridian for several models.
    args.use_optimal_frequency.get_or_insert(false);
    args.max_frequency.get_or_insert(10.0);
    args.bounds.push(Bound { channel: None, max_decrease: 0.3, max_increase: 0.3 });
    let analyzers = models.iter().map(|(id, fitted)| Ok((id.clone(), fitted.analyzer()?)));
    let analyzers = analyzers.collect::<Result<Vec<_>>>()?;
    let mut channels: Vec<&str> = vec![];
    let mut warnings = vec![];
    for (i, (id, fitted)) in models.iter().enumerate() {
        let data = &fitted.model.data;
        for (other_id, other) in &models[..i] {
            let other = &other.model.data;
            let same_geo = data.geos.len() > 1 && data.geos.iter().any(|g| other.geos.contains(g));
            let is_shared = |c: &Channel| {
                let mut others = other.channels.iter();
                others.any(|o| o.name == c.name && (same_geo || o.spend == c.spend))
            };
            if data.channels.iter().any(is_shared) {
                warnings.push(format!(
                    "the models {other_id} and {id} share channels; if they count the same spend, it is counted twice"
                ));
            }
        }
        for c in &data.channels {
            if !channels.contains(&c.name.as_str()) {
                channels.push(&c.name);
            }
        }
    }
    let options = Options { plan, ..options(args, &channels)? };
    let mut out = to_json(&optimize_together(&analyzers, &options)?);
    out["warnings"] = json!(warnings);
    Ok(out)
}

pub fn options(args: Optimize, channels: &[&str]) -> Result<Options> {
    let goal = match (args.budget, args.target_roi, args.target_mroi) {
        (budget, None, None) => Goal::FixedBudget(budget),
        (None, Some(roi), None) => Goal::TargetRoi(roi),
        (None, None, Some(mroi)) => Goal::TargetMroi(mroi),
        _ => return Err(Error::invalid("give at most one of budget, target_roi and target_mroi")),
    };
    if let Some(name) = args.bounds.iter().flat_map(|b| &b.channel).find(|c| !channels.contains(&c.as_str()))
    {
        return Err(Error::invalid(format!("`{name}` is not a paid channel: {}", channels.join(", "))));
    }
    let default = if matches!(goal, Goal::FixedBudget(_)) { 0.3 } else { 1.0 };
    let bound = |channel: &str, of: fn(&Bound) -> f64| {
        let own = args.bounds.iter().find(|b| b.channel.as_deref() == Some(channel));
        own.or(args.bounds.iter().find(|b| b.channel.is_none())).map_or(default, of)
    };
    Ok(Options {
        goal,
        effect: args.changing_effect,
        max_decrease: Some(channels.iter().map(|c| bound(c, |b| b.max_decrease)).collect()),
        max_increase: Some(channels.iter().map(|c| bound(c, |b| b.max_increase)).collect()),
        optimize_frequency: args.use_optimal_frequency.unwrap_or(true),
        max_frequency: args.max_frequency,
        scope: Scope { geos: args.geos, ..args.period.into() },
        ..Options::default()
    })
}

pub fn to_json(value: &impl serde::Serialize) -> Value {
    serde_json::to_value(value).expect("results have string keys")
}

/// Runs a tool. An error is a result as well, so that Claude can read it.
fn answer(tool: impl FnOnce(&Store) -> Result<Value>) -> CallToolResult {
    // Over HTTP, others must be answered in the meantime.
    match tokio::task::block_in_place(|| caught(|| Store::open().and_then(|store| tool(&store)))) {
        Ok(mut value) => {
            shorten(&mut value);
            CallToolResult::structured(value)
        }
        Err(e) => CallToolResult::structured_error(e.into_json()),
    }
}

/// A panic as an error. Otherwise the call would never be answered.
fn caught(work: impl FnOnce() -> Result<Value>) -> Result<Value> {
    std::panic::catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| {
        Err(Error::new("internal", "a bug in this server stopped the tool; the same call will fail again"))
    })
}

/// Rounds to 6 significant digits, or to whole numbers above that.
pub fn shorten(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(shorten),
        Value::Object(fields) => fields.values_mut().for_each(shorten),
        Value::Number(n) if n.is_f64() => {
            let x = n.as_f64().unwrap_or_default();
            let digits = if x == 0.0 { 0 } else { (5 - x.abs().log10().floor() as i32).max(0) };
            *value = match format!("{x:.*}", digits as usize).parse::<f64>() {
                Ok(x) if digits == 0 && x.abs() < 1e15 => json!(x as i64),
                Ok(x) => json!(x),
                Err(_) => json!(x),
            };
        }
        _ => {}
    }
}

#[tool_handler(router = self.router)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_instructions(
            match dashboard::SITE.get() {
                Some(_) => [INSTRUCTIONS, OVER_HTTP].concat(),
                None => INSTRUCTIONS.into(),
            },
        )
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let started = Instant::now();
        let tool = request.name.to_string();
        let result = self.router.call(ToolCallContext::new(self, request, context)).await;
        // Only names of our own are kept.
        if self.router.get(&tool).is_some() {
            let failed = |r: &CallToolResult| {
                let kind = r.structured_content.as_ref().and_then(|c| c["error"].as_str().map(String::from));
                (r.is_error == Some(true)).then(|| kind.unwrap_or("invalid_arguments".into()))
            };
            let error_kind = match &result {
                Ok(CallToolResponse::Complete(r)) => failed(r),
                Ok(_) => None,
                Err(_) => Some("internal".into()),
            };
            // The result counts more than the record of it.
            let recorded =
                Store::open().and_then(|s| s.record_call(&tool, started.elapsed(), error_kind.as_deref()));
            if let Err(e) = recorded {
                eprintln!("the call was not recorded: {e}");
            }
        }
        result
    }
}

/// The same tools over HTTP. Without sessions, so that clients do not notice a restart.
pub fn over_http() -> StreamableHttpService<Server, LocalSessionManager> {
    // The dashboard checks the host for both.
    let config =
        StreamableHttpServerConfig::default().with_legacy_session_mode(false).disable_allowed_hosts();
    StreamableHttpService::new(
        || Ok(Server { router: Server::tool_router() }),
        Arc::<LocalSessionManager>::default(),
        config,
    )
}

#[tokio::main]
pub async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    // What a custom template starts from. Kept up to date with the program.
    match Store::open()
        .and_then(|s| Ok(std::fs::write(s.home.join("reports/template.html"), report::TEMPLATE)?))
    {
        Ok(()) => {}
        Err(e) => eprintln!("the standard template was not written: {e}"),
    }
    let server = Server { router: Server::tool_router() };
    server.serve(rmcp::transport::stdio()).await?.waiting().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_shortened() {
        let mut value = json!({ "a": [0.123456789, 1234567.89, 0.0, 3, f64::NAN], "b": -12.3456789 });
        shorten(&mut value);
        assert_eq!(value, json!({ "a": [0.123457, 1234568, 0, 3, null], "b": -12.3457 }));
    }

    #[test]
    fn a_panic_is_an_error() {
        assert_eq!(caught(|| panic!("on purpose")).unwrap_err().kind, "internal");
    }
}
