use std::{
    env, fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::settings::{self, DEFAULT, SETTINGS};

pub const GAME_EXE: &str = "game_scarlett_master.exe";
pub const THEME_TOKENS: &[&str] = &[
    "bg",
    "bg-elevated",
    "surface",
    "surface-hover",
    "border",
    "border-strong",
    "fg",
    "fg-muted",
    "fg-subtle",
    "accent",
    "accent-fg",
    "ok",
    "warn",
    "danger",
];

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Paths {
    pub game_dir: PathBuf,
    pub larp_exe: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub bindings: PathBuf,
    pub shader_replace: PathBuf,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LaunchOptions {
    pub console: String,
    pub console_pro: bool,
    pub game_step: crate::console_profiles::GameStep,
    pub graphics_api: String,
    pub legacy_dx12: bool,
    pub resolution: String,
    pub skip_intro: bool,
    pub stream_budget: Option<u64>,
    pub card_budget: Option<u64>,
    pub kept_mips_mb: Option<u64>,
    pub ultimate_edition: bool,
    pub vice_city_pack: bool,
    pub dlss_preset: String,
    pub dlss_int8: String,
    pub rt: String,
    pub mip_bias: Option<f32>,
    pub subrender_workers: u8,
    pub lazy_pipelines: bool,
    pub perf_overlay: bool,
    pub hide_pipeline_banner: bool,
    pub auto_minimize: bool,
    pub game_language: String,
    pub ultrawide: bool,
    pub allow_tearing: bool,
    pub vsync: bool,
    pub async_compute: bool,
    pub weather_fix: bool,
    pub ds_triggers: bool,
    pub ds_trigger_strength: String,
    pub ds_lightbar: String,
    pub ds_haptics: bool,
    pub dstorage_cache_gb: Option<u64>,
}

impl Default for LaunchOptions {
    fn default() -> Self {
        Self {
            console: "series-s".into(),
            console_pro: false,
            game_step: crate::console_profiles::GameStep::Auto,
            graphics_api: "dx12".into(),
            legacy_dx12: false,
            resolution: DEFAULT.into(),
            skip_intro: true,
            stream_budget: None,
            card_budget: None,
            kept_mips_mb: None,
            ultimate_edition: false,
            vice_city_pack: false,
            dlss_preset: DEFAULT.into(),
            dlss_int8: "off".into(),
            rt: "hardware".into(),
            mip_bias: None,
            subrender_workers: 8,
            lazy_pipelines: false,
            perf_overlay: false,
            hide_pipeline_banner: false,
            auto_minimize: true,
            game_language: "auto".into(),
            ultrawide: false,
            allow_tearing: true,
            vsync: false,
            async_compute: false,
            weather_fix: false,
            ds_triggers: true,
            ds_trigger_strength: "strong".into(),
            ds_lightbar: "dynamic".into(),
            ds_haptics: true,
            dstorage_cache_gb: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Theme {
    pub preset: String,
    pub colors: settings::Values,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            preset: "ember".into(),
            colors: Default::default(),
        }
    }
}

fn default_language() -> String {
    "pt-BR".into()
}

pub const SUPPORTED_LANGUAGES: &[&str] = &[
    "en", "zh-CN", "zh-TW", "es", "pt-BR", "fr", "de", "ru", "it", "pl", "tr", "ko",
];

pub const SUPPORTED_GAME_LANGUAGES: &[&str] = &[
    "auto", "en-US", "fr-FR", "de-DE", "it-IT", "es-ES", "es-MX", "pt-BR", "pt-PT", "ru-RU",
    "pl-PL", "ko-KR", "zh-CN", "zh-TW",
];

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Config {
    pub paths: Paths,
    pub launch: LaunchOptions,
    pub theme: Theme,
    #[serde(default = "default_language")]
    pub language: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            paths: Paths::default(),
            launch: LaunchOptions::default(),
            theme: Theme::default(),
            language: default_language(),
        }
    }
}

impl Config {
    pub fn initial(base: &Path) -> Self {
        let from_env = |key| {
            env::var_os(key)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let cwd = env::current_dir().ok();
        let launcher = env::current_exe().ok();
        let beside = launcher.as_deref().and_then(Path::parent);
        let game_dir = from_env("LARP_GAME_DIR")
            .or_else(|| {
                [cwd.as_deref(), beside, beside.and_then(Path::parent)]
                    .into_iter()
                    .flatten()
                    .find(|dir| dir.join(GAME_EXE).is_file())
                    .map(Path::to_owned)
            })
            .unwrap_or_default();
        let larp_exe = [beside, cwd.as_deref(), Some(game_dir.as_path())]
            .into_iter()
            .flatten()
            .filter(|dir| !dir.as_os_str().is_empty())
            .flat_map(|dir| {
                [
                    dir.join("AkitoXArcCore.exe"),
                    dir.join("bin").join("AkitoXArcCore.exe"),
                ]
            })
            .find(|file| file.is_file())
            .unwrap_or_default();
        let bindings = from_env("LARP_MNK_BINDINGS").unwrap_or_else(|| {
            let file = game_dir.join("bindings.ini");
            if file.is_absolute() && file.is_file() {
                file
            } else {
                PathBuf::new()
            }
        });
        // Choose a different data directory only via the fork's own settings.
        let data_dir = base.join("data");
        Self {
            paths: Paths {
                game_dir,
                larp_exe,
                data_dir,
                bindings,
                cache_dir: from_env("LARP_CACHE_DIR").unwrap_or_else(|| base.join("cache")),
                shader_replace: from_env("LARP_SHADER_REPLACE").unwrap_or_default(),
            },
            ..Self::default()
        }
    }

    pub fn load(base: &Path) -> Result<Self> {
        let path = base.join("launcher-config-0.8.0.json");
        let fallback = if !path.exists() {
            let prev_072 = base.join("launcher-config-0.7.2.json");
            let prev_071 = base.join("launcher-config.json");
            if prev_072.is_file() {
                Some(prev_072)
            } else if prev_071.is_file() {
                Some(prev_071)
            } else {
                None
            }
        } else {
            None
        };
        let previous = fallback.is_some();
        let source = fallback.unwrap_or_else(|| path.clone());
        match fs::read(&source) {
            Ok(bytes) => {
                let mut config: Self = serde_json::from_slice(&bytes)
                    .with_context(|| format!("Reading {}", path.display()))?;
                if previous {
                    // Only the launcher preference changes. A new settings file
                    // is persisted via the regular save command, never over 0.7.2 or 0.7.1.
                    config.launch.perf_overlay = false;
                    if config.paths.larp_exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case("AkitoXArcCore.exe"))
                        && let Ok(app) = env::current_exe()
                        && let Some(root) = app.parent()
                    {
                        let sibling = root.join("AkitoXArcCore.exe");
                        if sibling.is_file() && crate::qa::verify(&sibling).is_ok() {
                            config.paths.larp_exe = sibling;
                        }
                    }
                }
                let beside = env::current_exe()
                    .ok()
                    .and_then(|exe| exe.parent().map(Path::to_owned));
                let mut dirty = migrate_core_exe(&mut config.paths, beside.as_deref());
                let clamped = config.launch.subrender_workers.clamp(5, 8);
                if clamped != config.launch.subrender_workers {
                    config.launch.subrender_workers = clamped;
                    dirty = true;
                }
                if !matches!(config.launch.rt.as_str(), "hardware" | "off") {
                    config.launch.rt = "hardware".into();
                    dirty = true;
                }
                if !matches!(config.launch.graphics_api.as_str(), "dx12" | "vulkan") {
                    config.launch.graphics_api = "dx12".into();
                    dirty = true;
                }
                if !SUPPORTED_LANGUAGES.contains(&config.language.as_str()) {
                    config.language = default_language();
                    dirty = true;
                }
                if !SUPPORTED_GAME_LANGUAGES.contains(&config.launch.game_language.as_str()) {
                    config.launch.game_language = "auto".into();
                    dirty = true;
                }
                if dirty && !previous {
                    let _ = config.save(base);
                }
                Ok(config)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::initial(base)),
            Err(error) => Err(error).with_context(|| format!("Opening {}", path.display())),
        }
    }

    pub fn save(&self, base: &Path) -> Result<()> {
        self.validate()?;
        let mut bytes = serde_json::to_vec_pretty(self)?;
        bytes.push(b'\n');
        settings::atomic_write(&base.join("launcher-config-0.8.0.json"), &bytes)
    }

    pub fn validate(&self) -> Result<()> {
        let options = &self.launch;
        ensure!(
            !options.console_pro || (options.console == "series-x" && options.graphics_api == "dx12"
                && !options.legacy_dx12 && options.rt == "hardware" && !options.async_compute),
            "PS5 Pro requer o renderizador integrado em Series X, DX12 e RT Hardware, com Async Compute desligado."
        );
        ensure!(
            matches!(options.console.as_str(), "series-x" | "series-s"),
            "Choose a console"
        );
        ensure!(
            options.resolution == DEFAULT
                || SETTINGS.iter().any(|def| {
                    def.key == "resolution"
                        && def
                            .choices
                            .iter()
                            .any(|choice| choice.text == options.resolution)
                }),
            "Choose a supported resolution"
        );
        ensure!(
            matches!(
                options.dlss_preset.as_str(),
                "default" | "M" | "L" | "K" | "J" | "E" | "D" | "C" | "B" | "A"
            ),
            "Choose a supported DLSS preset"
        );
        ensure!(
            matches!(
                options.dlss_int8.as_str(),
                "off"
                    | "auto-precision"
                    | "auto-performance"
                    | "m-int8"
                    | "m-perf"
                    | "l-int8"
                    | "l-perf"
            ),
            "Choose a supported DLSS INT8 mode"
        );
        ensure!(
            matches!(options.rt.as_str(), "hardware" | "off"),
            "Choose a ray tracing mode"
        );
        ensure!(
            matches!(options.graphics_api.as_str(), "dx12" | "vulkan"),
            "Choose a graphics API"
        );
        ensure!(
            SUPPORTED_LANGUAGES.contains(&self.language.as_str()),
            "Choose a supported launcher language"
        );
        ensure!(
            SUPPORTED_GAME_LANGUAGES.contains(&options.game_language.as_str()),
            "Choose a supported game language"
        );
        ensure!(
            options.mip_bias.is_none_or(f32::is_finite),
            "Mip bias must be a finite number"
        );
        ensure!(
            (5..=8).contains(&options.subrender_workers),
            "Subrender workers must be between 5 and 8"
        );
        for (label, value) in [
            ("Stream budget", options.stream_budget),
            ("Card budget", options.card_budget),
        ] {
            ensure!(
                value.is_none_or(|amount| (1..=(u64::MAX >> 20)).contains(&amount)),
                "{label} must be a positive number of MB"
            );
        }
        ensure!(
            options
                .dstorage_cache_gb
                .is_none_or(|amount| amount <= (u64::MAX >> 30)),
            "DirectStorage cache cap is too large"
        );
        ensure!(
            matches!(
                self.theme.preset.as_str(),
                "ember" | "obsidian" | "paper" | "zinc" | "chalk"
            ),
            "Unknown theme"
        );
        for (key, value) in &self.theme.colors {
            let digits = value.strip_prefix('#').unwrap_or("");
            ensure!(
                THEME_TOKENS.contains(&key.as_str())
                    && digits.len() == 6
                    && digits.bytes().all(|digit| digit.is_ascii_hexdigit()),
                "Invalid theme color {key}"
            );
        }
        Ok(())
    }
}

pub fn absolute(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "Choose an absolute path");
    // Keep the user-facing Windows path syntax for arguments and environment variables.
    Ok(path.to_owned())
}

fn is_in_source_tree(path: &Path) -> bool {
    path.ancestors().any(|dir| dir.join(".larp-root").is_file())
}

pub fn writable_dir(path: &Path) -> Result<PathBuf> {
    let path = absolute(path)?;
    let parent = path
        .ancestors()
        .find(|dir| dir.exists())
        .context("This drive does not exist")?;
    let resolved = parent.canonicalize()?;
    ensure!(resolved.is_dir(), "{} is a file", parent.display());
    ensure!(
        !is_in_source_tree(&resolved),
        "Choose a folder outside the LARP source tree"
    );
    Ok(path)
}

pub fn data_dir(path: &Path) -> Result<PathBuf> {
    let dir = writable_dir(path)?;
    writable_dir(&dir.join("7952987A"))?;
    Ok(dir)
}

pub fn is_launcher_exe(path: &Path) -> bool {
    let by_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| {
            n.eq_ignore_ascii_case("AkitoX-Arc.exe")
                || n.eq_ignore_ascii_case("AkitoX-Arc-BM3.exe")
                || n.eq_ignore_ascii_case("larp-launcher.exe")
        });
    if by_name {
        return true;
    }
    if let (Ok(given), Ok(current)) = (path.canonicalize(), std::env::current_exe().and_then(|p| p.canonicalize())) {
        return given == current;
    }
    false
}

pub fn validate_path(key: &str, path: &Path) -> Result<()> {
    match key {
        "gameDir" => {
            ensure!(
                absolute(path)?.join(GAME_EXE).is_file(),
                "Select the folder containing {GAME_EXE}"
            );
        }
        "larpExe" => {
            ensure!(
                absolute(path)?.is_file()
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")),
                "Select the Akito X Arc executable (AkitoXArcCore.exe)"
            );
            ensure!(
                !is_launcher_exe(path),
                "That is the launcher itself. Select AkitoXArcCore.exe instead."
            );
        }
        "dataDir" => {
            data_dir(path)?;
        }
        "cacheDir" => {
            writable_dir(path)?;
        }
        "shaderReplace" => {
            ensure!(
                path.as_os_str().is_empty() || absolute(path)?.is_dir(),
                "Select a shader replacement folder"
            );
        }
        "bindings" => {
            let ext = if key == "bindings" { "ini" } else { "dll" };
            ensure!(
                path.as_os_str().is_empty()
                    || (absolute(path)?.is_file()
                        && path
                            .extension()
                            .is_some_and(|given| given.eq_ignore_ascii_case(ext))),
                "Select an existing .{ext} file"
            );
        }
        _ => anyhow::bail!("Unknown path field"),
    }
    Ok(())
}

// Upgrade only a known, intact sibling bundle. Custom and rebuilt cores stay put.
fn sibling_upgrade(old: &Path, new: &Path, previous: &str, packaged: &str) -> bool {
    let (Some(src), Some(dst)) = (old.parent(), new.parent()) else { return false };
    if !src.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Arc-DX12")
        || n.eq_ignore_ascii_case("Arc-DX12-Hung02-3221631") || n.eq_ignore_ascii_case("Arc-DX12-Hung03I-eb4d04f")
        || n.eq_ignore_ascii_case("Arc-DX12-Hung03R-3991ab0") || n.eq_ignore_ascii_case("Arc-DX12-Hung03G-e8c03fd")
        || n.eq_ignore_ascii_case("Arc-DX12-Hung03H-8e56350") || n.eq_ignore_ascii_case("Arc-DX12-Hung03V-66287b2"))
        || src.parent() != dst.parent() || src == dst || previous == packaged
    {
        return false;
    }
    let matches = |file: &Path, digest: &str| {
        fs::File::open(file).ok().and_then(|f| crate::runtimes::hash(f).ok())
            .is_some_and(|h| h.eq_ignore_ascii_case(digest))
    };
    matches(old, previous) && matches(new, packaged)
}

pub fn migrate_core_exe(paths: &mut Paths, beside: Option<&Path>) -> bool {
    // Upgrade a bundled Arc installation without changing custom core paths.
    if let Some(core) = beside.map(|dir| dir.join("AkitoXArcCore.exe"))
        && core.is_file() && paths.larp_exe != core
        && paths.larp_exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case("AkitoXArcCore.exe"))
        && (paths.larp_exe.parent().and_then(Path::file_name)
            .is_some_and(|d| d.eq_ignore_ascii_case("AkitoX-Arc-Local"))
            || option_env!("ARC_PREVIOUS_CORE_SHA256").zip(option_env!("ARC_BUNDLED_CORE_SHA256"))
                .is_some_and(|(old, new)| sibling_upgrade(&paths.larp_exe, &core, old, new)))
    {
        paths.larp_exe = core;
        return true;
    }
    let is_legacy_name = paths
        .larp_exe
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("larp.exe") || n.eq_ignore_ascii_case("vodka.exe"));
    if is_legacy_name && let Some(core) = beside.map(|dir| dir.join("AkitoXArcCore.exe")) {
        paths.larp_exe = core;
        return true;
    }
    if is_legacy_name
        && let Some(parent) = paths.larp_exe.parent()
    {
        let sibling = parent.join("AkitoXArcCore.exe");
        if sibling.is_file() {
            paths.larp_exe = sibling;
            return true;
        }
    }
    if (paths.larp_exe.as_os_str().is_empty() || !paths.larp_exe.is_file())
        && let Some(dir) = beside
    {
        let beside_core = dir.join("AkitoXArcCore.exe");
        if beside_core.is_file() {
            paths.larp_exe = beside_core;
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dlss_int8_defaults_to_off_and_validates_modes() {
        let mut config: Config =
            serde_json::from_str(r#"{"launch": {"dlssPreset": "K"}}"#).unwrap();
        assert_eq!(config.launch.dlss_int8, "off");
        for mode in [
            "off",
            "auto-precision",
            "auto-performance",
            "m-int8",
            "m-perf",
            "l-int8",
            "l-perf",
        ] {
            config.launch.dlss_int8 = mode.into();
            config.validate().unwrap();
        }
        config.launch.dlss_int8 = "unsupported".into();
        assert_eq!(
            config.validate().unwrap_err().to_string(),
            "Choose a supported DLSS INT8 mode"
        );
    }

    #[test]
    fn respects_explicit_rt_off_for_next_play() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("launcher-config-0.8.0.json"),
            r#"{"launch": {"rt": "off"}}"#,
        )
        .unwrap();
        let loaded = Config::load(dir.path()).unwrap();
        assert_eq!(loaded.launch.rt, "off");
        fs::write(dir.path().join("launcher-config-0.8.0.json"), r#"{"launch":{"rt":"unknown"}}"#).unwrap();
        assert_eq!(Config::load(dir.path()).unwrap().launch.rt, "hardware");
    }

    #[test]
    fn migrates_legacy_larp_exe_to_arc_core() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("larp.exe");
        let vodka = dir.path().join("AkitoXArcCore.exe");
        fs::write(&legacy, b"old").unwrap();
        fs::write(&vodka, b"new").unwrap();
        let mut paths = Paths {
            larp_exe: legacy,
            ..Paths::default()
        };
        assert!(migrate_core_exe(&mut paths, None));
        assert_eq!(paths.larp_exe, vodka);
    }

    #[test]
    fn prefer_packaged_arc_core_over_previous_installation() {
        let dir = tempfile::tempdir().unwrap();
        let mut paths = Paths { larp_exe: dir.path().join("old").join("vodka.exe"), ..Default::default() };
        assert!(migrate_core_exe(&mut paths, Some(dir.path())));
        assert_eq!(paths.larp_exe, dir.path().join("AkitoXArcCore.exe"));
        assert!(!migrate_core_exe(&mut paths, Some(dir.path())));
    }

    #[test]
    fn upgrade_bundled_core_preserves_custom_paths() {
        let d = tempfile::tempdir().unwrap();
        let bundled = d.path().join("AkitoXArcCore.exe");
        std::fs::write(&bundled, b"test").unwrap();
        for (folder, migrate) in [("AkitoX-Arc-Local", true), ("custom", false)] {
            let old = d.path().join(folder).join("AkitoXArcCore.exe");
            std::fs::create_dir_all(old.parent().unwrap()).unwrap();
            std::fs::write(&old, b"existing").unwrap();
            let mut p = Paths { larp_exe: old.clone(), ..Default::default() };
            assert_eq!(migrate_core_exe(&mut p, Some(d.path())), migrate);
            assert_eq!(&p.larp_exe, if migrate { &bundled } else { &old });
            assert!(!migrate_core_exe(&mut p, Some(d.path())));
        }
    }

    #[test]
    fn upgrade_checks_both_sibling_binaries() {
        let d = tempfile::tempdir().unwrap();
        let file = |folder: &str, bytes: &[u8]| {
            let dir = d.path().join(folder);
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join("AkitoXArcCore.exe");
            fs::write(&path, bytes).unwrap();
            path
        };
        let a = file("Arc-DX12", b"old");
        let b = file("Arc-DX12-new", b"new");
        let old = crate::runtimes::hash(&b"old"[..]).unwrap();
        let new = crate::runtimes::hash(&b"new"[..]).unwrap();
        assert!(sibling_upgrade(&a, &b, &old, &new));
        assert!(sibling_upgrade(&file("Arc-DX12-Hung02-3221631", b"old"), &b, &old, &new));
        assert!(sibling_upgrade(&file("Arc-DX12-Hung03I-eb4d04f", b"old"), &b, &old, &new));
        assert!(sibling_upgrade(&file("Arc-DX12-Hung03R-3991ab0", b"old"), &b, &old, &new));
        assert!(sibling_upgrade(&file("Arc-DX12-Hung03G-e8c03fd", b"old"), &b, &old, &new));
        assert!(sibling_upgrade(&file("Arc-DX12-Hung03H-8e56350", b"old"), &b, &old, &new));
        assert!(sibling_upgrade(&file("Arc-DX12-Hung03V-66287b2", b"old"), &b, &old, &new));
        assert!(!sibling_upgrade(&file("custom", b"old"), &b, &old, &new));
        assert!(!sibling_upgrade(&a, &file("other/test", b"new"), &old, &new));
        assert!(!sibling_upgrade(&a, &b, "changed", &new));
        assert!(!sibling_upgrade(&a, &b, &old, "changed"));
    }

    #[test]
    fn config_round_trips_paths_launch_and_palette() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::initial(dir.path());
        config.launch.resolution = "2560x1440".into();
        config.launch.card_budget = Some(6144);
        config.theme.preset = "paper".into();
        config
            .theme
            .colors
            .insert("accent".into(), "#333333".into());
        config.save(dir.path()).unwrap();
        assert_eq!(Config::load(dir.path()).unwrap(), config);
        config
            .theme
            .colors
            .insert("accent".into(), "#xyzxyz".into());
        assert!(config.save(dir.path()).is_err());
        assert_eq!(
            Config::load(dir.path()).unwrap().theme.colors["accent"],
            "#333333"
        );
    }
}

#[test]
fn local_080_import_is_read_only_and_supports_clean_071_and_072() {
    // 1. Clean install: no prior configs, defaults valid with no dev paths.
    let clean = tempfile::tempdir().unwrap();
    let fresh = Config::load(clean.path()).unwrap();
    assert_eq!(fresh.launch.console, "series-s");
    assert_eq!(fresh.launch.graphics_api, "dx12");
    assert_eq!(fresh.launch.rt, "hardware");
    assert!(!fresh.launch.async_compute);
    assert!(!fresh.launch.perf_overlay);

    // 2. Read-only upgrade from 0.7.1 (launcher-config.json).
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path();
    let old71 = base.join("launcher-config.json");
    let mut cfg71 = Config::initial(base);
    cfg71.launch.perf_overlay = true;
    cfg71.paths.data_dir = base.join("saves-71");
    cfg71.paths.cache_dir = base.join("cache-71");
    let bytes71 = serde_json::to_vec(&cfg71).unwrap();
    std::fs::write(&old71, &bytes71).unwrap();
    let loaded71 = Config::load(base).unwrap();
    assert_eq!(loaded71.paths.cache_dir, cfg71.paths.cache_dir);
    assert_eq!(loaded71.paths.data_dir, cfg71.paths.data_dir);
    assert!(!loaded71.launch.perf_overlay);
    assert!(!base.join("launcher-config-0.8.0.json").exists());

    // 3. Read-only upgrade prefers 0.7.2 over 0.7.1 and leaves both untouched.
    let old72 = base.join("launcher-config-0.7.2.json");
    let mut cfg72 = Config::initial(base);
    cfg72.launch.perf_overlay = true;
    cfg72.paths.data_dir = base.join("saves-72");
    cfg72.paths.cache_dir = base.join("cache-72");
    let bytes72 = serde_json::to_vec(&cfg72).unwrap();
    std::fs::write(&old72, &bytes72).unwrap();
    let loaded72 = Config::load(base).unwrap();
    assert_eq!(loaded72.paths.cache_dir, cfg72.paths.cache_dir);
    assert_eq!(loaded72.paths.data_dir, cfg72.paths.data_dir);
    assert!(!loaded72.launch.perf_overlay);
    assert!(!base.join("launcher-config-0.8.0.json").exists());
    loaded72.save(base).unwrap();
    assert!(base.join("launcher-config-0.8.0.json").is_file());
    assert_eq!(std::fs::read(&old71).unwrap(), bytes71);
    assert_eq!(std::fs::read(&old72).unwrap(), bytes72);
}
