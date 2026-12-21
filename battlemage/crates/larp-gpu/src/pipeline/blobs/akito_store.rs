// SPDX-License-Identifier: GPL-3.0-or-later
//! Read-only access to the validated DX12 session. Never pass the second
//! directory to the writer, manifest, eviction, repair or recording code.
use super::{Path, PathBuf, OnceLock, AtomicU64, Relaxed, path_of};

pub(super) static HITS: AtomicU64 = AtomicU64::new(0);

fn source(root: &Path, local: &Path, name: &str) -> Option<PathBuf> {
    if !root.is_absolute() || name.len() != 32 || !name.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    // Scope is produced by Store::new from the actual adapter and driver.
    // No generic 'blobs', capture, incomplete host identity, or Wine.
    let scope = local.file_name()?.to_str()?;
    let parts = scope.strip_prefix("blobs-windows-v1-")?.strip_suffix("-plain")?;
    let (adapter, driver) = parts.split_once('-')?;
    if adapter.len() != 64 || driver.len() != 16
        || !adapter.bytes().chain(driver.bytes()).all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(path_of(&root.join("pipelines").join(scope), name))
}

pub(super) fn path(dir: &Path, name: &str) -> Option<PathBuf> {
    static BASE: OnceLock<Option<PathBuf>> = OnceLock::new();
    let base = BASE.get_or_init(|| std::env::var_os("AKITO_BM_READ_ONLY").map(PathBuf::from));
    source(base.as_deref()?, dir, name)
}

pub(super) fn read(dir: &Path, name: &str) -> std::io::Result<Vec<u8>> {
    read_from(dir, name, || path(dir, name))
}

fn read_from(dir: &Path, name: &str, fallback: impl FnOnce() -> Option<PathBuf>) -> std::io::Result<Vec<u8>> {
    match std::fs::read(path_of(dir, name)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let data = std::fs::read(fallback().ok_or(e)?)?;
            // A read is not yet a PSO hit. The normal header check and D3D12
            // creation still run. A rejected entry is repaired locally.
            let n = HITS.fetch_add(1, Relaxed) + 1;
            if n.is_power_of_two() {
                tracing::info!(reads=n, "Akito BM2: read-only PSO reads before validation");
            }
            Ok(data)
        }
        r => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn akito_scoped_secondary_never_writes_or_overrides_local() {
        let root = std::env::temp_dir().join(format!("akito-pso-test-{}",std::process::id()));
        fs::create_dir(&root).unwrap();
        let key = "0123456789abcdef0123456789abcdef";
        let scope = format!("blobs-windows-v1-{}-000000000000000a-plain","b".repeat(64));
        let local = root.join("writable").join(&scope);
        let first = path_of(&local, key);
        let other = source(&root,&local,key).unwrap();
        fs::create_dir_all(other.parent().unwrap()).unwrap();
        fs::write(&other,b"original").unwrap();
        assert_eq!(read_from(&local,key,||source(&root,&local,key)).unwrap(),b"original");
        assert!(!first.exists());
        for id in [scope.replace("000a-", "000b-"), scope.replace('b',"f"), scope.replace("plain","pix"), "blobs".into()] {
            let dir = root.join("writable").join(id);
            assert!(read_from(&dir,key,||source(&root,&dir,key)).is_err());
        }
        assert!(source(&root,&local,"../bad").is_none());
        fs::create_dir_all(first.parent().unwrap()).unwrap();
        fs::write(&first,b"native").unwrap();
        assert_eq!(read_from(&local,key,||panic!("must not consult secondary")).unwrap(),b"native");
        assert_eq!(fs::read(&other).unwrap(),b"original");
        fs::remove_dir_all(root).unwrap();
    }
}
