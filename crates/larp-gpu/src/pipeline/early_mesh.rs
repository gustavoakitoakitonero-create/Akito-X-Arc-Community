//! Optional QA.9 VK04 trial. The two VK03b creations took 37.8 and 37.3 s.
//! Other states share these shader pairs. Only accept the exact serialized
//! states, containers and guest keys, regardless of their order on disk.
use super::created::{FILE, SHADERS_FILE, SHADERS_TAG, TAG};
use std::io::{self, BufReader, Read};
use std::path::Path;

pub(super) const KEYS: [&str; 2] = [
    "7dac7235b8cfd2ad179bb6df0ed74fab",
    "d268c331a1ab500566d1a76648cb0580",
];

type Record = (usize, &'static str);
const PSOS: [Record; 2] = [
    (
        580,
        "d0fcca556063d89e5120bf2a54d0c02902c8fba37fa0f371d8a8cd3706668656",
    ),
    (
        580,
        "f26397d30235b8d0b2cadfdd10cb858d3494ed8ed51484030f6344dbec6c30dd",
    ),
];
const PROGRAMS: [Record; 4] = [
    (
        7100,
        "852818c44e20dc70d176c9d71f47f25561b68393964518b273c7fe990728e197",
    ),
    (
        34376,
        "f6e7139e15a906d846323a5ab25dc2392827616f275a680665c6b927c6f7bc94",
    ),
    (
        5368,
        "dd7a65a2d5c70fe428aa5b9e1f01a5d2eaef9f527ab192bac736a86facd8b425",
    ),
    (
        30468,
        "737a5586bc79fabb6eabfe715c8af2fe7a81694991e97735f9d127d9207b73c5",
    ),
];

pub(super) struct Replay {
    pub key: &'static str,
    pub body: Vec<u8>,
    pub mesh: Vec<u8>,
    pub pixel: Vec<u8>,
}

// Do not materialize the whole creation list or build a second shader map.
// Never allocate from an unchecked record length. Ignore a partial tail.
fn find<const N: usize>(
    input: impl Read,
    tag: &[u8; 8],
    want: &[(usize, &str); N],
    mut needed: [bool; N],
) -> io::Result<[Vec<u8>; N]> {
    let mut input = BufReader::with_capacity(64 << 10, input.take(384 << 20));
    let mut head = [0; 8];
    input.read_exact(&mut head)?;
    if &head != tag {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut found = std::array::from_fn(|_| Vec::new());
    let mut scratch = Vec::new();
    for _ in 0..200_000 {
        let mut size = [0; 4];
        if !needed.contains(&true) {
            break;
        }
        if let Err(e) = input.read_exact(&mut size) {
            if e.kind() == io::ErrorKind::UnexpectedEof {
                break;
            }
            return Err(e);
        }
        let n = u32::from_le_bytes(size) as usize;
        if n == 0 || n > 16 << 20 {
            break;
        }
        if !want.iter().enumerate().any(|(i, r)| needed[i] && r.0 == n) {
            if io::copy(&mut input.by_ref().take(n as u64), &mut io::sink())? != n as u64 {
                break;
            }
            continue;
        }
        scratch.resize(n, 0);
        if let Err(e) = input.read_exact(&mut scratch) {
            if e.kind() == io::ErrorKind::UnexpectedEof {
                break;
            }
            return Err(e);
        }
        let digest = blake3::hash(&scratch).to_hex();
        if let Some(i) = (0..N).find(|&i| needed[i] && want[i] == (n, digest.as_str())) {
            needed[i] = false;
            found[i] = std::mem::take(&mut scratch);
        }
    }
    Ok(found)
}

pub(super) fn read(dir: &Path, history: [bool; 2]) -> io::Result<Vec<Replay>> {
    if !history.contains(&true) {
        return Ok(Vec::new());
    }
    let mut bodies = find(std::fs::File::open(dir.join(FILE))?, TAG, &PSOS, history)?;
    if bodies.iter().all(Vec::is_empty) {
        return Ok(Vec::new());
    }
    let mut stages = find(
        std::fs::File::open(dir.join(SHADERS_FILE))?,
        SHADERS_TAG,
        &PROGRAMS,
        std::array::from_fn(|i| !bodies[i / 2].is_empty()),
    )?;
    let mut ready = Vec::new();
    for (i, key) in KEYS.into_iter().enumerate() {
        if bodies[i].is_empty() || stages[2 * i].is_empty() || stages[2 * i + 1].is_empty() {
            continue;
        }
        ready.push(Replay {
            key,
            body: std::mem::take(&mut bodies[i]),
            mesh: std::mem::take(&mut stages[2 * i]),
            pixel: std::mem::take(&mut stages[2 * i + 1]),
        });
    }
    Ok(ready)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vk04_early_mesh_bounded_exact_records() {
        let want = [(
            3,
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85",
        )];
        let mut data = TAG.to_vec();
        data.extend(b"\x03\0\0\0abd\x01\0\0\0X\x03\0\0\0ab");
        let scan = |p: &[u8], enabled| find(p, TAG, &want, [enabled]).unwrap();
        assert!(scan(&data, true)[0].is_empty());
        data.push(b'c');
        assert_eq!(scan(&data, true)[0], b"abc");
        assert!(scan(&data, false)[0].is_empty());
        assert!(find(&data[..], SHADERS_TAG, &want, [true]).is_err());
        data[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(scan(&data, true)[0].is_empty());
    }
    #[test]
    fn vk04_early_mesh_ignores_equal_size_unrequested_records() {
        let a = blake3::hash(b"a").to_hex();
        let b = blake3::hash(b"b").to_hex();
        let mut data = TAG.to_vec();
        data.extend(b"\x01\0\0\0a\x01\0\0\0b");
        let found = find(
            &data[..],
            TAG,
            &[(1, a.as_str()), (1, b.as_str())],
            [false, true],
        )
        .unwrap();
        assert!(found[0].is_empty());
        assert_eq!(found[1], b"b");
    }
    #[test]
    fn vk04_early_mesh_no_history_never_opens_files() {
        assert!(
            read(Path::new("not-a-pipeline-directory"), [false; 2])
                .unwrap()
                .is_empty()
        );
    }
}
