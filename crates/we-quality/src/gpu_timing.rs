//! Whole-frame GPU time from timestamp queries, without blocking (works on WebGPU, Metal, Vulkan, DX12).
//!
//! Why not `RenderDiagnosticsPlugin`: Bevy 0.20 writes its timestamps with `write_timestamp` inside encoders
//! and passes (`TIMESTAMP_QUERY_INSIDE_ENCODERS/PASSES`), which WebGPU does not have, and Bevy's passes do not
//! set `timestamp_writes`. So on the web it reports CPU spans only. WebGPU only allows timestamps at pass
//! boundaries (`timestamp-query`), so this plugin brackets the whole render graph with two tiny passes:
//!
//! * `RenderGraphSystems::Begin`: a compute pass (one no-op dispatch, so the encoder is not elided) writing the
//!   *beginning-of-pass* timestamp — before any camera work in the frame's single `queue.submit`;
//! * after `RenderGraphSystems::Render`: an empty render pass that loads+stores the window swapchain texture
//!   and writes the *end-of-pass* timestamp. Loading the swapchain orders it after the final upscale/tonemap
//!   pass that wrote it (a standalone compute pass could overlap the last fragment work on tile GPUs).
//!   Cost: one load/store of the swapchain tiles (~0.1 ms on a phone, included in the measurement).
//!
//! Readback: the two timestamps are resolved into a small buffer per frame slot (4 slots) and mapped with
//! `map_buffer_on_submit`; the callback only flips an atomic. Each frame, finished slots are read and freed.
//! If all slots are in flight the frame is simply not timed — never a wait, never `poll(Wait)`.
//! Chrome quantizes timestamps to 100 µs unless the developer flag is on; fine for ms budgets.
//!
//! Per-camera stages (`gpu_passes_ms` in the report): every 3D camera's `Core3d` run writes four more
//! beginning-of-pass timestamps from tiny compute passes in its own encoder — at the start, after the shadow
//! passes and prepasses ([`GpuMarkSystems::AfterShadows`]), after the main opaque/transparent passes
//! ([`GpuMarkSystems::AfterMain`]) and after post-processing/upscaling — giving `cam<order>.pre` (shadow maps,
//! prepasses, GPU culling), `cam<order>.main` and `cam<order>.post`. Compute passes can overlap the tail of the
//! previous render pass on tile GPUs, so stage times are approximate (±0.1–0.3 ms); the frame total is exact.

use crate::report::GpuStatus;
use bevy::prelude::*;
use bevy::render::GpuResourceAppExt;
use bevy::render::RenderApp;
use bevy::render::renderer::{PendingCommandBuffers, RenderDevice, RenderGraph, RenderGraphSystems, RenderQueue};
use bevy::render::view::window::ExtractedWindow;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

const SLOTS: usize = 4;
/// Stage markers per frame (4 per 3D camera).
const MAX_MARKS: usize = 32;
/// Timestamps per slot: begin, end, then the markers.
const PER_SLOT: usize = 2 + MAX_MARKS;
const FREE: u8 = 0;
const RECORDING: u8 = 1;
const IN_FLIGHT: u8 = 2;
const READY: u8 = 3;
const FAILED: u8 = 4;

/// Shared between the render world (producer) and the main world (consumer).
#[derive(Resource, Clone, Default)]
pub struct GpuTimingShared(pub Arc<Mutex<GpuShared>>);

#[derive(Default, Debug)]
pub struct GpuShared {
    /// Finished frame GPU times (ms) with the [`GpuShared::epoch`] their frame was recorded at, oldest first;
    /// drained by the main world.
    pub samples: Vec<(f32, u64)>,
    /// Knob epoch (`Governor::epoch`), written by the main world after every governor step; each timed frame
    /// records the value it saw, so the governor can drop samples rendered with the previous knobs.
    pub epoch: u64,
    /// The knobs have not changed for a while: time [`REST`] times fewer frames (written by the main world).
    pub rest: bool,
    /// Timestamp pairs that were zero/non-monotonic.
    pub invalid: u32,
    pub status: GpuStatus,
    /// Frames not timed because every slot was still in flight.
    pub skipped: u64,
    /// Which end marker was used last ("swapchain" or "compute").
    pub end_marker: &'static str,
    /// Per-camera stage times of finished frames: (`cam<order>.<stage>`, ms); drained by the main world.
    pub stages: Vec<(String, f32)>,
}

/// Stage markers in each 3D camera's `Core3d` schedule (see the module docs). Order your own passes
/// against them, e.g. a custom shadow pass `.before(GpuMarkSystems::AfterShadows)`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GpuMarkSystems {
    Begin,
    AfterShadows,
    AfterMain,
    End,
}

/// Adds whole-frame GPU timing. Results land in [`GpuTimingShared`]; the
/// [`QualityPlugin`](crate::plugin::QualityPlugin) drains them into rolling p50/p95 (`FrameTimings`).
pub struct GpuTimingPlugin;

impl Plugin for GpuTimingPlugin {
    fn build(&self, app: &mut App) {
        let shared = GpuTimingShared::default();
        app.insert_resource(shared.clone());
        if let Some(ra) = app.get_sub_app_mut(RenderApp) {
            ra.insert_resource(shared);
        }
    }

    fn finish(&self, app: &mut App) {
        let Some(ra) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        use bevy::core_pipeline::{Core3d, Core3dSystems, upscaling::upscaling};
        use bevy::pbr::{EARLY_SHADOW_PASS, LATE_SHADOW_PASS, per_view_shadow_pass, shared_shadow_pass};
        ra.init_gpu_resource::<GpuTimer>()
            .add_systems(
                RenderGraph,
                (
                    timer_begin.in_set(RenderGraphSystems::Begin),
                    timer_end.after(RenderGraphSystems::Render).before(RenderGraphSystems::Submit),
                ),
            )
            .add_systems(
                Core3d,
                (
                    mark::<0>
                        .in_set(GpuMarkSystems::Begin)
                        .before(Core3dSystems::Prepass)
                        .before(per_view_shadow_pass::<EARLY_SHADOW_PASS>)
                        .before(shared_shadow_pass::<EARLY_SHADOW_PASS>),
                    mark::<1>
                        .in_set(GpuMarkSystems::AfterShadows)
                        .after(Core3dSystems::Prepass)
                        .after(per_view_shadow_pass::<LATE_SHADOW_PASS>)
                        .after(shared_shadow_pass::<LATE_SHADOW_PASS>)
                        .before(Core3dSystems::MainPass),
                    mark::<2>.in_set(GpuMarkSystems::AfterMain).after(Core3dSystems::MainPass).before(Core3dSystems::EarlyPostProcess),
                    mark::<3>.in_set(GpuMarkSystems::End).after(Core3dSystems::PostProcess).after(upscaling),
                ),
            );
    }
}

struct Slot {
    resolve: wgpu::Buffer,
    read: wgpu::Buffer,
    state: Arc<AtomicU8>,
    /// (camera order, stage 0..=3) of each marker written in this slot's frame.
    marks: Vec<(isize, u8)>,
    /// Knob epoch of this slot's frame.
    epoch: u64,
}

struct Inner {
    device: wgpu::Device,
    query: wgpu::QuerySet,
    period_ns: f32,
    pipeline: wgpu::ComputePipeline,
    slots: Vec<Slot>,
    current: Option<usize>,
}

/// Render-world timer state (re-created with the device on device loss).
#[derive(Resource)]
pub struct GpuTimer {
    inner: Option<Inner>,
}

const NOOP_WGSL: &str = "@compute @workgroup_size(1) fn main() {}";

impl FromWorld for GpuTimer {
    fn from_world(world: &mut World) -> Self {
        let device = world.resource::<RenderDevice>().clone();
        let queue = world.resource::<RenderQueue>().clone();
        let shared = world.get_resource::<GpuTimingShared>().cloned();
        let set_status = |s: GpuStatus| {
            if let Some(sh) = &shared {
                sh.0.lock().unwrap().status = s;
            }
        };
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            warn!("we-quality: GPU timing unavailable: device has no TIMESTAMP_QUERY (WE-0503)");
            set_status(GpuStatus::NoTimestampQuery);
            return GpuTimer { inner: None };
        }
        set_status(GpuStatus::Pending);
        let d = device.wgpu_device().clone();
        let query = d.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("we_gpu_timer"),
            ty: wgpu::QueryType::Timestamp,
            count: (SLOTS * PER_SLOT) as u32,
        });
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("we_gpu_timer_noop"),
            source: wgpu::ShaderSource::Wgsl(NOOP_WGSL.into()),
        });
        let pipeline = d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("we_gpu_timer_noop"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let slots = (0..SLOTS)
            .map(|i| Slot {
                resolve: d.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(&format!("we_gpu_timer_resolve_{i}")),
                    size: (PER_SLOT * 8) as u64,
                    usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                }),
                read: d.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(&format!("we_gpu_timer_read_{i}")),
                    size: (PER_SLOT * 8) as u64,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                }),
                state: Arc::new(AtomicU8::new(FREE)),
                marks: Vec::new(),
                epoch: 0,
            })
            .collect();
        let period_ns = queue.get_timestamp_period();
        info!("we-quality: GPU timing via timestamp queries (period {period_ns} ns)");
        GpuTimer { inner: Some(Inner { device: d, query, period_ns, pipeline, slots, current: None }) }
    }
}

impl Inner {
    /// Reads every finished slot into `shared` and frees it.
    fn collect(&mut self, shared: &GpuTimingShared) {
        let mut sh = shared.0.lock().unwrap();
        let period = self.period_ns as f64 / 1e6;
        for s in &self.slots {
            match s.state.load(Ordering::Acquire) {
                READY => {
                    let ts: Vec<u64> = s
                        .read
                        .slice(..)
                        .get_mapped_range()
                        .ok()
                        .map(|v| v.chunks_exact(8).take(2 + s.marks.len()).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect())
                        .unwrap_or_default();
                    s.read.unmap();
                    let (a, b) = if ts.len() >= 2 { (ts[0], ts[1]) } else { (0, 0) };
                    // Stage times: consecutive markers of the same camera.
                    for (i, w) in s.marks.windows(2).enumerate() {
                        let ((o0, k0), (o1, k1)) = (w[0], w[1]);
                        let (t0, t1) = (ts.get(2 + i).copied().unwrap_or(0), ts.get(3 + i).copied().unwrap_or(0));
                        if o0 == o1 && k1 == k0 + 1 && t0 != 0 && t1 >= t0 && sh.stages.len() < 4096 {
                            let name = ["pre", "main", "post"][k0 as usize];
                            sh.stages.push((format!("cam{o0}.{name}"), ((t1 - t0) as f64 * period) as f32));
                        }
                    }
                    s.state.store(FREE, Ordering::Release);
                    if a == 0 || b <= a {
                        sh.invalid += 1;
                        if sh.status != GpuStatus::Ok && sh.invalid >= 30 {
                            sh.status = GpuStatus::InvalidTimestamps;
                        }
                        continue;
                    }
                    let ms = (b - a) as f64 * period;
                    if sh.samples.len() < 1024 {
                        sh.samples.push((ms as f32, s.epoch));
                    }
                    sh.status = GpuStatus::Ok;
                }
                FAILED => s.state.store(FREE, Ordering::Release),
                _ => {}
            }
        }
    }
}

/// How many times rarer frames are timed while the quality rests (ADR 0041).
pub const REST: u32 = 8;

/// Time only every N-th frame (profile `gpu_timing_every`, `?gpuevery=`). iOS Safari does not overlap a frame that
/// writes timestamp queries (and maps their results) with the CPU work of the next one; untimed frames overlap.
#[derive(Resource, Clone, Copy, Debug)]
pub struct GpuTimingEvery(pub u32);

/// `?gpuend=compute`: end the frame with a compute-pass timestamp instead of the swapchain load/store pass (A/B).
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct GpuEndCompute(pub bool);

fn timer_begin(
    mut timer: ResMut<GpuTimer>,
    mut pending: ResMut<PendingCommandBuffers>,
    shared: Res<GpuTimingShared>,
    every: Option<Res<GpuTimingEvery>>,
    mut frame: Local<u32>,
) {
    let Some(t) = timer.inner.as_mut() else { return };
    t.collect(&shared);
    let n = every.map_or(1, |e| e.0.max(1)) * if shared.0.lock().unwrap().rest { REST } else { 1 };
    *frame = frame.wrapping_add(1);
    if *frame % n != 0 {
        t.current = None;
        return;
    }
    // A slot left RECORDING means last frame's end system did not run: recycle it.
    for s in &t.slots {
        let _ = s.state.compare_exchange(RECORDING, FREE, Ordering::AcqRel, Ordering::Acquire);
    }
    let Some(i) = t.slots.iter().position(|s| s.state.load(Ordering::Acquire) == FREE) else {
        t.current = None;
        shared.0.lock().unwrap().skipped += 1;
        return;
    };
    let mut enc = t.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("we_gpu_timer_begin") });
    {
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("we_gpu_timer_begin"),
            timestamp_writes: Some(wgpu::ComputePassTimestampWrites {
                query_set: &t.query,
                beginning_of_pass_write_index: Some((PER_SLOT * i) as u32),
                end_of_pass_write_index: None,
            }),
        });
        pass.set_pipeline(&t.pipeline);
        pass.dispatch_workgroups(1, 1, 1);
    }
    pending.push_encoder(enc, "we_gpu_timer_begin");
    t.slots[i].state.store(RECORDING, Ordering::Release);
    t.slots[i].marks.clear();
    t.slots[i].epoch = shared.0.lock().unwrap().epoch;
    t.current = Some(i);
}

/// `?passes=1` (facade): stage markers wait for the pass before them. A marker is then an empty render pass
/// that loads+stores what that stage wrote (the last shadow map of the camera, its main texture, its output),
/// so the GPU orders it after that work. The default compute-pass markers are free but on tile GPUs can run
/// before the previous render pass finished: Mac Chrome put ~0.1 ms on a 3–8 ms main pass and the rest in
/// the next stage. Cost: one attachment load/store per marker (≈0.05–0.1 ms each on a phone).
#[derive(Resource, Clone, Copy, Default)]
pub struct GpuPassMarks(pub bool);

/// Stage marker `K` of the current camera (see [`GpuMarkSystems`]).
#[allow(clippy::type_complexity)]
fn mark<const K: u8>(
    mut timer: ResMut<GpuTimer>,
    dependent: Option<Res<GpuPassMarks>>,
    view: bevy::render::renderer::ViewQuery<(
        &bevy::render::camera::ExtractedCamera,
        Option<&bevy::render::view::ViewTarget>,
        Option<&bevy::pbr::ViewLightEntities>,
    )>,
    shadow_views: Query<&bevy::pbr::ShadowView>,
    mut ctx: bevy::render::renderer::RenderContext,
) {
    let Some(t) = timer.inner.as_mut() else { return };
    let Some(i) = t.current else { return };
    let n = t.slots[i].marks.len();
    if n >= MAX_MARKS {
        return;
    }
    let (cam, target, lights) = view.into_inner();
    let order = cam.order;
    let index = (PER_SLOT * i + 2 + n) as u32;
    if dependent.is_some_and(|d| d.0) && K > 0 {
        let ts = Some(wgpu::RenderPassTimestampWrites { query_set: &t.query, beginning_of_pass_write_index: None, end_of_pass_write_index: Some(index) });
        let enc = ctx.command_encoder();
        let color = match K {
            2 => target.map(|t| t.main_texture_view()),
            3 => target.and_then(|t| t.out_texture()),
            _ => None,
        };
        let depth = (K == 1)
            .then(|| lights.and_then(|l| l.lights.last()).and_then(|e| shadow_views.get(*e).ok()))
            .flatten()
            .map(|sv| sv.depth_attachment.get_attachment(wgpu::StoreOp::Store));
        if color.is_some() || depth.is_some() {
            let att = color.map(|view| wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            });
            let atts = [att];
            let _p = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("we_gpu_mark"),
                color_attachments: if color.is_some() { &atts } else { &[] },
                depth_stencil_attachment: depth,
                timestamp_writes: ts,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            drop(_p);
            t.slots[i].marks.push((order, K));
            return;
        }
    }
    {
        let enc = ctx.command_encoder();
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("we_gpu_mark"),
            timestamp_writes: Some(wgpu::ComputePassTimestampWrites {
                query_set: &t.query,
                beginning_of_pass_write_index: Some(index),
                end_of_pass_write_index: None,
            }),
        });
        pass.set_pipeline(&t.pipeline);
        pass.dispatch_workgroups(1, 1, 1);
    }
    t.slots[i].marks.push((order, K));
}

fn timer_end(
    mut timer: ResMut<GpuTimer>,
    mut pending: ResMut<PendingCommandBuffers>,
    windows: Query<&ExtractedWindow>,
    shared: Res<GpuTimingShared>,
    end_compute: Option<Res<GpuEndCompute>>,
) {
    let Some(t) = timer.inner.as_mut() else { return };
    let Some(i) = t.current.take() else { return };
    let slot = &t.slots[i];
    let mut enc = t.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("we_gpu_timer_end") });
    let swap = if end_compute.is_some_and(|c| c.0) { None } else { windows.iter().find_map(|w| w.swap_chain_texture_view.clone()) };
    let base = (PER_SLOT * i) as u32;
    let end_ts = Some(base + 1);
    let marker = match &swap {
        Some(view) => {
            let _pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("we_gpu_timer_end"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: Some(wgpu::RenderPassTimestampWrites {
                    query_set: &t.query,
                    beginning_of_pass_write_index: None,
                    end_of_pass_write_index: end_ts,
                }),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            "swapchain"
        }
        None => {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("we_gpu_timer_end"),
                timestamp_writes: Some(wgpu::ComputePassTimestampWrites {
                    query_set: &t.query,
                    beginning_of_pass_write_index: None,
                    end_of_pass_write_index: end_ts,
                }),
            });
            pass.set_pipeline(&t.pipeline);
            pass.dispatch_workgroups(1, 1, 1);
            "compute"
        }
    };
    let used = 2 + slot.marks.len() as u32;
    enc.resolve_query_set(&t.query, base..base + used, &slot.resolve, 0);
    enc.copy_buffer_to_buffer(&slot.resolve, 0, &slot.read, 0, Some(used as u64 * 8));
    let st = slot.state.clone();
    enc.map_buffer_on_submit(&slot.read, wgpu::MapMode::Read, .., move |r| {
        st.store(if r.is_ok() { READY } else { FAILED }, Ordering::Release);
    });
    slot.state.store(IN_FLIGHT, Ordering::Release);
    pending.push_encoder(enc, "we_gpu_timer_end");
    shared.0.lock().unwrap().end_marker = marker;
}
