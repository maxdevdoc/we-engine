//! Cheap volumetric fog with visible flashlight / moon shafts.
//!
//! Two fullscreen passes after the main opaque+transparent pass, before post-processing:
//! 1. **march** at `1/fog_div` resolution: per low-res texel, one view ray from the camera to the
//!    depth-buffer surface (clamped to `max_distance`), `fog_steps` samples with quadratic spacing
//!    (dense near the camera, where the beam is) and per-pixel interleaved-gradient jitter. At each
//!    sample: height fog density × 3D value noise; in-scatter from the moon (cascade shadow map, 1
//!    hardware-PCF tap) and every *volumetric* point/spot light of the froxel cluster (spot shadow
//!    map, 1 tap) with a Henyey-Greenstein phase. Output: `rgb` = in-scattered radiance, `a` =
//!    transmittance, `Rgba16Float`.
//! 2. **composite** at full resolution: joint-bilateral upsample (4 taps, weights = bilinear ×
//!    depth similarity against the full-res depth) and blend `dst = dst·T + inscatter`.
//!
//! Bevy's built-in `VolumetricFog` marches the full-resolution frame once per light with 64 steps
//! by default; this pass does ~1/16 of the pixels × ~12 steps for both lights in one loop.
//! The shadow-sampling helpers follow Bevy's `volumetric_fog.wesl` (MIT OR Apache-2.0).

use bevy::asset::{embedded_asset, load_embedded_asset};
use bevy::camera::Camera3dDepthTextureUsage;
use bevy::core_pipeline::{
    schedule::{Core3d, Core3dSystems},
    FullscreenShader,
};
use bevy::light::{FogVolume, VolumetricFog, VolumetricLight};
use bevy::pbr::{MeshPipelineViewLayoutKey, MeshPipelineViewLayouts, MeshViewBindGroup, ViewKeyCache};
use bevy::prelude::*;
use bevy::render::{
    render_resource::{
        binding_types::{texture_2d, texture_depth_2d, texture_depth_2d_multisampled, uniform_buffer},
        BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, BlendComponent, BlendFactor,
        BlendOperation, BlendState, CachedRenderPipelineId, ColorTargetState, ColorWrites, DynamicUniformBuffer,
        Extent3d, FragmentState, LoadOp, Operations, PipelineCache, RenderPassColorAttachment, RenderPassDescriptor,
        RenderPipelineDescriptor, ShaderStages, ShaderType, SpecializedRenderPipeline, SpecializedRenderPipelines,
        StoreOp, TextureDescriptor, TextureDimension, TextureFormat, TextureSampleType, TextureUsages,
    },
    renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
    sync_world::RenderEntity,
    texture::{CachedTexture, TextureCache},
    view::{ExtractedView, Msaa, ViewDepthStencilTexture, ViewTarget},
    Extract, ExtractSchedule, Render, RenderApp, RenderStartup, RenderSystems,
};
use bevy::shader::Shader;

use crate::{FogMode, LightQuality};

/// Fog look, on the camera. Which implementation runs (and its resolution/steps) comes from
/// [`LightQuality`]; this component holds the art-directed parameters shared by all modes.
#[derive(Component, Clone, Debug, Reflect)]
#[reflect(Component)]
pub struct NightFog {
    /// Scattering albedo (tints shafts and ambient in-scatter).
    pub albedo: Color,
    /// Extinction coefficient at `base_height` and below, 1/m.
    pub density: f32,
    /// Height (m) under which the fog has full density.
    pub base_height: f32,
    /// Exponential falloff above `base_height`, 1/m.
    pub height_falloff: f32,
    /// Ambient (sky) radiance scattered by the fog, in light units before exposure.
    pub ambient: Color,
    pub ambient_intensity: f32,
    /// Henyey-Greenstein g: >0 forward scattering (bright when looking into a light).
    pub anisotropy: f32,
    /// Ray-march range, m; the rest of the ray gets ambient-only analytic fog.
    pub max_distance: f32,
    /// Density modulation by 3D noise, 0..1.
    pub noise: f32,
    /// Noise drift, m/s.
    pub wind: Vec3,
    /// Multipliers for directional (moon) and local (flashlight) in-scatter.
    pub sun_scale: f32,
    pub local_scale: f32,
    /// Sample offset jitter 0..1 (1 = full step).
    pub jitter: f32,
    /// Varies the jitter pattern every frame (needs TAA or accepts shimmer). Off = stable pattern.
    pub temporal_jitter: bool,
    /// Box covered by the fog in [`FogMode::Bevy`] (Bevy's `FogVolume` transform).
    pub volume_center: Vec3,
    pub volume_size: Vec3,
    /// Ray-march resolution divisor; 0 = take `LightQuality::fog_div` (or 4 without `LightQuality`).
    pub div: u32,
    /// Ray-march steps; 0 = take `LightQuality::fog_steps` (or 12).
    pub steps: u32,
}

impl Default for NightFog {
    fn default() -> Self {
        Self {
            albedo: Color::srgb(0.8, 0.85, 0.95),
            density: 0.06,
            base_height: 0.5,
            height_falloff: 0.25,
            ambient: Color::srgb(0.25, 0.3, 0.45),
            ambient_intensity: 1.0,
            anisotropy: 0.3,
            max_distance: 60.0,
            noise: 0.6,
            wind: Vec3::new(0.4, 0.0, 0.15),
            sun_scale: 1.0,
            local_scale: 1.0,
            jitter: 1.0,
            temporal_jitter: false,
            volume_center: Vec3::new(0.0, 4.0, 0.0),
            volume_size: Vec3::new(200.0, 12.0, 200.0),
            div: 0,
            steps: 0,
        }
    }
}

/// GPU layout of the fog parameters (both passes).
#[derive(Clone, Copy, ShaderType, Default)]
struct FogGpu {
    /// rgb albedo, a density.
    albedo_density: Vec4,
    /// rgb ambient radiance (× intensity), a height falloff.
    ambient_falloff: Vec4,
    /// base height, anisotropy g, max distance, noise amount.
    params: Vec4,
    /// wind offset (xyz, already × time), jitter.
    wind_jitter: Vec4,
    /// sun scale, local scale, near plane, temporal (0/1).
    scales: Vec4,
    /// full size (xy), low size (zw).
    sizes: Vec4,
    /// steps, div, frame, 1 = lamps without shadow maps light the fog.
    steps_div: UVec4,
}

/// Render-world view component: fog enabled on this view this frame.
#[derive(Component, Clone)]
struct FogView {
    gpu: FogGpu,
    div: u32,
    steps: u32,
}

#[derive(Component)]
struct FogViewResources {
    texture: CachedTexture,
    offset: u32,
    march: CachedRenderPipelineId,
    composite: CachedRenderPipelineId,
}

#[derive(Resource, Default)]
struct FogUniforms(DynamicUniformBuffer<FogGpu>);

#[derive(Resource)]
struct FogPipeline {
    mesh_view_layouts: MeshPipelineViewLayouts,
    /// [non-ms, ms]
    march_layout: [BindGroupLayoutDescriptor; 2],
    composite_layout: [BindGroupLayoutDescriptor; 2],
    march_shader: Handle<Shader>,
    composite_shader: Handle<Shader>,
    fullscreen: FullscreenShader,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct FogPipelineKey {
    view_key: MeshPipelineViewLayoutKey,
    msaa: bool,
    composite: bool,
    target_format: TextureFormat,
}

/// The low-res fog pass alone (no `LightQuality` needed): put [`NightFog`] on a camera and set its
/// `div`/`steps`. With a `LightQuality` resource present, `LightQuality::fog` also switches modes.
pub struct NightFogPlugin;

impl Plugin for NightFogPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "fog_march.wesl");
        embedded_asset!(app, "fog_composite.wesl");
        app.register_type::<NightFog>().add_systems(PostUpdate, sync_fog_mode);
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_resource::<FogUniforms>()
            .init_resource::<SpecializedRenderPipelines<FogPipeline>>()
            .add_systems(RenderStartup, init_fog_pipeline.after(bevy::pbr::MeshPipelineSystems))
            .add_systems(ExtractSchedule, extract_fog)
            .add_systems(Render, prepare_fog.in_set(RenderSystems::PrepareResources))
            .add_systems(Core3d, fog_pass.in_set(FogPass).after(Core3dSystems::MainPass).before(Core3dSystems::EarlyPostProcess));
    }
}

/// The fog march + composite in each camera's `Core3d` schedule: passes that draw over the fogged scene
/// (weather particles) order themselves `.after(FogPass)`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FogPass;

/// Marks the `FogVolume` we spawn for [`FogMode::Bevy`].
#[derive(Component)]
struct OwnedFogVolume;

/// Main world: switch fog implementations on cameras according to [`LightQuality`].
fn sync_fog_mode(
    mut commands: Commands,
    q: Option<Res<LightQuality>>,
    mut cams: Query<(Entity, &NightFog, &mut Camera3d, Option<&VolumetricFog>)>,
    volumes: Query<Entity, With<OwnedFogVolume>>,
) {
    let mut want_volume = None;
    let mode = q.as_ref().map_or(FogMode::Cheap, |q| q.fog);
    let qsteps = q.as_ref().map_or(12, |q| q.fog_steps);
    for (e, fog, mut cam3d, vf) in &mut cams {
        // Both our pass and Bevy's read the depth buffer in a shader.
        let usage = TextureUsages::from_bits_retain(cam3d.depth_texture_usages.0);
        if !usage.contains(TextureUsages::TEXTURE_BINDING) {
            cam3d.depth_texture_usages = Camera3dDepthTextureUsage::from(usage | TextureUsages::TEXTURE_BINDING);
        }
        if q.is_none() {
            continue;
        }
        match mode {
            FogMode::Bevy => {
                let want = VolumetricFog {
                    ambient_color: fog.ambient,
                    ambient_intensity: fog.ambient_intensity * 0.02,
                    jitter: fog.jitter * 0.5,
                    step_count: qsteps,
                };
                if vf.is_none_or(|v| v.step_count != want.step_count) {
                    commands.entity(e).insert(want);
                }
                want_volume = Some(fog.clone());
            }
            _ => {
                if vf.is_some() {
                    commands.entity(e).remove::<VolumetricFog>();
                }
            }
        }
    }
    match (want_volume, volumes.iter().next()) {
        (Some(f), None) => {
            commands.spawn((
                FogVolume {
                    fog_color: f.albedo,
                    density_factor: f.density,
                    absorption: 0.2,
                    scattering: 0.8,
                    scattering_asymmetry: f.anisotropy,
                    ..default()
                },
                Transform::from_translation(f.volume_center).with_scale(f.volume_size),
                OwnedFogVolume,
            ));
        }
        (None, Some(v)) => commands.entity(v).despawn(),
        _ => {}
    }
}

fn extract_fog(
    mut commands: Commands,
    q: Extract<Option<Res<LightQuality>>>,
    time: Extract<Res<Time>>,
    cams: Extract<Query<(RenderEntity, &Camera, &NightFog, &Projection)>>,
    lamps: Extract<Query<(Option<&PointLight>, Option<&SpotLight>), With<VolumetricLight>>>,
    mut frame: Local<u32>,
) {
    *frame = frame.wrapping_add(1);
    // Bevy marks a lamp as volumetric only when it has a shadow map, too dear for a street of lamps. One
    // `VolumetricLight` on a lamp without shadows switches the beams on for all such lamps.
    let bare = lamps.iter().any(|(p, s)| p.is_some_and(|p| !p.shadow_maps_enabled) || s.is_some_and(|s| !s.shadow_maps_enabled));
    for (re, cam, fog, proj) in &cams {
        let mut ec = commands.entity(re);
        let enabled = q.as_ref().is_none_or(|q| q.fog == FogMode::Cheap);
        if !enabled || !cam.is_active {
            ec.remove::<FogView>();
            continue;
        }
        let near = match proj {
            Projection::Perspective(p) => p.near,
            _ => 0.1,
        };
        let amb = fog.ambient.to_linear();
        let alb = fog.albedo.to_linear();
        let t = time.elapsed_secs();
        let div = if fog.div > 0 { fog.div } else { q.as_ref().map_or(4, |q| q.fog_div) }.clamp(1, 8);
        let steps = if fog.steps > 0 { fog.steps } else { q.as_ref().map_or(12, |q| q.fog_steps) }.clamp(2, 128);
        let gpu = FogGpu {
            albedo_density: Vec4::new(alb.red, alb.green, alb.blue, fog.density),
            ambient_falloff: Vec4::new(
                amb.red * fog.ambient_intensity,
                amb.green * fog.ambient_intensity,
                amb.blue * fog.ambient_intensity,
                fog.height_falloff,
            ),
            params: Vec4::new(fog.base_height, fog.anisotropy, fog.max_distance, fog.noise),
            wind_jitter: (fog.wind * t).extend(fog.jitter),
            scales: Vec4::new(fog.sun_scale, fog.local_scale, near, if fog.temporal_jitter { 1.0 } else { 0.0 }),
            sizes: Vec4::ZERO,
            steps_div: UVec4::new(steps, div, *frame, bare as u32),
        };
        ec.insert(FogView { gpu, div, steps });
    }
}

fn init_fog_pipeline(
    mut commands: Commands,
    mesh_view_layouts: Res<MeshPipelineViewLayouts>,
    asset_server: Res<AssetServer>,
    fullscreen: Res<FullscreenShader>,
) {
    let depth = |ms: bool| if ms { texture_depth_2d_multisampled() } else { texture_depth_2d() };
    let march = |ms: bool| {
        BindGroupLayoutDescriptor::new(
            "we_fog_march_layout",
            &BindGroupLayoutEntries::sequential(ShaderStages::FRAGMENT, (uniform_buffer::<FogGpu>(true), depth(ms))),
        )
    };
    let composite = |ms: bool| {
        BindGroupLayoutDescriptor::new(
            "we_fog_composite_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (
                    uniform_buffer::<FogGpu>(true),
                    depth(ms),
                    texture_2d(TextureSampleType::Float { filterable: false }),
                ),
            ),
        )
    };
    commands.insert_resource(FogPipeline {
        mesh_view_layouts: mesh_view_layouts.clone(),
        march_layout: [march(false), march(true)],
        composite_layout: [composite(false), composite(true)],
        march_shader: load_embedded_asset!(asset_server.as_ref(), "fog_march.wesl"),
        composite_shader: load_embedded_asset!(asset_server.as_ref(), "fog_composite.wesl"),
        fullscreen: fullscreen.clone(),
    });
}

impl SpecializedRenderPipeline for FogPipeline {
    type Key = FogPipelineKey;

    fn specialize(&self, key: Self::Key) -> RenderPipelineDescriptor {
        let mut defs = vec!["SHADOW_FILTER_METHOD_HARDWARE_2X2".into()];
        if key.msaa {
            defs.push("MULTISAMPLED".into());
        }
        let ms = key.msaa as usize;
        if key.composite {
            RenderPipelineDescriptor {
                label: Some("we_fog_composite".into()),
                layout: vec![self.composite_layout[ms].clone()],
                vertex: self.fullscreen.to_vertex_state(),
                fragment: Some(FragmentState {
                    shader: self.composite_shader.clone(),
                    shader_defs: defs,
                    targets: vec![Some(ColorTargetState {
                        format: key.target_format,
                        // dst = inscatter + dst * transmittance
                        blend: Some(BlendState {
                            color: BlendComponent {
                                src_factor: BlendFactor::One,
                                dst_factor: BlendFactor::SrcAlpha,
                                operation: BlendOperation::Add,
                            },
                            alpha: BlendComponent {
                                src_factor: BlendFactor::Zero,
                                dst_factor: BlendFactor::One,
                                operation: BlendOperation::Add,
                            },
                        }),
                        write_mask: ColorWrites::ALL,
                    })],
                    ..default()
                }),
                ..default()
            }
        } else {
            let view_layout = self.mesh_view_layouts.get_view_layout(key.view_key);
            RenderPipelineDescriptor {
                label: Some("we_fog_march".into()),
                layout: vec![view_layout.main_layout, self.march_layout[ms].clone()],
                vertex: self.fullscreen.to_vertex_state(),
                fragment: Some(FragmentState {
                    shader: self.march_shader.clone(),
                    shader_defs: defs,
                    targets: vec![Some(ColorTargetState {
                        format: TextureFormat::Rgba16Float,
                        blend: None,
                        write_mask: ColorWrites::ALL,
                    })],
                    ..default()
                }),
                ..default()
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn prepare_fog(
    mut commands: Commands,
    views: Query<(Entity, &ExtractedView, &FogView, &Msaa)>,
    mut uniforms: ResMut<FogUniforms>,
    mut texture_cache: ResMut<TextureCache>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    pipeline: Option<Res<FogPipeline>>,
    cache: Res<PipelineCache>,
    mut pipelines: ResMut<SpecializedRenderPipelines<FogPipeline>>,
    view_key_cache: Res<ViewKeyCache>,
) {
    let Some(pipeline) = pipeline else { return };
    let Some(mut writer) = uniforms.0.get_writer(views.iter().len(), &device, &queue) else {
        return;
    };
    for (e, view, fv, msaa) in &views {
        let Some(mesh_key) = view_key_cache.get(&view.retained_view_entity) else {
            continue;
        };
        let full = UVec2::new(view.viewport.z.max(1), view.viewport.w.max(1));
        let low = UVec2::new(full.x.div_ceil(fv.div), full.y.div_ceil(fv.div));
        let texture = texture_cache.get(
            &device,
            TextureDescriptor {
                label: Some("we_fog_lowres"),
                size: Extent3d { width: low.x, height: low.y, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::Rgba16Float,
                usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
        );
        let mut gpu = fv.gpu;
        gpu.sizes = Vec4::new(full.x as f32, full.y as f32, low.x as f32, low.y as f32);
        gpu.steps_div.x = fv.steps;
        let offset = writer.write(&gpu);
        let ms = *msaa != Msaa::Off;
        let base = FogPipelineKey {
            view_key: (*mesh_key).into(),
            msaa: ms,
            composite: false,
            target_format: view.target_format,
        };
        let march = pipelines.specialize(&cache, &pipeline, base.clone());
        let composite = pipelines.specialize(&cache, &pipeline, FogPipelineKey { composite: true, ..base });
        commands.entity(e).insert(FogViewResources { texture, offset, march, composite });
    }
}

fn fog_pass(
    view: ViewQuery<(&ViewTarget, &ViewDepthStencilTexture, &FogViewResources, &MeshViewBindGroup, &Msaa), With<FogView>>,
    pipeline: Option<Res<FogPipeline>>,
    cache: Res<PipelineCache>,
    uniforms: Res<FogUniforms>,
    mut ctx: RenderContext,
) {
    let Some(pipeline) = pipeline else { return };
    let (target, depth, res, mesh_view, msaa) = view.into_inner();
    let (Some(march), Some(composite), Some(binding)) = (
        cache.get_render_pipeline(res.march),
        cache.get_render_pipeline(res.composite),
        uniforms.0.binding(),
    ) else {
        return;
    };
    let Some(depth_view) = depth.attachment.depth_stencil_views().depth_only_view() else {
        return;
    };
    let ms = (*msaa != Msaa::Off) as usize;
    let device = ctx.render_device().clone();
    let march_bg = device.create_bind_group(
        "we_fog_march_bg",
        &cache.get_bind_group_layout(&pipeline.march_layout[ms]),
        &BindGroupEntries::sequential((binding.clone(), depth_view)),
    );
    let comp_bg = device.create_bind_group(
        "we_fog_composite_bg",
        &cache.get_bind_group_layout(&pipeline.composite_layout[ms]),
        &BindGroupEntries::sequential((binding.clone(), depth_view, &res.texture.default_view)),
    );
    let enc = ctx.command_encoder();
    enc.push_debug_group("we_fog");
    {
        let mut pass = enc.begin_render_pass(&RenderPassDescriptor {
            label: Some("we_fog_march"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &res.texture.default_view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations { load: LoadOp::Clear(Default::default()), store: StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(march);
        pass.set_bind_group(0, &mesh_view.main, &mesh_view.main_offsets);
        pass.set_bind_group(1, &march_bg, &[res.offset]);
        pass.draw(0..3, 0..1);
    }
    {
        let mut pass = enc.begin_render_pass(&RenderPassDescriptor {
            label: Some("we_fog_composite"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: target.main_texture_view(),
                depth_slice: None,
                resolve_target: None,
                ops: Operations { load: LoadOp::Load, store: StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(composite);
        pass.set_bind_group(0, &comp_bg, &[res.offset]);
        pass.draw(0..3, 0..1);
    }
    enc.pop_debug_group();
}
