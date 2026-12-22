//! The folder with everything the user has made: a SQLite list, and the files it names.

use std::fs::{self, File};
use std::path::PathBuf;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::error::{Error, Result};

const SCHEMA: &str = "
CREATE TABLE projects (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL
);
CREATE TABLE datasets (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    name TEXT NOT NULL,
    file TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    mapping_json TEXT NOT NULL,
    summary_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE TABLE runs (
    id TEXT PRIMARY KEY,
    dataset_id TEXT NOT NULL REFERENCES datasets(id),
    name TEXT NOT NULL,
    spec_json TEXT NOT NULL,
    sampling_json TEXT NOT NULL,
    status TEXT NOT NULL
        CHECK (status IN ('starting', 'running', 'succeeded', 'failed', 'cancelled', 'interrupted')),
    phase TEXT,
    done INTEGER NOT NULL DEFAULT 0,
    total INTEGER NOT NULL DEFAULT 0,
    cancel_requested INTEGER NOT NULL DEFAULT 0,
    error TEXT,
    created_at TEXT NOT NULL,
    finished_at TEXT
);
CREATE UNIQUE INDEX one_active_run ON runs((1)) WHERE status IN ('starting', 'running');
CREATE TABLE models (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL UNIQUE REFERENCES runs(id),
    file TEXT NOT NULL,
    summary_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE TABLE tool_calls (
    id INTEGER PRIMARY KEY,
    tool TEXT NOT NULL,
    started_at TEXT NOT NULL,
    duration_ms INTEGER NOT NULL,
    error_kind TEXT
);
PRAGMA user_version = 1;
";

/// The current time in SQL, as in every `*_at` column.
pub const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%SZ', 'now')";

pub struct Store {
    pub home: PathBuf,
    pub db: Connection,
}

impl Store {
    /// In `MERIDIAN_HOME`, or else in `~/Meridian`.
    pub fn open() -> Result<Self> {
        let home = match std::env::var_os("MERIDIAN_HOME").filter(|h| !h.is_empty()) {
            Some(home) => PathBuf::from(home),
            None => std::env::home_dir()
                .ok_or_else(|| Error::new("storage", "the home folder is unknown; set MERIDIAN_HOME"))?
                .join("Meridian"),
        };
        for folder in ["inbox", "datasets", "models", "reports", "runs"] {
            fs::create_dir_all(home.join(folder))?;
        }
        let mut db = Connection::open(home.join("meridian.db"))?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "foreign_keys", true)?;
        // Two processes may both find a new file.
        let setup = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        match setup.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? {
            0 => setup.execute_batch(SCHEMA)?,
            1 => {}
            _ => return Err(Error::new("storage", "the data is from a newer version of this program")),
        }
        setup.commit()?;
        Ok(Store { home, db })
    }

    /// A row by its ID. `what` is the name of the ID in the tools.
    pub fn find<T>(
        &self,
        what: &str,
        sql: &str,
        id: &str,
        read: impl FnOnce(&Row) -> rusqlite::Result<T>,
    ) -> Result<T> {
        let row = self.db.query_row(sql, [id], read).optional()?;
        row.ok_or_else(|| Error::new("not_found", format!("there is no {what} `{id}`; see list_items")))
    }

    /// The run that is starting or running, after noting any that died.
    pub fn active_run(&self) -> Result<Option<String>> {
        // A process that is starting may not have its lock yet.
        let sql = format!(
            "SELECT id, status = 'starting' AND unixepoch({NOW}) - unixepoch(created_at) < 10
             FROM runs WHERE status IN ('starting', 'running')"
        );
        let read = |r: &Row| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?));
        let Some((id, is_new)) = self.db.query_row(&sql, [], read).optional()? else { return Ok(None) };
        if is_new || self.lock(&format!("runs/{id}.lock"))?.is_none() {
            return Ok(Some(id));
        }
        self.db.execute(
            &format!(
                "UPDATE runs SET status = 'interrupted', finished_at = {NOW}
                 WHERE id = ?1 AND status IN ('starting', 'running')"
            ),
            [&id],
        )?;
        Ok(None)
    }

    /// Held by a process, such as that of a run, for as long as it lives. `None` if it is.
    pub fn lock(&self, file: &str) -> Result<Option<File>> {
        let file = File::create(self.home.join(file))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(fs::TryLockError::WouldBlock) => Ok(None),
            Err(fs::TryLockError::Error(e)) => Err(e.into()),
        }
    }

    pub fn record_call(&self, tool: &str, duration: Duration, error_kind: Option<&str>) -> Result<()> {
        self.db.execute(
            "INSERT INTO tool_calls (tool, started_at, duration_ms, error_kind)
             VALUES (?1, strftime('%Y-%m-%dT%H:%M:%SZ', 'now', ?2), ?3, ?4)",
            params![
                tool,
                format!("-{} seconds", duration.as_secs_f64()),
                duration.as_millis() as i64,
                error_kind
            ],
        )?;
        Ok(())
    }

    /// Reports are files alone: `<id>-<time>.html` with the id of a model, or of a dataset if
    /// it is on the data before the fit. Most have a `.pptx` of the same name.
    fn reports(&self, project_id: Option<&str>) -> Result<Vec<Value>> {
        let models = self.list(Kind::Models, project_id)?.into_iter().map(|m| ("model_id", m));
        let datasets = self.list(Kind::Datasets, project_id)?.into_iter().map(|d| ("dataset_id", d));
        let subjects: Vec<_> = models.chain(datasets).collect();
        let mut out = vec![];
        for entry in fs::read_dir(self.home.join("reports"))? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_on = |s: &&(&str, Value)| s.1["id"].as_str().is_some_and(|id| name.starts_with(id));
            let Some((kind, subject)) = subjects.iter().find(is_on).filter(|_| name.ends_with(".html"))
            else {
                continue;
            };
            let pptx = entry.path().with_extension("pptx");
            let modified = entry.metadata()?.modified()?.duration_since(std::time::UNIX_EPOCH);
            out.push(json!({
                "path": entry.path(),
                "pptx_path": pptx.exists().then_some(pptx),
                *kind: subject["id"],
                "name": subject["name"],
                "created_at": self.time(modified.unwrap_or_default().as_secs())?,
            }));
        }
        out.sort_by_key(|r| std::cmp::Reverse(r["created_at"].to_string()));
        Ok(out)
    }

    /// In the format of the `*_at` columns.
    pub fn time(&self, seconds: u64) -> Result<String> {
        let sql = "SELECT strftime('%Y-%m-%dT%H:%M:%SZ', ?1, 'unixepoch')";
        Ok(self.db.query_row(sql, [seconds as i64], |r| r.get(0))?)
    }

    /// Everything of a kind, newest first.
    pub fn list(&self, kind: Kind, project_id: Option<&str>) -> Result<Vec<Value>> {
        let of_project = "(?1 IS NULL OR d.project_id = ?1)";
        let sql = match kind {
            Kind::Reports => return self.reports(project_id),
            Kind::Projects => "SELECT id, name, created_at FROM projects WHERE ?1 IS NULL OR id = ?1
                 ORDER BY created_at DESC"
                .to_string(),
            Kind::Datasets => format!(
                "SELECT d.id, d.name, d.created_at, d.project_id, d.summary_json AS summary
                 FROM datasets d WHERE {of_project} ORDER BY d.created_at DESC"
            ),
            Kind::Runs => format!(
                "SELECT r.id, r.name, r.created_at, r.dataset_id, r.status, m.id AS model_id
                 FROM runs r JOIN datasets d ON d.id = r.dataset_id LEFT JOIN models m ON m.run_id = r.id
                 WHERE {of_project} ORDER BY r.created_at DESC"
            ),
            Kind::Models => format!(
                "SELECT m.id, r.name, m.created_at, r.dataset_id, m.summary_json AS summary
                 FROM models m JOIN runs r ON r.id = m.run_id JOIN datasets d ON d.id = r.dataset_id
                 WHERE {of_project} ORDER BY m.created_at DESC"
            ),
        };
        self.active_run()?;
        let mut query = self.db.prepare(&sql)?;
        let names: Vec<String> = query.column_names().map(String::from).collect();
        let row = |r: &Row| {
            let mut out = json!({});
            for (i, name) in names.iter().enumerate() {
                let text: Option<String> = r.get(i)?;
                let summary =
                    |t: &String| (name == "summary").then(|| serde_json::from_str(t).ok()).flatten();
                out[name] = text.as_ref().and_then(summary).unwrap_or(json!(text));
            }
            Ok(out)
        };
        Ok(query.query_map([project_id], row)?.collect::<rusqlite::Result<_>>()?)
    }
}

#[derive(Debug, Clone, Copy, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Projects,
    Datasets,
    Runs,
    Models,
    Reports,
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Reads a `*_json` column.
pub fn from_json<T: DeserializeOwned>(text: &str) -> Result<T> {
    Ok(serde_json::from_str(text)?)
}
