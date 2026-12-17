//! Bilinear present of an image onto a 2D camera's target: the upscale pass of `upscale = off` and the snapshot
//! preview. One fullscreen triangle in `Core2d` after the (empty) main pass, as `taa_present` does for the TAA
//! history. It replaces a `Sprite`, which was the only use of `bevy_sprite` / `bevy_sprite_render` in the
//! engine (ADR 0029: those two crates were ~150 KB of the brotli core).
use bevy::core_pipeline::{Core2d, Core2dSystems};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, ViewQuery};
use bevy::render::sync_world::RenderEntity;
use bevy::render::texture::GpuImage;
use bevy::render::view::ViewTarget;
use bevy::render::{Extract, ExtractSchedule, RenderApp};

const BLIT_WGSL: &str = include_str!("blit.wgsl");

/// On a `Camera2d`: draw `image` over the camera's target with bilinear filtering.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct BlitPresent {
    pub image: Handle<Image>,
    /// The part of the image to show, in pixels from its top-left corner; `None` = the whole image.
    pub src: Option<UVec2>,
    /// Size on the target as a fraction of it, centred (`Vec2::ONE` fills the target).
    pub dst: Vec2,
    /// Off while something else presents on this camera (`upscale = taa`).
    pub enabled: bool,
}

impl BlitPresent {
    pub fn fill(image: Handle<Image>) -> Self {
        BlitPresent { image, src: None, dst: Vec2::ONE, enabled: true }
    }
}

pub(crate) fn build(app: &mut App) {
    let Some(ra) = app.get_sub_app_mut(RenderApp) else { return };
    ra.init_resource::<BlitGpu>()
        .add_systems(ExtractSchedule, extract_blit)
        .add_systems(Core2d, blit_present.after(Core2dSystems::MainPass).before(Core2dSystems::PostProcess));
}

fn extract_blit(mut commands: Commands, q: Extract<Query<(RenderEntity, Option<&BlitPresent>), With<Camera2d>>>) {
    for (re, b) in &q {
        let Ok(mut e) = commands.get_entity(re) else { continue };
        match b {
            Some(b) if b.enabled => e.insert(b.clone()),
            _ => e.remove::<BlitPresent>(),
        };
    }
}

struct BlitPipelines {
    layout: BindGroupLayout,
    pl: PipelineLayout,
    module: ShaderModule,
    /// by output format
    by_format: HashMap<TextureFormat, RenderPipeline>,
    linear: Sampler,
}

#[derive(Resource, Default)]
struct BlitGpu(Option<BlitPipelines>);

fn create(device: &bevy::render::renderer::RenderDevice) -> BlitPipelines {
    let module = device.wgpu_device().create_shader_module(ShaderModuleDescriptor { label: Some("we_blit"), source: ShaderSource::Wgsl(BLIT_WGSL.into()) });
    let layout = device.create_bind_group_layout(
        "we_blit_layout",
        &[
            BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Buffer { ty: BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 1,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture { sample_type: TextureSampleType::Float { filterable: true }, view_dimension: TextureViewDimension::D2, multisampled: false },
                count: None,
            },
            BindGroupLayoutEntry { binding: 2, visibility: ShaderStages::FRAGMENT, ty: BindingType::Sampler(SamplerBindingType::Filtering), count: None },
        ],
    );
    let pl = device.create_pipeline_layout(&PipelineLayoutDescriptor { label: Some("we_blit_pl"), bind_group_layouts: &[Some(&*layout)], immediate_size: 0 });
    let linear = device.create_sampler(&SamplerDescriptor { label: Some("we_blit_linear"), mag_filter: FilterMode::Linear, min_filter: FilterMode::Linear, ..default() });
    BlitPipelines { layout, pl, module, by_format: HashMap::default(), linear }
}

/// The viewport (x, y, w, h in target pixels) of a centred `dst` fraction of a `target`-sized attachment.
fn viewport(target: UVec2, dst: Vec2) -> [f32; 4] {
    let t = target.as_vec2();
    let size = (t * dst.clamp(Vec2::ZERO, Vec2::ONE)).round().max(Vec2::ONE).min(t);
    let pos = ((t - size) * 0.5).floor();
    [pos.x, pos.y, size.x, size.y]
}

fn blit_present(view: ViewQuery<(&ViewTarget, &BlitPresent)>, images: Res<RenderAssets<GpuImage>>, mut gpu: ResMut<BlitGpu>, mut ctx: RenderContext) {
    let (target, blit) = view.into_inner();
    let Some(img) = images.get(&blit.image) else { return };
    let device = ctx.render_device().clone();
    let p = gpu.0.get_or_insert_with(|| create(&device));
    let format = target.main_texture_format();
    if !p.by_format.contains_key(&format) {
        let rp = device.create_render_pipeline(&RawRenderPipelineDescriptor {
            label: Some("we_blit_present"),
            layout: Some(&p.pl),
            vertex: RawVertexState { module: &p.module, entry_point: Some("vs_blit"), compilation_options: default(), buffers: &[] },
            primitive: PrimitiveState::default(),
            depth_stencil: None,
            multisample: MultisampleState::default(),
            fragment: Some(RawFragmentState {
                module: &p.module,
                entry_point: Some("fs_blit"),
                compilation_options: default(),
                targets: &[Some(ColorTargetState { format, blend: None, write_mask: ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        });
        p.by_format.insert(format, rp);
    }
    let isize = UVec2::new(img.texture_descriptor.size.width, img.texture_descriptor.size.height).max(UVec2::ONE);
    let uv_scale = blit.src.map_or(Vec2::ONE, |s| s.min(isize).as_vec2() / isize.as_vec2());
    let mut bytes = [0u8; 16];
    bytes[0..4].copy_from_slice(&uv_scale.x.to_le_bytes());
    bytes[4..8].copy_from_slice(&uv_scale.y.to_le_bytes());
    // 16 bytes a frame: a shared buffer written through the queue would hold the last camera's value for all
    let uniform = device.create_buffer_with_data(&BufferInitDescriptor { label: Some("we_blit_uniform"), contents: &bytes, usage: BufferUsages::UNIFORM });
    let bg = device.create_bind_group(
        "we_blit_bg",
        &p.layout,
        &[
            BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
            BindGroupEntry { binding: 1, resource: BindingResource::TextureView(&img.texture_view) },
            BindGroupEntry { binding: 2, resource: BindingResource::Sampler(&p.linear) },
        ],
    );
    let tsize = UVec2::new(target.main_texture().width(), target.main_texture().height());
    let vp = viewport(tsize, blit.dst);
    let att = target.get_unsampled_color_attachment();
    let pipe = &p.by_format[&format];
    let mut pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
        label: Some("we_blit_present"),
        color_attachments: &[Some(att)],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_viewport(vp[0], vp[1], vp[2], vp[3], 0.0, 1.0);
    pass.set_pipeline(pipe);
    pass.set_bind_group(0, Some(&*bg), &[]);
    pass.draw(0..3, 0..1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewport_is_centred_and_inside_the_target() {
        assert_eq!(viewport(UVec2::new(800, 600), Vec2::ONE), [0.0, 0.0, 800.0, 600.0]);
        assert_eq!(viewport(UVec2::new(800, 600), Vec2::new(0.5, 1.0)), [200.0, 0.0, 400.0, 600.0]);
        // out-of-range fractions never leave the attachment (WebGPU validates the viewport)
        assert_eq!(viewport(UVec2::new(800, 600), Vec2::new(2.0, -1.0)), [0.0, 299.0, 800.0, 1.0]);
    }

    #[test]
    fn wgsl_parses_and_follows_webkit_rules() {
        let m = naga::front::wgsl::parse_str(BLIT_WGSL).expect("blit.wgsl parses");
        let mut val = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty());
        val.validate(&m).expect("blit.wgsl validates");
        // WE-0002: no texture/sampler handle bound to a `let`
        assert!(!BLIT_WGSL.contains("let t = src"));
    }
}
