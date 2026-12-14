//! Render world: runs the batches the scheduler planned, in one compute pass per frame (bracketed by timestamp
//! queries when the device has them), uploads baked data, reads textures back for the native bake.
//! Raw wgpu (like `we-quality`'s GPU timer): the pipelines are plain WGSL with explicit layouts.

use crate::{ProbeFrame, ProbeShared};
use bevy::prelude::*;
use bevy::render::render_asset::RenderAssets;
use bevy::render::renderer::{PendingCommandBuffers, RenderDevice, RenderGraph, RenderGraphSystems, RenderQueue};
use bevy::render::texture::GpuImage;
use bevy::render::{GpuResourceAppExt, RenderApp};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

const TRACE: &str = include_str!("trace.wgsl");

const STORE_REFL: &str = r#"
@group(1) @binding(0) var out_refl: texture_storage_2d_array<rgba16float, write>;
fn store(item: u32, vol: u32, c: vec3<f32>) {
    let size = batch.c.x;
    let face = item / (size * size);
    let rem = item % (size * size);
    textureStore(out_refl, vec2<i32>(i32(rem % size), i32(rem / size)), i32(vol * 6u + face), vec4(c, 1.0));
}
"#;

const STORE_IRR: &str = r#"
@group(1) @binding(0) var out_irr: texture_storage_3d<rgba16float, write>;
fn store(item: u32, vol: u32, c: vec3<f32>) {
    let g = scene.volumes[vol].grid.xyz;
    let gm = scene.grid_max.xyz;
    let probe = item / 6u;
    let axis = item % 6u;
    let ip = vec3<u32>(probe % g.x, (probe / g.x) % g.y, probe / (g.x * g.y));
    textureStore(out_irr, vec3<i32>(vec3<u32>(vol * gm.x + ip.x, ip.y, axis * gm.z + ip.z)), vec4(c, 1.0));
}
"#;

const FREE: u8 = 0;
const IN_FLIGHT: u8 = 2;
const READY: u8 = 3;
const FAILED: u8 = 4;

struct TimerSlot {
    resolve: wgpu::Buffer,
    read: wgpu::Buffer,
    state: Arc<AtomicU8>,
}

struct Readback {
    id: u64,
    bufs: Vec<(wgpu::Buffer, u32, u32, u32, u32)>, // buffer, padded row bytes, row bytes, rows, layers
    state: Arc<AtomicU8>,
    pending: usize,
}

#[derive(Resource)]
pub(crate) struct ProbeGpu {
    device: wgpu::Device,
    layout0: wgpu::BindGroupLayout,
    refl_pipeline: wgpu::ComputePipeline,
    irr_pipeline: wgpu::ComputePipeline,
    refl_layout: wgpu::BindGroupLayout,
    irr_layout: wgpu::BindGroupLayout,
    batch_buf: Option<(wgpu::Buffer, usize)>,
    uniform: wgpu::Buffer,
    uniform_src: Option<Arc<Vec<u8>>>,
    scene: Option<(u64, wgpu::Buffer, wgpu::Buffer, wgpu::Buffer)>,
    acc: Option<(u64, u32, wgpu::Buffer)>,
    align: u64,
    query: Option<(wgpu::QuerySet, f32, Vec<TimerSlot>)>,
    upload_gen: u64,
    readback: Option<Readback>,
    readback_seen: u64,
}

impl FromWorld for ProbeGpu {
    fn from_world(world: &mut World) -> Self {
        let device = world.resource::<RenderDevice>().clone();
        let queue = world.resource::<RenderQueue>().clone();
        let d = device.wgpu_device().clone();
        let storage = |b: u32, ro: bool| wgpu::BindGroupLayoutEntry {
            binding: b,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: ro }, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let uniform = |b: u32, dynamic: bool| wgpu::BindGroupLayoutEntry {
            binding: b,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: dynamic, min_binding_size: None },
            count: None,
        };
        let layout0 = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("we_probes_trace0"),
            entries: &[uniform(0, true), storage(1, true), storage(2, true), storage(3, true), uniform(4, false), storage(5, false)],
        });
        let tex = |dim: wgpu::TextureViewDimension| wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format: wgpu::TextureFormat::Rgba16Float, view_dimension: dim },
            count: None,
        };
        let refl_layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("we_probes_refl"), entries: &[tex(wgpu::TextureViewDimension::D2Array)] });
        let irr_layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("we_probes_irr"), entries: &[tex(wgpu::TextureViewDimension::D3)] });
        let pipe = |name: &str, store: &str, l1: &wgpu::BindGroupLayout| {
            let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(name),
                source: wgpu::ShaderSource::Wgsl(format!("{TRACE}\n{store}").into()),
            });
            let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(name), bind_group_layouts: &[Some(&layout0), Some(l1)], immediate_size: 0 });
            d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(name),
                layout: Some(&layout),
                module: &module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let refl_pipeline = pipe("we_probes_trace_refl", STORE_REFL, &refl_layout);
        let irr_pipeline = pipe("we_probes_trace_irr", STORE_IRR, &irr_layout);
        let uniform_buf = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("we_probes_scene"),
            size: 1296,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let align = d.limits().min_uniform_buffer_offset_alignment.max(64) as u64;
        let query = device.features().contains(wgpu::Features::TIMESTAMP_QUERY).then(|| {
            let q = d.create_query_set(&wgpu::QuerySetDescriptor { label: Some("we_probes_timer"), ty: wgpu::QueryType::Timestamp, count: 8 });
            let slots = (0..4)
                .map(|_| TimerSlot {
                    resolve: d.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("we_probes_timer_resolve"),
                        size: 16,
                        usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                        mapped_at_creation: false,
                    }),
                    read: d.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("we_probes_timer_read"),
                        size: 16,
                        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                        mapped_at_creation: false,
                    }),
                    state: Arc::new(AtomicU8::new(FREE)),
                })
                .collect();
            (q, queue.get_timestamp_period(), slots)
        });
        if let Some(sh) = world.get_resource::<ProbeShared>() {
            sh.0.lock().unwrap().gpu_timing = query.is_some();
        }
        ProbeGpu {
            device: d,
            layout0,
            refl_pipeline,
            irr_pipeline,
            refl_layout,
            irr_layout,
            batch_buf: None,
            uniform: uniform_buf,
            uniform_src: None,
            scene: None,
            acc: None,
            align,
            query,
            upload_gen: 0,
            readback: None,
            readback_seen: 0,
        }
    }
}

pub(crate) fn finish(app: &mut App) {
    let Some(ra) = app.get_sub_app_mut(RenderApp) else { return };
    ra.init_gpu_resource::<ProbeGpu>().add_systems(RenderGraph, run.in_set(RenderGraphSystems::Begin));
}

fn storage_buf(d: &wgpu::Device, q: &RenderQueue, label: &str, data: &[u8]) -> wgpu::Buffer {
    let b = d.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: (data.len() as u64).max(16).next_multiple_of(4),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    q.write_buffer(&b, 0, data);
    b
}

fn run(
    gpu: Option<ResMut<ProbeGpu>>,
    frame: Option<Res<ProbeFrame>>,
    images: Res<RenderAssets<GpuImage>>,
    queue: Res<RenderQueue>,
    mut pending: ResMut<PendingCommandBuffers>,
    shared: Res<ProbeShared>,
) {
    let (Some(mut g), Some(f)) = (gpu, frame) else { return };
    let g = &mut *g;
    collect_timer(g, &shared);
    collect_readback(g, &shared);
    let (Some(refl), Some(irr)) = (images.get(f.reflection), images.get(f.irradiance)) else { return };
    let d = g.device.clone();

    // Baked data → textures (once per upload generation).
    if let Some((ugen, bake)) = &f.upload
        && *ugen != g.upload_gen
        && bake.mips == f.mips
        && bake.size == f.size
    {
        g.upload_gen = *ugen;
        for (m, bytes) in bake.refl.iter().enumerate() {
            let s = f.size >> m;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &refl.texture, mip_level: m as u32, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                bytes,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(s * 8), rows_per_image: Some(s) },
                wgpu::Extent3d { width: s, height: s, depth_or_array_layers: 6 * f.slots },
            );
        }
        let e = irr.texture.size();
        if bake.irr.len() as u64 == e.width as u64 * e.height as u64 * e.depth_or_array_layers as u64 * 8 {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &irr.texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                &bake.irr,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(e.width * 8), rows_per_image: Some(e.height) },
                e,
            );
        }
    }

    // Native bake: copy every texture subresource back.
    if f.readback != 0 && f.readback != g.readback_seen && g.readback.is_none() {
        g.readback_seen = f.readback;
        let mut enc = d.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("we_probes_readback") });
        let mut bufs = vec![];
        let mut copy = |enc: &mut wgpu::CommandEncoder, tex: &wgpu::Texture, mip: u32, w: u32, h: u32, layers: u32| {
            let row = w * 8;
            let padded = row.next_multiple_of(256);
            let buf = d.create_buffer(&wgpu::BufferDescriptor {
                label: Some("we_probes_readback"),
                size: padded as u64 * h as u64 * layers as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            enc.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo { texture: tex, mip_level: mip, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(h) } },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: layers },
            );
            bufs.push((buf, padded, row, h, layers));
        };
        for m in 0..f.mips {
            let s = f.size >> m;
            copy(&mut enc, &refl.texture, m, s, s, 6 * f.slots);
        }
        let e = irr.texture.size();
        copy(&mut enc, &irr.texture, 0, e.width, e.height, e.depth_or_array_layers);
        let state = Arc::new(AtomicU8::new(IN_FLIGHT));
        let n = bufs.len();
        let counter = Arc::new(std::sync::atomic::AtomicUsize::new(n));
        for (b, ..) in &bufs {
            let st = state.clone();
            let c = counter.clone();
            enc.map_buffer_on_submit(b, wgpu::MapMode::Read, .., move |r| {
                if r.is_err() {
                    st.store(FAILED, Ordering::Release);
                } else if c.fetch_sub(1, Ordering::AcqRel) == 1 {
                    let _ = st.compare_exchange(IN_FLIGHT, READY, Ordering::AcqRel, Ordering::Acquire);
                }
            });
        }
        pending.push_encoder(enc, "we_probes_readback");
        g.readback = Some(Readback { id: f.readback, bufs, state, pending: n });
    }

    if f.batches.is_empty() {
        return;
    }
    let Some(scene) = f.scene.as_ref() else { return };

    // Buffers.
    if g.scene.as_ref().is_none_or(|s| s.0 != f.scene_gen) {
        g.scene = Some((
            f.scene_gen,
            storage_buf(&d, &queue, "we_probes_nodes", &scene.nodes),
            storage_buf(&d, &queue, "we_probes_tris", &scene.tris),
            storage_buf(&d, &queue, "we_probes_mats", &scene.mats),
        ));
    }
    if g.acc.as_ref().is_none_or(|a| a.0 != f.acc_gen || a.1 != f.acc_items) {
        let b = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("we_probes_acc"),
            size: f.acc_items.max(1) as u64 * 16,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        g.acc = Some((f.acc_gen, f.acc_items, b));
    }
    if g.uniform_src.as_ref().is_none_or(|u| !Arc::ptr_eq(u, &f.uniform)) {
        queue.write_buffer(&g.uniform, 0, &f.uniform);
        g.uniform_src = Some(f.uniform.clone());
    }
    let need = f.batches.len();
    if g.batch_buf.as_ref().is_none_or(|b| b.1 < need) {
        let cap = need.next_power_of_two().max(16);
        g.batch_buf = Some((
            d.create_buffer(&wgpu::BufferDescriptor {
                label: Some("we_probes_batches"),
                size: cap as u64 * g.align,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            cap,
        ));
    }
    let mut bytes = vec![0u8; need * g.align as usize];
    for (i, b) in f.batches.iter().enumerate() {
        bytes[i * g.align as usize..i * g.align as usize + 64].copy_from_slice(b);
    }
    let (batch_buf, _) = g.batch_buf.as_ref().unwrap();
    queue.write_buffer(batch_buf, 0, &bytes);
    let (_, nodes, tris, mats) = g.scene.as_ref().unwrap();
    let acc = &g.acc.as_ref().unwrap().2;
    let bg0 = d.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("we_probes_trace0"),
        layout: &g.layout0,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: batch_buf, offset: 0, size: std::num::NonZeroU64::new(64) }) },
            wgpu::BindGroupEntry { binding: 1, resource: nodes.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: tris.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: mats.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 4, resource: g.uniform.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 5, resource: acc.as_entire_binding() },
        ],
    });
    let mut mip_bgs: Vec<Option<wgpu::BindGroup>> = vec![None; f.mips as usize];
    let irr_view = irr.texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D3), ..Default::default() });
    let irr_bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("we_probes_irr"),
        layout: &g.irr_layout,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&irr_view) }],
    });

    // Timer slot.
    let mut slot_i = None;
    if let Some((_, _, slots)) = &g.query {
        slot_i = slots.iter().position(|s| s.state.load(Ordering::Acquire) == FREE);
    }
    let mut enc = d.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("we_probes_trace") });
    {
        let ts = match (&g.query, slot_i) {
            (Some((q, ..)), Some(i)) => Some(wgpu::ComputePassTimestampWrites {
                query_set: q,
                beginning_of_pass_write_index: Some(2 * i as u32),
                end_of_pass_write_index: Some(2 * i as u32 + 1),
            }),
            _ => None,
        };
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("we_probes_trace"), timestamp_writes: ts });
        for (i, b) in f.batches.iter().enumerate() {
            let w = |k: usize| u32::from_le_bytes(b[k * 4..k * 4 + 4].try_into().unwrap());
            let (kind, count, mip) = (w(0), w(3), w(7));
            pass.set_bind_group(0, &bg0, &[(i as u64 * g.align) as u32]);
            if kind == 1 {
                pass.set_pipeline(&g.irr_pipeline);
                pass.set_bind_group(1, &irr_bg, &[]);
            } else {
                let m = mip as usize;
                if mip_bgs[m].is_none() {
                    let view = refl.texture.create_view(&wgpu::TextureViewDescriptor {
                        dimension: Some(wgpu::TextureViewDimension::D2Array),
                        base_mip_level: mip,
                        mip_level_count: Some(1),
                        ..Default::default()
                    });
                    mip_bgs[m] = Some(d.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("we_probes_refl"),
                        layout: &g.refl_layout,
                        entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) }],
                    }));
                }
                pass.set_pipeline(&g.refl_pipeline);
                pass.set_bind_group(1, mip_bgs[m].as_ref().unwrap(), &[]);
            }
            pass.dispatch_workgroups(count.div_ceil(64), 1, 1);
        }
    }
    if let (Some((q, _, slots)), Some(i)) = (&g.query, slot_i) {
        let s = &slots[i];
        enc.resolve_query_set(q, 2 * i as u32..2 * i as u32 + 2, &s.resolve, 0);
        enc.copy_buffer_to_buffer(&s.resolve, 0, &s.read, 0, Some(16));
        let st = s.state.clone();
        enc.map_buffer_on_submit(&s.read, wgpu::MapMode::Read, .., move |r| {
            st.store(if r.is_ok() { READY } else { FAILED }, Ordering::Release);
        });
        s.state.store(IN_FLIGHT, Ordering::Release);
    }
    pending.push_encoder(enc, "we_probes_trace");
}

fn collect_timer(g: &mut ProbeGpu, shared: &ProbeShared) {
    let Some((_, period, slots)) = &g.query else { return };
    for s in slots {
        match s.state.load(Ordering::Acquire) {
            READY => {
                let ab = s.read.slice(..).get_mapped_range().ok().map(|v| {
                    (u64::from_le_bytes(v[0..8].try_into().unwrap()), u64::from_le_bytes(v[8..16].try_into().unwrap()))
                });
                s.read.unmap();
                s.state.store(FREE, Ordering::Release);
                if let Some((a, b)) = ab
                    && a != 0
                    && b > a
                {
                    let ms = ((b - a) as f64 * *period as f64 / 1e6) as f32;
                    let mut sh = shared.0.lock().unwrap();
                    if sh.gpu_ms.len() < 4096 {
                        sh.gpu_ms.push(ms);
                    }
                }
            }
            FAILED => s.state.store(FREE, Ordering::Release),
            _ => {}
        }
    }
}

fn collect_readback(g: &mut ProbeGpu, shared: &ProbeShared) {
    let Some(rb) = &g.readback else { return };
    match rb.state.load(Ordering::Acquire) {
        READY => {
            let mut parts: Vec<Vec<u8>> = vec![];
            for (b, padded, row, rows, layers) in &rb.bufs {
                let mut out = Vec::with_capacity((*row * *rows * *layers) as usize);
                if let Ok(v) = b.slice(..).get_mapped_range() {
                    for r in 0..(*rows * *layers) as usize {
                        let o = r * *padded as usize;
                        out.extend_from_slice(&v[o..o + *row as usize]);
                    }
                }
                b.unmap();
                parts.push(out);
            }
            let irr = parts.pop().unwrap_or_default();
            shared.0.lock().unwrap().readback = Some((rb.id, parts, irr));
            g.readback = None;
        }
        FAILED => g.readback = None,
        _ => {
            let _ = rb.pending;
        }
    }
}
