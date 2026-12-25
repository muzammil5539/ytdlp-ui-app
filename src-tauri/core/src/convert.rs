//! ffmpeg argument building. The source is only ever read.
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub const AUDIO: [&str; 3] = ["mp3", "m4a", "opus"];
pub const VIDEO: [&str; 3] = ["mp4", "mkv", "webm"];
pub const HEIGHTS: [i64; 7] = [0, 360, 480, 720, 1080, 1440, 2160];
/// Below this the picture is unrecognisable, so the target is refused instead.
const MIN_VIDEO_KBPS: f64 = 60.0;
const MIN_AUDIO_KBPS: f64 = 32.0;

/// The extras beyond format and height, stored with the job.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Options {
    pub trim_start: Option<f64>,
    pub trim_end: Option<f64>,
    /// copy the streams instead of re-encoding: instant, but cuts on keyframes
    pub fast: bool,
    pub target_mb: Option<f64>,
    pub gif_width: Option<u32>,
    pub gif_fps: Option<u32>,
}

impl Options {
    pub fn trimmed(&self) -> bool {
        self.trim_start.is_some() || self.trim_end.is_some()
    }

    pub fn check(&self, target: &str) -> Result<(), String> {
        let (start, end) = (self.trim_start.unwrap_or(0.0), self.trim_end);
        if !(start >= 0.0 && end.is_none_or(|e| e > start)) {
            return Err("The end of the range has to come after its start.".into());
        }
        if self.fast && !self.trimmed() {
            return Err("Fast mode is only for trimming.".into());
        }
        if self.target_mb.is_some() {
            if self.fast || target == "gif" {
                return Err("A target size cannot be combined with fast trim or GIF.".into());
            }
            if self.target_mb.is_some_and(|m| m.is_nan() || m <= 0.0) {
                return Err("The target size has to be more than zero.".into());
            }
        }
        if self.gif_width.is_some_and(|w| !(16..=1920).contains(&w)) || self.gif_fps.is_some_and(|f| !(1..=50).contains(&f)) {
            return Err("GIF width is 16 to 1920 pixels and frame rate 1 to 50.".into());
        }
        Ok(())
    }

    /// How long the result will be, given the source's length.
    pub fn length(&self, source: f64) -> f64 {
        let end = self.trim_end.map_or(source, |e| if source > 0.0 { e.min(source) } else { e });
        (end - self.trim_start.unwrap_or(0.0)).max(0.0)
    }
}

/// Video and audio bit rates in kbit/s that fit `mb` mebibytes into `seconds`.
pub fn bitrates(mb: f64, seconds: f64, target: &str) -> Result<(u32, u32), String> {
    if seconds <= 0.0 {
        return Err("The length of this file cannot be read, so a target size cannot be worked out.".into());
    }
    let total = mb * 8192.0 / seconds * 0.95; // the rest is the container's overhead
    let (video, audio) = if AUDIO.contains(&target) {
        (0.0, total.min(320.0))
    } else {
        let audio = (total * 0.15).clamp(MIN_AUDIO_KBPS, 128.0);
        (total - audio, audio)
    };
    let enough = if AUDIO.contains(&target) { audio >= MIN_AUDIO_KBPS } else { video >= MIN_VIDEO_KBPS };
    if !enough {
        let floor = if AUDIO.contains(&target) { MIN_AUDIO_KBPS } else { MIN_VIDEO_KBPS + MIN_AUDIO_KBPS };
        let need = floor * seconds / 8192.0 / 0.95;
        return Err(format!("{mb} MB is too small for {seconds:.0} seconds. It needs at least {:.1} MB; trim the file or raise the target.", need + 0.05));
    }
    Ok((video as u32, audio as u32))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hardware {
    Nvenc,
    Qsv,
    Amf,
    Vaapi,
}

impl Hardware {
    pub const ALL: &'static [Hardware] = if cfg!(windows) {
        &[Hardware::Nvenc, Hardware::Qsv, Hardware::Amf]
    } else {
        &[Hardware::Nvenc, Hardware::Qsv, Hardware::Vaapi]
    };

    fn before_input(self) -> &'static [&'static str] {
        match self {
            Hardware::Vaapi => &["-vaapi_device", "/dev/dri/renderD128"],
            _ => &[],
        }
    }

    fn encoder(self) -> &'static [&'static str] {
        match self {
            Hardware::Nvenc => &["-c:v", "h264_nvenc", "-cq", "23"],
            Hardware::Qsv => &["-c:v", "h264_qsv", "-global_quality", "23"],
            Hardware::Amf => &["-c:v", "h264_amf", "-quality", "balanced"],
            Hardware::Vaapi => &["-c:v", "h264_vaapi", "-qp", "23"],
        }
    }

    /// A one-frame encode. Being listed by ffmpeg does not mean an encoder works here.
    pub fn probe_args(self) -> Vec<OsString> {
        let mut a = words(&["-hide_banner", "-loglevel", "error", "-nostdin"]);
        a.extend(words(self.before_input()));
        a.extend(words(&["-f", "lavfi", "-i", "color=size=320x240:duration=0.1"]));
        if self == Hardware::Vaapi {
            a.extend(words(&["-vf", "format=nv12,hwupload"]));
        }
        a.extend(words(self.encoder()));
        a.extend(words(&["-frames:v", "1", "-f", "null", "-"]));
        a
    }
}

fn words(w: &[&str]) -> Vec<OsString> {
    w.iter().map(OsString::from).collect()
}

fn audio_codec(target: &str, kbps: Option<u32>) -> Vec<OsString> {
    let (codec, quality): (&str, &[&str]) = match target {
        "mp3" => ("libmp3lame", &["-q:a", "2"]),
        "m4a" => ("aac", &["-b:a", "192k"]),
        "opus" | "webm" => ("libopus", &["-b:a", "128k"]),
        _ => ("aac", &["-b:a", "160k"]),
    };
    let mut a = words(&["-c:a", codec]);
    match kbps {
        Some(k) => a.extend(["-b:a".into(), format!("{k}k").into()]),
        None => a.extend(words(quality)),
    }
    a
}

pub struct Request<'a> {
    pub src: &'a Path,
    pub out: &'a Path,
    pub target: &'a str,
    pub height: i64,
    pub options: &'a Options,
    /// video and audio kbit/s for a target size
    pub rate: Option<(u32, u32)>,
    pub hardware: Option<Hardware>,
    /// where two-pass keeps its statistics
    pub passlog: &'a Path,
}

/// The ffmpeg runs for one job, in order: two for a video with a target size, otherwise one.
/// `-n` makes ffmpeg itself refuse to overwrite, whatever happened since the name was chosen.
pub fn passes(r: &Request) -> Vec<Vec<OsString>> {
    let video = VIDEO.contains(&r.target);
    let two_pass = video && r.rate.is_some();
    // hardware encoders have no real two-pass, so a target size is encoded in software
    let hardware = r.hardware.filter(|_| video && !two_pass && !r.options.fast && r.target != "webm");

    let mut head = words(&["-hide_banner", "-loglevel", "error", "-nostdin", "-n"]);
    if let Some(h) = hardware {
        head.extend(words(h.before_input()));
    }
    if let Some(s) = r.options.trim_start {
        head.extend(["-ss".into(), format!("{s:.3}").into()]);
    }
    if let Some(e) = r.options.trim_end {
        head.extend(["-t".into(), format!("{:.3}", e - r.options.trim_start.unwrap_or(0.0)).into()]);
    }
    head.extend(["-i".into(), r.src.into()]);
    head.extend(words(&["-map_metadata", "0"]));
    let tail: Vec<OsString> = [words(&["-progress", "pipe:1", "-nostats"]), vec![r.out.into()]].concat();

    if r.options.fast {
        return vec![[head, words(&["-map", "0:v?", "-map", "0:a?", "-c", "copy", "-avoid_negative_ts", "make_zero"]), tail].concat()];
    }
    if r.target == "gif" {
        let filter = format!(
            "[0:v:0]fps={},scale='min({},iw)':-1:flags=lanczos,split[a][b];[a]palettegen[p];[b][p]paletteuse",
            r.options.gif_fps.unwrap_or(12),
            r.options.gif_width.unwrap_or(480),
        );
        return vec![[head, vec!["-filter_complex".into(), filter.into(), "-an".into()], tail].concat()];
    }
    if AUDIO.contains(&r.target) {
        let map = words(&["-map", "0:a:0", "-vn"]);
        return vec![[head, map, audio_codec(r.target, r.rate.map(|x| x.1)), tail].concat()];
    }

    let mut body = words(&["-map", "0:v:0", "-sn"]);
    // never upscale; both sides stay even, which H.264 requires even at "keep original"
    let mut scale = if r.height > 0 {
        format!("scale=-2:'trunc(min({},ih)/2)*2'", r.height)
    } else {
        "scale=trunc(iw/2)*2:trunc(ih/2)*2".into()
    };
    if hardware == Some(Hardware::Vaapi) {
        scale.push_str(",format=nv12,hwupload");
    }
    body.extend(["-vf".into(), scale.into()]);
    match (hardware, r.target) {
        (Some(h), _) => body.extend(words(h.encoder())),
        // the default VP9 speed is several times slower for little gain
        (None, "webm") => body.extend(words(&["-c:v", "libvpx-vp9", "-row-mt", "1", "-deadline", "good", "-cpu-used", "2"])),
        (None, _) => body.extend(words(&["-c:v", "libx264", "-preset", "medium"])),
    }
    match r.rate {
        Some((v, _)) => body.extend(["-b:v".into(), format!("{v}k").into()]),
        None if r.target == "webm" => body.extend(words(&["-crf", "32", "-b:v", "0"])),
        None if hardware.is_none() => body.extend(words(&["-crf", "23"])),
        None => {}
    }
    let mut sound = words(&["-map", "0:a:0?"]);
    sound.extend(audio_codec(r.target, r.rate.map(|x| x.1)));
    if r.target == "mp4" {
        sound.extend(words(&["-movflags", "+faststart"]));
    }
    if !two_pass {
        return vec![[head, body, sound, tail].concat()];
    }
    let log: Vec<OsString> = vec!["-passlogfile".into(), r.passlog.into()];
    let first = [head.clone(), body.clone(), log.clone(), words(&["-pass:v", "1", "-an", "-f", "null", "-progress", "pipe:1", "-nostats", "-"])].concat();
    let second = [head, body, log, words(&["-pass:v", "2"]), sound, tail].concat();
    vec![first, second]
}

pub fn out_name(src: &Path, target: &str, height: i64, options: &Options) -> String {
    let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "video".into());
    let mut suffix = String::new();
    if options.trimmed() && target != "gif" {
        suffix.push_str(" [trim]");
    }
    if height > 0 && VIDEO.contains(&target) && !options.fast {
        suffix.push_str(&format!(" [{height}p]"));
    }
    if let Some(mb) = options.target_mb {
        suffix.push_str(&format!(" [{mb}MB]"));
    }
    // a stream copy keeps the source's container, which is known to hold its codecs
    let ext = match src.extension() {
        Some(e) if options.fast => e.to_string_lossy().into_owned(),
        _ => target.to_owned(),
    };
    format!("{stem}{suffix}.{ext}")
}

pub fn unique_path(p: &Path) -> PathBuf {
    let stem = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let mut out = p.to_path_buf();
    let mut n = 1;
    while out.exists() {
        out = p.with_file_name(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    out
}

/// Where the bar goes for `fraction` of the pass covering `from..to`. A retry starts ffmpeg over,
/// so it never goes below `peak`; 100 is left for the finished job.
pub fn progress(peak: f64, from: f64, to: f64, fraction: f64) -> f64 {
    (from + fraction.clamp(0.0, 1.0) * (to - from)).min(99.0).max(peak)
}

/// Files a dropped folder contributes.
pub fn is_media(p: &Path) -> bool {
    const EXT: [&str; 16] = ["mp4", "mkv", "webm", "mov", "avi", "flv", "wmv", "m4v", "mpg", "ts", "mp3", "m4a", "opus", "ogg", "wav", "flac"];
    p.extension().is_some_and(|e| EXT.contains(&e.to_string_lossy().to_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(target: &str, height: i64, options: Options, hardware: Option<Hardware>) -> Vec<String> {
        let rate = options.target_mb.map(|_| (500, 96));
        passes(&Request { src: Path::new("in.mov"), out: Path::new("out.x"), target, height, options: &options, rate, hardware, passlog: Path::new("log") })
            .iter()
            .map(|p| p.iter().map(|s| s.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" "))
            .collect()
    }

    #[test]
    fn video_only_scales_down_and_audio_drops_the_picture() {
        let one = |t, h| joined(t, h, Options::default(), None).remove(0);
        assert!(one("mp4", 720).contains("min(720,ih)") && one("mp4", 720).contains("libx264"));
        assert!(one("mkv", 0).contains("trunc(iw/2)*2"));
        assert!(one("mp3", 1080).contains("-vn") && !one("mp3", 1080).contains("-vf"));
        for t in AUDIO.iter().chain(&VIDEO) {
            assert!(one(t, 0).ends_with("out.x") && one(t, 0).contains(" -n "), "{t}");
        }
    }

    #[test]
    fn trim_size_gif_and_hardware_shape_the_command() {
        let fast = Options { trim_start: Some(1.0), trim_end: Some(3.5), fast: true, ..Default::default() };
        let c = joined("mp4", 720, fast.clone(), Some(Hardware::Nvenc)).remove(0);
        assert!(c.contains("-ss 1.000 -t 2.500 -i") && c.contains("-c copy") && !c.contains("nvenc") && !c.contains("-vf"), "{c}");
        assert_eq!(out_name(Path::new("a.mkv"), "mp4", 720, &fast), "a [trim].mkv");

        let size = Options { target_mb: Some(8.0), ..Default::default() };
        let c = joined("mp4", 0, size, Some(Hardware::Nvenc));
        assert!(c.len() == 2 && c[0].contains("-pass:v 1") && c[1].contains("-pass:v 2") && !c[1].contains("nvenc") && c[1].contains("-b:v 500k"));

        let c = joined("gif", 0, Options { gif_width: Some(320), gif_fps: Some(8), ..Default::default() }, None).remove(0);
        assert!(c.contains("fps=8") && c.contains("min(320,iw)") && c.contains("palettegen"));

        assert!(joined("mp4", 0, Options::default(), Some(Hardware::Vaapi))[0].contains("hwupload"));
        assert!(joined("webm", 0, Options::default(), Some(Hardware::Nvenc))[0].contains("libvpx"), "H.264 hardware cannot write webm");
    }

    #[test]
    fn impossible_requests_are_refused_with_a_reason() {
        assert!(bitrates(0.1, 600.0, "mp4").unwrap_err().contains("at least"));
        assert!(bitrates(1.0, 0.0, "mp4").is_err());
        let (v, a) = bitrates(8.0, 60.0, "mp4").unwrap();
        assert!(v > 800 && a == 128);
        let bad = |o: Options, t| o.check(t).is_err();
        assert!(bad(Options { trim_start: Some(5.0), trim_end: Some(2.0), ..Default::default() }, "mp4"));
        assert!(bad(Options { fast: true, ..Default::default() }, "mp4"));
        assert!(bad(Options { target_mb: Some(5.0), ..Default::default() }, "gif"));
        assert!(bad(Options { gif_fps: Some(0), ..Default::default() }, "gif"));
        assert_eq!(Options { trim_start: Some(1.0), ..Default::default() }.length(10.0), 9.0);
    }

    #[test]
    fn a_retried_encode_does_not_move_the_bar_backwards() {
        assert_eq!(progress(0.0, 50.0, 100.0, 0.5), 75.0);
        assert_eq!(progress(75.0, 0.0, 50.0, 0.1), 75.0);
        assert_eq!(progress(75.0, 50.0, 100.0, 1.0), 99.0);
    }

    #[test]
    fn existing_files_are_stepped_around() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("x.mp4"), b"").unwrap();
        std::fs::write(d.path().join("x (1).mp4"), b"").unwrap();
        assert_eq!(unique_path(&d.path().join("x.mp4")).file_name().unwrap(), "x (2).mp4");
        let none = Options::default();
        assert_eq!(out_name(Path::new("/a/clip.webm"), "mp4", 720, &none), "clip [720p].mp4");
        assert_eq!(out_name(Path::new("/a/clip.webm"), "mp3", 720, &none), "clip.mp3");
    }
}
