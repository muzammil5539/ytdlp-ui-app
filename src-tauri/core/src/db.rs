//! SQLite is the single source of truth. Same tables as the Python app, so import is a copy.
use rusqlite::{types::Value, Connection, Row};
use serde::Serialize;
use std::path::Path;
use std::sync::Mutex;

pub const ACTIVE: &str = "('queued','starting','downloading','processing')";
/// The states a worker may write over. A paused, cancelled or re-queued row is not one.
pub const RUNNING: &str = "('starting','downloading','processing')";

const JOB_COLS: &[(&str, &str)] = &[
    ("url", "TEXT"), ("status", "TEXT"), ("progress", "TEXT"), ("format", "TEXT"), ("save_dir", "TEXT"),
    ("parent_id", "TEXT"), ("file_prefix", "TEXT"), ("quality", "TEXT"), ("title", "TEXT"), ("percent", "REAL"),
    ("speed", "REAL"), ("eta", "INTEGER"), ("error", "TEXT"), ("schedule_id", "TEXT"), ("created_at", "REAL"),
    ("kind", "TEXT"), ("filepath", "TEXT"), ("options", "TEXT"),
];
const SCHEDULE_COLS: &[(&str, &str)] = &[
    ("name", "TEXT"), ("url", "TEXT"), ("format", "TEXT"), ("quality", "TEXT"), ("save_dir", "TEXT"),
    ("kind", "TEXT"), ("at", "TEXT"), ("every_min", "INTEGER"), ("next_run", "REAL"), ("last_run", "REAL"),
    ("last_result", "TEXT"), ("enabled", "INTEGER"), ("created_at", "REAL"),
];

#[derive(Debug, Clone, Default, Serialize)]
pub struct Job {
    pub id: String,
    pub url: String,
    pub status: String,
    pub progress: Option<String>,
    pub format: Option<String>,
    pub save_dir: Option<String>,
    pub parent_id: Option<String>,
    pub file_prefix: Option<String>,
    pub quality: Option<String>,
    pub title: Option<String>,
    pub percent: Option<f64>,
    pub speed: Option<f64>,
    pub eta: Option<i64>,
    pub error: Option<String>,
    pub schedule_id: Option<String>,
    pub created_at: Option<f64>,
    pub kind: Option<String>,
    pub filepath: Option<String>,
    /// JSON of `convert::Options`
    pub options: Option<String>,
}

impl Job {
    fn from_row(r: &Row) -> rusqlite::Result<Self> {
        Ok(Job {
            id: r.get("id")?,
            url: r.get::<_, Option<String>>("url")?.unwrap_or_default(),
            status: r.get::<_, Option<String>>("status")?.unwrap_or_default(),
            progress: r.get("progress")?,
            format: r.get("format")?,
            save_dir: r.get("save_dir")?,
            parent_id: r.get("parent_id")?,
            file_prefix: r.get("file_prefix")?,
            quality: r.get("quality")?,
            title: r.get("title")?,
            percent: r.get("percent")?,
            speed: r.get("speed")?,
            eta: r.get("eta")?,
            error: r.get("error")?,
            schedule_id: r.get("schedule_id")?,
            created_at: r.get("created_at")?,
            kind: r.get("kind")?,
            filepath: r.get("filepath")?,
            options: r.get("options")?,
        })
    }
    pub fn is_convert(&self) -> bool {
        self.kind.as_deref() == Some("convert")
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Schedule {
    pub id: String,
    pub name: String,
    pub url: String,
    pub format: String,
    pub quality: String,
    pub save_dir: String,
    pub kind: String,
    pub at: String,
    pub every_min: i64,
    pub next_run: Option<f64>,
    pub last_run: Option<f64>,
    pub last_result: Option<String>,
    pub enabled: i64,
    pub created_at: f64,
}

impl Schedule {
    fn from_row(r: &Row) -> rusqlite::Result<Self> {
        let text = |c: &str| r.get::<_, Option<String>>(c).map(Option::unwrap_or_default);
        Ok(Schedule {
            id: r.get("id")?,
            name: text("name")?,
            url: text("url")?,
            format: text("format")?,
            quality: text("quality")?,
            save_dir: text("save_dir")?,
            kind: text("kind")?,
            at: text("at")?,
            every_min: r.get::<_, Option<i64>>("every_min")?.unwrap_or(0),
            next_run: r.get("next_run")?,
            last_run: r.get("last_run")?,
            last_result: r.get("last_result")?,
            enabled: r.get::<_, Option<i64>>("enabled")?.unwrap_or(0),
            created_at: r.get::<_, Option<f64>>("created_at")?.unwrap_or(0.0),
        })
    }
}

pub struct Db(Mutex<Connection>);

/// Turns `("col", value)` pairs into the shape `insert` and `update` take.
#[macro_export]
macro_rules! fields {
    ($($k:ident : $v:expr),* $(,)?) => {
        &[$((stringify!($k), rusqlite::types::Value::from($v.to_owned()))),*]
    };
}

impl Db {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let c = Connection::open(path)?;
        c.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
        for (table, cols) in [("jobs", JOB_COLS), ("schedules", SCHEDULE_COLS)] {
            c.execute(&format!("CREATE TABLE IF NOT EXISTS {table} (id TEXT PRIMARY KEY)"), [])?;
            let have: Vec<String> = c
                .prepare(&format!("PRAGMA table_info({table})"))?
                .query_map([], |r| r.get("name"))?
                .collect::<Result<_, _>>()?;
            for (col, typ) in cols {
                if !have.iter().any(|h| h == col) {
                    c.execute(&format!("ALTER TABLE {table} ADD COLUMN {col} {typ}"), [])?;
                }
            }
        }
        Ok(Db(Mutex::new(c)))
    }

    /// Runs a statement and returns the number of rows changed. SQL is built from constants only.
    pub fn exec(&self, sql: &str, args: impl rusqlite::Params) -> usize {
        self.0.lock().unwrap().execute(sql, args).unwrap_or_else(|e| {
            eprintln!("database error: {e}");
            0
        })
    }

    pub fn insert(&self, table: &str, fields: &[(&str, Value)]) {
        let cols: Vec<&str> = fields.iter().map(|f| f.0).collect();
        let marks = vec!["?"; fields.len()].join(",");
        let sql = format!("INSERT INTO {table} ({}) VALUES ({marks})", cols.join(","));
        self.exec(&sql, rusqlite::params_from_iter(fields.iter().map(|f| &f.1)));
    }

    /// UPDATE-only on purpose: a late progress write can never bring back a deleted row.
    /// `only_if` limits the write to rows in those states.
    pub fn update(&self, table: &str, id: &str, only_if: Option<&str>, fields: &[(&str, Value)]) -> bool {
        let set: Vec<String> = fields.iter().map(|f| format!("{}=?", f.0)).collect();
        let guard = only_if.map(|s| format!(" AND status IN {s}")).unwrap_or_default();
        let sql = format!("UPDATE {table} SET {} WHERE id=?{guard}", set.join(","));
        let id = Value::from(id.to_owned());
        self.exec(&sql, rusqlite::params_from_iter(fields.iter().map(|f| &f.1).chain([&id]))) > 0
    }

    /// Copies rows from another database, skipping ids already here. All or nothing.
    pub fn merge_from(&self, other: &Path, job_cols: &str, schedule_cols: &str) -> rusqlite::Result<(usize, usize)> {
        let c = self.0.lock().unwrap();
        c.execute("ATTACH DATABASE ?1 AS old", [other.to_string_lossy()])?;
        let copy = || -> rusqlite::Result<(usize, usize)> {
            let tx = c.unchecked_transaction()?;
            let schedules = tx.execute(&format!("INSERT OR IGNORE INTO schedules ({schedule_cols}) SELECT {schedule_cols} FROM old.schedules"), [])?;
            let jobs = tx.execute(&format!("INSERT OR IGNORE INTO jobs ({job_cols}) SELECT {job_cols} FROM old.jobs"), [])?;
            tx.commit()?;
            Ok((jobs, schedules))
        };
        let result = copy();
        c.execute("DETACH DATABASE old", [])?;
        result
    }

    pub fn jobs(&self, tail: &str, args: impl rusqlite::Params) -> Vec<Job> {
        self.query(&format!("SELECT * FROM jobs {tail}"), args, Job::from_row)
    }

    pub fn job(&self, id: &str) -> Option<Job> {
        self.jobs("WHERE id=?", [id]).pop()
    }

    pub fn schedules(&self, tail: &str, args: impl rusqlite::Params) -> Vec<Schedule> {
        self.query(&format!("SELECT * FROM schedules {tail}"), args, Schedule::from_row)
    }

    fn query<T>(&self, sql: &str, args: impl rusqlite::Params, f: fn(&Row) -> rusqlite::Result<T>) -> Vec<T> {
        let c = self.0.lock().unwrap();
        let run = || -> rusqlite::Result<Vec<T>> { c.prepare(sql)?.query_map(args, f)?.collect() };
        run().unwrap_or_else(|e| {
            eprintln!("database error: {e}");
            Vec::new()
        })
    }
}
