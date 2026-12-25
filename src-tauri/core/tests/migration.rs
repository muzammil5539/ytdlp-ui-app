//! The fixture is made by the Python app (scripts/make-import-fixture.py).
use reelhaul_core::engine::{Config, Engine};
use reelhaul_core::migrate::{import, Imported};
use reelhaul_core::ytdlp::Tools;
use std::path::{Path, PathBuf};

fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut all = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.path().is_dir() {
            all.extend(snapshot(&e.path()));
        } else {
            all.push((e.path(), std::fs::read(e.path()).unwrap()));
        }
    }
    all.sort();
    all
}

#[test]
fn migration_from_the_python_app() {
    let old = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/old-home");
    assert!(std::fs::metadata(old.join("jobs.db-wal")).unwrap().len() > 0, "the fixture must have data in its WAL");
    let before = snapshot(&old);

    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(
        Config {
            home: dir.path().join("home"),
            downloads: dir.path().join("dl"),
            tools: Tools { ytdlp: "no".into(), ffmpeg: "no".into(), ffprobe: "no".into(), deno: "no".into() },
            supervisor: vec!["no".into()],
        },
        |_| {},
    )
    .unwrap();
    // the new app has already recorded something for this schedule
    std::fs::write(engine.archive("sched-1"), "youtube new999\n").unwrap();

    assert_eq!(import(&engine, &old).unwrap(), Imported { jobs: 5, schedules: 1 });
    assert_eq!(import(&engine, &old).unwrap(), Imported { jobs: 0, schedules: 0 });
    assert_eq!(std::fs::read_to_string(engine.archive("sched-1")).unwrap(), "youtube new999\nyoutube abc123\n");
    assert!(before == snapshot(&old), "the original files changed");

    let job = |url: &str| engine.db.jobs("WHERE url=?", [url]).pop().unwrap();
    let done = job("https://example.invalid/done");
    assert_eq!(done.status, "completed");
    assert_eq!(Path::new(&done.save_dir.unwrap()), old.join("downloads"));
    assert_eq!(Path::new(&done.filepath.unwrap()), old.join("downloads/done.mp4"));
    assert_eq!(job("https://example.invalid/busy").status, "paused");
    // on Windows a path with no drive letter is on the old app's drive
    assert_eq!(Path::new(&job("https://example.invalid/busy").save_dir.unwrap()), old.ancestors().last().unwrap().join("elsewhere"));
    assert_eq!(job("https://example.invalid/e1").status, "paused");
    assert_eq!(job("Season").status, "playlist");
    let legacy = job("https://example.invalid/old");
    assert_eq!((legacy.percent, legacy.title.as_deref()), (Some(42.0), Some("Old title")));
    let s = engine.db.schedules("", []).pop().unwrap();
    assert_eq!((s.id.as_str(), Path::new(&s.save_dir)), ("sched-1", old.join("clips").as_path()));

    assert!(import(&engine, dir.path()).unwrap_err().contains("no jobs.db"));
}
