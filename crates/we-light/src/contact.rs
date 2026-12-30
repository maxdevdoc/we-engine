//! Contact shading: corners, gaps between things and the ground under them are darker (decision 0044).
//!
//! Screen-space ambient occlusion made for a phone: it reads the depth the main pass wrote anyway (no prepass, no
//! second pass over the geometry), works at half size, and is multiplied into the picture between the opaque and the
//! transparent things, so glass, water, fog and glow stay clean. Whatever moves is shaded too.
//! The facade's `we::Look` sets it (`contact`, `contact_radius`); the shader is `contact.wesl`.

use bevy::asset::{embedded_asset, load_embedded_asset};
use bevy::camera::Camera3dDepthTextureUsage;
use bevy::core_pipeline::{
    core_3d::{main_opaque_pass_3d, main_transparent_pass_3d},
    schedule::{Core3d, Core3dSystems},
    FullscreenShader,
};
use bevy::prelude::*;
use bevy::render::{
    render_resource::{
        binding_types::{sampler, texture_2d, texture_depth_2d, texture_depth_2d_multisampled, uniform_buffer},
        BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, BlendComponent, BlendFactor, BlendOperation,
        BlendState, CachedRenderPipelineId, ColorTargetState, ColorWrites, DynamicUniformBuffer, Extent3d, FragmentState,
        LoadOp, MultisampleState, Operations, PipelineCache, RenderPassColorAttachment, RenderPassDescriptor,
        RenderPipelineDescriptor, Sampler, SamplerBindingType, SamplerDescriptor, FilterMode, ShaderStages, ShaderType, SpecializedRenderPipeline, SpecializedRenderPipelines, StoreOp,
        TextureDescriptor, TextureDimension, TextureFormat, TextureSampleType, TextureUsages,
    },
    renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
    sync_world::RenderEntity,
    texture::{CachedTexture, TextureCache},
    view::{ExtractedView, Msaa, ViewDepthStencilTexture, ViewTarget},
    Extract, ExtractSchedule, Render, RenderApp, RenderStartup, RenderSystems,
};
use bevy::shader::Shader;

/// On a perspective camera: how dark gaps and corners get. `strength` or `samples` 0 costs nothing.
#[derive(Component, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Component)]
pub struct ContactShade {
    /// 0 = off, 1 = as the shape asks for, 2 = heavy.
    pub strength: f32,
    /// How far things darken each other, metres: about half the size of the things that touch.
    pub radius: f32,
    /// Depth reads per half-size pixel: 6 on a phone, 12 on a desktop.
    pub samples: u32,
    /// Light of the picture (before exposure) that counts as sunlit: such places are darkened much less.
    pub lit: f32,
}

impl Default for ContactShade {
    fn default() -> Self {
        ContactShade { strength: 1.0, radius: 0.5, samples: 8, lit: 1.0 }
    }
}

/// Farther than this many metres nothing is shaded.
const END: f32 = 80.0;
const SHADE: TextureFormat = TextureFormat::Rg16Float;

#[derive(Clone, Copy, ShaderType, Default, PartialEq, Debug)]
struct ContactGpu {
    look: Vec4,
    lens: Vec4,
    sizes: Vec4,
}

impl ContactShade {
    /// None: nothing to draw (switched off, or a camera without perspective).
    fn gpu(&self, clip_from_view: Mat4, near: f32, size: UVec2) -> Option<ContactGpu> {
        let on = self.strength > 0.0 && self.samples > 0 && self.radius > 0.0 && clip_from_view.w_axis.w == 0.0;
        on.then(|| {
            let half = half(size);
            ContactGpu {
                look: Vec4::new(self.strength.min(4.0), self.radius, near, self.samples.min(32) as f32),
                lens: Vec4::new(1.0 / clip_from_view.x_axis.x, 1.0 / clip_from_view.y_axis.y, END, self.lit.max(1e-4)),
                sizes: Vec4::new(size.x as f32, size.y as f32, half.x as f32, half.y as f32),
            }
        })
    }
}

fn half(size: UVec2) -> UVec2 {
    UVec2::new(size.x.div_ceil(2), size.y.div_ceil(2))
}

pub struct ContactPlugin;

/// The three passes in each camera's `Core3d` schedule, between the opaque and the transparent things. A pass of your
/// own that draws opaque things must come before it.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ContactPass;

impl Plugin for ContactPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "contact.wesl");
        app.register_type::<ContactShade>().add_systems(PostUpdate, depth_readable);
        let Some(ra) = app.get_sub_app_mut(RenderApp) else { return };
        ra.init_resource::<ContactUniforms>()
            .init_resource::<SpecializedRenderPipelines<ContactPipeline>>()
            .add_systems(RenderStartup, init)
            .add_systems(ExtractSchedule, extract)
            .add_systems(Render, prepare.in_set(RenderSystems::PrepareResources))
            .add_systems(
                Core3d,
                contact_pass
                    .in_set(ContactPass)
                    .in_set(Core3dSystems::MainPass)
                    .after(main_opaque_pass_3d)
                    .before(main_transparent_pass_3d),
            );
    }
}

fn depth_readable(mut cams: Query<&mut Camera3d, With<ContactShade>>) {
    for mut cam in &mut cams {
        let usage = TextureUsages::from_bits_retain(cam.depth_texture_usages.0);
        if !usage.contains(TextureUsages::TEXTURE_BINDING) {
            cam.depth_texture_usages = Camera3dDepthTextureUsage::from(usage | TextureUsages::TEXTURE_BINDING);
        }
    }
}

#[derive(Component)]
struct ContactView {
    shade: ContactShade,
    near: f32,
}

#[derive(Component)]
struct ContactViewResources {
    shade: CachedTexture,
    soft: CachedTexture,
    offset: u32,
    pipelines: [CachedRenderPipelineId; 3],
}

#[derive(Resource, Default)]
struct ContactUniforms(DynamicUniformBuffer<ContactGpu>);

#[derive(Resource)]
struct ContactPipeline {
    /// [one sample, multisampled]
    layout: [BindGroupLayoutDescriptor; 2],
    shader: Handle<Shader>,
    fullscreen: FullscreenShader,
    sampler: Sampler,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    stage: Stage,
    samples: u32,
    target: TextureFormat,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Stage {
    Shade,
    Soften,
    Lay,
}

fn extract(mut commands: Commands, cams: Extract<Query<(RenderEntity, &Camera, &Projection, Option<&ContactShade>)>>, old: Query<(), With<ContactView>>) {
    for (e, cam, projection, shade) in &cams {
        match (shade, projection) {
            (Some(s), Projection::Perspective(p)) if cam.is_active => {
                commands.entity(e).insert(ContactView { shade: *s, near: p.near });
            }
            _ if old.contains(e) => {
                commands.entity(e).remove::<(ContactView, ContactViewResources)>();
            }
            _ => {}
        }
    }
}

fn init(mut commands: Commands, assets: Res<AssetServer>, fullscreen: Res<FullscreenShader>, device: Res<RenderDevice>) {
    let layout = [false, true].map(|ms| {
        let depth = if ms { texture_depth_2d_multisampled() } else { texture_depth_2d() };
        BindGroupLayoutDescriptor::new(
            "we_contact_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (uniform_buffer::<ContactGpu>(true), depth, texture_2d(TextureSampleType::Float { filterable: true }), sampler(SamplerBindingType::Filtering)),
            ),
        )
    });
    commands.insert_resource(ContactPipeline {
        layout,
        shader: load_embedded_asset!(assets.as_ref(), "contact.wesl"),
        fullscreen: fullscreen.clone(),
        sampler: device.create_sampler(&SamplerDescriptor {
            label: Some("we_contact"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..default()
        }),
    });
}

impl SpecializedRenderPipeline for ContactPipeline {
    type Key = Key;

    fn specialize(&self, key: Key) -> RenderPipelineDescriptor {
        let ms = key.samples > 1;
        let (label, entry) = match key.stage {
            Stage::Shade => ("we_contact_shade", "shade"),
            Stage::Soften => ("we_contact_soften", "soften"),
            Stage::Lay => ("we_contact_lay", "lay"),
        };
        let lay = key.stage == Stage::Lay;
        // picture = picture * shade; alpha is the upscaler's reactive mask: untouched
        let multiply = BlendState {
            color: BlendComponent { src_factor: BlendFactor::Zero, dst_factor: BlendFactor::Src, operation: BlendOperation::Add },
            alpha: BlendComponent { src_factor: BlendFactor::Zero, dst_factor: BlendFactor::One, operation: BlendOperation::Add },
        };
        RenderPipelineDescriptor {
            label: Some(label.into()),
            layout: vec![self.layout[ms as usize].clone()],
            vertex: self.fullscreen.to_vertex_state(),
            fragment: Some(FragmentState {
                shader: self.shader.clone(),
                shader_defs: if ms { vec!["MULTISAMPLED".into()] } else { vec![] },
                entry_point: Some(entry.into()),
                targets: vec![Some(ColorTargetState {
                    format: if lay { key.target } else { SHADE },
                    blend: lay.then_some(multiply),
                    write_mask: ColorWrites::ALL,
                })],
                ..default()
            }),
            multisample: MultisampleState { count: if lay { key.samples } else { 1 }, ..default() },
            ..default()
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn prepare(
    mut commands: Commands,
    views: Query<(Entity, &ExtractedView, &ContactView, &Msaa)>,
    mut uniforms: ResMut<ContactUniforms>,
    mut textures: ResMut<TextureCache>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    pipeline: Option<Res<ContactPipeline>>,
    cache: Res<PipelineCache>,
    mut pipelines: ResMut<SpecializedRenderPipelines<ContactPipeline>>,
) {
    let Some(pipeline) = pipeline else { return };
    let Some(mut writer) = uniforms.0.get_writer(views.iter().len(), &device, &queue) else { return };
    for (e, view, contact, msaa) in &views {
        let size = UVec2::new(view.viewport.z.max(1), view.viewport.w.max(1));
        let Some(gpu) = contact.shade.gpu(view.clip_from_view, contact.near, size) else {
            commands.entity(e).remove::<ContactViewResources>();
            continue;
        };
        let small = half(size);
        let mut texture = |label| {
            textures.get(
                &device,
                TextureDescriptor {
                    label: Some(label),
                    size: Extent3d { width: small.x, height: small.y, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format: SHADE,
                    usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
            )
        };
        let (shade, soft) = (texture("we_contact_shade"), texture("we_contact_soft"));
        let offset = writer.write(&gpu);
        let pipelines = [Stage::Shade, Stage::Soften, Stage::Lay]
            .map(|stage| pipelines.specialize(&cache, &pipeline, Key { stage, samples: msaa.samples(), target: view.target_format }));
        commands.entity(e).insert(ContactViewResources { shade, soft, offset, pipelines });
    }
}

fn contact_pass(
    view: ViewQuery<(&ViewTarget, &ViewDepthStencilTexture, &ContactViewResources, &Msaa)>,
    pipeline: Option<Res<ContactPipeline>>,
    cache: Res<PipelineCache>,
    uniforms: Res<ContactUniforms>,
    mut ctx: RenderContext,
) {
    let Some(pipeline) = pipeline else { return };
    let (target, depth, res, msaa) = view.into_inner();
    let [Some(shade), Some(soften), Some(lay)] = res.pipelines.map(|id| cache.get_render_pipeline(id)) else { return };
    let (Some(uniform), Some(depth)) = (uniforms.0.binding(), depth.attachment.depth_stencil_views().depth_only_view()) else { return };
    let layout = cache.get_bind_group_layout(&pipeline.layout[(*msaa != Msaa::Off) as usize]);
    let device = ctx.render_device().clone();
    let group = |input| device.create_bind_group("we_contact", &layout, &BindGroupEntries::sequential((uniform.clone(), depth, input, &pipeline.sampler)));
    let groups = [group(target.main_texture_view()), group(&res.shade.default_view), group(&res.soft.default_view)];
    let small = |view| RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: Operations { load: LoadOp::Clear(Default::default()), store: StoreOp::Store },
    };
    let steps = [
        ("we_contact_shade", shade, small(&res.shade.default_view)),
        ("we_contact_soften", soften, small(&res.soft.default_view)),
        ("we_contact_lay", lay, target.get_color_attachment()),
    ];
    for ((label, pipeline, attachment), group) in steps.into_iter().zip(&groups) {
        let mut pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(attachment)],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_render_pipeline(pipeline);
        pass.set_bind_group(0, group, &[res.offset]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::camera::CameraProjection;

    /// The source with its one `@if / @else` pair resolved (both arms are a single line).
    fn source(ms: bool) -> String {
        let mut out = String::new();
        let mut take = None;
        for line in include_str!("contact.wesl").lines() {
            match line.trim() {
                "@if(MULTISAMPLED)" => take = Some(ms),
                "@else" => take = Some(!ms),
                _ => {
                    if take.take() != Some(false) {
                        out += line;
                    }
                }
            }
            out.push('\n');
        }
        out
    }

    /// WE-0003: both variants validate with no extra capabilities (multisampled depth is core WebGPU).
    #[test]
    fn shaders_validate() {
        for ms in [false, true] {
            let src = source(ms);
            assert_eq!(src.contains("texture_depth_multisampled_2d"), ms);
            let m = naga::front::wgsl::parse_str(&src).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty()).validate(&m).expect("valid");
        }
    }

    #[test]
    fn off_costs_nothing() {
        let p = PerspectiveProjection::default().get_clip_from_view();
        let size = UVec2::new(555, 1005);
        let on = ContactShade::default();
        assert!(on.gpu(p, 0.1, size).is_some());
        assert!(ContactShade { strength: 0.0, ..on }.gpu(p, 0.1, size).is_none());
        assert!(ContactShade { samples: 0, ..on }.gpu(p, 0.1, size).is_none());
        assert!(on.gpu(OrthographicProjection::default_3d().get_clip_from_view(), 0.1, size).is_none());
    }

    #[test]
    fn an_odd_picture_keeps_its_last_column() {
        assert_eq!(half(UVec2::new(555, 1005)), UVec2::new(278, 503));
    }
}
