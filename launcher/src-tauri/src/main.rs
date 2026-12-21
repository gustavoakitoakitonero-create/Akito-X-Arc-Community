#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[path = "../../../crates/larp-gpu/src/arc_adapter.rs"]
mod arc_adapter;
mod battlemage;
#[cfg(windows)]
mod bm4_background;
mod console_profiles;
mod bindings;
mod config;
mod hardware;
mod pcsetup;
mod process;
mod qa;
mod runtimes;
mod settings;


use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result, ensure};
use config::{Config, LaunchOptions, validate_path};
use serde::Serialize;
use settings::Values;
use tauri::{AppHandle, Manager, State, WindowEvent, async_runtime};

#[derive(Clone)]
struct Launcher {
    base: PathBuf,
    operations: Arc<Mutex<()>>,
    settings_io: Arc<Mutex<()>>,
    runner: process::Runner,
    play_once: Arc<PlayOnce>,
}

// A request belongs to this invocation only. A WebView reload must not
// relaunch a title after an error or after a normal exit.
struct PlayOnce(std::sync::atomic::AtomicBool);

impl PlayOnce {
    fn new(args: impl Iterator<Item = std::ffi::OsString>) -> Self {
        let mut play = false;
        for arg in args {
            if arg == "--arc-play-once" && !play {
                play = true;
            } else if arg != "--arc-empty-tlas" {
                return Self(false.into());
            }
        }
        Self(play.into())
    }

    fn take(&self) -> bool {
        self.0.swap(false, std::sync::atomic::Ordering::Relaxed)
    }
}

#[test]
fn play_request_is_explicit_and_consumed_once() {
    for (args, expected) in [
        (vec![], false), (vec!["--arc-empty-tlas"], false),
        (vec!["--arc-play-once"], true),
        (vec!["--arc-empty-tlas", "--arc-play-once"], true),
        (vec!["--arc-play-once", "--arc-play-once"], false),
        (vec!["--arc-play-once", "other.exe"], false),
    ] {
        let request = PlayOnce::new(args.into_iter().map(Into::into));
        assert_eq!(request.take(), expected);
        assert!(!request.take());
    }
}

type Reply<T> = std::result::Result<T, String>;

fn reply<T>(result: Result<T>) -> Reply<T> {
    result.map_err(|error| format!("{error:#}"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Bootstrap {
    app_version: String,
    config: Config,
    config_path: PathBuf,
    default_launch: LaunchOptions,
    definitions: Vec<settings::Definition>,
    notice: Option<String>,
    play_once: bool,
    battlemage: bool,
    bm2: bool,
}

#[tauri::command]
fn bootstrap(state: State<'_, Launcher>) -> Bootstrap {
    let (mut config, notice) = match Config::load(&state.base) {
        Ok(config) => (config, None),
        Err(error) => (Config::initial(&state.base), Some(format!("{error:#}"))),
    };
    // The portable release uses the adjacent, pinned executable.
    if let Ok(exe) = std::env::current_exe() {
        config.paths.larp_exe = exe.with_file_name("AkitoXArcCore.exe");
    }
    Bootstrap {
        app_version: if battlemage::integrated() {
            env!("CARGO_PKG_VERSION").into()
        } else {
            format!("{} · {} · {}", env!("CARGO_PKG_VERSION"), qa::LABEL, qa::experiment_label())
        },
        config,
        config_path: state.base.join("launcher-config.json"),
        default_launch: LaunchOptions::default(),
        definitions: settings::definitions(),
        battlemage: battlemage::paired(),
        bm2: battlemage::integrated(),
        play_once: state.play_once.take() && notice.is_none(),
        notice,
    }
}

#[tauri::command]
fn hardware_info() -> hardware::Hardware {
    hardware::detect()
}

#[tauri::command]
fn check_path(key: String, path: PathBuf) -> Reply<()> {
    reply(validate_path(&key, &path))
}

#[tauri::command]
fn save_config(state: State<'_, Launcher>, config: Config) -> Reply<()> {
    let _lock = state.settings_io.lock().unwrap();
    reply(config.save(&state.base))
}

#[tauri::command]
fn switch_console(
    state: State<'_, Launcher>,
    config: Config,
    id: console_profiles::Profile,
    reset: bool,
) -> Reply<console_profiles::Selection> {
    let _op = state.operations.try_lock().map_err(|_| "Aguarde a instalação.".to_owned())?;
    let _settings = state.settings_io.lock().unwrap();
    if state.runner.busy() {
        return Err("Encerre a partida antes de trocar de perfil.".to_owned());
    }
    reply(console_profiles::switch(&state.base, config, id, reset))
}

#[tauri::command]
fn load_settings(state: State<'_, Launcher>, data_dir: PathBuf) -> Reply<Values> {
    let _lock = state.settings_io.lock().unwrap();
    reply(config::data_dir(&data_dir).and_then(|dir| settings::load(&dir)))
}

#[tauri::command]
fn save_settings(state: State<'_, Launcher>, data_dir: PathBuf, changes: Values) -> Reply<Values> {
    let _lock = state.settings_io.lock().unwrap();
    reply(config::data_dir(&data_dir).and_then(|dir| settings::save(&dir, &changes)))
}

#[tauri::command]
fn load_bindings(
    state: State<'_, Launcher>,
    bindings_path: PathBuf,
    game_dir: PathBuf,
) -> Reply<bindings::BindingsPayload> {
    let _lock = state.settings_io.lock().unwrap();
    let target = bindings::resolve_path(&bindings_path, &game_dir, &state.base);
    reply(bindings::load(&target))
}

#[tauri::command]
fn save_bindings(
    state: State<'_, Launcher>,
    bindings_path: PathBuf,
    game_dir: PathBuf,
    bindings: bindings::Bindings,
) -> Reply<bindings::BindingsPayload> {
    let _lock = state.settings_io.lock().unwrap();
    let target = bindings::resolve_path(&bindings_path, &game_dir, &state.base);
    reply(bindings::save(&target, bindings))
}

#[tauri::command]
fn reset_bindings(
    state: State<'_, Launcher>,
    bindings_path: PathBuf,
    game_dir: PathBuf,
) -> Reply<bindings::BindingsPayload> {
    let _lock = state.settings_io.lock().unwrap();
    let target = bindings::resolve_path(&bindings_path, &game_dir, &state.base);
    reply(bindings::save(&target, bindings::Bindings::default()))
}

#[tauri::command]
fn start_process(
    app: AppHandle,
    state: State<'_, Launcher>,
    config: Config,
    kind: process::Kind,
    changes: Values,
    reference: Option<bool>,
    original_step: Option<bool>,
) -> Reply<()> {
    let _operation = state
        .operations
        .try_lock()
        .map_err(|_| "Runtime installation is in progress".to_owned())?;
    let _settings = state.settings_io.lock().unwrap();
    reply(state.runner.start(app, &state.base, config, kind, changes, reference.unwrap_or(false), original_step.unwrap_or(false)))
}

#[tauri::command]
fn stop_process(state: State<'_, Launcher>) -> Reply<()> {
    reply(state.runner.stop())
}

#[tauri::command]
async fn runtime_status(larp_exe: PathBuf) -> Reply<Vec<runtimes::Status>> {
    async_runtime::spawn_blocking(move || {
        let root = process::runtime_dir(&larp_exe).ok();
        runtimes::list(root.as_deref())
    })
    .await
    .map_err(|error| error.to_string())
}

fn runtime_operation(
    state: &Launcher,
    exe: &Path,
    action: impl FnOnce(&Path) -> Result<()>,
) -> Result<Vec<runtimes::Status>> {
    let _operation = state
        .operations
        .try_lock()
        .map_err(|_| anyhow::anyhow!("An installation is already in progress"))?;
    ensure!(
        !state.runner.busy(),
        "Stop the current LARP operation before installing runtimes"
    );
    let root = process::runtime_dir(exe)?;
    action(&root)?;
    Ok(runtimes::list(Some(&root)))
}

#[tauri::command]
async fn install_runtimes(
    app: AppHandle,
    state: State<'_, Launcher>,
    larp_exe: PathBuf,
    id: Option<String>,
) -> Reply<Vec<runtimes::Status>> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        reply(runtime_operation(&state, &larp_exe, |root| {
            runtimes::install(&app, root, id.as_deref())
        }))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn import_runtime(
    app: AppHandle,
    state: State<'_, Launcher>,
    larp_exe: PathBuf,
    id: String,
    files: Vec<PathBuf>,
) -> Reply<Vec<runtimes::Status>> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        reply(runtime_operation(&state, &larp_exe, |root| {
            runtimes::import(&app, root, &id, &files)
        }))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Community links the launcher may open. Only these fixed URLs are accepted.
const COMMUNITY_LINKS: &[(&str, &str)] = &[
    ("nvidia-driver", "https://www.nvidia.com/en-us/geforce/drivers/"),
];

/// The folder `vodka.exe` runs from (its runtimes, the MFG ini), or the
/// launcher's own folder when vodka.exe is not chosen yet.
fn runtime_root(state: &Launcher, config: &Config) -> PathBuf {
    process::runtime_dir(&config.paths.larp_exe).unwrap_or_else(|_| state.base.clone())
}

#[tauri::command]
async fn pc_checks(state: State<'_, Launcher>, config: Config, console: String, texture: String) -> Reply<Vec<pcsetup::Check>> {
    let root = runtime_root(&state, &config);
    async_runtime::spawn_blocking(move || pcsetup::run_checks(&config, &root, &console, &texture))
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn pc_fix(state: State<'_, Launcher>, config: Config, id: String) -> Reply<String> {
    let root = runtime_root(&state, &config);
    let result = async_runtime::spawn_blocking(move || pcsetup::apply(&id, &config, &root))
        .await
        .map_err(|error| error.to_string())?;
    reply(result)
}

#[tauri::command]
fn find_saves(data_dir: PathBuf, extra: Option<PathBuf>) -> Vec<pcsetup::SaveSource> {
    pcsetup::find_saves(&data_dir, extra.as_deref())
}

#[tauri::command]
fn import_saves(state: State<'_, Launcher>, source: PathBuf, data_dir: PathBuf) -> Reply<String> {
    let _settings = state.settings_io.lock().unwrap();
    reply(pcsetup::import_saves(&source, &data_dir))
}

#[tauri::command]
fn open_link(name: String) -> Reply<()> {
    reply((|| {
        let url = COMMUNITY_LINKS
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, url)| *url)
            .context("Unknown link")?;
        let explorer = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .context("The Windows folder could not be located")?
            .join("explorer.exe");
        process::command(explorer)
            .arg(url)
            .spawn()
            .context("Opening the link in your browser")?;
        Ok(())
    })())
}

#[tauri::command]
fn open_logs(state: State<'_, Launcher>) -> Reply<()> {
    reply((|| {
        let logs = state.base.join("logs");
        fs::create_dir_all(&logs).context("Creating the logs folder")?;
        let explorer = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .context("The Windows folder could not be located")?
            .join("explorer.exe");
        process::command(explorer)
            .arg(logs)
            .spawn()
            .context("Opening the logs folder")?;
        Ok(())
    })())
}

/// The build's identity (`build.rs`), kept in the executable as
/// `VODKA-BUILD-ID:<id>;` for scripts/build-release.ps1 to check.
#[used]
static BUILD_ID: &str = concat!("AKITO-X-ARC-BUILD-ID:", env!("VODKA_BUILD_ID"), ";");

fn initialize_public(base: &std::path::Path) -> anyhow::Result<()> {
    if !base.join("launcher-config.json").exists() {
        let mut initial = Config::initial(base);
        let preset: serde_json::Value = serde_json::from_str(include_str!("../../src/battlemage.json"))?;
        initial.launch = serde_json::from_value(preset["launch"].clone())?;
        initial.paths.shader_replace.clear();
        initial.paths.cache_dir = base.join("cache");
        fs::create_dir_all(base)?;
        let picture = settings::path(&initial.paths.data_dir);
        if !picture.exists() {
            let values: settings::Values = serde_json::from_value(preset["picture"].clone())?;
            settings::save(&initial.paths.data_dir, &values)?;
        }
        initial.save(base)?;
    }
    Ok(())
}

#[test]
fn public_first_run_is_local_and_preserves_changes() {
    let t = tempfile::tempdir().unwrap();
    let base = t.path();
    initialize_public(base).unwrap();
    let c = Config::load(base).unwrap();
    assert_eq!(c.paths.cache_dir, base.join("cache"));
    assert_eq!(c.launch.console, "series-s");
    assert_eq!(c.launch.resolution, "1920x1080");
    assert!(!c.launch.async_compute);
    assert_eq!(c.launch.rt, "hardware");
    let values = settings::load(&c.paths.data_dir).unwrap();
    assert_eq!(values["frame_generation"], "off");
    assert_eq!(values["upscaler"], "xess");
    let ini = settings::path(&c.paths.data_dir);
    fs::write(&ini, "[picture]\nframe_rate = 40\n").unwrap();
    initialize_public(base).unwrap();
    assert_eq!(fs::read_to_string(&ini).unwrap(), "[picture]\nframe_rate = 40\n");
}

fn main() {
    std::hint::black_box(BUILD_ID);
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // Akito X Arc keeps its state separate from VODKA portable installs.
            let base = app.path().app_config_dir()?;
            // Public installs have no machine-specific profile, test account or external cache.
            // Keep Community's data directory so a normal upgrade still finds local saves.
            initialize_public(&base)?;
            let webview_data = base.join("webview");
            fs::create_dir_all(&webview_data)?;
            app.manage(Launcher {
                base,
                operations: Arc::default(),
                settings_io: Arc::default(),
                runner: process::Runner::default(),
                play_once: Arc::new(PlayOnce::new(std::env::args_os().skip(1))),
            });
            let window = &app.config().app.windows[0];
            tauri::WebviewWindowBuilder::from_config(app, window)?
                .data_directory(webview_data)
                .build()?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if matches!(event, WindowEvent::CloseRequested { .. }) {
                let _ = window.state::<Launcher>().runner.stop();
            }
        })
        .invoke_handler(tauri::generate_handler![
            bootstrap,
            hardware_info,
            check_path,
            save_config,
            switch_console,
            load_settings,
            save_settings,
            load_bindings,
            save_bindings,
            reset_bindings,
            start_process,
            stop_process,
            runtime_status,
            install_runtimes,
            import_runtime,

            open_logs,
            open_link,
            pc_checks,
            pc_fix,
            find_saves,
            import_saves,
        ])
        .run(tauri::generate_context!())
        .expect("LARP Launcher failed to start");
}
