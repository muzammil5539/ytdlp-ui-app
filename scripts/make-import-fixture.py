"""Builds core/tests/fixtures/old-home with the Python app's own code, then exits without closing
the database, so part of the data is still in the write-ahead log, as after a crash.

    uv run python scripts/make-import-fixture.py
"""
import os, shutil, sys, time
from pathlib import Path

root = Path(__file__).resolve().parent.parent
home = root / "src-tauri/core/tests/fixtures/old-home"
shutil.rmtree(home, ignore_errors=True)
home.mkdir(parents=True)
os.environ["YTDLP_UI_HOME"] = str(home)
sys.path.insert(0, str(root))
import main  # noqa: E402

main.init_db()
u = "https://example.invalid/"
main.new_job(url=u + "done", status="completed", title="Done", percent=100, save_dir="downloads", format="video",
             filepath="downloads/done.mp4")
main.new_job(url=u + "busy", status="downloading", title="Busy", percent=40, save_dir="/elsewhere", format="audio")
main.insert("jobs", id="legacy", url=u + "old", status="error", progress="42.0% (3MiB/s) - Old title", created_at=1.0)
parent = main.new_job(url="Season", status="playlist", save_dir="downloads/Season")
main.new_job(url=u + "e1", status="queued", parent_id=parent, file_prefix="01", save_dir="downloads/Season")
main.insert("schedules", id="sched-1", name="Daily", url=u + "@c", format="video", quality="best", save_dir="clips",
            kind="daily", at="03:00", every_min=0, next_run=time.time() - 86400, enabled=1, created_at=1.0)
(home / "archives/sched-1.txt").write_text("youtube abc123\n")
(home / "jobs.db-shm").unlink(missing_ok=False)  # an index SQLite rebuilds; not part of the data
os._exit(0)
