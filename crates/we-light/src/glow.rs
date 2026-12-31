//! Glow around bright light that does not blink under temporal smoothing (decision 0045).
//!
//! The picture and the settings are those of Bevy's [`Bloom`]. The difference: with temporal smoothing the camera
//! trembles by parts of a pixel, a glint thinner than a pixel is in the picture only now and then, and Bevy's glow
//! around it blinks, too wide for the smoothing to see. Here the smallest useful copy of the picture keeps a mean over
//! the frames, moved along with the camera. The facade's `we::Look` sets [`Glow`]; the shader is `glow.wgsl`.

use bevy::asset::{embedded_asset, load_embedded_asset};
use bevy::camera::Hdr;
use bevy::core_pipeline::{
    schedule::{Core3d, Core3dSystems},
    tonemapping::tonemapping,
    FullscreenShader,
};
use bevy::platform::collections::HashMap;
use bevy::post_process::bloom::{Bloom, BloomCompositeMode};
use bevy::prelude::*;
use bevy::render::{
    camera::TemporalJitter,
    render_resource::{
        binding_types::{sampler, texture_2d, texture_depth_2d, uniform_buffer},
        BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, BlendComponent, BlendFactor, BlendOperation,
        BlendState, CachedRenderPipelineId, ColorTargetState, ColorWrites, DynamicUniformBuffer, Extent3d, FilterMode,
        FragmentState, LoadOp, Operations, PipelineCache, RenderPassColorAttachment, RenderPassDescriptor,
        RenderPipelineDescriptor, Sampler, SamplerBindingType, SamplerDescriptor, ShaderStages, ShaderType,
        SpecializedRenderPipeline, SpecializedRenderPipelines, StoreOp, Texture, TextureDescriptor, TextureDimension,
        TextureFormat, TextureSampleType, TextureUsages, TextureView, TextureViewDescriptor,
    },
    renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
    sync_world::RenderEntity,
    view::{ExtractedView, Msaa, ViewDepthStencilTexture, ViewTarget},
    Extract, ExtractSchedule, Render, RenderApp, RenderStartup, RenderSystems,
};
use bevy::shader::Shader;

/// On an HDR camera: the glow, with the settings of Bevy's bloom. Use it instead of a `Bloom` component, not with it.
#[derive(Component, Clone)]
pub struct Glow(pub Bloom);

const LEVEL: TextureFormat = TextureFormat::Rg11b10Ufloat;
/// The mean is kept finer than the levels: small steps must not get lost.
const MEMORY: TextureFormat = TextureFormat::Rgba16Float;
/// Weight of the new frame in the mean: the camera's 8 positions count about evenly.
const NEW: f32 = 0.12;

#[derive(Clone, Copy, ShaderType, Default, Debug)]
struct GlowGpu {
    prev_clip_from_clip: Mat4,
    threshold: Vec4,
    viewport: Vec4,
    scale: Vec4,
}

pub struct GlowPlugin;

impl Plugin for GlowPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "glow.wgsl");
        let Some(ra) = app.get_sub_app_mut(RenderApp) else { return };
        ra.init_resource::<GlowUniforms>()
            .init_resource::<GlowViews>()
            .init_resource::<SpecializedRenderPipelines<GlowPipeline>>()
            .add_systems(RenderStartup, init)
            .add_systems(ExtractSchedule, extract)
            .add_systems(Render, prepare.in_set(RenderSystems::PrepareResources))
            .add_systems(Core3d, glow_pass.before(tonemapping).in_set(Core3dSystems::PostProcess));
    }
}

/// The glow in the render world: settings, camera's part of the target (0..1), its size in pixels.
#[derive(Component)]
struct GlowView {
    bloom: Bloom,
    viewport: Vec4,
    size: UVec2,
}

#[derive(Resource, Default)]
struct GlowUniforms(DynamicUniformBuffer<GlowGpu>);

#[derive(Resource, Default)]
struct GlowViews(HashMap<Entity, Drawn>);

struct Drawn {
    size: UVec2,
    levels: Texture,
    level: Vec<TextureView>,
    memory: Option<Memory>,
    offset: u32,
    /// first, down, up, onto the picture
    pipelines: [CachedRenderPipelineId; 4],
}

struct Memory {
    textures: [Texture; 2],
    views: [TextureView; 2],
    /// The one written this frame.
    new: usize,
    /// Last frame's camera.
    clip_from_world: Mat4,
    world_from_view: GlobalTransform,
}

// WebGPU frees a texture's memory only when it is destroyed
impl Drop for Drawn {
    fn drop(&mut self) {
        self.levels.destroy();
    }
}
impl Drop for Memory {
    fn drop(&mut self) {
        self.textures.iter().for_each(|t| t.destroy());
    }
}

#[derive(Resource)]
struct GlowPipeline {
    plain: BindGroupLayoutDescriptor,
    kept: BindGroupLayoutDescriptor,
    sampler: Sampler,
    shader: Handle<Shader>,
    fullscreen: FullscreenShader,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    First { kept: bool },
    Down,
    Up { target: TextureFormat, add: bool },
}

fn extract(mut commands: Commands, cams: Extract<Query<(RenderEntity, &Camera, Option<&Glow>, Has<Hdr>)>>, old: Query<(), With<GlowView>>) {
    for (e, cam, glow, hdr) in &cams {
        let view = glow.filter(|g| hdr && cam.is_active && g.0.intensity > 0.0).and_then(|g| {
            let (rect, target) = (cam.physical_viewport_rect()?, cam.physical_target_size()?.as_vec2());
            let size = rect.size();
            (size.min_element() > 0).then(|| GlowView {
                bloom: g.0.clone(),
                viewport: (rect.min.as_vec2() / target).extend(0.0).extend(0.0) + Vec4::new(0.0, 0.0, size.x as f32 / target.x, size.y as f32 / target.y),
                size,
            })
        });
        match view {
            Some(v) => _ = commands.entity(e).insert(v),
            None if old.contains(e) => _ = commands.entity(e).remove::<GlowView>(),
            None => {}
        }
    }
}

fn init(mut commands: Commands, assets: Res<AssetServer>, fullscreen: Res<FullscreenShader>, device: Res<RenderDevice>) {
    let color = || texture_2d(TextureSampleType::Float { filterable: true });
    let shared = || (color(), sampler(SamplerBindingType::Filtering), uniform_buffer::<GlowGpu>(true));
    let (a, b, c) = shared();
    let plain = BindGroupLayoutDescriptor::new("we_glow_layout", &BindGroupLayoutEntries::sequential(ShaderStages::FRAGMENT, (a, b, c)));
    let (a, b, c) = shared();
    let kept = BindGroupLayoutDescriptor::new(
        "we_glow_kept_layout",
        &BindGroupLayoutEntries::sequential(ShaderStages::FRAGMENT, (a, b, c, texture_depth_2d(), color())),
    );
    commands.insert_resource(GlowPipeline {
        plain,
        kept,
        sampler: device.create_sampler(&SamplerDescriptor {
            label: Some("we_glow"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..default()
        }),
        shader: load_embedded_asset!(assets.as_ref(), "glow.wgsl"),
        fullscreen: fullscreen.clone(),
    });
}

impl SpecializedRenderPipeline for GlowPipeline {
    type Key = Key;

    fn specialize(&self, key: Key) -> RenderPipelineDescriptor {
        let target = |format, blend| Some(ColorTargetState { format, blend, write_mask: ColorWrites::ALL });
        let (label, entry, targets) = match key {
            Key::First { kept: false } => ("we_glow_first", "downsample_first", vec![target(LEVEL, None)]),
            Key::First { kept: true } => ("we_glow_kept", "downsample_kept", vec![target(LEVEL, None), target(MEMORY, None)]),
            Key::Down => ("we_glow_down", "downsample", vec![target(LEVEL, None)]),
            Key::Up { target: format, add } => {
                let blend = BlendState {
                    color: BlendComponent {
                        src_factor: BlendFactor::Constant,
                        dst_factor: if add { BlendFactor::One } else { BlendFactor::OneMinusConstant },
                        operation: BlendOperation::Add,
                    },
                    alpha: BlendComponent { src_factor: BlendFactor::Zero, dst_factor: BlendFactor::One, operation: BlendOperation::Add },
                };
                ("we_glow_up", "upsample", vec![target(format, Some(blend))])
            }
        };
        RenderPipelineDescriptor {
            label: Some(label.into()),
            layout: vec![if key == (Key::First { kept: true }) { self.kept.clone() } else { self.plain.clone() }],
            vertex: self.fullscreen.to_vertex_state(),
            fragment: Some(FragmentState { shader: self.shader.clone(), entry_point: Some(entry.into()), targets, ..default() }),
            ..default()
        }
    }
}

/// Size of the first level and the number of levels, as Bevy's bloom has them.
fn levels(bloom: &Bloom, size: UVec2) -> (UVec2, u32) {
    let small = (size.as_vec2() * (bloom.max_mip_dimension as f32 / size.y as f32)).round().as_uvec2().max(UVec2::ONE);
    // not more levels than the texture can have (a very narrow target)
    (small, (bloom.max_mip_dimension.ilog2().max(2) - 1).min(small.max_element().ilog2() + 1))
}

/// Bevy's `compute_blend_factor`: how much of level `mip` is laid over the finer one.
fn weight(bloom: &Bloom, mip: u32, last: u32) -> f32 {
    let at = mip as f32 / last.max(1) as f32;
    let mut wide = (1.0 - (1.0 - at).powf(1.0 / (1.0 - bloom.low_frequency_boost_curvature))) * bloom.low_frequency_boost;
    if bloom.composite_mode == BloomCompositeMode::EnergyConserving {
        wide *= 1.0 - bloom.intensity;
    }
    (bloom.intensity + wide) * (1.0 - ((at - bloom.high_pass_frequency) / bloom.high_pass_frequency).clamp(0.0, 1.0))
}

/// A cut, not a movement: the old glow belongs to another picture.
fn jumped(was: &GlobalTransform, now: &GlobalTransform) -> bool {
    was.translation().distance(now.translation()) > 2.0 || was.forward().dot(*now.forward()) < 0.8
}

#[allow(clippy::too_many_arguments)]
fn prepare(
    views: Query<(Entity, &ExtractedView, &GlowView, &Msaa, Has<TemporalJitter>)>,
    mut drawn: ResMut<GlowViews>,
    mut uniforms: ResMut<GlowUniforms>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    pipeline: Option<Res<GlowPipeline>>,
    cache: Res<PipelineCache>,
    mut pipelines: ResMut<SpecializedRenderPipelines<GlowPipeline>>,
) {
    drawn.0.retain(|e, _| views.contains(*e));
    let Some(pipeline) = pipeline else { return };
    let Some(mut writer) = uniforms.0.get_writer(views.iter().len(), &device, &queue) else { return };
    let texture = |label, size: UVec2, mip_level_count, format| {
        device.create_texture(&TextureDescriptor {
            label: Some(label),
            size: Extent3d { width: size.x, height: size.y, depth_or_array_layers: 1 },
            mip_level_count,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
    };
    for (e, view, glow, msaa, trembles) in &views {
        let bloom = &glow.bloom;
        let (size, count) = levels(bloom, glow.size);
        let kept = trembles && *msaa == Msaa::Off;
        let clip_from_world = view.clip_from_view * view.world_from_view.to_matrix().inverse();
        let knee = bloom.prefilter.threshold * bloom.prefilter.threshold_softness.clamp(0.0, 1.0);
        let mut gpu = GlowGpu {
            prev_clip_from_clip: Mat4::IDENTITY,
            threshold: Vec4::new(bloom.prefilter.threshold, bloom.prefilter.threshold - knee, 2.0 * knee, 0.25 / (knee + 0.00001)),
            viewport: glow.viewport,
            scale: bloom.scale.extend(1.0).extend(0.0),
        };
        let mut last = drawn.0.remove(&e).filter(|d| d.size == size && d.level.len() == count as usize);
        let mut memory = last.as_mut().and_then(|d| d.memory.take()).filter(|_| kept);
        if let Some(m) = &mut memory {
            if !jumped(&m.world_from_view, &view.world_from_view) {
                gpu.prev_clip_from_clip = m.clip_from_world * clip_from_world.inverse();
                gpu.scale.z = NEW;
            }
            (m.new, m.clip_from_world, m.world_from_view) = (1 - m.new, clip_from_world, view.world_from_view);
        } else if kept {
            let textures = [(); 2].map(|_| texture("we_glow_memory", size, 1, MEMORY));
            let views = [0, 1].map(|i: usize| textures[i].create_view(&default()));
            memory = Some(Memory { textures, views, new: 0, clip_from_world, world_from_view: view.world_from_view });
        }
        let add = bloom.composite_mode == BloomCompositeMode::Additive;
        let pipelines = [Key::First { kept }, Key::Down, Key::Up { target: LEVEL, add }, Key::Up { target: view.target_format, add }]
            .map(|k| pipelines.specialize(&cache, &pipeline, k));
        let offset = writer.write(&gpu);
        let mut d = last.unwrap_or_else(|| {
            let levels = texture("we_glow", size, count, LEVEL);
            let level = (0..count)
                .map(|m| levels.create_view(&TextureViewDescriptor { base_mip_level: m, mip_level_count: Some(1), ..default() }))
                .collect();
            Drawn { size, levels, level, memory: None, offset, pipelines }
        });
        (d.memory, d.offset, d.pipelines) = (memory, offset, pipelines);
        drawn.0.insert(e, d);
    }
}

fn glow_pass(
    view: ViewQuery<(Entity, &GlowView, &ViewTarget, &ViewDepthStencilTexture, &bevy::render::camera::ExtractedCamera)>,
    drawn: Res<GlowViews>,
    pipeline: Option<Res<GlowPipeline>>,
    cache: Res<PipelineCache>,
    uniforms: Res<GlowUniforms>,
    mut ctx: RenderContext,
) {
    let (e, glow, target, depth, camera) = view.into_inner();
    let (Some(pipeline), Some(d), Some(uniform)) = (pipeline, drawn.0.get(&e), uniforms.0.binding()) else { return };
    let [Some(first), Some(down), Some(up), Some(onto)] = d.pipelines.map(|id| cache.get_render_pipeline(id)) else { return };
    let device = ctx.render_device().clone();
    let layout = cache.get_bind_group_layout(&pipeline.plain);
    let group = |input: &TextureView| device.create_bind_group("we_glow", &layout, &BindGroupEntries::sequential((input, &pipeline.sampler, uniform.clone())));
    let picture = target.main_texture_view();
    let (first_group, memory) = match &d.memory {
        Some(m) => {
            let Some(depth) = depth.attachment.depth_stencil_views().depth_only_view() else { return };
            let layout = cache.get_bind_group_layout(&pipeline.kept);
            let entries = BindGroupEntries::sequential((picture, &pipeline.sampler, uniform.clone(), depth, &m.views[1 - m.new]));
            (device.create_bind_group("we_glow_kept", &layout, &entries), Some(&m.views[m.new]))
        }
        None => (group(picture), None),
    };
    let groups: Vec<_> = d.level.iter().map(group).collect();
    let to = |view, load| Some(RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: Operations { load, store: StoreOp::Store } });
    let clear = LoadOp::Clear(Default::default());
    let last = d.level.len() - 1;

    let mut attachments = vec![to(&d.level[0], clear)];
    attachments.extend(memory.map(|m| to(m, clear)));
    let mut steps = vec![(first, first_group, attachments, None)];
    steps.extend((1..=last).map(|m| (down, groups[m - 1].clone(), vec![to(&d.level[m], clear)], None)));
    steps.extend((1..=last).rev().map(|m| (up, groups[m].clone(), vec![to(&d.level[m - 1], LoadOp::Load)], Some(m))));
    steps.push((onto, groups[0].clone(), vec![Some(target.get_unsampled_color_attachment())], Some(0)));
    let count = steps.len();
    for (i, (pipeline, group, attachments, mip)) in steps.into_iter().enumerate() {
        let mut pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
            label: Some("we_glow"),
            color_attachments: &attachments,
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_render_pipeline(pipeline);
        pass.set_bind_group(0, &group, &[d.offset]);
        if let Some(mip) = mip {
            pass.set_blend_constant(LinearRgba::gray(weight(&glow.bloom, mip as u32, last as u32)));
        }
        if let (true, Some(v)) = (i + 1 == count, camera.viewport.as_ref()) {
            pass.set_camera_viewport(v);
        }
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WE-0003: validates with no extra capabilities.
    #[test]
    fn shader_validates() {
        let src = include_str!("glow.wgsl");
        let m = naga::front::wgsl::parse_str(src).unwrap_or_else(|e| panic!("{}", e.emit_to_string(src)));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty()).validate(&m).expect("valid");
    }

    #[test]
    fn levels_fit_the_texture() {
        let b = Bloom { max_mip_dimension: 256, ..Bloom::NATURAL };
        assert_eq!(levels(&b, UVec2::new(662, 1434)), (UVec2::new(118, 256), 7));
        let (small, n) = levels(&Bloom { max_mip_dimension: 4, ..b }, UVec2::new(1, 900));
        assert!(small == UVec2::new(1, 4) && n >= 1 && n <= 3);
    }

    /// The wide levels weigh more with `low_frequency_boost`; the finest one weighs the intensity.
    #[test]
    fn weights_are_bevys() {
        let b = Bloom::NATURAL;
        assert!((weight(&b, 0, 7) - b.intensity).abs() < 1e-6);
        assert!((weight(&b, 7, 7) - (b.intensity + b.low_frequency_boost * (1.0 - b.intensity))).abs() < 1e-5);
    }

    #[test]
    fn a_cut_is_not_a_movement() {
        let at = |x: f32, yaw: f32| GlobalTransform::from(Transform::from_xyz(x, 0.0, 0.0).with_rotation(Quat::from_rotation_y(yaw)));
        assert!(!jumped(&at(0.0, 0.0), &at(0.3, 0.2)));
        assert!(jumped(&at(0.0, 0.0), &at(9.0, 0.0)) && jumped(&at(0.0, 0.0), &at(0.0, 1.5)));
    }
}
