//! The queue. The database is the queue: `pump` starts the oldest `queued` rows while slots are
//! free. A job whose old process is still dying keeps its slot entry, so it cannot start twice.
use crate::login;
use crate::db::{Db, Job, Schedule, ACTIVE, RUNNING};
use crate::settings::Settings;
use crate::ytdlp::{self, Line, Tools};
use crate::{convert, fields, proc, schedule};
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub enum Event {
    Changed,
    Finished { title: String, error: Option<String> },
}

pub struct Config {
    /// database, archives and settings
    pub home: PathBuf,
    /// where a blank "Save to" goes
    pub downloads: PathBuf,
    pub tools: Tools,
    /// command that runs `proc::supervise`
    pub supervisor: Vec<OsString>,
}

pub struct Engine {
    pub db: Db,
    pub config: Config,
    pub settings: RwLock<Settings>,
    running: Mutex<HashMap<String, proc::Stopper>>,
    closing: AtomicBool,
    version: Mutex<Option<String>>,
    hardware: std::sync::OnceLock<Option<convert::Hardware>>,
    emit: Box<dyn Fn(Event) + Send + Sync>,
}

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// How one child process ended.
struct Exit {
    ok: bool,
    files: Vec<String>,
    error: Option<String>,
}

impl Engine {
    pub fn new(config: Config, emit: impl Fn(Event) + Send + Sync + 'static) -> Result<Arc<Self>, String> {
        std::fs::create_dir_all(config.home.join("archives")).map_err(|e| e.to_string())?;
        // whatever a stopped yt-dlp left behind last time; only one instance ever runs
        let _ = std::fs::remove_dir_all(config.home.join("tmp"));
        std::fs::create_dir_all(config.home.join("tmp")).map_err(|e| e.to_string())?;
        let db = Db::open(&config.home.join("jobs.db")).map_err(|e| e.to_string())?;
        let settings = RwLock::new(Settings::load(&config.home.join("settings.json")));
        Ok(Arc::new(Engine { db, config, settings, running: Default::default(), closing: false.into(), version: Default::default(), hardware: Default::default(), emit: Box::new(emit) }))
    }

    /// Requeue whatever was mid-flight when the app stopped, then start the scheduler.
    pub fn start(self: &Arc<Self>) {
        self.db.exec(&format!("UPDATE jobs SET status='queued', speed=NULL, eta=NULL WHERE status IN {ACTIVE}"), []);
        self.pump();
        let me = self.clone();
        std::thread::spawn(move || {
            while !me.closing.load(SeqCst) {
                me.tick(now());
                std::thread::sleep(Duration::from_secs(20));
            }
        });
    }

    /// Stop every child. Rows stay active, which is what requeues them next time.
    pub fn shutdown(&self) {
        self.closing.store(true, SeqCst);
        for s in self.running.lock().unwrap().values() {
            s.stop();
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.running.lock().unwrap().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn is_idle(&self) -> bool {
        self.running.lock().unwrap().is_empty()
    }

    pub fn changed(&self) {
        (self.emit)(Event::Changed)
    }

    pub fn pump(self: &Arc<Self>) {
        let max = self.settings.read().unwrap().max_concurrent;
        let mut running = self.running.lock().unwrap();
        if self.closing.load(SeqCst) {
            return;
        }
        for job in self.db.jobs("WHERE status='queued' ORDER BY created_at, rowid", []) {
            if running.len() >= max {
                break;
            }
            if running.contains_key(&job.id) {
                continue;
            }
            if !self.db.update("jobs", &job.id, Some("('queued')"), fields!(status: "starting", error: None::<String>)) {
                continue;
            }
            let stopper = proc::Stopper::default();
            running.insert(job.id.clone(), stopper.clone());
            let me = self.clone();
            std::thread::spawn(move || {
                let id = job.id.clone();
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    if job.is_convert() { me.run_convert(&job) } else { me.run_download(&job) }
                }));
                if result.is_err() {
                    me.fail(&job, "Something went wrong inside the app while running this job.");
                }
                me.running.lock().unwrap().remove(&id);
                me.changed();
                me.pump();
            });
        }
        drop(running);
        self.changed();
    }

    // ------------------------------------------------------------ running one process

    /// Runs a child to completion, handing each stdout line to `on_line`.
    /// Returns None if the job was stopped, in which case the caller writes nothing.
    fn run(&self, id: &str, program: &Path, args: &[OsString], mut on_line: impl FnMut(&str)) -> Option<Exit> {
        let (mut child, stopper) = match proc::spawn(&self.config.supervisor, program, args, &self.tmp_dir()) {
            Ok(x) => x,
            Err(e) => return Some(Exit { ok: false, files: vec![], error: Some(format!("Could not start: {e}")) }),
        };
        {
            // Register under the lock, then look at the row: a pause that arrived before this
            // point has already changed the status, and one that arrives after finds the stopper.
            let mut running = self.running.lock().unwrap();
            running.insert(id.to_owned(), stopper.clone());
            let status = self.db.job(id).map(|j| j.status).unwrap_or_default();
            if self.closing.load(SeqCst) || !["starting", "downloading", "processing"].contains(&status.as_str()) {
                stopper.stop();
            }
        }
        let stderr = child.stderr.take().unwrap();
        let errors = std::thread::spawn(move || {
            let mut last = None;
            let mut tail = None;
            for line in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line).trim().to_owned();
                if line.starts_with("ERROR:") {
                    last = Some(line);
                } else if !line.is_empty() && !line.starts_with("WARNING:") {
                    tail = Some(line);
                }
            }
            last.or(tail)
        });
        let mut files = Vec::new();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut buf = Vec::new();
        while matches!(out.read_until(b'\n', &mut buf), Ok(n) if n > 0) {
            let line = String::from_utf8_lossy(&buf);
            let line = line.trim_end();
            match ytdlp::parse_line(line) {
                Some(Line::File(f)) => files.push(f),
                _ => on_line(line),
            }
            buf.clear();
        }
        let ok = child.wait().map(|s| s.success()).unwrap_or(false);
        let error = errors.join().unwrap_or(None);
        let stopped = !self.db.job(id).is_some_and(|j| ["starting", "downloading", "processing"].contains(&j.status.as_str()));
        (!stopped && !self.closing.load(SeqCst)).then_some(Exit { ok, files, error })
    }

    fn fail(&self, job: &Job, error: &str) {
        if self.db.update("jobs", &job.id, Some(RUNNING), fields!(status: "error", error: error, speed: None::<f64>, eta: None::<i64>)) {
            (self.emit)(Event::Finished { title: self.title_of(job), error: Some(error.to_owned()) });
        }
    }

    fn complete(&self, job: &Job, filepath: Option<&str>) {
        if let Some(f) = filepath {
            self.db.update("jobs", &job.id, Some(RUNNING), fields!(filepath: f));
        }
        if self.db.update("jobs", &job.id, Some(RUNNING), fields!(status: "completed", percent: 100.0, speed: None::<f64>, eta: None::<i64>, error: None::<String>)) {
            (self.emit)(Event::Finished { title: self.title_of(job), error: None });
        }
    }

    fn title_of(&self, job: &Job) -> String {
        self.db.job(&job.id).and_then(|j| j.title).unwrap_or_else(|| job.url.clone())
    }

    // ------------------------------------------------------------ download

    fn run_download(&self, job: &Job) {
        let settings = self.settings.read().unwrap().clone();
        let save_dir = self.resolve_dir(job.save_dir.as_deref().unwrap_or(""));
        if let Err(e) = std::fs::create_dir_all(&save_dir) {
            return self.fail(job, &format!("Cannot create {}: {e}", save_dir.display()));
        }
        if proc::free_space(&save_dir).is_some_and(|free| (free as f64) < settings.min_free_gb * 1073741824.0) {
            return self.fail(job, &format!("Less than {} GB free in {}. Free some space, or lower the limit in Settings.", settings.min_free_gb, save_dir.display()));
        }
        let url = match ytdlp::check_url(&job.url) {
            Ok(u) => u,
            Err(e) => return self.fail(job, &e),
        };
        let archive = job.schedule_id.as_ref().map(|s| self.archive(s));
        let mut peak = job.percent.unwrap_or(0.0).min(99.0);
        let mut subs = settings.sub_langs.as_str();
        let login = match self.login(&settings.cookies) {
            Ok(l) => l,
            Err(e) => return self.fail(job, &e),
        };
        let exit = loop {
            let mut args = ytdlp::download_args(&self.config.tools, &ytdlp::Download {
                url,
                audio: job.format.as_deref() == Some("audio"),
                quality: job.quality.as_deref().unwrap_or("best"),
                save_dir: &save_dir,
                prefix: job.file_prefix.as_deref(),
                archive: archive.as_deref(),
                sub_langs: subs,
                fragments: settings.fragments,
            });
            args.splice(0..0, login.args.iter().cloned());
            let mut written: Option<Instant> = None;
            let Some(exit) = self.run(&job.id, &self.config.tools.ytdlp, &args, |line| {
                let Some(Line::Progress { finished, percent, speed, eta, title }) = ytdlp::parse_line(line) else { return };
                if !finished && written.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
                    return;
                }
                written = (!finished).then(Instant::now);
                // video and audio arrive as separate streams; the bar never goes backwards
                // Capped below 100: the video stream finishing says nothing about the audio still to come.
                peak = percent.map_or(peak, |p| p.min(99.0).max(peak));
                self.db.update("jobs", &job.id, Some(RUNNING), fields!(
                    status: if finished { "processing" } else { "downloading" },
                    percent: (peak * 100.0).round() / 100.0,
                    speed: speed.filter(|_| !finished),
                    eta: eta.filter(|_| !finished),
                ));
                if let Some(t) = title {
                    self.db.update("jobs", &job.id, Some(RUNNING), fields!(title: t));
                }
                self.changed();
            }) else {
                return;
            };
            // a failed subtitle must not fail the video
            if !subs.is_empty() && !exit.ok && exit.error.as_deref().is_some_and(|e| e.to_lowercase().contains("subtitle")) {
                subs = "";
                continue;
            }
            break exit;
        };
        let error = || ytdlp::explain(exit.error.as_deref().unwrap_or(""), self.engine_age());
        let got = exit.files.len();
        if let Some(sid) = &job.schedule_id {
            let result = match (got, exit.ok) {
                (0, true) => "Nothing new".to_owned(),
                (0, false) => format!("Failed: {}", error()),
                _ => format!("{got} file(s) downloaded"),
            };
            self.db.update("schedules", sid, None, fields!(last_result: result));
            if got == 0 && exit.ok {
                self.db.exec("DELETE FROM jobs WHERE id=? AND status IN ('starting','downloading','processing')", [&job.id]);
                return; // an empty run every N minutes would bury the history
            }
            if got > 0 {
                return self.complete(job, exit.files.last().map(String::as_str));
            }
        }
        if exit.ok && got > 0 {
            self.complete(job, exit.files.last().map(String::as_str))
        } else if exit.ok {
            self.fail(job, "No video was found at that link.")
        } else {
            self.fail(job, &error())
        }
    }

    // ------------------------------------------------------------ convert

    pub fn probe_duration(&self, src: &Path) -> f64 {
        let mut cmd = std::process::Command::new(&self.config.tools.ffprobe);
        cmd.args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"]).arg(src);
        proc::no_window(&mut cmd);
        cmd.output().ok().and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok()).unwrap_or(0.0)
    }

    /// The first hardware H.264 encoder that really encodes here. Asked once per run.
    pub fn hardware(&self) -> Option<convert::Hardware> {
        *self.hardware.get_or_init(|| {
            convert::Hardware::ALL.iter().copied().find(|h| {
                let mut cmd = std::process::Command::new(&self.config.tools.ffmpeg);
                cmd.args(h.probe_args()).stdin(std::process::Stdio::null());
                proc::no_window(&mut cmd);
                cmd.output().is_ok_and(|o| o.status.success())
            })
        })
    }

    /// One ffmpeg run, mapped onto `from..to` of the job's progress bar.
    fn ffmpeg(&self, job: &Job, args: &[OsString], seconds: f64, from: f64, to: f64, peak: &mut f64) -> Option<Exit> {
        let (mut done, mut rate, mut written) = (0.0, 0.0, Instant::now());
        self.run(&job.id, &self.config.tools.ffmpeg, args, |line| {
            let Some((key, val)) = line.split_once('=') else { return };
            match key {
                "out_time_us" => done = val.parse::<f64>().map(|v| v / 1e6).unwrap_or(done),
                "speed" => rate = val.trim().trim_end_matches('x').parse().unwrap_or(rate),
                "progress" if seconds > 0.0 && written.elapsed() >= Duration::from_secs(1) => {
                    written = Instant::now();
                    *peak = convert::progress(*peak, from, to, done / seconds);
                    let eta = (rate > 0.0 && to >= 99.0).then(|| ((seconds - done).max(0.0) / rate) as i64);
                    self.db.update("jobs", &job.id, Some(RUNNING), fields!(percent: (*peak * 10.0).round() / 10.0, eta: eta));
                    self.changed();
                }
                _ => {}
            }
        })
    }

    fn run_convert(&self, job: &Job) {
        let src = PathBuf::from(&job.url);
        let target = job.format.as_deref().unwrap_or("mp4");
        let height: i64 = job.quality.as_deref().and_then(|q| q.parse().ok()).unwrap_or(0);
        let options: convert::Options = job.options.as_deref().and_then(|o| serde_json::from_str(o).ok()).unwrap_or_default();
        if !src.is_file() {
            return self.fail(job, &format!("Source file not found: {}", src.display()));
        }
        let source_length = self.probe_duration(&src);
        let seconds = options.length(source_length);
        if source_length > 0.0 && options.trim_start.is_some_and(|s| s >= source_length) {
            return self.fail(job, &format!("The range starts after the end of this file ({source_length:.0} seconds long)."));
        }
        let mut rate = match options.target_mb.map(|mb| convert::bitrates(mb, seconds, target)) {
            Some(Err(why)) => return self.fail(job, &why),
            Some(Ok(rate)) => Some(rate),
            None => None,
        };
        let out_dir = PathBuf::from(job.save_dir.clone().unwrap_or_default());
        if let Err(e) = std::fs::create_dir_all(&out_dir) {
            return self.fail(job, &format!("Cannot create {}: {e}", out_dir.display()));
        }
        let out = convert::unique_path(&out_dir.join(convert::out_name(&src, target, height, &options)));
        // ffmpeg runs with -n, so it writes a temporary name we own and we rename on success.
        let extension = out.extension().unwrap_or_default().to_string_lossy().into_owned();
        let partial = out.with_file_name(format!(".{}.{extension}", job.id));
        let passlog = self.tmp_dir().join(&job.id);
        self.db.update("jobs", &job.id, Some(RUNNING), fields!(status: "downloading", percent: 0.0)); // UI says "Converting"

        let wants_hardware = self.settings.read().unwrap().hardware && convert::VIDEO.contains(&target) && rate.is_none() && !options.fast;
        let mut hardware = if wants_hardware { self.hardware() } else { None };
        let mut retried = false;
        let mut peak = 0.0;
        let failure = loop {
            let _ = std::fs::remove_file(&partial);
            let passes = convert::passes(&convert::Request { src: &src, out: &partial, target, height, options: &options, rate, hardware, passlog: &passlog });
            let share = 100.0 / passes.len() as f64;
            let mut failed = None;
            for (n, args) in passes.iter().enumerate() {
                match self.ffmpeg(job, args, seconds, n as f64 * share, (n + 1) as f64 * share, &mut peak) {
                    Some(exit) if exit.ok => {}
                    Some(exit) => {
                        failed = Some(exit.error.unwrap_or_else(|| "ffmpeg failed".into()));
                        break;
                    }
                    None => {
                        let _ = std::fs::remove_file(&partial); // stopped; Retry starts over
                        return;
                    }
                }
            }
            if failed.is_some() && hardware.take().is_some() {
                continue; // the encoder passed its test but not this file: fall back to software
            }
            if let (None, Some(mb), Some((v, a))) = (&failed, options.target_mb, rate) {
                let size = std::fs::metadata(&partial).map(|m| m.len() as f64 / 1048576.0).unwrap_or(0.0);
                if size > mb {
                    if !retried {
                        retried = true;
                        let shrink = mb / size * 0.95;
                        rate = Some(((v as f64 * shrink) as u32, (a as f64 * if v == 0 { shrink } else { 1.0 }) as u32));
                        continue;
                    }
                    failed = Some(format!("The result is {size:.1} MB, over the {mb} MB target. Trim the file or lower its resolution."));
                }
            }
            break failed;
        };
        match failure {
            None => {
                let out = convert::unique_path(&out);
                match std::fs::rename(&partial, &out) {
                    Ok(()) => self.complete(job, Some(&out.to_string_lossy())),
                    Err(e) => self.fail(job, &format!("Could not save the result: {e}")),
                }
            }
            Some(why) => self.fail(job, &why),
        }
        let _ = std::fs::remove_file(&partial);
    }

    // ------------------------------------------------------------ paths

    fn tmp_dir(&self) -> PathBuf {
        self.config.home.join("tmp")
    }

    pub fn archive(&self, schedule_id: &str) -> PathBuf {
        // ids are ours, but an imported row is not trusted to be a safe file name
        let safe: String = schedule_id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        self.config.home.join("archives").join(format!("{safe}.txt"))
    }

    pub fn resolve_dir(&self, save_dir: &str) -> PathBuf {
        let s = save_dir.trim();
        if s.is_empty() {
            return self.config.downloads.clone();
        }
        let expanded = match s.strip_prefix("~/") {
            Some(rest) => std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(|h| PathBuf::from(h).join(rest)),
            None => None,
        };
        let p = expanded.unwrap_or_else(|| PathBuf::from(s));
        if p.is_absolute() { p } else { self.config.downloads.join(p) }
    }

    // ------------------------------------------------------------ jobs

    pub fn add_job(&self, job: Job) -> String {
        let id = new_id();
        self.db.insert("jobs", fields!(
            id: id, url: job.url, status: job.status, format: job.format, quality: job.quality, save_dir: job.save_dir,
            parent_id: job.parent_id, file_prefix: job.file_prefix, title: job.title, schedule_id: job.schedule_id,
            kind: job.kind, options: job.options, percent: 0.0, created_at: now(),
        ));
        id
    }

    /// A playlist parent acts on its children; anything else acts on itself.
    pub fn targets(&self, id: &str) -> Vec<Job> {
        match self.db.job(id) {
            Some(j) if j.status == "playlist" => self.db.jobs("WHERE parent_id=?", [id]),
            Some(j) => vec![j],
            None => vec![],
        }
    }

    /// Writes the new state first, then kills: the worker sees the state and stays quiet.
    fn halt(self: &Arc<Self>, id: &str, status: &str, error: Option<&str>) {
        for t in self.targets(id) {
            let running = self.running.lock().unwrap();
            if self.db.update("jobs", &t.id, Some(ACTIVE), fields!(status: status, error: error.map(str::to_owned), speed: None::<f64>, eta: None::<i64>)) {
                if let Some(s) = running.get(&t.id) {
                    s.stop();
                }
            }
        }
        self.pump();
    }

    pub fn pause(self: &Arc<Self>, id: &str) {
        self.halt(id, "paused", None)
    }

    pub fn cancel(self: &Arc<Self>, id: &str) {
        self.halt(id, "error", Some("Canceled"))
    }

    pub fn resume(self: &Arc<Self>, id: &str) {
        for t in self.targets(id) {
            self.db.update("jobs", &t.id, Some("('paused','error')"), fields!(status: "queued", error: None::<String>));
        }
        self.pump();
    }

    pub fn delete(self: &Arc<Self>, id: &str) {
        let gone: Vec<String> = self.targets(id).into_iter().map(|t| t.id).chain([id.to_owned()]).collect();
        {
            let running = self.running.lock().unwrap();
            self.db.exec("DELETE FROM jobs WHERE id=?1 OR parent_id=?1", [id]);
            for s in gone.iter().filter_map(|g| running.get(g)) {
                s.stop();
            }
        }
        self.pump();
    }

    /// Finished means completed or failed. A paused job is work in progress and is kept.
    pub fn clear_finished(&self) {
        self.db.exec("DELETE FROM jobs WHERE status IN ('completed','error')", []);
        self.db.exec("DELETE FROM jobs WHERE status='playlist' AND id NOT IN (SELECT parent_id FROM jobs WHERE parent_id IS NOT NULL)", []);
        self.changed();
    }

    // ------------------------------------------------------------ schedules

    /// Start one run of `s` and, unless `advance` is false, move its plan forward.
    pub fn launch(self: &Arc<Self>, s: &Schedule, at: f64, advance: bool) {
        let busy = !self.db.jobs(&format!("WHERE schedule_id=? AND status IN {ACTIVE} LIMIT 1"), [&s.id]).is_empty();
        let result = if busy {
            "Skipped: previous run still going"
        } else {
            self.add_job(Job {
                url: s.url.clone(), status: "queued".into(), format: Some(s.format.clone()), quality: Some(s.quality.clone()),
                save_dir: Some(s.save_dir.clone()), title: Some(s.name.clone()), schedule_id: Some(s.id.clone()), ..Default::default()
            });
            "Running"
        };
        self.db.update("schedules", &s.id, None, fields!(last_run: at, last_result: result));
        if advance {
            let when = chrono::DateTime::from_timestamp(at as i64, 0).unwrap_or_default().with_timezone(&chrono::Local);
            match (s.kind.as_str(), schedule::next_run(&s.kind, &s.at, s.every_min, when)) {
                ("once", _) | (_, Err(_)) => self.db.update("schedules", &s.id, None, fields!(enabled: 0, next_run: None::<f64>)),
                (_, Ok(next)) => self.db.update("schedules", &s.id, None, fields!(next_run: next)),
            };
        }
        self.pump();
    }

    /// Runs missed while the app was closed fire once, because `next_run` is in the past.
    pub fn tick(self: &Arc<Self>, at: f64) {
        for s in self.db.schedules("WHERE enabled=1 AND next_run<=?", [at]) {
            self.launch(&s, at, true);
        }
    }

    // ------------------------------------------------------------ yt-dlp itself

    fn ytdlp_output(&self, args: &[OsString]) -> Result<String, String> {
        let (child, _keep_alive) = proc::spawn(&self.config.supervisor, &self.config.tools.ytdlp, args, &self.tmp_dir()).map_err(|e| e.to_string())?;
        let mut child = child;
        let mut stderr = child.stderr.take().unwrap();
        let errors = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = stderr.read_to_string(&mut s);
            s
        });
        let mut out = Vec::new();
        child.stdout.take().unwrap().read_to_end(&mut out).map_err(|e| e.to_string())?;
        let ok = child.wait().map_err(|e| e.to_string())?.success();
        if ok {
            Ok(String::from_utf8_lossy(&out).into_owned())
        } else {
            let errors = errors.join().unwrap_or_default();
            Err(errors.lines().rev().find(|l| l.starts_with("ERROR:")).or(errors.lines().last()).unwrap_or("yt-dlp failed").to_owned())
        }
    }

    pub fn engine_version(&self) -> Option<String> {
        let mut cached = self.version.lock().unwrap();
        if cached.is_none() {
            *cached = self.ytdlp_output(&["--ignore-config".into(), "--version".into()]).ok().map(|v| v.trim().to_owned());
        }
        cached.clone()
    }

    pub fn engine_age(&self) -> Option<i64> {
        self.engine_version().and_then(|v| ytdlp::age_days(&v))
    }

    pub fn flat_info(&self, url: &str) -> Result<serde_json::Value, String> {
        let url = ytdlp::check_url(url)?;
        self.json_from_site(ytdlp::resolve_args(&self.config.tools, url))
    }

    pub fn search(&self, query: &str) -> Result<Vec<ytdlp::Found>, String> {
        let args = ytdlp::search_args(&self.config.tools, query, 15)?;
        Ok(ytdlp::parse_search(&self.json_from_site(args)?))
    }

    fn login(&self, choice: &str) -> Result<login::Login, String> {
        login::for_run(choice, &self.config.home, &self.tmp_dir())
    }

    fn json_from_site(&self, mut args: Vec<OsString>) -> Result<serde_json::Value, String> {
        let choice = self.settings.read().unwrap().cookies.clone();
        let login = self.login(&choice)?;
        args.splice(0..0, login.args.iter().cloned());
        let out = self.ytdlp_output(&args).map_err(|e| ytdlp::explain(&e, None))?;
        serde_json::from_str(&out).map_err(|_| "Nothing could be read from that link.".into())
    }

    fn previous_engine(&self) -> PathBuf {
        self.config.tools.ytdlp.with_extension("previous")
    }

    /// yt-dlp's own updater checks the release's SHA-256 sums. We keep the old copy.
    pub fn update_engine(&self) -> Result<String, String> {
        if !self.is_idle() {
            return Err("Wait for running jobs to finish, or pause them, before updating.".into());
        }
        // keep the old copy aside; it only replaces `.previous` if the version really changed
        let before = self.engine_version();
        let spare = self.config.tools.ytdlp.with_extension("spare");
        std::fs::copy(&self.config.tools.ytdlp, &spare).map_err(|e| e.to_string())?;
        let out = self.ytdlp_output(&["--ignore-config".into(), "-U".into()]);
        *self.version.lock().unwrap() = None;
        match self.engine_version() {
            None => {
                std::fs::rename(&spare, &self.config.tools.ytdlp).map_err(|e| e.to_string())?;
                *self.version.lock().unwrap() = None;
                return Err("The update did not run, so the previous version was restored.".into());
            }
            after if after != before => std::fs::rename(&spare, self.previous_engine()).map_err(|e| e.to_string())?,
            _ => {
                let _ = std::fs::remove_file(&spare);
            }
        }
        out.map(|o| o.lines().last().unwrap_or("Updated").to_owned())
    }

    pub fn rollback_engine(&self) -> Result<(), String> {
        if !self.is_idle() {
            return Err("Wait for running jobs to finish, or pause them, before changing versions.".into());
        }
        std::fs::copy(self.previous_engine(), &self.config.tools.ytdlp).map_err(|_| "There is no previous version to go back to.".to_owned())?;
        *self.version.lock().unwrap() = None;
        Ok(())
    }
}
