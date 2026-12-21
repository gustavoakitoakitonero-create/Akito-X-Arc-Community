// SPDX-License-Identifier: GPL-3.0-or-later
//! Akito local draw history. Only read 32-character identifiers. Reconstruct
//! a narrowly defined mesh permutation from current, resolved shaders and
//! typed BM2 state. Never read another executable's PSOs, DXIL or raw states.
use super::super::Shader;
use super::super::make::Pending;
use super::{GraphicsState, Listed};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

const LIMIT: usize = 16;
const MAX_BYTES: usize = 1 << 20;

fn parse(bytes: &[u8]) -> Option<HashSet<String>> {
    if bytes.is_empty() || bytes.len() > MAX_BYTES || !bytes.ends_with(b"\n") {
        return None;
    }
    let mut keys = HashSet::new();
    for k in std::str::from_utf8(bytes).ok()?.lines() {
        if k.len() != 32
            || !k
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return None;
        }
        keys.insert(k.to_owned());
    }
    Some(keys)
}

fn local_keys(dir: &Path) -> Option<HashSet<String>> {
    let own = dir.parent()?;
    if dir.file_name()? != "pipelines" || own.file_name()? != "bm2-dx12" {
        return None;
    }
    let root = own.parent()?.canonicalize().ok()?;
    let legacy = root.join("pipelines").join("drawn-pipelines.txt");
    if legacy.canonicalize().ok()? != legacy || !legacy.is_file() {
        return None;
    }
    let mut data = Vec::new();
    std::fs::File::open(legacy)
        .ok()?
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut data)
        .ok()?;
    parse(&data)
}

type Variants = Vec<(Arc<GraphicsState>, String)>;

pub(super) struct History {
    prior: HashSet<String>,
    // No pointers to a transient decoder. A state is described once per
    // distinct set of subobjects, even across thousands of material pairs.
    variants: HashMap<String, Variants>,
    selected: BTreeMap<String, Pending>,
    paired: BTreeMap<String, (String, Pending)>,
}

impl History {
    fn new(prior: HashSet<String>) -> Self {
        Self {
            prior,
            variants: HashMap::new(),
            selected: BTreeMap::new(),
            paired: BTreeMap::new(),
        }
    }

    pub(super) fn load(dir: &Path) -> Option<Self> {
        if std::env::var("AKITO_BM4_MESH_HISTORY").as_deref() != Ok("1")
            || !cfg!(target_os = "windows")
            || !crate::host::is_intel()
            || crate::host::host_device_id() != 0xe20b
        {
            return None;
        }
        let Some(keys) = local_keys(dir) else {
            tracing::info!("BM4 mesh history: absent or invalid, normal catalog only");
            return None;
        };
        Some(Self::new(keys))
    }

    pub(super) fn observe(
        &mut self,
        listed: &Listed<'_>,
        shaders: &[Arc<Shader>],
        graphics: Option<&Arc<GraphicsState>>,
        desc: &str,
    ) {
        let Some(g) = graphics else { return };
        if !matches!(listed.shaders(), [("mesh", _), ("pixel", _)])
            || shaders.len() != 2
            || shaders[0].stage != "mesh"
            || shaders[1].stage != "pixel"
        {
            return;
        }
        if !self.variants.contains_key(desc) {
            let values = [g.bm4_history_variant(), g.bm4_history_d16()]
                .into_iter()
                .flatten()
                .map(|v| {
                    let description = v.describe();
                    (Arc::new(v), description)
                })
                .collect();
            self.variants.insert(desc.to_owned(), values);
        }
        let Some(variants) = self.variants.get(desc) else {
            return;
        };
        // The D16 variant derives from the conservative candidate. Demand
        // both draw signatures for this material. Never let a speculative
        // secondary pass crowd out a primary entry under the launch cap.
        let Some((primary, desc)) = variants.first() else {
            return;
        };
        let sibling = listed.key_with(desc);
        if !self.prior.contains(&sibling) {
            return;
        }
        if !self.selected.contains_key(&sibling) {
            let pending = Pending::new(shaders.to_vec(), Some(primary.clone()));
            if pending.key() != sibling {
                return;
            }
            self.selected.insert(sibling.clone(), pending);
        }
        if let Some((secondary, desc)) = variants.get(1) {
            let key = listed.key_with(desc);
            if self.prior.contains(&key) && !self.paired.contains_key(&key) {
                let pending = Pending::new(shaders.to_vec(), Some(secondary.clone()));
                if pending.key() == key {
                    self.paired.insert(key, (sibling, pending));
                }
            }
        }
    }

    fn missing(self, present: &HashSet<String>) -> impl Iterator<Item = (String, Pending)> {
        let primary = self
            .selected
            .into_iter()
            .filter(|(k, _)| !present.contains(k));
        let companions = self.paired.into_iter().filter_map(|(k, (sibling, p))| {
            (!present.contains(&k) && !present.contains(&sibling)).then_some((k, p))
        });
        primary.chain(companions).take(LIMIT)
    }

    pub(super) fn submit(
        self,
        present: &HashSet<String>,
        hand: &mut impl FnMut(Pending) -> Arc<Pending>,
    ) {
        let mut queued = 0;
        for (key, pending) in self.missing(present) {
            // Hand off via the same registry, queue, residency checks and
            // driver validation as a listed pipeline. Never seed the disk
            // catalog: only an actual title creation may append its record.
            hand(pending);
            tracing::info!(pso=%key, "BM4 mesh history candidate");
            queued += 1;
        }
        tracing::info!(queued, "BM4 mesh history before input");
    }
}

#[cfg(test)]
mod tests {
    use super::super::{GraphicsStates, ListedShaders, ShaderList, visit_listed};
    use super::*;

    #[test]
    fn bm4_history_only_whole_lowercase_keys() {
        let a = "a0123456789bcdef".repeat(2);
        for bad in [
            "",
            &a,
            &format!("{a}\nabc\n"),
            &format!("{}\n", a.to_uppercase()),
            "../other\n",
        ] {
            assert!(parse(bad.as_bytes()).is_none());
        }
        assert_eq!(parse(format!("{a}\r\n{a}\n").as_bytes()).unwrap().len(), 1);
        assert!(parse(&vec![0; MAX_BYTES + 1]).is_none());
    }

    #[test]
    fn bm4_history_exact_stage_and_key_only() {
        let mut entries = ShaderList::new();
        let mut shaders = Vec::new();
        for (stage, code) in [
            ("mesh", b"bm4-history-mesh".as_slice()),
            ("pixel", b"bm4-history-pixel".as_slice()),
        ] {
            let hash = blake3::hash(code);
            entries.push((stage, super::super::short_hash(hash)));
            shaders.push(super::super::super::shader_hashed(stage, code, hash));
        }
        let listed = Listed {
            shaders: entries,
            state: None,
        };
        let base = Arc::new(GraphicsState::default());
        let old = base.describe();
        let variant = base.bm4_history_variant().unwrap();
        assert!(variant.bm4_history_variant().is_none());
        assert!(base.bm4_history_d16().is_none());
        assert!(variant.bm4_history_d16().is_none());
        let expected = listed.key_with(&variant.describe());
        assert_ne!(listed.key_with(&old), expected);
        let mut h = History::new(HashSet::new());
        h.observe(&listed, &shaders, Some(&base), &old);
        assert!(h.selected.is_empty());
        h.prior.insert(expected.clone());
        h.observe(&listed, &shaders[..1], Some(&base), &old);
        h.observe(&listed, &shaders, None, &old);
        assert!(h.selected.is_empty());
        for _ in 0..3 {
            h.observe(&listed, &shaders, Some(&base), &old);
        }
        assert_eq!(h.selected.len(), 1);
        assert_eq!(h.selected[&expected].key(), expected);
        assert_eq!(base.describe(), old);
        let paired = "00000000000000000000000000000000".to_owned();
        h.paired.insert(
            paired,
            (
                expected.clone(),
                Pending::new(shaders.to_vec(), Some(base.clone())),
            ),
        );
        assert_eq!(h.missing(&[expected].into_iter().collect()).count(), 0);
    }

    /// Replay the catalog prefix that existed BEFORE a measured drive. Never
    /// queue a PSO or write to the player's cache. The shader loader may inspect the adapter.
    #[test]
    #[ignore = "requires the local Akito catalog and a measured prefix length"]
    fn bm4_history_holdout() {
        let dir = std::path::PathBuf::from(std::env::var_os("AKITO_TEST_CATALOG").unwrap());
        let limit: usize = std::env::var("AKITO_TEST_PREFIX").unwrap().parse().unwrap();
        let prior = local_keys(&dir).expect("local Akito draw identifiers");
        let history_keys = prior.clone();
        let mut history = History::new(prior);
        let recipes = std::fs::read(dir.join(super::super::FILE)).unwrap();
        let containers = std::fs::read(dir.join(super::super::SHADERS_FILE)).unwrap();
        let (mut stored, _) = ListedShaders::new(&containers);
        let mut states = GraphicsStates::default();
        let mut present = HashSet::new();
        let mut suffix = HashSet::new();
        let mut prefix_stages = HashSet::new();
        let mut index = 0;
        let whole = visit_listed(&recipes, |record| {
            index += 1;
            let (graphics, desc) = record.graphics_cached(&mut states);
            let key = record.key_with(desc);
            if index > limit {
                suffix.insert(key);
                return;
            }
            present.insert(key);
            if !matches!(record.shaders(), [("mesh", _), ("pixel", _)]) {
                return;
            }
            let shaders: Option<Vec<_>> = record
                .shaders()
                .iter()
                .map(|&(stage, short)| stored.resolve(stage, short))
                .collect();
            if let Some(shaders) = shaders {
                for s in &shaders {
                    prefix_stages.insert((s.stage, s.hash.clone()));
                }
                history.observe(&record, &shaders, graphics.as_ref(), desc);
            }
        });
        assert!(limit > 0 && index >= limit);
        let selected: Vec<_> = history
            .missing(&present)
            .map(|(k, p)| {
                assert_eq!(p.key(), k);
                println!(
                    "BM4 holdout candidate key={k} later={}",
                    suffix.contains(&k)
                );
                k
            })
            .collect();
        assert!(selected.len() <= LIMIT);
        println!(
            "BM4 holdout prefix={limit} keys={} stages={} candidates={} suffix={} later_hits={} whole={whole}",
            present.len(),
            prefix_stages.len(),
            selected.len(),
            index - limit,
            selected.iter().filter(|k| suffix.contains(*k)).count()
        );
        if let Ok(misses) = std::env::var("AKITO_TEST_UNSEEN") {
            for k in misses.split(',') {
                assert!(!present.contains(k) && suffix.contains(k));
                assert!(!history_keys.contains(k));
                assert!(selected.iter().all(|s| s != k));
                println!("BM4 holdout no_history key={k}");
            }
        }
        // The recorded blocking keys are only consulted after candidate selection.
        let expected = std::env::var("AKITO_TEST_WAITS").unwrap();
        for k in expected.split(',') {
            assert!(!present.contains(k), "already in prefix: {k}");
            assert!(suffix.contains(k), "not a later creation: {k}");
            assert!(selected.iter().any(|s| s == k), "missed history: {k}");
        }
    }
}

// Cache stays read-only. Report metadata and operation counts, never shader bytes.
#[cfg(test)]
#[test]
#[ignore = "requires a local Akito cache"]
fn bm4_history_xe2_census() {
    use larp_shader::{Container, FourCC, gfx10, native::StageIo};
    let ids = [
        "776d835da5ffa646",
        "8bbcbda6008eaa37",
        "cb6adcc6da2613ff",
        "e30970f1727063fd",
        "a53a7977fe762268",
        "eae3498e6553afa8",
        "34fb51b8a0312e82",
        "84eafa50504bc9ef",
        "5a51983c7d66607b",
        "117143a278e9a631",
    ];
    let path = std::path::PathBuf::from(std::env::var_os("AKITO_TEST_CATALOG").unwrap());
    let mut reader =
        std::io::BufReader::new(std::fs::File::open(path.join(super::SHADERS_FILE)).unwrap());
    let mut header = [0u8; 8];
    reader.read_exact(&mut header).unwrap();
    assert_eq!(&header, b"VICPSHD1");
    let mut seen = HashSet::new();
    let mut payload = Vec::new();
    loop {
        let mut bytes = [0; 4];
        if reader.read(&mut bytes[..1]).unwrap() == 0 {
            break;
        }
        reader.read_exact(&mut bytes[1..]).unwrap();
        let len = u32::from_le_bytes(bytes) as usize;
        assert!(len > 0 && len <= 32 << 20);
        payload.resize(len, 0);
        reader.read_exact(&mut payload).unwrap();
        let h = blake3::hash(&payload).to_hex();
        let id = &h[..16];
        if !ids.iter().any(|x| id == *x) || !seen.insert(id.to_string()) {
            continue;
        }
        let code = Container::parse(&payload).unwrap();
        for p in larp_shader::native_programs(code.part(FourCC::DXIL).unwrap().data).unwrap() {
            let StageIo::Cs(c) = &p.io else {
                continue;
            };
            let instructions = gfx10::decode(&p.code).unwrap();
            let f = gfx10::scan_features(&p.code);
            let count = |part: &str| {
                instructions
                    .iter()
                    .filter(|i| {
                        i.name()
                            .is_some_and(|n| n.to_ascii_lowercase().contains(part))
                    })
                    .count()
            };
            let [x, y, z] = c.threads;
            eprintln!(
                "B580 census hash={id} group={x}x{y}x{z} input_wave={} input_vgpr={} resources={} instructions={} atomic={} lds={} image={} buffer={} barrier={} waitcnt={} branch={} fma={} bvh={} loop={} patch={}",
                if p.wave64 { 64 } else { 32 },
                p.vgprs,
                p.used.len(),
                instructions.len(),
                count("atomic"),
                count("ds_"),
                count("image_"),
                count("buffer_"),
                count("barrier"),
                count("waitcnt"),
                count("branch"),
                count("fma"),
                f.bvh,
                f.backward_branch,
                p.patched_code() != p.code
            );
        }
    }
    eprintln!("B580 census matched={}", seen.len());
}
