//! Local, optional B580 comparison. Only the paired build accepts the reference.
//! No download, external shell, shader fallback or migration of writable caches.
use crate::{
    config::{self, Config, GAME_EXE},
    process, runtimes,
    settings::Values,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const PIN: Option<&str> = option_env!("ARC_BM_MANIFEST");
const EXE: &str = "f8100bce0492b5064434096467592a2e3f35f8737029a070ee1ed2d6b3a55c45";

pub fn paired() -> bool {
    PIN.is_some()
}

#[derive(Deserialize)]
struct Bundle {
    engine: PathBuf,
    data: PathBuf,
    cache: PathBuf,
    shaders: PathBuf,
    files: Values,
    variants: Values,
}

fn check_tree(dir: &Path, expected: &Values, root: &Path) -> Result<usize> {
    let mut seen = 0;
    for item in fs::read_dir(dir)? {
        let item = item?;
        let path = item.path();
        let ty = item.file_type()?;
        ensure!(!ty.is_symlink(), "Link inesperado no motor de referência");
        if ty.is_dir() {
            seen += check_tree(&path, expected, root)?;
        } else {
            let rel = path.strip_prefix(root)?.to_string_lossy();
            let digest = expected
                .get(rel.as_ref())
                .context("Arquivo extra no motor Battlemage")?;
            ensure!(
                runtimes::hash(fs::File::open(&path)?)?.eq_ignore_ascii_case(digest),
                "Arquivo Battlemage divergente: {}",
                path.display()
            );
            seen += 1;
        }
    }
    Ok(seen)
}

fn check_bundle(root: &Path, pin: &str) -> Result<Bundle> {
    let data = fs::read(root.join("Battlemage.json"))?;
    ensure!(
        runtimes::hash(&data[..])?.eq_ignore_ascii_case(pin),
        "Manifesto Battlemage divergente"
    );
    let bundle: Bundle = serde_json::from_slice(&data)?;
    ensure!(
        bundle
            .files
            .get("larp.exe")
            .is_some_and(|v| v.eq_ignore_ascii_case(EXE))
            && bundle.shaders.join("intel").is_dir()
            && !bundle.variants.is_empty(),
        "O motor não corresponde ao Battlemage v0.6.1-test validado"
    );
    for (dir, hashes) in [
        (&bundle.engine, &bundle.files),
        (&bundle.shaders, &bundle.variants),
    ] {
        ensure!(
            check_tree(dir, hashes, dir)? == hashes.len(),
            "Pacote Battlemage incompleto"
        );
    }
    Ok(bundle)
}

fn separate(paths: &[PathBuf]) -> Result<()> {
    let resolved = paths
        .iter()
        .map(fs::canonicalize)
        .collect::<std::io::Result<Vec<_>>>()?;
    for (i, a) in resolved.iter().enumerate() {
        for b in &resolved[..i] {
            ensure!(
                !a.starts_with(b) && !b.starts_with(a),
                "Pastas de dados ou caches sobrepostas"
            );
        }
    }
    Ok(())
}

fn original(cfg: &Config, bundle: &Bundle) -> Command {
    let mut child = process::command(bundle.engine.join("larp.exe"));
    child
        .current_dir(&bundle.engine)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("LARP_")
        {
            child.env_remove(key);
        }
    }
    child
        .env("LARP_GAME_DIR", &cfg.paths.game_dir)
        .env("LARP_DATA_DIR", &bundle.data)
        .env("LARP_CACHE_DIR", &bundle.cache)
        .env("LARP_SHADER_REPLACE", &bundle.shaders)
        .env("LARP_RESOLUTION", "1920x1080")
        .arg("run")
        .arg(cfg.paths.game_dir.join(GAME_EXE))
        .args(["--execute", "--console", "series-s", "--", "-skipToIIS"]);
    child
}

pub fn prepare(cfg: &Config, root: &Path) -> Result<Command> {
    let bundle = check_bundle(
        root,
        PIN.context("O motor Battlemage não acompanha esta edição")?,
    )?;
    config::validate_path("gameDir", &cfg.paths.game_dir)?;
    separate(&[
        cfg.paths.cache_dir.clone(),
        cfg.paths.data_dir.clone(),
        bundle.cache.clone(),
        bundle.data.clone(),
    ])?;
    ensure!(
        bundle.data.join("7952987A/settings.ini").is_file(),
        "Perfil Battlemage ausente"
    );
    Ok(original(cfg, &bundle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paired_b580_with_own_cache_and_only_reference_overrides() {
        let Some(pin) = PIN else { return };
        let root = PathBuf::from(std::env::var_os("ARC_BM_PROOF").unwrap());
        let cfg: Config =
            serde_json::from_slice(&fs::read(root.join("perfil.json")).unwrap()).unwrap();
        assert!(check_bundle(&root, "wrong").is_err());
        let b = check_bundle(&root, pin).unwrap();
        let cmd = prepare(&cfg, &root).unwrap();
        assert_eq!(cmd.get_program(), b.engine.join("larp.exe").as_os_str());
        let env: Values = cmd
            .get_envs()
            .filter_map(|(k, v)| Some((k.to_str()?.into(), v?.to_str()?.into())))
            .collect();
        assert_eq!(env.len(), 5);
        assert_eq!(env["LARP_RESOLUTION"], "1920x1080");
        assert_eq!(Path::new(&env["LARP_CACHE_DIR"]), b.cache);
        assert_eq!(
            cmd.get_args().skip(2).collect::<Vec<_>>(),
            ["--execute", "--console", "series-s", "--", "-skipToIIS"]
        );
        let mut bad = cfg.clone();
        bad.paths.cache_dir = b.cache;
        assert!(prepare(&bad, &root).is_err());
    }

    #[test]
    fn profile_matches_initial_b580_settings() {
        let spec: serde_json::Value =
            serde_json::from_str(include_str!("../../src/battlemage.json")).unwrap();
        let patch: Values = serde_json::from_value(spec["picture"].clone()).unwrap();
        assert_eq!(patch.len(), 39);
        assert_eq!(patch["taa"], "2");
        assert_eq!(patch["lod_scale"], "1");
        assert_eq!(patch["global_illumination_quality"], "high");
        assert_eq!(patch["frame_generation"], "off");
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(crate::settings::save(tmp.path(), &patch).unwrap(), patch);
        assert_eq!(crate::settings::load(tmp.path()).unwrap(), patch);
        assert!(
            !crate::settings::read_optional(&crate::settings::path(tmp.path()))
                .unwrap()
                .contains("object_detail_distance")
        );
    }
}

// BM2 uses an Akito-built D3D12 backend. The reference and DX11V remain
// separate programs. Never feed DX11V queue or translation overrides to BM2.
const NATIVE: Option<&str> = option_env!("ARC_BM2_MANIFEST");
const BM4: Option<&str> = option_env!("ARC_BM4_MANIFEST");

// Select only on the verified B580, before choosing the command. Both Play
// and Warm get the same executable, shader root and cache namespace.
fn choose_bm4(pinned: bool, b580: bool, rollback: bool) -> bool {
    pinned && b580 && !rollback
}

#[cfg(test)]
fn bm4_dir(base: &Path, pin: &str) -> Result<PathBuf> {
    let raw = fs::read(base.join("BM4.json"))?;
    ensure!(runtimes::hash(&raw[..])?.eq_ignore_ascii_case(pin), "Manifesto BM4 divergente");
    let files: Values = serde_json::from_slice(&raw)?;
    let dir = base.join("bm4-dx12");
    ensure!(
        !dir.is_symlink() && files.contains_key("AkitoXArcBM4.exe")
            && check_tree(&dir, &files, &dir)? == files.len(),
        "Pacote DX12 BM4 incompleto ou divergente. Use a opção de retorno à BM2."
    );
    Ok(dir)
}

// One choice for the entire DX12 process. Keep raw driver and QA environment
// variables out of the child. Never enable coarse groups through this path.
fn bm4_counters(request: Option<&str>) -> &'static str {
    match request {
        Some("2048") => "fine2048",
        Some("4096") => "fine4096",
        Some("8192") => "fine8192",
        _ => "fine",
    }
}

// Adaptive worker scaling across CPU topologies (Intel Core / Core Ultra & AMD Ryzen):
// - 8C/16T (validated i7-10700K + B580 sweet spot): defer=6, preload=6
// - Lower-core CPUs (4C/4T, 6C/6T, 4C/8T, 6C/12T): scaled down to prevent oversubscription
// - High-core CPUs (10C/20T..16C/32T+): defer capped at 8 (upstream lock contention cap), preload at 6
fn host_logical_cpus() -> usize {
    std::thread::available_parallelism().map_or(8, |n| n.get())
}

fn defer_threads(cpus: usize) -> usize {
    match cpus {
        0..=2 => 1,
        3..=4 => 2,
        5..=6 => 3,
        7..=8 => 4,
        9..=12 => 5,
        13..=16 => 6,
        _ => 8,
    }
}

fn preload_threads(cpus: usize) -> usize {
    (cpus / 2).clamp(2, 6)
}

// Verified Series S B580 rendering options, shared by warm and play.
const W11: &[(&str, &str)] = &[
    ("LARP_COPY_MEMO", "1"),
    ("LARP_PIPELINE_WAIT_MS", "8"),
    ("LARP_PIPELINE_MAX_SKIPS", "16"),
    ("LARP_DSTORAGE_BARRIER_PRIO", "1"),
    ("LARP_DSTORAGE_SHIELD", "1"),
    ("LARP_LIST_CUT", "192"),
    ("VODKA_SCOPED_BARRIERS", "0"),
    ("LARP_PACK_COPIES", "0"),
    ("AKITO_BM4_PACK", "hybrid"),
    ("AKITO_BM4_MESH_HISTORY", "1"),
    ("AKITO_BM4_ADMIT", "prepared"),
    ("AKITO_BM4_MESH_WEIGHT", "shadow"),
    ("AKITO_BM4_BATCH_POOL", "expand"),
    ("AKITO_BM4_NATIVE_BUFFERS", "3"),
    ("AKITO_BM4_XMEM", "prune"),
    ("AKITO_BM4_TRANSITIONS", "adjacent"),
    ("AKITO_BM4_SPILL", "empty"),
    ("AKITO_BM4_DESC_WAIT", "yield4"),
    ("AKITO_BM4_B580_SCATTER", "wide32"),
    ("AKITO_BM4_VIDEO_UPLOAD", "1"),
    ("AKITO_BM4_SCATTER_PLAN", "linear"),
    ("AKITO_BM4_INDIRECT_WARM", "bounded"),
    ("AKITO_BM4_DESCRIPTOR_WALK", "views"),
    ("AKITO_BM4_OPENING_LISTS", "128"),
    ("AKITO_BM4_SHARPEN_WARM", "hdr")
];
// Verified W18B + W21 CPU/D3D12 submission & deferred command-list options (B580 DX12).
const W21: &[(&str, &str)] = &[
    ("LARP_OPT_RECORD_PRIORITY", "1"),
    ("LARP_OPT_DRAW_BIND", "1"),
    ("AKITO_BM4_FEED_REUSE", "1"),
    ("LARP_DEFER_LISTS", "1")
];
const QUIET: &[(&str, &str)] = &[
    ("LARP_SESSION_WATCH", "0"),
    ("LARP_D3D12_DEBUG", "0"),
    ("LARP_D3D12_GBV", "0"),
    ("LARP_D3D12_DRED", "0")
];
fn apply_bm4(command: &mut Command, request: Option<&str>) {
    command
        .env("AKITO_BM4_DESCRIPTORS", bm4_counters(request))
        .env("AKITO_BM4_PREP", "relay")
        .env("AKITO_BM4_LATE_MOST", "1024")
        .env("AKITO_BM4_CUT_REFS", "shared")
        .env("LARP_QUEUE_COALESCE", "1")
        .env("AKITO_BM4_COALESCE_MAX", "256")
        .env("AKITO_BM4_PIECES_IN_PLACE", "1")
        .env("AKITO_BM4_TEX_STREAM_OPT", "1")
        .env("AKITO_BM4_VIEW_CACHE_HOST_KEY", "1")
        .env("AKITO_BM4_SKIP_TITLE_CLWB", "1")
        .env("AKITO_BM4_SKIP_YIELD", "1")
        .env("AKITO_BM4_PARALLEL", "combined")
        .env("AKITO_BM4_COALESCE_TEX_SENDS", "obj")
        .env("LARP_HEAP_DIRECT", "1")
        .env("LARP_OBJECT_DIRECT", "1")
        .env("AKITO_BM4_SENDPREP_MIN", "off");
}

#[cfg(test)]
#[test]
fn bm4_individual_counter_requests_only_change_the_map() {
    for (value, expected) in [
        (None, "fine"),
        (Some("1024"), "fine"),
        (Some("2048"), "fine2048"),
        (Some("4096"), "fine4096"),
        (Some("8192"), "fine8192"),
        (Some("4096 "), "fine"),
        (Some("8"), "fine"),
        (Some("four"), "fine"),
        (Some("eight"), "fine"),
        (Some("fine8192"), "fine"),
        (Some("0"), "fine"),
    ] {
        let mut cmd = Command::new("unused");
        apply_bm4(&mut cmd, value);
        let env: Values = cmd.get_envs()
            .filter_map(|(key, val)| Some((key.to_str()?.into(), val?.to_str()?.into())))
            .collect();
        assert_eq!(env.len(), 16);
        assert_eq!(env["AKITO_BM4_DESCRIPTORS"], expected);
        assert_eq!(env["AKITO_BM4_PREP"], "relay");
        assert_eq!(env["AKITO_BM4_LATE_MOST"], "1024");
        assert_eq!(env["AKITO_BM4_COALESCE_TEX_SENDS"], "obj");
        assert_eq!(env["LARP_HEAP_DIRECT"], "1");
        assert_eq!(env["LARP_OBJECT_DIRECT"], "1");
        assert_eq!(env["AKITO_BM4_SENDPREP_MIN"], "off");
        assert!(!env.contains_key("AKITO_BM4_PACK"));
    }
}

#[cfg(test)]
#[test]
fn bm4_profile_is_pinned_b580_only_and_reversible() {
    for value in 0..8 {
        assert_eq!(choose_bm4(value & 1 != 0, value & 2 != 0, value & 4 != 0), value == 3);
    }
    let mut cmd = Command::new("unused");
    apply_bm4(&mut cmd, None);
    let keys: Values = cmd.get_envs().filter_map(|(k,v)|Some((k.to_str()?.into(),v?.to_str()?.into()))).collect();
    assert_eq!(keys.len(), 16);
    assert_eq!(keys["AKITO_BM4_DESCRIPTORS"],"fine");
    assert_eq!(keys["AKITO_BM4_PREP"],"relay");
    assert_eq!(keys["AKITO_BM4_COALESCE_TEX_SENDS"],"obj");
    assert_eq!(keys["LARP_HEAP_DIRECT"],"1");
    assert_eq!(keys["LARP_OBJECT_DIRECT"],"1");
    assert_eq!(keys["AKITO_BM4_SENDPREP_MIN"],"off");
    assert!(!keys.contains_key("AKITO_BM4_PACK"));
}

#[cfg(test)]
#[test]
fn bm4_reject_unknown_files_and_wrong_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let dir = root.join("bm4-dx12");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("AkitoXArcBM4.exe"), b"fixture").unwrap();
    let digest = runtimes::hash(&b"fixture"[..]).unwrap();
    let manifest = serde_json::to_vec(&serde_json::json!({"AkitoXArcBM4.exe":digest})).unwrap();
    fs::write(root.join("BM4.json"),&manifest).unwrap();
    let pin = runtimes::hash(&manifest[..]).unwrap();
    assert_eq!(bm4_dir(root, &pin).unwrap(),dir);
    assert!(bm4_dir(root, "wrong").is_err());
    fs::write(dir.join("extra"), b"x").unwrap();
    assert!(bm4_dir(root, &pin).is_err());
}

pub fn integrated() -> bool {
    NATIVE.is_some()
}

pub fn use_native(cfg: &Config, kind: process::Kind) -> bool {
    integrated()
        && cfg.launch.graphics_api == "dx12"
        && !cfg.launch.legacy_dx12
        && matches!(kind, process::Kind::Play | process::Kind::Shaders)
}

#[derive(Deserialize)]
struct NativeFiles {
    files: Values,
}

fn native_files(root: &Path) -> Result<NativeFiles> {
    let data = fs::read(root.join("BM2.json"))?;
    let pin = NATIVE.context("Pacote BM2 ausente")?;
    ensure!(
        runtimes::hash(&data[..])?.eq_ignore_ascii_case(pin),
        "Manifesto BM2 inválido"
    );
    let manifest: NativeFiles = serde_json::from_slice(&data)?;
    let engine = root.join("dx12");
    ensure!(
        !engine.is_symlink() && !manifest.files.is_empty()
            && engine.join("shader-replace/intel").is_dir()
            && check_tree(&engine, &manifest.files, &engine)? == manifest.files.len(),
        "Pacote DX12 BM2 incompleto. Nenhum núcleo alternativo foi iniciado."
    );
    Ok(manifest)
}

// When every PSO was found in the read-only store the ordinary writer
// never creates its local subdirectory. The native manifest can be the
// first write. Prepare only empty, scoped directories, never a cache file.
#[cfg(test)]
fn prepare_local_manifests(cache: &Path, reference: &Path) -> Result<()> {
    let scopes = reference.join("pipelines");
    if !scopes.is_dir() {
        return Ok(());
    }
    let private = cache.join("pipelines");
    fs::create_dir_all(&private)?;
    separate(&[private.clone(), reference.to_owned()])?;
    for item in fs::read_dir(scopes)? {
        let item = item?;
        if !item.file_type()?.is_dir() {
            continue;
        }
        let name = item.file_name();
        let Some((gpu, driver)) = name.to_str()
            .and_then(|s| s.strip_prefix("blobs-windows-v1-"))
            .and_then(|s| s.strip_suffix("-plain"))
            .and_then(|s| s.split_once('-')) else { continue };
        if gpu.len() != 64 || driver.len() != 16
            || !gpu.bytes().chain(driver.bytes()).all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let local = private.join(&name);
        fs::create_dir_all(&local)?;
        ensure!(
            fs::canonicalize(&local)?.parent() == Some(fs::canonicalize(&private)?.as_path()),
            "Pasta de cache BM2 fora do diretório local"
        );
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn bm2_first_manifest_has_a_private_directory_before_the_first_pso_write() {
    let tmp = tempfile::tempdir().unwrap();
    let reference = tmp.path().join("ref");
    let cache = tmp.path().join("local");
    let key = format!("blobs-windows-v1-{}-002000000065242d-plain", "a".repeat(64));
    let src = reference.join("pipelines").join(&key);
    let dst = cache.join("pipelines").join(&key);
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("warm-manifest-v1.bin"), b"reference").unwrap();
    for invalid in [key.replace("plain", "pix"), key.replace("0020", "x020"), "blobs".into()] {
        fs::create_dir_all(reference.join("pipelines").join(invalid)).unwrap();
    }
    prepare_local_manifests(&cache, &reference).unwrap();
    assert_eq!(fs::read_dir(cache.join("pipelines")).unwrap().count(), 1);
    assert_eq!(fs::read_dir(&dst).unwrap().count(), 0);
    fs::write(dst.join("warm-manifest-v1.bin"), b"local").unwrap();
    prepare_local_manifests(&cache, &reference).unwrap();
    assert_eq!(fs::read(src.join("warm-manifest-v1.bin")).unwrap(), b"reference");
    assert_eq!(fs::read(dst.join("warm-manifest-v1.bin")).unwrap(), b"local");
}

// Windows can start the same file with a different case or slash spelling.
// The pipeline identity uses literal bytes, including LARP_SHADER_REPLACE.
// Use the spelling on disk without the extended drive prefix for the DX12 engine.
fn engine_dir(root: &Path) -> Result<PathBuf> {
    let folder = fs::canonicalize(root.join("dx12"))?;
    #[cfg(windows)]
    if let Some(path) = folder.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        if path.as_bytes().get(1) == Some(&b':') {
            return Ok(PathBuf::from(path));
        }
    }
    Ok(folder)
}

#[cfg(all(test, windows))]
#[test]
fn bm3_manifest_spelling_matches_from_lowercase_shortcut() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("Akito-Test-BM3");
    fs::create_dir_all(home.join("dx12")).unwrap();
    let alternate = PathBuf::from(home.to_string_lossy().to_lowercase().replace('\\', "/"));
    let standard = engine_dir(&home).unwrap();
    assert!(standard.ends_with(r"Akito-Test-BM3\dx12"));
    assert!(!standard.to_string_lossy().starts_with(r"\\?\"));
    assert_eq!(engine_dir(&alternate).unwrap(), standard);
}

// Isolated Series X reproduction of the boats above the bridge. This is a
// request for one process only. No settings.ini or permanent profile change.
pub fn original_step_once(
    child: &mut Command,
    cfg: &Config,
    kind: process::Kind,
    reference: bool,
) -> Result<()> {
    ensure!(
        !reference && kind == process::Kind::Play && use_native(cfg, kind)
            && crate::console_profiles::active(cfg) == crate::console_profiles::Profile::X,
        "O teste de movimento exige Series X no DX12 integrado."
    );
    // Battlemage v0.6.1-test recognizes 'off' as the original 1/15 s timer.
    // Its pipeline manifest excludes this runtime-only switch.
    child.env("LARP_MAX_STEP_MS", "off");
    Ok(())
}

#[cfg(test)]
fn portable_fixture() -> (PathBuf, tempfile::TempDir, Config) {
    let root = PathBuf::from(std::env::var_os("ARC_PACKAGE_ROOT").expect("set ARC_PACKAGE_ROOT for packaged tests"));
    let tmp = tempfile::tempdir().unwrap();
    crate::initialize_public(tmp.path()).unwrap();
    let mut cfg = Config::load(tmp.path()).unwrap();
    cfg.paths.game_dir = tmp.path().join("fixture");
    fs::create_dir_all(&cfg.paths.game_dir).unwrap();
    fs::write(cfg.paths.game_dir.join(GAME_EXE), b"fixture only").unwrap();
    cfg.paths.larp_exe = root.join("AkitoXArcCore.exe");
    cfg.paths.bindings.clear();
    (root,tmp,cfg)
}

#[cfg(test)]
#[test]
fn bm3_series_x_boat_test_changes_only_timer_and_does_not_persist() {
    if !integrated() { return; }
    use process::Kind;
    let (root, _temp, mut cfg) = portable_fixture();
    let mut invalid = Command::new("never-run");
    assert!(original_step_once(&mut invalid, &cfg, Kind::Play, false).is_err());
    cfg.launch.console = "series-x".into();
    assert!(original_step_once(&mut invalid, &cfg, Kind::Shaders, false).is_err());
    assert!(original_step_once(&mut invalid, &cfg, Kind::Play, true).is_err());
    cfg.launch.console_pro = true;
    assert!(original_step_once(&mut invalid, &cfg, Kind::Play, false).is_err());
    cfg.launch.console_pro = false;
    cfg.launch.legacy_dx12 = true;
    assert!(original_step_once(&mut invalid, &cfg, Kind::Play, false).is_err());
    cfg.launch.legacy_dx12 = false;
    cfg.launch.graphics_api = "vulkan".into();
    assert!(original_step_once(&mut invalid, &cfg, Kind::Play, false).is_err());
    assert!(invalid.get_envs().next().is_none());
    cfg.launch.graphics_api = "dx12".into();
    let snapshot = serde_json::to_value(&cfg).unwrap();
    let mut test = native(&cfg, &root, Kind::Play).unwrap();
    original_step_once(&mut test, &cfg, Kind::Play, false).unwrap();
    let normal = native(&cfg, &root, Kind::Play).unwrap();
    assert_eq!(test.get_program(), normal.get_program());
    assert!(test.get_args().eq(normal.get_args()));
    let env = |cmd: &Command| -> Values {
        cmd.get_envs().filter_map(|(k, v)| Some((k.to_str()?.into(), v?.to_str()?.into()))).collect()
    };
    let mut vars = env(&test);
    assert_eq!(vars.remove("LARP_MAX_STEP_MS").as_deref(), Some("off"));
    let mut normal_vars = env(&normal);
    assert_eq!(normal_vars.remove("LARP_MAX_STEP_MS").as_deref(),
        crate::hardware::detect().is_b580().then_some("100"));
    assert_eq!(vars, normal_vars);
    assert_eq!(serde_json::to_value(&cfg).unwrap(), snapshot);
}

pub fn native(cfg: &Config, root: &Path, kind: process::Kind) -> Result<Command> {
    ensure!(use_native(cfg, kind), "Modo incompatível com BM2");
    native_files(root)?;
    let launch = &cfg.launch;
    let paths = &cfg.paths;
    ensure!(
        launch.rt == "hardware" && !launch.async_compute,
        "O BM2 usa RT Hardware e filas DIRECT. Use DX11V para RT desligado ou Async Compute."
    );
    ensure!(
        paths.shader_replace.as_os_str().is_empty(),
        "O BM2 usa os shaders Intel do pacote. Para usar substituições externas, selecione DX11V."
    );
    ensure!(
        !std::env::args_os()
            .skip(1)
            .any(|a| a.to_string_lossy().starts_with("--arc-") && a != "--arc-play-once"),
        "Os diagnósticos --arc exigem o núcleo DX11V."
    );
    config::validate_path("gameDir", &paths.game_dir)?;
    config::validate_path("bindings", &paths.bindings)?;
    let data = config::data_dir(&paths.data_dir)?;
    let cache = paths.cache_dir.join("bm2-dx12");
    fs::create_dir_all(&cache)?;
    separate(&[cache.clone(), data.clone()])?;
    // The manifest includes the exact LARP_SHADER_REPLACE spelling. Use
    // normal Windows separators for warm and play, including QA paths.
    let engine = engine_dir(root)?;
    let b580 = crate::hardware::detect().is_b580();
    let rollback = std::env::var("AKITO_BM4_DISABLE").as_deref() == Ok("1");
    let selected = choose_bm4(BM4.is_some(), b580, rollback);
    // Runtime downloads live next to the launcher. Use a single verified
    // engine in both modes. B580 receives BM4 + W21 (and W11 in Series S) with CPU-adaptive workers.
    let bin = engine.parent().context("Raiz BM4 ausente")?.to_owned();
    let exe = "AkitoXArcBM4.exe";
    let pin = BM4.context("Núcleo Battlemage ausente")?;
    let file = bin.join(exe);
    ensure!(!file.is_symlink() && runtimes::hash(fs::File::open(file)?)?.eq_ignore_ascii_case(pin),
        "Núcleo Battlemage divergente. Extraia o pacote completo.");
    let mut child = process::command(bin.join(exe));
    child
        .current_dir(&bin)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, _) in std::env::vars_os() {
        let key_str = key.to_string_lossy().to_ascii_uppercase();
        if key_str.starts_with("LARP_")
            || key_str.starts_with("VKD3D_")
            || key_str.starts_with("DXVK_")
            || key_str.starts_with("AKITO_BM4_")
            || key_str.starts_with("AKITO_W11_")
            || key_str.starts_with("VODKA_")
            || key_str == "AKITO_BM_READ_ONLY"
        {
            child.env_remove(key);
        }
    }
    child.envs(QUIET.iter().copied());
    if selected {
        let cpus = host_logical_cpus();
        apply_bm4(&mut child, None);
        child.envs(W21.iter().copied());
        child.env("AKITO_BM4_DEFER_THREADS", defer_threads(cpus).to_string());
        if launch.console == "series-s" && !launch.console_pro {
            child.envs(W11.iter().copied());
            child.env("LARP_PRELOAD_THREADS", preload_threads(cpus).to_string());
        }
    }
    child
        .env("LARP_GAME_DIR", &paths.game_dir)
        .env("LARP_DATA_DIR", &data)
        .env("LARP_CACHE_DIR", &cache)
        .env("LARP_PIPELINE_CACHE_DIR", cache.join("pipelines"))
        .env("LARP_SHADER_REPLACE", engine.join("shader-replace"))
        .env("LARP_CONTROLS_INI", &paths.bindings)
        .env("LARP_LOG", "info")
        .env("NO_COLOR", "1");
    if launch.resolution != "default" {
        child.env("LARP_RESOLUTION", &launch.resolution);
    }
    if kind == process::Kind::Shaders {
        child.arg("warm");
        return Ok(child);
    }
    // Resolve on the backend too, so an auto-start before the UI hardware
    // query finishes cannot silently select another timer.
    if let Some(step) = launch.game_step.environment(
        crate::console_profiles::active(cfg),
        b580,
    ) {
        child.env("LARP_MAX_STEP_MS", step);
    }
    if launch.weather_fix {
        child.env("LARP_WEATHER_FIX", "1");
    }
    if launch.perf_overlay {
        child.env("LARP_PERF_OVERLAY", "1");
    }
    if !launch.allow_tearing {
        child.env("LARP_NO_TEARING", "1");
    }
    if !launch.ds_triggers {
        child.env("LARP_DS_TRIGGERS", "0");
    }
    if !launch.ds_haptics {
        child.env("LARP_DS_HAPTICS", "0");
    }
    child
        .env("LARP_DS_TRIGGER_STRENGTH", &launch.ds_trigger_strength)
        .env("LARP_DS_LIGHTBAR", &launch.ds_lightbar);
    if let Some(n) = launch.kept_mips_mb {
        child.env("LARP_KEPT_MIPS_MB", n.to_string());
    }
    if let Some(n) = launch.dstorage_cache_gb {
        child.env("LARP_DSTORAGE_CACHE_GB", n.to_string());
    }
    child
        .arg("run")
        .arg(paths.game_dir.join(GAME_EXE))
        .arg("--execute")
        .args(["--console", &launch.console]);
    for (flag, val) in [
        ("--stream-budget", launch.stream_budget),
        ("--card-budget", launch.card_budget),
    ] {
        if let Some(n) = val {
            child.arg(flag).arg(n.to_string());
        }
    }
    child.arg("--");
    if launch.skip_intro {
        child.arg("-skipToIIS");
    }
    Ok(child)
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use process::Kind;
    #[test]
    fn bm2_native_play_and_warm_use_akito_without_legacy_environment() {
        if !integrated() {
            return;
        }
        let (root, _temp, mut cfg) = portable_fixture();
        let env = |cmd: &Command| -> Values {
            cmd.get_envs()
                .filter_map(|(k, v)| Some((k.to_str()?.into(), v?.to_str()?.into())))
                .collect()
        };
        let play = native(&cfg, &root, Kind::Play).unwrap();
        let warm = native(&cfg, &root, Kind::Shaders).unwrap();
        let vars = env(&play);
        let picture = crate::settings::load(&cfg.paths.data_dir).unwrap();
        let args: Vec<_> = play.get_args().map(|a|a.to_str().unwrap()).collect();
        let proof = serde_json::json!({"env":vars, "picture":picture, "exe":play.get_program().to_str(),
            "args":args, "label":crate::qa::LABEL, "warmEnv":env(&warm)});
        let is_bm4 = choose_bm4(BM4.is_some(),crate::hardware::detect().is_b580(),
            std::env::var("AKITO_BM4_DISABLE").as_deref() == Ok("1"));
        let expected = engine_dir(&root).unwrap().parent().unwrap().join("AkitoXArcBM4.exe");
        if is_bm4 {
            let warm_vars = env(&warm);
            let cpus = host_logical_cpus();
            assert_eq!(vars["AKITO_BM4_DESCRIPTORS"], "fine");
            assert_eq!(vars["AKITO_BM4_LATE_MOST"], "1024");
            assert_eq!(vars["AKITO_BM4_DEFER_THREADS"], defer_threads(cpus).to_string());
            assert_eq!(warm_vars["AKITO_BM4_DEFER_THREADS"], defer_threads(cpus).to_string());
            assert_eq!(vars["LARP_PRELOAD_THREADS"], preload_threads(cpus).to_string());
            assert_eq!(warm_vars["LARP_PRELOAD_THREADS"], preload_threads(cpus).to_string());
            for &(key, value) in W11.iter().chain(W21).chain(QUIET) {
                assert_eq!(vars[key], value);
                assert_eq!(warm_vars[key], value);
            }
            for key in [
                "AKITO_BM4_SUBMIT_TIMES", "AKITO_BM4_MESH_PSO", "AKITO_BM4_OCCLUSION",
                "AKITO_BM4_FRAMES", "AKITO_BM4_SHADER_TIMES", "AKITO_BM4_BARRIER_SKIP",
                "AKITO_BM4_DEFER_PRIORITY", "AKITO_BM4_DEFER_SUBMIT_PRIO",
                "LARP_CARD_TIMES", "LARP_CAPTURE", "LARP_INPUT_SCRIPT", "LARP_PERF_OVERLAY",
                "LARP_WARM_MANIFEST", "LARP_ONE_QUEUE", "LARP_COPY_ON_GRAPHICS",
                "LARP_LIST_CUT_UNCAPPED", "LARP_SCOPED_RT_BARRIERS", "LARP_BARRIER_COMPILER",
                "LARP_RT_FAST_TRACE", "LARP_TAKEN_DIRECT", "LARP_TEXTURE_AT_CACHE",
                "LARP_DENORMALS", "LARP_BENCH_ROUTE", "LARP_BENCH_OUT", "LARP_BENCH_SHOTS",
            ] {
                assert!(!vars.contains_key(key) && !warm_vars.contains_key(key), "{key}");
            }
            assert!(!vars.contains_key("AKITO_BM4_TEST_COUNTERS"));
            assert!(!warm_vars.contains_key("AKITO_BM4_TEST_COUNTERS"));
            for key in [
                "AKITO_BM4_DESCRIPTORS",
                "AKITO_BM4_PREP",
                "AKITO_BM4_LATE_MOST",
                "AKITO_BM4_COALESCE_TEX_SENDS",
                "LARP_HEAP_DIRECT",
                "LARP_OBJECT_DIRECT",
                "AKITO_BM4_SENDPREP_MIN",
            ] {
                assert_eq!(vars[key],warm_vars[key]);
            }
            assert!(!vars.contains_key("LARP_INPUT_SCRIPT") && !vars.contains_key("AKITO_BM4_FRAMES"));
        } else {
            assert!(!vars.keys().any(|k| k.starts_with("AKITO_BM4_")));
        }
        assert!(proof["env"]["LARP_CACHE_DIR"].is_string());
        assert_eq!(vars.get("LARP_LIST_CUT").map(String::as_str), is_bm4.then_some("192"));
        assert_eq!(vars.get("LARP_DEFER_LISTS").map(String::as_str), is_bm4.then_some("1"));
        if let Some(path) = std::env::var_os("ARC_080_PROOF") {
            std::fs::write(path, serde_json::to_vec_pretty(&proof).unwrap()).unwrap();
        }
        assert_eq!(play.get_program(),expected.as_os_str());
        assert_eq!(play.get_program(), warm.get_program());
        assert_eq!(warm.get_args().collect::<Vec<_>>(), ["warm"]);
        assert_eq!(
            play.get_args().skip(2).collect::<Vec<_>>(),
            ["--execute", "--console", "series-s", "--", "-skipToIIS"]
        );
        for key in [
            "LARP_CACHE_DIR",
            "LARP_DATA_DIR",
            "LARP_PIPELINE_CACHE_DIR",
            "LARP_SHADER_REPLACE",
        ] {
            assert_eq!(vars[key], env(&warm)[key]);
        }
        assert_eq!(
            Path::new(&vars["LARP_CACHE_DIR"]),
            cfg.paths.cache_dir.join("bm2-dx12")
        );
        assert!(!vars.contains_key("AKITO_BM_READ_ONLY"));
        assert!(
            Path::new(&vars["LARP_SHADER_REPLACE"])
                .join("intel")
                .is_dir()
        );
        assert!(
            !vars
                .keys()
                .any(|k| k.starts_with("LARP_ARC_") || k.starts_with("VKD3D_"))
        );
        for k in [
            "LARP_UPSCALER_SCALE",
            "LARP_LAZY_PIPELINES",
            "LARP_NO_LIVE_QUADS",
            "LARP_LIST_CUT_UNCAPPED",
            "LARP_RT",
            "LARP_ASYNC_COMPUTE",
            "LARP_FRAME_GENERATION",
            "LARP_COMMAND_MEMORY",
            "LARP_ONE_QUEUE",
        ] {
            assert!(!vars.contains_key(k), "{k}");
        }
        cfg.launch.legacy_dx12 = true;
        assert!(!use_native(&cfg, Kind::Play));
        cfg.launch.legacy_dx12 = false;
        cfg.launch.graphics_api = "vulkan".into();
        assert!(!use_native(&cfg, Kind::Play));
        assert!(!use_native(&cfg, Kind::Shaders));
    }
}

#[cfg(test)]
#[test]
fn w21_cpu_scaling_covers_all_common_processors() {
    for (cpus, exp_defer, exp_preload) in [
        (1, 1, 2),
        (2, 1, 2),
        (4, 2, 2),
        (6, 3, 3),
        (8, 4, 4),
        (10, 5, 5),
        (12, 5, 6),
        (14, 6, 6),
        (16, 6, 6),
        (20, 8, 6),
        (24, 8, 6),
        (32, 8, 6),
        (64, 8, 6),
    ] {
        assert_eq!(defer_threads(cpus), exp_defer, "defer cpus={cpus}");
        assert_eq!(preload_threads(cpus), exp_preload, "preload cpus={cpus}");
    }
}
