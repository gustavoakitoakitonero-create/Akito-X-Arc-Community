//! Local diagnostic packages. Pair at build time and verify again before Play.
use crate::{config::Config, settings::Values};
use anyhow::{ensure, Result};
use std::{fs, path::Path, process::Command, time::{SystemTime, UNIX_EPOCH}};

pub const LABEL: &str = env!("ARC_QA_LABEL");
const CORE: &str = env!("ARC_QA_CORE");
const DIRECT: &str = include_str!("qa_profile.json");

pub fn verify(exe: &Path) -> Result<()> {
    let actual = crate::runtimes::hash(fs::File::open(exe)?)?;
    ensure!(CORE.eq_ignore_ascii_case(&actual),
        "Núcleo incompatível com {LABEL}. Abra o atalho do pacote de teste correspondente.");
    ensure!(!std::env::args_os().skip(1).any(|s| s=="--arc-empty-tlas"),
        "Use o seletor de RT no launcher de teste.");
    Ok(())
}

// Preserve the options the player can change. Use the reference environment for
// the unexposed scheduling, resource lifetime and bounded visibility probes.
fn base_environment(child: &mut Command, shaders: bool) -> Result<()> {
    let env: Values = serde_json::from_str(DIRECT)?;
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().to_ascii_uppercase().starts_with("LARP_")
            && !child.get_envs().any(|(k,_)| k.eq_ignore_ascii_case(&name))
        {
            child.env_remove(name);
        }
    }
    if shaders {
        // Preparation has no console or picture settings. Match the adapter's
        // translation and device flags without starting any gameplay probes.
        for key in ["LARP_ARC_LDS_FENCE", "LARP_D3D12_DRED", "LARP_ARC_LIST_BUDGET", "LARP_PIPELINE_WORKERS"] {
            child.env(key, env.get(key).ok_or_else(|| anyhow::anyhow!("Missing QA setting {key}"))?);
        }
    } else {
        child.envs(env);
    }
    Ok(())
}

pub fn shader_profile(child: &mut Command) -> Result<()> {
    base_environment(child, true)
}

const VISUAL: &str = include_str!("../../src/visual.json");

pub fn visual_picture() -> Result<Values> {
    let spec: serde_json::Value = serde_json::from_str(VISUAL)?;
    Ok(serde_json::from_value(spec["picture"].clone())?)
}

fn visual_history(cfg: &Config, picture: &Values) -> Result<bool> {
    let spec: serde_json::Value = serde_json::from_str(VISUAL)?;
    let launch = serde_json::to_value(&cfg.launch)?;
    Ok(spec["launch"].as_object().unwrap().iter().all(|(k, v)| launch[k] == *v)
        && visual_picture()?.iter().all(|(k, v)| {
            k == "frame_warp" || picture.get(k).map_or(v == "default", |actual| actual == v)
        }))
}

#[test]
fn dx11_visual_profile_round_trip() {
    let spec: serde_json::Value = serde_json::from_str(VISUAL).unwrap();
    let mut cfg = Config::default();
    let mut launch = serde_json::to_value(&cfg.launch).unwrap();
    launch.as_object_mut().unwrap().extend(spec["launch"].as_object().unwrap().clone());
    cfg.launch = serde_json::from_value(launch).unwrap();
    let path = std::env::temp_dir().join(format!("arc-visual-test-{}-{}", std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    let file = crate::settings::path(&path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    for initial in ["", "[picture]\nframe_warp = on\nframe_generation = 2x\ndraw_scale = 2\n; preserve\n[untested]\nlod_scale = 4\n"] {
        fs::write(&file, initial).unwrap();
        let patch = visual_picture().unwrap();
        let picture = crate::settings::save(&path, &patch).unwrap();
        assert_eq!(picture, crate::settings::load(&path).unwrap());
        assert!(visual_history(&cfg, &picture).unwrap(), "{picture:?}");
        let saved = fs::read_to_string(&file).unwrap();
        assert!(saved.contains("frame_warp = off") && !saved.contains("frame_warp = on"));
        if !initial.is_empty() { assert!(saved.contains("; preserve")); }
        cfg.launch.graphics_api = "vulkan".into();
        assert!(!visual_history(&cfg, &picture).unwrap());
        cfg.launch.graphics_api = "dx12".into();
        let mut other = picture;
        other.insert("frame_generation".into(), "2x".into());
        assert!(!visual_history(&cfg, &other).unwrap());
    }
    fs::remove_file(file).unwrap();
    fs::remove_dir(path.join("7952987A")).unwrap();
    fs::remove_dir(path).unwrap();
}

pub fn profile(child: &mut Command, cfg: &Config, picture: &Values) -> Result<()> {
    base_environment(child, false)?;
    if visual_history(cfg, picture)? {
        child.env("LARP_ARC_VISUAL_HISTORY", "1");
    }
    if variant_b() {
        order_cull(child, true);
    }
    let experiment=Experiment::parse(std::env::args_os().skip(1));
    ensure!(!(experiment.progress || experiment.resolve) || cfg.launch.graphics_api=="dx12",
        "Use DirectX 12 para observar o progresso das listas gráficas.");
    experiment.apply(child,&cfg.paths.larp_exe,variant_b())?;
    visual_trial(child, cfg, picture, std::env::args_os().skip(1))?;
    experiment.vk_trial(child, cfg.launch.async_compute, picture, variant_b() || depth_trial())?;
    if std::env::args_os().skip(1).any(|s| s=="--arc-benchmark") {
        experiment.passive_profile(picture)?;
        let base = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default());
        ensure!(base.is_absolute() && base.starts_with("C:/"), "O teste requer armazenamento local em C.");
        let session = base.join("AkitoX-Arc").join("qa9").join("bench")
            .join(format!("{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis()));
        fs::create_dir_all(session.parent().unwrap())?;
        fs::create_dir(&session)?;
        child.env("LARP_ARC_BENCH_DIR", session);
    }
    if experiment.scan {
        ensure!(cfg.launch.console=="series-s" && cfg.launch.resolution=="1920x1080"
            && matches!(cfg.launch.graphics_api.as_str(), "vulkan" | "dx12"),
            "A coleta da ponte requer Series S em Full HD.");
        let base = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default());
        ensure!(base.is_absolute() && base.starts_with("C:/"), "A coleta da ponte requer armazenamento local em C.");
        let session = base.join("AkitoX-Arc").join("qa9").join("bridge")
            .join(format!("{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis()));
        fs::create_dir_all(session.parent().unwrap())?;
        fs::create_dir(&session)?;
        let captures = session.join("captures");
        fs::create_dir(&captures)?;
        child.env("LARP_CAPTURE", captures);
    }
    if depth_trial() {
        ensure!(cfg.launch.graphics_api.eq_ignore_ascii_case("dx12"), "O ensaio D32 requer DirectX 12.");
        ensure!(!variant_b() && !experiment.shared && !experiment.without_dred && !experiment.shadow_sync && !experiment.window
                && !experiment.diag && !experiment.with_dred && !experiment.d3d_debug && !cfg.launch.async_compute
                && !picture.get("frame_generation").is_some_and(|v| v != "off" && v != "default"),
                "O ensaio D32 requer o perfil de diagnóstico A isolado.");
        child.env("LARP_ARC_D16_TEST","1");
    }
    if picture.get("frame_rate").map(String::as_str)==Some("60") {
        child.env("LARP_FRAME_RATE","60");
    }
    if picture.get("upscaler").map(String::as_str)==Some("xess")
        && matches!(cfg.launch.console.as_str(), "series-s" | "series-x") {
        if let Some(scale) = match picture.get("upscaler_mode").map(String::as_str) {
            Some("quality") => Some("0.6666667"),
            Some("balanced") => Some("0.58"),
            Some("performance") => Some("0.5"),
            Some("ultra quality" | "ultra_quality") => Some("0.77"),
            Some("ultra performance" | "ultra_performance") => Some("0.3333333"),
            Some("native") => Some("1.0"),
            _ => None,
        } {
            child.env("LARP_UPSCALER","xess").env("LARP_UPSCALER_SCALE",scale);
            let fg_fsr = picture.get("frame_generation").is_some_and(|v| v != "off" && v != "default")
                && picture.get("frame_generator").map(String::as_str) == Some("fsr");
            if !fg_fsr {
                child.env_remove("LARP_FSR_PATH");
            }
        }
    }
    if let Some(fg_mode) = picture.get("frame_generation").map(String::as_str)
        && matches!(fg_mode, "2x" | "3x" | "4x")
    {
        let provider = picture
            .get("frame_generator")
            .map(String::as_str)
            .filter(|g| matches!(*g, "xess" | "fsr" | "dlss"))
            .unwrap_or("xess");
        child
            .env("LARP_FRAME_GENERATION", fg_mode)
            .env("LARP_FRAME_GENERATOR", provider);
        if provider == "xess" {
            child.env("LARP_XESS_FG", fg_mode.trim_end_matches('x'));
        } else if provider == "fsr" {
            if let Some(dir) = cfg.paths.larp_exe.parent() {
                let fsr_dir = dir.join("fsr");
                if fsr_dir.is_dir() {
                    child.env("LARP_FSR_PATH", fsr_dir);
                }
            }
        }
    }
    let root = cfg.paths.data_dir.parent().ok_or_else(||anyhow::anyhow!("Pasta de dados inválida"))?;
    if experiment.diag || experiment.with_dred {
        let captures = root.join("capturas").join(format!("{}-{}",SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),std::process::id()));
        fs::create_dir_all(&captures)?;
        child.env("LARP_CAPTURE", captures);
    }
    Ok(())
}

// These switches are for the isolated native QA run only. The same
// optional sweep may be used on both sides of a comparison.
fn visual_trial(
    child: &mut Command,
    cfg: &Config,
    picture: &Values,
    args: impl IntoIterator<Item = std::ffi::OsString>,
) -> Result<()> {
    let mut setting = None;
    let mut lab = false;
    let mut conflict = false;
    for arg in args {
        let name = match arg.to_str() {
            Some("--arc-visual-lab") => { lab = true; continue; }
            Some("--arc-bridge-args") => continue,
            Some("--arc-float3") => "LARP_ARC_FLOAT3_BYTES",
            Some("--arc-sync-drain") => "LARP_ARC_FLIGHT_LISTS",
            Some("--arc-no-direct-reuse") => "LARP_ARC_DIRECT_REUSE",
            Some("--arc-wait-pipelines") => "LARP_WAIT_PIPELINES",
            Some("--arc-no-window-visibility") => "LARP_ARC_WINDOW_VISIBILITY",
            Some(flag) if flag.starts_with("--arc-") => { conflict = true; continue; }
            _ => continue,
        };
        ensure!(setting.replace(name).is_none(), "Selecione só uma alteração por partida.");
    }
    if let Some(name) = setting {
        ensure!((lab || crate::battlemage::paired()) && !conflict && cfg.launch.graphics_api == "dx12"
            && !cfg.launch.async_compute && cfg.launch.rt == "hardware"
            && picture.get("frame_generation").is_some_and(|v| v == "off")
            && child.get_envs().any(|(k,v)| k == "LARP_ARC_LIST_BUDGET" && v.is_some_and(|s| s == "512")),
            "Use o laboratório DX12 com RT hardware, orçamento 512 e FG e Async Compute desligados.");
        // One is a post-submit watermark. Each submitted batch must retire
        // before the host can proceed. It does not split a batch into lists.
        child.env(name, match name {
            "LARP_ARC_DIRECT_REUSE" | "LARP_ARC_WINDOW_VISIBILITY" => "0",
            _ => "1",
        });
    }
    Ok(())
}

#[test]
fn dx11_visual_one_variable() {
    let mut cfg = Config::default();
    cfg.launch.graphics_api = "dx12".into();
    cfg.launch.rt = "hardware".into();
    cfg.launch.async_compute = false;
    let mut picture = visual_picture().unwrap();
    let run = |cfg: &Config, pic: &Values, args: &[&str]| -> Result<Values> {
        let mut child = Command::new("dry-run");
        base_environment(&mut child, false)?;
        visual_trial(&mut child, cfg, pic, args.iter().map(std::ffi::OsString::from))?;
        Ok(child.get_envs().filter_map(|(k,v)| Some((k.to_str()?.into(),v?.to_str()?.into()))).collect())
    };
    let base = run(&cfg, &picture, &["--arc-visual-lab"]).unwrap();
    for (flag, name) in [("--arc-float3", "LARP_ARC_FLOAT3_BYTES"), ("--arc-sync-drain", "LARP_ARC_FLIGHT_LISTS")] {
        let flags = ["--arc-visual-lab", "--arc-bridge-args", flag];
        let mut trial = run(&cfg, &picture, &flags).unwrap();
        assert_eq!(trial.remove(name).as_deref(), Some("1"));
        assert_eq!(trial, base);
        assert_eq!(run(&cfg,&picture,&[flag]).is_ok(),crate::battlemage::paired());
        assert!(run(&cfg,&picture,&["--arc-visual-lab",flag,"--arc-vk-async"]).is_err());
        cfg.launch.graphics_api = "vulkan".into();
        assert!(run(&cfg, &picture, &flags).is_err());
        cfg.launch.graphics_api = "dx12".into();
    }
    assert!(run(&cfg,&picture,&["--arc-visual-lab","--arc-float3","--arc-sync-drain"]).is_err());
    for (flag, key, expected) in [
        ("--arc-no-direct-reuse","LARP_ARC_DIRECT_REUSE","0"),
        ("--arc-no-window-visibility","LARP_ARC_WINDOW_VISIBILITY","0"),
        ("--arc-wait-pipelines","LARP_WAIT_PIPELINES","1"),
    ] {
        let mut expected_env = base.clone();
        assert_ne!(expected_env.insert(key.into(),expected.into()).as_deref(),Some(expected));
        assert_eq!(run(&cfg,&picture,&["--arc-visual-lab",flag]).unwrap(),expected_env);
        assert!(run(&cfg,&picture,&["--arc-visual-lab",flag,"--arc-float3"]).is_err());
    }
    picture.insert("frame_generation".into(),"2x".into());
    assert!(run(&cfg,&picture,&["--arc-visual-lab","--arc-float3"]).is_err());
}

pub fn variant_b() -> bool {
    std::env::args_os().skip(1).any(|arg| arg == "--arc-order-cull")
}
fn order_cull(child:&mut Command,enabled:bool) {
    if enabled {child.env("LARP_ARC_ORDER_CULL","chain-v1");}
    else {child.env_remove("LARP_ARC_ORDER_CULL");}
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cull_order_is_the_only_difference() {
        for flag in [true,false] {
            let mut c=Command::new("dry-run");
            c.env("LARP_RT","off").env("LARP_ARC_ORDER_CULL","stale");
            order_cull(&mut c,flag);
            let v:Values=c.get_envs().filter_map(|(k,v)|Some((k.to_str()?.into(),v?.to_str()?.into()))).collect();
            assert_eq!(v["LARP_RT"],"off");
            assert_eq!(v.get("LARP_ARC_ORDER_CULL").map(String::as_str),flag.then_some("chain-v1"));
        }
    }
    #[test]
    fn refuses_a_different_core() {
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("AkitoXArcCore.exe");
        fs::write(&exe, b"another core").unwrap();
        assert!(verify(&exe).unwrap_err().to_string().contains("incompatível"));
    }
    #[test]
    fn reference_cannot_change_rt_or_frame_generation() {
        let d = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.paths.data_dir = d.path().join("data");
        let picture = Values::from([("upscaler".into(),"off".into()),("frame_rate".into(),"30".into())]);
        let mut child=Command::new("dry-run");
        child.env("LARP_RT","hardware");
        profile(&mut child,&cfg,&picture).unwrap();
        let v: Values=child.get_envs().filter_map(|(k,v)|Some((k.to_str()?.into(),v?.to_str()?.into()))).collect();
        assert_eq!(v["LARP_RT"],"hardware");
        assert_eq!(v["LARP_ARC_LIST_BUDGET"],"512");
        assert_eq!(v["LARP_ARC_MESH_UNITS"],"8");
        assert_eq!(v["LARP_D3D12_DRED"],"0");
        assert_eq!(v["LARP_WAIT_PIPELINES"],"0");
        assert_eq!(v["LARP_KEEP_GRAPHICS_PIPELINES"],"drawn-quads");
        for key in ["LARP_FRAME_RATE","LARP_UPSCALER","LARP_UPSCALER_SCALE","LARP_FRAME_GENERATION","LARP_XESS_FG","LARP_MFG_UNLOCKER"] {
            assert!(!v.contains_key(key),"{key}");
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Experiment { shared: bool, without_dred: bool, with_dred: bool, d3d_debug: bool, diag: bool, shadow_sync: bool, window: bool, vk768: bool, no_hvv: bool, workers: Option<&'static str>, producers: bool, split_helpers: bool, async_trial: bool, ray_trial: bool, submit_times: bool, wake: bool, timed768: bool, rebind: bool, early_mesh: bool, observe: bool, scan: bool, scan_args: bool, resolve: bool, progress: bool, conflict: bool }
// Only forward observation keys after an explicit opt-in. Never let the
// normal profile inherit a debugging setting from the parent process.
fn observe_keys(child: &mut Command, raw: &str) -> Result<()> {
    let keys = raw.trim().split(',').collect::<Vec<_>>();
    ensure!((1..=256).contains(&keys.len()) && keys.iter().all(|s|
        s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())),
        "Informe entre 1 e 256 chaves de pipeline de 32 dígitos hexadecimais.");
    child.env("LARP_ARC_OBSERVE_PSO", raw.trim().to_ascii_lowercase());
    Ok(())
}

impl Experiment {
    fn parse<I:IntoIterator<Item=std::ffi::OsString>>(args:I)->Self {
        let mut x=Self::default();
        for arg in args {
            if arg=="--arc-allocator-shared" {x.shared=true;}
            if arg=="--arc-dred-off" {x.without_dred=true;}
            if arg=="--arc-dred-on" {x.with_dred=true;}
            if arg=="--arc-d3d-debug" {x.d3d_debug=true;}
            if arg=="--arc-list-progress" {
                x.conflict |= x.progress;
                x.progress=true;
            }
            if arg=="--arc-bridge-scan" || arg=="--arc-bridge-args" || arg=="--arc-bridge-resolve" {
                x.conflict |= x.scan;
                x.scan=true;
                x.scan_args=arg=="--arc-bridge-args";
                x.resolve=arg=="--arc-bridge-resolve";
            }
            if arg=="--arc-vk-observe-pso" {x.observe=true;}
            if arg=="--arc-vk-early-mesh" {x.early_mesh=true;}
            if arg=="--arc-vk-rebind" {x.rebind=true;}
            if arg=="--arc-vk-wake" {x.wake=true;}
            if arg=="--arc-vk-time-768" {x.timed768=true;}
            if arg=="--arc-vk-submit-times" {x.submit_times=true;}
            if arg=="--arc-vk-separate-uploads" {x.split_helpers=true;}
            if arg=="--arc-vk-ray-translated" {x.ray_trial=true;}
            if arg=="--arc-vk-async" {x.async_trial=true;}
            if arg=="--arc-vk-producers" {x.producers=true;}
            if let Some(value)=arg.to_str().and_then(|s|s.strip_prefix("--arc-vk-workers=")) {
                let name=["642","662","664","666","auto"].into_iter().find(|v|*v==value);
                x.conflict |= name.is_none() || x.workers.is_some();
                x.workers=name;
            }
            if arg=="--arc-vk-budget-768" {x.vk768=true;}
            if arg=="--arc-vk-no-upload-hvv" {x.no_hvv=true;}
            if arg=="--arc-diag" {x.diag=true; x.with_dred=true;}
            if arg=="--arc-window-visibility" {x.window=true;}
            if arg=="--arc-shadow-sync" {x.shadow_sync=true;}
        }
        x
    }
    // Opt-in, one variable per run. Require the actual isolated Play command:
    // a stale CLI switch must never raise DX12's known-safe budget.
    fn passive_profile(self, picture: &Values) -> Result<()> {
        ensure!(!(self.scan || self.progress || self.diag || self.d3d_debug || self.with_dred || self.observe
            || self.submit_times || self.wake || self.timed768 || self.window || self.shadow_sync),
            "Separe a medição de desempenho das capturas e diagnósticos.");
        ensure!(picture.get("frame_generation").is_none_or(|v| v=="off" || v=="default"),
            "Desative a geração de quadros antes de medir o desempenho.");
        Ok(())
    }
    fn vk_trial(self, child: &mut Command, async_compute: bool, picture: &Values, other: bool) -> Result<()> {
        let count = [self.vk768, self.no_hvv, self.workers.is_some(), self.producers, self.split_helpers, self.async_trial, self.ray_trial, self.submit_times, self.wake, self.timed768, self.rebind, self.early_mesh, self.observe, self.scan, self.progress]
            .into_iter().filter(|v| *v).count();
        ensure!(!self.conflict && count <= 1, "Escolha apenas um ensaio VK04 válido.");
        if count == 0 { return Ok(()); }
        let vars: Values = child.get_envs().filter_map(|(k,v)| Some((k.to_str()?.into(),v?.to_str()?.into()))).collect();
        let is = |key: &str, value: &str| vars.get(key).is_some_and(|v| v == value);
        let vulkan = is("LARP_GRAPHICS_API","vulkan")
            && is("VKD3D_DISABLE_EXTENSIONS","VK_EXT_descriptor_buffer")
            && is("VKD3D_CONFIG", crate::process::VK_CONFIG);
        let dx_probe = (self.scan || self.progress) && !vars.contains_key("LARP_GRAPHICS_API")
            && !vars.contains_key("VKD3D_CONFIG") && !vars.contains_key("VKD3D_DISABLE_EXTENSIONS");
        ensure!((vulkan || dx_probe) && is("LARP_ARC_LIST_BUDGET","512"),
            "Confira a API e use o orçamento de 512 listas da B580 neste ensaio.");
        ensure!(!(other || self.shared || self.with_dred ||
            self.without_dred || self.d3d_debug || self.diag || self.shadow_sync || self.window ||
            async_compute || picture.get("frame_generation").is_some_and(|v| v != "off" && v != "default")),
            "Teste uma opção VK04 por vez com FG e computação assíncrona desligados.");
        if self.resolve {
            ensure!(dx_probe && is("LARP_D3D12_DRED","0")
                && picture.get("frame_generation").is_some_and(|v| v=="off")
                && picture.get("upscaler_mode").is_some_and(|v| v=="balanced"),
                "O teste de movimento requer DX12, XeSS Equilibrado e FG desligado.");
        }
        if self.progress {
            ensure!(dx_probe && is("LARP_ARC_REMOVAL_WATCH","1") && is("LARP_D3D12_DRED","0")
                && picture.get("frame_generation").is_some_and(|v| v=="off"),
                "O diagnóstico de listas requer DX12 na B580, com DRED e geração de quadros desligados.");
            child.env("LARP_ARC_LIST_PROGRESS", "list-end-v1");
        } else if self.scan {
            ensure!(picture.get("upscaler").is_some_and(|v| v=="xess")
                && picture.get("upscaler_mode").is_some_and(|v| matches!(v.as_str(),"balanced" | "quality")),
                "Use XeSS Equilibrado ou Qualidade na coleta da ponte.");
            child.envs([
        ("LARP_ARC_TRACE_20708","1"),
        ("LARP_ARC_VISIBILITY","1"),
        ("LARP_ARC_SHADOW_MESH","observe-v1"),
        ("LARP_ARC_MESH_PACKING","root-v1"),
        ("LARP_ARC_REPROJECTION","distance-14376"),
        ("LARP_ARC_MESH_INPUT","stripe-9332"),
        ("LARP_ARC_BRIDGE_ROWS","9398-v3"),
        ("LARP_ARC_MESH_POINTS","pairs-v3"),
        ("LARP_ARC_POINTS","motion-v1"),
        ("LARP_ARC_STRIPE_POOL","bounded-v1"),
        ("LARP_ARC_ROW_LIGHT","1"),
        ("LARP_ARC_RGB_STAGES","1"),
        ("LARP_ARC_RGB_BEFORE","1"),
        ("LARP_ARC_SCENE_AT","1"),
        ("LARP_ARC_SURFACE","burst-v1"),
        ("LARP_CAPTURE_FULLRES","1")
            ]);
            if self.scan_args {
                child.env("LARP_ARC_BRIDGE_ARGS","single-v1");
            } else if self.resolve {
                child.env("LARP_ARC_BRIDGE_RESOLVE","tiled-v1");
            }
        } else if let Some(workers) = self.workers {
            ensure!(is("LARP_PIPELINE_WORKERS","6"), "A matriz VK04 exige pré-carga com seis threads.");
            child.env("LARP_ARC_VK_WORKERS", workers);
        } else if self.observe {
            observe_keys(child, &std::env::var("LARP_ARC_OBSERVE_PSO").unwrap_or_default())?;
        } else if self.early_mesh {
            ensure!(is("LARP_LAZY_PIPELINES","1"), "Ative a compilação sob demanda para este ensaio de malhas.");
            child.env("LARP_ARC_VK_EARLY_MESH","pair-v1");
        } else if self.rebind {
            child.env("LARP_ARC_VK_REBIND","1");
        } else if self.submit_times || self.wake || self.timed768 {
            // Same instrumentation on the control and each isolated trial.
            // Keep these runs outside passive performance captures.
            child.env("LARP_ARC_SUBMIT_TIMES","1");
            if self.wake {
                child.env("LARP_ARC_VK_WAKE","closed-v1");
            } else if self.timed768 {
                child.env("LARP_ARC_LIST_BUDGET","768");
            }
        } else if self.ray_trial {
            child.env("LARP_ARC_RAY_TRANSLATE","seven-v1");
        } else if self.split_helpers {
            // Separate only complete upload/maintenance lists at existing
            // boundaries. Never split arbitrary D3D12 barrier pairs.
            child.env("LARP_COALESCE_SENDS","0");
        } else if self.async_trial {
            child.env("LARP_ASYNC_COMPUTE","1");
        } else if self.producers {
            child.env("LARP_ARC_ORDER_CULL","chain-v2");
        } else if self.vk768 {
            child.env("LARP_ARC_LIST_BUDGET", "768");
        } else {
            child.env("VKD3D_CONFIG", format!("{},no_upload_hvv", crate::process::VK_CONFIG));
        }
        Ok(())
    }
    fn apply(self, child:&mut Command, exe:&Path, ordered:bool)->Result<()> {
        if self.window {
            ensure!(!(ordered || self.shared || self.without_dred || self.shadow_sync),
                    "A visibilidade de janelas requer o perfil A isolado.");
            child.env("LARP_ARC_WINDOW_VISIBILITY", "1");
        }
        ensure!(!ordered || !(self.shared||self.without_dred||self.shadow_sync),
                "Teste a ordenação de culling em uma execução separada.");
        ensure!(!self.shadow_sync || !(self.shared||self.without_dred),
                "Teste os shaders em uma execução separada.");
        child.env("LARP_ARC_ALLOCATOR_PER_LIST",if self.shared {"0"}else{"1"});
        let dred_on = (self.with_dred || self.window || self.shadow_sync) && !self.without_dred;
        child.env("LARP_D3D12_DRED",if dred_on {"compute"}else{"0"});
        if self.with_dred && !self.without_dred {
            child.env("LARP_ARC_VA_WATCH","1");
        }
        if self.d3d_debug {
            child.env("LARP_D3D12_DEBUG","1");
        }
        if self.diag {
            child.env("LARP_ARC_LIST_BUDGET","256");
            child.env("LARP_ARC_MESH_UNITS","16");
            child.env("LARP_ARC_PREP_TIMES","1");
            child.env("LARP_ARC_SUBMIT_TIMES","1");
            child.env("LARP_MEM_LOG","1");
            child.env("LARP_HITCH_MS","50");
        }
        if self.shadow_sync {
            let dir=exe.with_file_name("shadow-sync");
            for (file,hash) in SHADOW_HASHES {
                ensure!(crate::runtimes::hash(fs::File::open(dir.join(file))?)?.eq_ignore_ascii_case(hash),
                        "Shader de teste incompatível com a QA.9.");
            }
            child.env("LARP_SHADER_REPLACE",dir);
        }
        Ok(())
    }
}
fn depth_trial()->bool {
    std::env::args_os().skip(1).any(|arg|arg=="--arc-depth32")
}
pub fn experiment_label()->&'static str {
    let x=Experiment::parse(std::env::args_os().skip(1));
    if let Some(policy) = x.workers {
        return match policy {
            "642" => "VK04 · 6/4/2", "662" => "VK04 · 6/6/2", "664" => "VK04 · 6/6/4",
            "666" => "VK04 · 6/6/6", _ => "VK04 · 2–6 adaptativo",
        };
    }
    if x.resolve { return "DX12 · movimento antes e depois da resolução do G-buffer"; }
    if x.progress { return "DX12 · progresso das listas gráficas fora do benchmark"; }
    if x.scan_args {"Ponte · malhas, instâncias, movimento e câmera do XeSS"} else if x.scan {"Ponte · captura de movimento fora do benchmark"} else if x.observe {"VK04 · observação de pipelines"} else if x.early_mesh {"VK04 · pré-carga de duas malhas"} else if x.rebind {"VK04 · referências de buffers"} else if x.wake {"VK04 · sinalizar lista pronta"} else if x.timed768 {"VK04 · tempos DIRECT 768"} else if x.submit_times {"VK04 · tempos de submissão"} else if x.ray_trial {"VK04 · RayQuery traduzido"} else if x.split_helpers {"VK04 · envios separados"} else if x.async_trial {"VK04 · computação assíncrona"}
    else if x.producers {"VK04 · visibilidade v2"} else if x.vk768 {"VK04 · DIRECT 768"} else if x.no_hvv {"VK04 · Upload sem HVV"} else if x.window {"Janelas distantes · DRED"} else if depth_trial() {"D32 · B580"} else if x.shadow_sync {"Sombras · DRED"} else if variant_b() {"Ordem de culling"} else if x.diag {"Diagnóstico completo · DRED"} else {
        match (x.shared,x.with_dred && !x.without_dred) {
            (false,false)=>"B580 · 6 threads", (true,false)=>"B580 · Compartilhado",
            (false,true)=>"B580 · DIRECT · DRED", (true,true)=>"B580 · Compartilhado · DRED"
        }
    }
}
#[test]
fn vk04_trials_are_single_variable_and_fail_closed() {
    let mut base: Values = serde_json::from_str(DIRECT).unwrap();
    let mut child = Command::new("never-executed");
    child.envs(&base);
    let off = Values::new();
    let passive = Experiment::default();
    passive.passive_profile(&off).unwrap();
    for flag in ["--arc-bridge-scan", "--arc-dred-on", "--arc-diag", "--arc-d3d-debug",
        "--arc-vk-observe-pso", "--arc-vk-submit-times", "--arc-window-visibility", "--arc-shadow-sync"] {
        assert!(Experiment::parse([flag.into()]).passive_profile(&off).is_err());
    }
    for n in ["2x","3x","4x","unknown"] {
        assert!(passive.passive_profile(&Values::from([("frame_generation".into(),n.into())])).is_err());
    }
    let a = Experiment::parse(["--arc-vk-budget-768".into()]);
    let b = Experiment::parse(["--arc-vk-no-upload-hvv".into()]);
    let times = Experiment::parse(["--arc-vk-submit-times".into()]);
    let rebind = Experiment::parse(["--arc-vk-rebind".into()]);
    let observe = Experiment::parse(["--arc-vk-observe-pso".into()]);
    assert!(observe.observe);
    let early = Experiment::parse(["--arc-vk-early-mesh".into()]);
    assert!(early.early_mesh);
    for x in [a,b,times,rebind,observe,early] { assert!(x.vk_trial(&mut child,false,&off,false).is_err()); }
    for (k,v) in [("LARP_GRAPHICS_API","vulkan"), ("VKD3D_CONFIG",crate::process::VK_CONFIG),
        ("VKD3D_DISABLE_EXTENSIONS","VK_EXT_descriptor_buffer")] {
        base.insert(k.into(),v.into());
    }
    let mut early_cmd=Command::new("never-executed");
    early_cmd.envs(&base).env("LARP_LAZY_PIPELINES","0");
    assert!(early.vk_trial(&mut early_cmd,false,&off,false).is_err());
    let mixed=Experiment::parse(["--arc-vk-early-mesh".into(),"--arc-vk-observe-pso".into()]);
    base.insert("LARP_LAZY_PIPELINES".into(),"1".into());
    early_cmd.envs(&base);
    assert!(mixed.vk_trial(&mut early_cmd,false,&off,false).is_err());
    let scan=Experiment::parse(["--arc-bridge-scan".into()]);
    let mixed_scan=Experiment::parse(["--arc-bridge-scan".into(), "--arc-vk-rebind".into()]);
    for api in ["dx12","vulkan"] {
        let mut cmd=Command::new("never-executed");
        let mut vars=base.clone();
        if api=="dx12" {
            for k in ["LARP_GRAPHICS_API","VKD3D_CONFIG","VKD3D_DISABLE_EXTENSIONS"] {vars.remove(k);}
        }
        cmd.envs(&vars);
        let mut picture=Values::from([("upscaler".into(),"xess".into()),("upscaler_mode".into(),"balanced".into())]);
        assert!(scan.vk_trial(&mut cmd,false,&off,false).is_err());
        assert!(scan.vk_trial(&mut cmd,true,&picture,false).is_err());
        assert!(mixed_scan.vk_trial(&mut cmd,false,&picture,false).is_err());
        assert!(scan.vk_trial(&mut cmd,false,&picture,true).is_err());
        picture.insert("frame_generation".into(),"2x".into());
        assert!(scan.vk_trial(&mut cmd,false,&picture,false).is_err());
        picture.insert("frame_generation".into(),"off".into());
        scan.vk_trial(&mut cmd,false,&picture,false).unwrap();
        let got:Values=cmd.get_envs().map(|(k,v)|(k.to_str().unwrap().into(),v.unwrap().to_str().unwrap().into())).collect();
        assert_eq!(got["LARP_ARC_BRIDGE_ROWS"],"9398-v3");
        assert!(!got.contains_key("LARP_ARC_BRIDGE_ARGS"));
        let capture = Experiment::parse(["--arc-bridge-args".into()]);
        assert!(capture.scan && capture.scan_args);
        assert!(capture.passive_profile(&picture).is_err());
        let mut single=Command::new("never-executed");
        single.envs(&vars);
        capture.vk_trial(&mut single,false,&picture,false).unwrap();
        assert!(single.get_envs().any(|(k,v)| k=="LARP_ARC_BRIDGE_ARGS" && v.is_some_and(|a|a=="single-v1")));
        let mixed = Experiment::parse(["--arc-bridge-scan".into(),"--arc-bridge-args".into()]);
        assert!(mixed.vk_trial(&mut single,false,&picture,false).is_err());
        assert_eq!(got["LARP_ARC_LIST_BUDGET"],"512");
        assert_eq!(got["LARP_ARC_STRIPE_POOL"],"bounded-v1");
        assert_eq!(got.get("VKD3D_DISABLE_EXTENSIONS"),vars.get("VKD3D_DISABLE_EXTENSIONS"));
        assert!(!got.contains_key("LARP_ARC_VK_REBIND"));
    }
    let mut observe_cmd=Command::new("never-executed");
    observe_cmd.envs(&base);
    let mixed = Experiment::parse(["--arc-vk-rebind".into(), "--arc-vk-observe-pso".into()]);
    assert!(mixed.vk_trial(&mut observe_cmd,false,&off,false).is_err());
    let key="0123456789abcdef0123456789abcdef";
    for bad in [String::new(),format!("{key},"), "x".repeat(32), vec![key;257].join(",")] {
        assert!(observe_keys(&mut observe_cmd,&bad).is_err());
    }
    let full=vec![key;256].join(",");
    observe_keys(&mut observe_cmd,&format!("{}\n",full.to_uppercase())).unwrap();
    assert!(observe_cmd.get_envs().any(|(k,v)| k=="LARP_ARC_OBSERVE_PSO" && v.and_then(|s|s.to_str())==Some(full.as_str())));
    for invalid in ["--arc-vk-workers=668", "--arc-vk-workers="] {
        let trial=Experiment::parse([invalid.into()]);
        assert!(trial.vk_trial(&mut child,false,&off,false).is_err());
    }
    for policy in ["642","662","664","666","auto"] {
        let mut command=Command::new("never-executed");
        let trial=Experiment::parse([format!("--arc-vk-workers={policy}").into()]);
        assert!(trial.vk_trial(&mut command,false,&off,false).is_err());
        command.envs(&base);
        trial.vk_trial(&mut command,false,&off,false).unwrap();
        let mut expected=base.clone();
        expected.insert("LARP_ARC_VK_WORKERS".into(),policy.into());
        let got:Values=command.get_envs().map(|(k,v)|(k.to_str().unwrap().into(),v.unwrap().to_str().unwrap().into())).collect();
        assert_eq!(got,expected);
    }
    for (flag,key,value) in [("--arc-vk-wake","LARP_ARC_VK_WAKE","closed-v1"),
                              ("--arc-vk-time-768","LARP_ARC_LIST_BUDGET","768")] {
        let mode = Experiment::parse([flag.into()]);
        assert!(mode.passive_profile(&off).is_err());
        let mut cmd = Command::new("never-executed");
        assert!(mode.vk_trial(&mut cmd,false,&off,false).is_err());
        cmd.envs(&base);
        for other in ["--arc-vk-submit-times","--arc-vk-workers=642","--arc-vk-budget-768"] {
            let both = Experiment::parse([flag.into(),other.into()]);
            assert!(both.vk_trial(&mut cmd,false,&off,false).is_err());
        }
        assert!(mode.vk_trial(&mut cmd,true,&off,false).is_err());
        assert!(mode.vk_trial(&mut cmd,false,&Values::from([("frame_generation".into(),"2x".into())]),false).is_err());
        mode.vk_trial(&mut cmd,false,&off,false).unwrap();
        let mut expected=base.clone();
        expected.insert("LARP_ARC_SUBMIT_TIMES".into(),"1".into());
        expected.insert(key.into(),value.into());
        let got:Values=cmd.get_envs().map(|(k,v)|(k.to_str().unwrap().into(),v.unwrap().to_str().unwrap().into())).collect();
        assert_eq!(got,expected);
    }
    for (x,key,value) in [
        (early,"LARP_ARC_VK_EARLY_MESH","pair-v1"),
        (rebind,"LARP_ARC_VK_REBIND","1"),
        (times,"LARP_ARC_SUBMIT_TIMES","1"),
        (Experiment::parse(["--arc-vk-separate-uploads".into()]),"LARP_COALESCE_SENDS","0"),
        (Experiment::parse(["--arc-vk-ray-translated".into()]),"LARP_ARC_RAY_TRANSLATE","seven-v1"),
        (Experiment::parse(["--arc-vk-async".into()]),"LARP_ASYNC_COMPUTE","1"),
        (Experiment::parse(["--arc-vk-producers".into()]),"LARP_ARC_ORDER_CULL","chain-v2"),
        (a,"LARP_ARC_LIST_BUDGET","768"),
        (b,"VKD3D_CONFIG","dxr,dxr11,pipeline_library_app_cache,no_upload_hvv")
    ] {
        let mut child = Command::new("never-executed");
        child.envs(&base);
        let fg=Values::from([("frame_generation".into(),"2x".into())]);
        assert!(x.vk_trial(&mut child,false,&fg,false).is_err());
        assert!(x.vk_trial(&mut child,true,&off,false).is_err());
        assert!(x.vk_trial(&mut child,false,&off,true).is_err());
        assert!(Experiment{vk768:true,no_hvv:true,..x}.vk_trial(&mut child,false,&off,false).is_err());
        assert!(Experiment{diag:true,..x}.vk_trial(&mut child,false,&off,false).is_err());
        x.vk_trial(&mut child,false,&off,false).unwrap();
        let mut expected=base.clone();
        expected.insert(key.into(),value.into());
        let got:Values=child.get_envs().map(|(k,v)|(k.to_str().unwrap().into(),v.unwrap().to_str().unwrap().into())).collect();
        assert_eq!(got,expected);
    }
}

#[cfg(test)]
#[test]
fn audit_matrix_changes_only_two_keys() {
    use std::ffi::OsString;
    for i in 0..4 {
        let mut switches=Vec::<OsString>::new();
        if i&1!=0 {switches.push("--arc-allocator-shared".into());}
        if i&2!=0 {switches.push("--arc-dred-on".into());}
        let x=Experiment::parse(switches);
        let mut command=Command::new("never-executed");
        let mut expected:Values=serde_json::from_str(DIRECT).unwrap();
        command.envs(&expected);
        x.apply(&mut command,Path::new("test.exe"),false).unwrap();
        expected.insert("LARP_ARC_ALLOCATOR_PER_LIST".into(),(if i&1!=0 {"0"}else{"1"}).into());
        expected.insert("LARP_D3D12_DRED".into(),(if i&2!=0 {"compute"}else{"0"}).into());
        if i&2!=0 { expected.insert("LARP_ARC_VA_WATCH".into(),"1".into()); }
        let got:Values=command.get_envs().map(|(k,v)|(k.to_str().unwrap().into(),v.unwrap().to_str().unwrap().into())).collect();
        assert_eq!(expected,got);
        assert_eq!(got["LARP_ARC_REMOVAL_WATCH"],"1");
        assert_eq!(x.apply(&mut command,Path::new("test.exe"),true).is_err(),i&1!=0);
    }
}
#[cfg(test)]
#[test]
fn audit_shadow_switch_isolated() {
    let Some(package)=std::env::var_os("ARC_CHECK_PACKAGE") else {return;};
    let exe=Path::new(&package).join("AkitoXArcCore.exe");
    let x=Experiment::parse([std::ffi::OsString::from("--arc-shadow-sync")]);
    let mut child=Command::new(&exe);
    x.apply(&mut child,&exe,false).unwrap();
    assert!(Experiment{shared:true,..x}.apply(&mut child,&exe,false).is_err());
    assert!(Experiment{without_dred:true,..x}.apply(&mut child,&exe,false).is_err());
    assert!(x.apply(&mut child,Path::new("missing.exe"),false).is_err());
}


const SHADOW_HASHES: &[(&str,&str)]=&[
    ("002e93a6cc2aa355.compute.dxil","AFC32490F86A7CB859315C445942BA74811B5B3B652017F3D3DEA044F3BC849E"),
    ("002e93a6cc2aa355.compute.interface","1D48092F7DDACFAC7162F30D7F12E4801A52840C5072D732AF0931E748C80908"),
    ("002e93a6cc2aa355.compute.views","7126F85A9F064E7DCCC50E3BB2EBBCE23331ECEE544DA7CB6B2C5FF1F0E739BB"),
    ("02737aba304c298a.compute.dxil","F903FE50BDC06E96F2F813F4AFC271C55A40500C928F67C386C6ADC332499F95"),
    ("02737aba304c298a.compute.views","877C95C95CDF63B96A6F7A9369F70E439598FE886A46930C163BD4E344C05C1C"),
    ("07c93bfb77fecebb.compute.dxil","8AA40C9A86C0C61AF7B881762105ABDE1F4C5D33664437EAFF5264C90AD42CC7"),
    ("07c93bfb77fecebb.compute.interface","F075E8BAE00FD0F80D636BB15BF5C68C0EA430870DE2EFDFC5CE2FCF6FFF67C3"),
    ("07c93bfb77fecebb.compute.views","73129455323847D38A3D3D6E7B79B5E841417BEAF42933924BACB4298F336391"),
    ("07fb4c723c4241ed.compute.dxil","F18974B2D75CBB4A7914078A9403428B71C0850F100AC00615C3A9035E9E2E7D"),
    ("0873f80dd84a3c5c.compute.dxil","35C6BE7F02B96C7A11F9703EC8ECB9868817171FD7FBD42D6F81ADCADF0E3026"),
    ("0873f80dd84a3c5c.compute.views","3D6EEBA8A1AB25A37A93877F12D2ABE8BF2E5465A24AD2BB7D787597A8197656"),
    ("08e50a381bf0a55d.compute.dxil","B3CCB33BF8DEE58A08CE6980FF7F1A7D05F230484BA3AFA977F4DB0E0B1D7484"),
    ("08e50a381bf0a55d.compute.views","BFFC79F1FF487E6DC688AED8C5EEC8148B18389BD6A3385B14E075730956FB8A"),
    ("0908c3a85098c08c.compute.dxil","E18D7675BE3FE02BAFD37E77DA180EDE343D36C1F28A7FF10D3B4BBD6062CCA3"),
    ("0e64f14fae060d04.compute.dxil","BAD25987EE93B91E45BFD9571BD4A02F060079B2028B887E1FB69596C7DC1DF3"),
    ("0e64f14fae060d04.compute.interface","6C1730E02E084751A8E948605EE01FC74906234B8651B189DED108857B2E9F09"),
    ("0e64f14fae060d04.compute.views","5312EDEA3305FCC21165BEE3DEC7F9F8ACE21897573F022766E16E78EC945C15"),
    ("0f9382de73901605.compute.dxil","7357A5D9A47E6CAC913560451A0B63C9AAAA88B9CAEAB0F420AD92E5253CD625"),
    ("0f9382de73901605.compute.views","FC87B032423B103B21B45605E9016F95818075F9F88D8A8988C86DEBD7ABD273"),
    ("0fa0a1fcb90a8d21.compute.dxil","2DCA5F84380C8BAC8DE3F601498E2893535ECDC7658463F48461D069F0BDC488"),
    ("0fa0a1fcb90a8d21.compute.views","B53CA1D46D93935AF99BC2546EB26E808C3D7D531E00F7FDA4F7DA682762CDFB"),
    ("1250dc0656b3c091.compute.dxil","C8B62A1EB34995A03D110CD3C3A23D278E9AE392687CA9E7E2ED36047B071525"),
    ("1250dc0656b3c091.compute.views","2F3CFC3457FCA89E447A4D5699B0F5C7E7948CC7F3088DEA93697047C05056FD"),
    ("136986812880cead.compute.dxil","A18AFAAEC5B07E741E5F7FF2A1E2C689F2A79F6E52138AFAF46C9113B0D82A83"),
    ("17829ac71aab4e8d.compute.dxil","0E64167F4421B4D21EBAE25806494F873BF8BE56DD164DF7EE9CA9D982CF5626"),
    ("17829ac71aab4e8d.compute.views","7BB487730BB950575D38746FFB8F4E572831A30D0ED40F514C53F6CAC51C47B3"),
    ("191ecaed66eea3b1.compute.dxil","E215D2887E6B2E863ABC299B8B3A3A18AF9FE051AD12AC5E07AED77A22C37F08"),
    ("1aa247ed3653b616.compute.dxil","B168302FEA8BF1C70E9805C1863323992486E8356960153581DF225090286C80"),
    ("1d7b30217b395cd8.vertex.dxil","45CAD51A7DB1531E05826E78F0437CC6DDF03EC96BD80FE9F7C18BA61788FA08"),
    ("1f1fbd86759b3da2.compute.dxil","77D4D84216F4E3DF078FCD687E597DCFF446351456D765F1F5B5E4679EA346C1"),
    ("221925bf9ed4e06e.compute.dxil","2A22FB4AA058AB2A4BC65D925BA878E2D9AF429163CAE9F35313A8F83DACC719"),
    ("221925bf9ed4e06e.compute.views","2A0ECAA86CD4DF8C4137B1324B4A79E250F4E1B2E5676FFF6E16DE41CCBBAC05"),
    ("22f3f0f74693bff9.compute.dxil","DFE47A046771E2EF0D32AA97F95B4F0436AFF1466C0E82D0CBA770DFAA011088"),
    ("22f3f0f74693bff9.compute.views","E45BC155913B06AD959604772748922894ED611A430F1BEC46FEEEF4CA81ECCF"),
    ("23f70fe3863757dc.vertex.dxil","45CAD51A7DB1531E05826E78F0437CC6DDF03EC96BD80FE9F7C18BA61788FA08"),
    ("2561af9577c47289.compute.dxil","2B2144A46FFD536F288755D332279E9993DB13B7069D1C43DCCBFABD9AA756BF"),
    ("25ebc92075b62822.vertex.dxil","45CAD51A7DB1531E05826E78F0437CC6DDF03EC96BD80FE9F7C18BA61788FA08"),
    ("2d0cace65bc05bb2.pixel.dxil","6174EACAA3CBFFC4E17012ABAF71915352CCFB39D5B164D7B043F00F8758C7BF"),
    ("2dc364df5d3278b8.compute.dxil","983BBACB9F2ACF371E4E7EE16564F7EFF72D0EFEE096871C3378ACCA8084EFC5"),
    ("306e8053bb5c7b83.compute.dxil","4B6D3BE566DA2A7C9E1C0D745E5F6218D110D90FEA840F9ABAF41CCFE5B168EB"),
    ("306e8053bb5c7b83.compute.views","F3AD218639A6AAD1A8110A4F27006CE13F083BAD981818E0B0377A8D49AB2B23"),
    ("32ed072b9f845048.compute.dxil","9A134469C1F4A7FB99836716156A1E447A0D028570C46BE6D90446C638A9112E"),
    ("32ed072b9f845048.compute.views","D913C2D182243A86697638BCCFFD4E40758BE4360444768A9152BDD06361FD06"),
    ("34fb51b8a0312e82.compute.dxil","5BE2E019D8CD6538773F5ACACDBAAA20C44B24C8763C4CA963B25308E56B55C4"),
    ("3592426e3e9142d8.compute.dxil","1851017AFFB130DE96C7A141F9F6B2FF1D8A2ECA7F8DE6155FC6979689FDCD8C"),
    ("3592426e3e9142d8.compute.views","EF51106A7E4D434224CBC6CA94D441C1A76A22C0BBD2ACDF470E68788B80BC46"),
    ("36f04a4ed0ad1d9b.compute.dxil","DEE506F10BBC571142D2540D88EBD1D66CC90CDF62256F44E75D0D29C206EC4A"),
    ("36f04a4ed0ad1d9b.compute.views","7D23429092F44A34548EA7896C60B10DB63A38ACF41884B1F19C1B79C105E2CF"),
    ("381ef16494cc782d.compute.dxil","9CD8C4F5ACB5F943BEE9EF57F21B8E96C2A7CC2FA0924D13201FA6FAD1C1049C"),
    ("381ef16494cc782d.compute.views","E0587003BE55432308F06FF4043D1C93174446C5938A08C7932A9A1DA9B3E260"),
    ("3adb6fc86da11a5b.compute.dxil","2D4E7F651465ACCF77A5CA310AB7B0E74CEE88AAF5DBBFE2BF0759B9E8F2FCED"),
    ("3adb6fc86da11a5b.compute.views","38EA977E8549D83E71B7AABACD7689A621FB180E33CA112D311FD536112090B3"),
    ("3d121c93c7f9a057.compute.dxil","194E93C49202A772716303D8AFBD138D76E153341E2629041CA6CD7552407F88"),
    ("3d121c93c7f9a057.compute.views","39B1371C4493B018E14ECBBD2FF75E078DA5656BCF1CF88E771899B534EA5D15"),
    ("41d9434155880e8a.compute.dxil","4AEBE497DD67A11A3B28509C044A0E7D97AA61D3C994A065F9D6644D76362D47"),
    ("41d9434155880e8a.compute.views","C759C0FA0BA6FC056F8573176B3271844C9D38B0799D40627E921E394A871BDA"),
    ("43ce3255529b200a.compute.dxil","3EA54BA5B15B6269B824BB10E53A69FF17875D3A841D0F448B61C6B6EB412B9C"),
    ("43ce3255529b200a.compute.views","E16D4B6D9B6F933E4ADC3E728F59C208B6E1A345410972DD846021292D2CA3C5"),
    ("43e24028d4a1faef.pixel.dxil","14D5DDA944B75909D5896457CE838B585B81EEC8A2280E7B74291E2687E16651"),
    ("43fc2af1f70920f1.pixel.dxil","8543976C7FABDD58A56FABAC255542DA1B9D85C1AE50F1FF2D222084AE81C070"),
    ("456f02b52910aabc.pixel.dxil","3909A365B7E18B36AA20917C25BD72BA0F684FFD2C3E2F0486255B854017AFCC"),
    ("47c46db387f30d7e.compute.dxil","DC8A61CE561AC1F01C03A85095AE631C1F84C4860F216E32FD79FB8932801144"),
    ("47c46db387f30d7e.compute.views","8A89CB407D20FCCEC866B7B1DF8FF997A4498619B8CF363CDCFA4E2E435B7C09"),
    ("4e816e1ef600ddcf.compute.dxil","336C32BA82B94E7B172CA32BB59F9B5DFA8067A4257CAA1DACDE4C4DC33B606C"),
    ("4e816e1ef600ddcf.compute.views","6395F1A1C9FDEB8EE5BB9C76E8D90A10F74B9D63C0360A5978ED3A53B11D8C28"),
    ("51ada146938b49a2.compute.dxil","7E5A6DA8D7AE087864863CD519C604FF20B83B7858AE397F2CE29FAC5154CFFA"),
    ("51ada146938b49a2.compute.views","3D6EEBA8A1AB25A37A93877F12D2ABE8BF2E5465A24AD2BB7D787597A8197656"),
    ("534b3645dd344ab2.compute.dxil","D844D50D132DBB66030BF777045AB9C025401B03CB54FCDE1BE7AB41C34042B3"),
    ("534b3645dd344ab2.compute.views","D3D8ACBAFF7AF277F5D0B1BAE6AE85A88B1FA298CEE556BC839EE96E7387CCC3"),
    ("559d9f0184e15fe3.compute.dxil","E1990FAB9E027FDB17DCDA2A5A62B1094117C8E03DD682A86B0029EC6ECE88C7"),
    ("559d9f0184e15fe3.compute.views","DB10A48D6A086B51257543C7D3D2DA86E28C138125AB7CEB1859CA92B31FB7B6"),
    ("5bd95fdec765c0d6.mesh.dxil","DEF338CE38BAA0F06CD3F3907D44D5A9E3A5F48A670EFD4C3B43684B401A3A99"),
    ("5f13c9550dc4ab39.compute.dxil","A8E5DF7A39F600E241F1504795F05451DB1D7ADBDCC3E50387514CCCB8F1134B"),
    ("5f13c9550dc4ab39.compute.views","F1903FDC38E9A6FACFBE02204BC8F6924651508ACBF4B20BEEB786A6A24B726E"),
    ("645f920002a6a43f.compute.dxil","A138CC76DC1D4D4C33A14A3FDA1DC5141A307986312650444141689CF2E52635"),
    ("645f920002a6a43f.compute.views","1F85D50D059838331326DB437973151D08F2C38C06F85F00938EF58C51C0970D"),
    ("64ea0f3428db6a24.pixel.dxil","9D8F21E5E2557A58EE2A4CE2AB187338965E83A97F75F78CE3029695B1228A23"),
    ("6539386abadf88c7.pixel.dxil","C2791CF37623A1BDDFD01136D700B1DBD007E4EB62B63F6B7488943BE06C3AE3"),
    ("6697dff15287e544.compute.dxil","FA4194276EE900E99FC55F80DAE679E283AE472007DB925DFE592B538F64ABAC"),
    ("6871d6e4b3ac9a10.compute.dxil","4EA09AC3276ED428362A11E0B8A123D71B35FE67C1252D5663DD35E00D00CB0A"),
    ("693d1d787d4a22eb.compute.dxil","14F776AB49318AED18CD36F4D4C8AB767907C90A9AFA06569C1BAA8B07B3182C"),
    ("693d1d787d4a22eb.compute.views","682E4E34D150C0028D266860A2F601E2C487B8598E93676371CCC8EC6546FD96"),
    ("6d7fe7745ab9c6d8.compute.dxil","4BA11031F0145576EAD534B30DAF73D8CF3427E4DF06F70B9BF598B7CD28F9E6"),
    ("6d7fe7745ab9c6d8.compute.views","AC1D543E36C1E554482959087B2E367F8136394D2B7C2C1E0B35D5B323D24AD7"),
    ("72c739b61097456d.vertex.dxil","45CAD51A7DB1531E05826E78F0437CC6DDF03EC96BD80FE9F7C18BA61788FA08"),
    ("7c1419b5888b6d38.compute.dxil","E6C0D426E3DE539A423D71B26F4214DDED58C7A2473DC3EA453C6BAD017C01DD"),
    ("7c649c422f6208e4.pixel.dxil","3F8F6D98B5080BB337212E0BDE2CF40DD069FBB05BE940C1905B0864F3C0258C"),
    ("7ec122fc9eedf367.compute.dxil","D6871BCA3C9AD4E1CB0B14DCFD511F26D135B71532AB6F8BCB0E0CE587528455"),
    ("7ec122fc9eedf367.compute.views","57617723F910E011EBA98652829BC17E23253FCE4E69A800BCD22895841FC27B"),
    ("813783478ebb80e6.compute.dxil","CA13B230D9C1CBB77CB2B1E48FCCCB53A7CC0339ACD7968C6094F67BDBDDE70C"),
    ("813783478ebb80e6.compute.views","D81C1849900A9777CB9F8CAEBF042117D74818E1E19153D63E834D98ACC1CA68"),
    ("881646f629ed5b13.compute.dxil","805CCD02B248F8E0604219189E1B13F579D4D5CA395C8A421D6F4B4963F5E70E"),
    ("881646f629ed5b13.compute.views","5427B56C951EBE9845073DDD634DE502A206257FED4AEFB63C590E8769ADAB5B"),
    ("8e5d070d8d4793ea.compute.dxil","5D373670E922246C49B846D7ACEB607B84D1523874E9D18490F5B2512967C0FE"),
    ("8e5d070d8d4793ea.compute.views","E015B0B586BE0D04AF7DC5B7CA47A604DDA085D17EEBB0E0D463B54EFBBC4A77"),
    ("926c46bab3b86bd6.compute.dxil","2BC2C6622EE5BA9C828E5AF93DF8B1121D950AE5B5EECED709863E1BCB7CFEEE"),
    ("940c2635dc1312f4.compute.dxil","9739B29FDED08DA7B599A0D55EB7835C5C48D37B657BCDC837670E32AE849293"),
    ("96ccb14ef981fd85.compute.dxil","9146C0DF2245FAA3EF5B21E3245CE01CD4B971ADC1326F4F70B1591268D9E1EB"),
    ("96ccb14ef981fd85.compute.interface","9149DAD9066035885AA97213F3D0E42CE5D48EE798A0B89686E8AE928F9842B6"),
    ("96ccb14ef981fd85.compute.views","02CE8CA6372D63D428FF9E2C26F447514C62137041C8E04A74A7B89F24681280"),
    ("9701445db7a7e2f9.compute.dxil","E66A81BDDFEEAA03B1F306AFC8D85043D3E886B9A8871F6D2C6C8EAD0689F6A9"),
    ("9701445db7a7e2f9.compute.views","9294C3485E21560C4508DEA3087131C787E67404B244C06A5B22F47A2E2C266E"),
    ("9ac4b1d124bf5473.compute.dxil","369B98FB3BECEDB61491C2A17B8E5311773C27A97EA7D8B83EA8F5976CFE602F"),
    ("9ac4b1d124bf5473.compute.views","A1D61AEE22CDF8252290C2FF1B55EF5FA7D313065F90048641194412848888F3"),
    ("9ad3577822ed8af2.compute.dxil","B5E3887EB4417A4AB9256BB5DC77F8DB6831495D0E1C3B6B5E69A68E4C5FC93E"),
    ("9ad3577822ed8af2.compute.views","A5B50AE1E3C75AC7B9B39D26B3AF426399300F4B3CB539B5D2D0CFC5DDA9DE51"),
    ("a10179ab7eda0dc3.compute.dxil","70B85E3682ABFFB7E2AFE04718EA78EEADBF78C5F7635C23614E55633B88A0B5"),
    ("a1b20bc47e3c9597.compute.dxil","85939E9F7CC2E679F1A2980E8FBB07A74F6FD1E162BD249363A0C7E93F4AD355"),
    ("a1b20bc47e3c9597.compute.views","DA9E937F22AE0D36E37F3C0269BE7A1B117FC06308EB9A8CA7C96C852D722842"),
    ("a1bf269d5b19f025.compute.dxil","137FB01372D10CBA41AB9A55E625188F0C4C7A9B78BCA747C21E0DF4FB8FC420"),
    ("a25ed0e3d4d521ba.compute.dxil","E9824EED406C57BF1FDF534EC2B9EEC782CA1053040653BADF800A91EA6667B2"),
    ("a41f0b553a07e79d.compute.dxil","1291679F57035327BA286A46FD7C16853991A33BC721B3721653A3EFEB1DE955"),
    ("a41f0b553a07e79d.compute.views","B89462B632DE3DFDBD2CE1EAF51EC9C988575C5EF64745A1D6B38CFDBBCECB87"),
    ("a74a0746279f960d.compute.dxil","79882097124B53C72EA797A20DF278095A46C72D11A2ABDCA0D6E08F36897721"),
    ("a74a0746279f960d.compute.views","BCB0BCDC4B73FB4CFD9268C1A4DE907394B922DE990CF7BAFA27958D8B8115FB"),
    ("a96bb7e19625fc8d.compute.dxil","72CCBE68966BE4DE78F26CB19F94B992A4648241700F5BE5EB39DF271A4DC6D1"),
    ("a96bb7e19625fc8d.compute.views","D978574555E3679CCEBC4AD9A757836AA928804EE483191085BE7B8EC2065361"),
    ("aeb93e0888250bd3.compute.dxil","963B1DB37E3847770D82E75F1DBA207BADBA326C0F2662B220662F1882EF6ABD"),
    ("aeb93e0888250bd3.compute.views","BCB0BCDC4B73FB4CFD9268C1A4DE907394B922DE990CF7BAFA27958D8B8115FB"),
    ("afeea48bbb9913ad.compute.dxil","BC761538D6089CD212FC007E6AD20D0B054993C2F121292BF5289E015676725D"),
    ("afeea48bbb9913ad.compute.views","B21B165B9CA974373B70C08573C38CE8457925DCCC9E2B7D36A4F23A2DBBA610"),
    ("b0f711280e298008.compute.dxil","904D0CA0D503F03013B9A76807A95906362E5DC03347F5A1F935CB59593E14EE"),
    ("b0f711280e298008.compute.views","EAFD915B372154891E8A8972B04DD6AD5ADE03EE151A2CE4D497F86F660D15CB"),
    ("b1317a69b11072be.compute.dxil","EE8235BAC8FFA540313928B23FE373C9FDC2225AD6767073AF8BC994CB8C0CE1"),
    ("b1e1f8b58b12a8bb.compute.dxil","843B3E8BF17ECEFE03B2C924062E2CE6F591178DD87D1ACF4BC9413B466802B9"),
    ("b1e1f8b58b12a8bb.compute.views","75620C505692974A7FE088F78F4034DB307C7CCB823477555AFD0804A35258D6"),
    ("b1eb5db361c10621.compute.dxil","70482204B2E7D9A5CB3FD79E5F58EC31A6C479A9C5E2D8A60C094627E056F74F"),
    ("b58eb3ca6ee46427.compute.dxil","F1D349A5A0C99069E2B0BB88CDDB7A1F97A35823C1413F691B6D80D4A185DD3A"),
    ("b58eb3ca6ee46427.compute.views","EF51106A7E4D434224CBC6CA94D441C1A76A22C0BBD2ACDF470E68788B80BC46"),
    ("b8f3f7979d6bbc50.compute.dxil","26275448BE267BAF59111A1D1DE1AE88F71498BE3A6410DAFB0BA81F47C763B9"),
    ("b96880482a17f632.compute.dxil","2FD9BD4D7A58B80838AF3304737F12A5ADB18C7232322408AD27868A4BFAE676"),
    ("be1e7049f0bd75d0.compute.dxil","27956A425722C1558879FC36B33493A3936A8941F30BBC03ADF9CBF6EE109EBD"),
    ("be1e7049f0bd75d0.compute.views","A7BA78180833B496085A59299D7B3CC6F94AC833F6E0676CBA60761AB9B0F0A4"),
    ("be59cd593738e557.compute.dxil","3670DA363AE61A7DE3D2B25BF8838BA86BBE41829F9A6483E1FED7050B5D96C4"),
    ("be59cd593738e557.compute.views","A6F86A0CAA0F06A5F343DAAF510F43AAA47D851F916D8B4C769691174CCDC96A"),
    ("c07823591d4c66c0.compute.dxil","405B814F14EA04A727D42D1BF57F7F8A2BD86EBF573B3C2BF45758B2C5805CB5"),
    ("c2d3fdeffa839418.compute.dxil","8789C1873EC8883A9BE0C8D510F79C37EADB5E5A882EC5361B36B082511E04E6"),
    ("c2d3fdeffa839418.compute.views","88DE9A33971C12D67111E4393DC358D1195A679B488DC97F37F0BBD1C95DBFC3"),
    ("c3f65a5eb6b8cbb3.pixel.dxil","DC24A4BBA3C202483FC2753FC00FFDAAFE65B8F95B5F1A76AFE3AA12BADC02A3"),
    ("c4183d3cbee28e8e.compute.dxil","3C5890BB1CD0FCEE08211BF8DA4CCB30EFF90F8BF296588BB47AE43C5B9972F9"),
    ("c44697c4f620d86e.compute.dxil","27956A425722C1558879FC36B33493A3936A8941F30BBC03ADF9CBF6EE109EBD"),
    ("c44697c4f620d86e.compute.views","A7BA78180833B496085A59299D7B3CC6F94AC833F6E0676CBA60761AB9B0F0A4"),
    ("ca91c1392fd098a4.compute.dxil","7C9F1A8AB6BB4917084CD5576C46830DF8729CBA4E4ED305B624AAC0743CCEB3"),
    ("ca91c1392fd098a4.compute.views","46791609A63699E676C3C0321528CFDD95D622ED2A736A83B06AAC08AFA58BDE"),
    ("caf96a3229145fa6.compute.dxil","9769002AD14F7436CEE667D8930AD2642D947B25CB34CE4D2A1DF30D234ECAAF"),
    ("caf96a3229145fa6.compute.views","090D63A6DCD101BFC55981ABD0F462F12AA185A3F38498C21FDEAE2E723F83C3"),
    ("d3c330847c597f3c.compute.dxil","BA243058A6C4D6B6089D907252B9A36DECE4FE0B92F0F396A715A9575BE106FD"),
    ("d50c03da6d935d87.compute.dxil","9F103971DBB5B1BB76DBF4E27103A393E36A8039E439BB2E90FB9495BEA9717D"),
    ("d50c03da6d935d87.compute.views","501409AD5B1E97399FDF86C1B163E9CFD5FD8C057C6BCAE949A1AE6108E5B6EE"),
    ("d5f6125b52723fc9.compute.dxil","7C9F1A8AB6BB4917084CD5576C46830DF8729CBA4E4ED305B624AAC0743CCEB3"),
    ("d5f6125b52723fc9.compute.views","FCA72DF707D143AB68051297672AB981236D9B47B4ECD957CB1E6ED585835D76"),
    ("d72397c79be4bd1a.compute.dxil","A827029CA6F8D02DE5772995A7E3700DC4053CEE21FF5C8AE8A0B7B8116C21C9"),
    ("dbdbf36298727135.compute.dxil","684CC97C4F68AF9533A0DF8F5D7D57760680D382D99A328F3763B73E8C129946"),
    ("dbdbf36298727135.compute.interface","D2A68657EB4E9B034A15B8EE5A6249CD0091AE5D1397D9613E65CC39F8B919E8"),
    ("dbdbf36298727135.compute.views","8FC2BE7D727C1305401F3636E2AF3D63C8BBDDBA60F74EE2BD6022B780596D08"),
    ("e4a9f58e3acfcf7b.compute.dxil","8D6546187852F99874B7E4A0416EAE2C608726E002443471658DF3B4019E60C0"),
    ("e4a9f58e3acfcf7b.compute.interface","7F318032E5F6A62EB156563074D8ED66BCF99A68D4FED2962250DAE683037124"),
    ("e732a8b4bea4c0dd.vertex.dxil","2821FC20432B62656F896153FAB3082260C3C4B81D81A0F49EB928D7AF1656F1"),
    ("e8c962358d862e3f.compute.dxil","14B31D89943AC3BA80F6F233ACAA4551F8E0532D5D61BD2F419091957EB75572"),
    ("e8c962358d862e3f.compute.views","35C0FF6F8EC48A7EB8FA82281441A835A5DA5E3095049FF4802B1BD0411A3C0F"),
    ("e9c39e7efe3c508d.compute.dxil","F6B59CE81757ED564408728C0B44EC70558C9C95D13FEFF9944E6F8C59222C1E"),
    ("e9c39e7efe3c508d.compute.views","C30C2AD58A1892E8745C9B3F8C02B47004A3C4ED7C2D766A2A948559C3A151B7"),
    ("eae3498e6553afa8.compute.dxil","2B87107DB60CF563E7187A483EEFB7D761627F97006E88DC28304A82C062BA68"),
    ("ecbdc68c0c21db6f.compute.dxil","314D9424DC424045974061580182B53FA41487D674FF37D192E66FE2C9C38892"),
    ("f0c91b4d2578f5bf.compute.dxil","D9B3FA144621F6EB3C85A4093662E737D3B8C58D5346B0714EA4DED08C9B336B"),
    ("f22a76fcb967ee59.compute.dxil","03CE59015DE41EE5FF050F09A8CA650825616088A5A6E5CC76F23B6597E4739F"),
    ("f22a76fcb967ee59.compute.views","1565712AF5FDB73179514B98D63CD0C099867ED5B3F7BA0074BB244FEF00BC7F"),
    ("f607780aa8e502d0.compute.dxil","33FCE96B0C054C9D1F43D0D3D04814A18ED43AC88250E75A38059279D0639133"),
    ("f607780aa8e502d0.compute.views","9CED871622A18C9F3EA08C9330A322E39C6338052072515118BB25D2CBBC5022"),
    ("f656e96a62bb116b.compute.dxil","29AD94593890C8AFE97669626943EEB07F59826EDE249D56146667B2446DD923"),
    ("f656e96a62bb116b.compute.views","4B3BD30493F945082E3D939A41CBC48DF9BB8498BACA0D91B9F010B3FBE33645"),
    ("f76abe011ea678b3.compute.dxil","7357A5D9A47E6CAC913560451A0B63C9AAAA88B9CAEAB0F420AD92E5253CD625"),
    ("f76abe011ea678b3.compute.views","26B560E741DF596114DC81CF5B8374F3226443172B716A143579AC6824868618"),
    ("f841ad74ec6e7367.mesh.dxil","18C16C7256C004B82F6E68F6F287E9C383F10E4D8F27A9A4DEC153D9E4F8AD85"),
    ("fb515ca95d694c18.compute.dxil","B4019E2461185D53154074D2B7AAEC26C194260E14A7051E979F67008F4BFFA1"),
    ("fb515ca95d694c18.compute.views","E25E31D21F0E1432138BEB36C2FAFD4605BBF469C2BFB2D85E0FAE2EB1C5E25D"),
    ("ffd9788ba9fec033.compute.dxil","8F8C7AE9B8C26007CAD4CD7EA9FF2737F7B79B86C25E232AD840804E6F0B54E9"),
    ("ffd9788ba9fec033.compute.views","C0EF0CC6C2CFC7F986B51F9EB8686889E66981E27EB6959A2FD0B0CC732F6488"),
];


#[test]
fn arc9_window_probe_isolated() {
    let x = Experiment::parse([std::ffi::OsString::from("--arc-window-visibility")]);
    let mut command = Command::new("never-executed");
    let exe = Path::new("not-needed.exe");
    x.apply(&mut command, exe, false).unwrap();
    let env: Values = command.get_envs().map(|(k,v)| (k.to_str().unwrap().into(),v.unwrap().to_str().unwrap().into())).collect();
    assert_eq!(env["LARP_ARC_WINDOW_VISIBILITY"], "1");
    assert_eq!(env["LARP_D3D12_DRED"], "compute");
    assert_eq!(env["LARP_ARC_ALLOCATOR_PER_LIST"], "1");
    assert!(x.apply(&mut command, exe, true).is_err());
    for other in [Experiment{shared:true,..x},Experiment{without_dred:true,..x},Experiment{shadow_sync:true,..x}] {
        assert!(other.apply(&mut command, exe, false).is_err());
    }
}

#[test]
fn arc9_six_workers_for_full_preload_and_two_in_world() {
    let dir = tempfile::tempdir().unwrap();
    for lazy in [false, true] {
        let mut cfg=Config::default();
        cfg.launch.lazy_pipelines=lazy;
        cfg.paths.data_dir=dir.path().join("data");
        let mut cmd=Command::new("dry-run");
        cmd.env("LARP_IN_WORLD_PIPELINE_WORKERS", "6");
        profile(&mut cmd,&cfg,&Values::new()).unwrap();
        assert!(cmd.get_envs().any(|(k,v)| k=="LARP_PIPELINE_WORKERS" && v==Some(std::ffi::OsStr::new("6"))));
        assert!(cmd.get_envs().any(|(k,v)| k=="LARP_IN_WORLD_PIPELINE_WORKERS" && v==Some(std::ffi::OsStr::new("2"))));
    }
}

#[test]
fn arc9r_proven_demand_only() {
    let v:Values=serde_json::from_str(DIRECT).unwrap();
    let keys=v["LARP_ARC_PRELOAD_KEYS"].split(',').collect::<std::collections::BTreeSet<_>>();
    assert_eq!(keys.len(),18);
    for k in ["b7a4cfc472701b66c32ee801143c0343","9e218ff8c4e48e13c4f29721247d0703","be3eefec954712f07f3f0946ddfe5bb5"] {
        assert!(keys.contains(k));
    }
    assert_eq!(v["LARP_PIPELINE_WORKERS"],"6");
    assert_eq!(v["LARP_IN_WORLD_PIPELINE_WORKERS"],"2");
}

#[test]
fn arc_xess_all_modes_and_d3d_debug_opt_in() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::default();
    cfg.paths.data_dir = dir.path().join("data");
    for (mode, expected) in [("quality", "0.6666667"), ("balanced", "0.58"), ("performance", "0.5")] {
        let picture = Values::from([("upscaler".into(), "xess".into()), ("upscaler_mode".into(), mode.into())]);
        let mut cmd = Command::new("dry-run");
        cmd.env("LARP_FSR_PATH", "stale");
        profile(&mut cmd, &cfg, &picture).unwrap();
        let envs: Values = cmd
            .get_envs()
            .filter_map(|(k, v)| Some((k.to_str()?.into(), v?.to_str()?.into())))
            .collect();
        assert_eq!(envs["LARP_UPSCALER"], "xess");
        assert_eq!(envs["LARP_UPSCALER_SCALE"], expected);
        assert!(!envs.contains_key("LARP_FSR_PATH"));
    }
    // Optional Frame Generation: off by default, opt-in for XeSS FG or FSR FG.
    for (provider, mode, expect_xefg) in [("xess", "2x", Some("2")), ("xess", "4x", Some("4")), ("fsr", "2x", None)] {
        let picture = Values::from([
            ("upscaler".into(), "xess".into()),
            ("upscaler_mode".into(), "quality".into()),
            ("frame_generation".into(), mode.into()),
            ("frame_generator".into(), provider.into()),
        ]);
        let mut cmd = Command::new("dry-run");
        profile(&mut cmd, &cfg, &picture).unwrap();
        let envs: Values = cmd
            .get_envs()
            .filter_map(|(k, v)| Some((k.to_str()?.into(), v?.to_str()?.into())))
            .collect();
        assert_eq!(envs["LARP_FRAME_GENERATION"], mode);
        assert_eq!(envs["LARP_FRAME_GENERATOR"], provider);
        assert_eq!(envs.get("LARP_XESS_FG").map(String::as_str), expect_xefg);
    }
    let dbg = Experiment::parse([std::ffi::OsString::from("--arc-d3d-debug")]);
    let mut cmd = Command::new("dry-run");
    dbg.apply(&mut cmd, Path::new("test.exe"), false).unwrap();
    assert!(cmd.get_envs().any(|(k, v)| k == "LARP_D3D12_DEBUG" && v == Some(std::ffi::OsStr::new("1"))));
}

#[test]
fn vk04_list_progress_isolated_dx12_only() {
    let flag="--arc-list-progress";
    let probe=Experiment::parse([flag.into()]);
    let off=Values::from([("frame_generation".into(),"off".into())]);
    let command=|| {
        let mut child=Command::new("never-executed");
        base_environment(&mut child,false).unwrap();
        child
    };
    let has_marker=|c:&Command|c.get_envs().any(|(k,v)|k=="LARP_ARC_LIST_PROGRESS"
        && v.is_some_and(|s|s=="list-end-v1"));
    let mut normal=command();
    Experiment::default().vk_trial(&mut normal,false,&off,false).unwrap();
    assert!(!has_marker(&normal));
    let mut shaders=Command::new("never-executed");
    shader_profile(&mut shaders).unwrap();
    assert!(!has_marker(&shaders));
    assert!(probe.progress);
    assert!(probe.passive_profile(&off).is_err());
    probe.vk_trial(&mut normal,false,&off,false).unwrap();
    assert!(has_marker(&normal));
    assert!(probe.vk_trial(&mut command(),true,&off,false).is_err());
    assert!(probe.vk_trial(&mut command(),false,&off,true).is_err());
    assert!(probe.vk_trial(&mut command(),false,&Values::new(),false).is_err());
    for value in ["default","2x","4x"] {
        let p=Values::from([("frame_generation".into(),value.into())]);
        assert!(probe.vk_trial(&mut command(),false,&p,false).is_err());
    }
    for (k,v) in [("LARP_ARC_LIST_BUDGET","768"),("LARP_D3D12_DRED","1"),
            ("LARP_ARC_REMOVAL_WATCH","0"),("LARP_GRAPHICS_API","vulkan")] {
        let mut cmd=command();
        cmd.env(k,v);
        assert!(probe.vk_trial(&mut cmd,false,&off,false).is_err());
        assert!(!has_marker(&cmd));
    }
    let mut vk=command();
    vk.env("LARP_GRAPHICS_API","vulkan").env("VKD3D_CONFIG",crate::process::VK_CONFIG)
        .env("VKD3D_DISABLE_EXTENSIONS","VK_EXT_descriptor_buffer");
    assert!(probe.vk_trial(&mut vk,false,&off,false).is_err());
    for other in [flag,"--arc-bridge-args","--arc-bridge-scan","--arc-dred-on","--arc-allocator-shared",
            "--arc-vk-workers=642","--arc-shadow-sync","--arc-diag","--arc-d3d-debug"] {
        let mixed=Experiment::parse([flag.into(),other.into()]);
        assert!(mixed.vk_trial(&mut command(),false,&off,false).is_err());
    }
}

#[test]
fn dx10_resolve_does_not_mix_with_arguments_or_vulkan() {
    let flag="--arc-bridge-resolve";
    let probe=Experiment::parse([flag.into()]);
    let mut picture=Values::from([("frame_generation".into(),"off".into()),("upscaler".into(),"xess".into()),
        ("upscaler_mode".into(),"balanced".into())]);
    let command=|| {
        let mut cmd=Command::new("never-executed");
        base_environment(&mut cmd,false).unwrap();
        cmd
    };
    let mut child=command();
    assert!(probe.passive_profile(&picture).is_err());
    probe.vk_trial(&mut child,false,&picture,false).unwrap();
    let env:Values=child.get_envs().filter_map(|(k,v)|Some((k.to_str()?.into(),v?.to_str()?.into()))).collect();
    assert_eq!(env["LARP_ARC_BRIDGE_RESOLVE"],"tiled-v1");
    assert_eq!(env["LARP_ARC_BRIDGE_ROWS"],"9398-v3");
    assert_eq!(env["LARP_IN_WORLD_PIPELINE_WORKERS"],"2");
    assert_eq!(env["LARP_ARC_LIST_BUDGET"],"512");
    assert!(!env.contains_key("LARP_ARC_LIST_PROGRESS"));
    assert!(!env.contains_key("LARP_ARC_BRIDGE_ARGS"));
    for other in ["--arc-bridge-scan","--arc-bridge-args","--arc-list-progress",flag] {
        let mixed=Experiment::parse([flag.into(),other.into()]);
        assert!(mixed.vk_trial(&mut command(),false,&picture,false).is_err());
    }
    let mut vk=command();
    vk.env("LARP_GRAPHICS_API","vulkan").env("VKD3D_CONFIG",crate::process::VK_CONFIG)
        .env("VKD3D_DISABLE_EXTENSIONS","VK_EXT_descriptor_buffer");
    assert!(probe.vk_trial(&mut vk,false,&picture,false).is_err());
    picture.insert("upscaler_mode".into(),"quality".into());
    assert!(probe.vk_trial(&mut command(),false,&picture,false).is_err());
}
