//! Reports: an HTML file with the results of a model inside.

use std::fs;

use meridian::analysis::Scope;
use meridian::optimize::optimize;
use serde_json::{Value, json};

use crate::dataset::{Dataset, allowed};
use crate::error::{Error, Result};
use crate::fit::{Fitted, Spec};
use crate::store::{Store, from_json, new_id};
use crate::tools::{CreateReport, ResultKind, eda, options, results, shorten, to_json};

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
        Some(path) => fs::read_to_string(allowed(store, path, "html")?)?,
        None => TEMPLATE.to_string(),
    };
    let Some((before, after)) = template.split_once(PLACEHOLDER).filter(|(_, a)| !a.contains(PLACEHOLDER))
    else {
        return Err(Error::invalid(format!(
            "the template must have {PLACEHOLDER} once; see the standard one"
        )));
    };
    let model_id = args.model_id.clone();
    // In a script element, only `<` could end the data early.
    let data = collect(store, args)?.to_string().replace('<', "\\u003c");
    let time: String = store.db.query_row("SELECT strftime('%Y%m%dT%H%M%SZ', 'now')", [], |r| r.get(0))?;
    // Two reports of the same second need two names.
    let path = store.home.join(format!("reports/{model_id}-{time}-{}.html", &new_id()[..4]));
    fs::write(&path, [HEAD, before, &data, after].concat())?;
    Ok(json!({ "path": path }))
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
        "engine": format!("meridian-mcp {}(Google Meridian 2.3.0相当)", env!("CARGO_PKG_VERSION")),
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
        "outcome": if data.revenue_per_kpi.is_some() { "revenue" } else { "kpi" },
    });
    let has_frequency = data.channels.iter().any(|c| c.frequency.is_some());
    out["eda"] = eda(data, from_json::<Spec>(&row[3])?)?;

    let fitted = Fitted::load(store, &args.model_id)?;
    let scope = Scope::from(args.period);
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
        out[name] = results(&fitted, kind, &scope)?;
    }
    if let Some(budget) = args.optimize {
        out["optimize"] = to_json(&budget);
        let analyzer = fitted.analyzer()?;
        let channels = analyzer.paid_channels();
        let mut options = options(budget, &channels)?;
        // The period of the report, unless the budget has its own.
        options.scope.start = options.scope.start.or(scope.start);
        options.scope.end = options.scope.end.or(scope.end);
        out["optimization"] = to_json(&optimize(&analyzer, &options)?);
    }
    shorten(&mut out);
    Ok(out)
}
