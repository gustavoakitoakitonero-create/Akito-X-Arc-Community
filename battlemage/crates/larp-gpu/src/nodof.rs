//! Optional zero-cost depth of field removal (`LARP_DOF=off` or `LARP_DOF=0`;
//! ported from Jaxe's `nodof.rs`, GPL-3.0-or-later) and opt-in RT reflection
//! ray-rate clamping (`LARP_RT_REFL_RATE=3/4|half|quarter`).
//!
//! Opt-in only, so existing shader caches stay untouched unless enabled. When
//! enabled, only the targeted programs (23 DoF programs and/or 1 RT reflection
//! ray-binning program) retranslate once; their original container hash is
//! preserved for replacements and logs.

use std::sync::OnceLock;

use larp_shader::{Container, FourCC, HwStage, gfx10};

/// Whether depth of field is patched out (`LARP_DOF=off` or `0`).
fn off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| {
        let disable = std::env::var("LARP_DOF")
            .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "off" | "0" | "false" | "no"));
        if disable {
            tracing::info!("depth of field: off (LARP_DOF=off)");
        }
        disable
    })
}

const MAX: u32 = 0x41b8_0000; // 23.0
const MIN: u32 = 0xc1b8_0000; // -23.0
const LITERAL: u32 = 0xff;
const ZERO: u32 = 0x80; // the inline constant 0
const NOP: u32 = 0xbf80_0000;

/// The words to change in `code` (a pixel or compute program's GFX10 code): byte offset and new word.
fn clamps(code: &[u8]) -> Vec<(usize, u32)> {
    let Ok(insns) = gfx10::decode(code) else { return Vec::new() };
    let mut lows: Vec<u32> = Vec::new();
    let mut out = Vec::new();
    for i in &insns {
        match *i.words.as_slice() {
            // s_mov_b32 s<d>, -23.0
            [w, MIN] if w & 0xff80_ffff == 0xbe80_03ff => lows.push((w >> 16) & 0x7f),
            // v_med3_f32 with no abs, clamp or output modifiers, its high bound the literal 23.0
            [w0, w1, MAX] if w0 >> 8 == 0x00d5_5700 && w1 >> 27 == 0 => {
                let (low, high) = ((w1 >> 9) & 0x1ff, (w1 >> 18) & 0x1ff);
                if high == LITERAL && (low == ZERO || lows.contains(&low)) {
                    let mov = 0x7e00_0200 | ((w0 & 0xff) << 17) | ZERO;
                    out.extend([(i.offset, mov), (i.offset + 4, NOP), (i.offset + 8, NOP)]);
                }
            }
            _ => {}
        }
    }
    out
}

/// `bytes` with the depth of field's clamps zeroed when `LARP_DOF=off` and the
/// container is one of its programs, or with `CS_RayBudgeting_Cull_RayBinning`
/// (`03e3e26783a5799b`) ray-rate clamped when `LARP_RT_REFL_RATE=3/4|half|quarter`;
/// otherwise `None` (caller keeps `bytes`).
pub(crate) fn patched(bytes: &[u8], hash: &str) -> Option<Vec<u8>> {
    if off() && PROGRAMS.contains(&hash) {
        let mut out = bytes.to_vec();
        let changed = repack_with(&mut out, clamps) / 3;
        tracing::info!(program = hash, clamps = changed, "depth of field: circle-of-confusion clamps zeroed");
        return Some(out);
    }
    if hash == RT_REFL_BUDGET_HASH
        && let Some(rate) = rt_refl_rate()
    {
        let mut out = bytes.to_vec();
        let words = repack_with(&mut out, |code| rt_refl_rate_patches(code, rate));
        if words != match rate { RtReflRate::ThreeQuarter => 2, RtReflRate::Half => 3, RtReflRate::Quarter => 4 } {
            tracing::warn!(program=hash, words, "BM4 RT budget pattern incomplete: using original program");
            return None;
        }
        tracing::info!(
            program = hash,
            rate = rate.name(),
            words,
            "rt reflections: ray-rate tier clamped (LARP_RT_REFL_RATE)"
        );
        return Some(out);
    }
    None
}

const RT_REFL_BUDGET_HASH: &str = "03e3e26783a5799b"; // CS_RayBudgeting_Cull_RayBinning

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RtReflRate {
    ThreeQuarter,
    Half,
    Quarter,
}

impl RtReflRate {
    fn name(self) -> &'static str {
        match self {
            Self::ThreeQuarter => "3/4",
            Self::Half => "half",
            Self::Quarter => "quarter",
        }
    }
}

fn rt_refl_rate() -> Option<RtReflRate> {
    static RATE: OnceLock<Option<RtReflRate>> = OnceLock::new();
    *RATE.get_or_init(|| {
        let raw = std::env::var("LARP_RT_REFL_RATE").ok()?;
        let parsed = match raw.trim().to_ascii_lowercase().as_str() {
            "" | "0" | "off" | "full" | "1" => None,
            "3/4" | "0.75" | "threequarter" => Some(RtReflRate::ThreeQuarter),
            "half" | "1/2" | "0.5" | "checkerboard" => Some(RtReflRate::Half),
            "quarter" | "1/4" | "0.25" => Some(RtReflRate::Quarter),
            other => {
                tracing::warn!(value = other, "LARP_RT_REFL_RATE: expected 3/4, half, quarter or off; ignoring");
                None
            }
        };
        if let Some(r) = parsed {
            tracing::info!(rate = r.name(), "rt reflections: LARP_RT_REFL_RATE active");
        }
        parsed
    })
}

/// Exact GFX10 VOPC tier comparisons in `CS_RayBudgeting_Cull_RayBinning` (`03e3e26783a5799b`):
/// - `0x7d84_1883`: `v_cmp_eq_u32  vcc,  3, v12` (tier 3 = full rate)
/// - `0x7da4_1882`: `v_cmpx_eq_u32 exec, 2, v12` (tier 2 = 3/4 rate)
/// - `0x7da4_1881`: `v_cmpx_eq_u32 exec, 1, v12` (tier 1 = 1/2 checkerboard rate)
/// - `0x7d84_1880`: `v_cmp_eq_u32  vcc,  0, v12` (tier 0 = 1/4 quarter rate)
/// Clamping swaps higher-tier `eq` checks to impossible inline constant `9` (`0x89`)
/// and widens the target tier's `eq` to `le` (`<= v12`) so all higher tiers fall into it.
fn rt_refl_rate_patches(code: &[u8], rate: RtReflRate) -> Vec<(usize, u32)> {
    const EQ_3: u32 = 0x7d84_1883;
    const EQ_2: u32 = 0x7da4_1882;
    const EQ_1: u32 = 0x7da4_1881;
    const EQ_0: u32 = 0x7d84_1880;
    const NEVER_VCC: u32 = 0x7d84_1889;  // v_cmp_eq_u32  vcc,  9, v12
    const NEVER_EXEC: u32 = 0x7da4_1889; // v_cmpx_eq_u32 exec, 9, v12
    const LE_2: u32 = 0x7da6_1882;       // v_cmpx_le_u32 exec, 2, v12
    const LE_1: u32 = 0x7da6_1881;       // v_cmpx_le_u32 exec, 1, v12
    const LE_0: u32 = 0x7d86_1880;       // v_cmp_le_u32  vcc,  0, v12

    let Ok(insns) = gfx10::decode(code) else { return Vec::new() };
    let mut out = Vec::new();
    for i in &insns {
        if let [w] = *i.words.as_slice() {
            let new = match (rate, w) {
                (RtReflRate::ThreeQuarter, EQ_3) => Some(NEVER_VCC),
                (RtReflRate::ThreeQuarter, EQ_2) => Some(LE_2),
                (RtReflRate::Half, EQ_3) => Some(NEVER_VCC),
                (RtReflRate::Half, EQ_2) => Some(NEVER_EXEC),
                (RtReflRate::Half, EQ_1) => Some(LE_1),
                (RtReflRate::Quarter, EQ_3) => Some(NEVER_VCC),
                (RtReflRate::Quarter, EQ_2) => Some(NEVER_EXEC),
                (RtReflRate::Quarter, EQ_1) => Some(NEVER_EXEC),
                (RtReflRate::Quarter, EQ_0) => Some(LE_0),
                _ => None,
            };
            if let Some(word) = new {
                out.push((i.offset, word));
            }
        }
    }
    out
}

/// In `container` (a copy, changed in place): each native program blob of its `DXIL` part (`XDAT` entries of
/// the native kind, each an `XBCH` zlib stream of the code) inflated, patched with `find`, and
/// deflated again into the same slot. Returns total patched dwords.
fn repack_with(container: &mut [u8], mut find: impl FnMut(&[u8]) -> Vec<(usize, u32)>) -> usize {
    const XDAT: usize = 0x18;
    const NATIVE: u32 = 0x0d;
    const XBCH_HEADER: usize = 0x18;
    let u32_at = |b: &[u8], at: usize| b.get(at..at + 4).map(|w| u32::from_le_bytes(w.try_into().unwrap()));
    let u64_at = |b: &[u8], at: usize| b.get(at..at + 8).map(|w| u64::from_le_bytes(w.try_into().unwrap()));
    let Some(part_at) = Container::parse(container)
        .ok()
        .and_then(|c| c.part(FourCC::DXIL).map(|p| p.data.as_ptr() as usize - container.as_ptr() as usize))
    else {
        return 0;
    };
    let mut changed = 0;
    let part = &container[part_at..];
    if part.get(XDAT..XDAT + 4) != Some(b"XDAT".as_slice()) {
        return 0;
    }
    let count = u32_at(part, XDAT + 4).unwrap_or(0).min(64) as usize;
    let mut blobs = Vec::new();
    for i in 0..count {
        let at = XDAT + 12 + 12 * i;
        if u32_at(part, at) == Some(NATIVE)
            && let (Some(offset), Some(size)) = (u32_at(part, at + 4), u32_at(part, at + 8))
        {
            blobs.push((part_at + offset as usize, size as usize));
        }
    }
    for (at, size) in blobs {
        let Some(blob) = container.get(at..at + size) else { continue };
        if blob.get(0..4) != Some(b"XBCH".as_slice()) {
            continue;
        }
        let (Some(packed), Some(unpacked)) = (u64_at(blob, 8), u64_at(blob, 16)) else { continue };
        let (packed, unpacked) = (packed as usize, unpacked as usize);
        if unpacked > 16 << 20 || XBCH_HEADER + packed > size {
            continue;
        }
        let Some(mut code) = inflate(&blob[XBCH_HEADER..XBCH_HEADER + packed], unpacked) else { continue };
        let mut words = Vec::new();
        if let Ok(programs) = larp_shader::native_programs(&rebuilt(blob, &code)) {
            for p in programs.iter().filter(|p| matches!(p.stage, HwStage::Ps | HwStage::Cs)) {
                let found = find(&p.code);
                if found.is_empty() || p.code.len() < 16 {
                    continue;
                }
                if let Some(start) = code.windows(p.code.len()).position(|w| w == p.code.as_slice()) {
                    words.extend(found.into_iter().map(|(o, w)| (start + o, w)));
                }
            }
        }
        if words.is_empty() {
            continue;
        }
        for &(o, w) in &words {
            code[o..o + 4].copy_from_slice(&w.to_le_bytes());
        }
        let mut stream = vec![0u8; zlib_rs::compress_bound(code.len())];
        let (stream, rc) = zlib_rs::compress_slice(&mut stream, &code, zlib_rs::DeflateConfig::new(9));
        if rc != zlib_rs::ReturnCode::Ok || XBCH_HEADER + stream.len() > size {
            tracing::warn!(new = stream.len(), slot = size, "shader patch: a program's code did not fit its slot again; left as it was");
            continue;
        }
        let blob = &mut container[at..at + size];
        blob[8..16].copy_from_slice(&(stream.len() as u64).to_le_bytes());
        blob[XBCH_HEADER..XBCH_HEADER + stream.len()].copy_from_slice(stream);
        blob[XBCH_HEADER + stream.len()..].fill(0);
        changed += words.len();
    }
    changed
}

fn rebuilt(blob: &[u8], code: &[u8]) -> Vec<u8> {
    let mut stream = vec![0u8; zlib_rs::compress_bound(code.len())];
    let (stream, _) = zlib_rs::compress_slice(&mut stream, code, zlib_rs::DeflateConfig::new(1));
    let mut x = blob[..0x18].to_vec();
    x[8..16].copy_from_slice(&(stream.len() as u64).to_le_bytes());
    x.extend_from_slice(stream);
    let mut part = vec![0u8; 0x18];
    part.extend_from_slice(b"XDAT");
    part.extend_from_slice(&1u32.to_le_bytes());
    part.extend_from_slice(&0u32.to_le_bytes());
    let entry_end = part.len() + 12;
    part.extend_from_slice(&0x0du32.to_le_bytes());
    part.extend_from_slice(&(entry_end as u32).to_le_bytes());
    part.extend_from_slice(&(x.len() as u32).to_le_bytes());
    part.extend_from_slice(&x);
    part
}

fn inflate(stream: &[u8], expected: usize) -> Option<Vec<u8>> {
    let mut out = vec![0u8; expected];
    let (got, rc) = zlib_rs::decompress_slice(&mut out, stream, zlib_rs::InflateConfig::default());
    (rc == zlib_rs::ReturnCode::Ok && got.len() == expected).then_some(out)
}

const PROGRAMS: [&str; 23] = [
    "03c01507703d7449", // DepthOfField: CS_MainBlur
    "0e0a8a266fe79a4a", // CS_SkipComposite
    "291822a279c07067", // CS_DOF2TileClassificationDownsample8x8
    "2b17036bf3a1d615", // CS_TileClassificationNeighborhood3x3
    "2d6aa72e59ad512f", // CS_PrefilterBoundaryColorFullRes
    "317f9d22d946ff2e", // CS_TileClassificationDownsample8x8
    "3e899614f7e93280", // CS_SkipPrefilterColor
    "445c61b3089eb8f0", // CS_TileClassificationNeighborhoodBoundaryWithLookingGlassMask
    "44fdeb707f882b7d", // CS_PrefilterBoundaryColor
    "4786c6423491f17d", // PS_CopyColorAndCoC
    "625d0224090f4914", // CS_PrefilterColor
    "6aa0d2e1c65940f3", // CS_TileClassificationDownsample3x3
    "71a05a51672e23a0", // CS_SimpleMainBlur
    "83d6b67393c1aa6d", // TAA: CS_SceneColorTemporalResolveDOFAware
    "857144d087e8dbcb", // TAA: CS_SceneColorTemporalResolveWithLumaDOFAware
    "8bdf68156179f2a0", // CS_Composite
    "b2b1ea29bc3987db", // TAA: CS_SceneColorTemporalResolveDualOutputWithLumaDOFAware
    "c89f7bd38af4f529", // TAA: CS_SceneColorTemporalResolveDualOutputDOFAware
    "e080e6a7cfb63a5b", // CS_ResetIndirectArgsBuffer
    "eeed5064d5ad1c77", // CS_PrefilterColorFullRes
    "f83f0ca30c60c3ac", // CS_TileClassificationNeighborhood3x3WithLookingGlassMask
    "f8a6133bfedc5759", // CS_TileClassificationNeighborhoodBoundary
    "f987c56098b9faff", // PS_DownsampleColorAndCoC
];

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    #[test]
    fn the_circle_of_confusion_clamps_become_zero() {
        let code = bytes(&[
            0xbe88_03ff, 0xc1b8_0000,
            0xd557_0001, 0x03fc_1102, 0x41b8_0000,
            0xd557_0007, 0x03fd_0107, 0x41b8_0000,
            0xd557_0002, 0x03fc_1302, 0x41b8_0000,
            0xbf81_0000,
        ]);
        assert_eq!(clamps(&code), [(8, 0x7e02_0280), (12, NOP), (16, NOP), (20, 0x7e0e_0280), (24, NOP), (28, NOP)]);
    }

    #[test]
    fn the_list_is_of_program_names() {
        assert!(PROGRAMS.iter().all(|h| h.len() == 16 && h.bytes().all(|c| c.is_ascii_hexdigit())));
    }

    #[test]
    fn rt_refl_rate_clamps_exact_v12_tiers() {
        let code = bytes(&[
            0x7d84_1883, // v_cmp_eq_u32  vcc,  3, v12
            0x7da4_1882, // v_cmpx_eq_u32 exec, 2, v12
            0x7da4_1881, // v_cmpx_eq_u32 exec, 1, v12
            0x7d84_1880, // v_cmp_eq_u32  vcc,  0, v12
            0xbf81_0000, // s_endpgm
        ]);
        assert_eq!(
            rt_refl_rate_patches(&code, RtReflRate::ThreeQuarter),
            [(0, 0x7d84_1889), (4, 0x7da6_1882)]
        );
        assert_eq!(
            rt_refl_rate_patches(&code, RtReflRate::Half),
            [(0, 0x7d84_1889), (4, 0x7da4_1889), (8, 0x7da6_1881)]
        );
        assert_eq!(
            rt_refl_rate_patches(&code, RtReflRate::Quarter),
            [(0, 0x7d84_1889), (4, 0x7da4_1889), (8, 0x7da4_1889), (12, 0x7d86_1880)]
        );
    }
}
