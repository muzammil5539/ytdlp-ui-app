//! ffmpeg argument building. The source is only ever read.
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub const AUDIO: [&str; 3] = ["mp3", "m4a", "opus"];
pub const VIDEO: [&str; 3] = ["mp4", "mkv", "webm"];
pub const HEIGHTS: [i64; 7] = [0, 360, 480, 720, 1080, 1440, 2160];

fn codecs(target: &str) -> &'static [&'static str] {
    match target {
        "mp4" => &["-c:v", "libx264", "-crf", "23", "-preset", "medium", "-c:a", "aac", "-b:a", "160k", "-movflags", "+faststart"],
        "mkv" => &["-c:v", "libx264", "-crf", "23", "-preset", "medium", "-c:a", "aac", "-b:a", "160k"],
        "webm" => &["-c:v", "libvpx-vp9", "-crf", "32", "-b:v", "0", "-row-mt", "1", "-c:a", "libopus", "-b:a", "128k"],
        "mp3" => &["-c:a", "libmp3lame", "-q:a", "2"],
        "m4a" => &["-c:a", "aac", "-b:a", "192k"],
        "opus" => &["-c:a", "libopus", "-b:a", "128k"],
        _ => &[],
    }
}

/// `-n` makes ffmpeg itself refuse to overwrite, whatever happened since the name was chosen.
pub fn args(src: &Path, out: &Path, target: &str, height: i64) -> Vec<OsString> {
    let mut a: Vec<OsString> = ["-hide_banner", "-loglevel", "error", "-nostdin", "-n", "-i"].map(Into::into).into();
    a.push(src.into());
    a.extend(["-map_metadata", "0"].map(OsString::from));
    if AUDIO.contains(&target) {
        a.extend(["-map", "0:a:0", "-vn"].map(OsString::from));
    } else {
        a.extend(["-map", "0:v:0", "-map", "0:a:0?", "-sn"].map(OsString::from));
        // never upscale; both sides stay even, which H.264 requires even at "keep original"
        let scale = if height > 0 { format!("scale=-2:'trunc(min({height},ih)/2)*2'") } else { "scale=trunc(iw/2)*2:trunc(ih/2)*2".into() };
        a.extend(["-vf".into(), scale.into()]);
    }
    a.extend(codecs(target).iter().map(OsString::from));
    a.extend(["-progress", "pipe:1", "-nostats"].map(OsString::from));
    a.push(out.into());
    a
}

pub fn out_name(src: &Path, target: &str, height: i64) -> String {
    let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "video".into());
    let suffix = if height > 0 && VIDEO.contains(&target) { format!(" [{height}p]") } else { String::new() };
    format!("{stem}{suffix}.{target}")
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

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(target: &str, h: i64) -> String {
        args(Path::new("in.mov"), Path::new("out.x"), target, h).iter().map(|s| s.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn video_only_scales_down_and_audio_drops_the_picture() {
        assert!(joined("mp4", 720).contains("min(720,ih)") && joined("mp4", 720).contains("libx264"));
        assert!(joined("mkv", 0).contains("trunc(iw/2)*2"));
        assert!(joined("mp3", 1080).contains("-vn") && !joined("mp3", 1080).contains("-vf"));
        for t in AUDIO.iter().chain(&VIDEO) {
            assert!(!codecs(t).is_empty() && joined(t, 0).ends_with("out.x") && joined(t, 0).contains(" -n "));
        }
    }

    #[test]
    fn existing_files_are_stepped_around() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("x.mp4"), b"").unwrap();
        std::fs::write(d.path().join("x (1).mp4"), b"").unwrap();
        assert_eq!(unique_path(&d.path().join("x.mp4")).file_name().unwrap(), "x (2).mp4");
        assert_eq!(out_name(Path::new("/a/clip.webm"), "mp4", 720), "clip [720p].mp4");
        assert_eq!(out_name(Path::new("/a/clip.webm"), "mp3", 720), "clip.mp3");
    }
}
