//! Finding, checking and registering CSV files.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use meridian::data::{Columns, InputData, KpiType};
use rusqlite::params;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::dashboard::SITE;
use crate::error::{Error, Result};
use crate::store::{NOW, Store, from_json, new_id};

const MAX_FILES: usize = 20;
const MAX_PROBLEMS: usize = 20;
const MAX_DEPTH: usize = 6;

/// Folders whose files may be read, and whether only `meridian-*` ones.
fn folders(store: &Store) -> Vec<(PathBuf, bool)> {
    let of = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let mut candidates = vec![(Some(store.home.join("inbox")), false)];
    // Over HTTP, the caller may be on another computer.
    if SITE.get().is_none() {
        candidates.extend([
            (of("CLAUDE_PROJECT_DIR"), false),
            (of("MERIDIAN_DATA_DIR"), false),
            (std::env::home_dir().map(|h| h.join("Downloads")), true),
        ]);
    }
    let resolved = |(path, prefixed): (Option<PathBuf>, bool)| Some((path?.canonicalize().ok()?, prefixed));
    candidates.into_iter().filter_map(resolved).collect()
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension().and_then(OsStr::to_str).is_some_and(|e| e.eq_ignore_ascii_case(extension))
}

fn has_prefix(path: &Path) -> bool {
    path.file_name().and_then(OsStr::to_str).is_some_and(|n| n.starts_with("meridian-"))
}

/// The real path of a file that may be read.
pub fn allowed(store: &Store, path: &str, extension: &str) -> Result<PathBuf> {
    let refuse = |why: String| Error::new("not_allowed", why);
    let real = Path::new(path).canonicalize().map_err(|e| Error::new("not_found", format!("{path}: {e}")))?;
    if !real.is_file() || !has_extension(&real, extension) {
        return Err(refuse(format!("{path} is not a .{extension} file")));
    }
    let folders = folders(store);
    if folders.iter().any(|(f, prefixed)| real.starts_with(f) && (!prefixed || has_prefix(&real))) {
        return Ok(real);
    }
    let list: Vec<String> = folders
        .iter()
        .map(|(f, prefixed)| format!("{}{}", f.display(), if *prefixed { " (meridian-* only)" } else { "" }))
        .collect();
    Err(refuse(format!("{path} is outside the folders that may be read: {}", list.join(", "))))
}

/// The newest CSV files that may be read.
pub fn find(store: &Store) -> Result<Value> {
    fn walk(folder: &Path, prefixed: bool, depth: usize, out: &mut BTreeMap<PathBuf, (u64, u64)>) {
        // Folders that cannot be read are left out.
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let (path, name) = (entry.path(), entry.file_name());
            let Ok(kind) = entry.file_type() else { continue };
            let skipped =
                name == "node_modules" || name == "target" || name.to_string_lossy().starts_with('.');
            if kind.is_dir() && !skipped && !prefixed && depth < MAX_DEPTH {
                walk(&path, prefixed, depth + 1, out);
            } else if kind.is_file() && has_extension(&path, "csv") && (!prefixed || has_prefix(&path)) {
                let Ok(meta) = entry.metadata() else { continue };
                let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
                out.insert(path, (modified.map_or(0, |d| d.as_secs()), meta.len()));
            }
        }
    }
    let mut files = BTreeMap::new();
    for (folder, prefixed) in folders(store) {
        walk(&folder, prefixed, 0, &mut files);
    }
    let mut files: Vec<_> = files.into_iter().collect();
    files.sort_by_key(|(_, (modified, _))| std::cmp::Reverse(*modified));
    let file = |(path, (modified, size)): (PathBuf, (u64, u64))| -> Result<Value> {
        Ok(json!({ "path": path, "size": size, "modified_at": store.time(modified)? }))
    };
    let files = files.into_iter().take(MAX_FILES).map(file).collect::<Result<Vec<_>>>()?;
    Ok(json!({ "files": files }))
}

/// Rows with their line in the file. Fails on what cannot be read as a table.
fn read_table(bytes: &[u8]) -> Result<(csv::StringRecord, Vec<(u64, csv::StringRecord)>)> {
    let mut reader = csv::Reader::from_reader(bytes);
    let explain = |e: csv::Error| match e.kind() {
        csv::ErrorKind::Utf8 { .. } => Error::invalid("the CSV is not in UTF-8; convert it first"),
        _ => Error::invalid(format!("the CSV cannot be read: {e}")),
    };
    let headers = reader.headers().map_err(explain)?.clone();
    let rows = reader
        .records()
        .map(|r| r.map(|r| (r.position().map_or(0, |p| p.line()), r)).map_err(explain))
        .collect::<Result<Vec<_>>>()?;
    Ok((headers, rows))
}

fn is_date(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
    parts.len() == 3 && digits(parts[0], 4) && digits(parts[1], 2) && digits(parts[2], 2)
}

pub fn preview(path: &Path) -> Result<Value> {
    let (headers, rows) = read_table(&fs::read(path)?)?;
    let column = |(c, name): (usize, &str)| {
        let values: Vec<&str> = rows.iter().map(|(_, r)| &r[c]).filter(|v| !v.is_empty()).collect();
        let missing = rows.len() - values.len();
        let numbers: Option<Vec<f64>> = values.iter().map(|v| v.parse().ok()).collect();
        let base = json!({ "name": name, "missing": missing });
        let with = |extra: Value| {
            let mut out = base.clone();
            out.as_object_mut().expect("an object").extend(extra.as_object().expect("an object").clone());
            out
        };
        match numbers {
            _ if values.is_empty() => with(json!({ "type": "empty" })),
            Some(n) => with(json!({
                "type": "number",
                "min": n.iter().copied().fold(f64::INFINITY, f64::min),
                "max": n.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            })),
            None => with(json!({
                "type": if values.iter().all(|v| is_date(v)) { "date" } else { "text" },
                "min": values.iter().min(),
                "max": values.iter().max(),
                "distinct": values.iter().collect::<HashSet<_>>().len(),
            })),
        }
    };
    Ok(json!({
        "row_count": rows.len(),
        "columns": headers.iter().enumerate().map(column).collect::<Vec<_>>(),
        "first_rows": rows.iter().take(5).map(|(_, r)| r.iter().collect::<Vec<_>>()).collect::<Vec<_>>(),
    }))
}

#[derive(Debug, Serialize)]
struct Problem {
    /// Line in the file, where the header is 1.
    row: u64,
    column: String,
    message: String,
    fix: &'static str,
}

/// What the user must correct in the values, up to a limit.
fn problems(bytes: &[u8], columns: &Columns) -> Result<Vec<Problem>> {
    let (headers, rows) = read_table(bytes)?;
    let index = |name: &str| {
        headers
            .iter()
            .position(|h| h == name)
            .ok_or_else(|| Error::invalid(format!("the mapping names `{name}`, which is not in the CSV")))
    };
    // Each numeric column, whether it may be empty on dates with media alone, and whether it
    // may be negative. An empty population is skipped by the engine.
    let mut numeric = vec![(columns.kpi.as_str(), true, false)];
    if columns.kpi_type == KpiType::NonRevenue {
        numeric.extend(columns.revenue_per_kpi.iter().map(|c| (c.as_str(), true, false)));
    }
    let not_media = columns.controls.iter().chain(&columns.non_media_treatments);
    numeric.extend(not_media.map(|c| (c.as_str(), true, true)));
    numeric.extend(columns.channels.iter().filter_map(|c| Some((c.spend.name()?.as_str(), true, false))));
    let paid = columns.channels.iter().map(|c| (&c.media, &c.frequency));
    let organic = columns.organic_media.iter().map(|c| (&c.media, &c.frequency));
    for (media, frequency) in paid.chain(organic) {
        numeric.push((media, false, false));
        numeric.extend(frequency.iter().map(|f| (f.as_str(), false, false)));
    }
    let numeric = numeric
        .into_iter()
        .map(|(name, outcome, negative)| Ok((index(name)?, name, outcome, negative)))
        .collect::<Result<Vec<_>>>()?;
    let population =
        columns.population.as_deref().map(|name| Ok::<_, Error>((index(name)?, name))).transpose()?;
    let geo = columns.geo.as_deref().map(index).transpose()?;
    let time = index(&columns.time)?;
    let with_outcome: BTreeSet<&str> = rows
        .iter()
        .filter(|(_, r)| numeric.iter().any(|(c, _, outcome, _)| *outcome && !r[*c].is_empty()))
        .map(|(_, r)| &r[time])
        .collect();

    let mut out = vec![];
    let mut seen = HashSet::new();
    for (row, record) in &rows {
        let mut add = |column: &str, message: String, fix| {
            out.push(Problem { row: *row, column: column.into(), message, fix });
        };
        let date = &record[time];
        if !is_date(date) {
            add(&columns.time, format!("`{date}` is not a date"), "write dates as yyyy-mm-dd");
        }
        if geo.is_some_and(|g| record[g].is_empty()) {
            add(columns.geo.as_deref().unwrap_or_default(), "no geo".into(), "fill in the geo");
        }
        if !seen.insert((geo.map(|g| &record[g]), date)) {
            add(&columns.time, format!("a second row for {date}"), "keep one row per geo and date");
        }
        let mut check = |c: usize, name: &str, may_be_empty: bool, may_be_negative: bool| {
            let text = &record[c];
            match text.parse::<f64>() {
                _ if text.is_empty() && may_be_empty => {}
                _ if text.is_empty() => {
                    add(name, "no value".into(), "fill in the value; 0 only if there really was none")
                }
                Ok(v) if v.is_finite() && (v >= 0.0 || may_be_negative) => {}
                Ok(v) if v.is_finite() => add(name, format!("{text} is negative"), "correct the value"),
                _ => {
                    add(name, format!("`{text}` is not a number"), "leave digits only: no commas, units or %")
                }
            }
        };
        for (c, name, outcome, negative) in &numeric {
            check(*c, name, *outcome && !with_outcome.contains(date), *negative);
        }
        if let Some((c, name)) = population {
            check(c, name, true, false);
        }
        if out.len() >= MAX_PROBLEMS {
            break;
        }
    }
    out.truncate(MAX_PROBLEMS);
    Ok(out)
}

pub fn register(store: &Store, project: &str, path: &Path, name: &str, mapping: &Columns) -> Result<Value> {
    if project.trim().is_empty() || name.trim().is_empty() {
        return Err(Error::invalid("the project and the dataset need a name"));
    }
    let bytes = fs::read(path)?;
    let problems = problems(&bytes, mapping)?;
    if !problems.is_empty() {
        let mut e =
            Error::invalid("the CSV was not registered; correct the problems in the file and try again");
        e.details = json!({ "problems": problems });
        return Err(e);
    }
    let data = InputData::from_csv(&bytes[..], mapping)?;

    let names = |names: &mut dyn Iterator<Item = &String>| names.cloned().collect::<Vec<_>>();
    let summary = json!({
        "n_geos": data.geos.len(),
        "n_dates": data.times.len(),
        "first_date": data.times.first(),
        "last_date": data.times.last(),
        "n_earlier_dates_with_media_only": data.media_times.len() - data.times.len(),
        "channels": names(&mut data.channels.iter().map(|c| &c.name)),
        "organic_media": names(&mut data.organic_media.iter().map(|c| &c.name)),
        "non_media_treatments": names(&mut data.non_media_treatments.iter().map(|t| &t.name)),
        "controls": names(&mut data.controls.iter().map(|c| &c.name)),
        "total_spend": data.channels.iter().flat_map(|c| &c.spend).sum::<f64>(),
    });
    let id = new_id();
    let file = format!("datasets/{id}.csv");
    fs::write(store.home.join(&file), &bytes)?;
    let sha256: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    let project_created = store.db.execute(
        &format!("INSERT INTO projects VALUES (?1, ?2, {NOW}) ON CONFLICT (name) DO NOTHING"),
        [&new_id(), project],
    )? == 1;
    let project_id: String =
        store.db.query_row("SELECT id FROM projects WHERE name = ?1", [project], |r| r.get(0))?;
    store.db.execute(
        &format!("INSERT INTO datasets VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, {NOW})"),
        params![id, project_id, name, file, sha256, serde_json::to_string(mapping)?, summary.to_string()],
    )?;
    Ok(json!({
        "project_id": project_id,
        "project_created": project_created,
        "dataset_id": id,
        "summary": summary,
        "warnings": warnings(&bytes, mapping, &data)?,
    }))
}

fn warnings(bytes: &[u8], mapping: &Columns, data: &InputData) -> Result<Vec<String>> {
    let mut out = vec![];
    let used = serde_json::to_value(mapping)?;
    fn is_used(name: &str, used: &Value) -> bool {
        match used {
            Value::String(s) => s == name,
            Value::Array(items) => items.iter().any(|v| is_used(name, v)),
            Value::Object(fields) => fields.values().any(|v| is_used(name, v)),
            _ => false,
        }
    }
    let (headers, _) = read_table(bytes)?;
    let unused: Vec<&str> = headers.iter().filter(|h| !is_used(h, &used)).collect();
    if !unused.is_empty() {
        out.push(format!("columns left out of the mapping: {}", unused.join(", ")));
    }
    if data.revenue_per_kpi.is_none() {
        out.push("without revenue per KPI, the ROI is in units of KPI per unit of spend".into());
    }
    if data.controls.is_empty() {
        out.push("there are no controls, so demand that drives both spend and KPI counts as media".into());
    }
    Ok(out)
}

pub struct Dataset {
    pub mapping: Columns,
    pub file: PathBuf,
}

impl Dataset {
    pub fn load(store: &Store, id: &str) -> Result<Self> {
        let sql = "SELECT mapping_json, file FROM datasets WHERE id = ?1";
        let read = |r: &rusqlite::Row| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?));
        let (mapping, file) = store.find("dataset", sql, id, read)?;
        Ok(Dataset { mapping: from_json(&mapping)?, file: store.home.join(file) })
    }

    pub fn data(&self) -> Result<InputData> {
        Ok(InputData::from_csv(fs::File::open(&self.file)?, &self.mapping)?)
    }
}
