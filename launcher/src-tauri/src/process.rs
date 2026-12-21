use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::{
    config::{self, Config, GAME_EXE},
    settings::{self, DEFAULT, SETTINGS, Values},
};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Play,
    Shaders,
    Profile,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Play => "Play",
            Self::Shaders => "Prepare Shaders",
            Self::Profile => "NVIDIA Shader Profile",
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    kind: Kind,
    active: bool,
    message: String,
    done: Option<u64>,
    total: Option<u64>,
    failed: bool,
}

#[derive(Serialize, Clone)]
pub struct Line {
    pub source: &'static str,
    pub text: String,
}

#[derive(Default)]
struct Active {
    kind: Option<Kind>,
    child: Option<Child>,
    cancelled: bool,
}

#[derive(Clone, Default)]
pub struct Runner {
    active: Arc<Mutex<Active>>,
}

pub fn command(path: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

fn ps_single_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

#[cfg(windows)]
pub(crate) fn run_nvprofile_elevated(exe: &Path, root: &Path) -> bool {
    let script = format!(
        "$p = Start-Process -FilePath {} -ArgumentList 'nvprofile' -WorkingDirectory {} -Verb RunAs -Wait -PassThru; exit $p.ExitCode",
        ps_single_quote(&exe.to_string_lossy()),
        ps_single_quote(&root.to_string_lossy()),
    );
    command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script])
        .status()
        .is_ok_and(|s| s.success() || s.code() == Some(3))
}

#[cfg(not(windows))]
pub(crate) fn run_nvprofile_elevated(_exe: &Path, _root: &Path) -> bool {
    false
}

/// Warns in the launcher console before Play / Prepare Shaders when foreign
/// files (such as Victory/ReVictory or LarpCity shader packs) are mixed into
/// Akito X Arc's `shader-replace/` folder.
fn warn_foreign_shaders(config: &Config, root: &Path, output: &mut Output) {
    let Some(dir) = crate::pcsetup::resolve_shader_replace_dir(config, root) else {
        return;
    };
    let audit = crate::pcsetup::audit_shader_replace(&dir);
    if audit.foreign_files.is_empty() {
        return;
    }
    let marker = if audit.has_victory_marker {
        " (Victory / ReVictory shader pack detected)"
    } else {
        ""
    };
    output.note(&format!(
        "Warning: found {} foreign file(s) in shader-replace{marker} — foreign shader packs can cause missing pipelines or a black 3D world. Open PC Setup -> Remove foreign shaders to clean it.",
        audit.foreign_files.len(),
    ));
}

/// Silently ensures the NVIDIA driver shader-heap profile is registered for
/// `AkitoXArcCore.exe` before launching Play; prompts UAC once only when exit code 2
/// indicates the profile needs administrator privileges to be created/updated.
fn ensure_nvprofile(exe: &Path, root: &Path, output: &mut Output) {
    let is_nvidia = crate::hardware::detect().vendor_id == Some(0x10de);
    if !is_nvidia || !exe.is_file() {
        return;
    }
    let Ok(status) = command(exe).current_dir(root).arg("nvprofile").status() else {
        return;
    };
    if status.code() == Some(2) {
        output.message("Applying NVIDIA driver shader profile (UAC prompt)…");
        output.note("NVIDIA driver shader heap profile needs one-time administrator approval.");
        if run_nvprofile_elevated(exe, root) {
            output.note("NVIDIA driver shader heap profile applied.");
        } else {
            output.note("Skipped NVIDIA driver shader heap profile (elevation canceled or failed); continuing launch.");
        }
    }
}

pub fn runtime_dir(exe: &Path) -> Result<PathBuf> {
    config::validate_path("larpExe", exe)?;
    Ok(exe
        .parent()
        .context("The LARP executable needs a parent directory")?
        .to_owned())
}

fn resolve_runtime_dir(root: &Path, game_dir: &Path, subdir: &str, marker: &str) -> Option<PathBuf> {
    [root.join(subdir), game_dir.join("bin").join(subdir)]
        .into_iter()
        .find(|dir| dir.join(marker).is_file())
}

fn overlay_theme_env(theme: &config::Theme) -> String {
    let mut parts = Vec::with_capacity(1 + theme.colors.len());
    parts.push(theme.preset.clone());
    for (key, value) in &theme.colors {
        parts.push(format!("{key}={value}"));
    }
    parts.join(";")
}

/// The `LARP_*` variables `prepare_command` sets (or leaves unset on purpose) from the
/// launcher's settings. The settings page's own launch keys (`SETTINGS` entries with an `env`,
/// such as `LARP_RESOLUTION`) are managed too, through [`is_managed_larp_env`].
const MANAGED_LARP_ENV_KEYS: &[&str] = &[
    "LARP_LOG",
    "LARP_GRAPHICS_API",
    "LARP_GAME_DIR",
    "LARP_CACHE_DIR",
    "LARP_SHADER_REPLACE",
    "LARP_DATA_DIR",
    "LARP_DLSS_PATH",
    "LARP_FSR_PATH",
    "LARP_XESS_PATH",
    "LARP_STREAMLINE_DIR",
    "LARP_MNK_BINDINGS",
    "LARP_OVERLAY_THEME",
    "LARP_XESS_FG",
    "LARP_FRAME_GENERATION",
    "LARP_FRAME_GENERATOR",
    "LARP_FRAME_WARP",
    "LARP_DLSS_INT8_FG",
    "LARP_MFG_UNLOCKER",
    "LARP_DLSS_PRESET",
    "LARP_DLSS_INT8",
    "LARP_DLSS_INT8_DIR",
    "LARP_OWNED",
    "LARP_RT",
    "LARP_ARC_STALL_SAMPLE",
    "LARP_ARC_REMOVAL_WATCH",
    "LARP_ARC_LIST_PROGRESS",
    "LARP_ARC_BRIDGE_RESOLVE",
    "LARP_ARC_BRIDGE_ARGS",
    "LARP_SUBRENDER_WORKERS",
    "LARP_LAZY_PIPELINES",
    "LARP_PERF_OVERLAY",
    "LARP_HIDE_PIPELINE_BANNER",
    "LARP_GAME_LANGUAGE",
    "LARP_ULTRAWIDE",
    "LARP_NO_TEARING",
    "LARP_VSYNC",
    "LARP_ASYNC_COMPUTE",
    "LARP_WEATHER_FIX",
    "LARP_DS_TRIGGERS",
    "LARP_DS_HAPTICS",
    "LARP_DS_TRIGGER_STRENGTH",
    "LARP_DS_LIGHTBAR",
    "LARP_MIP_BIAS",
    "LARP_KEPT_MIPS_MB",
    "LARP_DSTORAGE_CACHE_GB",
];

/// A `LARP_*` variable (its name in upper case) the launcher owns: cleared before each launch
/// so a value from an earlier run or the launcher's own environment cannot leak into this one.
/// Any other `LARP_*` variable is a user's diagnostic or tuning override and passes through.
fn is_managed_larp_env(upper_name: &str) -> bool {
    MANAGED_LARP_ENV_KEYS.contains(&upper_name)
        || SETTINGS
            .iter()
            .filter_map(|def| def.env)
            .any(|key| key.eq_ignore_ascii_case(upper_name))
}

// Explicit RT-off or the per-invocation override keeps valid DXR bindings
// but supplies an empty scene. Only applies to Play.
fn arc_rt_mode(kind: Kind, empty_scene: bool) -> &'static str {
    if kind == Kind::Play && empty_scene { "off" } else { "hardware" }
}

fn sync_vulkan_entry(src: &Path, dst: &Path) -> Result<()> {
    if !src.is_file() {
        return Ok(());
    }
    let same = dst.is_file()
        && fs::metadata(src).ok().map(|m| m.len()) == fs::metadata(dst).ok().map(|m| m.len())
        && fs::File::open(src)
            .and_then(|f| crate::runtimes::hash(f).map_err(std::io::Error::other))
            .ok()
            == fs::File::open(dst)
                .and_then(|f| crate::runtimes::hash(f).map_err(std::io::Error::other))
                .ok();
    if same {
        return Ok(());
    }
    if dst.exists() {
        let _ = fs::remove_file(dst);
    }
    if fs::hard_link(src, dst).is_err() {
        fs::copy(src, dst)
            .with_context(|| format!("Syncing {} into Vulkan runtime folder", dst.display()))?;
    }
    Ok(())
}

/// Resolves the isolated `vulkan\AkitoXArcCore.exe` entry point so Windows loads
/// `vulkan\d3d12.dll`, `vulkan\d3d12core.dll` (vkd3d-proton), and `vulkan\dxgi.dll`
/// (DXVK) without touching the default DirectX 12 root directory.
fn resolve_vulkan_exe(root: &Path, core_exe: &Path) -> Result<PathBuf> {
    let vk_dir = root.join("vulkan");
    for dll in ["d3d12.dll", "d3d12core.dll", "dxgi.dll"] {
        ensure!(
            vk_dir.join(dll).is_file(),
            "Runtime Vulkan ausente: {} não encontrado em {}. Selecione DirectX 12 ou reinstale a pasta vulkan do pacote.",
            dll,
            vk_dir.display()
        );
    }
    let vk_core = vk_dir.join("AkitoXArcCore.exe");
    sync_vulkan_entry(core_exe, &vk_core)?;
    for companion in ["SDL3.dll", "gamecontrollerdb.txt"] {
        sync_vulkan_entry(&root.join(companion), &vk_dir.join(companion))?;
    }
    Ok(vk_core)
}

pub(crate) const VK_CONFIG: &str = "dxr,dxr11,pipeline_library_app_cache";

fn prepare_command(config: &Config, root: &Path, kind: Kind) -> Result<Command> {
    let paths = &config.paths;
    ensure!(
        !config::is_launcher_exe(&paths.larp_exe),
        "Akito X Arc Executable is set to AkitoX-Arc.exe (the launcher itself). Select AkitoXArcCore.exe in Settings -> Game & Paths."
    );
    // Preparation creates host PSOs too. Use the same DLLs and cache
    // namespace as Play. Only the title's run command accepts --console.
    let is_vulkan = matches!(kind, Kind::Play | Kind::Shaders)
        && config.launch.graphics_api.eq_ignore_ascii_case("vulkan");
    let exe_path = if is_vulkan {
        resolve_vulkan_exe(root, &paths.larp_exe)?
    } else {
        paths.larp_exe.clone()
    };
    let mut child = command(&exe_path);
    child.current_dir(root);
    child
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    // Clear only the launcher's own `LARP_*` keys: user overrides such as
    // `LARP_PIPELINE_WORKERS` or `LARP_RT_FAST_TRACE` reach the game (#57, #66).
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy().to_ascii_uppercase();
        if is_managed_larp_env(&name)
            || matches!(
                name.as_str(),
                "VKD3D_CONFIG"
                    | "VKD3D_DEBUG"
                    | "VKD3D_DISABLE_EXTENSIONS"
                    | "VKD3D_SHADER_CACHE_PATH"
                    | "DXVK_LOG_LEVEL"
                    | "DXVK_LOG_PATH"
            )
        {
            child.env_remove(key);
        }
    }
    child.env("LARP_LOG", "info").env("NO_COLOR", "1");
    if is_vulkan {
        let vk_cache = paths.cache_dir.join("vkd3d");
        let _ = fs::create_dir_all(&vk_cache);
        child
            .env("LARP_GRAPHICS_API", "vulkan")
            .env("VKD3D_CONFIG", VK_CONFIG)
            .env("VKD3D_DISABLE_EXTENSIONS", "VK_EXT_descriptor_buffer")
            .env("VKD3D_DEBUG", "warn")
            .env("VKD3D_SHADER_CACHE_PATH", vk_cache)
            .env("DXVK_LOG_LEVEL", "warn")
            .env("DXVK_LOG_PATH", "none");
    }
    if kind == Kind::Profile {
        ensure!(crate::hardware::detect().vendor_id == Some(0x10de), "This adapter does not use an NVIDIA driver profile");
        return Ok(child);
    }

    config::validate_path("gameDir", &paths.game_dir)?;
    config::validate_path("cacheDir", &paths.cache_dir)?;
    config::validate_path("shaderReplace", &paths.shader_replace)?;

    fs::create_dir_all(&paths.cache_dir).context("Creating the shader cache directory")?;
    child
        .env("LARP_GAME_DIR", &paths.game_dir)
        .env("LARP_CACHE_DIR", &paths.cache_dir);
    let shader_replace = if !paths.shader_replace.as_os_str().is_empty() {
        if !paths.shader_replace.is_dir() {
            anyhow::bail!(
                "The configured shader-replace folder does not exist: {}. Extract the full AkitoX-Arc bundle archive or fix Shader Replacements in Settings -> Advanced.",
                paths.shader_replace.display()
            );
        }
        Some(paths.shader_replace.clone())
    } else {
        [root.join("shader-replace")]
            .into_iter()
            .find(|path| path.is_dir())
    };
    let Some(dir) = shader_replace else {
        anyhow::bail!(
            "Missing 'shader-replace' folder next to AkitoXArcCore.exe ({}). Extract the full AkitoX-Arc bundle archive (including the shader-replace folder) into one folder, not just the .exe files.",
            root.join("shader-replace").display()
        );
    };
    child.env("LARP_SHADER_REPLACE", dir);
    if kind == Kind::Shaders {
        crate::qa::shader_profile(&mut child)?;
        child.env("LARP_RT", arc_rt_mode(kind, false));
        if !config.launch.async_compute {
            child.env("LARP_ASYNC_COMPUTE", "0");
        }
        return Ok(child);
    }

    config::validate_path("bindings", &paths.bindings)?;
    let data = config::data_dir(&paths.data_dir)?;
    child.env("LARP_DATA_DIR", data);
    let dlss_dir = resolve_runtime_dir(root, &paths.game_dir, "dlss", "nvngx_dlss.dll")
        .unwrap_or_else(|| root.join("dlss"));
    let fsr_dir = resolve_runtime_dir(
        root,
        &paths.game_dir,
        "fsr",
        "amd_fidelityfx_loader_dx12.dll",
    )
    .unwrap_or_else(|| root.join("fsr"));
    let xess_dir = resolve_runtime_dir(root, &paths.game_dir, "xess", "libxess.dll")
        .unwrap_or_else(|| root.join("xess"));
    let streamline_dir =
        resolve_runtime_dir(root, &paths.game_dir, "streamline", "sl.interposer.dll");
    child
        .env("LARP_DLSS_PATH", dlss_dir)
        .env("LARP_FSR_PATH", fsr_dir)
        .env("LARP_XESS_PATH", &xess_dir);
    if let Some(ref dir) = streamline_dir {
        child.env("LARP_STREAMLINE_DIR", dir);
    }
    let bindings_file = if !paths.bindings.as_os_str().is_empty() {
        Some(paths.bindings.clone())
    } else {
        let candidate = paths.game_dir.join("bindings.ini");
        if candidate.is_file() {
            Some(candidate)
        } else if crate::bindings::save(&candidate, crate::bindings::Bindings::default()).is_ok() {
            Some(candidate)
        } else {
            let fallback = paths.data_dir.join("bindings.ini");
            if fallback.is_file()
                || crate::bindings::save(&fallback, crate::bindings::Bindings::default()).is_ok()
            {
                Some(fallback)
            } else {
                None
            }
        }
    };
    if let Some(bindings) = bindings_file {
        child.env("LARP_MNK_BINDINGS", bindings);
    }
    child.env("LARP_OVERLAY_THEME", overlay_theme_env(&config.theme));

    let launch = &config.launch;
    if launch.resolution != DEFAULT {
        let resolution = SETTINGS.iter().find(|def| def.key == "resolution").unwrap();
        child.env(resolution.env.unwrap(), &launch.resolution);
    }
    if launch.dlss_preset != DEFAULT {
        child.env("LARP_DLSS_PRESET", &launch.dlss_preset);
    }
    if launch.dlss_int8 != "off" {
        let dir = resolve_runtime_dir(root, &paths.game_dir, "dlss-int8", "dlssg_sm86.dll")
            .unwrap_or_else(|| root.join("dlss-int8"));
        child
            .env("LARP_DLSS_INT8", &launch.dlss_int8)
            .env("LARP_DLSS_INT8_DIR", dir);
    }
    let owned = [
        (launch.ultimate_edition, "9PN4LLBR8RCH"),
        (launch.vice_city_pack, "9PLVSSH8849X"),
    ]
    .into_iter()
    .filter_map(|(owned, id)| owned.then_some(id))
    .collect::<Vec<_>>();
    if !owned.is_empty() {
        child.env("LARP_OWNED", owned.join(","));
    }

    let rt = arc_rt_mode(
        kind,
        launch.rt == "off" || std::env::args_os().skip(1).any(|arg| arg == "--arc-empty-tlas"),
    );
    if rt == "off" {
        child.env("LARP_ARC_STALL_SAMPLE", "1").env("LARP_ARC_REMOVAL_WATCH", "1");
    }
    child
        .env("LARP_RT", rt)
        .env(
            "LARP_SUBRENDER_WORKERS",
            launch.subrender_workers.to_string(),
        )
        .env(
            "LARP_LAZY_PIPELINES",
            if launch.lazy_pipelines { "1" } else { "0" },
        )
        .env(
            "LARP_PERF_OVERLAY",
            if launch.perf_overlay { "1" } else { "0" },
        )
        .env("LARP_ULTRAWIDE", if launch.ultrawide { "1" } else { "0" });
    if launch.hide_pipeline_banner {
        child.env("LARP_HIDE_PIPELINE_BANNER", "1");
    }
    if !launch.game_language.is_empty() && launch.game_language != "auto" {
        child.env("LARP_GAME_LANGUAGE", &launch.game_language);
    }
    if !launch.allow_tearing {
        child.env("LARP_NO_TEARING", "1");
    }
    if launch.vsync {
        child.env("LARP_VSYNC", "1");
    }
    if !launch.async_compute {
        child.env("LARP_ASYNC_COMPUTE", "0");
    }
    if launch.weather_fix {
        child.env("LARP_WEATHER_FIX", "1");
    }
    // DualSense: left unset when on, so they turn on only while a PlayStation
    // pad is connected (`1` would force the PS5 rumble curve on Xbox pads too).
    if !launch.ds_triggers {
        child.env("LARP_DS_TRIGGERS", "0");
    }
    if !launch.ds_haptics {
        child.env("LARP_DS_HAPTICS", "0");
    }
    if matches!(launch.ds_trigger_strength.as_str(), "strong" | "medium" | "weak" | "off") {
        child.env("LARP_DS_TRIGGER_STRENGTH", &launch.ds_trigger_strength);
    }
    if launch.ds_lightbar != "dynamic" && !launch.ds_lightbar.is_empty() {
        child.env("LARP_DS_LIGHTBAR", &launch.ds_lightbar);
    }
    if let Some(bias) = launch.mip_bias {
        child.env("LARP_MIP_BIAS", bias.to_string());
    }
    if let Some(mb) = launch.kept_mips_mb {
        child.env("LARP_KEPT_MIPS_MB", mb.to_string());
    }
    if let Some(cap) = launch.dstorage_cache_gb {
        child.env("LARP_DSTORAGE_CACHE_GB", cap.to_string());
    }

    child
        .arg("run")
        .arg(paths.game_dir.join(GAME_EXE))
        .arg("--execute")
        .args(["--console", &launch.console]);
    for (flag, value) in [
        ("--stream-budget", launch.stream_budget),
        ("--card-budget", launch.card_budget),
    ] {
        if let Some(value) = value {
            child.arg(flag).arg(value.to_string());
        }
    }
    child.arg("--");
    if launch.skip_intro {
        child.arg("-skipToIIS");
    }
    Ok(child)
}

fn progress(text: &str) -> Option<(u64, u64)> {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix("WARM_STAGE shaders ").or_else(|| text.strip_prefix("WARM_STAGE pipelines ")) {
        let (done, total) = rest.split_whitespace().next()?.split_once('/')?;
        let (done, total): (u64, u64) = (done.parse().ok()?, total.parse().ok()?);
        return (total > 0).then_some((done.min(total), total));
    }
    if let Some(rest) = text.strip_prefix("PROGRESS ") {
        let (done, total) = rest.split_whitespace().next()?.split_once('/')?;
        let (done, total): (u64, u64) = (done.parse().ok()?, total.parse().ok()?);
        return (total > 0).then_some((done.min(total), total));
    }
    if let Some(rest) = text.strip_prefix("programs ") {
        let (done, total) = rest.trim().split_once(" translated of ")?;
        let (done, total): (u64, u64) = (
            done.parse().ok()?,
            total.split_whitespace().next()?.parse().ok()?,
        );
        return (total > 0).then_some((done.min(total), total));
    }
    None
}

fn read_lines(stream: impl Read, source: &'static str, output: mpsc::Sender<Line>) {
    let mut reader = BufReader::new(stream);
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        match reader.read_until(b'\n', &mut bytes) {
            Ok(0) => break,
            Ok(_) => {
                let text = String::from_utf8_lossy(&bytes)
                    .trim_end_matches(['\n', '\r'])
                    .to_owned();
                if output.send(Line { source, text }).is_err() {
                    break;
                }
            }
            Err(error) => {
                let _ = output.send(Line {
                    source,
                    text: format!("Reading process output: {error}"),
                });
                break;
            }
        }
    }
}

// The core terminates with DEVICE_REMOVED even when GetDeviceRemovedReason
// reports DEVICE_HUNG or DEVICE_RESET. Only use this child's terminal stderr.
fn gpu_reason(source: &str, lower: &str) -> Option<u32> {
    if source != "stderr" { return None; }
    let fatal = lower.trim_start().strip_prefix("larp: host gpu failure: ")?;
    let (_, reason) = fatal.split_once("; device removed: ")?;
    let first = reason.split("; ").next()?;
    let (_, value) = first.rsplit_once("(0x")?;
    let hex = value.strip_suffix(')')?;
    if hex.len() != 8 { return None; }
    let code = u32::from_str_radix(hex, 16).ok()?;
    matches!(code, 0x887A_0005..=0x887A_0007).then_some(code)
}

mod arc_incident;

fn unix_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .ok().and_then(|d| u64::try_from(d.as_millis()).ok()).unwrap_or(0)
}

struct RunReport {
    child_pid: u32,
    started_ms: u64,
    exit: ExitStatus,
    removal_reason: Option<u32>,
    unknown_prepare: bool,
    compatibility_mode: bool,
    /// The first Rust panic Akito X Arc printed (`panicked at <file>:<line>`), if any.
    panic: Option<String>,
    /// Akito X Arc's own crash report lines (`larp: unhandled exception …` and the
    /// `title said:` lines after it), when the run ended on a fault.
    fault: Vec<String>,
}

struct Output {
    app: AppHandle,
    log: File,
    status: Status,
}

impl Output {
    fn message(&mut self, message: impl Into<String>) {
        self.status.message = message.into();
        let _ = self.app.emit("process-status", &self.status);
    }

    fn lines(&mut self, lines: &[Line]) {
        for line in lines {
            let _ = writeln!(self.log, "[{}] {}", line.source, line.text);
        }
        let _ = self.app.emit("process-log", lines);
    }

    fn note(&mut self, text: impl Into<String>) {
        self.lines(&[Line {
            source: "launcher",
            text: text.into(),
        }]);
    }
}

impl Runner {
    pub fn busy(&self) -> bool {
        self.active.lock().unwrap().kind.is_some()
    }

    pub fn stop(&self) -> Result<()> {
        let mut active = self.active.lock().unwrap();
        if active.kind.is_some() {
            active.cancelled = true;
            if let Some(child) = active.child.as_mut()
                && child.try_wait()?.is_none()
            {
                child.kill().context("Stopping AkitoXArcCore.exe")?;
            }
        }
        Ok(())
    }

    pub fn start(
        &self,
        app: AppHandle,
        base: &Path,
        config: Config,
        kind: Kind,
        changes: Values,
        reference: bool,
        original_step: bool,
    ) -> Result<()> {
        let mut active = self.active.lock().unwrap();
        ensure!(active.kind.is_none(), "An operation is already running");
        config.validate()?;
        let root = runtime_dir(&config.paths.larp_exe)?;
        crate::qa::verify(&config.paths.larp_exe)?;
        let native = !reference && crate::battlemage::use_native(&config,kind);
        let mut first = if reference {
            ensure!(kind == Kind::Play && changes.is_empty(), "A referência só está disponível para jogar");
            crate::battlemage::prepare(&config, &root)?
        } else if native {
            crate::battlemage::native(&config,&root,kind)?
        } else {
            prepare_command(&config, &root, kind)?
        };
        if original_step {
            crate::battlemage::original_step_once(&mut first, &config, kind, reference)?;
        }
        if !reference && kind == Kind::Play {
            let picture = settings::save(&config.paths.data_dir, &changes)?;
            if !native { crate::qa::profile(&mut first, &config, &picture)?; }
        }
        let logs = base.join("logs");
        fs::create_dir_all(&logs)?;
        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(logs.join("launcher.log"))?;
        let mut output = Output {
            app,
            log,
            status: Status {
                kind,
                active: true,
                message: String::new(),
                done: None,
                total: None,
                failed: false,
            },
        };
        *active = Active {
            kind: Some(kind),
            child: None,
            cancelled: false,
        };
        drop(active);
        let runner = self.clone();
        output.message(format!("Starting {}", kind.label()));
        thread::spawn(move || {
            output.note(format!(
                "{} • {}",
                kind.label(),
                Path::new(first.get_program()).display()
            ));
            if native && kind == Kind::Play {
                let value = first.get_envs().find(|(k, _)| *k == "LARP_MAX_STEP_MS")
                    .and_then(|(_, v)| v).and_then(|v| v.to_str()).unwrap_or("default");
                output.note(format!("BM3 · temporizador do jogo · LARP_MAX_STEP_MS={value}"));
            }
            if original_step {
                output.note("BM3 · Series X · teste de movimento nesta partida · LARP_MAX_STEP_MS=off · limite original de 1/15 s");
            }
            if reference {
                output.note("Battlemage Unified v0.6.1-test · DX12 · Series S · 1080p · estado e cache independentes");
            } else if native {
                output.note(format!("Akito X ARC · BM3 · DX12 · Battlemage Unified v0.6.1-test · RT Hardware · perfil={} · console={} · saída={}",
                    crate::console_profiles::active(&config).name(), config.launch.console, config.launch.resolution));
            } else if kind == Kind::Play {
                let api_label = if config.launch.graphics_api.eq_ignore_ascii_case("vulkan") {
                    "Vulkan (Experimental)"
                } else {
                    "DX12"
                };
                output.note(format!("{} · {} · RT {} · {}", crate::qa::LABEL, api_label, config.launch.rt, crate::qa::experiment_label()));
                if let Some((_,Some(path))) = first.get_envs().find(|(k,_)| *k=="LARP_CAPTURE") {
                    output.note(format!("Coleta gráfica em {}", Path::new(path).display()));
                }
                if let Some((_,Some(path))) = first.get_envs().find(|(k,_)| *k=="LARP_ARC_BENCH_DIR") {
                    output.note(format!("Medição manual em {}", Path::new(path).display()));
                }
            }
            if let Some((_, Some(dir))) = first.get_envs().find(|(key,_)| *key == "LARP_CACHE_DIR") {
                output.note(format!("Cache persistente · {}", Path::new(dir).display()));
            }
            let result = if reference || native {
                runner.execute(first, &mut output, kind == Kind::Play && config.launch.auto_minimize)
            } else {
                runner.run(first, &config, &root, &mut output)
            };
            if kind == Kind::Play && config.launch.auto_minimize {
                if let Some(window) = output.app.get_webview_window("main") {
                    let _ = window.unminimize();
                    let _ = window.set_focus();
                }
            }
            let mut active = runner.active.lock().unwrap();
            output.status.active = false;
            let message = if active.cancelled {
                if kind == Kind::Play {
                    "Game stopped".into()
                } else {
                    "Operation canceled".into()
                }
            } else {
                match result {
                    Ok(report) if report.exit.success() && report.compatibility_mode => {
                        "Shader translation finished in compatibility mode".into()
                    }
                    Ok(report) if report.exit.success() => format!("{} finished", kind.label()),
                    Ok(report) if kind == Kind::Profile && report.exit.code() == Some(3) => {
                        "NVIDIA shader profile needs no changes".into()
                    }
                    Ok(report) if reference => {
                        output.status.failed = true;
                        format!("Battlemage encerrou com código {:?}. Consulte o console.", report.exit.code())
                    }
                    Ok(report) => {
                        output.status.failed = true;
                        if kind == Kind::Profile && report.exit.code() == Some(2) {
                            "NVIDIA shader profile requires administrator rights".into()
                        } else {
                            diagnose_exit(kind, &report, &root, &config.paths.data_dir)
                        }
                    }
                    Err(error) => {
                        output.status.failed = true;
                        format!("{error:#}")
                    }
                }
            };
            output.note(&message);
            output.message(message);
            *active = Active::default();
        });
        Ok(())
    }

    fn run(
        &self,
        mut first: Command,
        config: &Config,
        root: &Path,
        output: &mut Output,
    ) -> Result<RunReport> {
        let kind = output.status.kind;
        match kind {
            Kind::Play => {
                warn_foreign_shaders(config, root, output);
                ensure_nvprofile(&config.paths.larp_exe, root, output);
            }
            Kind::Shaders => {
                warn_foreign_shaders(config, root, output);
                first
                    .arg("prepare-shaders")
                    .arg(&config.paths.game_dir)
                    .arg("--pipelines");
            }
            Kind::Profile => {
                first.arg("nvprofile");
            }
        };
        let report = self.execute(first, output, kind == Kind::Play && config.launch.auto_minimize)?;
        if kind == Kind::Profile
            && report.exit.code() == Some(2)
            && !self.active.lock().unwrap().cancelled
        {
            output.message("Applying NVIDIA shader profile (UAC prompt)…");
            if run_nvprofile_elevated(&config.paths.larp_exe, root) {
                let mut recheck = prepare_command(config, root, kind)?;
                recheck.arg("nvprofile");
                return self.execute(recheck, output, false);
            }
        }
        if kind == Kind::Shaders
            && !report.exit.success()
            && report.unknown_prepare
            && !self.active.lock().unwrap().cancelled
        {
            output.status.done = None;
            output.status.total = None;
            output.message("Translating shaders in compatibility mode");
            output.note("This LARP build uses translate --pipelines. Compatibility mode reports shader and pipeline results, and may leave the gameplay cache unchanged.");
            let mut fallback = prepare_command(config, root, kind)?;
            fallback
                .arg("translate")
                .arg(&config.paths.game_dir)
                .arg("--pipelines");
            let mut report = self.execute(fallback, output, false)?;
            report.compatibility_mode = true;
            return Ok(report);
        }
        Ok(report)
    }

    fn execute(&self, mut command: Command, output: &mut Output, minimize_window: bool) -> Result<RunReport> {
        let mut active = self.active.lock().unwrap();
        ensure!(!active.cancelled, "Operation canceled");
        let started_ms = unix_ms();
        // Restrict placement to Play in the pinned DX12 package. The
        // positive driver, device and topology checks still run in Detect.
        #[cfg(windows)]
        let bm4_requested = output.status.kind == Kind::Play && {
            let program = Path::new(command.get_program());
            let dir = program.parent().and_then(Path::file_name);
            let named = |name: &str| program.file_name().is_some_and(|s| s.eq_ignore_ascii_case(std::ffi::OsStr::new(name)));
            let in_dir = |name: &str| dir.is_some_and(|s| s.eq_ignore_ascii_case(std::ffi::OsStr::new(name)));
            (option_env!("ARC_BM4_MANIFEST").is_some() && named("AkitoXArcBM4.exe")
                && command.get_envs().any(|(k,v)| k=="AKITO_BM4_PREP" && v.is_some()))
                || (std::env::var("AKITO_BM4_BG_CORE").as_deref() == Ok("1") && in_dir("dx12")
                    && (named("AkitoXArcCore.exe") || named("AkitoXArcBM4.exe")))
        };
        #[cfg(windows)]
        let mut bm4_probe = crate::bm4_background::Detect::default();
        #[cfg(windows)]
        let mut _bm4_workers: Option<crate::bm4_background::Group> = None;
        let mut child = command.spawn().context("Starting AkitoXArcCore.exe")?;
        let child_pid = child.id();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        active.child = Some(child);
        drop(active);

        if output.status.kind == Kind::Play {
            output.message("Game running");
            if minimize_window {
                if let Some(window) = output.app.get_webview_window("main") {
                    let _ = window.minimize();
                }
            }
        } else if output.status.kind == Kind::Profile {
            output.message("Applying NVIDIA shader profile");
        } else if !output.status.message.starts_with("Translating") {
            output.message("Preparing shaders");
        }
        let (send, receive) = mpsc::channel();
        let error_send = send.clone();
        thread::spawn(move || read_lines(stdout, "stdout", send));
        thread::spawn(move || read_lines(stderr, "stderr", error_send));
        let mut unknown_prepare = false;
        let mut panic: Option<String> = None;
        let mut fault: Vec<String> = Vec::new();
        let mut removal_reason = None;
        let mut exit = None;
        let mut disconnected = false;
        let mut exited_at = None;
        while exit.is_none() || !disconnected {
            let mut lines = Vec::new();
            match receive.recv_timeout(Duration::from_millis(60)) {
                Ok(line) => lines.push(line),
                Err(mpsc::RecvTimeoutError::Disconnected) => disconnected = true,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            for _ in 0..255 {
                match receive.try_recv() {
                    Ok(line) => lines.push(line),
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            let mut update = None;
            for line in &lines {
                let lower = line.text.to_ascii_lowercase();
                #[cfg(windows)]
                if bm4_requested && exit.is_none() && bm4_probe.ready(&lower) {
                    _bm4_workers = self.active.lock().unwrap().child.as_ref()
                        .filter(|game| game.id() == child_pid)
                        .and_then(crate::bm4_background::start);
                    output.note(if _bm4_workers.is_some() {
                        bm4_probe.applied();
                        "BM4 · 8 idle D3D background threads on one physical core"
                    } else {
                        "BM4 · worker layout did not match. Original scheduling kept"
                    });
                }
                if removal_reason.is_none() {
                    removal_reason = gpu_reason(line.source, &lower);
                }
                if panic.is_none()
                    && let Some(at) = lower.find("panicked at ")
                {
                    panic = Some(line.text[at..].trim().to_owned());
                }
                if (fault.is_empty() && lower.contains("larp: unhandled exception"))
                    || (!fault.is_empty() && fault.len() < 4 && lower.trim_start().starts_with("title said:"))
                {
                    fault.push(line.text.trim().trim_start_matches("larp: ").to_owned());
                }
                unknown_prepare |= lower.contains("prepare-shaders")
                    && (lower.contains("unrecognized subcommand")
                        || lower.contains("unknown command")
                        || lower.contains("unexpected argument")
                        || lower.contains("unknown subcommand"));
                if output.status.kind == Kind::Shaders {
                    if let Some((done, total)) = progress(&line.text) {
                        output.status.done = Some(done);
                        output.status.total = Some(total);
                        update = Some(line.text.clone());
                    } else if lower.starts_with("containers ") || lower.starts_with("programs ") {
                        update = Some(line.text.clone());
                    }
                }
            }
            if !lines.is_empty() {
                output.lines(&lines);
            }
            if let Some(message) = update {
                output.message(message);
            }
            if exit.is_none() {
                exit = self
                    .active
                    .lock()
                    .unwrap()
                    .child
                    .as_mut()
                    .unwrap()
                    .try_wait()?;
                if exit.is_some() {
                    exited_at = Some(Instant::now());
                }
            }
            if exited_at.is_some_and(|time| time.elapsed() > Duration::from_secs(1)) {
                break;
            }
            if disconnected && exit.is_none() {
                thread::sleep(Duration::from_millis(60));
            }
        }
        self.active.lock().unwrap().child = None;
        Ok(RunReport {
            child_pid, started_ms,
            exit: exit.unwrap(),
            removal_reason,
            unknown_prepare,
            compatibility_mode: false,
            panic,
            fault,
        })
    }
}

fn read_recent_crash_tail(root: &Path, data_dir: &Path) -> String {
    let mut candidates = Vec::new();
    if !data_dir.as_os_str().is_empty() {
        candidates.push(data_dir.join("7952987A").join("crashes.log"));
    }
    if let Ok(default_dir) = config::data_dir(root) {
        candidates.push(default_dir.join("7952987A").join("crashes.log"));
    }
    let Some(path) = candidates.into_iter().find(|p| p.is_file()) else {
        return String::new();
    };
    let Ok(meta) = fs::metadata(&path) else {
        return String::new();
    };
    if let Ok(modified) = meta.modified()
        && modified.elapsed().is_ok_and(|age| age > Duration::from_secs(120))
    {
        return String::new();
    }
    let Ok(text) = fs::read_to_string(&path) else {
        return String::new();
    };
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(24);
    lines[start..].join("\n")
}

fn diagnose_exit(kind: Kind, report: &RunReport, root: &Path, data_dir: &Path) -> String {
    if let Some(panic) = &report.panic {
        return diagnose_panic(kind, report.exit.code(), panic);
    }
    // A previous crash may still be in crashes.log. Prefer the current process.
    if let Some(code) = report.exit.code().map(|c| c as u32)
        && matches!(code, 0x887A_0005..=0x887A_0007)
    {
        let reason = if code == 0x887A_0005 { report.removal_reason.unwrap_or(code) } else { code };
        let mut message = diagnose_exit_code(kind, Some(reason as i32), "");
        if kind == Kind::Play && let Some(detail) = arc_incident::evidence(
            data_dir, report.child_pid, report.started_ms, unix_ms(), reason
        ) {
            message.push_str(" · ");
            message.push_str(&detail);
        }
        return message;
    }
    let mut tail = read_recent_crash_tail(root, data_dir);
    for line in &report.fault {
        tail.push('\n');
        tail.push_str(line);
    }
    diagnose_exit_code(kind, report.exit.code(), &tail)
}

/// Akito X Arc stopped on an internal error of its own (a Rust panic). Those also
/// end with 0xC0000409 (a panic on a thread that cannot unwind) or exit code
/// 101, which must not be reported as a VRAM, pagefile or GPU problem.
fn diagnose_panic(kind: Kind, code: Option<i32>, panic: &str) -> String {
    let code = code.map(|raw| format!(" ({:#010x})", raw as u32)).unwrap_or_default();
    let mut at: String = panic.chars().take(160).collect();
    if at.len() < panic.len() {
        at.push('…');
    }
    format!(
        "{} stopped on an internal Akito X Arc error{code}: {at}. Check the diagnostic logs (Console → Open Logs Folder).",
        kind.label()
    )
}

fn diagnose_exit_code(kind: Kind, code: Option<i32>, crash_tail: &str) -> String {
    let Some(raw) = code else {
        return format!("{} ended unexpectedly", kind.label());
    };
    let hex = raw as u32;
    let lower = crash_tail.to_ascii_lowercase();
    if lower.contains("os error 1455")
        || lower.contains("paging file is too small")
        || lower.contains("llvm error: out of memory")
    {
        return "Windows ran out of virtual memory / pagefile (os error 1455): Your Windows commit limit was exhausted. Set Windows pagefile to System Managed in PC Setup (with 20+ GB free on your Windows drive), close heavy background apps, and restart Windows.".into();
    }
    match hex {
        0xC000_0005 if kind == Kind::Shaders => {
            "Shader preparation crashed (0xC0000005). Click Prepare Shaders again: finished shaders are kept, so it continues where it stopped. If it keeps crashing, update your GPU driver, set your Windows pagefile to System Managed, and close other heavy apps.".into()
        }
        0xC000_0005 => {
            if lower.contains("+0x2215c35") || lower.contains("+0x23cf683") {
                "30-Second Hang Watchdog (0xC0000005): A game frame or shader/pipeline compile stalled for over 30s. Click Play again — compiled shaders are already saved. If it happens mid-game, close heavy background apps and check crashes.log.".into()
            } else if lower.contains("amdxc64.dll") {
                "Crash (0xC0000005 in AMD shader compiler): Update your AMD Radeon driver, delete the cache folder, and try Series S.".into()
            } else if lower.contains("nvwgf2umx.dll") || lower.contains("sl.interposer") || lower.contains("mfgunlocker") {
                "Crash (0xC0000005 in NVIDIA driver). Check the graphics driver and crashes.log.".into()
            } else if lower.contains("larp-image-") {
                "Crash (0xC0000005 inside game code): Check that your Windows pagefile is System Managed (at least 2x RAM) and verify your game .rpf files are not corrupted.".into()
            } else {
                "Crash (0xC0000005 access violation). Check crashes.log in Open Logs Folder.".into()
            }
        }
        0x887A_0005 => "DXGI_ERROR_DEVICE_REMOVED (0x887A0005). Check the GPU log for the removal reason.".into(),
        0x887A_0006 => "DXGI_ERROR_DEVICE_HUNG (0x887A0006). The GPU stopped responding. Check the Direct3D 12 log.".into(),
        0x887A_0007 => "DXGI_ERROR_DEVICE_RESET (0x887A0007). Check the Direct3D 12 log.".into(),
        0xC000_0409 => {
            "Out of VRAM / Pagefile or Integrated GPU selected (0xC0000409): Set AkitoXArcCore.exe to High Performance GPU in Windows Graphics Settings, use Series S, and ensure Windows Virtual Memory (pagefile) is System Managed.".into()
        }
        0x8000_0003 => {
            if lower.contains("+0x3e42541") {
                "Game Assertion (0x80000003): Missing data\\ttdb\\graphics\\ttdb_graphics.ttpf in your game folder. Re-verify your game dump.".into()
            } else if lower.contains("+0x2237178") || lower.contains("+0x2237320") {
                "Game Assertion (0x80000003): Missing or corrupted appdata0.rpf. Ensure game_scarlett_master.exe is in the same folder as your .rpf files.".into()
            } else if lower.contains("+0x2219650") {
                "Game Assertion (0x80000003): Series S does not support Native/DLAA upscaler mode. Set Upscaler Mode to Quality or Performance.".into()
            } else if lower.contains("+0x1ce6e13") || lower.contains("+0x29defb1") {
                "Game Assertion (0x80000003): Corrupted or truncated .rpf archive in your game folder. Re-copy your game files.".into()
            } else if lower.contains("+0x2215c35") || lower.contains("+0x23cf683") {
                "30-Second Hang Watchdog (0x80000003): First-time shader/pipeline compile took over 30s. Simply click Play again — compiled shaders are already saved!".into()
            } else {
                "Game Assertion / Breakpoint (0x80000003): Check data\\7952987A\\crashes.log for the +0x offset, or verify your game files.".into()
            }
        }
        0xE06D_7363 => diagnose_cpp_exception(kind, crash_tail),
        78 => {
            "Unsupported GPU (exit 78): Your GPU does not support DirectX 12 Hardware Ray Tracing (DXR), which GTA VI requires (RTX 20-series / RX 6000-series or newer).".into()
        }
        _ => format!("{} ended with exit code {raw} ({hex:#010x})", kind.label()),
    }
}

/// An unhandled C++ exception (0xE06D7363): thrown by the game or by a graphics
/// component (driver, Streamline, frame generation). Akito X Arc's crash line names
/// what was thrown; it is shown, with a hint for the causes it points to.
fn diagnose_cpp_exception(kind: Kind, crash_tail: &str) -> String {
    let lower = crash_tail.to_ascii_lowercase();
    let thrown = crash_tail
        .lines()
        .find(|l| l.contains("0xe06d7363") || l.contains("0xE06D7363"))
        .and_then(|l| l.split_once("(C++ "))
        .map(|(_, rest)| rest.trim_end_matches(')').trim_end_matches(" thrown").to_owned());
    let said = crash_tail
        .lines()
        .filter_map(|l| l.trim().strip_prefix("title said:"))
        .map(str::trim)
        .find(|l| !l.is_empty());
    let mut message = format!(
        "{} stopped on an error the game or a graphics component did not handle (0xE06D7363)",
        kind.label()
    );
    if let Some(said) = said {
        let said: String = said.chars().take(140).collect();
        message.push_str(&format!(": the game said \"{said}\""));
    } else if let Some(thrown) = thrown {
        message.push_str(&format!(" ({thrown})"));
    }
    message.push_str(". ");
    let hint = if lower.contains("887a0005") || lower.contains("887a0006") || lower.contains("887a0007") {
        "GPU reset detected. Check graphics driver, memory budget and crashes.log."
    } else if lower.contains("d3d12 xdxr error") || lower.contains("887e0003") {
        "D3D12 / Agility SDK initialization failed: open Runtimes -> verify Direct3D 12 Agility SDK, set AkitoXArcCore.exe to high-performance GPU in Windows Graphics Settings, and close overlays (RivaTuner/MSI Afterburner)."
    } else if lower.contains("8007000e") || lower.contains("bad_alloc") || lower.contains("out of memory") {
        "Windows ran out of memory: set your pagefile to System Managed and close other heavy apps."
    } else if lower.contains("sl.") || lower.contains("mfgunlocker") || lower.contains("nvngx") {
        "Check the DLSS runtime and driver, then try native resolution."
    } else {
        "Update your GPU driver if needed and inspect the latest crash report in Console."
    };
    message.push_str(hint);
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dx10_clear_inherited_probe_selectors_before_configuring_child() {
        for key in ["LARP_ARC_BRIDGE_RESOLVE", "LARP_ARC_BRIDGE_ARGS"] {
            assert!(is_managed_larp_env(key));
        }
    }

    #[test]
    #[cfg(windows)]
    fn arc_current_device_reason_survives_generic_exit() {
        use std::os::windows::process::ExitStatusExt;
        let dir = tempfile::tempdir().unwrap();
        let line = "larp: host GPU failure: no host list for the submission prelude; device removed: O GPU não responderá a mais comandos. (0x887A0006); no debug layer messages".to_ascii_lowercase();
        let mut report = RunReport {
            child_pid: 0, started_ms: 0,
            exit: ExitStatus::from_raw(0x887A_0005),
            removal_reason: gpu_reason("stderr", &line),
            unknown_prepare: false, compatibility_mode: false, panic: None, fault: Vec::new(),
        };
        let check = |report: &RunReport| diagnose_exit(Kind::Play, report, dir.path(), dir.path());
        assert!(check(&report).contains("DEVICE_HUNG (0x887A0006)"));
        report.removal_reason = gpu_reason("stderr", &line.replace("0006", "0007"));
        assert!(check(&report).contains("DEVICE_RESET (0x887A0007)"));
        report.removal_reason = gpu_reason("stdout", &line);
        assert!(check(&report).contains("DEVICE_REMOVED (0x887A0005)"));
        assert_eq!(gpu_reason("stderr", "present failed (0x887a0006)"), None);
        assert_eq!(gpu_reason("stderr", &line.replace("0006", "000600")), None);
        assert_eq!(gpu_reason("stderr", &line.replace("0006", "0020")), None);
    }

    #[test]
    fn cpp_exceptions_show_what_was_thrown() {
        let tail = "unhandled exception 0xe06d7363 at KERNELBASE.dll+0xc569a (C++ .J = 0x887e0003 thrown)\ntitle said: D3D12 XDXR Error:";
        let message = diagnose_exit_code(Kind::Play, Some(0xE06D_7363_u32 as i32), tail);
        assert!(message.contains("0xE06D7363"), "{message}");
        assert!(message.contains("D3D12 XDXR Error:"), "{message}");
        let message = diagnose_exit_code(Kind::Play, Some(0xE06D_7363_u32 as i32), "");
        assert!(message.contains("Update your GPU driver"), "{message}");
        assert!(!message.contains("exit code"), "{message}");
    }

    #[test]
    fn shader_prepare_crashes_get_their_own_advice() {
        let message = diagnose_exit_code(Kind::Shaders, Some(0xC000_0005_u32 as i32), "");
        assert!(message.contains("Prepare Shaders again"), "{message}");
        assert!(!message.contains("MFG"), "{message}");
    }

    #[test]
    fn panics_are_not_reported_as_vram_problems() {
        let text = diagnose_panic(
            Kind::Shaders,
            Some(101),
            "panicked at crates\\larp-shader\\src\\emit\\bitcode\\opt.rs:4211:27:",
        );
        assert!(text.contains("internal Akito X Arc error (0x00000065)"));
        assert!(text.contains("opt.rs:4211"));
        assert!(!text.contains("VRAM"));
    }

    #[test]
    fn shader_progress_accepts_both_cli_formats() {
        assert_eq!(progress("PROGRESS 4/12 compiling"), Some((4, 12)));
        assert_eq!(
            progress("programs     59 translated of 60 (600 IR instructions)"),
            Some((59, 60))
        );
        assert_eq!(progress("PROGRESS 0/0"), None);
        assert_eq!(progress("containers   10 (1 duplicates skipped)"), None);
    }

    #[test]
    fn arc_profiles_roundtrip_to_runtime_arguments() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("launcher");
        let game = temp.path().join("game");
        fs::create_dir_all(&game).unwrap();
        fs::create_dir_all(root.join("shader-replace")).unwrap();
        fs::create_dir_all(root.join("xess")).unwrap();
        fs::write(game.join(GAME_EXE), b"marker").unwrap();
        let config = Config {
            paths: config::Paths {
                game_dir: game,
                larp_exe: root.join("AkitoXArcCore.exe"),
                data_dir: temp.path().join("data"),
                cache_dir: temp.path().join("cache"),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut config = config;
        config.launch.rt = "off".into();
        config.launch.resolution = "1920x1080".into();
        for mode in ["quality", "balanced", "performance"] {
            let patch = crate::settings::Values::from([
                ("upscaler".into(), "xess".into()),
                ("upscaler_mode".into(), mode.into()),
                ("reflex".into(), "off".into()),
                ("ray_reconstruction".into(), "off".into()),
            ]);
            crate::settings::save(&config.paths.data_dir, &patch).unwrap();
            let saved = crate::settings::load(&config.paths.data_dir).unwrap();
            for (key, want) in &patch {
                assert_eq!(saved.get(key), Some(want), "{key}");
            }
            let child = prepare_command(&config, &root, Kind::Play).unwrap();
            let value = |k: &str| child.get_envs()
                .find(|(name, _)| *name == std::ffi::OsStr::new(k))
                .and_then(|(_, v)| v).and_then(|v| v.to_str());
            assert_eq!(value("LARP_XESS_FG"), None);
            assert_eq!(value("LARP_RT"), Some("off"));
            assert_eq!(value("LARP_ARC_STALL_SAMPLE"), Some("1"));
            assert_eq!(value("LARP_ARC_REMOVAL_WATCH"), Some("1"));
            assert_eq!(value("LARP_RESOLUTION"), Some("1920x1080"));
            assert_eq!(value("LARP_XESS_PATH"), root.join("xess").to_str());
            assert!(value("LARP_MFG_UNLOCKER").is_none());
        }
    }

    #[test]
    fn empty_scene_is_opt_in_for_play_only() {
        assert_eq!(arc_rt_mode(Kind::Play, false), "hardware");
        assert_eq!(arc_rt_mode(Kind::Play, true), "off");
        assert_eq!(arc_rt_mode(Kind::Shaders, true), "hardware");
        assert_eq!(arc_rt_mode(Kind::Profile, true), "hardware");
    }

    #[test]
    fn play_sets_dlss_int8_environment_only_when_enabled() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("launcher");
        fs::create_dir_all(root.join("shader-replace")).unwrap();
        let game = temp.path().join("game");
        let runtime = game.join("bin").join("dlss-int8");
        fs::create_dir_all(&runtime).unwrap();
        fs::write(runtime.join("dlssg_sm86.dll"), b"marker").unwrap();
        fs::write(game.join(GAME_EXE), b"exe").unwrap();
        let mut config = Config {
            paths: config::Paths {
                game_dir: game,
                larp_exe: root.join("AkitoXArcCore.exe"),
                data_dir: temp.path().join("data"),
                cache_dir: temp.path().join("cache"),
                ..Default::default()
            },
            ..Default::default()
        };

        let child = prepare_command(&config, &root, Kind::Play).unwrap();
        assert!(child.get_envs().all(|(key, value)| {
            !key.to_string_lossy().starts_with("LARP_DLSS_INT8") || value.is_none()
        }));

        config.launch.dlss_int8 = "m-int8".into();
        let child = prepare_command(&config, &root, Kind::Play).unwrap();
        let env: std::collections::HashMap<_, _> = child.get_envs().collect();
        assert_eq!(
            env[std::ffi::OsStr::new("LARP_DLSS_INT8")],
            Some(std::ffi::OsStr::new("m-int8"))
        );
        assert_eq!(
            env[std::ffi::OsStr::new("LARP_DLSS_INT8_DIR")],
            Some(runtime.as_os_str())
        );
    }

    #[test]
    fn arc_never_inherits_legacy_frame_modes() {
        for k in ["LARP_XESS_FG", "LARP_MFG_UNLOCKER", "LARP_FRAME_GENERATION",
                  "LARP_FRAME_GENERATOR", "LARP_FRAME_WARP", "LARP_DLSS_INT8_FG"] {
            assert!(is_managed_larp_env(k));
            assert!(!prepare_command_literal_keys().iter().any(|key| key == k));
        }
    }

    /// Every `"LARP_*"` key literal in `prepare_command`'s source, so a key added there later
    /// without adding it to [`MANAGED_LARP_ENV_KEYS`] fails this test.
    fn prepare_command_literal_keys() -> Vec<String> {
        let source = include_str!("process.rs");
        let start = source.find("fn prepare_command(").expect("prepare_command in process.rs");
        // (up to its closing brace, the first line that is only `}`, whatever the line endings)
        let mut keys = Vec::new();
        let mut closed = false;
        for line in source[start..].lines() {
            if line.trim_end() == "}" {
                closed = true;
                break;
            }
            let mut rest = line;
            while let Some(at) = rest.find("\"LARP_") {
                let tail = &rest[at + 1..];
                let end = tail.find('"').expect("closing quote");
                keys.push(tail[..end].to_owned());
                rest = &tail[end + 1..];
            }
        }
        assert!(closed, "end of prepare_command");
        keys
    }

    #[test]
    fn every_key_prepare_command_sets_is_managed() {
        let literals = prepare_command_literal_keys();
        // (a sanity check that the scan found the body: these are set on every launch)
        for key in ["LARP_LOG", "LARP_GAME_DIR", "LARP_RT", "LARP_NO_TEARING", "LARP_XESS_PATH"] {
            assert!(literals.iter().any(|k| k == key), "{key} not found in prepare_command");
        }
        for key in &literals {
            assert!(is_managed_larp_env(key), "{key} is set by prepare_command but not managed");
        }
        for def in SETTINGS {
            if let Some(key) = def.env {
                assert!(is_managed_larp_env(&key.to_ascii_uppercase()), "SETTINGS env key {key} not managed");
            }
        }

        // And what a launch with every optional key turned on really sets.
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("launcher");
        fs::create_dir_all(root.join("shader-replace")).unwrap();
        let game = temp.path().join("game");
        let runtime = game.join("bin").join("dlss-int8");
        fs::create_dir_all(&runtime).unwrap();
        fs::write(runtime.join("dlssg_sm86.dll"), b"marker").unwrap();
        fs::write(game.join(GAME_EXE), b"exe").unwrap();
        let mut config = Config {
            paths: config::Paths {
                game_dir: game,
                larp_exe: root.join("AkitoXArcCore.exe"),
                data_dir: temp.path().join("data"),
                cache_dir: temp.path().join("cache"),
                ..Default::default()
            },
            ..Default::default()
        };
        let launch = &mut config.launch;
        launch.resolution = "1920x1080".into();
        launch.dlss_preset = "k".into();
        launch.dlss_int8 = "m-int8".into();
        launch.ultimate_edition = true;
        launch.allow_tearing = false;
        launch.ds_triggers = false;
        launch.ds_haptics = false;
        launch.ds_trigger_strength = "weak".into();
        launch.ds_lightbar = "off".into();
        launch.mip_bias = Some(-0.5);
        launch.kept_mips_mb = Some(1024);
        launch.dstorage_cache_gb = Some(4);
        let child = prepare_command(&config, &root, Kind::Play).unwrap();
        let set: Vec<String> = child
            .get_envs()
            .filter(|(_, value)| value.is_some())
            .map(|(key, _)| key.to_string_lossy().to_ascii_uppercase())
            .filter(|key| key.starts_with("LARP_"))
            .collect();
        for key in ["LARP_RESOLUTION", "LARP_NO_TEARING", "LARP_MIP_BIAS", "LARP_KEPT_MIPS_MB", "LARP_DSTORAGE_CACHE_GB"] {
            assert!(set.iter().any(|k| k == key), "{key} not set by the test launch");
        }
        for key in &set {
            assert!(is_managed_larp_env(key), "{key} is set by prepare_command but not managed");
        }
    }

    #[test]
    fn unmanaged_larp_overrides_pass_through() {
        for key in [
            "LARP_PIPELINE_WORKERS",
            "LARP_SL_BUFFERS",
            "LARP_RT_FAST_TRACE",
            "LARP_SLFG_NO_CAMERA",
            "LARP_SHADER_OPT",
            "LARP_NO_MODS",
        ] {
            assert!(!is_managed_larp_env(key), "{key} is a user override and must not be cleared");
        }
        // (a managed key matches whatever case the variable was set in)
        assert!(is_managed_larp_env("LARP_RESOLUTION"));
        assert!(is_managed_larp_env("LARP_CACHE_DIR"));
    }

    #[test]
    fn vulkan_launch_uses_isolated_runtime_and_preserves_dx12_default() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("pkg");
        let game = temp.path().join("game");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(root.join("shader-replace")).unwrap();
        fs::create_dir_all(&game).unwrap();
        fs::write(root.join("AkitoXArcCore.exe"), b"core-bin").unwrap();
        fs::write(root.join("SDL3.dll"), b"sdl-bin").unwrap();
        fs::write(root.join("gamecontrollerdb.txt"), b"pad-map").unwrap();
        fs::write(game.join(GAME_EXE), b"game-bin").unwrap();

        let mut config = Config {
            paths: config::Paths {
                game_dir: game,
                larp_exe: root.join("AkitoXArcCore.exe"),
                data_dir: temp.path().join("data"),
                cache_dir: temp.path().join("cache"),
                ..Default::default()
            },
            ..Default::default()
        };

        // Default DX12 stays completely untouched.
        let dx12_cmd = prepare_command(&config, &root, Kind::Play).unwrap();
        assert_eq!(dx12_cmd.get_program(), root.join("AkitoXArcCore.exe"));
        let dx12_env: Vec<String> = dx12_cmd
            .get_envs()
            .filter_map(|(k, v)| v.map(|_| k.to_string_lossy().into_owned()))
            .collect();
        assert!(!dx12_env.iter().any(|k| k == "LARP_GRAPHICS_API" || k.starts_with("VKD3D_")));

        // Missing Vulkan DLLs must fail cleanly before spawning.
        config.launch.graphics_api = "vulkan".into();
        let err = prepare_command(&config, &root, Kind::Play).unwrap_err();
        assert!(err.to_string().contains("Runtime Vulkan ausente"));

        // With Vulkan runtime DLLs present, launcher routes to isolated vulkan\AkitoXArcCore.exe.
        let vk_dir = root.join("vulkan");
        fs::create_dir_all(&vk_dir).unwrap();
        for dll in ["d3d12.dll", "d3d12core.dll", "dxgi.dll"] {
            fs::write(vk_dir.join(dll), b"vk-dll").unwrap();
        }
        let vk_cmd = prepare_command(&config, &root, Kind::Play).unwrap();
        let prep = prepare_command(&config, &root, Kind::Shaders).unwrap();
        assert_eq!(prep.get_program(), vk_cmd.get_program());
        assert!(prep.get_envs().any(|(k,v)| k == "LARP_ARC_LDS_FENCE" && v == Some("1".as_ref())));
        assert!(prep.get_envs().any(|(k,v)| k == "VKD3D_DISABLE_EXTENSIONS" && v == Some("VK_EXT_descriptor_buffer".as_ref())));
        assert_eq!(vk_cmd.get_program(), vk_dir.join("AkitoXArcCore.exe"));
        assert!(vk_dir.join("SDL3.dll").is_file());
        assert!(vk_dir.join("gamecontrollerdb.txt").is_file());
        let vk_env: std::collections::BTreeMap<String, String> = vk_cmd
            .get_envs()
            .filter_map(|(k, v)| Some((k.to_str()?.into(), v?.to_str()?.into())))
            .collect();
        assert_eq!(vk_env["LARP_GRAPHICS_API"], "vulkan");
        assert_eq!(vk_env["VKD3D_CONFIG"], "dxr,dxr11,pipeline_library_app_cache");
        assert_eq!(vk_env["VKD3D_DISABLE_EXTENSIONS"], "VK_EXT_descriptor_buffer");
        assert_eq!(vk_env["DXVK_LOG_PATH"], "none");
        assert!(vk_env["VKD3D_SHADER_CACHE_PATH"].ends_with("vkd3d"));
    }
}

#[test]
fn qa_prova_do_botao_jogar_sem_iniciar() {
    use std::collections::BTreeMap;
    let Some(path)=std::env::var_os("ARC_QA_PROOF") else { return };
    let root=PathBuf::from(path);
    let cfg: Config=serde_json::from_slice(&fs::read(root.join("perfil.json")).unwrap()).unwrap();
    cfg.validate().unwrap();
    crate::qa::verify(&cfg.paths.larp_exe).unwrap();
    let dir=runtime_dir(&cfg.paths.larp_exe).unwrap();
    let mut child=prepare_command(&cfg,&dir,Kind::Play).unwrap();
    let picture = if crate::battlemage::paired() {
        let picture = settings::load(&cfg.paths.data_dir).unwrap();
        let spec: serde_json::Value = serde_json::from_str(include_str!("../../src/battlemage.json")).unwrap();
        assert_eq!(picture, serde_json::from_value::<Values>(spec["picture"].clone()).unwrap());
        assert_eq!(cfg.launch.rt, "hardware");
        picture
    } else {
        settings::Values::from([("frame_rate".into(),"60".into()),("upscaler".into(),"xess".into()),("upscaler_mode".into(),"quality".into())])
    };
    let tmp=tempfile::tempdir().unwrap();
    let mut temp=cfg.clone();
    temp.paths.data_dir=tmp.path().join("data");
    crate::qa::profile(&mut child,&temp,&picture).unwrap();
    let vars: BTreeMap<String,String>=child.get_envs().filter_map(|(k,v)|Some((k.to_str()?.into(),v?.to_str()?.into()))).collect();
    let args: Vec<_>=child.get_args().map(|v|v.to_str().unwrap()).collect();
    let obj=serde_json::json!({"env":vars,"args":args,"exe":child.get_program().to_str(),"picture":picture,"label":crate::qa::LABEL});
    let proof = if crate::battlemage::integrated() { "prova-dx11v.json" } else { "prova.json" };
    settings::atomic_write(&root.join(proof),&serde_json::to_vec_pretty(&obj).unwrap()).unwrap();
    assert_eq!(vars["LARP_RT"], if crate::battlemage::paired() { "hardware" } else { "off" });
    assert_eq!(Path::new(&vars["LARP_CACHE_DIR"]),cfg.paths.cache_dir);
    assert_eq!(vars["LARP_PIPELINE_WORKERS"],"6");
    assert_eq!(vars["LARP_IN_WORLD_PIPELINE_WORKERS"],"2");
    assert_eq!(vars["LARP_RESOLUTION"],"1920x1080");
    assert_eq!(vars["LARP_ARC_ORDER_CULL"],"chain-v1");
    assert_eq!(vars["LARP_ARC_WINDOW_VISIBILITY"],"1");
    assert_eq!(vars["LARP_ASYNC_COMPUTE"],"0");
    assert_eq!(vars["LARP_UPSCALER_SCALE"],if crate::battlemage::paired() { "0.58" } else { "0.6666667" });
    assert_eq!(vars["LARP_FRAME_RATE"],"60");
    assert_eq!(vars["LARP_D3D12_DRED"],"0");
    assert_eq!(vars["LARP_WAIT_PIPELINES"],"0");
    assert!(!vars.contains_key("LARP_FRAME_GENERATION"));
    assert!(!vars.contains_key("LARP_MFG_UNLOCKER"));
    assert_eq!(args[4],"series-s");
}



#[test]
fn qa_vk04_verify_packaged_play_profiles() {
    let Some(path) = std::env::var_os("ARC_QA_VK04_PROOF") else { return };
    let root = PathBuf::from(path);
    let mut cfg: Config = serde_json::from_slice(&fs::read(root.join("perfil.json")).unwrap()).unwrap();
    let dir = runtime_dir(&cfg.paths.larp_exe).unwrap();
    cfg.launch.rt = "hardware".into();
    cfg.launch.async_compute = false;
    let temp = tempfile::tempdir().unwrap();
    cfg.paths.data_dir = temp.path().join("data");
    let picture = settings::Values::from([
        ("frame_rate".into(),"30".into()), ("upscaler".into(),"xess".into()),
        ("frame_generation".into(),"off".into()), ("upscaler_mode".into(),"balanced".into()),
    ]);
    for api in ["dx12","vulkan"] {
        cfg.launch.graphics_api = api.into();
        cfg.validate().unwrap();
        let mut child = prepare_command(&cfg,&dir,Kind::Play).unwrap();
        crate::qa::profile(&mut child,&cfg,&picture).unwrap();
        let exe = Path::new(child.get_program());
        crate::qa::verify(exe).unwrap();
        let vars: settings::Values = child.get_envs().filter_map(|(k,v)|
            Some((k.to_str()?.into(),v?.to_str()?.into()))).collect();
        assert_eq!(vars["LARP_ASYNC_COMPUTE"],"0");
        assert_eq!(vars["LARP_ARC_LIST_BUDGET"],"512");
        assert_eq!(vars["LARP_UPSCALER_SCALE"],"0.58");
        assert_eq!(vars["LARP_RT"],"hardware");
        assert_eq!(vars["LARP_PIPELINE_WORKERS"],"6");
        assert!(!vars.contains_key("LARP_FRAME_GENERATION"));
        assert!(!vars.contains_key("LARP_ARC_RAY_TRANSLATE"));
        assert!(!vars.contains_key("LARP_ARC_VK_WORKERS"));
        if api == "vulkan" {
            assert_eq!(exe,dir.join("vulkan").join("AkitoXArcCore.exe"));
            assert_eq!(vars["VKD3D_DISABLE_EXTENSIONS"],"VK_EXT_descriptor_buffer");
            assert_eq!(vars["VKD3D_CONFIG"],VK_CONFIG);
        } else {
            assert_eq!(exe,cfg.paths.larp_exe);
            assert!(!vars.keys().any(|k| k.starts_with("VKD3D_")));
        }
        let proof = serde_json::json!({"api":api,"exe":exe,"label":crate::qa::LABEL,"profile":picture,
            "rt":vars["LARP_RT"],"scale":vars["LARP_UPSCALER_SCALE"],"listBudget":vars["LARP_ARC_LIST_BUDGET"],
            "vkd3d":vars.get("VKD3D_CONFIG"),"disabledExtensions":vars.get("VKD3D_DISABLE_EXTENSIONS")});
        settings::atomic_write(&root.join(format!("prova-{api}.json")),&serde_json::to_vec_pretty(&proof).unwrap()).unwrap();
    }
}

#[test]
fn qa_play_profiles_differ_only_in_scene_rt() {
    use std::collections::BTreeMap;
    let Some(path) = std::env::var_os("ARC_QA_PROOF") else {return};
    let root = PathBuf::from(path);
    let mut cfg: Config = serde_json::from_slice(&fs::read(root.join("perfil.json")).unwrap()).unwrap();
    crate::qa::verify(&cfg.paths.larp_exe).unwrap();
    let dir = runtime_dir(&cfg.paths.larp_exe).unwrap();
    let picture = settings::Values::from([("frame_rate".into(),"60".into()),("upscaler".into(),"xess".into()),("upscaler_mode".into(),"quality".into())]);
    let tmp = tempfile::tempdir().unwrap();
    let mut baseline = None;
    for mode in ["off","hardware"] {
        cfg.launch.rt = mode.into();
        cfg.validate().unwrap();
        let mut child = prepare_command(&cfg,&dir,Kind::Play).unwrap();
        let mut isolated = cfg.clone();
        isolated.paths.data_dir = tmp.path().join("data");
        crate::qa::profile(&mut child,&isolated,&picture).unwrap();
        let mut env: BTreeMap<_,_> = child.get_envs()
            .map(|(k,v)|(k.to_owned(),v.map(|v|v.to_owned()))).collect();
        assert_eq!(env.remove(std::ffi::OsStr::new("LARP_RT")).unwrap().unwrap(), mode);
        env.remove(std::ffi::OsStr::new("LARP_CAPTURE"));
        for (name,value) in [("LARP_ARC_MESH_UNITS","8"), ("LARP_ARC_LIST_BUDGET","512"),
                             ("LARP_KEEP_GRAPHICS_PIPELINES","drawn-quads"), ("LARP_ARC_DIRECT_TAIL","bounded-40"),
                             ("LARP_ARC_REMOVAL_WATCH","1"), ("LARP_D3D12_DRED","0"), ("LARP_WAIT_PIPELINES","0")] {
            assert_eq!(env[std::ffi::OsStr::new(name)].as_deref(),Some(std::ffi::OsStr::new(value)));
        }
        let args = child.get_args().map(|v|v.to_owned()).collect::<Vec<_>>();
        let all = (env, args, child.get_program().to_owned(), child.get_current_dir().unwrap().to_owned());
        if let Some(ref previous) = baseline {
            assert_eq!(previous, &all);
        } else {baseline = Some(all);}
    }
}

#[test]
fn qa_vk04_tree_profile_matrix() {
    let Some(path) = std::env::var_os("ARC_QA_VK04_PROOF") else { return };
    let root = PathBuf::from(path);
    let mut cfg: Config = serde_json::from_slice(&fs::read(root.join("perfil.json")).unwrap()).unwrap();
    let dir = runtime_dir(&cfg.paths.larp_exe).unwrap();
    let temp = tempfile::tempdir().unwrap();
    cfg.paths.data_dir = temp.path().join("data");
    cfg.launch.resolution = "1920x1080".into();
    cfg.launch.rt = "hardware".into();
    cfg.launch.async_compute = false;
    let env = |cmd: &Command| -> settings::Values {
        cmd.get_envs().filter_map(|(k,v)| Some((k.to_str()?.into(),v?.to_str()?.into()))).collect()
    };
    for api in ["dx12","vulkan"] {
        cfg.launch.graphics_api = api.into();
        for console in ["series-s","series-x"] {
            cfg.launch.console = console.into();
            cfg.validate().unwrap();
            let prep = prepare_command(&cfg,&dir,Kind::Shaders).unwrap();
            let prepared = env(&prep);
            assert!(prep.get_args().next().is_none());
            assert!(!prepared.contains_key("LARP_DATA_DIR"));
            for tree in ["medium","high","ultra"] {
                let edits = settings::Values::from([
                    ("tree_quality".into(),tree.into()), ("global_illumination_quality".into(),"ultra".into()),
                    ("upscaler".into(),"xess".into()), ("upscaler_mode".into(),"balanced".into()),
                    ("taa".into(),"0".into()), ("frame_generation".into(),"off".into()),
                ]);
                let picture = settings::save(&cfg.paths.data_dir,&edits).unwrap();
                assert_eq!(picture["tree_quality"], tree);
                assert_eq!(picture["global_illumination_quality"], "ultra");
                assert_eq!(picture, settings::load(&cfg.paths.data_dir).unwrap());
                let mut cmd = prepare_command(&cfg,&dir,Kind::Play).unwrap();
                crate::qa::profile(&mut cmd,&cfg,&picture).unwrap();
                let vars = env(&cmd);
                let args = cmd.get_args().map(|a| a.to_str().unwrap()).collect::<Vec<_>>();
                assert!(args.windows(2).any(|a| a == ["--console", console]));
                assert_eq!(cmd.get_program(),prep.get_program());
                for key in ["LARP_GAME_DIR","LARP_CACHE_DIR","LARP_SHADER_REPLACE","LARP_D3D12_DRED",
                    "LARP_GRAPHICS_API","VKD3D_CONFIG","VKD3D_DISABLE_EXTENSIONS","LARP_ARC_LDS_FENCE",
                    "LARP_ARC_LIST_BUDGET","LARP_RT","LARP_ASYNC_COMPUTE","LARP_PIPELINE_WORKERS"] {
                    assert_eq!(prepared.get(key), vars.get(key), "{key}");
                }
                for (key,want) in [("LARP_UPSCALER_SCALE","0.58"),("LARP_UPSCALER","xess"),
                    ("LARP_RESOLUTION","1920x1080"),("LARP_ARC_LDS_FENCE","1"),("LARP_RT","hardware"),
                    ("LARP_ASYNC_COMPUTE","0"),("LARP_ARC_LIST_BUDGET","512")] {
                    assert_eq!(vars[key],want);
                }
                for k in ["LARP_FRAME_GENERATION","LARP_KILLS_GO_ON","LARP_ARC_OBSERVE_PSO"] {
                    assert!(!vars.contains_key(k) && !prepared.contains_key(k));
                }
                println!("tree-profile api={api} console={console} tree={tree} GI=ultra xess=0.58 prep_lds=play_lds=1");
            }
        }
    }
}

#[test]
fn bm2_warm_stages() {
    assert_eq!(progress("WARM_STAGE shaders 7/83 (cached=4 translated=3 failed=0)"), Some((7,83)));
    assert_eq!(progress("WARM_STAGE pipelines 52/87 (cached=50 compiled=2 failed=0)"), Some((52,87)));
    assert_eq!(progress("WARM_STAGE shaders 0/0"), None);
}
