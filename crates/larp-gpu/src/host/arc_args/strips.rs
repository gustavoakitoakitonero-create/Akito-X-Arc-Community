// SPDX-License-Identifier: GPL-3.0-or-later
//! Bounded comparison of the first color target or bound UAVs bracketing an indirect
//! rectangle draw. No image data is logged. The batch owns all references
//! until its normal flight retires. Never enable for a performance run.
use super::{HostList, Pool};
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};
use windows::Win32::Graphics::Direct3D12::*;

const ROW: usize = 256;
const HEIGHT: usize = 64;
const HALF: usize = 8;
const REGION: usize = ROW * HEIGHT;
const BYTES: usize = 4 * REGION;
const AREAS: [(u32, u32); 2] = [(256, 112), (224, 368)];
const SMALL_AREAS: [(u32, u32); 2] = [(192, 88), (192, 300)];
const RT: u32 = 4;
const UAV: u32 = 8;
const LIMIT: usize = 256;
static COUNT: AtomicUsize = AtomicUsize::new(0);

pub(super) fn reserve(bytes: usize) -> Option<usize> {
    let n = bytes.div_ceil(BYTES);
    COUNT
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |i| {
            i.checked_add(n).filter(|&end| end <= LIMIT)
        })
        .map_err(|_| {
            static FULL: std::sync::Once = std::sync::Once::new();
            FULL.call_once(|| tracing::warn!("Arc light strips limit reached"));
        })
        .ok()
}

#[derive(Default)]
struct Bands {
    changed: [[usize; 4]; 2],
    // Four sides in order: upper L/R, lower L/R. Mean of max |RGB|
    // before and after, and mean absolute RGB change. Not display nits.
    rgb: [[f64; 3]; 4],
    // Byte sums per side before, after, and absolute difference. Typeless
    // storage does not establish the shader view or color space.
    raw: [[u32; 12]; 4],
    invalid: [usize; 4],
}

impl Bands {
    fn row(&mut self, region: usize, before: &[u8], after: &[u8], bpp: usize, fp16: bool) {
        let delta = row_counts(before, after, bpp);
        for (sum, n) in self.changed[region].iter_mut().zip(delta) {
            *sum += n;
        }
        if bpp == 4 {
            for (x, (a, b)) in before
                .chunks_exact(4)
                .zip(after.chunks_exact(4))
                .enumerate()
            {
                let sums = &mut self.raw[2 * region + x / HALF];
                for i in 0..4 {
                    sums[i] += u32::from(a[i]);
                    sums[i + 4] += u32::from(b[i]);
                    sums[i + 8] += u32::from(a[i].abs_diff(b[i]));
                }
            }
        }
        if !fp16 {
            return;
        }
        let rgb = |p: &[u8]| -> [f64; 3] {
            std::array::from_fn(|i| {
                f64::from(crate::primitive::half_to_f32(u16::from_le_bytes([
                    p[i * 2],
                    p[i * 2 + 1],
                ])))
            })
        };
        for (x, (a, b)) in before
            .chunks_exact(8)
            .zip(after.chunks_exact(8))
            .enumerate()
        {
            let side = 2 * region + x / HALF;
            let (a, b) = (rgb(a), rgb(b));
            if !a.iter().chain(&b).all(|v| v.is_finite()) {
                self.invalid[side] += 1;
                continue;
            }
            let top = |v: [f64; 3]| v.into_iter().map(f64::abs).fold(0., f64::max);
            self.rgb[side][0] += top(a);
            self.rgb[side][1] += top(b);
            self.rgb[side][2] += top(std::array::from_fn(|i| b[i] - a[i]));
        }
    }

    fn means(&self) -> [Option<[f64; 3]>; 4] {
        std::array::from_fn(|i| {
            let n = HEIGHT * HALF - self.invalid[i];
            (n > 0).then(|| self.rgb[i].map(|sum| sum / n as f64))
        })
    }
}

#[derive(Clone)]
pub(super) struct Probe {
    target_id: usize,
    state: u32,
    src: ID3D12Resource,
    dest: ID3D12Resource,
    desc: D3D12_RESOURCE_DESC,
    bpp: usize,
}

// A Weak retains just the allocation identity even if the host texture
// retires. Never log pointer values or hold an extra GPU resource alive.
pub(super) fn identity<T>(ids: &mut Vec<std::sync::Weak<T>>, item: &std::sync::Arc<T>) -> usize {
    let id = std::sync::Arc::downgrade(item);
    if let Some(index) = ids.iter().position(|k| k.ptr_eq(&id)) {
        return index + 1;
    }
    ids.push(id);
    ids.len()
}

#[test]
fn arc_strip_ids_track_owners_not_recycled_addresses() {
    let mut ids = Vec::new();
    let a = std::sync::Arc::new(12);
    assert_eq!(identity(&mut ids, &a), 1);
    assert_eq!(identity(&mut ids, &a.clone()), 1);
    drop(a);
    assert!(ids[0].upgrade().is_none());
    assert_eq!(identity(&mut ids, &std::sync::Arc::new(12)), 2);
}

fn eligible(d: &D3D12_RESOURCE_DESC, state: u32) -> Option<usize> {
    let required = match state {
        RT => D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        UAV => D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        _ => return None,
    };
    if !matches!((d.Width, d.Height), (960, 544) | (768, 432))
        || d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || d.DepthOrArraySize != 1
        || d.MipLevels != 1
        || d.SampleDesc.Count != 1
        || !d.Flags.contains(required)
        || d.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)
    {
        return None;
    }
    match d.Format.0 {
        2 => Some(16),
        9..=11 => Some(8),
        23..=24 | 26..=29 | 87 | 90 | 91 => Some(4),
        _ => None,
    }
}

pub(super) fn prepare(list: &HostList, target: usize) -> Option<Probe> {
    static ON: OnceLock<bool> = OnceLock::new();
    if !*ON.get_or_init(|| std::env::var("LARP_ARC_LIGHT_STRIPS").as_deref() == Ok("1")) {
        return None;
    }
    let texture = crate::resource::host_copy_made(target as _)?;
    prepare_bound(list, texture, RT)
}

pub(super) fn prepare_uav(
    list: &HostList,
    texture: std::sync::Arc<crate::resource::HostTexture>,
) -> Option<Probe> {
    prepare_bound(list, texture, UAV)
}

fn prepare_bound(
    list: &HostList,
    texture: std::sync::Arc<crate::resource::HostTexture>,
    state: u32,
) -> Option<Probe> {
    let last = list.last_use(&texture);
    if last != Some(state) || texture.rest().is_some() {
        static SKIP: std::sync::Once = std::sync::Once::new();
        SKIP.call_once(|| {
            tracing::warn!(?last, state, "Arc light strips skipped unexpected state")
        });
        return None;
    }
    let src = &texture.texture;
    // SAFETY: the list and the local Arc both retain this bound target.
    let desc = unsafe { src.GetDesc() };
    let Some(bpp) = eligible(&desc, state) else {
        static SKIPS: AtomicUsize = AtomicUsize::new(0);
        if SKIPS.fetch_add(1, Ordering::Relaxed) < 4 {
            tracing::info!(
                width = desc.Width,
                height = desc.Height,
                mips = desc.MipLevels,
                layers = desc.DepthOrArraySize,
                format = desc.Format.0,
                "Arc light strips unsupported target"
            );
        }
        return None;
    };
    let n = reserve(BYTES)?;
    let dest = super::super::host()?.read_back_buffer(Pool::Diagnostics, BYTES as u64)?;
    if n == 0 {
        tracing::info!(
            format = desc.Format.0,
            "Arc light strips first target accepted"
        );
    }
    static IDS: std::sync::Mutex<Vec<std::sync::Weak<crate::resource::HostTexture>>> =
        std::sync::Mutex::new(Vec::new());
    Some(Probe {
        state,
        target_id: identity(&mut IDS.lock().unwrap_or_else(|e| e.into_inner()), &texture),
        src: src.clone(),
        dest,
        desc,
        bpp,
    })
}

impl Probe {
    pub(super) fn log_step(
        &self,
        window: u64,
        list: u64,
        ordinal: usize,
        kind: &'static str,
        pipeline: &str,
    ) {
        let Some(bands) = self.sample() else {
            tracing::warn!(window, list, ordinal, "Arc HDR map failed");
            return;
        };
        tracing::info!(window,list,ordinal,owner=self.target_id,kind,changed=?bands.changed,
            invalid=?bands.invalid,rgb=?bands.means(),pipeline,"Arc HDR step");
    }

    pub(super) fn hdr(
        list: &HostList,
        tex: std::sync::Arc<crate::resource::HostTexture>,
        uav: bool,
    ) -> Option<Self> {
        // SAFETY: the bound texture is retained here and by the list.
        let desc = unsafe { tex.texture.GetDesc() };
        let state = if uav { UAV } else { RT };
        if desc.Format.0 != 10 || eligible(&desc, state).is_none() {
            return None;
        }
        prepare_bound(list, tex, state)
    }

    pub(super) fn copy(&self, list: &HostList, after: bool) {
        let [read, back] =
            crate::barriers::read_first(&self.src, self.state, false).expect("color layout");
        // SAFETY: DIRECT list, one color subresource in RT or UAV layout. The four
        // disjoint footprints fit BYTES, have 512-byte offsets and 256-byte
        // pitches. Copy locations borrow live COM references as in probe_cells.
        unsafe {
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&self.src),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            crate::barriers::record_textures(&list.list, &[read]);
            let areas = if self.desc.Width == 768 {
                SMALL_AREAS
            } else {
                AREAS
            };
            for (i, (x, y)) in areas.into_iter().enumerate() {
                let rect = D3D12_BOX {
                    left: x - HALF as u32,
                    right: x + HALF as u32,
                    top: y,
                    bottom: y + HEIGHT as u32,
                    front: 0,
                    back: 1,
                };
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&self.dest),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: ((i + usize::from(after) * 2) * REGION) as u64,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                                Format: self.desc.Format,
                                Width: 2 * HALF as u32,
                                Height: HEIGHT as u32,
                                Depth: 1,
                                RowPitch: ROW as u32,
                            },
                        },
                    },
                };
                list.list
                    .CopyTextureRegion(&to, 0, 0, 0, &from, Some(&rect));
            }
            crate::barriers::record_textures(&list.list, &[back]);
        }
    }

    fn sample(&self) -> Option<Bands> {
        let mut data = std::ptr::null_mut();
        // SAFETY: Called only after completion. Only the copied texels are
        // accessed, excluding all pitch padding and never retaining a pointer.
        unsafe {
            self.dest
                .Map(
                    0,
                    Some(&D3D12_RANGE {
                        Begin: 0,
                        End: BYTES,
                    }),
                    Some(&mut data),
                )
                .ok()?;
            let result = (!data.is_null()).then(|| {
                let p = data.cast::<u8>();
                let mut bands = Bands::default();
                for region in 0..2 {
                    for row in 0..HEIGHT {
                        let off = region * REGION + row * ROW;
                        let input = std::slice::from_raw_parts(p.add(off), 2 * HALF * self.bpp);
                        let output = std::slice::from_raw_parts(
                            p.add(off + 2 * REGION),
                            2 * HALF * self.bpp,
                        );
                        bands.row(region, input, output, self.bpp, self.desc.Format.0 == 10);
                    }
                }
                bands
            });
            self.dest.Unmap(0, Some(&D3D12_RANGE::default()));
            result
        }
    }

    pub(super) fn log_uav(&self, window: u64, list: u64, slot: usize) {
        let Some(bands) = self.sample() else {
            tracing::warn!(window, list, slot, "Arc tile UAV map failed");
            return;
        };
        let [upper, lower] = bands.changed;
        let rgb = (self.desc.Format.0 == 10).then(|| bands.means());
        let raw = matches!(self.desc.Format.0, 27 | 28).then_some(bands.raw);
        tracing::info!(window, list, slot, owner=self.target_id, format=self.desc.Format.0,
            width=self.desc.Width, height=self.desc.Height, ?upper, ?lower, invalid=?bands.invalid,
            ?rgb, ?raw, "Arc tile UAV");
    }

    pub(super) fn log(
        &self,
        window: u64,
        list: u64,
        slot: usize,
        vertices: u32,
        instances: u32,
        stage: &str,
    ) {
        if let Some(bands) = self.sample() {
            let [upper, lower] = bands.changed;
            tracing::info!(
                window,
                list,
                slot,
                stage,
                vertices,
                instances,
                format = self.desc.Format.0,
                ?upper,
                ?lower,
                target_id = self.target_id,
                "Arc light strips"
            );
            if self.desc.Format.0 == 10 {
                tracing::info!(window,list,slot,invalid=?bands.invalid,rgb=?bands.means(),"Arc HDR bands");
            }
        } else {
            tracing::warn!(window, list, slot, "Arc light strip map failed")
        }
    }
}

// Compare bytes, not interpreted colors. Each half has 512 pixels.
// Last two fields count rows with a changed pixel abutting only one side
// of the predicted edge. They do not identify the cause of the difference.
fn row_counts(before: &[u8], after: &[u8], bpp: usize) -> [usize; 4] {
    let changed = |i: usize| before[i * bpp..(i + 1) * bpp] != after[i * bpp..(i + 1) * bpp];
    let l = changed(HALF - 1);
    let r = changed(HALF);
    [
        (0..HALF).filter(|&i| changed(i)).count(),
        (HALF..2 * HALF).filter(|&i| changed(i)).count(),
        usize::from(l && !r),
        usize::from(r && !l),
    ]
}

#[test]
fn compare_only_in_bounds_color_rows() {
    for bpp in [4, 8, 16] {
        let a = [0; ROW];
        let mut b = a;
        b[..HALF * bpp].fill(2);
        assert_eq!(row_counts(&a, &b, bpp), [8, 0, 1, 0]);
        b.fill(2);
        assert_eq!(row_counts(&a, &b, bpp), [8, 8, 0, 0]);
        b[..HALF * bpp].fill(0);
        assert_eq!(row_counts(&a, &b, bpp), [0, 8, 0, 1]);
    }
}

#[test]
#[ignore = "isolated Arc B580 with debug layer, no title required"]
fn arc_b580_tile_uav_direct() {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Dxgi::Common::*;
    let gpu = super::super::host().unwrap();
    assert!(gpu.is_arc_b580());
    for (width, height, areas) in [(960, 544, AREAS), (768, 432, SMALL_AREAS)] {
        let d = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: width,
            Height: height,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let props = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        assert_eq!(eligible(&d, RT), None);
        assert_eq!(eligible(&d, 0), None);
        assert_eq!(
            eligible(&D3D12_RESOURCE_DESC { MipLevels: 2, ..d }, UAV),
            None
        );
        // SAFETY: Both handles refer to identical typed views in separate
        // heaps. Both heaps, the texture and copies outlive the submission.
        unsafe {
            let mut src = None;
            gpu.device
                .CreateCommittedResource(
                    &props,
                    D3D12_HEAP_FLAG_NONE,
                    &d,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    None,
                    &mut src,
                )
                .unwrap();
            let probe = Probe {
                src: src.unwrap(),
                target_id: 1,
                state: UAV,
                desc: d,
                bpp: eligible(&d, UAV).unwrap(),
                dest: gpu
                    .read_back_buffer(Pool::Diagnostics, BYTES as u64)
                    .unwrap(),
            };
            let make = |flags| -> ID3D12DescriptorHeap {
                let heap: ID3D12DescriptorHeap = gpu
                    .device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                        NumDescriptors: 1,
                        Flags: flags,
                        NodeMask: 0,
                    })
                    .unwrap();
                gpu.device.CreateUnorderedAccessView(
                    &probe.src,
                    None,
                    None,
                    heap.GetCPUDescriptorHandleForHeapStart(),
                );
                heap
            };
            let cpu = make(D3D12_DESCRIPTOR_HEAP_FLAG_NONE);
            let visible = make(D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE);
            let h = visible.GetGPUDescriptorHandleForHeapStart();
            let c = cpu.GetCPUDescriptorHandleForHeapStart();
            let list = gpu.new_list().unwrap();
            list.note_gpu_work();
            list.list.SetDescriptorHeaps(&[Some(visible.clone())]);
            list.list
                .ClearUnorderedAccessViewFloat(h, c, &probe.src, &[0., 0., 0., 1.], &[]);
            probe.copy(&list, false);
            let [(x, y), (u, v)] = areas;
            list.list.ClearUnorderedAccessViewFloat(
                h,
                c,
                &probe.src,
                &[0., 2., 0., 1.],
                &[
                    RECT {
                        left: 0,
                        top: y as i32,
                        right: x as i32,
                        bottom: (y + 64) as i32,
                    },
                    RECT {
                        left: u as i32,
                        top: v as i32,
                        right: width as i32,
                        bottom: (v + 64) as i32,
                    },
                ],
            );
            probe.copy(&list, true);
            list.close();
            gpu.execute(&[&list]);
            let bands = probe.sample().unwrap();
            assert_eq!(bands.changed, [[512, 0, 64, 0], [0, 512, 0, 64]]);
            let green = Some([0., 2., 2.]);
            let black = Some([0., 0., 0.]);
            assert_eq!(bands.means(), [green, black, black, green]);
            assert_eq!(bands.invalid, [0; 4]);
            println!(
                "Arc UAV {width}x{height} changed={:?} rgb={:?}",
                bands.changed,
                bands.means()
            );
            list.release();
        }
        assert!(gpu.log_messages().is_none());
    }
}

#[test]
#[ignore = "isolated Arc B580, Debug Layer"]
fn arc_b580_strips_direct() {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Dxgi::Common::*;
    let gpu = super::super::host().unwrap();
    assert!(gpu.is_arc_b580());
    for format in [
        DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_R11G11B10_FLOAT,
        DXGI_FORMAT_R16G16B16A16_FLOAT,
    ] {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 960,
            Height: 544,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let mut src = None;
        let props = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        // SAFETY: standalone color texture with a single full-size view. All
        // owners survive synchronous execution, including both copies.
        unsafe {
            gpu.device
                .CreateCommittedResource(
                    &props,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                    None,
                    &mut src,
                )
                .unwrap();
            let probe = Probe {
                target_id: 1,
                state: RT,
                src: src.unwrap(),
                desc,
                bpp: eligible(&desc, RT).unwrap(),
                dest: gpu
                    .read_back_buffer(Pool::Diagnostics, BYTES as u64)
                    .unwrap(),
            };
            let list = gpu.new_list().unwrap();
            let heap: ID3D12DescriptorHeap = gpu
                .device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                    NumDescriptors: 1,
                    ..Default::default()
                })
                .unwrap();
            let dst = heap.GetCPUDescriptorHandleForHeapStart();
            gpu.device.CreateRenderTargetView(&probe.src, None, dst);
            list.note_gpu_work();
            list.list
                .ClearRenderTargetView(dst, &[0., 0., 0., 1.], None);
            probe.copy(&list, false);
            list.list.ClearRenderTargetView(
                dst,
                &[1., 0., 0., 1.],
                Some(&[
                    RECT {
                        left: 0,
                        right: 256,
                        top: 0,
                        bottom: 200,
                    },
                    RECT {
                        left: 224,
                        right: 960,
                        top: 320,
                        bottom: 500,
                    },
                ]),
            );
            probe.copy(&list, true);
            list.close();
            gpu.execute(&[&list]);
            let bands = probe.sample().unwrap();
            let changed = bands.changed;
            println!("format={} changed={changed:?}", format.0);
            assert_eq!(changed, [[512, 0, 64, 0], [0, 512, 0, 64]]);
            if format.0 == 28 {
                let full = 512 * 255;
                let red = [0, 0, 0, full, full, 0, 0, full, full, 0, 0, 0];
                let black = [0, 0, 0, full, 0, 0, 0, full, 0, 0, 0, 0];
                assert_eq!(bands.raw, [red, black, black, red]);
            }
            if format == DXGI_FORMAT_R16G16B16A16_FLOAT {
                let black = Some([0., 0., 0.]);
                let red = Some([0., 1., 1.]);
                assert_eq!(bands.invalid, [0; 4]);
                assert_eq!(bands.means(), [red, black, black, red]);
            }
            list.release();
        }
        assert!(gpu.log_messages().is_none());
    }
}
