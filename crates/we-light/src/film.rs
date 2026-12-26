//! The film pass: tone curve, colour grade, vignette, grain and bars in one full-screen pass (decision 0038).
//!
//! [`Film`] on an HDR camera with `Tonemapping::None` takes the place of Bevy's tonemapping pass (which fetches a 3D
//! LUT: the second most expensive pipeline of a cold start on a phone, ADR 0030). The facade's `we::Look` sets all
//! of it, together with the bloom. Runs before the temporal upscaler, like the tonemapping did.

use bevy::core_pipeline::{
    schedule::{Core3d, Core3dSystems},
    tonemapping::tonemapping,
    FullscreenShader,
};
use bevy::asset::{embedded_asset, load_embedded_asset};
use bevy::prelude::*;
use bevy::render::{
    camera::TemporalJitter,
    render_resource::{
        binding_types::{texture_2d, uniform_buffer},
        BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, CachedRenderPipelineId, ColorTargetState,
        ColorWrites, DynamicUniformBuffer, FragmentState, Operations, PipelineCache, RenderPassColorAttachment,
        RenderPassDescriptor, RenderPipelineDescriptor, ShaderStages, ShaderType, TextureFormat, TextureSampleType,
    },
    renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
    sync_world::RenderEntity,
    view::ViewTarget,
    Extract, ExtractSchedule, Render, RenderApp, RenderStartup, RenderSystems,
};

/// How the camera's light becomes a picture. Every field is a uniform: animate it freely.
#[derive(Component, Clone, Debug, PartialEq, Reflect)]
#[reflect(Component)]
pub struct Film {
    /// Exposure change, stops.
    pub exposure: f32,
    /// 1 = the plain AgX curve (soft); 1.3 = punchy.
    pub contrast: f32,
    pub saturation: f32,
    /// White balance: −1 cold … 1 warm.
    pub warmth: f32,
    /// Hue pushed into the shadows / the highlights (only the hue counts) and how much of it, 0..1.
    pub shadows: Color,
    pub highlights: Color,
    pub tint: f32,
    /// Darker corners, 0..1.
    pub vignette: f32,
    /// Film grain, 0..1 (off under the temporal upscaler, which would smear it).
    pub grain: f32,
    /// Black bars: the picture's width : height (2.39 = CinemaScope); 0 = none.
    pub bars: f32,
}

impl Default for Film {
    fn default() -> Self {
        Film {
            exposure: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            warmth: 0.0,
            shadows: Color::WHITE,
            highlights: Color::WHITE,
            tint: 0.0,
            vignette: 0.0,
            grain: 0.0,
            bars: 0.0,
        }
    }
}

#[derive(Clone, Copy, ShaderType, Default, PartialEq, Debug)]
struct FilmGpu {
    gain: Vec4,
    shadows: Vec4,
    highlights: Vec4,
    misc: Vec4,
}

/// The hue of a colour as an offset around grey: no change of brightness.
fn hue_offset(c: Color, amount: f32) -> Vec3 {
    let c = c.to_srgba().to_vec3();
    (c - Vec3::splat(c.dot(Vec3::new(0.2126, 0.7152, 0.0722)))) * amount * 0.3
}

impl Film {
    fn gpu(&self, size: UVec2, seed: f32, grain: bool) -> FilmGpu {
        let w = self.warmth.clamp(-1.0, 1.0);
        let balance = Vec3::new(1.0 + 0.28 * w, 1.0 + 0.03 * w, 1.0 - 0.28 * w);
        let gain = balance * self.exposure.exp2();
        let half = if self.bars > 0.0 { size.x as f32 / size.y.max(1) as f32 / self.bars } else { 1.0 };
        FilmGpu {
            gain: gain.extend(self.contrast.clamp(0.2, 4.0)),
            shadows: hue_offset(self.shadows, self.tint).extend(self.saturation.max(0.0)),
            highlights: hue_offset(self.highlights, self.tint).extend(self.vignette.clamp(0.0, 1.0)),
            misc: Vec4::new(if grain { self.grain * 0.12 } else { 0.0 }, half.min(1.0), seed, 0.0),
        }
    }
}

pub struct FilmPlugin;

impl Plugin for FilmPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "film.wgsl");
        app.register_type::<Film>();
        let Some(ra) = app.get_sub_app_mut(RenderApp) else { return };
        ra.init_resource::<FilmUniforms>()
            .add_systems(RenderStartup, init)
            .add_systems(ExtractSchedule, extract)
            .add_systems(Render, prepare.in_set(RenderSystems::PrepareResources))
            .add_systems(Core3d, film_pass.in_set(Core3dSystems::PostProcess).after(tonemapping));
    }
}

#[derive(Component)]
struct FilmView(FilmGpu);

#[derive(Component)]
struct FilmOffset(u32);

#[derive(Resource, Default)]
struct FilmUniforms(DynamicUniformBuffer<FilmGpu>);

#[derive(Resource)]
struct FilmPipeline {
    layout: BindGroupLayoutDescriptor,
    descriptor: RenderPipelineDescriptor,
    /// Queued with the first film camera: a game without a look compiles nothing.
    id: Option<CachedRenderPipelineId>,
}

fn extract(
    mut commands: Commands,
    time: Extract<Res<Time>>,
    cams: Extract<Query<(RenderEntity, &Camera, Option<&Film>, Has<TemporalJitter>)>>,
    old: Query<(), With<FilmView>>,
) {
    for (e, cam, film, jitter) in &cams {
        match (film, cam.physical_target_size()) {
            (Some(f), Some(size)) if cam.is_active => {
                // a new grain 24 times a second, as film does
                let seed = (time.elapsed_secs_wrapped() * 24.0).floor() % 97.0;
                commands.entity(e).insert(FilmView(f.gpu(size, seed, !jitter)));
            }
            _ if old.contains(e) => {
                commands.entity(e).remove::<FilmView>();
            }
            _ => {}
        }
    }
}

fn init(mut commands: Commands, assets: Res<AssetServer>, fullscreen: Res<FullscreenShader>) {
    let layout = BindGroupLayoutDescriptor::new(
        "we_film_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (uniform_buffer::<FilmGpu>(true), texture_2d(TextureSampleType::Float { filterable: false })),
        ),
    );
    let descriptor = RenderPipelineDescriptor {
        label: Some("we_film".into()),
        layout: vec![layout.clone()],
        vertex: fullscreen.to_vertex_state(),
        fragment: Some(FragmentState {
            shader: load_embedded_asset!(assets.as_ref(), "film.wgsl"),
            targets: vec![Some(ColorTargetState { format: TextureFormat::Rgba16Float, blend: None, write_mask: ColorWrites::ALL })],
            ..default()
        }),
        ..default()
    };
    commands.insert_resource(FilmPipeline { layout, descriptor, id: None });
}

fn prepare(
    mut commands: Commands,
    views: Query<(Entity, &FilmView)>,
    mut uniforms: ResMut<FilmUniforms>,
    pipeline: Option<ResMut<FilmPipeline>>,
    cache: Res<PipelineCache>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
) {
    let Some(mut pipeline) = pipeline else { return };
    if views.is_empty() {
        return;
    }
    if pipeline.id.is_none() {
        let d = pipeline.descriptor.clone();
        pipeline.id = Some(cache.queue_render_pipeline(d));
    }
    let Some(mut w) = uniforms.0.get_writer(views.iter().len(), &device, &queue) else { return };
    for (e, v) in &views {
        commands.entity(e).insert(FilmOffset(w.write(&v.0)));
    }
}

fn film_pass(
    view: ViewQuery<(&ViewTarget, &FilmView, &FilmOffset)>,
    pipeline: Option<Res<FilmPipeline>>,
    cache: Res<PipelineCache>,
    uniforms: Res<FilmUniforms>,
    mut ctx: RenderContext,
) {
    let (target, _, offset) = view.into_inner();
    // an LDR camera has nothing to develop (its meshes tonemapped themselves)
    if target.main_texture_format() != TextureFormat::Rgba16Float {
        return;
    }
    let Some(p) = pipeline else { return };
    let (Some(rp), Some(buffer)) = (p.id.and_then(|id| cache.get_render_pipeline(id)), uniforms.0.binding()) else { return };
    let post = target.post_process_write();
    let group = ctx.render_device().create_bind_group(
        "we_film",
        &cache.get_bind_group_layout(&p.layout),
        &BindGroupEntries::sequential((buffer, post.source)),
    );
    let mut pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
        label: Some("we_film"),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: post.destination,
            depth_slice: None,
            resolve_target: None,
            ops: Operations::default(),
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_render_pipeline(rp);
    pass.set_bind_group(0, &group, &[offset.0]);
    pass.draw(0..3, 0..1);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WE-0003: the WGSL validates with no extra capabilities.
    #[test]
    fn shader_validates() {
        let m = naga::front::wgsl::parse_str(include_str!("film.wgsl")).unwrap_or_else(|e| panic!("{}", e.emit_to_string(include_str!("film.wgsl"))));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty()).validate(&m).expect("valid");
    }

    #[test]
    fn neutral_film_changes_nothing_but_the_curve() {
        let g = Film::default().gpu(UVec2::new(1600, 900), 0.0, true);
        assert_eq!(g, FilmGpu { gain: Vec4::ONE, shadows: Vec4::W, highlights: Vec4::ZERO, misc: Vec4::new(0.0, 1.0, 0.0, 0.0) });
    }

    #[test]
    fn bars_only_cut_a_picture_that_is_too_tall() {
        let f = Film { bars: 2.0, ..default() };
        assert_eq!(f.gpu(UVec2::new(1000, 1000), 0.0, true).misc.y, 0.5);
        assert_eq!(f.gpu(UVec2::new(3000, 1000), 0.0, true).misc.y, 1.0);
    }

    #[test]
    fn a_tint_keeps_the_brightness() {
        let t = hue_offset(Color::srgb(0.1, 0.5, 0.9), 1.0);
        assert!(t.dot(Vec3::new(0.2126, 0.7152, 0.0722)).abs() < 1e-6 && t.z > 0.0 && t.x < 0.0);
    }
}
