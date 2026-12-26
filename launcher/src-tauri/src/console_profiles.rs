//! Local BM3 console profiles. The engine only ever sees the two Xbox identifiers.
//! Preset provenance and the B580-specific substitutions are in scripts/bm3/README.md.
use crate::{
    config::{self, Config},
    settings::{self, Values},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Profile {
    #[serde(rename = "series-s")]
    S,
    #[serde(rename = "series-x")]
    X,
    #[serde(rename = "ps5-pro")]
    Pro,
}

impl Profile {
    pub fn name(self) -> &'static str {
        match self {
            Self::S => "series-s",
            Self::X => "series-x",
            Self::Pro => "ps5-pro",
        }
    }
}

pub fn active(cfg: &Config) -> Profile {
    if cfg.launch.console == "series-s" {
        Profile::S
    } else if cfg.launch.console_pro {
        Profile::Pro
    } else {
        Profile::X
    }
}

/// The default recommendation is restricted to the integrated B580 DX12 build.
/// The original Series S run is the reference, so auto leaves its timer intact.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GameStep {
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "original")]
    Original,
    #[serde(rename = "100ms")]
    Ms100,
    #[serde(rename = "battlemage")]
    Battlemage,
}

impl GameStep {
    pub fn environment(self, profile: Profile, b580: bool) -> Option<&'static str> {
        match self {
            Self::Auto if b580 && profile != Profile::S => Some("100"),
            Self::Original => Some("off"),
            Self::Ms100 => Some("100"),
            Self::Auto | Self::Battlemage => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Detail {
    series_x: Values,
    pro: Values,
    pro_lod: Values,
}

#[derive(Deserialize, Serialize, Clone)]
struct Slot {
    #[serde(default)]
    step: GameStep,
    picture: Values,
    resolution: String,
}

#[derive(Serialize)]
pub struct Selection {
    pub config: Config,
    pub values: Values,
}

type Library = BTreeMap<PathBuf, BTreeMap<String, Slot>>;

fn catalog(id: Profile) -> Result<Slot> {
    #[derive(Deserialize)]
    struct Baseline {
        picture: Values,
    }
    let Baseline { mut picture } = serde_json::from_str(include_str!("../../src/battlemage.json"))?;
    let d: Detail = serde_json::from_str(include_str!("../../src/console-details.json"))?;
    if id != Profile::S {
        picture.extend(d.series_x);
    }
    if id == Profile::Pro {
        picture.extend(d.pro);
        picture.extend(d.pro_lod);
    }
    Ok(Slot {
        step: GameStep::Auto,
        picture,
        resolution: "1920x1080".into(),
    })
}

// Keyboard, paths, controllers, game data, API and other non-picture settings stay global.
// The menu can modify a profile via F10. Read the live file before switching away.
fn managed(key: &str) -> bool {
    !matches!(
        key,
        "texture_quality"
            | "async_compute_enabled"
            | "graphics_quality_preset"
            | "desired_fps"
            | "sharpen_intensity"
            | "first_person"
            | "gamma"
            | "sync_interval"
    ) && settings::SETTINGS
        .iter()
        .any(|d| d.key == key && !d.at_launch() && !d.ini_only())
}

pub fn switch(base: &Path, mut cfg: Config, target: Profile, reset: bool) -> Result<Selection> {
    ensure!(
        crate::battlemage::integrated()
            && cfg.launch.graphics_api == "dx12"
            && !cfg.launch.legacy_dx12,
        "Selecione o DX12 integrado para usar os perfis BM3."
    );
    let dir = config::data_dir(&cfg.paths.data_dir)?;
    fs::create_dir_all(&dir).context("Falha ao criar a pasta dos perfis")?;
    let key = fs::canonicalize(&dir)?;
    let file = settings::path(&dir);
    let before = settings::read_optional(&file)?;
    let current = settings::parse(&before);
    let source = active(&cfg);
    if source == target && !reset {
        return Ok(Selection {
            config: cfg,
            values: current,
        });
    }
    let profiles = base.join("console-profiles.json");
    let mut library: Library = if profiles.exists() {
        serde_json::from_slice(&fs::read(&profiles)?).context("Perfis BM3 inválidos")?
    } else {
        Library::default()
    };
    let slots = library.entry(key).or_default();
    let previous = Slot {
        step: cfg.launch.game_step,
        picture: current.into_iter().filter(|(k, _)| managed(k)).collect(),
        resolution: cfg.launch.resolution.clone(),
    };
    slots.insert(source.name().to_owned(), previous.clone());
    let mut slot = match slots.get(target.name()).filter(|_| !reset) {
        Some(s) => s.clone(),
        None => catalog(target)?,
    };
    ensure!(
        slot.picture.keys().all(|k| managed(k)),
        "Perfil contém uma opção desconhecida."
    );
    ensure!(
        target != Profile::S
            || !slot
                .picture
                .get("upscaler_mode")
                .is_some_and(|v| v == "native"),
        "A resolução nativa requer Series X."
    );
    cfg.launch.console = if target == Profile::S {
        "series-s"
    } else {
        "series-x"
    }
    .into();
    cfg.launch.console_pro = target == Profile::Pro;
    cfg.launch.game_step = slot.step;
    cfg.launch.resolution.clone_from(&slot.resolution);
    cfg.launch.rt = "hardware".into();
    cfg.launch.async_compute = false;
    cfg.validate()?;
    // Remove any generation setting inherited from other presets. Storing "off"
    // also makes an older profile without an explicit choice unambiguous.
    slot.picture.insert("frame_generation".into(), "off".into());
    let mut patch = slot.picture.clone();
    for k in previous.picture.keys() {
        patch
            .entry(k.clone())
            .or_insert_with(|| settings::DEFAULT.into());
    }
    let after = settings::rewrite(&before, &patch)?;
    let values = settings::parse(&after);
    ensure!(
        slot.picture.iter().all(|(k, v)| values.get(k) == Some(v)),
        "Falha ao validar os valores gravados do perfil."
    );
    slots.insert(target.name().to_owned(), slot);
    // Fail before changing the active profile if the bank cannot be written.
    settings::atomic_write(&profiles, &serde_json::to_vec_pretty(&library)?)?;
    if before != after {
        settings::atomic_write(&file, after.as_bytes())?;
    }
    if let Err(err) = cfg.save(base) {
        if before != after {
            settings::atomic_write(&file, before.as_bytes())
                .context("Falha ao restaurar a configuração ativa")?;
        }
        return Err(err);
    }
    Ok(Selection {
        config: cfg,
        values,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(dir: &Path) -> Config {
        let mut cfg = Config::default();
        cfg.paths.data_dir = dir.join("world");
        cfg.launch.async_compute = false;
        cfg.launch.resolution = "1920x1080".into();
        cfg
    }

    #[test]
    fn bm3_catalog_matches_bm2_and_pro_fields_are_supported() {
        let s = catalog(Profile::S).unwrap();
        assert_eq!(s.picture.len(), 39);
        assert_eq!(s.picture["tree_quality"], "low");
        let x = catalog(Profile::X).unwrap();
        let pro = catalog(Profile::Pro).unwrap();
        assert_eq!(x.picture["grass_lod"], "0.75");
        assert_eq!(pro.picture["bvh_quality"], "ultra");
        assert_eq!(pro.picture["lod_scale"], "1.5");
        for slot in [s, x, pro] {
            assert_eq!(slot.picture["frame_generation"], "off");
            assert_eq!(slot.picture["global_illumination_quality"], "high");
            assert!(!slot.picture.contains_key("texture_quality"));
            assert!(!slot.picture.contains_key("async_compute_enabled"));
            let output = settings::rewrite("", &slot.picture).unwrap();
            assert_eq!(settings::parse(&output), slot.picture);
        }
    }

    #[test]
    fn bm3_round_trip_restart_f10_and_reset() {
        if !crate::battlemage::integrated() {
            return;
        }
        let base = tempfile::tempdir().unwrap();
        let d = base.path();
        let cfg = fixture(d);
        let data = cfg.paths.data_dir.clone();
        settings::save(&data, &catalog(Profile::S).unwrap().picture).unwrap();
        let original = settings::load(&data).unwrap();
        let path = settings::path(&data);
        let mut s = fs::read_to_string(&path).unwrap();
        s.push_str("\r\n; custom\r\n[controls]\r\nspecial = keep\r\n");
        fs::write(&path, s).unwrap();
        let mut x = switch(d, cfg, Profile::X, false).unwrap();
        x.config.launch.resolution = "2560x1440".into();
        let mut pro = switch(d, x.config, Profile::Pro, false).unwrap();
        assert_eq!(pro.config.launch.console, "series-x");
        assert_eq!(active(&pro.config), Profile::Pro);
        assert_eq!(pro.values["vehicle_max_texture_quality"], "ultra");
        pro.config.launch.resolution = "3840x2160".into();
        pro.config.save(d).unwrap();
        let ini = fs::read_to_string(&path)
            .unwrap()
            .replace(
                "vehicle_max_texture_quality = ultra",
                "vehicle_texture_limit = medium",
            )
            .replace("lod_scale = 1.5", "object_detail_distance = 2");
        fs::write(&path, ini).unwrap();
        let cfg = Config::load(d).unwrap();
        assert_eq!(active(&cfg), Profile::Pro);
        let s = switch(d, cfg, Profile::S, false).unwrap();
        assert_eq!(s.values, original);
        assert_eq!(s.config.launch.resolution, "1920x1080");
        let x = switch(d, s.config, Profile::X, false).unwrap();
        assert_eq!(x.config.launch.resolution, "2560x1440");
        assert!(!x.values.contains_key("bvh_quality"));
        let pro = switch(d, x.config, Profile::Pro, false).unwrap();
        assert_eq!(pro.config.launch.resolution, "3840x2160");
        assert_eq!(pro.values["vehicle_max_texture_quality"], "medium");
        assert_eq!(pro.values["lod_scale"], "2");
        let clean = switch(d, pro.config, Profile::Pro, true).unwrap();
        assert_eq!(clean.values, catalog(Profile::Pro).unwrap().picture);
        let ini = fs::read_to_string(&path).unwrap();
        assert!(ini.contains("special = keep") && ini.contains("; custom"));
        assert_eq!(ini.matches("vehicle_max_texture_quality").count(), 1);
        assert!(!ini.contains("vehicle_texture_limit"));
    }

    #[test]
    fn bm3_native_matrix_play_warm_and_cache() {
        use crate::{battlemage::native, process::Kind};
        let Some(package) = std::env::var_os("ARC_BM_PROOF") else {
            return;
        };
        let package = PathBuf::from(package);
        let mut cfg: Config =
            serde_json::from_slice(&fs::read(package.join("perfil.json")).unwrap()).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        cfg.paths.data_dir = tmp.path().join("world");
        let mut checks = Vec::new();
        for profile in [Profile::S, Profile::X, Profile::Pro] {
            let selection = switch(tmp.path(), cfg, profile, true).unwrap();
            cfg = selection.config;
            let console = if profile == Profile::S {
                "series-s"
            } else {
                "series-x"
            };
            assert_eq!(selection.values, catalog(profile).unwrap().picture);
            for screen in ["1920x1080", "2560x1440", "3840x2160"] {
                cfg.launch.resolution = screen.into();
                cfg.validate().unwrap();
                let play = native(&cfg, &package, Kind::Play).unwrap();
                let warm = native(&cfg, &package, Kind::Shaders).unwrap();
                let args = play
                    .get_args()
                    .map(|a| a.to_str().unwrap())
                    .collect::<Vec<_>>();
                assert!(args.windows(2).any(|a| a == ["--console", console]));
                assert!(!args.contains(&"ps5-pro"));
                assert_eq!(play.get_program(), warm.get_program());
                assert_eq!(warm.get_args().collect::<Vec<_>>(), ["warm"]);
                let env = |cmd: &std::process::Command| -> Values {
                    cmd.get_envs()
                        .filter_map(|(k, v)| Some((k.to_str()?.into(), v?.to_str()?.into())))
                        .collect()
                };
                let (p, w) = (env(&play), env(&warm));
                for k in [
                    "LARP_RESOLUTION",
                    "LARP_SHADER_REPLACE",
                    "LARP_PIPELINE_CACHE_DIR",
                    "AKITO_BM_READ_ONLY",
                    "LARP_CONTROLS_INI",
                    "LARP_CACHE_DIR",
                    "LARP_DATA_DIR",
                ] {
                    assert_eq!(p[k], w[k]);
                }
                assert_eq!(p["LARP_RESOLUTION"], screen);
                assert!(!w.contains_key("LARP_MAX_STEP_MS"));
                let b580 = crate::hardware::detect().is_b580();
                let expected = if b580 && profile != Profile::S {
                    Some("100")
                } else {
                    None
                };
                assert_eq!(p.get("LARP_MAX_STEP_MS").map(String::as_str), expected);
                assert!(!p["LARP_SHADER_REPLACE"].contains('/'));
                assert!(p["LARP_CACHE_DIR"].ends_with("bm2-dx12"));
                assert_ne!(p["LARP_CACHE_DIR"], p["AKITO_BM_READ_ONLY"]);
                checks.push(serde_json::json!({"profile":profile,"console":console,
                    "output":screen, "shaderPathNormalized":true, "sameCache":true, "step":expected, "b580":b580,
                    "picture":selection.values}));
            }
        }
        assert_eq!(checks.len(), 9);
        if let Some(out) = std::env::var_os("BM3_EVIDENCE") {
            fs::write(
                PathBuf::from(out).join("native-matrix.json"),
                serde_json::to_vec_pretty(&checks).unwrap(),
            )
            .unwrap();
        }
    }

    #[test]
    fn bm3_rejects_profile_conflict_and_rolls_back_ini() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        let mut cfg = fixture(d);
        cfg.launch.console_pro = true;
        assert!(cfg.validate().is_err());
        cfg.launch.console_pro = false;
        let ini = settings::path(&cfg.paths.data_dir);
        settings::save(&cfg.paths.data_dir, &catalog(Profile::S).unwrap().picture).unwrap();
        let old = fs::read(&ini).unwrap();
        fs::create_dir(d.join("launcher-config-0.8.0.json")).unwrap();
        assert!(switch(d, cfg, Profile::Pro, false).is_err());
        assert_eq!(fs::read(&ini).unwrap(), old);
    }

    #[test]
    fn bm3_b580_recommendation_is_scoped_and_reversible() {
        use GameStep::*;
        for p in [Profile::S, Profile::X, Profile::Pro] {
            assert_eq!(Auto.environment(p, false), None);
            assert_eq!(
                Auto.environment(p, true),
                if p == Profile::S { None } else { Some("100") }
            );
            assert_eq!(Original.environment(p, true), Some("off"));
            assert_eq!(Ms100.environment(p, true), Some("100"));
            assert_eq!(Battlemage.environment(p, true), None);
        }
        assert!(serde_json::from_str::<GameStep>(r#""bad""#).is_err());
        let old: Slot =
            serde_json::from_str(r#"{"picture": {}, "resolution": "1920x1080"}"#).unwrap();
        assert_eq!(old.step, Auto);
    }

    #[test]
    fn bm3_step_is_saved_per_profile_and_reset_selects_auto() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        let s = switch(d, fixture(d), Profile::S, true).unwrap();
        let mut x = switch(d, s.config, Profile::X, false).unwrap();
        x.config.launch.game_step = GameStep::Original;
        let pro = switch(d, x.config, Profile::Pro, false).unwrap();
        assert_eq!(pro.config.launch.game_step, GameStep::Auto);
        let s = switch(d, pro.config, Profile::S, false).unwrap();
        assert_eq!(s.config.launch.game_step, GameStep::Auto);
        let x = switch(d, s.config, Profile::X, false).unwrap();
        assert_eq!(x.config.launch.game_step, GameStep::Original);
        assert_eq!(
            Config::load(d).unwrap().launch.game_step,
            GameStep::Original
        );
        let reset = switch(d, x.config, Profile::X, true).unwrap();
        assert_eq!(reset.config.launch.game_step, GameStep::Auto);
        assert_eq!(reset.values, catalog(Profile::X).unwrap().picture);
    }

    #[test]
    fn bm3_invalid_bank_does_not_change_ini() {
        let base = tempfile::tempdir().unwrap();
        let cfg = fixture(base.path());
        let data = cfg.paths.data_dir.clone();
        settings::save(&data, &catalog(Profile::S).unwrap().picture).unwrap();
        let orig = fs::read(settings::path(&data)).unwrap();
        fs::write(base.path().join("console-profiles.json"), b"broken").unwrap();
        assert!(switch(base.path(), cfg, Profile::Pro, false).is_err());
        assert_eq!(fs::read(settings::path(&data)).unwrap(), orig);
    }
}
