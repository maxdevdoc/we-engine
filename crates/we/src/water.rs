//! Lakes and ponds: [`Water`] = a horizontal glossy surface with procedural ripples that reflects the
//! scene. Planar mode (default on desktops) renders a mirrored camera at reduced resolution (cluster
//! meshes included, at a coarser LOD: `ClusterSettings::reflection_threshold_scale` × the governor's
//! threshold); weaker settings fall back to an analytic night-sky reflection. Built on `we-light`'s
//! water (docs/decisions/0008-night-lighting.md).

use crate::config::RunConfig;
use crate::walker::WalkerCamera;
use bevy::prelude::*;
use we_light::water::{ReflectedCamera, WaterExt, WaterMaterial, WaterParams};
use we_light::{LightQuality, WaterMode};
use we_quality::FogQuality;
use we_quality::plugin::QualityKnobs;

/// A water surface: a `size.x × size.y` metre plane centred on the entity's translation; its `y` is the
/// water level. `commands.spawn((Water::new(90.0, 90.0), Transform::from_xyz(x, level, z)))`.
/// Page flag `?water=0|1|2` (flat | sky | planar reflection), `?waterdiv=` reflection resolution divisor.
#[derive(Component, Clone, Debug)]
#[require(Transform, Visibility)]
pub struct Water {
    pub size: Vec2,
    /// Body colour seen through the surface (dark at night).
    pub color: Color,
    /// Ripple normal strength (0 = mirror-flat).
    pub ripple: f32,
    /// Reflection strength multiplier.
    pub reflection: f32,
}

impl Water {
    pub fn new(width: f32, depth: f32) -> Self {
        Water { size: Vec2::new(width, depth), color: Color::srgb(0.01, 0.015, 0.02), ripple: 0.18, reflection: 1.0 }
    }
}

pub(crate) struct WaterFacadePlugin;

impl Plugin for WaterFacadePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LightQuality>().add_plugins(we_light::water::WaterPlugin).add_systems(
            Update,
            (spawn_water, mark_reflected_camera, water_quality, copy_fog_to_reflection, water_lod).after(we_quality::plugin::QualitySystems::Apply),
        );
    }
}

fn spawn_water(
    mut commands: Commands,
    q: Query<(Entity, &Water, &GlobalTransform), Added<Water>>,
    moon: Query<&GlobalTransform, With<DirectionalLight>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut mats: ResMut<Assets<WaterMaterial>>,
) {
    for (e, w, gt) in &q {
        let mut params = WaterParams::default();
        params.ripple.y = w.ripple;
        params.sky_horizon.w = w.reflection;
        if let Some(m) = moon.iter().next() {
            params.moon = m.back().as_vec3().extend(params.moon.w);
        }
        let mat = mats.add(WaterMaterial {
            base: StandardMaterial { base_color: w.color, perceptual_roughness: 0.06, reflectance: 0.5, ..default() },
            extension: WaterExt { params, reflection: None },
        });
        commands.entity(e).insert((
            Mesh3d(meshes.add(Plane3d::default().mesh().size(w.size.x, w.size.y))),
            MeshMaterial3d(mat),
            we_light::Water { height: gt.translation().y },
        ));
    }
}

fn mark_reflected_camera(mut commands: Commands, cams: Query<Entity, Added<WalkerCamera>>) {
    for e in &cams {
        commands.entity(e).insert(ReflectedCamera);
    }
}

/// The governor's `reflections` knob (shared with mirrors/chrome/glass) picks the water: High = planar
/// reflection at 1/2 resolution, Medium = planar at 1/4, Low/Off = analytic sky (no extra scene render).
/// The planar camera reuses the player camera's moon shadow maps (decision 0016: +0.4 ms GPU on an M1 at
/// Medium instead of +4–8 ms with its own cascades). Cluster meshes in the reflection follow the governor's
/// LOD threshold × `ClusterSettings::reflection_threshold_scale`.
/// `?water=0|1|2` / `?waterdiv=` pin mode and divisor; A/B: `?watershadow=own`, `?waterrate=2`, `?waterlod=X`.
fn water_quality(cfg: Res<RunConfig>, knobs: Option<Res<QualityKnobs>>, mut q: ResMut<LightQuality>, water: Query<(), With<Water>>) {
    if water.is_empty() {
        return;
    }
    let level = knobs.as_ref().map_or(FogQuality::High, |k| k.reflections);
    let (auto_mode, auto_div) = match level {
        FogQuality::High => (WaterMode::Planar, 2),
        FogQuality::Medium => (WaterMode::Planar, 4),
        _ => (WaterMode::Sky, 4),
    };
    let mode = cfg.get("water").and_then(|v| WaterMode::parse(&v)).unwrap_or(auto_mode);
    let div = cfg.get("waterdiv").and_then(|v| v.parse::<u32>().ok()).unwrap_or(auto_div).clamp(1, 8);
    let shared = cfg.get("watershadow").as_deref() != Some("own");
    let rate = cfg.get("waterrate").and_then(|v| v.parse::<u32>().ok()).unwrap_or(1).clamp(1, 4);
    if q.water != mode || q.water_div != div || q.water_shared_shadows != shared || q.water_rate != rate {
        q.water = mode;
        q.water_div = div;
        q.water_shared_shadows = shared;
        q.water_rate = rate;
    }
}

/// `?waterlod=X`: cluster LOD threshold multiplier of the reflection camera (default:
/// `ClusterSettings::reflection_threshold_scale`), for cost A/B.
fn water_lod(mut commands: Commands, cfg: Res<RunConfig>, cams: Query<Entity, Added<we_light::water::ReflectionCamera>>) {
    let Some(x) = cfg.get("waterlod").and_then(|v| v.parse::<f32>().ok()) else { return };
    for e in &cams {
        commands.entity(e).insert(we_clusters_bevy::ClusterLodScale(x));
    }
}

/// The mirrored camera sees the same distance fog as the player.
#[allow(clippy::type_complexity)]
fn copy_fog_to_reflection(
    mut commands: Commands,
    main: Query<Option<&DistanceFog>, With<WalkerCamera>>,
    refl: Query<(Entity, &Camera, Option<&DistanceFog>), Without<WalkerCamera>>,
) {
    let Some(fog) = main.iter().next() else { return };
    for (e, cam, have) in &refl {
        if !cam.invert_culling {
            continue;
        }
        match (fog, have) {
            (Some(f), None) => {
                commands.entity(e).insert(f.clone());
            }
            (None, Some(_)) => {
                commands.entity(e).remove::<DistanceFog>();
            }
            _ => {}
        }
    }
}
