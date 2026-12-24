//! Reports on a model, and on a dataset before the fit: an HTML file with the data inside,
//! and a PowerPoint file with the same pages.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use meridian::analysis::Scope;
use meridian::data::{Columns, InputData};
use meridian::eda::Eda;
use meridian::optimize::optimize;
use serde_json::{Map, Value, json};

use crate::dashboard::SITE;
use crate::dataset::{Dataset, allowed};
use crate::error::{Error, Result};
use crate::fit::{Fitted, Spec};
use crate::pages::{Words, eda as before_fit, results};
use crate::pptx;
use crate::slide::{Page, fit};
use crate::store::{Store, from_json, new_id};
use crate::tools::{
    CreateEdaReport, CreateReport, ExportForPython, ResultKind, eda_stages, options, results as results_of,
    shorten, to_json,
};

pub const TEMPLATE: &str = include_str!("report.html");
const PLACEHOLDER: &str = "{{MERIDIAN_DATA}}";

/// Before everything else, so that a template cannot load files, or send data by request or
/// form. A script can still open another page with data in its address, so a template must
/// come from someone the user trusts.
const HEAD: &str = "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" \
content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data:; \
form-action 'none'; base-uri 'none'\">\n";

pub fn create(store: &Store, args: CreateReport) -> Result<Value> {
    let template = match &args.template_path {
        Some(path) => Some(fs::read_to_string(allowed(store, path, "html")?)?),
        None => None,
    };
    let (id, names, currency) = (args.model_id.clone(), args.names.clone(), args.currency.clone());
    let mut data = collect(store, args)?;
    let dates = data["time_series"]["dates"].as_array().into_iter().flatten();
    let dates = dates.filter_map(|d| d["time"].as_str().map(String::from)).collect();
    let words = words(&data, names, currency, dates)?;
    let name = data["model"]["name"].as_str().unwrap_or_default().to_string();
    let warning = if results::is_doubtful(&data) { "モデルの確認に不合格あり" } else { "" };
    let pages = results::pages(&data, &words)?;
    write(store, &id, &mut data, pages, &words, ["広告効果レポート", &name, warning], template)
}

pub fn create_eda(store: &Store, args: CreateEdaReport) -> Result<Value> {
    let mut data = collect_eda(store, &args.dataset_id, args.spec)?;
    let dates = from_json(&data["dates"].to_string())?;
    let words = words(&data, args.names, args.currency, dates)?;
    let name = data["dataset"]["name"].as_str().unwrap_or_default().to_string();
    let pages = before_fit::pages(&data, &words)?;
    write(store, &args.dataset_id, &mut data, pages, &words, ["学習前のデータ確認", &name, ""], None)
}

fn words(
    data: &Value,
    names: BTreeMap<String, String>,
    currency: Option<String>,
    dates: Vec<String>,
) -> Result<Words> {
    let columns: Columns = from_json(&data["dataset"]["mapping"].to_string())?;
    let known: Vec<&String> = std::iter::once(&columns.kpi)
        .chain(columns.channels.iter().map(|c| &c.name))
        .chain(columns.organic_media.iter().map(|c| &c.name))
        .chain(&columns.non_media_treatments)
        .chain(&columns.controls)
        .collect();
    if let Some(name) = names.keys().find(|n| !known.contains(n)) {
        let known = known.iter().map(|k| k.as_str()).collect::<Vec<_>>().join(", ");
        return Err(Error::invalid(format!("`names` has `{name}`, which is not one of {known}")));
    }
    Ok(Words {
        currency: currency.unwrap_or_default(),
        names,
        revenue: data["outcome"] == "revenue",
        geos: data["dataset"]["summary"]["n_geos"].as_u64().unwrap_or(1) as usize,
        chosen_geos: from_json::<Option<_>>(&data["geos"].to_string())?.unwrap_or_default(),
        columns,
        dates,
    })
}

/// Both files, or the HTML alone for a template of the user, which has a layout of its own.
fn write(
    store: &Store,
    id: &str,
    data: &mut Value,
    pages: Vec<Page>,
    words: &Words,
    [title, name, warning]: [&str; 3],
    template: Option<String>,
) -> Result<Value> {
    #[cfg(debug_assertions)]
    crate::slide::check(&pages);
    let name_in_footer = fit(name, 13.0, 330.0);
    let footer = format!("{title}　{name_in_footer}　{}、{}", words.place(), words.period());
    data["title"] = json!(format!("{title} {name}"));
    data["footer"] = json!(footer);
    data["warning"] = json!(warning);
    data["pages"] = to_json(&pages);
    let is_own = template.is_some();
    let template = template.as_deref().unwrap_or(TEMPLATE);
    let Some((before, after)) = template.split_once(PLACEHOLDER).filter(|(_, a)| !a.contains(PLACEHOLDER))
    else {
        return Err(Error::invalid(format!(
            "the template must have {PLACEHOLDER} once; see the standard one"
        )));
    };
    // In a script element, only `<` could end the data early.
    let text = data.to_string().replace('<', "\\u003c");
    let path = new_path(store, id, "html")?;
    fs::write(&path, [HEAD, before, &text, after].concat())?;
    let place = |path: &Path| place(path, data["project"]["id"].as_str());
    if is_own {
        return Ok(json!({ "path": place(&path) }));
    }
    let pptx_path = path.with_extension("pptx");
    fs::write(&pptx_path, pptx::write(&pages, &format!("{title} {name}"), &footer, warning))?;
    let n_pages = pages.len();
    Ok(json!({ "path": place(&path), "pptx_path": place(&pptx_path), "n_pages": n_pages }))
}

fn new_path(store: &Store, id: &str, extension: &str) -> Result<PathBuf> {
    let time: String = store.db.query_row("SELECT strftime('%Y%m%dT%H%M%SZ', 'now')", [], |r| r.get(0))?;
    // Two reports of the same second need two names.
    Ok(store.home.join("reports").join(format!("{id}-{time}-{}.{extension}", &new_id()[..4])))
}

/// Over HTTP, a path would be of no use to the caller.
fn place(path: &Path, project_id: Option<&str>) -> Value {
    match (SITE.get(), path.file_name(), project_id) {
        (Some(site), Some(file), Some(project)) => {
            json!(format!("{site}/projects/{project}/reports/{}", file.display()))
        }
        _ => json!(path),
    }
}

/// One file for Python's Meridian for each model, that of the KPI first.
pub fn export(store: &Store, args: ExportForPython) -> Result<Value> {
    let (id, fitted) = match (args.model_id, args.dataset_id, args.spec) {
        (Some(id), None, None) => (id.clone(), Fitted::load(store, &id)?),
        (None, Some(id), spec) => (id.clone(), Fitted::before_fit(store, &id, &spec.unwrap_or_default())?),
        _ => return Err(Error::invalid("give either a model_id, or a dataset_id and its spec")),
    };
    let sql = "SELECT d.project_id FROM datasets d LEFT JOIN runs r ON r.dataset_id = d.id
               LEFT JOIN models m ON m.run_id = r.id WHERE ?1 IN (d.id, m.id)";
    let project: String = store.db.query_row(sql, [&id], |r| r.get(0))?;
    let mediator = fitted.mediator.iter().map(|(name, model, chains)| (name.as_str(), model, chains));
    let mut files = vec![];
    for (name, model, chains) in std::iter::once(("kpi", &fitted.model, &fitted.chains)).chain(mediator) {
        let path = new_path(store, &id, "binpb")?;
        fs::write(&path, model.to_python(chains)?)?;
        files.push(json!({ "model": name, "path": place(&path, Some(&project)) }));
    }
    let data = &fitted.model.data;
    let paid = data.channels.iter().map(|c| (&c.media, &c.frequency));
    let media = paid.chain(data.organic_media.iter().map(|c| (&c.media, &c.frequency)));
    let mut reach = media.filter(|(_, frequency)| frequency.is_some()).flat_map(|(reach, _)| reach);
    let mut out = json!({ "files": files });
    if reach.any(|r| r.fract() != 0.0) {
        out["warning"] = json!(
            "the format has whole numbers for reach, so it was rounded: results in Python may differ a little, \
             and much if reach is in a unit such as thousands"
        );
    }
    Ok(out)
}

/// What a report on a dataset before the fit can show.
fn collect_eda(store: &Store, dataset_id: &str, spec: Spec) -> Result<Value> {
    let sql = "SELECT d.name, d.summary_json, d.mapping_json, p.id, p.name
               FROM datasets d JOIN projects p ON p.id = d.project_id WHERE d.id = ?1";
    let read =
        |r: &rusqlite::Row| (0..5).map(|i| r.get::<_, String>(i)).collect::<rusqlite::Result<Vec<_>>>();
    let row = store.find("dataset", sql, dataset_id, read)?;
    let created_at: String =
        store.db.query_row(&format!("SELECT {}", crate::store::NOW), [], |r| r.get(0))?;
    let data = Dataset::load(store, dataset_id)?.data()?;
    let mut out = json!({
        "created_at": created_at,
        "engine": engine(),
        "project": { "id": row[3], "name": row[4] },
        "dataset": {
            "id": dataset_id,
            "name": row[0],
            "summary": from_json::<Value>(&row[1])?,
            "mapping": from_json::<Value>(&row[2])?,
        },
        "spec": to_json(&spec),
        "outcome": if data.revenue_per_kpi.is_some() { "revenue" } else { "kpi" },
        "dates": data.times,
        "series": totals(&data),
    });
    out["models"] = json!(explored(data, spec)?);
    shorten(&mut out);
    Ok(out)
}

/// `run_eda` by model, with the statistics behind it.
fn explored(data: InputData, spec: Spec) -> Result<Vec<Value>> {
    let stages = eda_stages(data, spec)?.into_iter().map(|(mut out, eda)| {
        out.as_object_mut().expect("an object").extend(details(&eda));
        out
    });
    Ok(stages.collect())
}

/// By date, over all geos.
fn totals(data: &InputData) -> Vec<Value> {
    let n = data.times.len();
    // A series of media starts earlier than the others.
    let by_date = |x: &[f64]| -> Vec<f64> {
        let geos = || x.chunks(x.len() / data.geos.len());
        (0..n).map(|t| geos().map(|g| g[g.len() - n + t]).sum()).collect()
    };
    let product = |x: &[f64], y: &[f64]| -> Vec<f64> { x.iter().zip(y).map(|(x, y)| x * y).collect() };
    let outcome = data.revenue_per_kpi.as_ref().map_or_else(|| data.kpi.clone(), |r| product(&data.kpi, r));
    let mut out = vec![json!({ "role": "outcome", "name": "KPI", "values": by_date(&outcome) })];
    let mut add = |role, name: &str, x: &[f64]| {
        out.push(json!({ "role": role, "name": name, "values": by_date(x) }));
    };
    data.channels.iter().for_each(|c| add("spend", &c.name, &c.spend));
    for c in &data.organic_media {
        let impressions = c.frequency.as_ref().map(|f| product(&c.media, f));
        add("organic_media", &c.name, impressions.as_ref().unwrap_or(&c.media));
    }
    data.non_media_treatments.iter().for_each(|t| add("treatment", &t.name, &t.values));
    data.controls.iter().for_each(|c| add("control", &c.name, &c.values));
    out
}

/// The statistics behind the findings, without those of single geos.
fn details(eda: &Eda) -> Map<String, Value> {
    let correlation = &eda.correlation[0].value;
    let n = eda.variables.len();
    // Largest of all geos. A NaN is of a constant variable and loses to any number.
    let worst = |values: &mut dyn Iterator<Item = f64>| values.fold(f64::NAN, f64::max);
    let mut in_geos = eda.correlation[1..]
        .iter()
        .flat_map(|part| (0..n).flat_map(move |i| (0..i).map(move |j| part.value[i][j].abs())));
    let outliers = eda.variability.chunk_by(|a, b| (&a.variable, a.kind) == (&b.variable, b.kind));
    let outliers = outliers.map(|geos| {
        let mut by_date: BTreeMap<&str, usize> = BTreeMap::new();
        for (date, _) in geos.iter().flat_map(|g| &g.outliers) {
            *by_date.entry(date).or_default() += 1;
        }
        let with_some = (0..geos.len()).filter(|g| !geos[*g].outliers.is_empty());
        json!({
            "variable": geos[0].variable,
            "kind": to_json(&geos[0].kind),
            "geos": with_some.collect::<Vec<_>>(),
            "geos_by_date": by_date,
        })
    });
    let cost = eda.cost_per_unit.chunk_by(|a, b| a.channel == b.channel).map(|geos| {
        let mut costs: Vec<f64> = geos.iter().flat_map(|g| g.cost.iter().flatten().copied()).collect();
        costs.sort_by(f64::total_cmp);
        json!({
            "channel": geos[0].channel,
            "median": costs.get(costs.len() / 2),
            "min": costs.first(),
            "max": costs.last(),
            "n_outliers": geos.iter().map(|g| g.outliers.len()).sum::<usize>(),
            "n_inconsistent": geos.iter().map(|g| g.inconsistent.len()).sum::<usize>(),
        })
    });
    let out = json!({
        "n_knots": eda.knots.len(),
        "variables": eda.variables,
        "correlation": to_json(correlation),
        "max_correlation_in_a_geo": worst(&mut in_geos),
        "vif": to_json(&eda.vif[0].value),
        "max_vif_in_a_geo": worst(&mut eda.vif[1..].iter().flat_map(|p| p.value.iter().copied())),
        "kpi_sd": eda.kpi_sd,
        "outliers": outliers.collect::<Vec<_>>(),
        "cost_per_unit": cost.collect::<Vec<_>>(),
        "geo_statistics": to_json(&eda.geo_statistics),
    });
    let Value::Object(out) = out else { unreachable!("an object") };
    out
}

fn engine() -> String {
    format!("meridian-mcp {}(Google Meridian 2.3.0相当)", env!("CARGO_PKG_VERSION"))
}

/// What a report can show. Each part is as in the tool of the same purpose.
fn collect(store: &Store, args: CreateReport) -> Result<Value> {
    let sql = "SELECT r.name, m.created_at, r.dataset_id, r.spec_json, r.sampling_json,
                      d.name, d.summary_json, d.mapping_json, p.id, p.name
               FROM models m JOIN runs r ON r.id = m.run_id JOIN datasets d ON d.id = r.dataset_id
               JOIN projects p ON p.id = d.project_id WHERE m.id = ?1";
    let read =
        |r: &rusqlite::Row| (0..10).map(|i| r.get::<_, String>(i)).collect::<rusqlite::Result<Vec<_>>>();
    let row = store.find("model", sql, &args.model_id, read)?;
    let created_at: String =
        store.db.query_row(&format!("SELECT {}", crate::store::NOW), [], |r| r.get(0))?;
    let data = Dataset::load(store, &row[2])?.data()?;
    let mut out = json!({
           "created_at": created_at,
    "engine": engine(),
           "project": { "id": row[8], "name": row[9] },
           "dataset": {
               "id": row[2],
               "name": row[5],
               "summary": from_json::<Value>(&row[6])?,
               "mapping": from_json::<Value>(&row[7])?,
           },
           "model": { "id": args.model_id, "name": row[0], "created_at": row[1] },
           "spec": from_json::<Value>(&row[3])?,
           "sampling": from_json::<Value>(&row[4])?,
           "period": to_json(&args.period),
           "geos": to_json(&args.geos),
           "outcome": if data.revenue_per_kpi.is_some() { "revenue" } else { "kpi" },
       });
    let has_frequency = data.channels.iter().any(|c| c.frequency.is_some());
    out["eda"] = json!({ "models": explored(data, from_json(&row[3])?)? });

    let fitted = Fitted::load(store, &args.model_id)?;
    let scope = Scope { geos: args.geos, ..args.period.into() };
    let mut kinds = vec![
        ("channels", ResultKind::Channels),
        ("response_curves", ResultKind::ResponseCurves),
        ("time_series", ResultKind::TimeSeries),
        ("health", ResultKind::Health),
    ];
    if has_frequency {
        kinds.push(("frequency", ResultKind::Frequency));
    }
    if fitted.mediator.is_some() {
        kinds.push(("full_funnel", ResultKind::FullFunnel));
    }
    for (name, kind) in kinds {
        out[name] = results_of(&fitted, kind, &scope)?;
    }
    if let Some(budget) = args.optimize {
        out["optimize"] = to_json(&budget);
        let analyzer = fitted.analyzer()?;
        let channels = analyzer.paid_channels();
        let mut options = options(budget, &channels)?;
        // The pages name only the geos of the report.
        if options.scope.geos.is_some() && options.scope.geos != scope.geos {
            return Err(Error::invalid("give the geos of the budget as `geos` of the report"));
        }
        options.scope.geos = scope.geos;
        // The period of the report, unless the budget has its own.
        options.scope.start = options.scope.start.or(scope.start);
        options.scope.end = options.scope.end.or(scope.end);
        let falls = options.max_decrease.iter().flatten();
        let change: Vec<_> = falls.zip(options.max_increase.iter().flatten()).collect();
        out["optimize"]["max_change"] = json!(change);
        let (start, end) = (&options.scope.start, &options.scope.end);
        let within =
            |t: &&String| start.as_ref().is_none_or(|s| *t >= s) && end.as_ref().is_none_or(|e| *t <= e);
        let mut dates = fitted.model.data.times.iter().filter(within);
        let first = dates.next();
        out["optimize"]["dates"] = json!([first, dates.next_back().or(first)]);
        out["optimization"] = to_json(&optimize(&analyzer, &options)?);
    }
    shorten(&mut out);
    Ok(out)
}
