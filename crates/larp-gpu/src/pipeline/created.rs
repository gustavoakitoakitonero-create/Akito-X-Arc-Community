//! Every pipeline the title creates, kept on disk as the title described
//! it with the containers of its shaders, so that the next start can make
//! the host pipeline of each before the title creates it (`make::listed`).
//!
//! The title creates its whole set while it loads, the same in every run:
//! some 60,000 in its first seconds, before its menu (54,474 vertex and
//! pixel pipelines, its 2,682 compute, 2,829 with a mesh stage), and some
//! 23,500 after the start is pressed, about 23 s before its world's first
//! frame (21,984 of them with a mesh stage: the world's materials); tens
//! more in minutes of play. It never says which of
//! them a place in the world draws with: its own are precompiled, so it
//! creates every permutation and binds what it needs. Compiled anew the
//! second batch takes minutes (3.5 of them on 32 threads) and
//! the title gives it 23 seconds; with this list they are compiled while
//! the menu shows.
//!
//! A record is one creation: its shaders by stage and container hash, then
//! the subobjects of its stream that the graphics state reads
//! (`GraphicsState::read`), as the title passed them, with an input
//! layout's elements and names written out in place of its pointers. A
//! record replayed goes through the same reading as the title's call, so
//! the list outlives a change to how those subobjects are read, and a
//! change to the translator. A subobject type the reading newly takes is
//! not in the records written before: the runs after such a change list
//! those creations again, and the files are then to be deleted for a run
//! to write anew.
//!
//! Three files beside the pipelines' blobs. [`FILE`]: [`TAG`], then each record
//! behind its length. [`SHADERS_FILE`]: the containers the records name.
//! [`QUADS_FILE`]: the keys of the pipelines a draw asked a quad mask
//! variant of, which the title says only at the draw ([`note_quad`]). A
//! run appends what the files lack; creations are told apart by the key a
//! title pipeline has across runs (`make::key_of`: the title's bytes can
//! differ in their padding). The creating thread only puts its record
//! aside ([`note`]); the files are read and written by whoever saves
//! ([`save`]: the blobs' writer, and the end). A run's first save reads the files whole
//! and works out every record's key, on the saving thread. A file's
//! reading ends at the first record that does not read (one a kill cut
//! short), and the next append writes over it.

use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::PCSTR;

use super::Shader;
use super::host::GraphicsState;

pub(super) const FILE: &str = "created-pipelines.bin";
pub(super) const TAG: &[u8; 8] = b"VICPSOS1";
/// The containers of the listed creations' shaders, each behind its length.
pub(super) const SHADERS_FILE: &str = "created-shaders.bin";
pub(super) const SHADERS_TAG: &[u8; 8] = b"VICPSHD1";
/// The keys of the pipelines a draw asked a quad mask variant of, a line each.
pub(super) const QUADS_FILE: &str = "quad-pipelines.txt";
/// The keys of the pipelines actually drawn in earlier runs, a line each, so
/// the next launch preloads them into RAM during startup (`make::listed`).
pub(super) const DRAWN_FILE: &str = "drawn-pipelines.txt";

/// The stages a record names, by their number in it.
const STAGES: [&str; 8] = ["vertex", "pixel", "domain", "hull", "geometry", "compute", "amplification", "mesh"];

/// The input layout's subobject type: the one whose data is pointers.
const INPUT_LAYOUT: u32 = 12;

/// One creation, taken down while the title's description is read.
pub(crate) struct Record {
    /// Per shader: its stage's number, then its container hash.
    shaders: Vec<u8>,
    count: u8,
    /// The subobjects of a stream, each as its type, its length and its
    /// data; `None` for a description that is no stream.
    state: Option<Vec<u8>>,
}

impl Record {
    pub(crate) fn new(stream: bool) -> Record {
        Record { shaders: Vec::new(), count: 0, state: stream.then(Vec::new) }
    }

    pub(crate) fn shader(&mut self, s: &Shader) {
        let (Some(stage), Ok(hash)) = (STAGES.iter().position(|&n| n == s.stage), u64::from_str_radix(&s.hash, 16))
        else {
            return;
        };
        self.shaders.push(stage as u8);
        self.shaders.extend_from_slice(&hash.to_le_bytes());
        self.count += 1;
    }

    /// Takes down a subobject the graphics state read.
    ///
    /// # Safety
    /// `at` points at a whole subobject of type `kind`, `size` bytes long.
    pub(crate) unsafe fn subobject(&mut self, kind: u32, at: *const u8, size: usize) {
        let Some(state) = &mut self.state else { return };
        let mut data = Vec::new();
        if kind == INPUT_LAYOUT {
            // SAFETY: an input layout's description lies at +8; its
            // elements and their names are the title's, alive for the call.
            unsafe {
                let layout = at.add(8).cast::<D3D12_INPUT_LAYOUT_DESC>().read_unaligned();
                if layout.pInputElementDescs.is_null() {
                    return;
                }
                let elements = std::slice::from_raw_parts(layout.pInputElementDescs, layout.NumElements as usize);
                data.extend_from_slice(&layout.NumElements.to_le_bytes());
                for e in elements {
                    let name = CStr::from_ptr(e.SemanticName.0.cast()).to_bytes();
                    data.extend_from_slice(&(name.len() as u32).to_le_bytes());
                    data.extend_from_slice(name);
                    for field in [
                        e.SemanticIndex,
                        e.Format.0 as u32,
                        e.InputSlot,
                        e.AlignedByteOffset,
                        e.InputSlotClass.0 as u32,
                        e.InstanceDataStepRate,
                    ] {
                        data.extend_from_slice(&field.to_le_bytes());
                    }
                }
            }
        } else {
            // SAFETY: the caller's subobject; its data begins at +4.
            data.extend_from_slice(unsafe { std::slice::from_raw_parts(at.add(4), size.saturating_sub(4)) });
        }
        state.extend_from_slice(&kind.to_le_bytes());
        state.extend_from_slice(&(data.len() as u32).to_le_bytes());
        state.extend_from_slice(&data);
    }

    fn body(&self) -> Vec<u8> {
        let mut body = vec![self.count];
        body.extend_from_slice(&self.shaders);
        body.push(u8::from(self.state.is_some()));
        body.extend_from_slice(self.state.as_deref().unwrap_or_default());
        body
    }
}

/// This run's creations: their keys and their shaders' hashes, and what
/// of them is not looked up in the files yet (records by key, containers
/// by hash); and the pipelines a draw asked a quad mask variant of.
#[derive(Default)]
struct Noted {
    keys: HashSet<String>,
    fresh: Vec<(String, Vec<u8>)>,
    shaders: HashSet<String>,
    fresh_shaders: Vec<(String, Vec<u8>)>,
    quads: HashSet<String>,
    fresh_quads: Vec<String>,
    drawn: HashSet<String>,
    fresh_drawn: Vec<String>,
}

static NOTED: Mutex<Option<Noted>> = Mutex::new(None);

/// The title created the pipeline with `key`, described by `record`, of
/// `shaders`: put aside for the next save, with the containers of its
/// shaders, if this run has not seen the key. Nothing is kept without a
/// cache folder.
pub(crate) fn note(key: &str, record: &Record, shaders: &[Arc<Shader>]) {
    if super::blobs::dir().is_none() {
        return;
    }
    let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
    let noted = noted.get_or_insert_with(Noted::default);
    if noted.keys.insert(key.to_owned()) {
        noted.fresh.push((key.to_owned(), record.body()));
        for s in shaders {
            if noted.shaders.insert(s.hash.clone()) {
                noted.fresh_shaders.push((s.hash.clone(), s.container.clone()));
            }
        }
    }
}

/// A draw asked for the quad mask variant of the pipeline with `key`.
pub(crate) fn note_quad(key: &str) {
    if super::blobs::dir().is_none() {
        return;
    }
    let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
    let noted = noted.get_or_insert_with(Noted::default);
    if noted.quads.insert(key.to_owned()) {
        noted.fresh_quads.push(key.to_owned());
    }
}

/// A draw actually bound the graphics pipeline with `key`, so future runs
/// preload its host PSO into RAM during startup.
pub(crate) fn note_drawn(key: &str) {
    if super::blobs::dir().is_none() {
        return;
    }
    let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
    let noted = noted.get_or_insert_with(Noted::default);
    if noted.drawn.insert(key.to_owned()) {
        noted.fresh_drawn.push(key.to_owned());
    }
}

/// Whether anything waits for a save.
pub(crate) fn waiting() -> bool {
    NOTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|n| {
            !n.fresh.is_empty()
                || !n.fresh_shaders.is_empty()
                || !n.fresh_quads.is_empty()
                || !n.fresh_drawn.is_empty()
        })
}

/// The files as the saves of this run know them: the keys of the list's
/// records, the hashes of the stored containers, each file's length up to
/// its last whole record, and the pipelines with a quad mask variant.
struct Disk {
    keys: HashSet<String>,
    whole: u64,
    shaders: HashSet<String>,
    shaders_whole: u64,
    quads: HashSet<String>,
    drawn: HashSet<String>,
}

static DISK: Mutex<Option<Disk>> = Mutex::new(None);

/// Writes `bodies`, each behind its length, at `whole` of the file at
/// `path` (behind `tag` in a new file); the file's length then.
fn append(path: &Path, whole: u64, tag: &[u8; 8], bodies: &[(String, Vec<u8>)]) -> std::io::Result<u64> {
    let mut out = Vec::new();
    if whole == 0 {
        out.extend_from_slice(tag);
    }
    for (_, body) in bodies {
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
    }
    let mut file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
    file.set_len(whole)?;
    file.seek(SeekFrom::End(0))?;
    file.write_all(&out)?;
    file.sync_data()?;
    Ok(whole + out.len() as u64)
}

/// Appends what was put aside and the files lack: the containers first,
/// so that the list names no shader the store has not. How many creations
/// it wrote and how many the list holds then; `None` with no cache folder
/// or nothing put aside. What a failed write leaves unwritten is put aside
/// again.
pub(crate) fn save() -> Option<std::io::Result<(usize, usize)>> {
    let dir = super::blobs::dir()?;
    // Held over the writes: one save at a time.
    let mut disk = DISK.lock().unwrap_or_else(|e| e.into_inner());
    let (fresh, fresh_shaders, fresh_quads, fresh_drawn) = {
        let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
        let noted = noted.as_mut()?;
        (
            std::mem::take(&mut noted.fresh),
            std::mem::take(&mut noted.fresh_shaders),
            std::mem::take(&mut noted.fresh_quads),
            std::mem::take(&mut noted.fresh_drawn),
        )
    };
    if fresh.is_empty() && fresh_shaders.is_empty() && fresh_quads.is_empty() && fresh_drawn.is_empty() {
        return None;
    }
    let disk = disk.get_or_insert_with(|| {
        let (records, whole) = parse(&std::fs::read(dir.join(FILE)).unwrap_or_default());
        let (stored, shaders_whole) = parse_shaders(&std::fs::read(dir.join(SHADERS_FILE)).unwrap_or_default());
        Disk {
            keys: records.iter().map(Listed::key).collect(),
            whole,
            shaders: stored.into_keys().collect(),
            shaders_whole,
            quads: quads(),
            drawn: drawn(),
        }
    });
    let new_shaders: Vec<_> = fresh_shaders.into_iter().filter(|(hash, _)| !disk.shaders.contains(hash)).collect();
    let new: Vec<_> = fresh.into_iter().filter(|(key, _)| !disk.keys.contains(key)).collect();
    let new_quads: Vec<_> = fresh_quads.into_iter().filter(|key| !disk.quads.contains(key)).collect();
    let new_drawn: Vec<_> = fresh_drawn.into_iter().filter(|key| !disk.drawn.contains(key)).collect();
    let put_back = |new_shaders, new, new_quads: Vec<String>, new_drawn: Vec<String>| {
        if let Some(noted) = NOTED.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            noted.fresh_shaders.extend::<Vec<_>>(new_shaders);
            noted.fresh.extend::<Vec<_>>(new);
            noted.fresh_quads.extend(new_quads);
            noted.fresh_drawn.extend(new_drawn);
        }
    };
    if !new_shaders.is_empty() {
        match append(&dir.join(SHADERS_FILE), disk.shaders_whole, SHADERS_TAG, &new_shaders) {
            Ok(whole) => {
                disk.shaders_whole = whole;
                disk.shaders.extend(new_shaders.into_iter().map(|(hash, _)| hash));
            }
            Err(e) => {
                put_back(new_shaders, new, new_quads, new_drawn);
                return Some(Err(e));
            }
        }
    }
    if !new.is_empty() {
        match append(&dir.join(FILE), disk.whole, TAG, &new) {
            Ok(whole) => disk.whole = whole,
            Err(e) => {
                put_back(Vec::new(), new, new_quads, new_drawn);
                return Some(Err(e));
            }
        }
    }
    let count = new.len();
    disk.keys.extend(new.into_iter().map(|(key, _)| key));
    if !new_quads.is_empty() {
        let written = append_keys(&dir.join(QUADS_FILE), &new_quads);
        match written {
            Ok(()) => disk.quads.extend(new_quads),
            Err(e) => {
                put_back(Vec::new(), Vec::new(), new_quads, new_drawn);
                return Some(Err(e));
            }
        }
    }
    if !new_drawn.is_empty() {
        let written = append_keys(&dir.join(DRAWN_FILE), &new_drawn);
        match written {
            Ok(()) => disk.drawn.extend(new_drawn),
            Err(e) => {
                put_back(Vec::new(), Vec::new(), Vec::new(), new_drawn);
                return Some(Err(e));
            }
        }
    }
    Some(Ok((count, disk.keys.len())))
}

/// The stored containers of a file's bytes by their hash as logged, and
/// the length up to the last whole one. Parallelizes blake3 hashing across
/// up to 8 threads for large shader stores (`larpcity/larp#4038`).
pub(super) fn parse_shaders(bytes: &[u8]) -> (HashMap<String, Vec<u8>>, u64) {
    if !bytes.starts_with(SHADERS_TAG) {
        return (HashMap::new(), 0);
    }
    let mut at = Reader(&bytes[SHADERS_TAG.len()..]);
    let mut whole = SHADERS_TAG.len();
    let mut slices: Vec<&[u8]> = Vec::new();
    while let Some(container) = at.u32().and_then(|len| at.bytes(len as usize)) {
        whole += 4 + container.len();
        slices.push(container);
    }
    if slices.is_empty() {
        return (HashMap::new(), whole as u64);
    }
    let max_threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    let threads = max_threads.min(slices.len() / 64).max(1);
    let mut stored = HashMap::with_capacity(slices.len());
    if threads <= 1 || bytes.len() < 256 * 1024 {
        for container in slices {
            stored.insert(blake3::hash(container).to_hex()[..16].to_owned(), container.to_vec());
        }
        return (stored, whole as u64);
    }
    let chunk_size = (slices.len() / (threads * 4)).clamp(16, 256);
    let chunks: Vec<&[&[u8]]> = slices.chunks(chunk_size).collect();
    let next_chunk = std::sync::atomic::AtomicUsize::new(0);
    let results: Vec<Mutex<Option<Vec<String>>>> = (0..chunks.len()).map(|_| Mutex::new(None)).collect();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let idx = next_chunk.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(&chunk) = chunks.get(idx) else { break };
                let mut hashes = Vec::with_capacity(chunk.len());
                for &container in chunk {
                    hashes.push(blake3::hash(container).to_hex()[..16].to_owned());
                }
                *results[idx].lock().unwrap_or_else(|e| e.into_inner()) = Some(hashes);
            });
        }
    });
    for (chunk, slot) in chunks.into_iter().zip(results) {
        let hashes = slot.into_inner().unwrap_or_else(|e| e.into_inner()).expect("all chunks hashed");
        for (&container, hash) in chunk.iter().zip(hashes) {
            stored.insert(hash, container.to_vec());
        }
    }
    (stored, whole as u64)
}

/// The container of every shader a listed creation names, by its hash as
/// logged; empty with no cache folder or no file.
pub(crate) fn containers() -> HashMap<String, Vec<u8>> {
    let Some(dir) = super::blobs::dir() else { return HashMap::new() };
    parse_shaders(&std::fs::read(dir.join(SHADERS_FILE)).unwrap_or_default()).0
}

/// The keys of the pipelines a draw of some run asked a quad mask variant
/// of.
pub(crate) fn quads() -> HashSet<String> {
    let Some(dir) = super::blobs::dir() else { return HashSet::new() };
    read_keys(&dir.join(QUADS_FILE))
}

/// The keys of the graphics pipelines actually drawn in earlier runs.
pub(crate) fn drawn() -> HashSet<String> {
    let Some(dir) = super::blobs::dir() else { return HashSet::new() };
    read_keys(&dir.join(DRAWN_FILE))
}

// A torn final line must never swallow the next valid key. The creation-save
// lock serializes this check and append. Leave older bytes intact for recovery.
fn append_keys(path: &std::path::Path, keys: &[String]) -> std::io::Result<()> {
    use std::io::Read;
    let mut file = std::fs::OpenOptions::new().create(true).read(true).append(true).open(path)?;
    let mut batch = String::new();
    if file.metadata()?.len() != 0 {
        file.seek(SeekFrom::End(-1))?;
        let mut last = [0];
        file.read_exact(&mut last)?;
        if last[0] != b'\n' {
            batch.push('\n');
        }
    }
    for key in keys {
        batch.push_str(key);
        batch.push('\n');
    }
    file.write_all(batch.as_bytes())
}

pub(super) fn read_keys(path: &std::path::Path) -> HashSet<String> {
    let bytes = std::fs::read(path).unwrap_or_default();
    bytes.split(|&b| b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line))
        .filter(|key| key.len() == 32 && key.iter().all(u8::is_ascii_hexdigit))
        .filter_map(|key| std::str::from_utf8(key).ok().map(str::to_ascii_lowercase))
        .collect()
}

/// One creation read back from the file.
#[derive(Clone)]
pub(crate) struct Listed {
    /// Stage and container hash, as `Shader` has them.
    pub(crate) shaders: Vec<(&'static str, String)>,
    /// A stream's subobjects, type and data; `None` if it was no stream.
    state: Option<Vec<(u32, Vec<u8>)>>,
}

impl Listed {
    /// The graphics state the title's call made of these subobjects.
    pub(crate) fn graphics(&self) -> Option<Box<GraphicsState>> {
        let mut graphics = Box::new(GraphicsState::default());
        for (kind, data) in self.state.as_ref()? {
            if *kind == INPUT_LAYOUT {
                let Some((names, elements)) = input_layout(data) else { continue };
                let layout =
                    D3D12_INPUT_LAYOUT_DESC { pInputElementDescs: elements.as_ptr(), NumElements: elements.len() as u32 };
                let mut subobject = [0u64; 3];
                subobject[0] = u64::from(*kind);
                // SAFETY: the layout fits at +8 of the 24 bytes; the state
                // copies the elements and their names (`names` and
                // `elements` live until after the call).
                unsafe {
                    subobject.as_mut_ptr().cast::<u8>().add(8).cast::<D3D12_INPUT_LAYOUT_DESC>().write_unaligned(layout);
                    graphics.read(*kind, subobject.as_ptr().cast());
                }
                drop(names);
            } else {
                // The type, then the data as the title had it at +4; the
                // room of the largest subobject, so a short record reads
                // zeros.
                let mut subobject = [0u8; 4 + 336];
                subobject[..4].copy_from_slice(&kind.to_le_bytes());
                let len = data.len().min(336);
                subobject[4..4 + len].copy_from_slice(&data[..len]);
                // SAFETY: a whole subobject of any type the state reads.
                unsafe { graphics.read(*kind, subobject.as_ptr()) };
            }
        }
        Some(graphics)
    }

    /// The key the title pipeline has across runs (`make::key_of`).
    pub(crate) fn key(&self) -> String {
        super::make::key_of(self.shaders.iter().map(|(stage, hash)| (*stage, hash.as_str())), self.graphics().as_deref())
    }
}

/// An input layout's names and elements from a record's data.
fn input_layout(data: &[u8]) -> Option<(Vec<CString>, Vec<D3D12_INPUT_ELEMENT_DESC>)> {
    let mut at = Reader(data);
    let count = at.u32()?;
    let mut names = Vec::new();
    let mut fields = Vec::new();
    for _ in 0..count {
        let len = at.u32()? as usize;
        names.push(CString::new(at.bytes(len)?).ok()?);
        fields.push([at.u32()?, at.u32()?, at.u32()?, at.u32()?, at.u32()?, at.u32()?]);
    }
    let elements = names
        .iter()
        .zip(fields)
        .map(|(name, f)| D3D12_INPUT_ELEMENT_DESC {
            SemanticName: PCSTR(name.as_ptr().cast()),
            SemanticIndex: f[0],
            Format: DXGI_FORMAT(f[1] as i32),
            InputSlot: f[2],
            AlignedByteOffset: f[3],
            InputSlotClass: D3D12_INPUT_CLASSIFICATION(f[4] as i32),
            InstanceDataStepRate: f[5],
        })
        .collect();
    Some((names, elements))
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(taken)
    }

    fn u8(&mut self) -> Option<u8> {
        self.bytes(1).map(|b| b[0])
    }

    fn u32(&mut self) -> Option<u32> {
        self.bytes(4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.bytes(8).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes)
    }
}

/// One record's body.
pub(super) fn listed(body: &[u8]) -> Option<Listed> {
    let mut at = Reader(body);
    let mut shaders = Vec::new();
    for _ in 0..at.u8()? {
        let stage = *STAGES.get(usize::from(at.u8()?))?;
        shaders.push((stage, format!("{:016x}", at.u64()?)));
    }
    let state = match at.u8()? {
        0 => None,
        _ => {
            let mut state = Vec::new();
            while !at.0.is_empty() {
                let kind = at.u32()?;
                let len = at.u32()? as usize;
                state.push((kind, at.bytes(len)?.to_vec()));
            }
            Some(state)
        }
    };
    Some(Listed { shaders, state })
}

/// The records of a file's bytes, and the length up to the last whole one
/// (0 for a file of another tag, or none).
pub(super) fn parse(bytes: &[u8]) -> (Vec<Listed>, u64) {
    let mut records = Vec::new();
    if !bytes.starts_with(TAG) {
        return (records, 0);
    }
    let mut at = Reader(&bytes[TAG.len()..]);
    let mut whole = TAG.len();
    while let Some(record) = at.u32().and_then(|len| Some((len, at.bytes(len as usize)?))).and_then(|(len, body)| {
        listed(body).map(|l| (len, l))
    }) {
        whole += 4 + record.0 as usize;
        records.push(record.1);
    }
    (records, whole as u64)
}

/// Every creation the file holds; empty with no cache
/// folder or no file.
pub(crate) fn list() -> Vec<Listed> {
    let Some(dir) = super::blobs::dir() else { return Vec::new() };
    parse(&std::fs::read(dir.join(FILE)).unwrap_or_default()).0
}

// Compare only the translator's output digest. Never execute cached shaders or
// write to the cache. A match does not establish which PSO ran on the device.
#[test]
#[ignore = "requires an Arc cache and explicit compute identifiers"]
fn arc_compute_translation_digests() {
    // Check actual device options instead of forcing translator globals.
    // Device initialization would overwrite a manually requested fence.
    if std::env::var("ARC_TEST_B580_LDS").as_deref() == Ok("1") {
        crate::descriptor::host::probe_view_limit();
        assert_eq!(crate::host::initialized_arc_b580(), Some(true));
        assert_eq!(larp_shader::emit::host_max_wave(), 32);
        assert!(larp_shader::emit::arc_lds_fence(), "set LARP_ARC_LDS_FENCE=1 to match the B580 capture");
        println!("Arc digest policy: max wave 32, TGSM fence on");
    }
    arc_stage_digests("ARC_COMPUTE_IDS", "compute", larp_shader::HwStage::Cs);
}

#[test]
#[ignore = "requires an Arc cache and explicit vertex identifiers"]
fn arc_vertex_translation_digests() {
    arc_stage_digests("ARC_VERTEX_IDS", "vertex", larp_shader::HwStage::Vs);
}

#[test]
#[ignore = "requires locally generated translation cache"]
fn arc_pixel_translation_digests() {
    arc_stage_digests("ARC_PIXEL_IDS", "pixel", larp_shader::HwStage::Ps);
}

#[cfg(test)]
fn arc_stage_digests(key: &str, label: &str, stage: larp_shader::HwStage) {
    let root = std::path::PathBuf::from(std::env::var_os("ARC_CACHE_ROOT").unwrap());
    let ids = std::env::var(key).unwrap();
    assert!(!ids.is_empty());
    let (stored, translations) = arc_cache_digests(&root, &[stage]);
    for id in ids.split(',') {
        let shader = stored.get(id).unwrap_or_else(|| panic!("missing {id}"));
        let generated = crate::shader_cache::host_shader(shader).unwrap();
        assert_eq!(generated.stage, stage);
        let digest = blake3::hash(&generated.dxil);
        println!("Arc {label} {id} bytes={} dxil_blake3={digest} cache={:?}", generated.dxil.len(), translations.get(&digest));
        assert!(translations.contains_key(&digest), "translation mismatch for {id}");
    }
}

#[cfg(test)]
fn arc_cache_digests(root: &std::path::Path, stages: &[larp_shader::HwStage]) -> (HashMap<String, Vec<u8>>, HashMap<blake3::Hash, std::path::PathBuf>) {
    let bytes = std::fs::read(root.join("pipelines").join(SHADERS_FILE)).unwrap();
    let (stored, whole) = parse_shaders(&bytes);
    assert_eq!(whole, bytes.len() as u64, "incomplete shader store");
    crate::shader_cache::prepare_host_for_cache();
    let mut translations = std::collections::HashMap::new();
    for bucket in std::fs::read_dir(root.join("shaders")).unwrap().flatten() {
        if !bucket.file_type().unwrap().is_dir() { continue; }
        for entry in std::fs::read_dir(bucket.path()).unwrap().flatten() {
            if !entry.file_type().unwrap().is_file() || entry.metadata().unwrap().len() > 16 << 20 { continue; }
            let Ok(blob) = std::fs::read(entry.path()) else { continue };
            if let Some((stage, dxil)) = crate::shader_cache::arc_dxil_record(&blob)
                && stages.contains(&stage) {
                translations.insert(blake3::hash(dxil), entry.path());
            }
        }
    }
    (stored, translations)
}

#[cfg(all(test, windows))]
#[test]
#[ignore = "read-only Arc QA pipeline records"]
fn arc_depth_stall_keys() {
    let root = std::path::PathBuf::from(std::env::var_os("ARC_CACHE_ROOT").unwrap()).join("pipelines");
    let bytes = std::fs::read(root.join(FILE)).unwrap();
    let (records, whole) = parse(&bytes);
    assert_eq!(whole, bytes.len() as u64);
    let drawn = std::fs::read_to_string(root.join(DRAWN_FILE)).unwrap();
    let quads = std::fs::read_to_string(root.join(QUADS_FILE)).unwrap();
    let mut keys = HashSet::new();
    for record in &records {
        let matches = |stage, id: &str| record.shaders.iter().any(|(s, hash)| *s == stage && hash == id);
        if matches("mesh", "65be1e492a16418e") && matches("pixel", "6c9c13784fb8e4b6") {
            let key = record.key();
            println!("depth pair key={key} drawn={} quad={} stages={}", drawn.lines().any(|l| l == key),
                quads.lines().any(|l| l == key), record.shaders.len());
            keys.insert(key);
        }
    }
    println!("records={} pair_keys={}", records.len(), keys.len());
}

// Anonymous SSA reachability for translated mesh programs, restricted to DXC's
// textual dump of our single-entry DXIL. No raw IR, arguments or buffer data.
#[cfg(all(test, windows))]
mod arc_mesh_ssa {
    use std::collections::{BTreeSet, HashMap, HashSet};

    // Follow the entry's OUTPUT metadata, not the input signature, register
    // number or ordering of rows in the signature printed by DXC.
    fn position_id(ir: &str) -> Option<u32> {
        let nodes: HashMap<_, _> = ir.lines().filter_map(|line| {
            let (key, node) = line.trim().split_once(" = !{")?;
            Some((key, node.strip_suffix('}')?))
        }).collect();
        let entry = nodes.get("!dx.entryPoints")?.trim();
        let signatures = nodes.get(entry)?.split(',').nth(2)?.trim();
        let outputs = nodes.get(signatures)?.split(',').nth(1)?.trim();
        let mut position = None;
        for key in nodes.get(outputs)?.split(',') {
            let mut fields = nodes.get(key.trim())?.split(',').map(str::trim);
            let id = fields.next()?.strip_prefix("i32 ")?.parse::<u32>().ok()?;
            if fields.next()?.eq_ignore_ascii_case("!\"SV_Position\"") {
                if position.is_some() { return None; }
                position = Some(id);
            }
        }
        position
    }

    // Site numbers are ordinal within this translated shader. Both counts and
    // positions can depend on lane values that algebraically cancel. This
    // data-flow slice does not prove convergence, uniformity, influence through
    // branch conditions or dependencies through memory. A phi includes all
    // incoming values, independently of which predecessor actually ran.
    #[derive(Debug, Default)]
    struct Slice {
        operands: usize,
        first_sites: BTreeSet<usize>,
        lane_before_first: bool,
        lane_without_first: bool,
        group: bool,
        load: bool,
        merge: bool,
        other_wave: bool,
        unresolved: bool,
        inactive_operands: usize,
    }

    // DXIL BufferLoad, RawBufferLoad and SampleLevel signatures. Only ignore
    // unused coordinates when the *same* handle has an explicit, literal
    // ResourceProperties annotation. Never hide a missing operand of an
    // unrecognised call, an index, a structured-buffer offset, or poison.
    fn inactive(expr: &str, defs: &HashMap<&str, &str>) -> Option<usize> {
        let (_, call) = expr.split_once("@dx.op.")?;
        let (op, args) = call.split_once('(')?;
        let (args, _) = args.split_once(')')?;
        let a: Vec<_> = args.split(',').map(str::trim).collect();
        let h = a.get(1)?.strip_prefix("%dx.types.Handle ")?;
        let (_, annotation) = defs.get(h)?.split_once("@dx.op.annotateHandle(")?;
        let (_, props) = annotation.split_once("%dx.types.ResourceProperties { i32 ")?;
        let kind = props.split_once(',')?.0.parse::<u32>().ok()? & 255;
        let slots: &[usize] = match (op.split('.').next()?, kind, a.len()) {
            ("rawBufferLoad", 11, 6) | ("bufferLoad", 10 | 11, 4) => &[3],
            ("getDimensions", 10..=12, 3) => &[2],
            ("sampleLevel", 1, 11) => &[4, 5, 6, 8, 9],
            ("sampleLevel", 2, 11) => &[5, 6, 9],
            ("sampleLevel", 4, 11) => &[6],
            ("textureGather", 2, 10) => &[5, 6],
            _ => return None,
        };
        let count = slots.iter().filter(|&&i| matches!(a[i], "i32 undef" | "float undef")).count();
        (count > 0 && expr.matches("undef").count() == count).then_some(count)
    }

    fn trace<'a>(
        args: &[&'a str],
        defs: &HashMap<&'a str, &'a str>,
        sites: &HashMap<&'a str, usize>,
    ) -> Slice {
        let mut out = Slice { operands: args.len(), ..Default::default() };
        let mut work: Vec<_> = args.iter().map(|&a| (a, false)).collect();
        let mut seen = HashSet::new();
        while let Some((expr, upstream)) = work.pop() {
            let ignored = if expr.contains("undef") { inactive(expr, defs) } else { None };
            out.inactive_operands += ignored.unwrap_or(0);
            // LLVM predecessor labels in phi nodes are not value operands.
            for part in expr.split('[') {
                let values = if expr.starts_with("phi ") {
                    part.split(',').next().unwrap_or_default()
                } else {
                    part
                };
                for token in values.split(|c: char| !(c.is_ascii_alphanumeric() || "._%-".contains(c))) {
                    if token == "poison" || (token == "undef" && ignored.is_none()) { out.unresolved = true; }
                    if !token.starts_with('%') || token.starts_with("%dx.") || !seen.insert((token, upstream)) {
                        continue;
                    }
                    let Some(&rhs) = defs.get(token) else {
                        out.unresolved = true;
                        continue;
                    };
                    let code = rhs.split(';').next().unwrap_or_default().trim();
                    let op = code.split_once("@dx.op.").map(|(_, s)| s.split('(').next().unwrap_or_default())
                        .unwrap_or_else(|| code.split_whitespace().next().unwrap_or_default());
                    let first = sites.get(token).copied();
                    if let Some(site) = first {
                        out.first_sites.insert(site);
                    } else if op.starts_with("flattenedThreadIdInGroup.") || op.starts_with("threadId")
                        || op.starts_with("waveGetLaneIndex")
                    {
                        if upstream { out.lane_before_first = true; } else { out.lane_without_first = true; }
                    } else if op.starts_with("groupId.") {
                        out.group = true;
                    } else if op.starts_with("wave") || op.starts_with("quad") {
                        out.other_wave = true;
                    }
                    out.load |= op == "load" || op.contains("Load");
                    out.merge |= matches!(op, "phi" | "select");
                    work.push((code, upstream || first.is_some()));
                }
            }
        }
        out
    }

    // Stronger than dependency: the destination is precisely the flattened
    // group thread index, with no indexing through memory or arithmetic.
    fn flat_slots(args: &[&str], defs: &HashMap<&str, &str>) -> bool {
        !args.is_empty() && args.iter().all(|arg| {
            arg.strip_prefix("i32 ").and_then(|key| defs.get(key)).is_some_and(|rhs| {
                rhs.split(';').next().unwrap_or_default().trim()
                    == "call i32 @dx.op.flattenedThreadIdInGroup.i32(i32 96)"
            })
        })
    }

    pub(super) fn report<'a>(id: &str, ir: &'a str, defs: &HashMap<&'a str, &'a str>) {
        let position = position_id(ir);
        let mut sites = HashMap::new();
        let mut vertices = vec![];
        let mut primitives = vec![];
        let mut indices = vec![];
        let mut vertex_slots = vec![];
        let mut primitive_slots = vec![];
        let mut broadcasts = vec![];
        let mut xyz = vec![];
        let mut w = vec![];
        let mut unsupported = 0;
        for line in ir.lines() {
            let code = line.split(';').next().unwrap_or_default().trim();
            if !code.contains("call ") { continue; }
            let Some((_, tail)) = code.split_once("@dx.op.") else { continue };
            let Some((op, rest)) = tail.split_once('(') else { continue };
            if op.starts_with("waveReadLaneFirst.") {
                if let Some((key, _)) = code.split_once(" = ") {
                    sites.insert(key, sites.len() + 1);
                    broadcasts.push((sites.len(), rest.split(')').next().unwrap_or_default()));
                } else {
                    unsupported += 1;
                }
                continue;
            }
            if !matches!(op, "setMeshOutputCounts" | "emitIndices") && !op.starts_with("storeVertexOutput.") {
                continue;
            }
            let Some((body, _)) = rest.split_once(')') else { unsupported += 1; continue };
            let fields: Vec<_> = body.split(',').map(str::trim).collect();
            match (op, fields.as_slice()) {
                ("setMeshOutputCounts", [_, v, p]) => {
                    vertices.push(*v);
                    primitives.push(*p);
                }
                // A correct position written to the wrong vertex can still
                // change a triangle. Keep destination and value paths separate.
                ("emitIndices", [_, slot, a, b, c]) => {
                    primitive_slots.push(*slot);
                    indices.extend([*a, *b, *c]);
                }
                (name, [_, sig, _, col, value, slot]) if name.starts_with("storeVertexOutput.") => {
                    let Some(sig) = sig.strip_prefix("i32 ").and_then(|n| n.parse::<u32>().ok()) else {
                        unsupported += 1;
                        continue;
                    };
                    if Some(sig) == position {
                        vertex_slots.push(*slot);
                        match *col {
                            "i8 0" | "i8 1" | "i8 2" => xyz.push(*value),
                            "i8 3" => w.push(*value),
                            _ => unsupported += 1,
                        }
                    }
                }
                _ => unsupported += 1,
            }
        }
        println!("Arc mesh SSA {id} broadcasts={} position_resolved={} unsupported={unsupported} data_flow_only=true",
            sites.len(), position.is_some());
        println!("Arc mesh slot identity {id} vertex={} primitive={}",
            flat_slots(&vertex_slots, defs), flat_slots(&primitive_slots, defs));
        for (site, input) in broadcasts {
            let source = trace(&[input], defs, &sites);
            println!("Arc mesh broadcast {id} site={site} {source:?}");
        }
        for (sink, args) in [("vertices", vertices), ("primitives", primitives),
            ("vertex_slot", vertex_slots), ("primitive_slot", primitive_slots),
            ("indices", indices), ("position_xyz", xyz), ("position_w", w)]
        {
            // An empty sink means no operands resolved, never proof of independence.
            let result = trace(&args, defs, &sites);
            let resolved = result.operands != 0 && !result.unresolved;
            println!("Arc mesh SSA {id} sink={sink} resolved={resolved} {result:?}");
        }
    }

    #[test]
    fn arc_mesh_ssa_distinguishes_broadcast_paths_and_phi_labels() {
        let defs = HashMap::from([
            ("%lane", "call i32 @dx.op.flattenedThreadIdInGroup.i32(i32 96)"),
            ("%g", "call i32 @dx.op.groupId.i32(i32 94, i32 0)"),
            ("%first", "call i32 @dx.op.waveReadLaneFirst.i32(i32 118, i32 %lane)"),
            ("%join", "phi i32 [ %first, %left ], [ %loop, %right ]"),
            ("%loop", "add i32 %join, %g"),
        ]);
        let sites = HashMap::from([("%first", 1)]);
        let through = trace(&["i32 %join"], &defs, &sites);
        assert!(through.lane_before_first && through.group && through.merge);
        assert!(!through.lane_without_first && !through.unresolved);
        let both = trace(&["i32 %lane", "i32 %first", "i32 %join"], &defs, &sites);
        assert!(both.lane_before_first && both.lane_without_first);
        assert_eq!(both.first_sites, BTreeSet::from([1]));
        assert!(trace(&["i32 %missing"], &defs, &sites).unresolved);
        assert!(!trace(&["i32 0"], &defs, &sites).lane_before_first);
    }

    #[test]
    fn vk04_mesh_texture_dimension_controls_inactive_operands() {
        for (kind, coords, offsets, count) in [
            (1, "float undef, float undef, float undef", "i32 undef, i32 undef", 5),
            (2, "float 0.0, float undef, float undef", "i32 0, i32 undef", 3),
            (4, "float 0.0, float 0.0, float undef", "i32 0, i32 0", 1),
        ] {
            let annotation = format!("call %dx.types.Handle @dx.op.annotateHandle(i32 216, %dx.types.Handle %base, %dx.types.ResourceProperties {{ i32 {kind}, i32 1033 }})");
            let defs = HashMap::from([("%h", annotation.as_str())]);
            let arg = format!("call %dx.types.ResRet.f32 @dx.op.sampleLevel.f32(i32 62, %dx.types.Handle %h, %dx.types.Handle %s, float 1.0, {coords}, i32 0, {offsets}, float 2.0)");
            assert_eq!(inactive(&arg, &defs), Some(count));
            for used in ["float 1.0", "float 2.0", "float 0.0"] {
                if arg.contains(used) {
                    assert_eq!(inactive(&arg.replacen(used, "float undef", 1), &defs), None);
                }
            }
        }
    }

    #[test]
    fn vk04_mesh_slot_requires_identity_not_just_lane_dependency() {
        let defs = HashMap::from([
            ("%lane", "call i32 @dx.op.flattenedThreadIdInGroup.i32(i32 96) ; flat"),
            ("%shift", "add i32 %lane, 1"),
        ]);
        assert!(flat_slots(&["i32 %lane", "i32 %lane"], &defs));
        assert!(!flat_slots(&["i32 %lane", "i32 %shift"], &defs));
        assert!(!flat_slots(&["i32 %absent"], &defs));
        assert!(!flat_slots(&[], &defs));
    }

    #[test]
    fn vk04_mesh_undef_must_be_an_inactive_coordinate() {
        let mut defs = HashMap::from([
            ("%base", "call %dx.types.Handle @dx.op.createHandleFromHeap(i32 218, i32 1, i1 false, i1 false)"),
            ("%h", "call %dx.types.Handle @dx.op.annotateHandle(i32 216, %dx.types.Handle %base, %dx.types.ResourceProperties { i32 11, i32 0 })"),
        ]);
        let arg = "call %dx.types.ResRet.i32 @dx.op.rawBufferLoad.i32(i32 139, %dx.types.Handle %h, i32 4, i32 undef, i8 15, i32 4)";
        let sites = HashMap::new();
        let ok = trace(&[arg], &defs, &sites);
        assert_eq!(ok.inactive_operands, 1);
        assert!(!ok.unresolved);
        for bad in [arg.replace("i32 4,", "i32 undef,"), arg.replace("undef","poison"),
                    arg.replace("%h,", "%missing,"), arg.replace("rawBufferLoad","unexpected")] {
            assert!(trace(&[&bad], &defs, &sites).unresolved);
        }
        defs.insert("%h", "call %dx.types.Handle @dx.op.annotateHandle(i32 216, %dx.types.Handle %base, %dx.types.ResourceProperties { i32 12, i32 4 })");
        assert!(trace(&[arg], &defs, &sites).unresolved);
    }

    #[test]
    fn arc_mesh_ssa_resolves_position_only_from_output_metadata() {
        let ir = r#"!dx.entryPoints = !{!1}
!1 = !{void ()* @main, !"main", !2, null, null}
!2 = !{!3, !4, null}
!3 = !{!5}
!4 = !{!6, !7}
!5 = !{i32 0, !"SV_Position"}
!6 = !{i32 0, !"NORMAL"}
!7 = !{i32 1, !"SV_Position"}"#;
        assert_eq!(position_id(ir), Some(1));
        assert_eq!(position_id(&ir.replace("!6, !7", "!6")), None);
    }
}

// Compile only our translator's output and inspect its static properties. A
// matching disk cache digest cannot establish the PSO or execution order.
#[cfg(all(test, windows))]
#[test]
#[ignore = "requires Arc QA cache and Windows SDK, no title execution"]
fn arc_mesh_pair_translation() {
    use std::{env, fs, io::Write, path::PathBuf, process::Command};
    use larp_shader::HwStage;
    let root = PathBuf::from(env::var_os("ARC_CACHE_ROOT").unwrap());
    let (stored, translations) = arc_cache_digests(&root, &[HwStage::Ms, HwStage::Ps]);
    let sdk = PathBuf::from(env::var_os("ProgramFiles(x86)").unwrap())
        .join(r"Windows Kits\10\bin\10.0.28000.0\x64");
    let mut validator = larp_shader::emit::validator::Validator::load(Some(&sdk.join("dxil.dll"))).unwrap();
    let mut stages = vec![("9f1f95875944d82a", HwStage::Ms), ("f710ed8f1038035e", HwStage::Ps)];
    // ARC-UPSTREAM-01: candidate and adjacent recordings in the untruncated
    // sentinel snapshot at frame 2748. Differentiate proximity from execution.
    // PID 20708, independent DRED recording 424331. Compare the two
    // mesh-only labels before/at the unresolved operation. Neither one is
    // evidence of the faulting memory access. Never change shader code here.
    // Optional IDs from submitted mesh bindings. Translation and validation only.
    let mesh_ids = env::var("ARC_MESH_IDS").ok();
    if let Some(ids) = &mesh_ids {
        stages = ids.split(',').map(|id| {
            assert!(id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()));
            (id, HwStage::Ms)
        }).collect();
    } else if env::var("ARC_COMPARE_20260").as_deref() == Ok("1") {
        stages = vec![("7df93cf73545c643", HwStage::Ms), ("9b330a4c15bc3e97", HwStage::Ms)];
    } else if env::var("ARC_COMPARE_2748").as_deref() == Ok("1") {
        stages.extend([
            ("6be582cb5252bc65", HwStage::Ms), ("af85533efc39d442", HwStage::Ps),
            ("b471c603c04c8ed9", HwStage::Ms), ("d1cb6b708fcf895f", HwStage::Ps),
        ]);
    }
    for (id, stage) in stages {
        let mut shader = crate::shader_cache::host_shader(&stored[id]).unwrap();
        assert_eq!(shader.stage, stage);
        let digest = blake3::hash(&shader.dxil);
        println!("Arc {stage:?} {id} bytes={} digest={digest} cache_match={}", shader.dxil.len(), translations.contains_key(&digest));
        validator.validate(&mut shader.dxil).unwrap();
        let path = env::temp_dir().join(format!("arc-{}-{id}.dxil", std::process::id()));
        let mut temp = fs::File::create_new(&path).unwrap();
        let written = temp.write_all(&shader.dxil);
        drop(temp);
        let dump = written.and_then(|_| Command::new(sdk.join("dxc.exe")).arg("-dumpbin").arg(&path).output());
        fs::remove_file(&path).unwrap();
        let dump = dump.unwrap();
        assert!(dump.status.success());
        let ir = String::from_utf8(dump.stdout).unwrap();
        let mut calls = std::collections::BTreeMap::new();
        for line in ir.lines().filter(|s| s.contains("call ")) {
            if let Some((_,op)) = line.split_once("@dx.op.") {
                *calls.entry(op.split('(').next().unwrap()).or_insert(0usize) += 1;
            }
        }
        let lds = ir.matches("addrspace(3)").count();
        println!("validator ok, static LDS references={lds}, ops={calls:?}");
        // Characterise heap indexing without guessing uniformity from the
        // number of descriptors or reporting any shader data.
        let mut non_uniform = 0;
        let mut uniform = 0;
        let definitions: HashMap<_,_> = ir.lines()
            .filter_map(|line| line.trim().split_once(" = "))
            .filter(|(key,_)| key.starts_with('%'))
            .collect();
        for line in ir.lines().filter(|s| s.contains("call ") && s.contains("@dx.op.createHandleFromHeap(")) {
            let args = line.split_once("@dx.op.createHandleFromHeap(").unwrap().1.split(')').next().unwrap();
            let fields = args.split(',').map(str::trim).collect::<Vec<_>>();
            assert_eq!(fields.len(), 4);
            // This is an SSA dependency list, not a control-flow proof. Stop
            // at the output of a wave broadcast, not its lane-specific input.
            let mut work = vec![fields[1].strip_prefix("i32 ").unwrap()];
            let mut visited = HashSet::new();
            let mut ops = std::collections::BTreeSet::new();
            while let Some(key) = work.pop() {
                if !visited.insert(key) { continue; }
                let Some(&rhs) = definitions.get(key) else {
                    ops.insert(if key.starts_with('%') { "unknown" } else { "constant" });
                    continue;
                };
                let op = rhs.split_once("@dx.op.").map(|(_,s)| s.split('(').next().unwrap())
                    .unwrap_or_else(|| rhs.split_whitespace().next().unwrap());
                ops.insert(op);
                if op.starts_with("waveReadLaneFirst.") { continue; }
                let code = rhs.split(';').next().unwrap();
                for token in code.split(|c: char| !(c.is_ascii_alphanumeric() || "._%".contains(c))) {
                    if token.starts_with('%') && !token.starts_with("%dx.") {
                        work.push(token);
                    }
                }
            }
            println!("Arc {stage:?} heap index operations={ops:?}");
            match fields[3] {
                "i1 true" => non_uniform += 1,
                "i1 false" => uniform += 1,
                _ => panic!("unrecognised heap index flag"),
            }
        }
        println!("Arc {stage:?} static heap indexing, uniform={uniform}, non_uniform={non_uniform}");
        assert_eq!(uniform + non_uniform, calls["createHandleFromHeap"]);
        assert!(!calls.is_empty());
        if stage == HwStage::Ms {
            if mesh_ids.is_some() {
                if crate::host::arc_args::visibility::packing_hash(id) {
                    let packing: Vec<_> = shader.user_data.iter().filter(|u|
                        u.root == larp_shader::RootType::Constants && u.slot == 4 && u.dword == 0
                    ).map(|u| u.index).collect();
                    println!("Arc packing {id} slot4_word0={packing:?}");
                    assert_eq!(packing.len(), 1);
                    // Verify the actual constants and table offsets used by Probe::capture.
                    // A matching DXIL digest alone does not check the host's user data.
                    if env::var_os("ARC_BRIDGE_CONTRACT").as_deref() == Some(std::ffi::OsStr::new("1")) {
                        assert_eq!(packing.as_slice(), &[13], "packing root moved for {id}");
                        for (slot, index) in [(0, 8), (1, 9)] {
                            let hits = shader.user_data.iter().filter(|u|
                                u.root == larp_shader::RootType::Table && u.slot == slot
                                && u.dword == 0 && u.index == index).count();
                            assert_eq!(hits, 1, "slot {slot} is not at {index} for {id}");
                        }
                        println!("Bridge packed layout verified {id} roots=8,9,13");
                    }
                }
                arc_mesh_ssa::report(id, &ir, &definitions);
            }
            // LarpCity #5449 (5a5ba445 + 4e4d2072, via f9ba1854).
            // Negative eligibility evidence only. The emitted DXIL cannot prove all
            // pre-lowering invariants or establish dynamic wave uniformity.
            let threads = ir.lines().find_map(|line| {
                let dims = line.split_once("NumThreads=(")?.1.split_once(')')?.0;
                let mut fields = dims.split(',').map(|x| x.trim().parse::<u32>());
                Some([fields.next()?.ok()?, fields.next()?.ok()?, fields.next()?.ok()?])
            });
            let returns = ir.lines().filter(|l| l.trim_start().starts_with("ret void")).count();
            let first = calls.iter().any(|(op, _)| op.starts_with("waveReadLaneFirst"));
            let peers = calls.keys().any(|op| {
                (op.starts_with("wave") && !op.starts_with("waveReadLaneFirst"))
                    || op.starts_with("quad") || op.starts_with("barrier")
            });
            let fixed = ir.lines().find(|l| l.contains("call void @dx.op.setMeshOutputCounts("))
                .is_some_and(|l| {
                    let args = l.split_once('(').unwrap().1.split(')').next().unwrap();
                    let mut fields = args.split(',').skip(1);
                    (0..2).all(|_| fields.next().and_then(|x| x.trim().strip_prefix("i32 "))
                        .is_some_and(|x| x.parse::<u32>().is_ok()))
                });
            let size_ok = matches!(threads, Some([64 | 96 | 128, 1, 1]));
            let reject = !size_ok || !fixed || lds != 0 || peers || returns == 0 || (first && returns > 1);
            println!("Arc #5449 screening {id}: threads={threads:?} returns={returns} lane_first={first} \
                other_wave_or_barrier={peers} constant_counts={fixed} reject_or_unknown={reject}");
            assert_eq!(calls.get("setMeshOutputCounts"), Some(&1));
        }
        assert!(translations.contains_key(&digest), "translation mismatch for {id}");
    }
}

// Validate the translator's output, never the title or a cached binary. Check
// DXC's actual basic blocks, including the query handle and the taken edge.
#[cfg(all(test, windows))]
#[test]
#[ignore = "needs local shader records and the Windows SDK"]
fn arc_ray_query_guards() {
    use std::{env, fs, io::Write, path::PathBuf, process::Command};
    let sdk = PathBuf::from(env::var_os("ProgramFiles(x86)").unwrap())
        .join(r"Windows Kits\10\bin\10.0.28000.0\x64");
    let mut validator = larp_shader::emit::validator::Validator::load(Some(&sdk.join("dxil.dll"))).unwrap();
    let file = PathBuf::from(env::var_os("ARC_CACHE_ROOT").unwrap()).join("pipelines").join(SHADERS_FILE);
    let bytes = fs::read(file).unwrap();
    let (stored, whole) = parse_shaders(&bytes);
    assert_eq!(whole, bytes.len() as u64);
    crate::shader_cache::prepare_host_for_cache();
    for (id, sites, expected) in [
        ("3592426e3e9142d8", 8, 49), ("f22a76fcb967ee59", 5, 21),
        ("741447eb077ae6d3", 0, 0), ("6d7fe7745ab9c6d8", 0, 0), ("117143a278e9a631", 0, 0),
    ] {
        let mut shader = crate::shader_cache::host_shader(&stored[id]).unwrap();
        let digest = blake3::hash(&shader.dxil);
        validator.validate(&mut shader.dxil).unwrap();
        let path = env::temp_dir().join(format!("arc-{}-{id}.dxil", std::process::id()));
        let mut temp = fs::File::create_new(&path).unwrap();
        let written = temp.write_all(&shader.dxil);
        drop(temp);
        let dump = written.and_then(|_| Command::new(sdk.join("dxc.exe")).arg("-dumpbin").arg(&path).output());
        fs::remove_file(&path).unwrap();
        let dump = dump.unwrap();
        assert!(dump.status.success());
        let ir = String::from_utf8(dump.stdout).unwrap();
        let mut status = HashMap::new();
        let mut tests = HashMap::new();
        let mut blocks = HashMap::new();
        let mut guarded = 0;
        let mut block = "";
        for line in ir.lines() {
            let code = line.trim();
            if let Some(label) = code.strip_prefix("; <label>:") {
                block = label.split_whitespace().next().unwrap();
            }
            if let Some((lhs, rhs)) = code.split_once(" = icmp eq i32 ") {
                if let Some(key) = rhs.strip_suffix(", 1")
                    && let Some(&handle) = status.get(key) {
                    tests.insert(lhs, handle);
                }
            }
            if let Some((cond, dest)) = code.strip_prefix("br i1 ").and_then(|s| s.split_once(", label %"))
                && let Some(&handle) = tests.get(cond) {
                blocks.insert(dest.split(',').next().unwrap(), handle);
            }
            if !code.contains("call ") || !code.contains("@dx.op.rayQuery_State") { continue; }
            let (op, rest) = code.split_once("(i32 ").unwrap().1.split_once(", i32 ").unwrap();
            let handle = rest.split([',', ')']).next().unwrap();
            match op {
                "184" => { status.insert(code.split_whitespace().next().unwrap(), handle); }
                "200" if larp_shader::emit::arc_ray_hit() => {
                    assert_eq!(blocks.get(block).copied(), Some(handle), "{id} unguarded CommittedRayT");
                }
                "192" | "194" | "207" | "208" | "209" | "210" | "215" => {
                    assert_eq!(blocks.get(block).copied(), Some(handle), "{id} unguarded getter {op}");
                    guarded += 1;
                }
                _ => {}
            }
        }
        assert_eq!(ir.matches("call void @dx.op.rayQuery_TraceRayInline").count(), sites);
        assert_eq!(guarded, expected, "{id} committed getter count");
        println!("Arc DXIL {id} validated sites={sites} guarded_getters={guarded} blake3={digest}");
    }
}

// Exercise the same replacement selection as translated_slow, then validate
// the final bytes. Never dispatch a program or modify any cache file.
#[cfg(all(test, windows))]
#[test]
#[ignore = "needs local shader records, a replacement directory and the Windows SDK"]
fn arc_ray_replacements_selected() {
    arc_validate_replacements(ARC_DXR_REPLACEMENTS);
}

#[cfg(all(test, windows))]
const ARC_SUN_LIST: &[&str] = &["b8f3f7979d6bbc50", "191ecaed66eea3b1"];

#[cfg(all(test, windows))]
#[test]
#[ignore = "requires local metadata and Windows SDK DXIL validator"]
fn arc_sun_list_validate() {
    arc_validate_replacements(ARC_SUN_LIST);
}

#[cfg(all(test, windows))]
fn arc_validate_replacements(ids: &[&str]) {
    use std::{env, fs, path::PathBuf};
    let sdk = PathBuf::from(env::var_os("ProgramFiles(x86)").unwrap())
        .join(r"Windows Kits\10\bin\10.0.28000.0\x64");
    let mut validator = larp_shader::emit::validator::Validator::load(Some(&sdk.join("dxil.dll"))).unwrap();
    let root = PathBuf::from(env::var_os("ARC_CACHE_ROOT").unwrap());
    let folder = PathBuf::from(env::var_os("LARP_SHADER_REPLACE").unwrap());
    let bytes = fs::read(root.join("pipelines").join(SHADERS_FILE)).unwrap();
    let (stored, whole) = parse_shaders(&bytes);
    assert_eq!(whole, bytes.len() as u64);
    crate::shader_replace::open().unwrap();
    crate::shader_cache::prepare_host_for_cache();
    for &id in ids {
        let mut shader = crate::shader_cache::host_shader(&stored[id]).unwrap();
        assert!(matches!(shader.stage, larp_shader::HwStage::Cs));
        assert!(!crate::shader_cache::postfx_strips(&stored[id]).any());
        let chosen = crate::shader_replace::apply(id, "compute", &mut shader).expect("replacement refused");
        let path = folder.join(format!("{id}.compute.dxil"));
        assert_eq!(chosen.canonicalize().unwrap(), path.canonicalize().unwrap());
        assert_eq!(blake3::hash(&shader.dxil), blake3::hash(&fs::read(path).unwrap()));
        let digest = blake3::hash(&shader.dxil);
        validator.validate(&mut shader.dxil).unwrap();
        println!("Arc replacement {id} validated bytes={} blake3={digest}", shader.dxil.len());
    }
}

#[cfg(all(test, windows))]
const ARC_DXR_REPLACEMENTS: &[&str] = &[
    "3592426e3e9142d8",
    "f22a76fcb967ee59",
    "36f04a4ed0ad1d9b",
    "3d121c93c7f9a057",
    "9ac4b1d124bf5473",
    "a74a0746279f960d",
    "aeb93e0888250bd3",
    "b58eb3ca6ee46427",
    "be59cd593738e557",
    "306e8053bb5c7b83",
    "3adb6fc86da11a5b",
    "a1b20bc47e3c9597",
];

// Driver acceptance is distinct from DXIL validation. Build the real root
// signature and PSO with cold application caches, without a dispatch or title.
#[cfg(all(test, windows))]
#[test]
#[ignore = "requires B580, local interface records and the selected release"]
fn arc_b580_replacement_psos() {
    arc_create_psos(ARC_DXR_REPLACEMENTS);
}

#[cfg(all(test, windows))]
#[test]
#[ignore = "requires B580, local metadata and the two sun shadow shaders"]
fn arc_sun_list_b580() {
    arc_create_psos(ARC_SUN_LIST);
}

#[cfg(all(test, windows))]
pub(super) fn arc_create_psos(ids: &[&str]) {
    use std::{env, fs, path::PathBuf, time::Instant};
    use windows::{core::Interface, Win32::Graphics::Direct3D12::ID3D12InfoQueue};
    assert!(env::var_os("LARP_SHADER_SAVE").is_none());
    let root = PathBuf::from(env::var_os("ARC_CACHE_ROOT").unwrap());
    let folder = PathBuf::from(env::var_os("LARP_SHADER_REPLACE").unwrap());
    let bytes = fs::read(root.join("pipelines").join(SHADERS_FILE)).unwrap();
    let (stored, whole) = parse_shaders(&bytes);
    assert_eq!(whole, bytes.len() as u64);
    let (_, desc) = crate::arc_adapter::hardware().into_iter().next().unwrap();
    assert_eq!((desc.VendorId, desc.DeviceId), (0x8086, 0xe20b));
    crate::shader_replace::open().unwrap();
    crate::shader_cache::prepare_host_for_cache();
    let host = crate::host::host().unwrap();
    // SAFETY: the host owns this device throughout the test.
    let luid = unsafe { host.device.GetAdapterLuid() };
    assert_eq!((luid.HighPart, luid.LowPart), (desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart));
    let debug = env::var_os("LARP_D3D12_DEBUG").is_some();
    let info = debug.then(|| host.device.cast::<ID3D12InfoQueue>().expect("D3D12 debug unavailable"));
    println!("B580 {:08x}:{:08x} debug={debug}", luid.HighPart, luid.LowPart);
    println!("Arc null slot={}", larp_shader::emit::view_heap_limit());
    assert_eq!(host.log_messages(), None);
    for &id in ids {
        let shader = super::shader("compute", &stored[id]);
        assert_eq!(shader.hash, id);
        let dxil = shader.dxil_bytes(false, false).expect("translation failed");
        let path = folder.join(format!("{id}.compute.dxil"));
        assert_eq!(dxil.as_ref(), fs::read(path).unwrap().as_slice(), "{id}: shader selection");
        let start = Instant::now();
        let pso = super::host::HostPipeline::new(&[shader], None, false).expect("pipeline unavailable");
        let ms = start.elapsed().as_secs_f64() * 1000.;
        assert!(pso.compute && pso.stages.len() == 1);
        assert!(!pso.stages[0].fallback && pso.stages[0].translated().replaced, "{id}: driver fallback");
        // SAFETY: only query live D3D12 objects. No GPU commands were submitted.
        unsafe {
            host.device.GetDeviceRemovedReason().unwrap();
            if let Some(queue) = &info {
                let messages = queue.GetNumStoredMessages();
                let error = host.log_messages();
                assert_eq!(error, None, "{id}");
                assert_eq!(messages, 0, "{id} debug messages");
            }
        }
        println!("PSO id={id} fallback=false ms={ms:.3} blake3={}", blake3::hash(&dxil));
    }
}

#[test]
#[ignore = "read-only QA cache for the PID 8264 stall"]
fn arc_8264_variants() {
    let root = std::path::PathBuf::from(std::env::var_os("ARC_CACHE_ROOT").unwrap());
    for path in ["pipelines", "history/native", "history/legacy"] {
        let input = std::fs::read(root.join(path).join(FILE)).unwrap();
        let (records, whole) = parse(&input);
        assert_eq!(whole, input.len() as u64);
        for item in records {
            if item.shaders.iter().any(|(_, id)| id == "eeb97066e5b76ccd")
                && item.shaders.iter().any(|(_, id)| id == "5392b01466c6d1cf") {
                println!("state {path} {} {} {}",item.key(),super::make::quad_key(&item.key()),item.graphics().unwrap().describe());
            }
        }
    }
}

#[cfg(all(test,windows))]
#[test]
#[ignore = "Read only inventory. No graphics device, no title."]
fn arc_read_only_inventory18() {
    use std::io::Write;
    use std::path::PathBuf;
    let out=PathBuf::from(std::env::var_os("ARC_AUDIT_OUT").unwrap());
    for tag in ["AKITO","CITY"] {
        let root=PathBuf::from(std::env::var_os(format!("ARC_AUDIT_{tag}")).unwrap()).join("pipelines");
        let b=std::fs::read(root.join(FILE)).unwrap();
        let (records,used)=parse(&b);
        assert_eq!(used,b.len() as u64);
        let sh=std::fs::read(root.join(SHADERS_FILE)).unwrap();
        let (containers,n)=parse_shaders(&sh);
        assert_eq!(n,sh.len() as u64);
        let mut file=std::io::BufWriter::new(std::fs::File::create(out.join(format!("{tag}-shaders.tsv"))).unwrap());
        for (key,buf) in &containers {
            writeln!(&mut file,"{}\t{}\t{}",key,blake3::hash(buf).to_hex(),crate::cullfirst::program_name(buf).unwrap_or("-")).unwrap();
        }
        let mut result=std::io::BufWriter::new(std::fs::File::create(out.join(format!("{tag}-pso.tsv"))).unwrap());
        let mut keys=std::collections::HashSet::new();
        let mut missing=0;
        for r in &records {
            let key=r.key();
            let names=r.shaders.iter().map(|(s,h)|format!("{s}:{h}")).collect::<Vec<_>>().join(" ");
            let bad=r.shaders.iter().filter(|(_,h)| !containers.contains_key(h)).count();
            missing+=bad;
            let g=r.graphics();
            let state=g.as_ref().map(|v|v.describe().to_string()).unwrap_or_default();
            let set=g.as_ref().map(|v|v.target_set()).unwrap_or_default();
            assert!(!state.contains(['\n','\t']));
            writeln!(&mut result,"{}\t{}\t{}\t{}\t{}\t{}",key,super::make::quad_key(&key),names,bad,set,state).unwrap();
            keys.insert(key);
        }
        println!("{tag} registros={} únicas={} programas={} referências ausentes={missing}",records.len(),keys.len(),containers.len());
    }
}



#[test]
#[ignore = "Opt-in read-only replay of the two archived catalogs. No device."]
fn arc9_replay_history() {
    use std::path::PathBuf;
    for (tag, expected) in [("AKITO", [88757, 12421, 2239, 1036, 3275]), ("CITY", [88495, 12335, 492, 183, 675])] {
        let d=PathBuf::from(std::env::var_os(format!("ARC_AUDIT_{tag}")).unwrap());
        let history=read_keys(&std::path::PathBuf::from(std::env::var_os(format!("ARC_DRAW_{tag}")).unwrap()).join(DRAWN_FILE));
        let mut data=std::fs::read(d.join(FILE)).unwrap();
        if tag=="CITY" {data.truncate(53939876);}
        let (list, used)=parse(&data);
        assert_eq!(used, data.len() as u64);
        let mut stats=[list.len(),0,0,0,0];
        let mut seen=HashSet::new();
        for r in &list {
            let mut graphics=r.graphics();
            let stages=||r.shaders.iter().map(|(s,h)|(*s,h.as_str()));
            let raw=super::make::key_of(stages(),graphics.as_deref());
            if let Some(g)=graphics.as_mut().filter(|g|g.target_set().ends_with("} 55")) {
                g.test_depth(55,40);
                stats[1]+=1;
            }
            let actual=super::make::key_of(stages(),graphics.as_deref());
            let prior=super::make::d16_history(stages(),graphics.as_deref());
            assert!(seen.insert(actual.clone()));
            assert_eq!(prior.as_ref().unwrap_or(&actual),&raw);
            let hit=super::make::in_history(&history,&actual,prior.as_deref());
            stats[2]+=usize::from(history.contains(&actual));
            stats[3]+=usize::from(hit && !history.contains(&actual));
            stats[4]+=usize::from(hit);
            assert_eq!(hit,history.contains(&raw));
        }
        println!("{tag} counts={stats:?}");
        assert_eq!(stats,expected);
    }
}
