//! The wave-wide retry ([`super::widen`]) of SCC of a mask operation joined with a scalar test
//! behind a per-lane skip (`lower.rs`: "SCC of a mask operation ... joined with a scalar
//! test"), in thread groups of one console wave and of several, with and without a group
//! barrier in the skipped region.

use super::{HostShader, ShaderError};
use crate::native::{ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};
use crate::{io, ir, resource, structure};

const S_ENDPGM: u32 = 0xBF81_0000;
const S_BARRIER: u32 = 0xBF8A_0000;
const VCC_LO: u32 = 106;
const EXEC_LO: u32 = 126;

/// SOP1 `s_mov_b32 sdst, src0`.
const fn s_mov_b32(sdst: u32, src0: u32) -> u32 {
    0xBE80_0000 | sdst << 16 | 0x03 << 8 | src0
}

/// SMEM `s_load_dwordx4 s[dst:dst+3], s[base:base+1], 0`.
const fn s_load_dwordx4(dst: u32, base: u32) -> [u32; 2] {
    [0x3D << 26 | 0x02 << 18 | dst << 6 | (base >> 1), 125 << 25]
}

/// The per-lane skip around a mask operation whose SCC ("some lane is left") is read after the
/// join, as the compiler writes it: `v_cmp_eq_u32 vcc, 0, v0` (lane 0), `s_and_saveexec` into
/// `s[20..]` (its SCC, no lane, is what the skip brings), `s_cbranch_execz` over the region,
/// in the region `s_and` of VCC and EXEC into `s[22..]` (its SCC: some lane), then
/// `s_cselect_b32 s23, 1, 0` after the join, EXEC restored, and `v0 = s23`. `barrier`: an
/// `s_barrier` in the region after the `s_and`.
fn scc_after_skip(wave64: bool, barrier: bool) -> Vec<u32> {
    let (saveexec, and, or) = if wave64 { (0x24, 0x0F, 0x11) } else { (0x3C, 0x0E, 0x10) };
    let mut body = vec![
        // v_cmp_eq_u32 vcc, 0, v0
        0x7C00_0000 | 0xC2 << 17 | 128,
        // s_and_saveexec s20, vcc
        0xBE80_0000 | 20 << 16 | saveexec << 8 | VCC_LO,
        // s_cbranch_execz over the region
        0xBF80_0000 | 8 << 16 | (1 + u32::from(barrier)),
        // s_and s22, vcc, exec
        0x8000_0000 | and << 23 | 22 << 16 | EXEC_LO << 8 | VCC_LO,
    ];
    if barrier {
        body.push(S_BARRIER);
    }
    body.extend([
        // s_cselect_b32 s23, 1, 0
        0x8000_0000 | 0x0A << 23 | 23 << 16 | 128 << 8 | 129,
        // s_or exec, exec, s20
        0x8000_0000 | or << 23 | EXEC_LO << 16 | 20 << 8 | EXEC_LO,
        // v_mov_b32 v0, s23
        0x7E00_0000 | 0x001 << 9 | 23,
    ]);
    body
}

/// A console compute program in a group of `threads` (a wave64 one with `wave64`) with a raw
/// buffer view in its table (`s4`, `s0..s3` root constants): `s[8:11]` holds the view, then
/// `body` runs and every lane stores `v0` at byte 0. Translated as [`super::emit`] does, its
/// retries included.
fn emitted(body: &[u32], threads: u32, wave64: bool) -> Result<HostShader, ShaderError> {
    let mut words = vec![s_mov_b32(5, 0x80)];
    words.extend_from_slice(&s_load_dwordx4(8, 4));
    words.extend_from_slice(body);
    // buffer_store_dword v0, off, s[8:11], 0
    words.extend([0x38 << 26 | 0x1C << 18, 0x80 << 24 | (8 >> 2) << 16]);
    words.push(S_ENDPGM);
    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64,
        vgprs: 8,
        layout: vec![
            RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
            RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
        ],
        used: vec![UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 4,
            user_data: 4,
            slot: 1,
        }],
        io: StageIo::Cs(ComputeIo { rsrc2: 5 << 1, threads: [threads, 1, 1] }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    let st = structure::structure(&p).expect("structure");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
    let io = io::raise(&p, &native).expect("io::raise");
    let c = crate::dxbc::Container { digest: [0; 16], version: (0, 0), size: 0, parts: Vec::new(), raw: &[] };
    let shader = super::emit(&c, &native, &p, &st, &io, &res)?;
    if let Ok(mut v) = super::validator::Validator::load(super::validator::Validator::default_path().as_deref()) {
        let mut copy = shader.dxil.clone();
        v.validate(&mut copy).expect("DXIL validation failed");
    }
    Ok(shader)
}

/// The test program is the case the retry is for: SCC of a mask operation
/// ([`structure::Structured::scc_some`]) joined behind the per-lane skip.
#[test]
fn the_test_program_joins_an_scc_of_a_mask_operation() {
    let body = scc_after_skip(false, false);
    let p = {
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_dwordx4(8, 4));
        words.extend_from_slice(&body);
        words.push(S_ENDPGM);
        words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>()
    };
    let p = ir::build(&p, false, 8).expect("ir::build");
    let st = structure::structure(&p).expect("structure");
    assert!(!st.scc_some.is_empty(), "no SCC of a mask operation in the test program");
}

/// In a group of one console wave the retry takes the skip wave-wide and the program
/// translates, a barrier in the region or not (the whole group is the wave, which enters or
/// does not).
#[test]
fn an_scc_join_in_a_group_of_one_wave_is_taken_wave_wide() {
    for (threads, wave64) in [(32, false), (64, true)] {
        for barrier in [false, true] {
            let r = emitted(&scc_after_skip(wave64, barrier), threads, wave64);
            assert!(r.is_ok(), "{threads} threads, wave64 {wave64}, barrier {barrier}: {:?}", r.err());
        }
    }
}

/// In a group of several console waves without a barrier in the region each wave takes the
/// skip on its own, as on the console: still taken wave-wide, as before.
#[test]
fn an_scc_join_in_a_group_of_several_waves_without_a_barrier_is_taken_wave_wide() {
    for (threads, wave64) in [(128, false), (128, true)] {
        let r = emitted(&scc_after_skip(wave64, false), threads, wave64);
        assert!(r.is_ok(), "{threads} threads, wave64 {wave64}: {:?}", r.err());
    }
}

/// A barrier after the join, outside the region, in a group of several console waves: every
/// wave reaches it whichever way it went, so the skip is still taken wave-wide.
#[test]
fn an_scc_join_before_a_group_barrier_in_several_waves_is_taken_wave_wide() {
    for (threads, wave64) in [(128, false), (128, true)] {
        let mut body = scc_after_skip(wave64, false);
        body.push(S_BARRIER);
        let r = emitted(&body, threads, wave64);
        assert!(r.is_ok(), "{threads} threads, wave64 {wave64}: {:?}", r.err());
    }
}

/// With an `s_barrier` in the region, in a group of several console waves: a wave with no lane
/// in the region would not reach the barrier the others wait at. Not taken wave-wide; the
/// per-lane form cannot read the SCC either, so the program is refused, not translated into a
/// group barrier only some waves reach.
#[test]
fn an_scc_join_around_a_group_barrier_in_several_waves_is_refused_not_widened() {
    for (threads, wave64) in [(64, false), (128, false), (128, true)] {
        let r = emitted(&scc_after_skip(wave64, true), threads, wave64);
        match r {
            Err(ShaderError::Unsupported { .. }) => {}
            other => panic!("{threads} threads, wave64 {wave64}: {:?}", other.map(|_| "translated")),
        }
    }
}

// Arc HUNG-02. Exercise the fork's bitcode optimiser and DXIL writer independently of DXC.
#[cfg(windows)]
#[test]
#[ignore = "writes the diagnostic shader into ARC_PROBE_DIR, requires Windows SDK dxil.dll"]
fn arc_permute_shader() {
    use super::bitcode::{Attr, Bin, Term};
    use super::shader::Shader;
    use super::validator::Validator;
    let mut s = Shader::new(false);
    s.threads = Some([64, 1, 1]);
    let c = s.entry;
    let handle = s.root_uav_handle(0);
    let zero = s.m.i32(0);
    let id = s.op(c, "threadId.i32", Attr::ReadNone, s.t.i32, 93, &[zero]);
    let one = s.m.i32(1);
    let index = s.m.bin(c, Bin::Add, id, one);
    let salt = s.m.i32(0x1357_0000);
    let input = s.m.bin(c, Bin::Xor, index, salt);
    // Keep the same byte-at-a-time expression as v_perm_b32, selector 0x04050607.
    let mut out = zero;
    for i in 0..4 {
        let sh = s.m.i32(8 * (3 - i));
        let byte = super::lower::arc_byte(&mut s, c, input, sh,
            std::env::var("LARP_ARC_UBFE").as_deref() == Ok("1"));
        let at = s.m.i32(8 * i);
        let byte = s.m.bin(c, Bin::Shl, byte, at);
        out = s.m.bin(c, Bin::Or, out, byte);
    }
    let four = s.m.i32(4);
    let offset = s.m.bin(c, Bin::Mul, id, four);
    let undef = s.m.undef(s.t.i32);
    let mask = s.m.i8(1);
    s.op(c, "rawBufferStore.i32", Attr::NoUnwind, s.t.void, 140,
         &[handle, offset, undef, out, undef, undef, undef, mask, four]);
    s.m.terminate(c, Term::Ret);
    let mut dxil = s.finish();
    let sdk = Validator::default_path().unwrap();
    Validator::load(Some(&sdk)).unwrap().validate(&mut dxil).unwrap();
    let dir = std::path::PathBuf::from(std::env::var_os("ARC_PROBE_DIR").unwrap());
    std::fs::write(dir.join("arcperm.dxil"), dxil).unwrap();
}

// Arc Xe2: use the real bitcode emitter and validator, and the same
// independent pixel oracle as the HUNG-02 dispatch/graphics round trip.
#[cfg(windows)]
#[test]
#[ignore = "writes own QA shaders in ARC_PROBE_DIR and needs SDK validation"]
fn arc_lds_shader_pair() {
    use super::bitcode::{Attr, Bin, Term};
    use super::shader::Shader;
    use super::validator::Validator;
    let dir = std::path::PathBuf::from(std::env::var_os("ARC_PROBE_DIR").unwrap());
    let mut validator = Validator::load(Some(&Validator::default_path().unwrap())).unwrap();
    for on in [false, true] {
        let mut s = Shader::new(false);
        s.threads = Some([64, 1, 1]);
        s.lds_dwords = 128;
        let c = s.entry;
        let handle = s.root_uav_handle(0);
        let zero = s.m.i32(0);
        let id = s.op(c, "threadId.i32", Attr::ReadNone, s.t.i32, 93, &[zero]);
        let lane = s.op(c, "flattenedThreadIdInGroup.i32", Attr::ReadNone, s.t.i32, 96, &[]);
        let one = s.m.i32(1);
        let index = s.m.bin(c, Bin::Add, id, one);
        let salt = s.m.i32(0x1357_0000);
        let input = s.m.bin(c, Bin::Xor, index, salt);
        let lds = s.lds();
        let to = s.m.element(c, lds, lane);
        if on { super::lower::emit_tgsm_fence(&mut s, c); }
        s.m.store(c, to, input);
        // Lane-private slots isolate ordering from inter-wave visibility.
        if on { super::lower::emit_tgsm_fence(&mut s, c); }
        let local = s.m.load(c, to);
        let half = s.m.i32(64);
        let published = s.m.bin(c, Bin::Add, lane, half);
        let at = s.m.element(c, lds, published);
        if on { super::lower::emit_tgsm_fence(&mut s, c); }
        s.m.store(c, at, local);
        // This communication really crosses waves. Keep the full group
        // rendezvous in both variants regardless of the ordering experiment.
        let sync = s.m.i32(9);
        s.op(c, "barrier", Attr::NoDuplicate, s.t.void, 80, &[sync]);
        let flip = s.m.i32(33);
        let ix = s.m.bin(c, Bin::Xor, published, flip);
        let from = s.m.element(c, lds, ix);
        if on { super::lower::emit_tgsm_fence(&mut s, c); }
        let out = s.m.load(c, from);
        let dest = s.m.bin(c, Bin::Xor, id, flip);
        let four = s.m.i32(4);
        let offset = s.m.bin(c, Bin::Mul, dest, four);
        let undef = s.m.undef(s.t.i32);
        let mask = s.m.i8(1);
        s.op(c, "rawBufferStore.i32", Attr::NoUnwind, s.t.void, 140,
            &[handle, offset, undef, out, undef, undef, undef, mask, four]);
        s.m.terminate(c, Term::Ret);
        let mut code = s.finish();
        validator.validate(&mut code).unwrap();
        let path = dir.join(if on { "arclds1.dxil" } else { "arclds0.dxil" });
        std::fs::write(path, code).unwrap();
    }
}
