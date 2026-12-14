//! Lake surface for mobile.
//!
//! `WaterMaterial` = `StandardMaterial` (dark, glossy) + a fragment extension that perturbs the normal
//! with procedural ripples (no textures), runs Bevy's PBR lighting (so the flashlight and moon give
//! moving highlights) and adds a Fresnel-weighted reflection:
//! * [`WaterMode::Flat`]: nothing extra;
//! * [`WaterMode::Sky`]: analytic night sky gradient + moon disc (pure ALU, no extra pass);
//! * [`WaterMode::Planar`]: a second camera mirrored across the water plane with an oblique near
//!   plane (Bevy 0.20 `PerspectiveProjection::near_clip_plane`), rendering at `1/water_div` resolution
//!   into an `Rgba16Float` image sampled in screen space with ripple distortion.
//!
//! Cost of planar = one more scene render at reduced resolution (draw calls are not reduced; use
//! [`ReflectionLayers`] / `RenderLayers` to drop small objects). Bevy builds moon cascades per camera, which
//! made the mirror camera re-render all shadow maps (the bulk of the cost, docs/decisions/0016-water-cost.md);
//! with `LightQuality::water_shared_shadows` (default) the reflection camera carries [`SharedShadowMaps`]: its
//! cascade matrices are the player camera's and its own shadow passes are dropped, so it samples the maps
//! the player camera rendered (one frame old: the reflection renders first).

use bevy::asset::embedded_asset;
use bevy::camera::{visibility::RenderLayers, Exposure, RenderTarget};
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, ShaderType, TextureFormat, TextureUsages};
use bevy::render::extract_component::{ExtractComponent, ExtractComponentPlugin};
use bevy::render::view::Tonemapping;
use bevy::render::{Render, RenderApp, RenderSystems};
use bevy::shader::ShaderRef;

use crate::{LightQuality, WaterMode};

pub type WaterMaterial = ExtendedMaterial<StandardMaterial, WaterExt>;

/// Shader parameters of the water.
#[derive(Clone, Copy, Debug, ShaderType, Reflect)]
pub struct WaterParams {
    /// x: ripple scale (1/m), y: normal strength, z: speed, w: reflection distortion (uv units).
    pub ripple: Vec4,
    /// Sky colour at zenith (rgb, linear) and w: intensity.
    pub sky_zenith: Vec4,
    /// Sky colour at horizon (rgb) and w: reflection strength multiplier.
    pub sky_horizon: Vec4,
    /// Direction *to* the moon (xyz) and w: cos of the disc radius.
    pub moon: Vec4,
    /// Moon colour (rgb) × intensity (w).
    pub moon_color: Vec4,
    /// x: mode (0 flat, 1 sky, 2 planar).
    pub mode: UVec4,
}

impl Default for WaterParams {
    fn default() -> Self {
        Self {
            ripple: Vec4::new(0.9, 0.18, 0.6, 0.03),
            sky_zenith: Vec4::new(0.004, 0.006, 0.014, 1.0),
            sky_horizon: Vec4::new(0.012, 0.016, 0.03, 1.0),
            moon: Vec3::new(0.3, 0.5, -0.8).normalize().extend(0.9995),
            moon_color: Vec4::new(1.0, 0.97, 0.9, 4.0),
            mode: UVec4::new(2, 0, 0, 0),
        }
    }
}

#[derive(Asset, AsBindGroup, Reflect, Clone, Debug)]
pub struct WaterExt {
    #[uniform(100)]
    pub params: WaterParams,
    #[texture(101)]
    #[sampler(102)]
    pub reflection: Option<Handle<Image>>,
}

impl MaterialExtension for WaterExt {
    fn fragment_shader() -> ShaderRef {
        "embedded://we_light/water.wesl".into()
    }
}

/// Marks a water surface mesh (horizontal plane at `height` in world space).
#[derive(Component, Clone, Debug, Reflect)]
pub struct Water {
    pub height: f32,
}

/// Marks the camera the reflection follows (the player camera).
#[derive(Component, Default)]
pub struct ReflectedCamera;

/// Render layers the reflection camera sees (default: layer 0 only). Put grass/small props on
/// another layer to keep them out of the reflection pass.
#[derive(Resource, Clone)]
pub struct ReflectionLayers(pub RenderLayers);

impl Default for ReflectionLayers {
    fn default() -> Self {
        Self(RenderLayers::layer(0))
    }
}

/// The water's mirrored camera (spawned by [`WaterPlugin`]).
#[derive(Component)]
pub struct ReflectionCamera;

/// On a camera: render no moon shadow maps of its own; sample the ones the [`ReflectedCamera`] rendered
/// (same cascade matrices). The maps live in one texture that Bevy reuses every frame, so a camera ordered
/// before the player camera sees the previous frame's maps.
#[derive(Component, Clone, Copy, Default, ExtractComponent)]
#[extract_app(RenderApp)]
pub struct SharedShadowMaps;

#[derive(Resource, Default)]
struct ReflectionState {
    image: Option<Handle<Image>>,
    size: UVec2,
}

/// Water material + reflection camera management (part of `WeLightPlugin`; needs the [`LightQuality`] resource).
pub struct WaterPlugin;

impl Plugin for WaterPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "water.wesl");
        app.add_plugins((MaterialPlugin::<WaterMaterial>::default(), ExtractComponentPlugin::<SharedShadowMaps>::default()))
            .init_resource::<ReflectionState>()
            .init_resource::<ReflectionLayers>()
            .add_systems(
                PostUpdate,
                (manage_reflection, follow_main_camera)
                    .chain()
                    .after(bevy::transform::TransformSystems::Propagate)
                    .before(bevy::camera::CameraUpdateSystems),
            )
            .add_systems(
                PostUpdate,
                share_cascades
                    .after(bevy::light::SimulationLightSystems::UpdateDirectionalLightCascades)
                    .before(bevy::light::SimulationLightSystems::UpdateLightFrusta),
            );
        if let Some(ra) = app.get_sub_app_mut(RenderApp) {
            ra.add_systems(Render, drop_own_shadow_passes.after(bevy::pbr::prepare_lights).before(RenderSystems::PrepareResources));
        }
    }
}

/// Cameras with [`SharedShadowMaps`] get the player camera's cascades (matrices, texel sizes) for every
/// directional light, so their light uniforms point into the maps that camera renders.
fn share_cascades(
    main: Query<Entity, (With<ReflectedCamera>, Without<SharedShadowMaps>)>,
    shared: Query<(Entity, &Camera), With<SharedShadowMaps>>,
    mut lights: Query<&mut bevy::light::Cascades>,
) {
    let Some(main) = main.iter().next() else { return };
    for mut c in &mut lights {
        let Some(m) = c.cascades.get(&main).cloned() else { continue };
        for (e, cam) in &shared {
            if cam.is_active {
                c.cascades.insert(e, m.clone());
            }
        }
    }
}

/// Render world: no shadow views for [`SharedShadowMaps`] cameras — Bevy's and the cluster shadow passes
/// iterate `ViewLightEntities`, so they skip the camera; its main pass still binds the shared texture.
fn drop_own_shadow_passes(mut q: Query<&mut bevy::pbr::ViewLightEntities, With<SharedShadowMaps>>) {
    for mut v in &mut q {
        v.lights.clear();
    }
}

/// Create / resize / remove the reflection camera and keep materials pointing at its image.
#[allow(clippy::too_many_arguments)]
fn manage_reflection(
    mut commands: Commands,
    q: Res<LightQuality>,
    layers: Res<ReflectionLayers>,
    mut state: ResMut<ReflectionState>,
    mut images: ResMut<Assets<Image>>,
    mut mats: ResMut<Assets<WaterMaterial>>,
    main: Query<(&Camera, Option<&Exposure>), (With<ReflectedCamera>, Without<ReflectionCamera>)>,
    refl: Query<Entity, With<ReflectionCamera>>,
    shares: Query<Has<SharedShadowMaps>, With<ReflectionCamera>>,
    water: Query<&Water>,
) {
    let mode = q.water;
    let want = mode == WaterMode::Planar && !water.is_empty();
    let main_size = main.iter().next().and_then(|(c, _)| c.physical_target_size());
    let mode_id = match mode {
        WaterMode::Flat => 0,
        WaterMode::Sky => 1,
        WaterMode::Planar => 2,
    };
    if !want || main_size.is_none() {
        for e in &refl {
            commands.entity(e).despawn();
        }
        if state.image.take().is_some() || mats.iter().any(|(_, m)| m.extension.params.mode.x != mode_id) {
            for (_, m) in mats.iter_mut() {
                m.extension.reflection = None;
                m.extension.params.mode.x = mode_id.min(1);
            }
        }
        return;
    }
    if let Some(e) = refl.iter().next()
        && shares.get(e).is_ok_and(|has| has != q.water_shared_shadows)
    {
        if q.water_shared_shadows {
            commands.entity(e).insert(SharedShadowMaps);
        } else {
            commands.entity(e).remove::<SharedShadowMaps>();
        }
    }
    let full = main_size.unwrap();
    let div = q.water_div.max(1);
    let size = UVec2::new(full.x.div_ceil(div).max(16), full.y.div_ceil(div).max(16));
    if state.image.is_some() && state.size == size && !refl.is_empty() {
        return;
    }
    let mut img = Image::new_target_texture(size.x, size.y, TextureFormat::Rgba16Float, None);
    img.texture_descriptor.usage |= TextureUsages::TEXTURE_BINDING;
    img.asset_usage = bevy::asset::RenderAssetUsages::RENDER_WORLD;
    let handle = images.add(img);
    if let Some(old) = state.image.replace(handle.clone()) {
        images.remove(old.id());
    }
    state.size = size;
    for (_, m) in mats.iter_mut() {
        m.extension.reflection = Some(handle.clone());
        m.extension.params.mode.x = 2;
    }
    let exposure = main.iter().next().and_then(|(_, e)| e.copied()).unwrap_or_default();
    if let Some(e) = refl.iter().next() {
        commands.entity(e).insert(RenderTarget::from(handle));
    } else {
        let mut ec = commands.spawn((
            Camera3d::default(),
            Camera { order: -1, invert_culling: true, clear_color: ClearColorConfig::Default, ..default() },
            RenderTarget::from(handle),
            Projection::Perspective(PerspectiveProjection::default()),
            Msaa::Off,
            Tonemapping::None,
            exposure,
            layers.0.clone(),
            Transform::default(),
            ReflectionCamera,
        ));
        if q.water_shared_shadows {
            ec.insert(SharedShadowMaps);
        }
    }
}

/// Mirror the main camera across the water plane every frame (and skip frames when `water_rate` > 1).
#[allow(clippy::type_complexity)]
fn follow_main_camera(
    main: Query<(&GlobalTransform, &Projection), (With<ReflectedCamera>, Without<ReflectionCamera>)>,
    mut refl: Query<(&mut Transform, &mut GlobalTransform, &mut Projection, &mut Camera), With<ReflectionCamera>>,
    water: Query<&Water>,
    q: Res<LightQuality>,
    mut frame: Local<u32>,
) {
    *frame = frame.wrapping_add(1);
    let active = q.water_rate <= 1 || *frame % q.water_rate == 0;
    let (Some((gt, proj)), Some(w)) = (main.iter().next(), water.iter().next()) else {
        return;
    };
    let Projection::Perspective(p) = proj else { return };
    // Same math as planar mirrors (crate::mirror): reflect across y = h, oblique near plane slightly below
    // the surface so shore geometry doesn't pop.
    let (m, pp) = crate::mirror::mirrored_view(gt, p, Vec3::Y * w.height, Vec3::Y, 0.05);
    for (mut t, mut g, mut pr, mut cam) in &mut refl {
        if cam.is_active != active {
            cam.is_active = active;
        }
        *t = Transform::from_matrix(m);
        *g = GlobalTransform::from(m);
        *pr = Projection::Perspective(pp.clone());
    }
}
