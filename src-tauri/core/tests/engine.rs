//! The API as the UI calls it, with a fake yt-dlp and a real supervisor. No network.
use reelhaul_core::api::handle;
use reelhaul_core::db::Job;
use reelhaul_core::engine::{now, Config, Engine, Event};
use reelhaul_core::ytdlp::Tools;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Finished = Arc<Mutex<Vec<(String, Option<String>)>>>;

struct Rig {
    engine: Arc<Engine>,
    finished: Finished,
    dir: tempfile::TempDir,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.engine.shutdown();
    }
}

/// The bundled binary if it has been fetched, since that is what ships; otherwise whatever is on PATH.
fn on_path(name: &str) -> std::path::PathBuf {
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.into() };
    let bundled = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../binaries").join(&exe);
    if bundled.is_file() {
        return bundled;
    }
    std::env::split_paths(&std::env::var_os("PATH").unwrap()).map(|d| d.join(&exe)).find(|p| p.is_file()).unwrap_or_else(|| exe.into())
}

fn rig() -> Rig {
    build(tempfile::tempdir().unwrap(), env!("CARGO_BIN_EXE_fake_ytdlp").into())
}

/// For tests that write to the engine file.
fn rig_with_copied_engine() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join(if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp" });
    std::fs::copy(env!("CARGO_BIN_EXE_fake_ytdlp"), &copy).unwrap();
    build(dir, copy)
}

fn build(dir: tempfile::TempDir, ytdlp: std::path::PathBuf) -> Rig {
    let finished = Arc::new(Mutex::new(Vec::new()));
    let log = finished.clone();
    let tools = Tools {
        ytdlp,
        ffmpeg: on_path("ffmpeg"),
        ffprobe: on_path("ffprobe"),
        deno: "deno".into(),
    };
    let config = Config {
        home: dir.path().join("home"),
        downloads: dir.path().join("dl"),
        tools,
        supervisor: vec![env!("CARGO_BIN_EXE_supervisor").into()],
    };
    let engine = Engine::new(config, move |e| {
        if let Event::Finished { title, error } = e {
            log.lock().unwrap().push((title, error));
        }
    })
    .unwrap();
    engine.settings.write().unwrap().min_free_gb = 0.0;
    Rig { engine, finished, dir }
}

impl Rig {
    fn call(&self, method: &str, path: &str, body: Value) -> Result<Value, String> {
        handle(&self.engine, method, path, body)
    }
    fn download(&self, url: &str) -> String {
        self.call("POST", "/download", json!({"url": url})).unwrap()["job_id"].as_str().unwrap().into()
    }
    fn job(&self, id: &str) -> Job {
        self.engine.db.job(id).unwrap()
    }
    fn wait(&self, what: &str, done: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(120);
        while !done() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    fn wait_status(&self, id: &str, status: &str) -> Job {
        self.wait(status, || self.job(id).status == status);
        self.job(id)
    }
    /// pid of the fake's grandchild, once it has started
    fn grandchild(&self) -> u32 {
        let f = self.dir.path().join("dl/grandchild.pid");
        self.wait("grandchild", || std::fs::read_to_string(&f).is_ok_and(|s| !s.is_empty()));
        let pid = std::fs::read_to_string(&f).unwrap().parse().unwrap();
        std::fs::remove_file(&f).unwrap();
        pid
    }
}

#[cfg(windows)]
fn alive(pid: u32) -> bool {
    let out = std::process::Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
}

#[cfg(unix)]
fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.rsplit(')').next().unwrap().trim_start().starts_with('Z'))
}

#[test]
fn a_download_completes_with_its_file_title_and_a_notification() {
    let r = rig();
    let id = r.download("https://fake/ok");
    let job = r.wait_status(&id, "completed");
    assert_eq!(job.percent, Some(100.0));
    assert_eq!(job.title.as_deref(), Some("Fake video"));
    assert!(job.filepath.unwrap().ends_with("fake.mp4"));
    r.wait("notification", || r.finished.lock().unwrap().len() == 1);
}

#[test]
fn a_download_that_produces_nothing_is_not_done() {
    let r = rig();
    let id = r.download("https://fake/nothing");
    assert!(r.wait_status(&id, "error").error.unwrap().contains("No video was found"));
}

/// The fake reports 2026.01.01; "updating" it changes nothing, so the saved copy must survive.
#[test]
fn an_update_that_changes_nothing_keeps_the_previous_engine() {
    let r = rig_with_copied_engine();
    let previous = r.engine.config.tools.ytdlp.with_extension("previous");
    std::fs::write(&previous, b"older engine").unwrap();
    r.engine.update_engine().unwrap();
    assert_eq!(std::fs::read(&previous).unwrap(), b"older engine");
}

#[test]
fn rollback_waits_for_running_jobs() {
    let r = rig_with_copied_engine();
    std::fs::write(r.engine.config.tools.ytdlp.with_extension("previous"), b"older engine").unwrap();
    let id = r.download("https://fake/slow");
    r.wait("job to run", || r.job(&id).status == "downloading");
    assert!(r.engine.rollback_engine().unwrap_err().contains("running jobs"));
}

#[test]
fn leftovers_in_the_temp_folder_are_cleared_at_startup() {
    let dir = tempfile::tempdir().unwrap();
    let left = dir.path().join("home/tmp/_MEI123");
    std::fs::create_dir_all(&left).unwrap();
    let r = build(dir, env!("CARGO_BIN_EXE_fake_ytdlp").into());
    assert!(!left.exists() && r.engine.config.home.join("tmp").is_dir());
}

#[test]
fn links_that_are_not_web_links_are_refused() {
    let r = rig();
    for url in ["u", "file:///etc/passwd", "--exec=x"] {
        assert!(r.call("POST", "/download", json!({"url": url})).is_err(), "{url}");
    }
    assert!(r.engine.db.jobs("", []).is_empty());
}

#[test]
fn a_failure_explains_itself() {
    let r = rig();
    let id = r.download("https://fake/forbidden");
    let error = r.wait_status(&id, "error").error.unwrap();
    assert!(error.contains("403") && error.contains("Settings"), "{error}");
}

#[test]
fn a_subtitle_failure_does_not_fail_the_video() {
    let r = rig();
    r.engine.settings.write().unwrap().sub_langs = "en".into();
    let id = r.download("https://fake/subs");
    r.wait_status(&id, "completed");
}

#[test]
fn pause_kills_the_whole_tree_and_resume_runs_it_again() {
    let r = rig();
    let id = r.download("https://fake/slow");
    let first = r.grandchild();
    r.call("POST", &format!("/pause/{id}"), json!(null)).unwrap();
    // resume at once: the old tree may still be dying
    r.call("POST", &format!("/resume/{id}"), json!(null)).unwrap();
    let second = r.grandchild();
    assert!(!alive(first), "the old process tree survived pause");
    assert!(alive(second));
    r.call("POST", &format!("/pause/{id}"), json!(null)).unwrap();
    r.wait("tree to die", || !alive(second));
    assert_eq!(r.job(&id).status, "paused");
}

#[test]
fn cancel_and_delete_stop_the_processes() {
    let r = rig();
    let id = r.download("https://fake/slow");
    let pid = r.grandchild();
    r.call("POST", &format!("/cancel/{id}"), json!(null)).unwrap();
    assert_eq!(r.job(&id).error.as_deref(), Some("Canceled"));
    r.wait("tree to die", || !alive(pid));
    r.call("POST", &format!("/resume/{id}"), json!(null)).unwrap();
    let pid = r.grandchild();
    r.call("DELETE", &format!("/jobs/{id}"), json!(null)).unwrap();
    r.wait("tree to die", || !alive(pid));
    r.wait("idle", || r.engine.is_idle());
    assert!(r.engine.db.job(&id).is_none());
}

#[test]
fn closing_leaves_no_process_and_the_job_is_requeued_on_the_next_start() {
    let r = rig();
    let id = r.download("https://fake/slow");
    let pid = r.grandchild();
    r.engine.shutdown();
    assert!(!alive(pid) && r.engine.is_idle());
    assert!(["starting", "downloading"].contains(&r.job(&id).status.as_str()));
}

#[test]
fn only_so_many_jobs_run_at_once() {
    let r = rig();
    r.engine.settings.write().unwrap().max_concurrent = 1;
    let a = r.download("https://fake/slow");
    let b = r.download("https://fake/ok");
    r.wait("first to run", || r.job(&a).status == "downloading");
    assert_eq!(r.job(&b).status, "queued");
    r.call("POST", &format!("/cancel/{a}"), json!(null)).unwrap();
    r.wait_status(&b, "completed");
}

#[test]
fn a_playlist_is_one_parent_with_ordered_children_and_cannot_escape_its_folder() {
    let r = rig();
    r.engine.settings.write().unwrap().max_concurrent = 1;
    let parent = r.call("POST", "/download_batch", json!({"parent_title": "../../etc", "items": [
        {"url": "https://fake/slow", "title": "Pilot"}, {"url": "https://fake/ok", "title": "Second"}]})).unwrap()["parent_id"].as_str().unwrap().to_owned();
    let kids = r.engine.db.jobs("WHERE parent_id=? ORDER BY file_prefix", [&parent]);
    assert_eq!(kids.iter().map(|k| k.file_prefix.as_deref().unwrap()).collect::<Vec<_>>(), ["01", "02"]);
    let dir = kids[0].save_dir.clone().unwrap();
    assert!(!dir.contains("..") && dir.starts_with(r.dir.path().to_str().unwrap()), "{dir}");
    r.call("POST", &format!("/pause/{parent}"), json!(null)).unwrap();
    assert!(r.engine.db.jobs("WHERE parent_id=?", [&parent]).iter().all(|k| k.status == "paused"));
    r.call("DELETE", &format!("/jobs/{parent}"), json!(null)).unwrap();
    assert!(r.engine.db.jobs("", []).is_empty());
}

#[test]
fn clear_finished_keeps_paused_and_running_work() {
    let r = rig();
    let add = |url: &str, status: &str, parent: Option<&str>| {
        r.engine.add_job(Job { url: url.into(), status: status.into(), parent_id: parent.map(Into::into), ..Default::default() })
    };
    for s in ["completed", "error", "paused", "downloading", "queued"] {
        add(s, s, None);
    }
    add("empty", "playlist", None);
    let busy = add("busy", "playlist", None);
    add("child", "downloading", Some(&busy));
    add("done-child", "completed", Some(&busy));
    r.call("POST", "/clear_finished", json!(null)).unwrap();
    let mut left: Vec<String> = r.engine.db.jobs("", []).into_iter().map(|j| j.url).collect();
    left.sort();
    assert_eq!(left, ["busy", "child", "downloading", "paused", "queued"]);
}

#[test]
fn a_late_write_cannot_resurrect_or_revive_a_job() {
    let r = rig();
    let id = r.engine.add_job(Job { url: "x".into(), status: "paused".into(), ..Default::default() });
    let running = Some("('starting','downloading','processing')");
    assert!(!r.engine.db.update("jobs", &id, running, reelhaul_core::fields!(percent: 50.0)));
    r.engine.db.exec("DELETE FROM jobs WHERE id=?", [&id]);
    assert!(!r.engine.db.update("jobs", &id, None, reelhaul_core::fields!(percent: 50.0)));
    assert!(r.engine.db.job(&id).is_none());
}

#[test]
fn resolve_reports_videos_playlists_and_failures() {
    let r = rig();
    let ask = |u: &str| r.call("POST", "/resolve", json!({"url": u})).unwrap();
    assert_eq!(ask("https://fake/one"), json!({"type": "video", "title": "One clip"}));
    let list = ask("https://fake/playlist");
    assert_eq!(list["title"], "Mix");
    assert_eq!(list["entries"][1]["url"], "https://www.youtube.com/watch?v=abc123");
    assert_eq!(list["entries"].as_array().unwrap().len(), 2);
    assert_eq!(ask("https://fake/broken"), json!({"error": "ERROR: Video unavailable"}));
    assert!(ask("nonsense")["error"].is_string());
    assert!(ask("https://fake/empty")["error"].is_string());
}

fn daily(r: &Rig, extra: Value) -> Result<Value, String> {
    let mut body = json!({"url": "https://fake/nothing", "kind": "daily", "at": "03:00", "name": "  "});
    body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    r.call("POST", "/schedules", body)
}

#[test]
fn schedules_are_created_run_toggled_and_deleted() {
    let r = rig();
    assert!(daily(&r, json!({"at": "25:00"})).is_err());
    assert!(daily(&r, json!({"kind": "every", "every_min": 0})).is_err());
    let id = daily(&r, json!({})).unwrap()["id"].as_str().unwrap().to_owned();
    let get = || r.engine.db.schedules("WHERE id=?", [&id]).pop().unwrap();
    assert_eq!(get().name, "https://fake/nothing");
    let planned = get().next_run.unwrap();
    assert!(planned > now());

    r.call("POST", &format!("/schedules/{id}/run"), json!(null)).unwrap();
    assert_eq!(get().next_run.unwrap(), planned, "a manual run must not move the plan");
    r.wait("empty run to vanish", || get().last_result.as_deref() == Some("Nothing new") && r.engine.db.jobs("", []).is_empty());

    r.call("POST", &format!("/schedules/{id}/toggle"), json!(null)).unwrap();
    assert_eq!(get().enabled, 0);
    r.call("POST", &format!("/schedules/{id}/toggle"), json!(null)).unwrap();
    assert!(get().enabled == 1 && get().next_run.unwrap() > now());

    std::fs::write(r.engine.archive(&id), "youtube abc\n").unwrap();
    r.call("DELETE", &format!("/schedules/{id}"), json!(null)).unwrap();
    assert!(!r.engine.archive(&id).exists());
    assert!(r.call("POST", &format!("/schedules/{id}/run"), json!(null)).is_err());
}

#[test]
fn a_scheduled_run_with_files_is_kept_even_if_one_entry_failed() {
    let r = rig();
    let id = daily(&r, json!({"url": "https://fake/partly"})).unwrap()["id"].as_str().unwrap().to_owned();
    r.call("POST", &format!("/schedules/{id}/run"), json!(null)).unwrap();
    r.wait("completion", || r.engine.db.jobs("", []).iter().any(|j| j.status == "completed"));
    assert_eq!(r.engine.db.schedules("", [])[0].last_result.as_deref(), Some("1 file(s) downloaded"));
}

#[test]
fn a_due_schedule_fires_once_advances_and_does_not_stack() {
    let r = rig();
    daily(&r, json!({"url": "https://fake/slow", "kind": "every", "every_min": 60})).unwrap();
    let later = now() + 3700.0;
    r.engine.tick(later);
    assert!(r.engine.db.schedules("", [])[0].next_run.unwrap() > later + 3000.0);
    r.engine.tick(later + 3700.0);
    assert_eq!(r.engine.db.jobs("", []).len(), 1);
    assert!(r.engine.db.schedules("", [])[0].last_result.as_ref().unwrap().starts_with("Skipped"));
}

#[test]
fn convert_refuses_bad_requests() {
    let r = rig();
    let p = r.dir.path().join("a.mkv");
    std::fs::write(&p, b"x").unwrap();
    for (body, why) in [
        (json!({"sources": ["", "  "], "format": "mp3"}), "at least one file"),
        (json!({"sources": [r.dir.path().join("ghost.mkv")], "format": "mp4"}), "ghost.mkv"),
        (json!({"sources": [p.clone()], "format": "avi"}), "format"),
        (json!({"sources": [p], "format": "mp4", "height": 123}), "resolution"),
    ] {
        let err = r.call("POST", "/convert", body).unwrap_err();
        assert!(err.contains(why), "{err}");
    }
}

/// Needs ffmpeg on PATH.
#[test]
fn a_real_conversion_keeps_the_source_and_never_overwrites() {
    let r = rig();
    let src = r.dir.path().join("clip.mkv");
    let made = std::process::Command::new(&r.engine.config.tools.ffmpeg)
        .args(["-loglevel", "error", "-f", "lavfi", "-i", "testsrc=size=321x241:duration=1", "-f", "lavfi", "-i", "sine=duration=1", "-shortest"])
        .arg(&src)
        .status()
        .unwrap();
    assert!(made.success());
    let original = std::fs::read(&src).unwrap();
    std::fs::write(r.dir.path().join("clip.mp4"), b"mine").unwrap();
    r.call("POST", "/convert", json!({"sources": [src], "format": "mp4"})).unwrap();
    r.wait("conversion", || r.engine.db.jobs("", []).iter().all(|j| j.status == "completed" || j.status == "error"));
    let job = r.engine.db.jobs("", []).remove(0);
    assert_eq!(job.status, "completed", "{:?}", job.error);
    assert!(job.filepath.unwrap().ends_with("clip (1).mp4"));
    assert_eq!(std::fs::read(&src).unwrap(), original);
    assert_eq!(std::fs::read(r.dir.path().join("clip.mp4")).unwrap(), b"mine");
    let hidden = std::fs::read_dir(r.dir.path()).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with('.')).count();
    assert_eq!(hidden, 0, "a partial file was left behind");
}

// ---------------------------------------------------------------- converter additions, real ffmpeg

impl Rig {
    fn clip(&self, name: &str, seconds: u32) -> std::path::PathBuf {
        let path = self.dir.path().join(name);
        let made = std::process::Command::new(&self.engine.config.tools.ffmpeg)
            .args(["-loglevel", "error", "-f", "lavfi", "-i"])
            .arg(format!("testsrc2=size=640x360:rate=25:duration={seconds}"))
            .args(["-f", "lavfi", "-i"])
            .arg(format!("sine=duration={seconds}"))
            .args(["-shortest", "-g", "25"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(made.success());
        path
    }

    fn convert(&self, body: Value) -> Job {
        self.call("POST", "/convert", body).unwrap();
        self.wait("conversion", || self.engine.db.jobs("", []).iter().all(|j| j.status == "completed" || j.status == "error"));
        let job = self.engine.db.jobs("ORDER BY created_at DESC, rowid DESC", []).remove(0);
        self.engine.clear_finished();
        job
    }

    /// (format, duration, size in MB, "codec:width" per stream)
    fn probe(&self, job: &Job) -> (String, f64, f64, Vec<String>) {
        assert_eq!(job.status, "completed", "{:?}", job.error);
        let path = job.filepath.clone().unwrap();
        let out = std::process::Command::new(&self.engine.config.tools.ffprobe)
            .args(["-v", "error", "-of", "json", "-show_format", "-show_streams", &path])
            .output()
            .unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        let streams = v["streams"].as_array().unwrap().iter()
            .map(|s| format!("{}:{}", s["codec_name"].as_str().unwrap(), s["width"].as_u64().unwrap_or(0)))
            .collect();
        (
            v["format"]["format_name"].as_str().unwrap().into(),
            v["format"]["duration"].as_str().unwrap().parse().unwrap(),
            std::fs::metadata(path).unwrap().len() as f64 / 1048576.0,
            streams,
        )
    }
}

#[test]
fn compress_to_size_lands_under_the_target_and_refuses_the_impossible() {
    let r = rig();
    let src = r.clip("big.mp4", 10);
    for target in ["mp4", "webm", "mp3"] {
        let job = r.convert(json!({"sources": [src], "format": target, "options": {"target_mb": 0.5}}));
        let (_, duration, size, _) = r.probe(&job);
        assert!(size <= 0.5 && size > 0.2, "{target}: {size} MB");
        assert!((duration - 10.0).abs() < 0.3, "{target}: {duration}");
    }
    let job = r.convert(json!({"sources": [src], "format": "mp4", "options": {"target_mb": 0.05}}));
    assert_eq!(job.status, "error");
    assert!(job.error.unwrap().contains("at least"));
}

#[test]
fn trim_exact_and_fast() {
    let r = rig();
    let src = r.clip("long.mkv", 8);
    let exact = r.convert(json!({"sources": [src], "format": "mp4", "options": {"trim_start": 2.5, "trim_end": 5.0}}));
    let (format, duration, _, streams) = r.probe(&exact);
    assert!(format.contains("mp4") && (duration - 2.5).abs() < 0.15, "{format} {duration}");
    assert_eq!(streams[0], "h264:640");

    let fast = r.convert(json!({"sources": [src], "format": "mp4", "options": {"trim_start": 2.0, "trim_end": 5.0, "fast": true}}));
    assert!(fast.filepath.clone().unwrap().ends_with("long [trim].mkv"));
    let (format, duration, _, _) = r.probe(&fast);
    // stream copy can only start on a keyframe: up to one interval early, never late
    assert!(format.contains("matroska") && (2.9..=4.4).contains(&duration), "{format} {duration}");

    let late = r.convert(json!({"sources": [src], "format": "mp4", "options": {"trim_start": 60.0}}));
    assert!(late.error.unwrap().contains("after the end"));
}

#[test]
fn gif_from_a_range_has_the_asked_width_and_length() {
    let r = rig();
    let src = r.clip("anim.mp4", 6);
    let job = r.convert(json!({"sources": [src], "format": "gif", "options": {"trim_start": 1.0, "trim_end": 3.0, "gif_width": 200, "gif_fps": 10}}));
    let (format, duration, _, streams) = r.probe(&job);
    assert_eq!((format.as_str(), streams[0].as_str()), ("gif", "gif:200"));
    assert!((duration - 2.0).abs() < 0.15, "{duration}");
}

#[test]
fn a_dropped_folder_queues_its_media_files_only() {
    let r = rig();
    let folder = r.dir.path().join("in/nested");
    std::fs::create_dir_all(&folder).unwrap();
    for f in ["a.mp4", "notes.txt", "B.MKV"] {
        std::fs::write(folder.join(f), b"x").unwrap();
    }
    r.engine.settings.write().unwrap().max_concurrent = 1;
    let out = r.call("POST", "/convert", json!({"sources": [r.dir.path().join("in")], "format": "mp3"})).unwrap();
    assert_eq!(out, json!({"queued": 2}));
}

/// Whichever way the machine goes, hardware on must still produce a good file.
#[test]
fn hardware_encoding_works_or_falls_back() {
    let r = rig();
    assert!(r.engine.settings.read().unwrap().hardware);
    let src = r.clip("hw.mkv", 2);
    let job = r.convert(json!({"sources": [src], "format": "mp4"}));
    assert_eq!(r.probe(&job).3[0], "h264:640");
    println!("hardware encoder on this machine: {:?}", r.engine.hardware());
}

// ---------------------------------------------------------------- search and logins

#[test]
fn searching_uses_the_imported_cookies_and_leaves_no_copy() {
    let r = rig();
    let title = |r: &Rig| r.call("POST", "/search", json!({"query": "cats"})).unwrap()[0]["title"].clone();
    assert_eq!(title(&r), "anonymous");
    let file = r.dir.path().join("exported.txt");
    std::fs::write(&file, "# Netscape HTTP Cookie File\n.x.test\tTRUE\t/\tFALSE\t0\tsid\tsecret\n").unwrap();
    r.call("POST", "/cookies", json!({"path": file})).unwrap();
    assert_eq!(title(&r), "2 lines");
    assert!(std::fs::read_dir(r.engine.config.home.join("tmp")).unwrap().next().is_none());
    r.call("DELETE", "/cookies", json!(null)).unwrap();
    assert_eq!(title(&r), "anonymous");
    assert!(!r.engine.config.home.join("cookies.txt").exists());
}

/// Ctrl+C or closing the terminal signals the app and its supervisors together. The downloader
/// is in a group of its own, so only the supervisor can still stop it.
#[cfg(unix)]
#[test]
fn a_signalled_supervisor_takes_its_tree_with_it() {
    use std::io::BufRead;
    use std::process::{Command, Stdio};
    for signal in ["-INT", "-TERM", "-HUP"] {
        let mut sup = Command::new(env!("CARGO_BIN_EXE_supervisor"))
            .args(["sh", "-c", "sleep 30 & echo $!; wait"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        std::io::BufReader::new(sup.stdout.as_mut().unwrap()).read_line(&mut line).unwrap();
        let grandchild: u32 = line.trim().parse().unwrap();
        // `wait` would close stdin first, which stops the tree for the other reason
        let held = sup.stdin.take();
        assert!(Command::new("kill").args([signal, &sup.id().to_string()]).status().unwrap().success());
        sup.wait().unwrap();
        drop(held);
        let survived = alive(grandchild);
        if survived {
            let _ = Command::new("kill").arg(grandchild.to_string()).status();
        }
        assert!(!survived, "{signal} left a process behind");
    }
}
