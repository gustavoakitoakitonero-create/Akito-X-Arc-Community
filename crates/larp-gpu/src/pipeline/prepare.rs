// SPDX-License-Identifier: GPL-3.0-or-later
//! B580 QA only. Replay creation records through the production translator,
//! root signature and driver. No title process, draw or GPU submission.
use super::{blobs, created, host::HostPipeline, make, manifest, samplers};
use crate::{cardmem, pressure, shader_cache};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{BufWriter, Write},
    path::Path,
    time::{Duration, Instant},
};
use windows::{Win32::Graphics::Direct3D12::*, core::Interface};

struct Item {
    rec: created::Listed,
    key: String,
    src: &'static str,
    priority: u8,
    quad: bool,
}

fn jobs(
    root: &Path,
    report: &Path,
    containers: &mut HashMap<String, Vec<u8>>,
) -> Result<Vec<Item>> {
    let mut records = Vec::new();
    let mut quads = HashSet::new();
    let mut drawn = HashSet::new();
    let priority = created::read_keys(&root.join("qa-priority.txt"));
    ensure!(
        !priority.is_empty() && priority.len() <= 256,
        "use an isolated QA cache with a priority list"
    );
    for source in ["pipelines", "history/native", "history/legacy"] {
        let dir = root.join(source);
        if !dir.exists() && source != "pipelines" {
            continue;
        }
        let bytes = fs::read(dir.join(created::FILE))?;
        let (list, whole) = created::parse(&bytes);
        ensure!(whole > 0 && !list.is_empty(), "unrecognized creation list");
        let data = fs::read(dir.join(created::SHADERS_FILE))?;
        let (shaders, valid) = created::parse_shaders(&data);
        ensure!(valid > 0 && !shaders.is_empty(), "unknown shader list");
        println!(
            "source={source} records={} shaders={} truncated_bytes={}",
            list.len(),
            shaders.len(),
            bytes.len() + data.len() - whole as usize - valid as usize
        );
        for (key, bytes) in shaders {
            if let Some(old) = containers.insert(key, bytes.clone()) {
                ensure!(old == bytes, "conflicting shader hashes")
            }
        }
        quads.extend(created::read_keys(&dir.join(created::QUADS_FILE)));
        drawn.extend(created::read_keys(&dir.join(created::DRAWN_FILE)));
        records.extend(list.into_iter().map(|r| (source, r)));
    }
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    // Use actual recorded quad requests. Don't multiply by all speculative
    // combinations having the same target set.
    for (source, rec) in records {
        let key = rec.key();
        if !seen.insert(key.clone()) {
            continue;
        }
        let rank = |k: &str| {
            if priority.contains(k) {
                0
            } else if drawn.contains(k) {
                1
            } else {
                2
            }
        };
        let priority = rank(&key);
        if quads.contains(&key) && rec.graphics().is_some() {
            let q = make::quad_key(&key);
            if seen.insert(q.clone()) {
                items.push(Item {
                    key: q.clone(),
                    src: source,
                    priority: rank(&q),
                    rec: rec.clone(),
                    quad: true,
                });
            }
        }
        items.push(Item {
            key,
            src: source,
            priority,
            rec,
            quad: false,
        });
    }
    items.sort_by_key(|i| i.priority);
    let mut f = BufWriter::new(fs::File::create_new(report.join("inventory.csv"))?);
    writeln!(f, "key,source,priority,quad,depth_color,shaders")?;
    for i in &items {
        let shaders = i
            .rec
            .shaders
            .iter()
            .map(|(stage, id)| format!("{stage}:{id}"))
            .collect::<Vec<_>>()
            .join("|");
        writeln!(
            f,
            "{},{},{},{},{},{}",
            i.key,
            i.src,
            i.priority,
            i.quad,
            i.rec
                .graphics()
                .is_some_and(|g| g.is_depth_tested_geometry()),
            shaders
        )?;
    }
    f.flush()?;
    println!(
        "inventory={} original_shaders={} priority_found={} priority_missing={} quad_not_in_list={}",
        items.len(),
        containers.len(),
        priority.intersection(&seen).count(),
        priority.difference(&seen).count(),
        quads.difference(&seen).count()
    );
    Ok(items)
}

fn one(item: &Item, store: &HashMap<String, Vec<u8>>) -> String {
    let start = Instant::now();
    let _ = blobs::take_last_name();
    let _ = samplers::take_run_own();
    blobs::ATTEMPT.set("none");
    let shaders = item
        .rec
        .shaders
        .iter()
        .map(|(stage, id)| store.get(id).map(|c| super::shader(stage, c)))
        .collect::<Option<Vec<_>>>();
    let pso = shaders
        .as_ref()
        .and_then(|s| HostPipeline::new(s, item.rec.graphics().as_deref(), item.quad));
    let name = blobs::take_last_name();
    let own = samplers::take_run_own();
    let mut used = Vec::new();
    let status = if shaders.is_none() {
        "missing_shader"
    } else if let Some(p) = &pso {
        for s in &p.stages {
            let t = s.translated();
            let digest = s
                .shader
                .dxil_bytes(s.quad, s.fallback)
                .map(|bytes| blake3::hash(&bytes).to_hex()[..32].to_owned())
                .unwrap_or_default();
            used.push(format!(
                "{}:{}:{}:{}",
                s.shader.stage,
                s.shader.hash,
                if t.replaced {
                    "replacement"
                } else {
                    "translated"
                },
                digest
            ));
        }
        if p.stages.iter().any(|s| s.fallback) {
            "fallback"
        } else if own || name.is_none() {
            "transient"
        } else {
            manifest::note(&item.key, name.clone(), false);
            "ok"
        }
    } else {
        "unavailable"
    };
    format!(
        "{},{},{},{},{},{}",
        item.key,
        name.unwrap_or_default(),
        status,
        blobs::ATTEMPT.get(),
        start.elapsed().as_micros(),
        used.join("|")
    )
}

fn slots(free: (u64, u64), room: u64) -> usize {
    let surplus = pressure::spare(free);
    if free.0 < 2 << 30 || free.1 < 2 << 30 || room < 256 << 20 || surplus < 768 << 20 {
        return 0;
    }
    make::effective_compile_slots(8, Some(surplus)).min((room >> 27) as usize)
}

pub fn run(root: &Path, report: &Path) -> Result<()> {
    let start = Instant::now();
    ensure!(
        root.join("qa-priority.txt").is_file(),
        "missing isolated QA marker"
    );
    ensure!(
        std::env::var_os("LARP_SHADER_SAVE").is_none(),
        "do not dump title data"
    );
    fs::create_dir(report)?;
    let mut containers = HashMap::new();
    let items = jobs(root, report, &mut containers)?;
    blobs::use_pipeline_cache(root.join("pipelines"));
    shader_cache::use_shader_cache(root.join("shaders"));
    crate::shader_replace::open().map_err(anyhow::Error::msg)?;
    shader_cache::prepare_host_for_cache();
    let host = crate::host::host().context("D3D12 unavailable")?;
    ensure!(host.is_arc_b580(), "not the B580");
    // SAFETY: empty library for a capability check on the live device.
    let library = host
        .device
        .cast::<ID3D12Device1>()
        .and_then(|d| unsafe { d.CreatePipelineLibrary::<ID3D12PipelineLibrary>(&[]) });
    println!(
        "B580 library={} library1={} result={:?}",
        library.is_ok(),
        library
            .as_ref()
            .is_ok_and(|l| l.cast::<ID3D12PipelineLibrary1>().is_ok()),
        library.err()
    );
    manifest::load();
    let mut out = BufWriter::new(fs::File::create_new(report.join("results.csv"))?);
    writeln!(out, "key,blob,status,driver,micros,stages")?;
    let mut at = 0;
    let mut stalls = 0;
    while at < items.len() {
        let free = make::avail_memory_headroom().context("unknown memory budget")?;
        let gpu = cardmem::figures().context("unknown DXGI budget")?;
        let n = slots(free, gpu.target().saturating_sub(gpu.used));
        if n == 0 {
            stalls += 1;
            ensure!(
                stalls < 120,
                "memory pressure, restart later with the same QA cache"
            );
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        stalls = 0;
        let end = (at + n * 16).min(items.len());
        let part = &items[at..end];
        let data = &containers;
        let batch = std::thread::scope(|s| {
            let handles: Vec<_> = (0..n)
                .map(|worker| {
                    s.spawn(move || {
                        part.iter()
                            .skip(worker)
                            .step_by(n)
                            .map(|i| one(i, data))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().expect("preparation worker failed"))
                .collect::<Vec<_>>()
        });
        for row in batch {
            writeln!(out, "{row}")?;
        }
        out.flush()?;
        // SAFETY: device lifetime covers all batches.
        unsafe {
            host.device.GetDeviceRemovedReason()?;
        }
        at = end;
        if at % 2048 < n * 16 || at == items.len() {
            manifest::flush().transpose()?;
            println!(
                "done={at} workers={n} elapsed_ms={} free_commit={} free_ram={} vram={} budget={} shader_cache={:?}",
                start.elapsed().as_millis(),
                free.0,
                free.1,
                gpu.used,
                gpu.budget,
                shader_cache::counts()
            );
        }
    }
    ensure!((0..10).any(|_| blobs::end()), "writer did not drain");
    manifest::flush().transpose()?;
    out.into_inner()?.sync_all()?;
    println!("finished={} elapsed_ms={}", at, start.elapsed().as_millis());
    Ok(())
}

#[test]
fn preparation_preserves_reserves() {
    let g = 1 << 30;
    assert_eq!(slots((g, 8 * g), 2 * g), 0);
    assert_eq!(slots((8 * g, g), 2 * g), 0);
    assert_eq!(slots((8 * g, 8 * g), g / 8), 0);
    assert!((1..=8).contains(&slots((16 * g, 16 * g), 2 * g)));
}
