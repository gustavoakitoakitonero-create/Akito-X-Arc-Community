//! Native Vulkan only. Inspired by PengVIn bd66bed's pipeline cache lifecycle.
//! The driver receives only bytes from vkGetPipelineCacheData, never our checksum.
use crate::device::DeviceIdentity;
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

pub(crate) const LIMIT: usize = 64 * 1024 * 1024;
const HEADER: usize = 32;

fn path(id: &DeviceIdentity) -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var_os("LARP_CACHE_DIR")?);
    if !root.is_absolute() || !root.to_string_lossy().get(..2)?.eq_ignore_ascii_case("C:") {
        return None;
    }
    let uuid = u128::from_be_bytes(id.pipeline_cache_uuid);
    Some(root.join("vk-native").join(format!(
        "v1-{:08x}-{:08x}-{:08x}-{uuid:032x}.bin",
        id.vendor_id, id.device_id, id.driver_version_raw
    )))
}

fn valid(data: &[u8], vendor: u32, device: u32, uuid: &[u8; 16]) -> bool {
    (HEADER..=LIMIT).contains(&data.len())
        && data[0..4] == (HEADER as u32).to_le_bytes()
        && data[4..8] == 1u32.to_le_bytes()
        && data[8..12] == vendor.to_le_bytes()
        && data[12..16] == device.to_le_bytes()
        && data[16..32] == *uuid
}

fn decode(mut bytes: Vec<u8>, vendor: u32, device: u32, uuid: &[u8; 16]) -> Option<Vec<u8>> {
    let len = bytes.len().checked_sub(blake3::OUT_LEN)?;
    let (data, tag) = bytes.split_at(len);
    if !valid(data, vendor, device, uuid) || blake3::hash(data).as_bytes() != tag {
        return None;
    }
    bytes.truncate(len);
    Some(bytes)
}

pub(crate) fn load(id: &DeviceIdentity) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path(id)?)
        .ok()?
        .take((LIMIT + blake3::OUT_LEN + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    decode(bytes, id.vendor_id, id.device_id, &id.pipeline_cache_uuid)
}

fn atomic_write(path: &Path, data: &[u8]) -> io::Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut out = fs::File::create_new(&tmp)?;
    let result = (|| {
        out.write_all(data)?;
        out.write_all(blake3::hash(data).as_bytes())?;
        out.sync_all()?;
        drop(out);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub(crate) fn store(id: &DeviceIdentity, data: &[u8]) -> io::Result<()> {
    let Some(path) = path(id) else { return Ok(()) };
    if !valid(data, id.vendor_id, id.device_id, &id.pipeline_cache_uuid) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    atomic_write(&path, data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_cache_rejects_mismatch_damage_and_truncation() {
        let mut data = Vec::new();
        for word in [32u32, 1, 0x8086, 0xe20b] {
            data.extend(word.to_le_bytes());
        }
        data.extend([7; 16]);
        data.extend([4; 128]);
        let mut bytes = data.clone();
        bytes.extend(blake3::hash(&data).as_bytes());
        let read = |v| decode(v, 0x8086, 0xe20b, &[7; 16]);
        assert_eq!(read(bytes.clone()), Some(data.clone()));
        for i in 0..bytes.len() {
            assert!(read(bytes[..i].to_vec()).is_none());
        }
        assert!(decode(bytes.clone(), 1, 0xe20b, &[7; 16]).is_none());
        assert!(decode(bytes.clone(), 0x8086, 1, &[7; 16]).is_none());
        assert!(decode(bytes.clone(), 0x8086, 0xe20b, &[9; 16]).is_none());
        bytes[80] ^= 1;
        assert!(read(bytes).is_none());
        for i in [0, 4] {
            let mut wrong = data.clone();
            wrong[i] ^= 1;
            wrong.extend(blake3::hash(&wrong).as_bytes());
            assert!(read(wrong).is_none());
        }
    }
}
