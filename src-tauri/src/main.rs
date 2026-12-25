#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use reelhaul_core::engine::{Config, Engine, Event};
use reelhaul_core::ytdlp::Tools;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WindowEvent};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_deep_link::DeepLinkExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_updater::UpdaterExt;

/// Startup timing, printed when REELHAUL_TRACE is set.
fn trace(what: &str) {
    if std::env::var_os("REELHAUL_TRACE").is_some() {
        eprintln!("trace {what} {:.3}", reelhaul_core::engine::now());
    }
}

/// Links from the browser, held until the window asks: one may have started the app.
/// `None` stands for a link that was refused.
static INCOMING: std::sync::Mutex<Vec<Option<String>>> = std::sync::Mutex::new(Vec::new());

fn receive(app: &AppHandle, links: &[tauri::Url]) {
    for link in links {
        let url = reelhaul_core::link::incoming(link.as_str());
        let mut waiting = INCOMING.lock().unwrap();
        if !waiting.contains(&url) && waiting.len() < 20 {
            waiting.push(url);
        }
    }
    let _ = app.emit("incoming", ());
    show(app);
}

type Queue<'a> = State<'a, Arc<Engine>>;

/// The one command the UI calls. Desktop-only routes are handled here, the rest in core.
#[tauri::command]
async fn api(app: AppHandle, engine: Queue<'_>, method: String, path: String, body: Option<Value>) -> Result<Value, String> {
    static FIRST_JOBS: std::sync::Once = std::sync::Once::new();
    if path == "/jobs" {
        FIRST_JOBS.call_once(|| trace("first-jobs-call"));
    }
    let engine = engine.inner().clone();
    let body = body.unwrap_or(Value::Null);
    // commands can block on yt-dlp or a native dialog, so keep them off the async workers
    tauri::async_runtime::spawn_blocking(move || route(&app, &engine, &method, &path, body))
        .await
        .map_err(|e| e.to_string())?
}

fn route(app: &AppHandle, engine: &Arc<Engine>, method: &str, path: &str, body: Value) -> Result<Value, String> {
    if let Some(mode) = path.strip_prefix("/browse?mode=") {
        let dialog = app.dialog().file();
        let picked: Vec<String> = if mode == "files" {
            dialog.blocking_pick_files().unwrap_or_default()
        } else {
            dialog.blocking_pick_folder().into_iter().collect()
        }
        .into_iter()
        .filter_map(|p| p.into_path().ok())
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
        return Ok(json!({"path": picked.first().cloned().unwrap_or_default(), "paths": picked}));
    }
    if let Some(id) = path.strip_prefix("/open/") {
        let job = engine.db.job(id).ok_or("That job no longer exists.")?;
        let dir = engine.resolve_dir(job.save_dir.as_deref().unwrap_or(""));
        std::fs::create_dir_all(&dir).map_err(|e| format!("Could not open the folder: {e}"))?;
        app.opener()
            .open_path(dir.to_string_lossy(), None::<&str>)
            .map_err(|e| format!("Could not open the folder: {e}"))?;
        return Ok(json!({"status": "ok"}));
    }
    if path == "/app-update" {
        return app_update(app, engine, method == "POST");
    }
    if path == "/incoming" {
        return Ok(json!(std::mem::take(&mut *INCOMING.lock().unwrap())));
    }
    if path == "/autostart" {
        let auto = app.autolaunch();
        if method == "POST" {
            let want = body["enabled"].as_bool().unwrap_or(false);
            if want { auto.enable() } else { auto.disable() }.map_err(|e| e.to_string())?;
        }
        return Ok(json!({"enabled": auto.is_enabled().unwrap_or(false)}));
    }
    reelhaul_core::api::handle(engine, method, path, body)
}

/// Looks at the clipboard only while the setting is on. Under Wayland a background window may
/// not be allowed to, so focusing the window looks too.
fn look_at_clipboard(app: &AppHandle) {
    static WATCHER: std::sync::LazyLock<std::sync::Mutex<reelhaul_core::clip::Watcher>> = std::sync::LazyLock::new(Default::default);
    let mut watcher = WATCHER.lock().unwrap();
    if !app.state::<Arc<Engine>>().settings.read().unwrap().watch_clipboard {
        return watcher.off();
    }
    let text = app.clipboard().read_text().unwrap_or_default();
    let Some(link) = watcher.see(&text) else { return };
    let _ = app.emit("clipboard-link", link);
    let visible = app.get_webview_window("main").is_some_and(|w| w.is_visible().unwrap_or(true));
    if !visible {
        let _ = app.notification().builder().title("Link copied").body("Open Reelhaul to download it.").show();
    }
}

/// Release builds carry the updater's public key; local builds have none and say so.
fn updates_configured(app: &AppHandle) -> bool {
    app.config().plugins.0.contains_key("updater")
}

fn app_update(app: &AppHandle, engine: &Arc<Engine>, install: bool) -> Result<Value, String> {
    let current = app.package_info().version.to_string();
    if !updates_configured(app) {
        return Ok(json!({"current": current, "configured": false}));
    }
    // the plugin would offer a .deb install the AppImage, which it cannot install
    if tauri::utils::platform::bundle_type() == Some(tauri::utils::config::BundleType::Deb) {
        return Ok(json!({"current": current, "configured": true, "manual": true}));
    }
    tauri::async_runtime::block_on(async {
        let failed = |e: tauri_plugin_updater::Error| format!("Could not update: {e}");
        // Windows runs this just before the installer starts and the app exits
        let stop = engine.clone();
        let updater = app.updater_builder().on_before_exit(move || stop.shutdown()).build().map_err(failed)?;
        let Some(update) = updater.check().await.map_err(failed)? else {
            return Ok(json!({"current": current, "configured": true}));
        };
        if !install {
            return Ok(json!({"current": current, "configured": true, "version": update.version}));
        }
        let busy = "Wait for running jobs to finish, or pause them, before updating.";
        if !engine.is_idle() {
            return Err(busy.into());
        }
        let package = update.download(|_, _| {}, || {}).await.map_err(failed)?;
        // a running tool would hold its file open, which stops the Windows installer
        if !engine.is_idle() {
            return Err(busy.into());
        }
        // on failure the running version stays, and the user is told why
        update.install(package).map_err(|e| format!("Could not install the update: {e}. Quit and reopen Reelhaul, then try again."))?;
        engine.shutdown();
        app.restart()
    })
}

fn show(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.into() }
}

/// The install folder is read-only, so yt-dlp runs from a copy in the data folder that can update
/// itself. A newer app release replaces the copy only if it ships a newer yt-dlp.
fn seed_engine(bundled: &Path, working: &Path) -> std::io::Result<()> {
    let version = |p: &Path| {
        let mut c = std::process::Command::new(p);
        c.args(["--ignore-config", "--version"]);
        reelhaul_core::proc::no_window(&mut c);
        c.output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    };
    let marker = working.with_extension("seeded");
    let release = env!("CARGO_PKG_VERSION");
    let seen = std::fs::read_to_string(&marker).unwrap_or_default() == release;
    if !working.is_file() || (!seen && version(bundled) > version(working)) {
        std::fs::create_dir_all(working.parent().unwrap_or(Path::new(".")))?;
        std::fs::copy(bundled, working)?;
    }
    std::fs::write(marker, release)
}

fn build_engine(app: &AppHandle) -> Result<Arc<Engine>, Box<dyn std::error::Error>> {
    let home = app.path().app_data_dir()?;
    let bin = app.path().resource_dir()?.join("bin");
    let working: PathBuf = home.join("engine").join(exe("yt-dlp"));
    seed_engine(&bin.join(exe("yt-dlp")), &working)?;
    let config = Config {
        // minimal Linux setups have no XDG Downloads folder configured
        downloads: app.path().download_dir().or_else(|_| app.path().home_dir().map(|h| h.join("Downloads")))?.join("Reelhaul"),
        tools: Tools { ytdlp: working, ffmpeg: bin.join(exe("ffmpeg")), ffprobe: bin.join(exe("ffprobe")), deno: bin.join(exe("deno")) },
        supervisor: vec![std::env::current_exe()?.into(), "--supervise".into()],
        home,
    };
    let handle = app.clone();
    Ok(Engine::new(config, move |event| match event {
        Event::Changed => {
            let _ = handle.emit("changed", ());
        }
        Event::Finished { title, error } => {
            let notify = handle.try_state::<Arc<Engine>>().is_some_and(|e| e.settings.read().unwrap().notifications);
            if notify {
                let head = if error.is_some() { "Download or conversion failed" } else { "Finished" };
                let _ = handle.notification().builder().title(head).body(title).show();
            }
        }
    })?)
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|a| a == "--supervise") {
        std::process::exit(reelhaul_core::proc::supervise(args));
    }

    trace("main");
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, None))
        .invoke_handler(tauri::generate_handler![api])
        .setup(|app| {
            trace("setup-start");
            if updates_configured(app.handle()) {
                app.handle().plugin(tauri_plugin_updater::Builder::new().build())?;
            }
            let engine = build_engine(app.handle())?;
            app.manage(engine.clone());
            engine.start();
            // installers register the link type themselves; an AppImage or a dev build has to
            if cfg!(debug_assertions) || std::env::var_os("APPIMAGE").is_some() {
                if let Err(e) = app.deep_link().register_all() {
                    eprintln!("could not register reelhaul:// links: {e}");
                }
            }
            if let Ok(Some(links)) = app.deep_link().get_current() {
                receive(app.handle(), &links);
            }
            let handle = app.handle().clone();
            app.deep_link().on_open_url(move |event| receive(&handle, &event.urls()));
            let watching = app.handle().clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                look_at_clipboard(&watching);
            });

            let open = MenuItem::with_id(app, "open", "Open Reelhaul", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            TrayIconBuilder::with_id("tray")
                .icon(app.default_window_icon().cloned().ok_or("no icon")?)
                .tooltip("Reelhaul")
                .menu(&Menu::with_items(app, &[&open, &quit])?)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => show(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;
            trace("setup-end");
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::Focused(true) = event {
                let app = window.app_handle().clone();
                std::thread::spawn(move || look_at_clipboard(&app));
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.state::<Arc<Engine>>().settings.read().unwrap().close_to_tray {
                    api.prevent_close();
                    let _ = window.hide();
                } else {
                    window.app_handle().exit(0);
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("could not start Reelhaul")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                app.state::<Arc<Engine>>().shutdown();
            }
        });
}
