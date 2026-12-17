//! Temporal upscaling (`upscale: taa` knob): the [`ScaledCamera`](crate::plugin::ScaledCamera) renders at the
//! internal resolution (`resolution_scale`) with a sub-pixel jittered projection (Halton 2,3, 8 phases), and two
//! full-screen passes turn that into the output resolution:
//!
//! * `taa_resolve` (Core3d of the scaled camera, after its post-processing): current frame + reprojected
//!   history (camera motion from depth: the world is static; moving objects are kept honest by the
//!   variance-clip neighbourhood clamp) → new history at the output size;
//! * `taa_present` (Core2d of the upscale camera, instead of its bilinear blit): history → that camera's
//!   main texture (Bevy's output blit then takes it to the window or the snapshot image), sharpened inside the
//!   local min/max.
//!
//! The resolve reads the scaled camera's main texture (after tonemapping) and depth directly. MSAA is off
//! while TAA is on (the jitter does the anti-aliasing). Shader: `taa.wgsl` (sources cited there; no
//! third-party code).

use crate::plugin::{QualityKnobs, ScaledCamera, ScaledTarget, UpscaleCamera};
use crate::profile::Upscale;
use bevy::camera::Camera3dDepthTextureUsage;
use bevy::core_pipeline::{Core2d, Core2dSystems, Core3d, Core3dSystems};
use bevy::prelude::*;
use bevy::render::camera::{MipBias, TemporalJitter};
use bevy::render::sync_world::RenderEntity;
use bevy::render::{Extract, ExtractSchedule};
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, RenderQueue, ViewQuery};
use bevy::render::view::{ExtractedView, Msaa, ViewDepthStencilTexture, ViewTarget};
use bevy::render::RenderApp;
use bevy::platform::collections::HashMap;
use bevy::window::PrimaryWindow;

const TAA_WGSL: &str = include_str!("taa.wgsl");
const HISTORY_FORMAT: TextureFormat = TextureFormat::Rgba8UnormSrgb;
const UNIFORM_BYTES: u64 = 64 * 3 + 16 * 4;

/// Tuning of the temporal upscaler (resource; defaults are what the profiles were measured with).
#[derive(Resource, Clone, Debug)]
pub struct UpscaleSettings {
    /// Base weight of the current frame in the history (Karis: ~0.1). Lower = smoother, more ghosting.
    pub alpha: f32,
    /// Variance clip box: mean ± gamma · σ of the 3×3 neighbourhood (Salvi: 1.0–1.25).
    pub gamma: f32,
    /// Sharpening of the output, 0..1.
    pub sharpen: f32,
    /// Debug: sign of the jitter as the resolve undoes it (1 = Bevy's `TemporalJitter` convention).
    pub jitter_sign: f32,
    /// Debug view: 0 off, 1 jitter-cancelled bilinear current frame, 2 nearest current sample.
    pub debug: f32,
    /// Falloff of a sample's weight with its distance d (output px) to the pixel centre: exp(-k·d²).
    /// Karis' Blackman-Harris fit ≈ 2.3; k 4 and 8 measured worse FLIP at 0.5 scale (decision 0018).
    pub kernel: f32,
    /// Resolve shader: 0 full (3×3 variance clip, gather depth, Catmull-Rom history), 1 lean (5-tap cross
    /// clamp, one depth load, bilinear history), 2 lean with Catmull-Rom history, 3 nearest sample only
    /// (cost floor; no accumulation).
    pub variant: u32,
    /// Present shader: 0 sharpen (5 loads), 1 copy (1 load).
    pub present: u32,
    /// Reactive mask strength, 0..1 (0 = off). When on, the alpha of the scaled camera's main texture is read as
    /// a mask: where a pass lowered it (weather particles: no motion vectors, a frame per pixel), the current
    /// frame replaces the history by `(1 − alpha) × reactive`. Leave it 0 unless such a pass is running: every
    /// other pass must leave alpha at 1.
    pub reactive: f32,
}

impl Default for UpscaleSettings {
    fn default() -> Self {
        UpscaleSettings { alpha: 0.12, gamma: 1.25, sharpen: 0.5, jitter_sign: 1.0, debug: 0.0, kernel: 2.3, variant: 0, present: 0, reactive: 0.0 }
    }
}

/// The image the upscale camera writes instead of the window (snapshots: the same pixels on every device).
#[derive(Resource, Clone, Debug)]
pub struct UpscaleTarget(pub Handle<Image>);

/// On the scaled 3D camera while `upscale = taa` (extracted to the render world).
#[derive(Component, Clone, Debug, PartialEq)]
pub struct TaaCamera {
    /// Output (history) size in pixels.
    pub out_size: UVec2,
    pub alpha: f32,
    pub gamma: f32,
    pub sharpen: f32,
    pub jitter_sign: f32,
    pub debug: f32,
    pub kernel: f32,
    pub variant: u32,
    pub present: u32,
    pub reactive: f32,
    /// Bumped when the history must be discarded (mode switch, scale change, teleport).
    pub generation: u32,
}

/// On the upscale 2D camera while `upscale = taa`: it presents the history instead of the bilinear blit.
#[derive(Component, Clone, Copy, Debug)]
pub struct TaaPresent;

pub(crate) fn build(app: &mut App) {
    app.init_resource::<UpscaleSettings>();
    let Some(ra) = app.get_sub_app_mut(RenderApp) else { return };
    ra.init_resource::<TaaGpu>()
        .add_systems(ExtractSchedule, extract_taa)
        .add_systems(Core3d, taa_resolve.after(Core3dSystems::PostProcess))
        .add_systems(Core2d, taa_present.after(Core2dSystems::MainPass).before(Core2dSystems::PostProcess));
}

/// Halton(2,3), 8 phases, centred on 0 (FSR 2 docs: a short Halton sequence, scaled with the upscale ratio
/// would be 8 × ratio² phases; 8 keeps convergence fast at 0.5–0.75 scale).
fn halton(mut i: u32, b: u32) -> f32 {
    let (mut f, mut r) = (1.0, 0.0);
    while i > 0 {
        f /= b as f32;
        r += f * (i % b) as f32;
        i /= b;
    }
    r
}

pub(crate) fn jitter_offset(frame: u32) -> Vec2 {
    let i = frame % 8 + 1;
    Vec2::new(halton(i, 2) - 0.5, halton(i, 3) - 0.5)
}

/// Switches the scaled/upscale cameras between the bilinear blit (`off`) and TAA, and advances the jitter.
#[allow(clippy::type_complexity)]
pub(crate) fn apply_upscale(
    mut commands: Commands,
    knobs: Res<QualityKnobs>,
    settings: Res<UpscaleSettings>,
    target: Option<Res<ScaledTarget>>,
    out_img: Option<Res<UpscaleTarget>>,
    images: Res<Assets<Image>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut cams: Query<(Entity, &mut Msaa, &mut Camera3d, Option<&mut TaaCamera>), With<ScaledCamera>>,
    mut outs: Query<(Entity, Has<TaaPresent>), (With<UpscaleCamera>, Without<ScaledCamera>)>,
    mut blits: Query<&mut crate::blit::BlitPresent, With<UpscaleCamera>>,
    mut frame: Local<u32>,
    mut last: Local<(Upscale, f32, u32)>,
) {
    let Some(target) = target else { return };
    let taa = knobs.upscale == Upscale::Taa;
    *frame = frame.wrapping_add(1);
    let out_size = match out_img.as_ref().and_then(|t| images.get(&t.0)) {
        Some(img) => img.size(),
        None => windows.single().map(|w| UVec2::new(w.physical_width(), w.physical_height()).max(UVec2::ONE)).unwrap_or(target.window),
    };
    let key = (knobs.upscale, knobs.resolution_scale, out_size.x * 65536 + out_size.y);
    let changed = *last != key;
    let mut generation = 0;
    if changed {
        *last = key;
    }
    for (e, mut msaa, mut c3d, tc) in &mut cams {
        if taa {
            if *msaa != Msaa::Off {
                *msaa = Msaa::Off;
            }
            let usage = TextureUsages::from_bits_retain(c3d.depth_texture_usages.0);
            if !usage.contains(TextureUsages::TEXTURE_BINDING) {
                c3d.depth_texture_usages = Camera3dDepthTextureUsage::from(usage | TextureUsages::TEXTURE_BINDING);
            }
            let jitter = TemporalJitter { offset: jitter_offset(*frame) };
            // textures at the output resolution's mip (Bevy's MipBias for StandardMaterial; the cluster
            // shader reads it too): the jittered frames then carry the detail TAA accumulates
            let bias = MipBias(knobs.resolution_scale.clamp(0.25, 1.0).log2());
            match tc {
                Some(mut tc) => {
                    generation = tc.generation.wrapping_add(changed as u32);
                    let want = TaaCamera { out_size, alpha: settings.alpha, gamma: settings.gamma, sharpen: settings.sharpen, jitter_sign: settings.jitter_sign, debug: settings.debug, kernel: settings.kernel, variant: settings.variant, present: settings.present, reactive: settings.reactive, generation };
                    if *tc != want {
                        *tc = want;
                    }
                    commands.entity(e).insert((jitter, bias));
                }
                None => {
                    commands.entity(e).insert((
                        TaaCamera { out_size, alpha: settings.alpha, gamma: settings.gamma, sharpen: settings.sharpen, jitter_sign: settings.jitter_sign, debug: settings.debug, kernel: settings.kernel, variant: settings.variant, present: settings.present, reactive: settings.reactive, generation },
                        jitter,
                        bias,
                    ));
                }
            }
        } else if tc.is_some() {
            commands.entity(e).remove::<(TaaCamera, TemporalJitter, MipBias)>();
            let m = Msaa::from_samples(knobs.msaa);
            if *msaa != m {
                *msaa = m;
            }
        }
    }
    for (e, has) in &mut outs {
        if taa && !has {
            commands.entity(e).insert(TaaPresent);
        } else if !taa && has {
            commands.entity(e).remove::<TaaPresent>();
        }
    }
    for mut b in &mut blits {
        if b.enabled == taa {
            b.enabled = !taa;
        }
    }
    let _ = generation;
}

// ---------------------------------------------------------------- render world

#[allow(clippy::type_complexity)]
fn extract_taa(
    mut commands: Commands,
    q: Extract<Query<(RenderEntity, Option<&TaaCamera>, Has<TaaPresent>), Or<(With<ScaledCamera>, With<UpscaleCamera>)>>>,
) {
    for (re, tc, present) in &q {
        let Ok(mut e) = commands.get_entity(re) else { continue };
        match tc {
            Some(tc) => e.insert(tc.clone()),
            None => e.remove::<TaaCamera>(),
        };
        if present {
            e.insert(TaaPresent);
        } else {
            e.remove::<TaaPresent>();
        }
    }
}

struct History {
    textures: [Texture; 2],
    views: [TextureView; 2],
    size: UVec2,
    /// Index holding the latest resolved frame.
    cur: usize,
    valid: bool,
}

struct Pipelines {
    resolve_layout: BindGroupLayout,
    present_layout: BindGroupLayout,
    resolve_pl: PipelineLayout,
    /// by `TaaCamera::variant`
    resolve: HashMap<u32, RenderPipeline>,
    present_pl: PipelineLayout,
    module: ShaderModule,
    /// by (output format, `TaaCamera::present`)
    present: HashMap<(TextureFormat, u32), RenderPipeline>,
    linear: Sampler,
    point: Sampler,
    uniform: Buffer,
}

#[derive(Resource, Default)]
struct TaaGpu {
    pipelines: Option<Pipelines>,
    history: Option<History>,
    prev_clip_from_world: Option<Mat4>,
    generation: u32,
}

fn tex_entry(binding: u32, sample_type: TextureSampleType) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::FRAGMENT,
        ty: BindingType::Texture { sample_type, view_dimension: TextureViewDimension::D2, multisampled: false },
        count: None,
    }
}

fn uniform_entry(binding: u32) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::FRAGMENT,
        ty: BindingType::Buffer { ty: BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    }
}

fn sampler_entry(binding: u32, ty: SamplerBindingType) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry { binding, visibility: ShaderStages::FRAGMENT, ty: BindingType::Sampler(ty), count: None }
}

fn fullscreen_pipeline(device: &bevy::render::renderer::RenderDevice, layout: &PipelineLayout, module: &ShaderModule, entry: &str, format: TextureFormat, label: &str) -> RenderPipeline {
    device.create_render_pipeline(&RawRenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: RawVertexState { module, entry_point: Some("vs_fullscreen"), compilation_options: default(), buffers: &[] },
        primitive: PrimitiveState::default(),
        depth_stencil: None,
        multisample: MultisampleState::default(),
        fragment: Some(RawFragmentState {
            module,
            entry_point: Some(entry),
            compilation_options: default(),
            targets: &[Some(ColorTargetState { format, blend: None, write_mask: ColorWrites::ALL })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn create_pipelines(device: &bevy::render::renderer::RenderDevice) -> Pipelines {
    let module = device.wgpu_device().create_shader_module(ShaderModuleDescriptor { label: Some("we_taa"), source: ShaderSource::Wgsl(TAA_WGSL.into()) });
    let resolve_layout = device.create_bind_group_layout(
        "we_taa_resolve_layout",
        &[
            uniform_entry(0),
            tex_entry(1, TextureSampleType::Float { filterable: true }),
            tex_entry(2, TextureSampleType::Depth),
            tex_entry(3, TextureSampleType::Float { filterable: true }),
            sampler_entry(4, SamplerBindingType::Filtering),
            sampler_entry(5, SamplerBindingType::NonFiltering),
        ],
    );
    let present_layout = device.create_bind_group_layout(
        "we_taa_present_layout",
        &[uniform_entry(0), tex_entry(3, TextureSampleType::Float { filterable: true })],
    );
    let resolve_pl = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("we_taa_resolve_pl"),
        bind_group_layouts: &[Some(&*resolve_layout)],
        immediate_size: 0,
    });
    let present_pl = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("we_taa_present_pl"),
        bind_group_layouts: &[Some(&*present_layout)],
        immediate_size: 0,
    });
    let linear = device.create_sampler(&SamplerDescriptor {
        label: Some("we_taa_linear"),
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        ..default()
    });
    let point = device.create_sampler(&SamplerDescriptor { label: Some("we_taa_point"), ..default() });
    let uniform = device.create_buffer(&BufferDescriptor {
        label: Some("we_taa_uniform"),
        size: UNIFORM_BYTES,
        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    Pipelines { resolve_layout, present_layout, resolve_pl, resolve: HashMap::default(), present_pl, module, present: HashMap::default(), linear, point, uniform }
}

fn history(device: &bevy::render::renderer::RenderDevice, size: UVec2) -> History {
    let mk = |i: usize| {
        device.create_texture(&TextureDescriptor {
            label: Some(if i == 0 { "we_taa_history_a" } else { "we_taa_history_b" }),
            size: Extent3d { width: size.x, height: size.y, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: HISTORY_FORMAT,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
    };
    let textures = [mk(0), mk(1)];
    let views = [textures[0].create_view(&default()), textures[1].create_view(&default())];
    History { textures, views, size, cur: 0, valid: false }
}

fn taa_resolve(
    view: ViewQuery<(&ViewTarget, &ViewDepthStencilTexture, &ExtractedView, &TaaCamera, Option<&TemporalJitter>, Option<&Msaa>)>,
    mut gpu: ResMut<TaaGpu>,
    queue: Res<RenderQueue>,
    mut ctx: RenderContext,
) {
    let (target, depth, ev, tc, jitter, msaa) = view.into_inner();
    if msaa.is_some_and(|m| m.samples() > 1) || tc.out_size.x == 0 || tc.out_size.y == 0 {
        return;
    }
    let gpu = &mut *gpu;
    let device = ctx.render_device().clone();
    let p = gpu.pipelines.get_or_insert_with(|| create_pipelines(&device));
    if gpu.history.as_ref().is_none_or(|h| h.size != tc.out_size) {
        // old textures are dropped with the struct; destroy them explicitly (WebGPU frees only on destroy)
        if let Some(old) = gpu.history.take() {
            for t in &old.textures {
                t.destroy();
            }
        }
        gpu.history = Some(history(&device, tc.out_size));
    }
    let h = gpu.history.as_mut().unwrap();
    let main = target.main_texture();
    let isize = Vec2::new(main.width() as f32, main.height() as f32);
    let clip_from_world = ev.clip_from_view * ev.world_from_view.to_matrix().inverse();
    let reset = !h.valid || gpu.generation != tc.generation || gpu.prev_clip_from_world.is_none();
    let prev = gpu.prev_clip_from_world.unwrap_or(clip_from_world);
    let j = jitter.map_or(Vec2::ZERO, |j| j.offset) * tc.jitter_sign;
    let mut b: Vec<u8> = Vec::with_capacity(UNIFORM_BYTES as usize);
    let world_from_clip = clip_from_world.inverse();
    for m in [world_from_clip, prev] {
        for v in m.to_cols_array() {
            b.extend_from_slice(&v.to_le_bytes());
        }
    }
    for v in [j.x, j.y, isize.x, isize.y, tc.out_size.x as f32, tc.out_size.y as f32, tc.alpha, if reset { 1.0 } else { 0.0 }, tc.sharpen, tc.gamma, tc.debug, tc.kernel] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for v in (prev * world_from_clip).to_cols_array() {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for v in [tc.reactive.clamp(0.0, 1.0), 0.0, 0.0, 0.0] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    queue.write_buffer(&p.uniform, 0, &b);
    let variant = tc.variant.min(3);
    if !p.resolve.contains_key(&variant) {
        let entry = ["resolve", "resolve_lean", "resolve_lean_cr", "resolve_copy"][variant as usize];
        let rp = fullscreen_pipeline(&device, &p.resolve_pl, &p.module, entry, HISTORY_FORMAT, "we_taa_resolve");
        p.resolve.insert(variant, rp);
    }
    let depth_view = depth.texture().create_view(&TextureViewDescriptor { aspect: TextureAspect::DepthOnly, ..default() });
    let next = 1 - h.cur;
    let bg = device.create_bind_group(
        "we_taa_resolve_bg",
        &p.resolve_layout,
        &[
            BindGroupEntry { binding: 0, resource: p.uniform.as_entire_binding() },
            BindGroupEntry { binding: 1, resource: BindingResource::TextureView(target.main_texture_view()) },
            BindGroupEntry { binding: 2, resource: BindingResource::TextureView(&depth_view) },
            BindGroupEntry { binding: 3, resource: BindingResource::TextureView(&h.views[h.cur]) },
            BindGroupEntry { binding: 4, resource: BindingResource::Sampler(&p.linear) },
            BindGroupEntry { binding: 5, resource: BindingResource::Sampler(&p.point) },
        ],
    );
    {
        let mut pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
            label: Some("we_taa_resolve"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &h.views[next],
                depth_slice: None,
                resolve_target: None,
                ops: Operations { load: LoadOp::Clear(Default::default()), store: StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&p.resolve[&variant]);
        pass.set_bind_group(0, Some(&*bg), &[]);
        pass.draw(0..3, 0..1);
    }
    h.cur = next;
    h.valid = true;
    gpu.generation = tc.generation;
    gpu.prev_clip_from_world = Some(clip_from_world);
}

fn taa_present(view: ViewQuery<(&ViewTarget, &TaaPresent)>, cams: Query<&TaaCamera>, mut gpu: ResMut<TaaGpu>, mut ctx: RenderContext) {
    let (target, _) = view.into_inner();
    let mode = cams.iter().next().map_or(0, |c| c.present.min(1));
    let gpu = &mut *gpu;
    let (Some(p), Some(h)) = (gpu.pipelines.as_mut(), gpu.history.as_ref()) else { return };
    if !h.valid {
        return;
    }
    let format = target.main_texture_format();
    let device = ctx.render_device().clone();
    if !p.present.contains_key(&(format, mode)) {
        let rp = fullscreen_pipeline(&device, &p.present_pl, &p.module, ["present", "present_copy"][mode as usize], format, "we_taa_present");
        p.present.insert((format, mode), rp);
    }
    let bg = device.create_bind_group(
        "we_taa_present_bg",
        &p.present_layout,
        &[
            BindGroupEntry { binding: 0, resource: p.uniform.as_entire_binding() },
            BindGroupEntry { binding: 3, resource: BindingResource::TextureView(&h.views[h.cur]) },
        ],
    );
    let att = target.get_unsampled_color_attachment();
    let pipe = &p.present[&(format, mode)];
    let mut pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
        label: Some("we_taa_present"),
        color_attachments: &[Some(att)],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipe);
    pass.set_bind_group(0, Some(&*bg), &[]);
    pass.draw(0..3, 0..1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jitter_is_centred_and_varied() {
        let v: Vec<Vec2> = (0..8).map(jitter_offset).collect();
        let mean = v.iter().copied().sum::<Vec2>() / 8.0;
        assert!(mean.length() < 0.1, "{mean}");
        for a in &v {
            assert!(a.x.abs() <= 0.5 && a.y.abs() <= 0.5);
        }
        let distinct = v.iter().filter(|a| v.iter().filter(|b| (**a - **b).length() < 1e-4).count() == 1).count();
        assert_eq!(distinct, 8);
    }

    #[test]
    fn wgsl_parses_and_follows_webkit_rules() {
        let m = naga::front::wgsl::parse_str(TAA_WGSL).expect("taa.wgsl parses");
        let mut val = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty());
        val.validate(&m).expect("taa.wgsl validates");
        for l in TAA_WGSL.lines() {
            let t = l.trim();
            assert!(!(t.starts_with("let ") && (t.contains("_tex;") || t.contains("_sampler;"))), "{l}");
            assert!(!t.contains("textureSample(") , "implicit-derivative sample: {l}");
        }
    }
}
