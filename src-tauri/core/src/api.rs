//! The routes the UI already speaks, so its one `api()` function is the only thing that changes.
use crate::db::Job;
use crate::engine::{now, Engine};
use crate::settings::Settings;
use crate::{convert, fields, login, schedule, ytdlp};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Deserialize)]
#[serde(default)]
struct Options {
    format: String,
    quality: String,
    save_dir: String,
}

impl Default for Options {
    fn default() -> Self {
        Options { format: "video".into(), quality: "best".into(), save_dir: String::new() }
    }
}

impl Options {
    fn check(&self) -> Result<(), String> {
        (["video", "audio"].contains(&self.format.as_str())).then_some(()).ok_or_else(|| "Unknown type".into())
    }
}

#[derive(Deserialize)]
struct Item {
    url: String,
    title: String,
}

fn body<T: serde::de::DeserializeOwned>(v: &Value) -> Result<T, String> {
    serde_json::from_value(v.clone()).map_err(|_| "Check the form and try again.".into())
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or("").to_owned()
}

/// Letters, digits, spaces, `-` and `_` only, so a playlist title cannot leave the folder.
fn folder_name(title: &str) -> String {
    let safe: String = title.chars().filter(|c| c.is_alphanumeric() || " -_".contains(*c)).take(100).collect();
    match safe.trim() {
        "" => "Playlist".into(),
        s => s.into(),
    }
}

pub fn handle(engine: &Arc<Engine>, method: &str, path: &str, payload: Value) -> Result<Value, String> {
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    let ok = json!({"status": "ok"});
    let save_dir = |s: &str| engine.resolve_dir(s).to_string_lossy().into_owned();
    match (method, parts.as_slice()) {
        ("GET", ["config"]) => {
            let age = engine.engine_age();
            let s = engine.settings.read().unwrap().clone();
            Ok(json!({
                "default_save_dir": save_dir(""), "max_concurrent": s.max_concurrent,
                "ytdlp_version": engine.engine_version(), "ytdlp_age_days": age,
                "ytdlp_stale": age.is_some_and(|a| a > ytdlp::STALE_AFTER_DAYS),
                "ffmpeg": engine.config.tools.ffmpeg.is_file(), "js_runtime": engine.config.tools.deno.is_file().then_some("deno"),
            }))
        }
        ("GET", ["jobs"]) => Ok(json!(engine.db.jobs("ORDER BY created_at DESC, rowid DESC", []))),
        ("POST", ["resolve"]) => Ok(resolve(engine, &text(&payload, "url"))),
        ("POST", ["search"]) => Ok(json!(engine.search(&text(&payload, "query"))?)),
        ("POST", ["cookies"]) => {
            login::import(std::path::Path::new(text(&payload, "path").trim()), &engine.config.home)?;
            choose_cookies(engine, "file".into())
        }
        ("DELETE", ["cookies"]) => {
            let _ = std::fs::remove_file(login::stored(&engine.config.home));
            choose_cookies(engine, String::new())
        }
        ("POST", ["download"]) => {
            let o: Options = body(&payload)?;
            o.check()?;
            let url = text(&payload, "url");
            let url = ytdlp::check_url(&url)?;
            let title = Some(text(&payload, "title")).filter(|t| !t.is_empty());
            let id = engine.add_job(Job {
                url: url.into(), title, status: "queued".into(), format: Some(o.format), quality: Some(o.quality),
                save_dir: Some(save_dir(&o.save_dir)), ..Default::default()
            });
            engine.pump();
            Ok(json!({"job_id": id}))
        }
        ("POST", ["download_batch"]) => {
            let o: Options = body(&payload)?;
            o.check()?;
            let items: Vec<Item> = body(&payload["items"])?;
            if items.is_empty() {
                return Err("Select at least one video.".into());
            }
            for i in &items {
                ytdlp::check_url(&i.url)?;
            }
            let title = text(&payload, "parent_title");
            let dir = engine.resolve_dir(&o.save_dir).join(folder_name(&title)).to_string_lossy().into_owned();
            let base = Job { format: Some(o.format), quality: Some(o.quality), save_dir: Some(dir), ..Default::default() };
            let parent = engine.add_job(Job { url: title, status: "playlist".into(), ..base.clone() });
            for (n, item) in items.into_iter().enumerate() {
                engine.add_job(Job {
                    url: item.url, title: Some(item.title), status: "queued".into(), parent_id: Some(parent.clone()),
                    file_prefix: Some(format!("{:02}", n + 1)), ..base.clone()
                });
            }
            engine.pump();
            Ok(json!({"parent_id": parent}))
        }
        ("POST", ["convert"]) => start_convert(engine, &payload),
        ("POST", ["pause", id]) => {
            engine.pause(id);
            Ok(ok)
        }
        ("POST", ["cancel", id]) => {
            engine.cancel(id);
            Ok(ok)
        }
        ("POST", ["resume", id]) => {
            engine.resume(id);
            Ok(ok)
        }
        ("DELETE", ["jobs", id]) => {
            engine.delete(id);
            Ok(ok)
        }
        ("POST", ["clear_finished"]) => {
            engine.clear_finished();
            Ok(ok)
        }
        ("GET", ["schedules"]) => Ok(json!(engine.db.schedules("ORDER BY created_at", []))),
        ("POST", ["schedules"]) => create_schedule(engine, &payload),
        ("POST", ["schedules", id, action]) => {
            let s = engine.db.schedules("WHERE id=?", [id]).pop().ok_or("That schedule no longer exists.")?;
            match *action {
                "run" => engine.launch(&s, now(), false),
                "toggle" if s.enabled != 0 => {
                    engine.db.update("schedules", id, None, fields!(enabled: 0));
                }
                "toggle" => {
                    // recurring schedules wait for their next slot; a spent one-off runs now
                    let next = if s.kind == "once" { now() } else { schedule::next_run(&s.kind, &s.at, s.every_min, chrono::Local::now())? };
                    engine.db.update("schedules", id, None, fields!(enabled: 1, next_run: next));
                }
                _ => return Err("Unknown action".into()),
            }
            engine.changed();
            Ok(ok)
        }
        ("DELETE", ["schedules", id]) => {
            engine.db.exec("DELETE FROM schedules WHERE id=?", [id]);
            let _ = std::fs::remove_file(engine.archive(id));
            engine.changed();
            Ok(ok)
        }
        ("POST", ["import"]) => {
            let done = crate::migrate::import(engine, std::path::Path::new(text(&payload, "path").trim()))?;
            engine.changed();
            Ok(json!(done))
        }
        ("GET", ["settings"]) => Ok(json!(*engine.settings.read().unwrap())),
        ("POST", ["settings"]) => save(engine, body(&payload)?),
        ("POST", ["engine", "update"]) => Ok(json!({"message": engine.update_engine()?})),
        ("POST", ["engine", "rollback"]) => {
            engine.rollback_engine()?;
            Ok(ok)
        }
        _ => Err(format!("No such command: {method} {path}")),
    }
}

fn choose_cookies(engine: &Arc<Engine>, choice: String) -> Result<Value, String> {
    // the read lock has to be gone before `save` takes the write lock
    let mut s = engine.settings.read().unwrap().clone();
    s.cookies = choice;
    save(engine, s)
}

fn save(engine: &Arc<Engine>, s: Settings) -> Result<Value, String> {
    let s = s.clamped();
    s.save(&engine.config.home.join("settings.json")).map_err(|e| e.to_string())?;
    *engine.settings.write().unwrap() = s.clone();
    engine.pump();
    Ok(json!(s))
}

/// Errors come back as data: the UI then queues the raw link anyway.
fn resolve(engine: &Arc<Engine>, url: &str) -> Value {
    let info = match engine.flat_info(url) {
        Ok(v) if v.is_object() => v,
        Ok(_) => return json!({"error": "Nothing could be read from that link."}),
        Err(e) => return json!({"error": e}),
    };
    let Some(entries) = info["entries"].as_array() else {
        return json!({"type": "video", "title": info["title"].as_str().unwrap_or("Video")});
    };
    let entries: Vec<Value> = entries
        .iter()
        .filter(|e| e.is_object())
        .filter_map(|e| {
            let mut u = e["url"].as_str()?.to_owned();
            if !u.starts_with("http") {
                u = format!("https://www.youtube.com/watch?v={u}");
            }
            Some(json!({"title": e["title"].as_str().unwrap_or(&u), "url": u}))
        })
        .collect();
    if entries.is_empty() {
        return json!({"error": "No videos were found at that link."});
    }
    json!({"type": "playlist", "title": info["title"].as_str().unwrap_or("Playlist"), "entries": entries})
}

/// A file is taken as given; a folder contributes the media files inside it.
fn expand(path: PathBuf, depth: u8, out: &mut Vec<PathBuf>) {
    if path.is_dir() {
        let mut inside: Vec<PathBuf> = std::fs::read_dir(&path).into_iter().flatten().flatten().map(|e| e.path()).collect();
        inside.sort();
        for p in inside {
            if (p.is_dir() && depth < 5 && !p.is_symlink()) || convert::is_media(&p) {
                expand(p, depth + 1, out);
            }
        }
    } else {
        out.push(path);
    }
}

fn start_convert(engine: &Arc<Engine>, payload: &Value) -> Result<Value, String> {
    let format = text(payload, "format");
    let options: convert::Options = match &payload["options"] {
        Value::Null => Default::default(),
        v => body(v)?,
    };
    let known = convert::AUDIO.contains(&format.as_str()) || convert::VIDEO.contains(&format.as_str()) || format == "gif";
    if !known {
        return Err("That format is not supported.".into());
    }
    options.check(&format)?;
    let height = payload["height"].as_i64().unwrap_or(0);
    if !convert::HEIGHTS.contains(&height) {
        return Err("That resolution is not supported.".into());
    }
    let sources: Vec<String> = body(&payload["sources"])?;
    let given: Vec<PathBuf> = sources.iter().map(|s| s.trim().trim_matches('"')).filter(|s| !s.is_empty()).map(PathBuf::from).collect();
    let missing: Vec<String> = given.iter().filter(|p| !p.exists()).map(|p| p.display().to_string()).collect();
    if !missing.is_empty() {
        return Err(format!("File not found: {}", missing.join(", ")));
    }
    let mut paths = Vec::new();
    for p in given {
        expand(p, 0, &mut paths);
    }
    if paths.is_empty() {
        return Err("Add at least one file.".into());
    }
    let chosen = text(payload, "save_dir");
    let stored = serde_json::to_string(&options).map_err(|e| e.to_string())?;
    for src in &paths {
        let src = std::path::absolute(src).map_err(|e| e.to_string())?;
        let dir = if chosen.trim().is_empty() { src.parent().map(PathBuf::from).unwrap_or_default() } else { engine.resolve_dir(&chosen) };
        engine.add_job(Job {
            url: src.to_string_lossy().into_owned(), kind: Some("convert".into()), status: "queued".into(),
            format: Some(format.clone()), quality: Some(height.to_string()), save_dir: Some(dir.to_string_lossy().into_owned()),
            title: src.file_name().map(|n| n.to_string_lossy().into_owned()), options: Some(stored.clone()), ..Default::default()
        });
    }
    engine.pump();
    Ok(json!({"queued": paths.len()}))
}

fn create_schedule(engine: &Arc<Engine>, payload: &Value) -> Result<Value, String> {
    let o: Options = body(payload)?;
    o.check()?;
    let url = text(payload, "url");
    let url = ytdlp::check_url(&url)?;
    let (kind, at) = (text(payload, "kind"), text(payload, "at"));
    let every = payload["every_min"].as_i64().unwrap_or(0);
    let next = schedule::next_run(&kind, &at, every, chrono::Local::now())?;
    let next = if payload["run_now"].as_bool() == Some(true) { now() } else { next };
    let name = match text(payload, "name").trim() {
        "" => url.chars().take(60).collect(),
        n => n.to_owned(),
    };
    let id = uuid::Uuid::new_v4().to_string();
    engine.db.insert("schedules", fields!(
        id: id, name: name, url: url, format: o.format, quality: o.quality, save_dir: engine.resolve_dir(&o.save_dir).to_string_lossy().into_owned(),
        kind: kind, at: at, every_min: every, next_run: next, enabled: 1, created_at: now(),
    ));
    engine.changed();
    if payload["run_now"].as_bool() == Some(true) {
        engine.tick(now());
    }
    Ok(json!({"id": id}))
}
