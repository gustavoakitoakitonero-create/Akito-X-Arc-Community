// SPDX-License-Identifier: GPL-3.0-or-later
//! Submitted DIRECT/COMPUTE lists carrying the observed depth/cull tables.
//! No GPU work, waits, ownership changes or state transitions are added.
//! A view in a table is not proof of a load, store or per-instance decision.
use super::super::{Host, HostList};
use std::fmt::Write;

const TRACK: u16 = 1 << 15; // HostList::clear resets the dirty word and the ID.

// Only the selected XeSS and pre-overlay copy lists. A sync presentation
// may return zero from execute_own. Use the actual native batch record.
pub(in crate::host) fn stripe_list(list: &HostList) {
    list.mark_dirty(TRACK);
}

fn tracked(hash: &str) -> bool {
    matches!(hash,
        "2dc602192abf6288" | "42683eebec081520" | // InitDepthPyramid3x3, CPU variant
        "82849f7a614208eb" | "823508a887296d8f" | // DepthPyramid4, DepthPyramid1
        "3b471c122be79b3e" | "9f017d9011377efa" | // Meshlets, PreSkinned
        "fc5e66f8f873d3bb" | "0452fc2d2e2fc4c3" | // previous
        "764ca63daec9c616" | "87bf9e3f2bf2f052" | // paraboloid
        "4fb416369fc50b6e" | "9146291b38ea9ce1" | // batch, init args
        "1f32b2302bce7ce4" | "91b10a73e48b2192") // init total, clear offsets
        || super::visibility::packing_hash(hash)
}

pub(super) fn observe(list: &HostList, hash: &str) {
    if super::mesh_input::enabled() && tracked(hash) {
        list.mark_dirty(TRACK);
    }
}

// Same word layout as descriptor::host::{srv_desc,uav_desc}. Only decode a
// single-slice R32_FLOAT 2D view. Keep the minimum LOD clamp in raw bits.
fn view(kind: char, d: &[u32], shape: [u32; 3]) -> Option<(u32, u32, u32, u32)> {
    let [levels, slices, planes] = shape;
    if d.len() < 8 || d[0] != 41 || d[1] != 4 || slices != 1 {
        return None;
    }
    let (first, count, plane, clamp) = match kind {
        's' => (d[4], d[5], d[6], d[7]),
        'u' => (d[2], 1, d[3], 0),
        _ => return None,
    };
    let left = levels.checked_sub(first)?;
    let count = if count == u32::MAX { left } else { count };
    (plane < planes && count > 0 && count <= left).then_some((first, count, plane, clamp))
}

pub(super) fn describe(
    out: &mut String,
    desc: Option<(char, &[u32])>,
    shape: [u32; 3],
    planned: Option<u64>,
) {
    if !super::mesh_input::enabled() {
        return;
    }
    if let Some((kind, d)) = desc
        && let Some((first, count, plane, clamp)) = view(kind, d, shape)
    {
        let bit = match planned {
            Some(1) => '1',
            Some(0) => '0',
            _ => '?',
        };
        let _ = write!(
            out,
            ":m{first}+{count}/{}p{plane}c{clamp:x}r{bit}",
            shape[0]
        );
    }
}

#[derive(Default)]
pub(in crate::host) struct Batch(Vec<(usize, u64)>);
impl Batch {
    // Only lists that actually contributed a native title list.
    pub(in crate::host) fn include(&mut self, slot: usize, list: &HostList) {
        if list.has_dirty(TRACK) {
            self.0.push((slot, list.id()));
        }
    }

    // Host::submit holds the submit lock. Take the lower bound *before*
    // sending anything. A late observation could incorrectly prove ordering.
    pub(in crate::host) fn before(
        &self,
        host: &Host,
        queue: usize,
    ) -> Option<(Option<u64>, Option<u64>)> {
        if self.0.is_empty() {
            return None;
        }
        let waited = host.waited.try_lock().ok().map(|a| a[queue]);
        // SAFETY: read-only query of a fence owned by the live host.
        let done = unsafe { host.fences[crate::queues::other(queue)].GetCompletedValue() };
        Some((waited, (done != u64::MAX).then_some(done)))
    }

    pub(in crate::host) fn sent(
        &self,
        submission: u64,
        queue: usize,
        end: u64,
        before: Option<(Option<u64>, Option<u64>)>,
    ) {
        let Some((waited, done)) = before else { return };
        for &(slot, list) in &self.0 {
            tracing::info!(
                list,
                submission,
                queue,
                slot,
                end,
                ?waited,
                ?done,
                "Arc visibility sent"
            );
        }
    }
}

pub(in crate::host) fn landed(list: &HostList, submission: u64, queue: usize) {
    if list.has_dirty(TRACK) {
        tracing::info!(list = list.id(), submission, queue, "Arc visibility landed");
    }
}

#[test]
fn arc_chain_restricts_list_scope() {
    assert!(tracked("82849f7a614208eb") && tracked("3b471c122be79b3e"));
    assert!(tracked("55157e536826fe12") && tracked("fc5e66f8f873d3bb"));
    assert!(!tracked("82849f7a") && !tracked("9146291b38ea9ce0"));
    assert_eq!(TRACK & super::super::DIRTY_ARC_RGB, 0);
}

#[test]
fn arc_chain_native_srv_uav_words() {
    use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::DXGI_FORMAT_R32_FLOAT};
    let shape = [9, 1, 1];
    let mut words = [0u32; 10];
    use std::mem::offset_of;
    // Use native SDK offsets independently from the descriptor word decoder.
    type S = D3D12_SHADER_RESOURCE_VIEW_DESC;
    type T = D3D12_TEX2D_SRV;
    let base = offset_of!(S, Anonymous);
    words[offset_of!(S, Format) / 4] = DXGI_FORMAT_R32_FLOAT.0 as u32;
    words[offset_of!(S, ViewDimension) / 4] = D3D12_SRV_DIMENSION_TEXTURE2D.0 as u32;
    words[(base + offset_of!(T, MostDetailedMip)) / 4] = 3;
    words[(base + offset_of!(T, MipLevels)) / 4] = u32::MAX;
    words[(base + offset_of!(T, ResourceMinLODClamp)) / 4] = 1.5f32.to_bits();
    assert_eq!(view('s', &words, shape), Some((3, 6, 0, 1.5f32.to_bits())));
    for (i, v) in [(0, 42), (1, 5), (4, 9), (5, 0), (5, 7), (6, 1)] {
        let mut wrong = words;
        wrong[i] = v;
        assert_eq!(view('s', &wrong, shape), None);
    }
    assert_eq!(view('s', &words, [9, 2, 1]), None);
    assert_eq!(view('s', &words[..7], shape), None);
    let mut raw = [0u32; 10];
    type U = D3D12_UNORDERED_ACCESS_VIEW_DESC;
    let start = offset_of!(U, Anonymous);
    raw[offset_of!(U, Format) / 4] = DXGI_FORMAT_R32_FLOAT.0 as u32;
    raw[offset_of!(U, ViewDimension) / 4] = D3D12_UAV_DIMENSION_TEXTURE2D.0 as u32;
    raw[(start + offset_of!(D3D12_TEX2D_UAV, MipSlice)) / 4] = 8;
    assert_eq!(view('u', &raw, shape), Some((8, 1, 0, 0)));
    assert_eq!(view('u', &raw, [8, 1, 1]), None);
    raw[(start + offset_of!(D3D12_TEX2D_UAV, PlaneSlice)) / 4] = 1;
    assert_eq!(view('u', &raw, shape), None);
}
