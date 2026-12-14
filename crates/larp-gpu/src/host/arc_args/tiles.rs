//! Opt-in coordinate distribution for verified VS translations. Only
//! counts leave this module. This tests the descriptor's shadow, not output
//! coverage, nor whether that descriptor was consumed by the bound PSO.
use super::{D3D12_RANGE, HostList, HostPipeline, ID3D12Resource, Pool};
use crate::descriptor::{self, View};
use crate::shadow::Shadow;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicUsize, Ordering},
};

const HEADER: u64 = 24;
const MAX: u32 = 2048;
const LIMIT: usize = 48;

fn extent(raw: &str) -> Option<(u32, u32)> {
    let (x, y) = raw.split_once('x')?;
    let (x, y) = (x.parse::<u32>().ok()?, y.parse::<u32>().ok()?);
    (x > 0 && y > 0 && x <= 4096 && y <= 4096 && x.div_ceil(32) * y.div_ceil(32) <= MAX)
        .then_some((x, y))
}

// The first table word names packed xy and the second contains view
// constants. The VS reads width, height and reciprocals at byte 68.
// Use the multiplier of ceil(w/32)*ceil(h/32) in the translated VS,
// never the slot of the indirect draw. Classes 3, 33, 35, 41 and 43 match the
// class 56 entry body except for this multiplier.
pub(super) fn class(id: &str) -> Option<u32> {
    Some(match id {
        "167501e87c356551" => 0,
        "58eff6a8780dd898" => 3,
        "13951cc8ec15e217" => 8,
        "82461328423747a6" => 32,
        "9620766a11d3bc13" => 33,
        "c6a7e6643a363179" => 35,
        "78e920c1ec40a35d" => 40,
        "503485199c42e6d1" => 41,
        "35ae5ac539b11bdb" => 43,
        "2b9a4af6f62ae3f1" => 48,
        "643bfd75255b460a" => 56,
        _ => return None,
    })
}

#[derive(Clone)]
struct Source {
    shadow: Arc<Shadow>,
    offset: u64,
    size: u64,
}

fn source(handle: u64, shift: u64, size: u64) -> Option<Source> {
    let view = descriptor::view(handle)?;
    if !matches!(view, View::Shader(..) | View::Placed(false, ..)) {
        return None;
    }
    let (shadow, addr, len) = descriptor::host::buffer_copy(&view)?;
    if shift.checked_add(size)? > len || shadow.pieces_buffer() {
        return None;
    }
    let addr = addr.checked_add(shift)?;
    let local = shadow.offset_in(addr)?;
    if shadow.left(addr) < size {
        return None;
    }
    // The GPU address of the shadow can include a suballocation bias.
    // SAFETY: live buffer, retained with the batch.
    let base = unsafe { shadow.buffer.GetGPUVirtualAddress() };
    let offset = shadow.gpu(addr).checked_sub(base)?;
    if offset < local || !super::valid((&shadow.buffer, offset), size) {
        return None;
    }
    Some(Source {
        shadow: Arc::clone(&shadow),
        offset,
        size,
    })
}

#[derive(Clone)]
pub(super) struct Probe {
    expected: (u32, u32),
    points: Source,
    dimensions: Option<Source>,
    dest: ID3D12Resource,
}

pub(super) fn prepare(p: &HostPipeline, table: impl FnOnce(u8) -> Option<u64>) -> Option<Probe> {
    static SELECT: OnceLock<Option<(u32, u32)>> = OnceLock::new();
    let expected = (*SELECT.get_or_init(|| extent(&std::env::var("LARP_ARC_TILE_EXTENT").ok()?)))?;
    let vs = p.stages.first()?;
    let index = class(&vs.shader.hash)?;
    let t = vs.translated();
    if t.replaced || vs.fallback {
        return None;
    }
    static SAMPLES: AtomicUsize = AtomicUsize::new(0);
    let serial = SAMPLES.fetch_add(1, Ordering::Relaxed);
    if serial >= LIMIT {
        if serial == LIMIT {
            tracing::warn!("Arc tiles probe limit reached");
        }
        return None;
    }
    let Some(root) = t
        .host
        .user_data
        .iter()
        .find(|u| u.index == 9 && u.root == larp_shader::RootType::Table)
    else {
        tracing::warn!(index, "Arc tiles missing VS table");
        return None;
    };
    let handle = table(root.slot)?;
    let size = u64::from(expected.0.div_ceil(32) * expected.1.div_ceil(32)) * 4;
    let Some(points) = source(handle, u64::from(index) * size, size) else {
        tracing::warn!(
            index,
            slot = root.slot,
            "Arc tiles record outside shadow or view"
        );
        return None;
    };
    let dimensions = source(handle.checked_add(32)?, 68, 16);
    let dest = super::super::host()?.read_back_buffer(Pool::Diagnostics, HEADER + size)?;
    Some(Probe {
        expected,
        points,
        dimensions,
        dest,
    })
}

#[derive(Default, Debug, PartialEq)]
struct Stats {
    distinct: usize,
    out: usize,
    left: usize,
    zero: usize,
    min: [u32; 2],
    max: [u32; 2],
    residues: [u32; 2],
}

fn distribution(words: impl Iterator<Item = u32>, (w, h): (u32, u32)) -> Stats {
    let mut seen = std::collections::BTreeSet::new();
    let mut stats = Stats {
        min: [u32::MAX; 2],
        ..Stats::default()
    };
    for word in words {
        let x = word & 65535;
        let y = word >> 16;
        stats.zero += usize::from(word == 0);
        if x >= w || y >= h {
            stats.out += 1;
            continue;
        }
        seen.insert(word);
        stats.left += usize::from(x * 4 < w);
        for (i, c) in [x, y].into_iter().enumerate() {
            stats.min[i] = stats.min[i].min(c);
            stats.max[i] = stats.max[i].max(c);
            stats.residues[i] |= 1 << (c % 32);
        }
    }
    stats.distinct = seen.len();
    if seen.is_empty() {
        stats.min = [0; 2];
    }
    stats
}

// Collect one list at a time. Do not print GPU addresses or join unrelated
// tables, recordings or windows. A cell counts an input, never a shaded pixel.
#[derive(Default)]
struct Grid {
    stages: u64,
    repeated_stage: bool,
    cells: std::collections::BTreeSet<u32>,
    duplicate: usize,
    off_grid: usize,
    residues: [u32; 2],
    invalid: usize,
}

// Empirical input signatures, not a rule for where pixels must be lit.
// Do not universalize the 960x544 offset to other XeSS resolutions.
fn observed_alignment(d: (u32, u32)) -> Option<[u32; 2]> {
    match d {
        (960, 544) => Some([8, 24]),
        (768, 432) => Some([8, 8]),
        _ => None,
    }
}

impl Grid {
    fn insert(&mut self, word: u32, (w, h): (u32, u32)) {
        let (x, y) = (word & 65535, word >> 16);
        if x >= w || y >= h {
            self.invalid += 1;
            return;
        }
        let residues = [x % 32, y % 32];
        for (bits, residue) in self.residues.iter_mut().zip(residues) {
            *bits |= 1u32 << residue;
        }
        if let Some(reference) = observed_alignment((w, h)) {
            self.off_grid += usize::from(residues != reference);
        }
        let cell = (x / 32) * h.div_ceil(32) + y / 32;
        self.duplicate += usize::from(!self.cells.insert(cell));
    }
}

type Key = (u64, usize, u64, (u32, u32));
#[derive(Default)]
pub(super) struct Coverage(std::collections::BTreeMap<Key, Grid>);
impl Coverage {
    fn grid(&mut self, p: &Probe, window: u64, stage: &str) -> Option<&mut Grid> {
        let index = class(stage)?;
        let base = p
            .points
            .offset
            .checked_sub(u64::from(index) * p.points.size)?;
        let key = (
            window,
            Arc::as_ptr(&p.points.shadow) as usize,
            base,
            p.expected,
        );
        let g = self.0.entry(key).or_default();
        g.repeated_stage |= g.stages & (1u64 << index) != 0;
        g.stages |= 1u64 << index;
        Some(g)
    }
    pub(super) fn report(self, list: u64) {
        for ((window, _, _, (w, h)), g) in self.0 {
            let total = w.div_ceil(32) * h.div_ceil(32);
            let distinct = g.cells.len();
            let first_quarter = g.cells.range(..total.div_ceil(4)).count();
            let reference = observed_alignment((w, h));
            tracing::info!(
                list,
                window,
                stages = g.stages,
                repeated_stage = g.repeated_stage,
                total,
                distinct,
                first_quarter,
                duplicate = g.duplicate,
                off_grid = reference.map(|_| g.off_grid),
                invalid = g.invalid,
                ?reference,
                residues = ?g.residues,
                "Arc tile input grid"
            );
        }
    }
}

impl Probe {
    pub(super) fn record(&self, list: &HostList, args: (&ID3D12Resource, u64)) {
        // SAFETY: called inside the existing copy barriers. Validated
        // source/destination windows, held by the list through reset.
        unsafe {
            list.list
                .CopyBufferRegion(&self.dest, 0, args.0, args.1 + 12, 4);
            if let Some(d) = &self.dimensions {
                list.list
                    .CopyBufferRegion(&self.dest, 4, &d.shadow.buffer, d.offset, 16);
            }
            let src = &self.points;
            list.list.CopyBufferRegion(
                &self.dest,
                HEADER,
                &src.shadow.buffer,
                src.offset,
                src.size,
            );
        }
    }
    pub(super) fn landed(
        &self,
        window: u64,
        list: u64,
        slot: usize,
        stage: &str,
        count: u32,
        coverage: &mut Coverage,
    ) {
        let n = u64::from(count) * 4;
        if n > self.points.size {
            tracing::warn!(list, slot, count, "Arc tiles unexpected instance count");
            return;
        }
        let read = D3D12_RANGE {
            Begin: 0,
            End: (HEADER + n) as usize,
        };
        let mut data = std::ptr::null_mut();
        // SAFETY: called from read_backs after completion. Only access
        // populated words. Never follow a nonzero start instance or an
        // unverified extent to index outside the sampled subrange.
        unsafe {
            if self.dest.Map(0, Some(&read), Some(&mut data)).is_err() {
                tracing::warn!(list, slot, "Arc tiles map failed");
                return;
            }
            if !data.is_null() {
                let ptr = data.cast::<u32>();
                let start = ptr.read_unaligned();
                let dims = self.dimensions.as_ref().map(|_| {
                    (
                        f32::from_bits(ptr.add(1).read_unaligned()),
                        f32::from_bits(ptr.add(2).read_unaligned()),
                    )
                });
                let verified = dims == Some((self.expected.0 as f32, self.expected.1 as f32));
                let reciprocal_products = dims.map(|(w, h)| {
                    (
                        w * f32::from_bits(ptr.add(3).read_unaligned()),
                        h * f32::from_bits(ptr.add(4).read_unaligned()),
                    )
                });
                if start == 0 {
                    let mut grid = if verified {
                        coverage.grid(self, window, stage)
                    } else {
                        None
                    };
                    let stats = distribution(
                        (0..count as usize)
                            .map(|i| ptr.add(HEADER as usize / 4 + i).read_unaligned())
                            .inspect(|&word| {
                                if let Some(g) = grid.as_deref_mut() {
                                    g.insert(word, self.expected);
                                }
                            }),
                        self.expected,
                    );
                    tracing::info!(
                        window,
                        list,
                        slot,
                        stage,
                        count,
                        verified,
                        ?dims,
                        ?reciprocal_products,
                        ?stats,
                        "Arc tiles landed"
                    );
                } else {
                    tracing::warn!(list, slot, start, "Arc tiles nonzero start skipped");
                }
            }
            self.dest.Unmap(0, Some(&D3D12_RANGE::default()));
        }
    }
}

#[test]
fn arc_tile_alignment_uses_measured_extent_and_preserves_outliers() {
    let mut g = Grid::default();
    let extent = (768, 432);
    for x in 0..24 {
        for y in 0..14 {
            g.insert((x * 32 + 8) | ((y * 32 + 8) << 16), extent);
        }
    }
    assert_eq!(g.cells.len(), 336);
    assert_eq!(g.cells.range(..84).count(), 84);
    assert_eq!(g.residues, [256, 256]);
    assert_eq!((g.off_grid, g.invalid, g.duplicate), (0, 0, 0));
    g.insert(8 | (24 << 16), extent);
    g.insert(8 | (432 << 16), extent);
    assert_eq!(g.residues, [256, 256 | (1 << 24)]);
    assert_eq!((g.off_grid, g.invalid, g.duplicate), (1, 1, 1));
    assert_eq!(observed_alignment((1120, 624)), None);
}

#[test]
fn tile_union_counts_only_unique_cells() {
    assert_eq!(class("58eff6a8780dd898"), Some(3));
    assert_eq!(class("9620766a11d3bc13"), Some(33));
    assert_eq!(class("c6a7e6643a363179"), Some(35));
    assert_eq!(class("503485199c42e6d1"), Some(41));
    assert_eq!(class("35ae5ac539b11bdb"), Some(43));
    assert_eq!(class("643bfd75255b460a"), Some(56));
    assert_eq!(class("unknown"), None);
    let mut g = Grid::default();
    let d = (960, 544);
    for x in 0..30 {
        for y in 0..17 {
            g.insert((x * 32 + 8) | ((y * 32 + 24) << 16), d);
        }
    }
    assert_eq!(
        (g.cells.len(), g.off_grid, g.invalid, g.duplicate),
        (510, 0, 0, 0)
    );
    assert_eq!(g.cells.range(..128).count(), 128);
    for word in [8 | (24 << 16), 0, u32::MAX] {
        g.insert(word, d);
    }
    assert_eq!(
        (g.cells.len(), g.off_grid, g.invalid, g.duplicate),
        (510, 1, 1, 2)
    );
}

#[test]
fn bounded_tile_statistics() {
    assert_eq!(extent("960x544"), Some((960, 544)));
    for s in ["0x10", "32x0", "4096x4096", "4294967295x1", "x"] {
        assert_eq!(extent(s), None);
    }
    let s = distribution(
        [0, 0, 32, 64, 1 << 16, 128, u32::MAX].into_iter(),
        (128, 64),
    );
    assert_eq!((s.distinct, s.zero, s.left, s.out), (4, 2, 3, 2));
    assert_eq!((s.min, s.max, s.residues), ([0, 0], [64, 1], [1, 3]));
}
