use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::Converter;

/// Identifies one conversion result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CacheKey(blake3::Hash);

impl CacheKey {
    pub fn new(converter: &dyn Converter, input: &[u8]) -> Self {
        Self::from_parts(converter, &[input])
    }

    /// Same byte stream as new(converter, &parts.concat()), without allocating it.
    /// Inspired by Darner 698373f (trustno1-coder, GPL-3.0-or-later).
    pub fn from_parts(converter: &dyn Converter, parts: &[&[u8]]) -> Self {
        let mut h = blake3::Hasher::new();
        h.update(converter.id().as_bytes());
        h.update(&[0]);
        h.update(&converter.version().to_le_bytes());
        for part in parts { h.update(part); }
        CacheKey(h.finalize())
    }

    pub fn to_hex(&self) -> String {
        self.0.to_hex().to_string()
    }
}

/// Content-addressed store under the user's cache directory.
#[derive(Debug, Clone)]
pub struct Cache {
    root: PathBuf,
}

impl Cache {
    /// Opens (creating) a cache at `root`. Refuses locations inside the repo.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        larp_core::ensure_outside_repo(&root)?;
        std::fs::create_dir_all(&root).with_context(|| format!("creating {}", root.display()))?;
        Ok(Cache { root })
    }

    pub fn path_for(&self, key: &CacheKey) -> PathBuf {
        let hex = key.to_hex();
        self.root.join(&hex[..2]).join(&hex[2..])
    }

    /// Returns the cached output for `input`, converting it first if needed.
    pub fn get_or_convert(&self, converter: &dyn Converter, input: &[u8]) -> Result<PathBuf> {
        self.lookup(converter, &[input])
    }

    /// Assemble the conversion input only if the cache does not have it.
    pub fn lookup(&self, converter: &dyn Converter, parts: &[&[u8]]) -> Result<PathBuf> {
        let looking = larp_tracy::zone!("cache: look up");
        let key = CacheKey::from_parts(converter, parts);
        let path = self.path_for(&key);
        let found = path.is_file();
        drop(looking);
        if found {
            tracing::trace!(converter = converter.id(), key = %key.to_hex(), "cache: hit");
            return Ok(path);
        }
        let assembled;
        let input = match parts {
            [single] => *single,
            _ => {
                assembled = parts.concat();
                &assembled[..]
            }
        };
        let output = converter
            .convert(input)
            .with_context(|| format!("converter {} v{}", converter.id(), converter.version()))?;
        let _zone = larp_tracy::zone!("cache: write");
        let dir = path.parent().expect("hashed path has a parent");
        std::fs::create_dir_all(dir)?;
        // Write-then-rename so readers never see partial output.
        let tmp = tempfile_in(dir);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        let written = file.write_all(&output);
        drop(file);
        let published = written.and_then(|()| std::fs::rename(&tmp, &path));
        if published.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        published?;
        Ok(path)
    }
}

fn tempfile_in(dir: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".tmp-{}-{n}", std::process::id()))
}

#[test]
fn segmented_input_keeps_legacy_keys_and_cache_hits() {
    struct Echo(std::sync::atomic::AtomicUsize);
    impl Converter for Echo {
        fn id(&self) -> &'static str { "arc-parts" }
        fn version(&self) -> u32 { 37 }
        fn convert(&self, input:&[u8])->Result<Vec<u8>> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(input.to_vec())
        }
    }
    let c = Echo(Default::default());
    let data = [42u8; 65537];
    let parts:&[&[u8]] = &[&[0;32], &[], &[1,0], &[7;32], &data];
    let bytes = parts.concat();
    let legacy = blake3::hash(&[b"arc-parts\0".as_slice(), &37u32.to_le_bytes(), &bytes].concat());
    assert_eq!(CacheKey::from_parts(&c, parts).0, legacy);
    let root = tempfile_in(&std::env::temp_dir());
    std::fs::create_dir(&root).unwrap();
    let cache = Cache::open(&root).unwrap();
    let path = cache.lookup(&c, parts).unwrap();
    assert_eq!(cache.get_or_convert(&c, &bytes).unwrap(),path);
    assert_eq!(cache.lookup(&c, parts).unwrap(),path);
    assert_eq!(c.0.load(std::sync::atomic::Ordering::Relaxed),1);
    assert_eq!(std::fs::read(&path).unwrap(),bytes);
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(path.parent().unwrap()).unwrap();
    std::fs::remove_dir(root).unwrap();
}
