//! Everything that knows yt-dlp's command line and output.
use serde_json::Value;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub const STALE_AFTER_DAYS: i64 = 90;

const PROGRESS_TEMPLATE: &str = "download:PROGRESS {\"p\":%(progress.{status,downloaded_bytes,total_bytes,total_bytes_estimate,speed,eta,filename})j,\"i\":%(info.{title,playlist_index,n_entries})j}";
const FILE_TEMPLATE: &str = "after_move:FILE %(filepath)j";

/// Where the bundled tools are. yt-dlp is the writable copy so it can be updated.
#[derive(Debug, Clone)]
pub struct Tools {
    pub ytdlp: PathBuf,
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub deno: PathBuf,
}

/// Only web links reach yt-dlp. Callers also put `--` before the URL.
pub fn check_url(url: &str) -> Result<&str, String> {
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    let host = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://"));
    match host {
        Some(h) if !h.is_empty() && !h.starts_with('/') && !url.contains(char::is_whitespace) && !url.contains(char::is_control) => Ok(url),
        _ => Err("That is not a web link. It has to start with http:// or https://".into()),
    }
}

fn base(tools: &Tools) -> Vec<OsString> {
    let mut a: Vec<OsString> = ["--ignore-config", "--encoding", "utf-8", "--color", "never", "--no-js-runtimes", "--js-runtimes"].map(Into::into).into();
    let mut js = OsString::from("deno:");
    js.push(&tools.deno);
    a.push(js);
    a.push("--ffmpeg-location".into());
    a.push(tools.ffmpeg.parent().unwrap_or(Path::new(".")).into());
    a
}

pub struct Download<'a> {
    pub url: &'a str,
    pub audio: bool,
    pub quality: &'a str,
    pub save_dir: &'a Path,
    pub prefix: Option<&'a str>,
    /// Set for scheduled runs.
    pub archive: Option<&'a Path>,
    pub sub_langs: &'a str,
    pub fragments: u32,
}

pub fn download_args(tools: &Tools, d: &Download) -> Vec<OsString> {
    let mut a = base(tools);
    let mut push = |items: &[&str]| a.extend(items.iter().map(OsString::from));
    push(&["--newline", "--progress", "--progress-template", PROGRESS_TEMPLATE, "--print", FILE_TEMPLATE]);
    push(&["--retries", "10", "--fragment-retries", "10", "-N", &d.fragments.to_string()]);
    match d.archive {
        // a scheduled run may be a whole channel: one dead video must not abort it
        Some(file) => push(&["--no-abort-on-error", "--download-archive", &file.to_string_lossy()]),
        None => push(&["--abort-on-error"]),
    }
    if d.audio {
        push(&["-f", "bestaudio/best", "-x", "--audio-format", "m4a", "--embed-metadata"]);
    } else if let Some(h) = match d.quality { "1080p" => Some(1080), "720p" => Some(720), _ => None } {
        push(&["-f", &format!("bestvideo[height<={h}]+bestaudio/best[height<={h}]/best")]);
    }
    if !d.sub_langs.is_empty() {
        push(&["--write-subs", "--write-auto-subs", "--sub-langs", d.sub_langs, "--embed-subs"]);
    }
    // `.200B` keeps long titles under the filesystem's name limit.
    let name = match (d.archive, d.prefix) {
        (Some(_), _) => "%(playlist_title,uploader|Misc).100B/%(title).200B.%(ext)s".to_string(),
        (None, Some(p)) => format!("{p} - %(title).200B.%(ext)s"),
        (None, None) => "%(title).200B.%(ext)s".to_string(),
    };
    push(&["-P"]);
    a.push(d.save_dir.into());
    a.extend(["-o".into(), name.into(), "--".into(), d.url.into()]);
    a
}

pub fn resolve_args(tools: &Tools, url: &str) -> Vec<OsString> {
    let mut a = base(tools);
    a.extend(["-J", "--flat-playlist", "--no-warnings", "--", url].map(OsString::from));
    a
}

/// `ytsearchN:` is built here, so a query can never be read as a link or an option.
pub fn search_args(tools: &Tools, query: &str, count: u32) -> Result<Vec<OsString>, String> {
    let query = query.trim();
    if query.is_empty() || query.len() > 200 || query.contains(char::is_control) {
        return Err("Type a few words to search for.".into());
    }
    Ok(resolve_args(tools, &format!("ytsearch{count}:{query}")))
}

#[derive(Debug, serde::Serialize, PartialEq)]
pub struct Found {
    pub url: String,
    pub title: String,
    pub channel: String,
    /// seconds; absent for live streams
    pub duration: Option<f64>,
    pub thumbnail: Option<String>,
}

pub fn parse_search(info: &Value) -> Vec<Found> {
    let text = |v: &Value| v.as_str().map(str::to_owned);
    info["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let url = text(&e["url"]).filter(|u| check_url(u).is_ok())?;
            Some(Found {
                title: text(&e["title"]).unwrap_or_else(|| url.clone()),
                channel: text(&e["channel"]).or_else(|| text(&e["uploader"])).unwrap_or_default(),
                duration: e["duration"].as_f64(),
                thumbnail: e["thumbnails"].as_array().and_then(|t| t.first()).and_then(|t| text(&t["url"])),
                url,
            })
        })
        .collect()
}

#[derive(Debug, PartialEq)]
pub enum Line {
    Progress { finished: bool, percent: Option<f64>, speed: Option<f64>, eta: Option<i64>, title: Option<String> },
    File(String),
}

/// Anything that is not one of our two line shapes, or is broken, is ignored.
pub fn parse_line(line: &str) -> Option<Line> {
    if let Some(json) = line.strip_prefix("FILE ") {
        return serde_json::from_str(json).ok().map(Line::File);
    }
    let v: Value = serde_json::from_str(line.strip_prefix("PROGRESS ")?).ok()?;
    let (p, i) = (v.get("p")?, &v["i"]);
    let finished = p["status"] == "finished";
    let total = p["total_bytes"].as_f64().or_else(|| p["total_bytes_estimate"].as_f64()).filter(|t| *t > 0.0);
    let percent = total.zip(p["downloaded_bytes"].as_f64()).map(|(t, done)| {
        let one = (done / t * 100.0).min(100.0);
        match (i["n_entries"].as_f64(), i["playlist_index"].as_f64()) {
            (Some(n), Some(idx)) if n > 0.0 && idx > 0.0 => ((idx - 1.0) * 100.0 + one) / n,
            _ => one,
        }
    });
    Some(Line::Progress {
        finished,
        percent,
        speed: p["speed"].as_f64(),
        eta: p["eta"].as_f64().map(|e| e as i64),
        title: i["title"].as_str().map(str::to_owned),
    })
}

/// Days since a `YYYY.MM.DD` version string.
pub fn age_days(version: &str) -> Option<i64> {
    let date = chrono::NaiveDate::parse_from_str(version.get(..10)?, "%Y.%m.%d").ok()?;
    Some((chrono::Local::now().date_naive() - date).num_days())
}

/// Turns yt-dlp's raw message into something the person reading it can act on.
pub fn explain(err: &str, age: Option<i64>) -> String {
    let err = if err.is_empty() { "Download failed" } else { err };
    let low = err.to_lowercase();
    let looks_stale = ["403", "forbidden", "unable to extract", "nsig"].iter().any(|s| low.contains(s));
    if ["cookie database", "failed to decrypt", "cookies database", "could not decrypt"].iter().any(|s| low.contains(s)) {
        return format!("{err}\n\nThe browser's cookies could not be read. Close that browser and retry, or export a cookies.txt and import it in Settings.");
    }
    if ["sign in", "log in", "login required", "private video", "members-only", "confirm your age"].iter().any(|s| low.contains(s)) {
        return format!("{err}\n\nThis needs an account. Choose your browser under Site logins in Settings, then press Retry.");
    }
    match age {
        Some(days) if looks_stale && days > STALE_AFTER_DAYS => format!(
            "{err}\n\nThe downloader engine is {days} days old, which is the usual cause. Update it in Settings, then press Retry."
        ),
        _ if looks_stale => format!("{err}\n\nIf this keeps happening, update the downloader engine in Settings, then press Retry. If the video needs an account, set up Site logins there."),
        _ if low.contains("no space left") => format!("{err}\n\nThe disk is full. Free some space, then press Retry."),
        _ => err.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools() -> Tools {
        Tools { ytdlp: "/b/yt-dlp".into(), ffmpeg: "/b/ffmpeg".into(), ffprobe: "/b/ffprobe".into(), deno: "/b/deno".into() }
    }

    fn args(d: Download) -> Vec<String> {
        download_args(&tools(), &d).iter().map(|s| s.to_string_lossy().into_owned()).collect()
    }

    fn plain<'a>() -> Download<'a> {
        Download { url: "https://x/v", audio: false, quality: "best", save_dir: Path::new("/d"), prefix: None, archive: None, sub_langs: "", fragments: 10 }
    }

    #[test]
    fn only_web_links_are_accepted() {
        assert!(check_url(" https://youtu.be/x ").is_ok());
        for bad in ["u", "file:///etc/passwd", "--exec=rm", "https://", "https:///x", "http://a b", "javascript:alert(1)"] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_url_is_last_and_after_a_double_dash_and_config_is_ignored() {
        let a = args(plain());
        assert_eq!(&a[a.len() - 2..], ["--", "https://x/v"]);
        assert!(a.contains(&"--ignore-config".into()) && a.contains(&"deno:/b/deno".into()));
        assert!(a.contains(&"--abort-on-error".into()) && !a.contains(&"--write-subs".into()));
    }

    #[test]
    fn options_follow_the_request() {
        let a = args(Download { audio: true, sub_langs: "en", ..plain() });
        assert!(a.contains(&"-x".into()) && a.contains(&"--embed-subs".into()));
        let a = args(Download { quality: "720p", prefix: Some("02"), ..plain() });
        assert!(a.iter().any(|s| s.contains("height<=720")) && a.contains(&"02 - %(title).200B.%(ext)s".into()));
        let a = args(Download { archive: Some(Path::new("/a/s.txt")), ..plain() });
        assert!(a.contains(&"--no-abort-on-error".into()) && a.contains(&"/a/s.txt".into()));
    }

    #[test]
    fn progress_is_scaled_across_a_playlist() {
        let l = r#"PROGRESS {"p":{"status":"downloading","downloaded_bytes":5242880,"total_bytes":20971520,"speed":1048576,"eta":15},"i":{"playlist_index":2,"n_entries":4}}"#;
        assert!(matches!(parse_line(l), Some(Line::Progress { percent: Some(p), eta: Some(15), .. }) if p == 31.25));
        let no_total = r#"PROGRESS {"p":{"status":"downloading","downloaded_bytes":5},"i":{}}"#;
        assert!(matches!(parse_line(no_total), Some(Line::Progress { percent: None, .. })));
        for junk in ["PROGRESS {oops", "PROGRESS {}", "[youtube] x", "FILE nope"] {
            assert_eq!(parse_line(junk), None, "{junk}");
        }
        assert_eq!(parse_line(r#"FILE "/d/a b.mp4""#), Some(Line::File("/d/a b.mp4".into())));
    }

    #[test]
    fn search_stays_a_search_and_bad_results_are_dropped() {
        let a = search_args(&tools(), " --exec rm ", 5).unwrap();
        assert_eq!(a.last().unwrap(), "ytsearch5:--exec rm");
        assert_eq!(a[a.len() - 2], "--");
        assert!(search_args(&tools(), "  ", 5).is_err() && search_args(&tools(), "a\nb", 5).is_err());
        let info = serde_json::json!({"entries": [
            {"url": "https://www.youtube.com/watch?v=a", "title": "A", "channel": "C", "duration": 61, "thumbnails": [{"url": "https://i.ytimg.com/a.jpg"}]},
            {"url": "https://www.youtube.com/watch?v=live", "uploader": "U"},
            {"url": "file:///etc/passwd"}, null
        ]});
        let found = parse_search(&info);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].channel.as_str(), found[0].duration), ("C", Some(61.0)));
        assert_eq!((found[1].channel.as_str(), found[1].duration, found[1].title.as_str()), ("U", None, "https://www.youtube.com/watch?v=live"));
    }

    #[test]
    fn errors_say_what_to_do() {
        let raw = "ERROR: HTTP Error 403: Forbidden";
        let out = explain(raw, Some(150));
        assert!(out.contains(raw) && out.contains("150 days old") && out.contains("Settings"));
        assert!(explain(raw, Some(3)).contains("update the downloader engine"));
        assert_eq!(explain("ERROR: Video unavailable", Some(150)), "ERROR: Video unavailable");
        assert!(explain("ERROR: Private video", Some(3)).contains("Site logins"));
        assert!(explain("ERROR: Could not copy Chrome cookie database", None).contains("cookies.txt"));
        assert_eq!(explain("", None), "Download failed");
        assert!(age_days("2020.01.01").unwrap() > 2000 && age_days("nightly").is_none());
    }
}
