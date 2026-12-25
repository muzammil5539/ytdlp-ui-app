//! Import from the Python app. The original files are only ever read.
use crate::engine::Engine;
use rusqlite::Connection;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, serde::Serialize)]
pub struct Imported {
    pub jobs: usize,
    pub schedules: usize,
}

const JOB_COLS: &str = "id,url,status,progress,format,save_dir,parent_id,file_prefix,quality,title,percent,speed,eta,error,schedule_id,created_at,kind,filepath";
const SCHEDULE_COLS: &str = "id,name,url,format,quality,save_dir,kind,at,every_min,next_run,last_run,last_result,enabled,created_at";

fn text(e: impl std::fmt::Display) -> String {
    format!("Import failed: {e}")
}

pub fn import(engine: &Engine, old_home: &Path) -> Result<Imported, String> {
    let source = old_home.join("jobs.db");
    if !source.is_file() {
        return Err("There is no jobs.db in that folder. Choose the folder of the old app.".into());
    }
    // Archives first: an overdue imported schedule can fire at any moment, and without its
    // archive it would download the whole channel again.
    merge_archives(engine, old_home)?;

    // Work on a private copy of the database and its write-ahead log, so that nothing in the old
    // folder is opened by SQLite, which would create or rewrite files there.
    let work = engine.config.home.join("import-tmp");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(text)?;
    let result = copy_and_merge(engine, old_home, &source, &work);
    let _ = std::fs::remove_dir_all(&work);
    result
}

fn copy_and_merge(engine: &Engine, old_home: &Path, source: &Path, work: &Path) -> Result<Imported, String> {
    let copy = work.join("jobs.db");
    std::fs::copy(source, &copy).map_err(text)?;
    let wal = old_home.join("jobs.db-wal");
    if wal.is_file() {
        std::fs::copy(wal, work.join("jobs.db-wal")).map_err(text)?;
    }
    {
        crate::db::Db::open(&copy).map_err(text)?; // adds any column an older version lacks
        let c = Connection::open(&copy).map_err(text)?;
        let ok: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0)).map_err(text)?;
        if ok != "ok" {
            return Err("The old database is damaged, or the old app is still writing to it. Close it and try again.".into());
        }
        adapt(&c, old_home).map_err(text)?;
    }
    engine.db.merge_from(&copy, JOB_COLS, SCHEDULE_COLS).map_err(text).map(|(jobs, schedules)| Imported { jobs, schedules })
}

/// Makes the copied rows mean the same thing in the new app.
fn adapt(c: &Connection, old_home: &Path) -> rusqlite::Result<()> {
    // unfinished work waits for the user; a playlist row is only a container
    c.execute("UPDATE jobs SET status='paused', speed=NULL, eta=NULL WHERE status IN ('queued','starting','downloading','processing')", [])?;

    // rows from the first version kept "42.0% (3MiB/s) - title" in `progress`
    let legacy: Vec<(String, String)> = c
        .prepare("SELECT id, progress FROM jobs WHERE percent IS NULL AND progress IS NOT NULL")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (id, progress) in legacy {
        let percent: f64 = progress.split('%').next().and_then(|p| p.trim().parse().ok()).unwrap_or(0.0);
        let title = progress.split_once(" - ").map(|(_, t)| t.trim().to_owned());
        c.execute("UPDATE jobs SET percent=?1, title=COALESCE(title, ?2) WHERE id=?3", rusqlite::params![percent, title, id])?;
    }

    // relative folders were relative to the old home, not to the new downloads folder
    for (table, column, blank) in [("jobs", "save_dir", "downloads"), ("jobs", "filepath", ""), ("schedules", "save_dir", "downloads")] {
        let rows: Vec<(String, String)> = c
            .prepare(&format!("SELECT id, {column} FROM {table} WHERE {column} IS NOT NULL"))?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (id, value) in rows {
            let value = if value.trim().is_empty() { blank } else { value.trim() };
            if value.is_empty() || Path::new(value).is_absolute() {
                continue;
            }
            let full: PathBuf = old_home.join(value);
            c.execute(&format!("UPDATE {table} SET {column}=?1 WHERE id=?2"), rusqlite::params![full.to_string_lossy(), id])?;
        }
    }
    Ok(())
}

/// Adds lines the new archive lacks. Never removes or replaces what is already there.
fn merge_archives(engine: &Engine, old_home: &Path) -> Result<(), String> {
    let Ok(entries) = std::fs::read_dir(old_home.join("archives")) else { return Ok(()) };
    for path in entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "txt")) {
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else { continue };
        let target = engine.archive(id);
        let mut have = std::fs::read_to_string(&target).unwrap_or_default();
        let known: std::collections::HashSet<String> = have.lines().map(str::to_owned).collect();
        if !have.is_empty() && !have.ends_with('\n') {
            have.push('\n');
        }
        for line in std::fs::read_to_string(&path).map_err(text)?.lines().filter(|l| !known.contains(*l)) {
            have.push_str(line);
            have.push('\n');
        }
        std::fs::write(&target, have).map_err(text)?;
    }
    Ok(())
}
