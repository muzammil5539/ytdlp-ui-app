//! Signed-in downloads, through yt-dlp's own cookie options. Cookie values are never read
//! into messages or logs, and nothing here touches DRM.
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub const BROWSERS: [&str; 7] = ["firefox", "chrome", "chromium", "brave", "edge", "opera", "vivaldi"];

pub fn stored(home: &Path) -> PathBuf {
    home.join("cookies.txt")
}

/// The copy made for one yt-dlp run, removed when the run ends. yt-dlp rewrites the file it is
/// given, and two jobs sharing one could leave it half written.
pub struct Login {
    pub args: Vec<OsString>,
    copy: Option<PathBuf>,
}

impl Drop for Login {
    fn drop(&mut self) {
        if let Some(c) = &self.copy {
            let _ = std::fs::remove_file(c);
        }
    }
}

pub fn for_run(choice: &str, home: &Path, tmp: &Path) -> Result<Login, String> {
    let mut login = Login { args: Vec::new(), copy: None };
    if BROWSERS.contains(&choice) {
        login.args = vec!["--cookies-from-browser".into(), choice.into()];
    } else if choice == "file" {
        let copy = tmp.join(format!("{}.cookies", uuid::Uuid::new_v4()));
        std::fs::copy(stored(home), &copy).map_err(|_| "The imported cookies.txt is missing. Import it again in Settings.".to_string())?;
        login.args = vec!["--cookies".into(), copy.clone().into()];
        login.copy = Some(copy);
    }
    Ok(login)
}

/// Keeps a private copy of a Netscape-format cookie file. The original is not touched.
pub fn import(source: &Path, home: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(source).map_err(|_| "That file could not be read.".to_string())?;
    let netscape = text.lines().any(|l| {
        let l = l.strip_prefix("#HttpOnly_").unwrap_or(l);
        !l.starts_with('#') && l.split('\t').count() == 7
    });
    if !netscape {
        return Err("That is not a cookies.txt file. Export cookies in Netscape format.".into());
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let _ = std::fs::remove_file(stored(home)); // the mode only applies to a new file
    options.open(stored(home)).and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes())).map_err(|e| format!("Could not save the cookies: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_browsers_and_real_cookie_files_reach_yt_dlp() {
        let d = tempfile::tempdir().unwrap();
        let (home, source) = (d.path(), d.path().join("exported"));
        assert!(for_run("--exec=rm", home, home).unwrap().args.is_empty());
        assert_eq!(for_run("firefox", home, home).unwrap().args, ["--cookies-from-browser", "firefox"]);
        assert!(for_run("file", home, home).is_err());

        std::fs::write(&source, "just some notes").unwrap();
        assert!(import(&source, home).is_err());
        std::fs::write(&source, "# Netscape HTTP Cookie File\n#HttpOnly_.x.test\tTRUE\t/\tFALSE\t0\tsid\tsecret\n").unwrap();
        import(&source, home).unwrap();
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(stored(home)).unwrap().permissions()) & 0o777, 0o600);

        let run = for_run("file", home, home).unwrap();
        let copy = PathBuf::from(&run.args[1]);
        assert!(copy != stored(home) && copy.is_file());
        drop(run);
        assert!(!copy.exists() && stored(home).is_file());
    }
}
