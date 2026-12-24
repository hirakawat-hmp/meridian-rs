//! Talks to the program as Claude does: JSON-RPC messages, one per line.

use std::io::{BufRead, BufReader, Lines, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

struct Server {
    child: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
    last_id: u64,
}

impl Server {
    fn start(home: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_meridian-mcp"))
            .env("MERIDIAN_HOME", home)
            .env("MERIDIAN_DATA_DIR", data_dir())
            .env_remove("CLAUDE_PROJECT_DIR")
            // Takes the URL and does nothing.
            .env("BROWSER", "true")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut server = Server { child, input, output, last_id: 0 };
        server.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "0" },
            }),
        );
        server.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        server
    }

    fn send(&mut self, message: Value) {
        writeln!(self.input, "{message}").unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.last_id += 1;
        let id = self.last_id;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            let message: Value = serde_json::from_str(&self.output.next().unwrap().unwrap()).unwrap();
            if message["id"] == id {
                return message["result"].clone();
            }
        }
    }

    /// The result and whether it is an error.
    fn call(&mut self, tool: &str, arguments: Value) -> (Value, bool) {
        let result = self.request("tools/call", json!({ "name": tool, "arguments": arguments }));
        let failed = result["isError"].as_bool().unwrap_or(false);
        let content = result.get("structuredContent").unwrap_or(&result["content"][0]["text"]);
        (content.clone(), failed)
    }

    fn ok(&mut self, tool: &str, arguments: Value) -> Value {
        let (result, failed) = self.call(tool, arguments);
        assert!(!failed, "{tool}: {result}");
        result
    }

    fn error(&mut self, tool: &str, arguments: Value) -> Value {
        let (result, failed) = self.call(tool, arguments);
        assert!(failed, "{tool}: {result}");
        result
    }

    fn wait(&mut self, run_id: &Value) -> Value {
        let started = Instant::now();
        loop {
            let run = self.ok("get_run", json!({ "run_id": run_id }));
            if run["status"] != "running" && run["status"] != "starting" {
                return run;
            }
            assert!(started.elapsed() < Duration::from_secs(120), "{run}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The dashboard process, which would outlive the test.
struct Dashboard {
    host: String,
}

impl Dashboard {
    /// Status, headers and body.
    fn send(&self, line: &str, host: &str, headers: &str, body: &str) -> (u16, String, String) {
        let mut stream = TcpStream::connect(&self.host).unwrap();
        let length = body.len();
        write!(
            stream,
            "{line} HTTP/1.1\r\nHost: {host}\r\n{headers}\r\nContent-Length: {length}\r\n\
             Connection: close\r\n\r\n{body}"
        )
        .unwrap();
        let mut answer = vec![];
        stream.read_to_end(&mut answer).unwrap();
        let answer = String::from_utf8_lossy(&answer);
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        (head[9..12].parse().unwrap(), head.to_string(), body.to_string())
    }

    fn own(&self, line: &str, body: &str) -> (u16, String, String) {
        self.send(line, &self.host, &format!("Origin: http://{}", self.host), body)
    }
}

impl Drop for Dashboard {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            assert_eq!(self.own("POST /api/stop", "").0, 204);
        }
    }
}

fn open_dashboard(server: &mut Server, args: Value) -> Dashboard {
    let url = server.ok("open_dashboard", args)["url"].as_str().unwrap().to_string();
    Dashboard { host: url.split('/').nth(2).unwrap().to_string() }
}

fn data_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../meridian/tests/data")
}

fn new_home(name: &str) -> PathBuf {
    let home = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&home);
    home
}

fn channel(name: &str) -> Value {
    json!({ "name": name, "media": format!("{name}_impression"), "spend": format!("{name}_spend") })
}

fn funnel_mapping() -> Value {
    json!({
        "geo": "geo", "time": "time", "population": "population",
        "kpi": "conversions", "kpi_type": "non_revenue", "revenue_per_kpi": "revenue_per_conversion",
        "controls": ["GenericGQV_control"],
        "channels": (["PerformanceNative", "PerformanceDisplay", "AwarenessVideo"].map(channel)),
        "organic_media": [{ "name": "Branded", "media": "BrandedGQV_control" }],
    })
}

fn sampling(n_keep: usize) -> Value {
    json!({ "n_chains": 2, "n_tune": 60, "n_keep": n_keep })
}

fn register(server: &mut Server) -> Value {
    let path = data_dir().join("geo_full_funnel_data.csv");
    let args = json!({ "project": "Demo", "path": path, "name": "Funnel", "mapping": funnel_mapping() });
    server.ok("register_dataset", args)["dataset_id"].clone()
}

#[test]
fn a_funnel_from_file_to_budget() {
    let home = new_home("funnel");
    let mut server = Server::start(&home);
    let tools = server.request("tools/list", json!({}));
    assert_eq!(tools["tools"].as_array().unwrap().len(), 15);

    let files = server.ok("find_csv", json!({}));
    let funnel = |f: &&Value| f["path"].as_str().unwrap().ends_with("geo_full_funnel_data.csv");
    let path = files["files"].as_array().unwrap().iter().find(funnel).unwrap()["path"].clone();
    let preview = server.ok("preview_file", json!({ "path": path }));
    assert_eq!(preview["first_rows"].as_array().unwrap().len(), 5);
    assert!(
        preview["columns"].as_array().unwrap().iter().any(|c| c["name"] == "time" && c["type"] == "date")
    );

    let dataset_id = register(&mut server);
    let spec = json!({ "full_funnel": { "mediator": "Branded", "channels": ["AwarenessVideo"] } });
    let eda = server.ok("run_eda", json!({ "dataset_id": dataset_id, "spec": spec }));
    assert_eq!(eda["models"][1]["model"], "Branded");
    assert!(eda["models"][1]["priors"]["contributions"][0][1].is_number(), "{eda}");

    let experiment = json!({ "estimate": 2, "standard_error": 0.6, "kpi_type": "revenue", "spend": 1000,
        "start": "2022-06-06", "end": "2022-07-18" });
    let args = json!({ "dataset_id": dataset_id, "channel": "AwarenessVideo", "experiments": [experiment] });
    let prior = server.ok("prior_from_experiments", args)["prior"].clone();
    let with_prior = json!({ "model": { "priors": { "roi_m": [prior] } } });
    server.ok("run_eda", json!({ "dataset_id": dataset_id, "spec": with_prior }));

    let args = json!({ "dataset_id": dataset_id, "name": "First", "spec": spec, "sampling": sampling(40) });
    let run_id = server.ok("fit_model", args.clone())["run_id"].clone();
    let busy = server.error("fit_model", args);
    assert_eq!((&busy["error"], &busy["run_id"]), (&json!("busy"), &run_id));
    // The fit goes on without the server that started it.
    drop(server);
    let mut server = Server::start(&home);
    let run = server.wait(&run_id);
    assert_eq!(run["status"], "succeeded", "{run}");
    assert_eq!(run["done"], run["total"]);
    let model_id = &run["model_id"];

    for kind in ["channels", "response_curves", "full_funnel", "time_series", "health"] {
        server.ok("get_results", json!({ "model_id": model_id, "kind": kind }));
    }
    let split = server.ok("get_results", json!({ "model_id": model_id, "kind": "full_funnel" }));
    let split = &split["roi"][2];
    let mean = |part: &str| split[part]["mean"].as_f64().unwrap();
    assert_ne!(mean("indirect"), 0.0);
    assert!((mean("indirect") + mean("remaining") - mean("total")).abs() < 1e-4, "{split}");
    // The summary counts the whole funnel too.
    assert_eq!(run["summary"]["roi"][2]["mean"], split["total"]["mean"]);
    let none = server.error("get_results", json!({ "model_id": model_id, "kind": "frequency" }));
    assert_eq!(none["error"], "invalid_input");

    let bounds = json!([{ "max_decrease": 0.5, "max_increase": 0.5 },
        { "channel": "AwarenessVideo", "max_decrease": 0, "max_increase": 0 }]);
    let budget = server.ok("optimize_budget", json!({ "model_id": model_id, "bounds": bounds }));
    let spend = |when: &str, m: usize| budget[when][m]["spend"].clone();
    assert_eq!(spend("before", 2), spend("after", 2));
    assert_ne!(spend("before", 0), spend("after", 0));
    // Of dates to come, by spend alone and for all geos together.
    let mapping = funnel_mapping();
    let channels = mapping["channels"].as_array().unwrap();
    let line = |first: &str, of: &dyn Fn(&Value) -> String| {
        let rest: Vec<String> = channels.iter().map(of).collect();
        format!("{first},{}\n", rest.join(","))
    };
    let spends = line("time", &|c| c["spend"].as_str().unwrap().into());
    let plan = home.join("inbox/plan.csv");
    let rows = ["2030-01-07", "2030-01-14"].map(|date| line(date, &|_| "50000".into()));
    std::fs::write(&plan, spends + &rows.concat()).unwrap();
    let args = json!({ "model_id": model_id, "plan_path": plan });
    let planned = server.ok("optimize_budget", args);
    assert_eq!(planned["before"][0]["spend"], 100_000, "{planned}");
    assert!(planned["before"][2]["incremental_outcome"]["mean"].is_number(), "{planned}");
    let both = json!({ "model_id": model_id, "budget": 1, "target_roi": 1 });
    assert_eq!(server.error("optimize_budget", both)["error"], "invalid_input");

    let unknown = json!({ "model_id": model_id, "target_ROI": 1 });
    assert_eq!(server.error("optimize_budget", unknown)["error"], Value::Null);

    // Every number in a report is that of the tools.
    let args = json!({ "model_id": model_id, "optimize": { "bounds": bounds } });
    let report = server.ok("create_report", args);
    let path = report["path"].as_str().unwrap().to_string();
    let pptx = std::fs::read(report["pptx_path"].as_str().unwrap()).unwrap();
    let html = std::fs::read_to_string(&path).unwrap();
    let start = html.find("id=\"meridian-data\">").unwrap() + "id=\"meridian-data\">".len();
    let embedded = &html[start..start + html[start..].find("</script>").unwrap()];
    assert!(!embedded.contains('<'));
    let data: Value = serde_json::from_str(embedded).unwrap();
    let channels = server.ok("get_results", json!({ "model_id": model_id, "kind": "channels" }));
    assert_eq!((&data["channels"], &data["optimization"]), (&channels, &budget));
    let template = home.join("inbox/own.html");
    std::fs::write(&template, "<title>x</title>").unwrap();
    let args = json!({ "model_id": model_id, "template_path": template });
    assert_eq!(server.error("create_report", args.clone())["error"], "invalid_input");
    std::fs::write(&template, "<p>{{MERIDIAN_DATA}}</p>").unwrap();
    let own = server.ok("create_report", args)["path"].as_str().unwrap().to_string();
    let own = std::fs::read_to_string(own).unwrap();
    assert!(own.starts_with("<!doctype html>") && own.contains("default-src 'none'"));
    let reports = server.ok("list_items", json!({ "kind": "reports" }));
    assert_eq!(reports["items"].as_array().unwrap().len(), 2);

    // Only the standard template has slides.
    let slides = reports["items"].as_array().unwrap().iter().filter_map(|r| r["pptx_path"].as_str());
    assert_eq!(slides.collect::<Vec<_>>(), [report["pptx_path"].as_str().unwrap()]);

    let project = server.ok("list_items", json!({ "kind": "projects" }))["items"][0]["id"].clone();
    let dashboard = open_dashboard(&mut server, json!({ "project_id": project }));
    let project = project.as_str().unwrap();
    let (status, _, body) = dashboard.own(&format!("GET /api/projects/{project}"), "");
    let shown: Value = serde_json::from_str(&body).unwrap();
    assert_eq!((status, &shown["models"][0]["id"]), (200, model_id));
    assert_eq!(shown["reports"], reports["items"]);
    let file = Path::new(&path).file_name().unwrap().to_str().unwrap();
    let (status, head, body) = dashboard.own(&format!("GET /projects/{project}/reports/{file}"), "");
    assert_eq!((status, body), (200, html));
    assert!(head.contains("sandbox allow-scripts;"), "{head}");
    let file = file.replace(".html", ".pptx");
    let (status, head, _) = dashboard.own(&format!("GET /projects/{project}/reports/{file}"), "");
    assert!(status == 200 && head.contains("attachment"), "{head}");
    assert!(head.contains(&format!("content-length: {}", pptx.len())), "{head}");
    for file in ["..%2Fmeridian.db", "template.html"] {
        assert_eq!(dashboard.own(&format!("GET /projects/{project}/reports/{file}"), "").0, 404);
    }

    // For Python. See `reference/export.py` of the engine on what is in the files.
    let export = server.ok("export_for_python", json!({ "model_id": model_id }));
    let models = export["files"].as_array().unwrap().iter().map(|f| &f["model"]);
    assert_eq!(models.collect::<Vec<_>>(), ["kpi", "Branded"]);
    for file in export["files"].as_array().unwrap() {
        assert!(std::fs::metadata(file["path"].as_str().unwrap()).unwrap().len() > 0);
    }
    let neither =
        server.error("export_for_python", json!({ "model_id": model_id, "dataset_id": dataset_id }));
    assert_eq!(neither["error"], "invalid_input");

    // The scenario planner starts from the results, and its advice is that of the tool.
    let post = |what: &str, body: Value| {
        let line = format!("POST /api/models/{}/{what}", model_id.as_str().unwrap());
        let (status, _, body) = dashboard.own(&line, &body.to_string());
        (status, serde_json::from_str::<Value>(&body).unwrap())
    };
    let same = |rows: &Value, of: &Value| {
        for (row, of) in rows.as_array().unwrap().iter().zip(of.as_array().unwrap()) {
            for field in ["channel", "spend", "incremental_outcome", "roi"] {
                assert_eq!(row[field], of[field], "{field}");
            }
        }
    };
    let (status, plan) = post("scenario", json!({}));
    assert_eq!(status, 200, "{plan}");
    same(&plan["past"], &channels["paid"]);
    let (_, plan) = post("scenario", json!({ "multipliers": [0.5, 1, 2] }));
    same(&plan["past"], &channels["paid"]);
    assert_ne!(plan["plan"][0], plan["past"][0]);
    assert_eq!(plan["plan"][1], plan["past"][1]);
    assert_eq!(post("scenario", json!({ "multipliers": [0.5, 1, 2.1] })).0, 400);
    assert_eq!(post("optimize", json!({ "bounds": bounds })), (200, budget));
    let shown = server.ok("open_dashboard", json!({ "model_id": model_id }));
    assert!(shown["url"].as_str().unwrap().ends_with("/scenario"));

    let models = server.ok("list_items", json!({ "kind": "models" }));
    assert_eq!(&models["items"][0]["id"], model_id);
    let db = rusqlite::Connection::open(home.join("meridian.db")).unwrap();
    let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count("SELECT count(*) FROM tool_calls WHERE error_kind = 'busy'"), 1);
    assert_eq!(count("SELECT count(*) FROM tool_calls WHERE tool = 'optimize_budget'"), 4);

    // One budget over two models. They are of the same data, which is worth a warning.
    let args = json!({ "dataset_id": dataset_id, "name": "Second", "sampling": sampling(10) });
    let second = server.ok("fit_model", args)["run_id"].clone();
    let second = server.wait(&second)["model_id"].clone();
    let mut args = json!({ "model_id": model_id, "other_model_ids": [second], "bounds": [
        { "channel": "AwarenessVideo", "max_decrease": 0, "max_increase": 0 }] });
    let joint = server.ok("optimize_budget", args.clone());
    let spend = |rows: &Value, m: usize| rows[m]["spend"].as_f64().unwrap();
    assert_eq!(joint["warnings"].as_array().unwrap().len(), 1, "{joint}");
    assert_eq!(joint["models"][1]["model"], second);
    assert_eq!(spend(&joint["before"], 2), spend(&joint["after"], 2));
    assert_eq!(spend(&joint["after"], 0), 2.0 * spend(&joint["models"][1]["after"], 0));
    args["other_model_ids"] = json!([model_id]);
    let twice = server.error("optimize_budget", args);
    assert!(twice.to_string().contains("given twice"), "{twice}");
}

#[test]
fn a_run_can_be_cancelled_or_die() {
    let home = new_home("cancel");
    let mut server = Server::start(&home);
    let dataset_id = register(&mut server);
    let args = json!({ "dataset_id": dataset_id, "name": "Long", "sampling": sampling(1_000_000) });
    let run_id = server.ok("fit_model", args.clone())["run_id"].clone();
    server.ok("cancel_run", json!({ "run_id": run_id }));
    assert_eq!(server.wait(&run_id)["status"], "cancelled");

    let run_id = server.ok("fit_model", args)["run_id"].clone();
    let dashboard = open_dashboard(&mut server, json!({}));
    let line = format!("POST /api/runs/{}/cancel", run_id.as_str().unwrap());
    // As other sites would.
    let own = format!("Origin: http://{}", dashboard.host);
    assert_eq!(dashboard.send(&line, &dashboard.host, "Origin: http://example.com", "").0, 403);
    assert_eq!(dashboard.send(&line, "example.com", "Origin: http://example.com", "").0, 403);
    assert_eq!(dashboard.send("GET /api/projects", "example.com", &own, "").0, 403);
    let projects: Value = serde_json::from_str(&dashboard.own("GET /api/projects", "").2).unwrap();
    assert!(projects[0]["running"].is_number() && projects[0]["n_datasets"] == 1, "{projects}");
    assert_eq!(dashboard.own(&line, "").0, 200);
    assert_eq!(server.wait(&run_id)["status"], "cancelled");

    // As if the computer had been switched off.
    let db = rusqlite::Connection::open(home.join("meridian.db")).unwrap();
    db.execute("UPDATE runs SET status = 'running' WHERE id = ?1", [run_id.as_str()]).unwrap();
    assert_eq!(server.ok("get_run", json!({ "run_id": run_id }))["status"], "interrupted");
}

#[test]
fn bad_input_is_explained() {
    let home = new_home("bad");
    let mut server = Server::start(&home);
    let outside = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    assert_eq!(server.error("preview_file", json!({ "path": outside }))["error"], "not_allowed");
    assert_eq!(server.error("preview_file", json!({ "path": "/none.csv" }))["error"], "not_found");
    assert_eq!(server.error("get_run", json!({ "run_id": "none" }))["error"], "not_found");
    let wrong =
        server.error("fit_model", json!({ "dataset_id": "none", "name": "x", "spec": { "knots": 1 } }));
    assert!(wrong.to_string().contains("unknown field `knots`"), "{wrong}");

    let csv = "date,sales,tv,tv_cost\n2024-01-01,10,1,5\n2024/01/08,-1,\"1,000\",5\n2024-01-01,3,2,\n";
    let path = home.join("inbox/bad.csv");
    std::fs::write(&path, csv).unwrap();
    let mapping = json!({ "time": "date", "kpi": "sales", "kpi_type": "revenue",
        "channels": [{ "name": "TV", "media": "tv", "spend": "tv_cost" }] });
    let args = json!({ "project": "Demo", "path": path, "name": "Bad", "mapping": mapping });
    let result = server.error("register_dataset", args);
    let found: Vec<_> =
        result["problems"].as_array().unwrap().iter().map(|p| (&p["row"], &p["column"])).collect();
    let expected = json!([[3, "date"], [3, "sales"], [3, "tv"], [4, "date"], [4, "tv_cost"]]);
    assert_eq!(json!(found), expected, "{result}");
    assert_eq!(server.ok("list_items", json!({ "kind": "projects" }))["items"], json!([]));

    // Without the column of the spend, its total is enough.
    let path = home.join("inbox/total.csv");
    std::fs::write(&path, "date,sales,tv\n2024-01-01,10,1\n2024-01-08,12,3\n").unwrap();
    let mut args = json!({ "project": "Demo", "path": path, "name": "Total", "mapping": mapping });
    args["mapping"]["channels"][0]["spend"] = json!({ "sum": 8 });
    let wrong = server.error("register_dataset", args.clone());
    assert!(wrong.to_string().contains("an object with its `total`"), "{wrong}");
    args["mapping"]["channels"][0]["spend"] = json!({ "total": 8 });
    assert_eq!(server.ok("register_dataset", args)["summary"]["total_spend"], 8.0);
}

#[test]
fn the_dashboard_stays_and_takes_files() {
    let home = new_home("dashboard");
    let mut server = Server::start(&home);
    let dashboard = open_dashboard(&mut server, json!({}));
    drop(server);
    let mut server = Server::start(&home);
    assert_eq!(
        server.ok("open_dashboard", json!({}))["url"].as_str().unwrap(),
        format!("http://{}/", dashboard.host)
    );
    assert_eq!(server.error("open_dashboard", json!({ "project_id": "none" }))["error"], "not_found");

    for (name, content) in [("sales.csv", "a\n1\n"), ("sales-2.csv", "a\n2\n")] {
        let (status, _, body) = dashboard.own("POST /api/inbox/sales.csv", content);
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!((status, &body["name"]), (200, &json!(name)));
        assert_eq!(std::fs::read_to_string(home.join("inbox").join(name)).unwrap(), content);
    }
    for name in ["..%2Fx.csv", "x.html", ".csv"] {
        assert_eq!(dashboard.own(&format!("POST /api/inbox/{name}"), "").0, 400);
    }

    // One of another version makes way.
    let text = std::fs::read_to_string(home.join("ui.json")).unwrap();
    let mut old: Value = serde_json::from_str(&text).unwrap();
    old["version"] = json!("0.0.0");
    std::fs::write(home.join("ui.json"), old.to_string()).unwrap();
    std::mem::forget(dashboard);
    let new = open_dashboard(&mut server, json!({}));
    let text = std::fs::read_to_string(home.join("ui.json")).unwrap();
    assert_ne!(serde_json::from_str::<Value>(&text).unwrap()["id"], old["id"]);
    assert_eq!(new.own("GET /", "").0, 200);
}

/// The debug build checks the layout of each page that it writes.
#[test]
fn reports_on_awkward_data() {
    let home = new_home("awkward");
    let mut server = Server::start(&home);
    std::fs::create_dir_all(home.join("inbox")).unwrap();
    let mut names =
        vec!["Brand_Awareness_Connected_TV_National".to_string(), "動画広告（認知・若年層向け）".into()];
    names.extend((2..14).map(|i| format!("media_partner_{i:02}")));
    let funnel = std::fs::read_to_string(data_dir().join("geo_full_funnel_data.csv")).unwrap();
    let date = |cell: &&str| cell.len() == 10 && cell.starts_with("202") && cell.contains('-');
    let dates: Vec<&str> = funnel.lines().skip(1).take(60).filter_map(|l| l.split(',').find(date)).collect();
    // National with a KPI that is no revenue, and by geo with one.
    for (label, geos, names) in [("national", 1, &names[..5]), ("geo", 3, &names[..])] {
        let columns = names.iter().map(|n| format!("{n}_impression,{n}_spend")).collect::<Vec<_>>().join(",");
        let mut csv = format!(
            "geo,time,people,sales,price,値引き率（全店・会員限定を含む）,event,{columns},frequency\n"
        );
        for geo in 0..geos {
            for (week, date) in dates.iter().enumerate() {
                // The third channel never runs in the first weeks, the fourth only in one geo.
                let noise = |k: usize| ((week * 7919 + geo * 104_729 + k * 1299) % 997) as f64 / 997.0;
                let sales: f64 = 5e5 * (geo + 2) as f64 * (1.0 + noise(99));
                let (discount, event) = (0.3 * noise(7), 5.0 - 10.0 * noise(8));
                csv += &format!("g{geo},{date},{},{sales},0.9,{discount},{event}", 1_000_000 * (geo + 1));
                for k in 0..names.len() {
                    let is_off = (k == 2 && week < 9) || (k == 3 && geos > 1 && geo != 1);
                    let media = if is_off { 0.0 } else { 1e6 * noise(k) / (k + 1) as f64 };
                    // In another geo, the fourth only has costs.
                    let fee = if k == 3 && geos > 1 && geo == 0 { 100.0 } else { 0.0 };
                    csv += &format!(",{media},{}", fee + media * (0.01 + 0.001 * noise(k + 50)));
                }
                csv += &format!(",{}\n", 1.0 + 4.0 * noise(20));
            }
        }
        let path = home.join(format!("inbox/{label}.csv"));
        std::fs::write(&path, csv).unwrap();
        let mut channels: Vec<_> = names.iter().map(|n| channel(n)).collect();
        channels[3]["frequency"] = json!("frequency");
        let mut mapping =
            json!({ "time": "time", "kpi": "sales", "kpi_type": "non_revenue", "channels": channels });
        mapping["non_media_treatments"] = json!(["値引き率（全店・会員限定を含む）", "event"]);
        if geos > 1 {
            mapping["geo"] = json!("geo");
            mapping["population"] = json!("people");
            mapping["revenue_per_kpi"] = json!("price");
        }
        let args = json!({ "project": "Demo", "path": path, "name": label.repeat(20), "mapping": mapping });
        let dataset_id = server.ok("register_dataset", args)["dataset_id"].clone();
        let holdout = match geos {
            1 => json!({ "periods": [{ "start": dates[50] }] }),
            _ => json!({ "random": { "ratio": 0.2, "balanced": true } }),
        };
        let baselines = json!({ "event": { "value": 0.5 } });
        let mut model =
            json!({ "knots": { "count": 4 }, "treatment_baselines": baselines, "holdout": holdout });
        if geos > 1 {
            model["roi_calibration"] =
                json!([{ "channels": [names[1]], "start": dates[10], "end": dates[30] }]);
            model["changepoints"] = json!({ &names[0]: [dates[25]] });
        } else {
            model["knots"] = json!("automatic");
            model["positive_total_baseline"] = json!(true);
            model["paid_prior_types"] = json!(["contribution"]);
            model["treatment_prior_types"] = json!(["coefficient"]);
        }
        let spec = json!({ "model": model });
        let args = json!({ "dataset_id": dataset_id, "spec": spec, "currency": "円" });
        let eda = server.ok("create_eda_report", args.clone());
        assert!(eda["n_pages"].as_u64().unwrap() >= 7, "{eda}");
        let mut wrong = args;
        wrong["names"] = json!({ "TV": "テレビ" });
        assert_eq!(server.error("create_eda_report", wrong)["error"], "invalid_input");
        let args = json!({ "dataset_id": dataset_id, "name": label, "spec": spec, "sampling": sampling(20) });
        let run_id = server.ok("fit_model", args)["run_id"].clone();
        let model_id = server.wait(&run_id)["model_id"].clone();
        let channels = server.ok("get_results", json!({ "model_id": model_id, "kind": "channels" }));
        assert_eq!(channels["treatments"][1]["channel"], "event", "{channels}");
        let series = server.ok("get_results", json!({ "model_id": model_id, "kind": "time_series" }));
        let accuracy = &series["accuracy"];
        assert!(accuracy["holdout"]["test"]["geo"]["wmape"].is_number(), "{accuracy}");
        assert!(accuracy["national"]["mape"].is_number(), "{accuracy}");
        let args = json!({ "model_id": model_id, "optimize": {}, "currency": "円" });
        let report = server.ok("create_report", args);
        assert!(std::fs::read(report["pptx_path"].as_str().unwrap()).unwrap().starts_with(b"PK"));
        let html = |report: &Value| std::fs::read_to_string(report["path"].as_str().unwrap()).unwrap();
        assert!(html(&report).contains("学習から外したデータでのずれ"));
        if geos == 1 {
            // Without the held-out weeks.
            let args = json!({ "model_id": model_id, "period": { "end": dates[40] } });
            let report = server.ok("create_report", args);
            assert!(!html(&report).contains("学習から外したデータでのずれ"));
            let args = json!({ "dataset_id": dataset_id, "name": "Second", "sampling": sampling(10) });
            let second = server.ok("fit_model", args)["run_id"].clone();
            let second = server.wait(&second)["model_id"].clone();
            let args = json!({ "model_id": model_id, "other_model_ids": [second] });
            let joint = server.ok("optimize_budget", args);
            assert_eq!(joint["warnings"].as_array().unwrap().len(), 1, "{joint}");
        } else {
            assert!(!html(&report).contains("対象は20"));
            let period = json!({ "start": dates[30], "end": dates[50] });
            let args =
                json!({ "model_id": model_id, "geos": ["g0", "g2"], "optimize": { "period": period } });
            let report = html(&server.ok("create_report", args));
            assert!(report.contains("3地域のうち2地域（g0、g2）"));
            assert!(report.contains("対象は2021年8月23日〜2022年1月10日。"));
            for (geos, n_channels) in [(json!(["g0"]), 0), (json!(["g0", "g1"]), 1)] {
                let args = json!({ "model_id": model_id, "geos": geos, "kind": "frequency" });
                let frequency = server.ok("get_results", args);
                assert_eq!(frequency["channels"].as_array().unwrap().len(), n_channels, "{frequency}");
            }
            let args = json!({ "model_id": model_id, "geos": ["g1"], "optimize": { "geos": ["g0"] } });
            assert_eq!(server.error("create_report", args)["error"], "invalid_input");
            let args = json!({ "model_id": model_id, "geos": ["g0"], "kind": "channels" });
            let spend = &server.ok("get_results", args)["paid"][0]["spend"];
            assert!(spend.as_f64() < channels["paid"][0]["spend"].as_f64(), "{spend}");
            let budget = server.ok("optimize_budget", json!({ "model_id": model_id, "geos": ["g0"] }));
            assert!(budget["frequency"][3].is_null(), "{budget}");
            // The optimizer rounds spend.
            let before = &budget["before"][0]["spend"];
            assert!((before.as_f64().unwrap() / spend.as_f64().unwrap() - 1.0).abs() < 0.01, "{before}");
            let args = json!({ "model_id": model_id, "geos": ["g9"], "kind": "channels" });
            server.error("get_results", args);
        }
    }
    let reports = server.ok("list_items", json!({ "kind": "reports" }));
    let on_data = reports["items"].as_array().unwrap().iter().filter(|r| r["dataset_id"].is_string());
    assert_eq!((on_data.count(), reports["items"].as_array().unwrap().len()), (2, 6));
}

/// Of `serve`, on a free port of this computer.
fn serve(home: &Path, address: &str, settings: &[(&str, &str)]) -> Child {
    Command::new(env!("CARGO_BIN_EXE_meridian-mcp"))
        .args(["serve", address])
        .env("MERIDIAN_HOME", home)
        .env("MERIDIAN_DATA_DIR", data_dir())
        .env_remove("MERIDIAN_TOKEN")
        .env_remove("MERIDIAN_URL")
        .envs(settings.iter().copied())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

#[test]
fn tools_and_pages_over_http() {
    let home = new_home("http");
    assert!(!serve(&home, "0.0.0.0:0", &[]).wait().unwrap().success());
    assert!(!serve(&home, "127.0.0.1:0", &[("MERIDIAN_URL", "example.com")]).wait().unwrap().success());

    let settings = [("MERIDIAN_TOKEN", "secret"), ("MERIDIAN_URL", "https://example.com/")];
    let mut child = serve(&home, "127.0.0.1:0", &settings);
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let (site, address) = line.trim().split_once(' ').unwrap();
    assert_eq!(site, "https://example.com");
    let http = std::mem::ManuallyDrop::new(Dashboard { host: address.into() });

    let bearer = "Accept: application/json, text/event-stream\r\nContent-Type: application/json\r\n\
                  Authorization: Bearer secret";
    let call = |tool: &str, arguments: Value| {
        let params = json!({ "name": tool, "arguments": arguments });
        let message = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params });
        let (status, _, body) = http.send("POST /mcp", "example.com", bearer, &message.to_string());
        assert_eq!(status, 200, "{body}");
        let data = body.lines().find_map(|l| l.strip_prefix("data: {")).unwrap();
        let answer: Value = serde_json::from_str(&format!("{{{data}")).unwrap();
        answer["result"]["structuredContent"].clone()
    };

    // Who may ask, and from where.
    let own = format!("{bearer}\r\nOrigin: http://{address}");
    // `any:secret` and `any:other`
    let (basic, wrong) = ("Authorization: Basic YW55OnNlY3JldA==", "Authorization: Basic YW55Om90aGVy");
    for (line, host, headers, expected) in [
        ("GET /api/projects", address, bearer, 200),
        ("GET /api/projects", "example.com", basic, 200),
        ("GET /api/projects", address, wrong, 401),
        ("GET /", address, "X: x", 401),
        ("POST /mcp", address, "X: x", 401),
        ("POST /mcp", address, "Authorization: Bearer other", 401),
        ("POST /mcp", "example.org", bearer, 403),
        ("POST /mcp", address, &format!("{bearer}\r\nOrigin: https://example.org"), 403),
        ("POST /api/inbox/a.csv", address, bearer, 403),
        ("POST /api/inbox/a.csv", address, &own, 200),
        ("POST /api/stop", address, &own, 404),
    ] {
        assert_eq!(http.send(line, host, headers, "").0, expected, "{line} {host} {headers}");
    }
    let (_, head, _) = http.send("GET /", address, "X: x", "");
    assert!(head.contains("www-authenticate: Basic"), "{head}");

    // Only the inbox can be read, and results name places by URL.
    let source = data_dir().join("geo_full_funnel_data.csv");
    assert_eq!(call("preview_file", json!({ "path": source }))["error"], "not_allowed");
    let csv = std::fs::read_to_string(source).unwrap();
    assert_eq!(http.send("POST /api/inbox/funnel.csv", address, &own, &csv).0, 200);
    let files = call("find_csv", json!({}))["files"].as_array().unwrap().clone();
    assert_eq!(files.len(), 2);
    let path =
        files.iter().find(|f| f["path"].as_str().unwrap().ends_with("funnel.csv")).unwrap()["path"].clone();
    let args = json!({ "project": "Demo", "path": path, "name": "Funnel", "mapping": funnel_mapping() });
    let dataset = call("register_dataset", args);
    let shown = call("open_dashboard", json!({ "project_id": dataset["project_id"] }));
    let page = format!("{site}/projects/{}", dataset["project_id"].as_str().unwrap());
    assert_eq!(shown, json!({ "url": page, "opened": false }));
    let report = call("create_eda_report", json!({ "dataset_id": dataset["dataset_id"] }));
    let export = call("export_for_python", json!({ "dataset_id": dataset["dataset_id"] }));
    for path in [&report["path"], &report["pptx_path"], &export["files"][0]["path"]] {
        let path = path.as_str().unwrap().strip_prefix(site).unwrap();
        assert_eq!(http.send(&format!("GET {path}"), address, bearer, "").0, 200);
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
