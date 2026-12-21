// SPDX-License-Identifier: GPL-3.0-or-later
//! Opt-in before/after R16G16_FLOAT motion strips for the bridge incident.
//! Same count of draw samples and same 64 KiB charge, no new barrier.
use super::*;
use std::io::Write;
const W: usize = 1280;
const Y: [u32; 5] = [75, 103, 195, 231, 319];
const PITCH: usize = W * 4;
const BASE: usize = 2 * LANE;
const HALF: usize = PITCH * Y.len();
const SIZE: usize = BASE + 2 * HALF;
const _: () = assert!(SIZE <= 65536 && BASE % 512 == 0 && PITCH % 512 == 0);
const TOP: usize = 512;
const EXTRA: usize = TOP * 4;
const V2: usize = SIZE + 2 * EXTRA;
const _: () = assert!(V2 == 65536 && EXTRA % 512 == 0);

const _: () = assert!(BASE + 8 * scan::Scan::WORDS == V2);
pub(super) fn v3() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_ARC_BRIDGE_ROWS").as_deref() == Ok("9398-v3"))
}
pub(super) fn args_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("LARP_ARC_BRIDGE_ARGS").as_deref() == Ok("single-v1"))
}
pub(super) fn upper() -> bool {
    static TOP_ROW: OnceLock<bool> = OnceLock::new();
    v3() || *TOP_ROW.get_or_init(|| std::env::var("LARP_ARC_BRIDGE_ROWS").as_deref() == Ok("9398-v2"))
}
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        (upper() || std::env::var("LARP_ARC_BRIDGE_ROWS").as_deref() == Ok("9398-v1"))
            && crate::host::arc_args::mesh_input::stripe_9332()
            && field::on()
            && host::host().is_some_and(|h| h.is_arc_b580())
    })
}
pub(super) fn extend(lay: &mut Layout, d: &D3D12_RESOURCE_DESC) {
    if ((d.Width == 1280 && d.Height == 720) ||
        (v3() && d.Width == 1120 && d.Height == 624))
        && d.Format.0 == 34
        && !lay.whole
        && lay.bytes == BASE
        && lay.stride == 4
        && lay.fp.Footprint.Format.0 == 34
        && on()
    {
        if v3() { lay.scan = scan::Scan::new(d.Width, d.Height); }
        lay.bytes = if upper() { V2 } else { SIZE };
    }
}
fn applies(p: &Plane) -> bool {
    p.format == 34 && !p.layout.whole && matches!(p.layout.bytes, SIZE | V2) && p.layout.stride == 4
}
pub(super) fn copy(p: &Plane, list: &HostList, second: bool, from: &D3D12_TEXTURE_COPY_LOCATION) {
    if !applies(p) {
        return;
    }
    let top = p.layout.bytes == V2;
    let half = (p.layout.bytes - BASE) / 2;
    let count = if p.layout.scan.is_some() { 7 } else { Y.len() + usize::from(top) };
    for i in 0..count {
        let (left, y, width, offset) = if let Some(scan) = p.layout.scan {
            let (x,y,w) = scan.row(i);
            (x, y, w as usize, i * 4096)
        } else {
            (0, Y.get(i).copied().unwrap_or(26), if i == Y.len() { TOP } else { W }, i * PITCH)
        };
        let mut fp = p.layout.fp;
        fp.Offset = (BASE + usize::from(second) * half + offset) as u64;
        fp.Footprint.Width = width as u32;
        fp.Footprint.RowPitch = (width * 4) as u32;
        let rect = D3D12_BOX {
            left,
            right: left + width as u32,
            top: y,
            bottom: y + 1,
            front: 0,
            back: 1,
        };
        // SAFETY: called between the point sample's transitions on these same
        // live resources. Each full row has its own aligned, in-bounds range.
        unsafe {
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&p.dest),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: fp,
                },
            };
            list.list
                .CopyTextureRegion(&to, 0, 0, 0, from, Some(&rect as *const _));
        }
    }
}
// Compare absolute binary16 encodings in the finite range. Infinity, NaN
// and the game's negative clear value are distinct from this indicator.
fn extreme(bits: u32) -> bool {
    let x = bits & 0x7fff;
    let y = (bits >> 16) & 0x7fff;
    bits != 0xf0e2f0e2 && x < 0x7c00 && y < 0x7c00 && (x > 0x6500 || y > 0x61a0)
}
// Never canonicalize NaNs. The raw sign and payload are useful for identifying clears.
fn invalid(bits: u32) -> (bool, bool) {
    let v = [bits & 0x7fff, (bits >> 16) & 0x7fff];
    (v.iter().any(|&c| c > 0x7c00), v.contains(&0x7c00))
}
// PID 19716, frame 5711: most visible vectors are finite and below
// the image extent. Count changes into this range only after the fence.
// Both components must be finite. 0x5400 is 64.0 in binary16.
fn moderate(word: u32) -> bool {
    let x=word & 0x7fff;
    let y=(word >> 16) & 0x7fff;
    x <= 0x6500 && y <= 0x61a0 && (x > 0x5400 || y > 0x5400)
}
#[test]
fn arc_19716_moderate_is_distinct() {
    for w in [0x5010deb9,0x5012deb9,0xd638d6c7,0x6500,0xe1a00000,0x5401] {
        assert!(moderate(w) && !extreme(w));
    }
    for w in [0xf0e2f0e2,0xfe00fe00,0x7bffdff2,0xbd4c6956,0x7c005401,0x5400d400,0] {
        assert!(!moderate(w));
    }
}
fn coord(i: usize) -> (usize, u32) {
    if i < HALF / 4 {
        (i % W, Y[i / W])
    } else {
        (i - HALF / 4, 26)
    }
}
pub(super) fn inspect<T>(p: &Plane, f: impl FnOnce(&[u32], &[u32]) -> T) -> Option<T> {
    if !applies(p) {
        return None;
    }
    let mut ptr = std::ptr::null_mut();
    // SAFETY: both copies have completed, mapped bytes have no padding and
    // the callback cannot return a borrowed slice. No write to this buffer.
    unsafe {
        p.dest
            .Map(
                0,
                Some(&D3D12_RANGE {
                    Begin: BASE,
                    End: p.layout.bytes,
                }),
                Some(&mut ptr),
            )
            .ok()?;
        let out = if !ptr.is_null() && ptr.cast::<u32>().is_aligned() {
            let data = std::slice::from_raw_parts(
                ptr.cast::<u8>().add(BASE).cast::<u32>(),
                (p.layout.bytes - BASE) / 4,
            );
            let (a, b) = data.split_at(data.len() / 2);
            Some(f(a, b))
        } else {
            None
        };
        p.dest.Unmap(0, Some(&D3D12_RANGE::default()));
        out
    }
}
// A sparse XeSS input has only its first half initialized. Never inspect
// the unwritten after-image. A different prefix prevents v2 decoding.
fn input_rows(s: &Sample, list: u64) {
    let p=&s.source;
    let Some(plan)=p.layout.scan else {return};
    let Some(dir)=crate::capture::folder() else {return};
    if p.owner==0 || p.layout.bytes!=V2 {return;}
    static INPUTS:AtomicUsize=AtomicUsize::new(0);
    if INPUTS.fetch_add(1,Relaxed)>=96 {return;}
    let bytes=4*scan::Scan::WORDS;
    let name=format!("bridge3-input-{}x{}-{}-{list}-{}.bin",plan.width,plan.height,s.pair,p.owner);
    let mut ptr=std::ptr::null_mut();
    // SAFETY: landed after the list fence. Only the compact rows of the first
    // side are initialized. Their contiguous bounds are checked above.
    unsafe {
        if p.dest.Map(0, Some(&D3D12_RANGE{Begin:BASE,End:BASE+bytes}),Some(&mut ptr)).is_err(){return;}
        if !ptr.is_null() {
            let data=std::slice::from_raw_parts(ptr.cast::<u8>().add(BASE),bytes);
            match std::fs::File::create_new(dir.join(&name)).and_then(|mut f|f.write_all(data)) {
                Ok(())=>tracing::info!(list,pair=s.pair,owner=p.owner,bytes,file=%name,"Arc bridge input"),
                Err(e)=>tracing::warn!(list,error=%e,"Arc bridge input unavailable"),
            }
        }
        p.dest.Unmap(0,Some(&D3D12_RANGE::default()));
    }
}

// In PID 2928, (79,26) was 0x503e6440 at 16998, then 0xfe00fe00.
// A moderate-only precursor is invisible to the extreme/NaN filter.
// Reserve at most sixteen of the same 256 files; no extra GPU copies.
fn upper_precursor(before: u32, after: u32, upper_new: usize) -> bool {
    (before != after && moderate(after)) || upper_new >= 16
}

#[test]
fn arc_16998_retains_finite_precursor_only() {
    assert!(upper_precursor(0xf0e2f0e2,0x503e6440,0));
    assert!(upper_precursor(0x503e6441,0x503e6440,0));
    assert!(!upper_precursor(0x503e6440,0x503e6440,0));
    assert!(!upper_precursor(0x503e6440,0xfe00fe00,0));
    assert!(!upper_precursor(0xfe00fe00,0x319ca9a3,15));
    assert!(upper_precursor(0,0,16));
}

pub(super) fn landed(s: &Sample, list: u64) {
    static FILES: AtomicUsize = AtomicUsize::new(0);
    let p = &s.source;
    if s.pair != 0 && p.layout.scan.is_some() && applies(p) {
        input_rows(s, list);
    }
    if s.pair != 0 || !applies(p) {
        return;
    }
    let seq = s.seq;
    let owner = p.owner;
    let scan = p.layout.scan;
    let coord = |i| scan.map_or_else(|| coord(i), |plan| plan.coord(i));
    let extreme = |word:u32| {
        if scan.is_some_and(|s|s.width==1120) {
            let x=word & 0x7fff;
            let y=(word>>16) & 0x7fff;
            word!=0xf0e2f0e2 && x<0x7c00 && y<0x7c00 && (x>0x6460 || y>0x60e0)
        } else {extreme(word)}
    };
    let moderate = |word| moderate(word) && !extreme(word);
    if inspect(p, |a, b| {
        let mut changed = 0;
        let mut hit = 0;
        let mut first = None;
        let mut nan_new = 0;
        let mut infinity_new = 0;
        let mut first_invalid = None;
        let (mut pre_invalid, mut post_invalid) = (0usize, 0usize);
        let (mut pre_ext, mut post_ext, mut pre_nan, mut post_nan) = (0usize, 0usize, 0usize, 0usize);
        let mut onset = 0usize;
        let mut first_onset = None;
        let mut to_moderate = 0usize;
        let mut upper_new = 0usize;
        let middle = scan.is_some() && args_enabled();
        let mut middle_changed = 0usize;
        let mut first_moderate = None;
        let top = p.layout.bytes == V2;
        for (i, (&v, &w)) in a.iter().zip(b).enumerate() {
            changed += usize::from(v != w);
            if extreme(v) || extreme(w) {
                hit += 1;
                if v != w && first.is_none() {
                    first = Some((coord(i), v, w));
                }
            }
            if top {
                let (n0, i0) = invalid(v);
                let (n1, i1) = invalid(w);
                let (e0, e1) = (extreme(v), extreme(w));
                pre_ext += usize::from(e0);
                post_ext += usize::from(e1);
                pre_nan += usize::from(n0);
                post_nan += usize::from(n1);
                pre_invalid += usize::from(n0 || i0);
                post_invalid += usize::from(n1 || i1);
                if !(e0 || n0 || i0) && (e1 || n1 || i1) {
                    onset += 1;
                    first_onset.get_or_insert((coord(i), v, w));
                }
            }
            if top && v != w {
                if middle && scan::Scan::middle(i) && moderate(w) {
                    middle_changed += 1;
                }
                if moderate(w) && !moderate(v) {
                    to_moderate += 1;
                    upper_new += usize::from(i >= if scan.is_some() {6144} else {HALF / 4});
                    first_moderate.get_or_insert((coord(i), v, w));
                }
                let (nan, inf) = invalid(w);
                let (was_nan, was_inf) = invalid(v);
                nan_new += usize::from(nan && !was_nan);
                infinity_new += usize::from(inf && !was_inf);
                if (nan || inf) && first_invalid.is_none() {
                    first_invalid = Some((coord(i), v, w));
                }
            }
        }
        let cell = scan.map_or(W+667, |s|s.index(1,667));
        let upper = scan.map_or(HALF/4+79, |s|s.index(6,79));
        let upper_cell = a.get(upper).zip(b.get(upper));
        let sky_cell = scan.map(|s| {let i=s.index(5,669); (a[i], b[i])});
        tracing::info!(
            window = s.window,
            list,
            seq,
            owner,
            initial = p.initial,
            restored = p.initial,
            changed,
            hit,
            ?first,
            ?first_invalid,
            ?upper_cell, ?sky_cell, ?scan,
            nan_new,
            infinity_new,
            pre_ext, post_ext, pre_nan, post_nan, pre_invalid, post_invalid, onset, ?first_onset,
            to_moderate, ?first_moderate, upper_new, middle_changed,
            a = a[cell],
            b = b[cell],
            "Arc bridge strips"
        );
        // Persistent clear patterns cannot consume the entire v2 file budget.
        let save = if top {
            first.is_some() || first_invalid.is_some()
        } else {
            hit != 0
        };
        static PRECURSORS: AtomicUsize = AtomicUsize::new(0);
        if owner == 0 { return; }
        let extra = !save && top && (upper_cell.is_some_and(|(&v, &w)| upper_precursor(v, w, upper_new))
            || sky_cell.is_some_and(|(v,w)| v != w))
            && PRECURSORS.fetch_add(1, Relaxed) < 16;
        // A wide finite change on row 231 can miss both upper probes.
        // Keep at most 16 such brackets within the existing 256-file cap.
        static MIDDLE: AtomicUsize = AtomicUsize::new(0);
        let mid = !save && !extra && scan::Scan::keep_middle(middle_changed)
            && MIDDLE.fetch_add(1, Relaxed) < 16;
        if !(save || extra || mid) || FILES.fetch_add(1, Relaxed) >= 256 {
            return;
        }
        let Some(dir) = crate::capture::folder() else {
            return;
        };
        let name = if let Some(s) = scan {
            format!("bridge3-{}x{}-{list}-{seq}-{owner}.bin",s.width,s.height)
        } else {format!("bridge-{list}-{seq}-{owner}.bin")};
        let mut data = Vec::with_capacity(p.layout.bytes - BASE);
        for word in a.iter().chain(b) {
            data.extend_from_slice(&word.to_le_bytes());
        }
        match std::fs::File::create_new(dir.join(&name)).and_then(|mut file| file.write_all(&data))
        {
            Ok(()) => {
                tracing::info!(list, seq, owner, bytes=data.len(), file=%name, "Arc bridge landed")
            }
            Err(e) => tracing::warn!(list, seq, owner, error=%e, "Arc bridge unavailable"),
        }
    })
    .is_none()
    {
        tracing::warn!(list, seq, owner, "Arc bridge map failed");
    }
}
#[test]
fn arc_bridge_strips_threshold_and_offsets() {
    assert_eq!((BASE, HALF, SIZE), (10240, 25600, 61440));
    assert_eq!(Y[1], 103);
    assert_eq!(Y[2], 195);
    for word in [
        0, 0xfe00fe00, 0x7c006956, 0xf0e2f0e2, 0x61a06500, 0xe1a0e500,
    ] {
        assert!(!extreme(word));
    }
    for word in [0xbd4c6956, 0x6501, 0xe501, 0x61a10000, 0xe1a10000] {
        assert!(extreme(word));
    }
}

#[test]
fn arc_bridge_top_row_offsets_and_nan_payload() {
    assert_eq!(coord(W + 667), (667, 103));
    assert_eq!(coord(6399), (1279, 319));
    assert_eq!(coord(6479), (79, 26));
    assert_eq!(coord(6911), (511, 26));
    assert_eq!(invalid(0xfe00fe00), (true, false));
    assert_eq!(invalid(0xfc007e00), (true, true));
    assert_eq!(invalid(0xf0e2f0e2), (false, false));
    assert_eq!(invalid(0xbd4c6956), (false, false));
    for i in 0..=Y.len() {
        let offset = BASE + i * PITCH;
        let width = if i == Y.len() { EXTRA } else { PITCH };
        assert_eq!(offset % 512, 0);
        assert!((offset + width) <= BASE + HALF + EXTRA);
        assert!(offset + width + HALF + EXTRA <= V2);
    }
}
