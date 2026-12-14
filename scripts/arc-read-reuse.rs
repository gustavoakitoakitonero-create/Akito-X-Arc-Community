// SPDX-License-Identifier: GPL-3.0-or-later
// rustc --edition 2024 -O scripts/arc-read-reuse.rs -o out/arc-read-reuse.exe
// This tests the same bounded reader used by the runtime, with warm file
// data only. No title, decoding, queue, GPU submission or FPS measurement.
#[path = "../crates/larp-hle/src/modules/dstorage/worker_read.rs"]
mod worker_read;
use std::borrow::Cow;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::time::Instant;
use worker_read::WorkerRead;

fn main() -> std::io::Result<()> {
    let path = std::env::temp_dir().join(format!("arc-read-{}.tmp", std::process::id()));
    let mut file = OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .custom_flags(0x04000000) // FILE_FLAG_DELETE_ON_CLOSE, only our new file
        .open(&path)?;
    let bytes: Vec<_> = (0..(1usize << 20))
        .map(|i| ((i * 31) ^ (i >> 8) ^ (i >> 16)) as u8)
        .collect();
    file.write_all(&bytes)?;
    match std::env::args().nth(1).as_deref() {
        Some("--parallel" | "--parallel-12") => return parallel::<12>(&path, &bytes, None),
        Some("--parallel-4") => return parallel::<4>(&path, &bytes, None),
        Some("--parallel-8") => return parallel::<8>(&path, &bytes, None),
        Some("--memory-base") => return parallel::<12>(&path, &bytes, Some(0)),
        Some("--memory-reuse") => return parallel::<12>(&path, &bytes, Some(1)),
        None => (),
        _ => panic!("invalid benchmark mode"),
    }
    for n in [4096, 65536, 262144, 524288] {
        let mut slots = [WorkerRead::new(false), WorkerRead::new(true)];
        let mut samples = [Vec::new(), Vec::new()];
        for turn in 0..272 {
            let at = ((turn * 17) % ((bytes.len() - n) / 4096 + 1)) * 4096;
            for index in [turn % 2, 1 - turn % 2] {
                let start = Instant::now();
                let data = slots[index].load(n, |buf| {
                    let mut offset = 0;
                    while offset < n {
                        let read = file.seek_read(&mut buf[offset..], (at + offset) as u64)?;
                        if read == 0 {
                            return Err(std::io::ErrorKind::UnexpectedEof.into());
                        }
                        offset += read;
                    }
                    Ok::<(), std::io::Error>(())
                })?;
                let elapsed = start.elapsed().as_nanos();
                assert_eq!(matches!(data, Cow::Borrowed(_)), index == 1 && n <= 262144);
                assert_eq!(&*data, &bytes[at..at + n]);
                if turn >= 16 {
                    samples[index].push(elapsed);
                }
            }
        }
        let wins = samples[1]
            .iter()
            .zip(&samples[0])
            .filter(|(x, y)| x < y)
            .count();
        for (i, s) in samples.iter_mut().enumerate() {
            s.sort_unstable();
            println!(
                "size={n} mode={i} n={} p50_ns={} p95_ns={} p99_ns={} reuse_wins={wins}",
                s.len(),
                s[127],
                s[243],
                s[253]
            );
        }
    }
    Ok(())
}

// Worker model for a 32 GiB, 16-thread host. Use separate file handles, the
// same file ranges and synchronized starts. Includes byte verification and
// dropping the temporary buffer in both wall-clock measurements.
fn parallel<const WORKERS: usize>(
    path: &std::path::Path,
    bytes: &[u8],
    memory: Option<usize>,
) -> std::io::Result<()> {
    const ROUNDS: usize = 36;
    const CHUNKS: usize = 32;
    let readers = (0..WORKERS)
        .map(|_| std::fs::File::open(path))
        .collect::<Result<Vec<_>, _>>()?;
    let sync = std::sync::Barrier::new(WORKERS + 1);
    let mut times = [Vec::new(), Vec::new()];
    let failed = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        for (worker, file) in readers.iter().enumerate() {
            let sync = &sync;
            let failed = &failed;
            scope.spawn(move || {
                let mut slots = [WorkerRead::new(false), WorkerRead::new(true)];
                for r in 0..ROUNDS {
                    for i in [r % 2, 1 - r % 2] {
                        let i = memory.unwrap_or(i);
                        sync.wait();
                        // Preserve the exact 12 x 32 request set for all widths.
                        for job in (worker..12 * CHUNKS).step_by(WORKERS) {
                            let (id, j) = (job % 12, job / 12);
                            let n = [4096, 65536, 262144, 65536][(j + id) % 4];
                            let offset = ((r * 11 + id * 19 + j * 17)
                                % ((bytes.len() - n) / 4096 + 1))
                                * 4096;
                            let result = slots[i].load(n, |buf| {
                                let got = file.seek_read(buf, offset as u64)?;
                                if got != n {
                                    return Err(std::io::ErrorKind::UnexpectedEof.into());
                                }
                                Ok::<_, std::io::Error>(())
                            });
                            if !result.is_ok_and(|data| &*data == &bytes[offset..offset + n]) {
                                failed.store(true, std::sync::atomic::Ordering::Relaxed);
                            }
                        }
                        sync.wait();
                    }
                }
            });
        }
        for r in 0..ROUNDS {
            for i in [r % 2, 1 - r % 2] {
                let t = Instant::now();
                sync.wait();
                sync.wait();
                if r >= 4 {
                    times[i].push(t.elapsed().as_micros());
                }
                if let Some(mode) = memory
                    && r == 8
                    && i == 1
                {
                    // No timing statistics from these separate processes.
                    // All readers are idle at the next barrier and still own their slots.
                    println!("idle mode={mode}");
                    std::io::stdout().flush().unwrap();
                    std::thread::sleep(std::time::Duration::from_millis(350));
                }
            }
        }
    });
    assert!(!failed.load(std::sync::atomic::Ordering::Relaxed));
    if memory.is_some() {
        return Ok(());
    }
    let wins = times[1]
        .iter()
        .zip(&times[0])
        .filter(|(a, b)| a < b)
        .count();
    for (i, s) in times.iter_mut().enumerate() {
        s.sort_unstable();
        println!(
            "workers={WORKERS} reads_per_batch={} mode={i} batches={} p50_us={} p95_us={} max_us={} wins={wins}",
            12 * CHUNKS,
            s.len(),
            s[15],
            s[30],
            s[31]
        );
    }
    Ok(())
}
