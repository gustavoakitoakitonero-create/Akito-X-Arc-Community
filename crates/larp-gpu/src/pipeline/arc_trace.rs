// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional comparison with larpcity/larp#2637. Track CPU recording, not GPU visibility.
//! Never requests or waits for pipeline compilation, never retains title resources.
use super::{This, host::HostPipeline};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_ARC_TRACE_20708").as_deref() == Ok("1"))
}
const MESH: &str = "fd08d25a8c755b78";
const PIXEL: &str = "11f05e25425baf60";
// Local VICPSHD1 identity matched to the program signature discussed in
// tyr0nsur/Darner cfc95e7. Observation only, never an instruction to skip.
pub(crate) const REFLECTION_MISS: &str = "06bb6e728c7c99bf";
pub(crate) fn visibility() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_ARC_VISIBILITY").as_deref() == Ok("1"))
}

// A name provides a hint about the recorded program, never about which
// object it affects or which path actually ran inside it.
fn classify(name: &str) -> Option<&'static str> {
    let bare = name.rsplit(':').next().unwrap_or(name);
    let has = |names: &[&str]| names.iter().any(|s| bare.contains(s));
    if has(&["DepthPyramid", "DownsampleMinDepth", "HiZ", "Hiz"]) {
        Some("depth-pyramid")
    } else if crate::cullfirst::in_chain(name) {
        Some("visibility")
    } else if has(&["RayQuery", "Raytracing", "RayTracing"]) {
        Some("ray-program")
    } else if has(&["Reflection", "ScreenSpaceReflect"]) {
        Some("reflections")
    } else if has(&["Shadow"]) {
        Some("shadows")
    } else if has(&["Water", "Ocean"]) {
        Some("water")
    } else if has(&["Lighting", "LightGrid", "TileLight", "DeferredLight"]) {
        Some("lighting")
    } else if has(&["Tonemap", "ToneMap", "Bloom", "PostFX", "MotionBlur", "DepthOfField"]) {
        Some("postfx")
    } else {
        None
    }
}

// The seven mesh names bound to list 73947. Their presence in the list
// is not evidence of which one ran at the partial breadcrumb.
pub(crate) fn direct_13676(name: &str) -> bool {
    let Some((_, rest)) = name.split_once("[mesh ") else { return false };
    matches!(rest.split([',', ']']).next(),
        Some("11dabf904dbac60f" | "7568b4b35f3f5592" | "66516eaaae261850" |
             "1fa93fcea4869fa8" | "cf9a75aeef0b1088" | "d62bc405f614313a" |
             "f9c79a2d484bd75a"))
}

#[test]
fn arc_direct_span_matches_only_whole_mesh_names() {
    assert!(direct_13676("[mesh 11dabf904dbac60f, pixel 40ffcb23278729db]"));
    assert!(direct_13676("[mesh f9c79a2d484bd75a]"));
    assert!(!direct_13676("[mesh 11dabf904dbac60ff]"));
    assert!(!direct_13676("[mesh 9b330a4c15bc3e97, pixel 11dabf904dbac60f]"));
    assert!(!direct_13676("[compute 7568b4b35f3f5592]"));
}

pub(crate) fn watched(hash: &str) -> bool {
    matches!(hash, MESH | PIXEL | REFLECTION_MISS | "18bbb989c875c8fb" | "7df93cf73545c643"
        | "9b330a4c15bc3e97" | "5e7cd6d3557a6c35")
}

pub(crate) fn classify_once(hash: &str, bytes: &[u8]) -> Option<&'static str> {
    if !visibility() { return None; }
    let name = crate::cullfirst::program_name(bytes);
    let role = name.and_then(classify);
    if role.is_some() || watched(hash) {
        tracing::info!(hash, ?name, ?role, "Arc program identity");
    }
    role
}

#[test]
fn visibility_program_roles_are_exclusive() {
    assert_eq!(classify("a:CS_DepthPyramid2_12345678"), Some("depth-pyramid"));
    assert_eq!(classify("CS_BatchCullMeshlets_ParaboloidShadows_Prev"), Some("visibility"));
    assert_eq!(classify("a:CS_Visibility_0123abcd"), Some("visibility"));
    assert_eq!(classify("Shadow:CS_unlabeled"), None);
    assert_eq!(classify("CS_WaterReflection"), Some("reflections"));
    assert!(watched("18bbb989c875c8fb"));
    assert!(!watched("18bbb989"));
}
const NAMES: [&str; 8] = [
    "hull_pair",
    "hull_mesh_other",
    "hull_pixel_other",
    "mesh_7df9",
    "mesh_9b33",
    "water_tile",
    "cull_tag",
    "miss_06bb",
];
#[derive(Clone, Copy)]
pub(crate) struct Probe(usize);
const SKIP: usize = usize::MAX;

fn identify<'a>(stages: impl Iterator<Item = (&'a str, bool)>) -> usize {
    let mut hull = 0;
    let mut other = SKIP;
    for (h, cull) in stages {
        match h {
            MESH => hull |= 1,
            PIXEL => hull |= 2,
            "7df93cf73545c643" => other = 3,
            "9b330a4c15bc3e97" => other = 4,
            "5e7cd6d3557a6c35" => other = 5,
            REFLECTION_MISS => other = 7,
            _ if cull && other == SKIP => other = 6,
            _ => {}
        }
    }
    match hull {
        3 => 0,
        1 => 1,
        2 => 2,
        _ => other,
    }
}
const BIND: usize = 0;
const ENTRY: usize = 1;
const RECORDED: usize = 2;
const MASKED: usize = 3;
const DIRECT: usize = 4;
const COMPUTE: usize = 5;
const DISPATCHED: usize = 6;
const REPLACED: usize = 7;
const FALLBACK: usize = 8;
const COUNTED: usize = 9;
const INDIRECT_CS: usize = 10;
const COLUMNS: usize = 11;
type Line = [AtomicU64; COLUMNS];
static COUNTS: [Line; NAMES.len()] =
    [const { [const { AtomicU64::new(0) }; COLUMNS] }; NAMES.len()];

pub(crate) fn probe(p: This) -> Probe {
    if !enabled() || p.is_null() {
        return Probe(SKIP);
    }
    let shaders = &super::pipeline(p).shaders;
    Probe(identify(shaders.iter().map(|s| (s.hash.as_str(), s.cull))))
}
impl Probe {
    fn hit(self, field: usize) {
        if let Some(row) = COUNTS.get(self.0) {
            row[field].fetch_add(1, Relaxed);
        }
    }
    pub(crate) fn bind(self) {
        self.hit(BIND)
    }
    pub(crate) fn begin(self, kind: u32, counted: bool) {
        if kind == 10 {
            self.hit(ENTRY);
            if counted {
                self.hit(COUNTED)
            }
        } else if kind == 2 {
            self.hit(COMPUTE)
        }
    }
    pub(crate) fn masked(self, kind: u32) {
        if kind == 10 {
            self.hit(MASKED)
        }
    }
    pub(crate) fn direct(self) {
        self.hit(DIRECT)
    }
    pub(crate) fn recorded(self, kind: u32, p: &HostPipeline) {
        if self.0 == SKIP {
            return;
        }
        match kind {
            10 => self.hit(RECORDED),
            2 => self.hit(INDIRECT_CS),
            _ => return,
        }
        if p.stages.iter().any(|s| s.fallback) {
            self.hit(FALLBACK);
        }
        if p.stages.iter().any(|s| s.translated().replaced) {
            self.hit(REPLACED);
        }
    }
    pub(crate) fn dispatch(self, p: &HostPipeline) {
        if self.0 != SKIP {
            self.hit(DISPATCHED);
            if p.stages.iter().any(|s| s.fallback) {
                self.hit(FALLBACK)
            }
            if p.stages.iter().any(|s| s.translated().replaced) {
                self.hit(REPLACED)
            }
        }
    }
}
fn drain(row: &Line) -> [u64; COLUMNS] {
    std::array::from_fn(|i| row[i].swap(0, Relaxed))
}
pub(crate) fn tick(frame: u64) {
    if !frame.is_multiple_of(60) || !enabled() {
        return;
    }
    crate::descriptor::host::held_report(frame);
    // Independent samples: deferred workers can cross an interval boundary.
    if visibility() {
        crate::barriers::common_window(frame);
        crate::draw::rect_read::tick(frame);
    }
    for (name, row) in NAMES.iter().zip(&COUNTS) {
        let [
            bind,
            entry,
            recorded,
            masked,
            direct,
            compute,
            dispatched,
            replaced,
            fallback,
            counted,
            indirect_cs,
        ] = drain(row);
        tracing::info!(
            frame,
            bucket = *name,
            bind,
            entry,
            recorded,
            masked,
            direct,
            compute,
            dispatched,
            replaced,
            fallback,
            counted,
            indirect_cs,
            "Arc 20708 recording window"
        );
    }
}
#[test]
fn arc_hull_identity_and_empty_windows() {
    let cases = [
        (vec![MESH, PIXEL], 0),
        (vec![PIXEL, MESH], 0),
        (vec![MESH], 1),
        (vec![PIXEL], 2),
        (vec!["7df93cf73545c643"], 3),
        (vec!["9b330a4c15bc3e97"], 4),
        (vec!["5e7cd6d3557a6c35"], 5),
        (vec![REFLECTION_MISS], 7),
        (vec!["06bb6e728c7c99bf0"], SKIP),
        (vec!["unrelated"], SKIP),
    ];
    for (h, k) in cases {
        assert_eq!(identify(h.into_iter().map(|v| (v, false))), k)
    }
    assert_eq!(identify([("other", true)].into_iter()), 6);
    let row: Line = std::array::from_fn(|_| AtomicU64::new(0));
    for n in [1440, 360, 0] {
        for _ in 0..n {
            row[ENTRY].fetch_add(1, Relaxed);
            row[RECORDED].fetch_add(1, Relaxed);
        }
        let v = drain(&row);
        assert_eq!([v[ENTRY], v[RECORDED]], [n, n]);
        assert_eq!(v[DIRECT], 0);
    }
}
