// SPDX-License-Identifier: GPL-3.0-or-later
// Read-only profile replay through the real settings loader and apply hook.
// The incoming block is synthetic. It is not a claim about Series S defaults.
use super::*;

fn word(block: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(block[at..at + 4].try_into().unwrap())
}

fn seed() -> Vec<u8> {
    let mut block = vec![0; BLOCK_SIZE];
    for (at, value) in [
        (0x4a8, 1u32),
        (0x4cc, 2),
        (0x518, 0.5f32.to_bits()),
        (0x524, 1f32.to_bits()),
        (0x55c, 1f32.to_bits()),
        (0x5c8, 1),
        (0x5d0, 1),
        (0x654, 1920),
        (0x658, 1080),
        (0x660, 30),
    ] {
        block[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    block
}

fn replay(path: &Path, expected_options: usize, half_distance: bool) -> Vec<u8> {
    let original = std::fs::read(path).expect("prepared QA.9 profile required");
    load(path.to_owned());
    {
        let mut lock = state();
        let opts = &mut lock.as_mut().unwrap().opts;
        assert_eq!(
            opts.iter().filter(|o| o.running.is_some()).count(),
            expected_options
        );
        assert!(
            opts.iter().all(|o| o.env.is_none()),
            "unexpected environment override"
        );
        let pick = |key| opts.iter().find(|o| o.def.key == key).unwrap().written();
        assert_eq!(pick("frame_generation"), Some(0.0));
        assert_eq!(pick("draw_scale"), None);
        assert!(xess_is_selected(opts));
        if half_distance {
            let scale = opts.iter_mut().find(|o| o.def.key == "draw_scale").unwrap();
            scale.running = parse(scale.def, "50%").unwrap();
        }
    }
    let mut block = seed();
    // SAFETY: a private, full-size block, alive for both calls.
    unsafe { applying(block.as_mut_ptr()) };
    let values = unsafe { visibility_inputs(block.as_ptr(), &state().as_ref().unwrap().opts) };
    assert_eq!(values.split_ascii_whitespace().count(), 10);
    let id = path.file_stem().unwrap().to_str().unwrap();
    let global = if id == "C1" { 1 } else { 3 };
    assert!(values.contains(&format!("global_illumination_quality=1>{global}@explicit")));
    assert!(values.contains(if id == "B1" {
        "imposter_quality=1>3@explicit"
    } else {
        "imposter_quality=1>1@title"
    }));
    if half_distance {
        assert!(values.contains("grass_lod=0.5>0.25@scale"));
        if id == "B3" {
            assert!(values.contains("small_cull_threshold=1>0@explicit"));
        } else {
            assert!(values.contains("small_cull_threshold=1>2@scale"));
        }
    }
    let first = block.clone();
    unsafe { applying(block.as_mut_ptr()) };
    assert_eq!(block, first, "re-apply compounded an override");
    assert_eq!(word(&block, 0x660), 40);
    assert_eq!(word(&block, 0x4cc), 0);
    assert_eq!((word(&block, 0x654), word(&block, 0x658)), (1920, 1080));
    assert_eq!(std::fs::read(path).unwrap(), original);
    *state() = None;
    block
}

#[test]
#[ignore = "isolated QA.9 process with the six prepared visibility profiles"]
fn vk04_visibility_profiles() {
    let _guard = TEST_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let folder = PathBuf::from(std::env::var_os("ARC_VISIBILITY_PROFILES").unwrap());
    let reference = replay(&folder.join("A0.ini"), 9, false);
    assert_eq!(word(&reference, 0x4a8), 3);
    for (name, at, raw) in [
        ("B1", 0x5d0, 3),
        ("B2", 0x5c8, 2),
        ("B3", 0x55c, 0),
        ("B4", 0x524, 1.5f32.to_bits()),
        ("C1", 0x4a8, 1),
    ] {
        let run = replay(
            &folder.join(format!("{name}.ini")),
            if name == "C1" { 9 } else { 10 },
            false,
        );
        let mut expected = reference.clone();
        assert_ne!(word(&expected, at), raw);
        expected[at..at + 4].copy_from_slice(&raw.to_le_bytes());
        assert_eq!(run, expected, "unexpected secondary change in {name}");
        println!("visibility {name} only field {at:#x} raw={raw:#010x}");
    }
    for (name, lod, cull) in [("A0", 0.5f32, 2f32), ("B3", 0.5, 0.), ("B4", 1.5, 2.)] {
        let run = replay(
            &folder.join(format!("{name}.ini")),
            if name == "A0" { 9 } else { 10 },
            true,
        );
        assert_eq!(word(&run, 0x518), 0.25f32.to_bits());
        assert_eq!(word(&run, 0x524), lod.to_bits());
        assert_eq!(word(&run, 0x55c), cull.to_bits());
        println!("visibility {name} draw_scale=50% grass=0.25 lod={lod} cull={cull}");
    }
}

// Exercise menu -> pending -> apply and file -> boot with the same synthetic
// input. This checks what we hand to the title, not the title's LOD rebuild.
#[test]
#[ignore = "isolated process, QA.9 Series S/X vegetation matrix"]
fn vk04_tree_start_and_menu() {
    use larp_gpu::console::{self, Console};
    let _guard = TEST_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let m = larp_game::hooks::hooks("b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93")
        .unwrap().settings.as_ref().unwrap();
    let dir = std::env::temp_dir().join(format!("arc-tree-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let ini = dir.join("settings.ini");
    let old = console::current();
    const CURRENT: usize = 0x848;
    extern "system" fn receive(manager: usize, block: usize) -> u8 {
        // SAFETY: test manager below has space for CURRENT + BLOCK_SIZE.
        unsafe { std::ptr::copy_nonoverlapping(block as *const u8, (manager + CURRENT) as *mut u8, BLOCK_SIZE) };
        1
    }
    assert_eq!(m.current_at, CURRENT);
    assert!(m.pending_flag_at >= CURRENT + BLOCK_SIZE && m.restart_flag_at >= CURRENT + BLOCK_SIZE);
    let mut table = vec![0usize; m.set_slot / std::mem::size_of::<usize>() + 1];
    assert_eq!(m.set_slot % std::mem::size_of::<usize>(), 0);
    *table.last_mut().unwrap() = receive as *const () as usize;
    for mode in [Console::SeriesS, Console::SeriesX] {
        console::set(mode);
        for (pick, raw) in [("medium", 1), ("high", 2), ("ultra", 3)] {
            let start = if raw == 1 { "high" } else { "medium" };
            std::fs::write(&ini, format!("[picture]\nupscaler = xess\nupscaler_mode = balanced\ntaa = 0\nframe_generation = off\n[untested]\nglobal_illumination_quality = ultra\ntree_quality = {start}\n")).unwrap();
            load(ini.clone());
            hooked(m, true);
            let mut before = seed();
            unsafe { applying(before.as_mut_ptr()) };
            assert_ne!(word(&before, 0x5c8), raw);
            {
                let mut lock = state();
                let s = lock.as_mut().unwrap();
                let i = s.opts.iter().position(|o| o.def.key == "tree_quality").unwrap();
                assert!(s.opts.iter().all(|o| o.env.is_none()));
                let to = parse(s.opts[i].def, pick).unwrap();
                menu::qa_change(s, i, to);
            }
            let mut manager = vec![0usize; m.restart_flag_at.max(m.pending_flag_at) / std::mem::size_of::<usize>() + 1];
            manager[0] = table.as_ptr() as usize;
            let ptr = manager.as_mut_ptr().cast::<u8>();
            // SAFETY: private aligned manager, set slot and flags, valid for both calls.
            unsafe {
                std::ptr::copy_nonoverlapping(before.as_ptr(), ptr.add(CURRENT), BLOCK_SIZE);
                ptr.add(m.pending_flag_at).write(1);
                asking(ptr as usize);
                assert!(QUEUED.load(Ordering::Acquire));
                ptr.add(m.pending_flag_at).write(0);
                asking(ptr as usize);
                assert!(!QUEUED.load(Ordering::Acquire));
            }
            let mut live = unsafe { std::slice::from_raw_parts(ptr.add(CURRENT), BLOCK_SIZE) }.to_vec();
            before[0x5c8..0x5cc].copy_from_slice(&raw.to_le_bytes());
            assert_eq!(live, before);
            unsafe { applying(live.as_mut_ptr()) };
            *state() = None;
            load(ini.clone());
            let mut boot = seed();
            unsafe { applying(boot.as_mut_ptr()) };
            assert_eq!(live, boot);
            assert_eq!(word(&boot, 0x5c8), raw);
            assert_eq!(word(&boot, 0x4a8), 3);
            assert_eq!(word(&boot, 0x524), 1f32.to_bits());
            println!("tree-matrix {mode:?} {pick} raw={raw} live=boot GI=3 pending=deferred");
            *state() = None;
        }
    }
    console::set(old);
    std::fs::remove_file(ini).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
