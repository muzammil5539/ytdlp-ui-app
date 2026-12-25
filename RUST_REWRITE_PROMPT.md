<role>
You are a senior Rust and Tauri engineer who has shipped cross-platform desktop apps. You prefer small, boring, tested code, and you prove behaviour by running it.
</role>

<context>
This repository is a local yt-dlp web app: FastAPI in `main.py`, one-page UI in `static/index.html`, SQLite for state, tests in `tests/`. It has a persistent queue, playlists, pause/resume/cancel/retry, a scheduler and an ffmpeg converter.

Rewrite it as a desktop app for Windows and Linux: a free, ad-free desktop download manager and video converter in the spirit of mobile downloader apps, built better. Use its own name and artwork. Never use the Snaptube name, logo or UI assets. Keep the current name, "Antigravity Downloader", unless the user chooses another.

Read before planning: `README.md`, `CONTEXT.md`, `docs/ARCHITECTURE.md`, `main.py`, `static/index.html`, `tests/`. The current code and tests are the parity specification. Use the vocabulary in `CONTEXT.md`.
</context>

<decisions>
These are settled. Do not reopen them unless one proves technically impossible, and then ask.
- Tauri (current stable major) with a Rust backend. Reuse `static/index.html` as the UI, replacing `fetch` calls with Tauri commands and events. No front-end framework and no build step unless one is unavoidable.
- yt-dlp does all site extraction (YouTube, TikTok, Instagram, Facebook, X and the rest). Do not write extractors.
- Bundle yt-dlp, ffmpeg, ffprobe and a JavaScript runtime that yt-dlp supports, so a clean machine needs nothing installed.
- The Rust version replaces the Python one and imports its data.
- Releases are built by GitHub Actions, with in-app auto-update. No paid code signing.
</decisions>

<working_rules>
- Before using any Tauri, yt-dlp, ffmpeg or GitHub Actions API, flag or version, check current official documentation. Your memory of these may be out of date.
- Work in the phases below, in order, on a branch. A phase is done when its acceptance check has been run and passed. Report, then continue.
- Ask before pushing, tagging, publishing a release, or deleting anything outside the branch.
- Write tests with the logic. Unit tests and CI must not need the network; use a fake yt-dlp executable that replays recorded output.
- Prefer the standard library, then Tauri's official plugins, then a well-maintained crate. Justify each dependency in one line.
- If something cannot be verified on your machine (for example Windows behaviour or a GPU), say so. Never report it as working.
</working_rules>

<engineering_requirements>
<process_model>
yt-dlp changes from an in-process library to a child process.
- Get progress as machine-readable lines (`--progress-template` with JSON, plus `--newline`). Do not scrape human-readable output.
- Capture the final file path after all post-processing (see `--print after_move:` or the current equivalent).
- Pause and cancel must kill the whole process tree, including ffmpeg children: process groups on Linux, Job Objects on Windows. Resume restarts yt-dlp and continues the partial file.
- Closing or crashing the app must leave no orphan processes.
- Pass arguments as an array, never through a shell. Treat URLs as untrusted: accept only http(s) and put `--` before them.
</process_model>

<behaviour_to_preserve>
- SQLite is the single source of truth. Progress writes are throttled to one per second and are UPDATE-only, so a late write cannot bring back a deleted job.
- Jobs active at shutdown are queued again at start.
- Percent never goes backwards when video and audio download as separate streams.
- A subtitle failure does not fail the video.
- Scheduled runs use one download archive per schedule; a run with nothing new leaves no job row; runs do not stack; missed runs fire once.
- Conversion never writes to the source, never upscales, never overwrites (`name (1).ext`), and removes partial output on failure or cancel.
- Errors tell the user what to do (stale yt-dlp, missing runtime, low disk space).
- Settings that are environment variables today become a settings screen.
</behaviour_to_preserve>

<yt_dlp_updates>
YouTube changes faster than app releases. Install folders and AppImages are read-only, so keep the working yt-dlp copy in the app data directory. Seed it from the bundle, and update it from official releases with checksum verification. Keep the previous copy for rollback. Offer the update when a job fails with 403 or an extraction error.
</yt_dlp_updates>

<performance>
Rust will not make downloads or yt-dlp extraction faster; the network, the site and ffmpeg set those limits. Measure the Python app first, then set and report targets for startup time, idle memory, and UI response with 500 jobs. For real speed: keep concurrent fragment downloads (currently 10), make it configurable, and use hardware encoding.
</performance>

<desktop_behaviour>
- The scheduler only fires while the app runs. Provide close-to-tray, a clear Quit, single-instance, and optional start at login. These replace `docs/RUN_AS_A_SERVICE.md`.
- Native file and folder dialogs, "open folder", and a notification when a job finishes or fails.
- No local HTTP server, ads or telemetry. The only network traffic is what the user asks for, plus update checks that can be turned off.
- Keyboard accessible, with light and dark themes.
</desktop_behaviour>
</engineering_requirements>

<features>
<search>
Search box for YouTube using yt-dlp's `ytsearchN:` with flat output. Show title, channel, duration and thumbnail, with multi-select to queue. Label it as YouTube search; other sites work by pasting a link.
</search>

<clipboard>
Off by default. When on, a copied video link offers a download and never starts one by itself. Wayland can block background clipboard reads: detect this and fall back to checking when the window gains focus.
</clipboard>

<site_logins>
For the user's own access to private or age-restricted posts: use `--cookies-from-browser`, with a cookies.txt import as fallback, because reading browser cookies can fail (notably Chrome on Windows). Never log cookie values or command lines that expose them. No DRM circumvention.
</site_logins>

<browser_extension>
A small Manifest V3 extension for Chromium browsers and Firefox with "Send to app" on the toolbar button and link context menu. Transport is a custom URL scheme handled by the single app instance. The app validates the URL and asks the user to confirm before queueing, since any web page can open such a link. Deliver a loadable build and packaging steps; store submission is the user's task.
</browser_extension>

<converter>
Keep the current containers and resolutions, then add:
- Batch: drag and drop files or folders.
- Compress to size: compute bitrate from duration, use two-pass where the encoder supports it, check the output size, and refuse impossible targets with a reason.
- Trim: choose start and end; offer fast (stream copy, keyframe-accurate) or exact (re-encode).
- GIF export from a selected range, using a generated palette, with width and frame rate options.
- Hardware encoding: NVENC, Quick Sync and AMF on Windows; NVENC, Quick Sync and VAAPI on Linux. Detect each with a short test encode, because appearing in ffmpeg's encoder list does not mean it works. Fall back to software automatically.
</converter>

<migration>
- First-run "Import from the old app": the user picks the old home folder (by default it was the repository folder).
- Copy `jobs.db` and `archives/`; never modify the originals. Include WAL contents (use SQLite's backup API).
- Resolve relative `save_dir` values against the old home.
- Keep schedule IDs, because archive filenames depend on them.
- Import unfinished jobs as paused. Handle rows that only have the legacy `progress` column.
- Importing twice must not duplicate anything.
</migration>
</features>

<phases>
1. **Plan and baseline.** Read the code, map each existing test to a Rust equivalent, record baseline measurements, and write a short plan. Accept: the user approves the plan.
2. **Parity core.** Tauri app with queue, playlists, controls, scheduler, converter and tray. Accept: `cargo test` and `cargo clippy -- -D warnings` pass; one real download, pause, resume, cancel and convert work in the running app; no processes remain after quit.
3. **Migration.** Accept: a fixture built by the Python app imports correctly, twice, with the originals byte-identical.
4. **Converter additions.** Accept: tests run real ffmpeg on generated clips and check size, duration and format with ffprobe.
5. **Search, clipboard, site logins.** Accept: parser tests pass and each works once in the running app.
6. **Browser extension.** Accept: a link sent from a real browser appears as a confirmation; a non-http URL is rejected.
7. **Releases.** Workflows for test (every pull request) and release (on a version tag): build natively on Windows and on the oldest supported Ubuntu runner, produce a Windows installer and Linux AppImage and .deb, attach SHA-256 sums, and create a draft release. Use Tauri's signed updater; check which Linux formats it can update. Write `docs/RELEASING.md` covering how the user generates and backs up the updater key, adds repository secrets and publishes the draft. Never generate the production key into the repository or print it. Include licence notices and source links for bundled binaries, especially a GPL ffmpeg build. Accept: the workflow succeeds, installers start on clean machines or VMs, and an update from one test version to the next works.
8. **Docs, GIFs, cleanup.** README with install steps (including the Windows SmartScreen warning), a feature list, a supported-sites link, a responsible-use note (download only what you have the right to), and examples. Add short looping GIFs recorded from the real app, each under 8 MB: paste-and-download, playlist picker, search, schedule, convert or trim. Use freely licensed videos and credit them, and show no personal paths or accounts. If you cannot record the screen, give the user an exact shot list instead of mock-ups. Only after parity passes, remove the Python code and stale docs. Accept: every README link and command checks out.
</phases>

<examples>
<example name="progress line to job update">
Input from yt-dlp (your template defines the shape):
`PROGRESS {"status":"downloading","downloaded":5242880,"total":20971520,"speed":1048576,"eta":15,"index":2,"count":4}`
Result: `percent = ((2-1)*100 + 25) / 4 = 31.25`, written only if it is at least the previous value and a second has passed. A malformed line is ignored and does not fail the job. A missing `total` leaves percent unchanged.
</example>
<example name="phase report">
Phase 3, migration: passed.
Ran: `cargo test migration` (7 passed); imported the fixture twice, row counts unchanged; original database hash unchanged.
Not verified: import of a Windows-created database.
Decision for you: none.
Next: phase 4.
</example>
</examples>

<definition_of_done>
A person on a clean Windows or Linux machine can install the app, import their old data, download from YouTube and other sites, schedule, convert, and receive an update, without installing Python, ffmpeg or a JavaScript runtime. Every claim in the final report names the check that supports it.
</definition_of_done>

<output_format>
Short report after each phase: what passed, the commands run, what is unverified, decisions needed, next step.
</output_format>
