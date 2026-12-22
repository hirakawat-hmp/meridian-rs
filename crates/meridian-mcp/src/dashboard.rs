//! Pages in the browser: projects, runs and reports. A process of its own serves them, on
//! this computer alone, so that they stay when Claude closes.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{fs, thread};

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{Method, StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Router, serve};
use meridian::analysis::{ChangingEffect, Scope, SpendGrid};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::dataset::Dataset;
use crate::error::{Error, Result};
use crate::fit::Fitted;
use crate::store::{Kind, Store, from_json, new_id};
use crate::tools::{Optimize, Period, budget, shorten, to_json};
use crate::{fit, process, tools};

const PAGE: &str = include_str!("dashboard.html");
const PORT: u16 = 47800;
const IDLE: Duration = Duration::from_secs(30 * 60);
const MAX_UPLOAD: usize = 200 << 20;

const PAGE_POLICY: &str = "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; \
    connect-src 'self'; form-action 'none'; base-uri 'none'; frame-ancestors 'none'";
/// The sandbox takes this server's origin away from the scripts of a report.
const REPORT_POLICY: &str = "sandbox allow-scripts; default-src 'none'; style-src 'unsafe-inline'; \
    script-src 'unsafe-inline'; img-src data:; form-action 'none'; base-uri 'none'; frame-ancestors 'none'";

/// How others find the process: `ui.json`.
#[derive(Clone, Serialize, Deserialize)]
struct Instance {
    port: u16,
    version: String,
    /// Tells it from another one that took over the port.
    id: String,
}

struct App {
    instance: Instance,
    last_request: Mutex<Instant>,
    /// What the scenario planner used last, newest at the end.
    grids: Mutex<Vec<Planned>>,
}

struct Planned {
    model_id: String,
    period: Period,
    grid: SpendGrid,
}

/// Models with their periods to keep at hand.
const MAX_GRIDS: usize = 4;
/// Of the past spend. As in Meridian's response curves, up to twice.
const MAX_MULTIPLIER: usize = 2;
const STEPS: usize = 20;

/// Opens the pages in the browser, after starting the process if there is none of this version.
pub fn open(store: &Store, project_id: Option<&str>, model_id: Option<&str>) -> Result<Value> {
    let path = match (model_id, project_id) {
        (Some(id), _) => {
            let sql = "SELECT d.project_id FROM models m JOIN runs r ON r.id = m.run_id
                       JOIN datasets d ON d.id = r.dataset_id WHERE m.id = ?1";
            let project = store.find("model", sql, id, |r| r.get::<_, String>(0))?;
            format!("/projects/{project}/models/{id}/scenario")
        }
        (None, Some(id)) => {
            store.find("project", "SELECT id FROM projects WHERE id = ?1", id, |r| r.get::<_, String>(0))?;
            format!("/projects/{id}")
        }
        (None, None) => "/".into(),
    };
    let ours = |i: &Instance| i.version == env!("CARGO_PKG_VERSION");
    let mut running = find(store);
    if !running.as_ref().is_some_and(ours) {
        if let Some(old) = running.take() {
            request(old.port, "POST", "/api/stop");
        }
        process::spawn(store, &["dashboard"], "dashboard.log")?;
        let started = Instant::now();
        while !running.as_ref().is_some_and(ours) {
            if started.elapsed() > Duration::from_secs(15) {
                let log = store.home.join("dashboard.log");
                return Err(Error::new(
                    "storage",
                    format!("the dashboard did not start; see {}", log.display()),
                ));
            }
            thread::sleep(Duration::from_millis(50));
            running = find(store);
        }
    }
    let port = running.map_or(PORT, |i| i.port);
    let url = format!("http://127.0.0.1:{port}{path}");
    // The user can still follow the URL.
    let opened = browse(&url).is_ok();
    Ok(json!({ "url": url, "opened": opened }))
}

/// The process that runs, if any.
fn find(store: &Store) -> Option<Instance> {
    let text = fs::read(store.home.join("ui.json")).ok()?;
    let instance: Instance = serde_json::from_slice(&text).ok()?;
    let answer = request(instance.port, "GET", "/api/instance")?;
    answer.ends_with(&instance.id).then_some(instance)
}

fn request(port: u16, method: &str, path: &str) -> Option<String> {
    let host = format!("127.0.0.1:{port}");
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n\
         Content-Length: 0\r\nConnection: close\r\n\r\n"
    )
    .ok()?;
    let mut answer = String::new();
    // Whatever else has the port may send without an end.
    stream.take(4096).read_to_string(&mut answer).ok()?;
    Some(answer)
}

fn browse(url: &str) -> std::io::Result<()> {
    let mut command = match std::env::var_os("BROWSER").filter(|b| !b.is_empty()) {
        Some(browser) => Command::new(browser),
        None if cfg!(target_os = "macos") => Command::new("open"),
        None if cfg!(windows) => {
            let mut command = Command::new("rundll32");
            command.arg("url.dll,FileProtocolHandler");
            command
        }
        None => Command::new("xdg-open"),
    };
    // Standard output is for MCP messages alone.
    let mut child =
        command.arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    thread::spawn(move || child.wait());
    Ok(())
}

/// What the process does.
#[tokio::main]
pub async fn run() -> Result<()> {
    let store = Store::open()?;
    // The one before may be on its way out.
    let started = Instant::now();
    let _lock = loop {
        if let Some(lock) = store.lock("ui.lock")? {
            break lock;
        }
        if started.elapsed() > Duration::from_secs(5) {
            return Err(Error::new("busy", "another process serves the dashboard already"));
        }
        thread::sleep(Duration::from_millis(50));
    };
    let listener = match tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, PORT)).await {
        Ok(listener) => listener,
        Err(_) => tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?,
    };
    let instance = Instance {
        port: listener.local_addr()?.port(),
        version: env!("CARGO_PKG_VERSION").into(),
        id: new_id(),
    };
    fs::write(store.home.join("ui.json"), serde_json::to_vec(&instance)?)?;
    let app = Arc::new(App { instance, last_request: Mutex::new(Instant::now()), grids: Mutex::default() });
    tokio::spawn({
        let app = app.clone();
        async move {
            // An open page asks for news all the time.
            while app.last_request.lock().is_ok_and(|last| last.elapsed() < IDLE) {
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
            std::process::exit(0);
        }
    });
    let routes = Router::new()
        .route("/", get(page))
        .route("/projects/{id}", get(page))
        .route("/projects/{id}/models/{model_id}/scenario", get(page))
        .route("/projects/{id}/reports/{file}", get(report))
        .route("/api/instance", get(|State(app): State<Arc<App>>| async move { app.instance.id.clone() }))
        .route("/api/projects", get(projects))
        .route("/api/projects/{id}", get(project))
        .route("/api/runs/{id}/cancel", post(cancel))
        .route("/api/inbox/{name}", post(upload).layer(DefaultBodyLimit::max(MAX_UPLOAD)))
        .route("/api/models/{id}", get(model))
        .route("/api/models/{id}/scenario", post(scenario))
        .route("/api/models/{id}/optimize", post(recommend))
        .route("/api/stop", post(stop))
        .layer(from_fn_with_state(app.clone(), guard))
        .with_state(app);
    Ok(serve(listener, routes).await?)
}

async fn guard(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    if !is_ours(&request, app.instance.port) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Ok(mut last) = app.last_request.lock() {
        *last = Instant::now();
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, header::HeaderValue::from_static("nosniff"));
    headers.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    response
}

/// Turns away pages of other sites: those that reach this server by a name of their own, and
/// those that send it something.
fn is_ours(request: &Request, port: u16) -> bool {
    let value = |name| request.headers().get(name).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let host = value(header::HOST);
    let is_read = matches!(*request.method(), Method::GET | Method::HEAD);
    (host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}"))
        && (is_read || value(header::ORIGIN) == format!("http://{host}"))
}

fn answer(work: impl FnOnce(&Store) -> Result<Value>) -> Response {
    let json = [(header::CONTENT_TYPE, "application/json")];
    match Store::open().and_then(|store| work(&store)) {
        Ok(mut value) => {
            shorten(&mut value);
            (json, value.to_string()).into_response()
        }
        Err(e) => (status(&e), json, e.into_json().to_string()).into_response(),
    }
}

fn status(e: &Error) -> StatusCode {
    match e.kind {
        "not_found" => StatusCode::NOT_FOUND,
        "invalid_input" => StatusCode::BAD_REQUEST,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

async fn page() -> Response {
    ([(header::CONTENT_SECURITY_POLICY, PAGE_POLICY)], Html(PAGE)).into_response()
}

async fn projects() -> Response {
    answer(|store| {
        let mut projects = store.list(Kind::Projects, None)?;
        for project in &mut projects {
            let id = project["id"].as_str().map(String::from);
            let count = |kind| store.list(kind, id.as_deref()).map(|l| l.len());
            let (n_datasets, n_reports) = (count(Kind::Datasets)?, count(Kind::Reports)?);
            project["n_datasets"] = json!(n_datasets);
            project["n_reports"] = json!(n_reports);
            let runs = store.list(Kind::Runs, id.as_deref())?;
            if let Some(run) = runs.iter().find(|r| r["status"] == "running" || r["status"] == "starting") {
                let progress = tools::run_status(store, run["id"].as_str().unwrap_or_default())?;
                let number = |field: &str| progress[field].as_f64().unwrap_or(0.0);
                project["running"] = json!((100.0 * number("done") / number("total").max(1.0)).floor());
            }
        }
        Ok(json!(projects))
    })
}

async fn project(Path(id): Path<String>) -> Response {
    answer(|store| {
        let project = store.list(Kind::Projects, Some(&id))?.pop();
        let project = project.ok_or_else(|| Error::new("not_found", "there is no such project"))?;
        let mut runs = store.list(Kind::Runs, Some(&id))?;
        for run in &mut runs {
            let progress = tools::run_status(store, run["id"].as_str().unwrap_or_default())?;
            for field in ["phase", "done", "total", "error"] {
                run[field] = progress[field].clone();
            }
        }
        Ok(json!({
            "project": project,
            "datasets": store.list(Kind::Datasets, Some(&id))?,
            "runs": runs,
            "models": store.list(Kind::Models, Some(&id))?,
            "reports": store.list(Kind::Reports, Some(&id))?,
        }))
    })
}

async fn report(Path((id, file)): Path<(String, String)>) -> Response {
    let read = |store: &Store| {
        // Only names from the list, so that no path can lead elsewhere.
        let reports = store.list(Kind::Reports, Some(&id))?;
        let path = store.home.join("reports").join(&file);
        if !reports.iter().any(|r| [&r["path"], &r["pptx_path"]].contains(&&json!(path))) {
            return Err(Error::new("not_found", "there is no such report"));
        }
        Ok(fs::read(path)?)
    };
    match Store::open().and_then(|store| read(&store)) {
        Ok(pptx) if file.ends_with(".pptx") => {
            let kind = "application/vnd.openxmlformats-officedocument.presentationml.presentation";
            ([(header::CONTENT_TYPE, kind), (header::CONTENT_DISPOSITION, "attachment")], pptx)
                .into_response()
        }
        Ok(html) => ([(header::CONTENT_SECURITY_POLICY, REPORT_POLICY)], Html(html)).into_response(),
        Err(e) => (status(&e), e.message).into_response(),
    }
}

async fn cancel(Path(id): Path<String>) -> Response {
    answer(|store| {
        fit::cancel(store, &id)?;
        tools::run_status(store, &id)
    })
}

/// Puts a CSV file where Claude can find it.
async fn upload(Path(name): Path<String>, body: Bytes) -> Response {
    answer(|store| {
        let stem = name.strip_suffix(".csv").or(name.strip_suffix(".CSV")).unwrap_or_default();
        let odd = |c: char| c.is_control() || r#"/\:*?"<>|"#.contains(c);
        if stem.is_empty() || stem.starts_with('.') || stem.contains(odd) {
            return Err(Error::invalid("give a .csv file whose name has no special characters"));
        }
        // Never over a file that is there.
        for n in 1.. {
            let name = if n == 1 { format!("{stem}.csv") } else { format!("{stem}-{n}.csv") };
            let path = store.home.join("inbox").join(&name);
            match fs::File::create_new(&path) {
                Ok(mut file) => {
                    file.write_all(&body)?;
                    return Ok(json!({ "name": name, "path": path }));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        unreachable!("some number is free")
    })
}

/// What the scenario planner shows of a model besides the numbers.
async fn model(Path(id): Path<String>) -> Response {
    answer(|store| {
        let sql = "SELECT r.name, r.dataset_id, m.summary_json, p.name, r.spec_json FROM models m
                   JOIN runs r ON r.id = m.run_id JOIN datasets d ON d.id = r.dataset_id
                   JOIN projects p ON p.id = d.project_id WHERE m.id = ?1";
        let read = |r: &rusqlite::Row| Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?]);
        let [name, dataset_id, summary, project, spec]: [String; 5] = store.find("model", sql, &id, read)?;
        let data = Dataset::load(store, &dataset_id)?.data()?;
        let spec: Value = from_json(&spec)?;
        Ok(json!({
            "name": name,
            "project": project,
            "summary": from_json::<Value>(&summary)?,
            "dates": data.times,
            "outcome": if data.revenue_per_kpi.is_some() { "revenue" } else { "kpi" },
            "has_frequency": data.channels.iter().any(|c| c.frequency.is_some()),
            // The scenarios then use the latest effect on all dates, so the first is not the past.
            "has_changepoints": spec["model"]["changepoints"].as_object().is_some_and(|c| !c.is_empty()),
        }))
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    #[serde(default)]
    period: Period,
    /// By channel, of the past spend. Left out, all are 1.
    multipliers: Option<Vec<f64>>,
}

/// The past and a plan. The first call for a model and period takes seconds, others none.
async fn scenario(State(app): State<Arc<App>>, Path(id): Path<String>, body: Bytes) -> Response {
    let work = |store: &Store| {
        let plan: Plan = serde_json::from_slice(&body).map_err(|e| Error::invalid(e.to_string()))?;
        // Others wait, as they would want the same one.
        let mut grids = app.grids.lock().unwrap_or_else(|e| e.into_inner());
        let planned = match grids.iter().position(|g| g.model_id == id && g.period == plan.period) {
            Some(i) => grids.remove(i),
            None => {
                let multipliers: Vec<f64> =
                    (0..=MAX_MULTIPLIER * STEPS).map(|i| i as f64 / STEPS as f64).collect();
                let fitted = Fitted::load(store, &id)?;
                // As the recommended budget.
                let analyzer = fitted.analyzer()?.with_effect(&ChangingEffect::default())?;
                let grid = analyzer.spend_grid(&Scope::from(plan.period.clone()), &multipliers)?;
                Planned { model_id: id.clone(), period: plan.period, grid }
            }
        };
        let past = vec![1.0; planned.grid.channels.len()];
        let out = planned.grid.at(&past).and_then(|before| {
            let after = planned.grid.at(plan.multipliers.as_ref().unwrap_or(&past))?;
            Ok(json!({ "past": to_json(&before), "plan": to_json(&after) }))
        });
        if grids.len() == MAX_GRIDS {
            grids.remove(0);
        }
        grids.push(planned);
        Ok(out?)
    };
    tokio::task::block_in_place(|| answer(work))
}

/// The same as optimize_budget.
async fn recommend(Path(id): Path<String>, body: Bytes) -> Response {
    let work = |store: &Store| {
        let args: Optimize = serde_json::from_slice(&body).map_err(|e| Error::invalid(e.to_string()))?;
        budget(&Fitted::load(store, &id)?, args, None)
    };
    tokio::task::block_in_place(|| answer(work))
}

async fn stop() -> StatusCode {
    tokio::spawn(async {
        // After the answer.
        tokio::time::sleep(Duration::from_millis(200)).await;
        std::process::exit(0);
    });
    StatusCode::NO_CONTENT
}
