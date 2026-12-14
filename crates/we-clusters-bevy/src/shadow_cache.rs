//! Cached shadow maps, main-world half: cache-friendly directional cascades.
//!
//! Bevy refits every cascade to the camera frustum each frame (texel-snapped in xy, but the box follows
//! every step and turn, and the depth range follows the slice), so a cascade's matrix changes almost every
//! frame and nothing could be reused. [`stabilize_cascades`] (after Bevy's `build_directional_light_cascades`)
//! replaces the cascades of the shadow-LOD camera (`ShadowLodOrigin`, else the highest-order 3D camera)
//! with padded boxes that stay put while the frustum slice is inside them:
//!
//! * size: Bevy's slice diameter × (1 + `shadow_cache_pad`) (constant while fov/aspect/bounds are);
//! * xy centre snapped to the texel grid, moved only when the slice's light-space box leaves the padded box
//!   (hard) or comes within a quarter of the padding of its edge (soft, at most one cascade per frame:
//!   refits are spread over frames);
//! * depth range padded the same way (casters in front of the near plane are clamped onto it by the
//!   shadow shaders, so the range only has to cover the receivers).
//!
//! A cascade whose matrix did not change re-uses the cached static casters (render-world half in
//! `render.rs`: static instances once into a cache texture, blitted into Bevy's map, dynamic ones on top).
//! Other cameras (planar mirrors) keep Bevy's fit: their maps are cached only while they stand still.

use crate::ClusterSettings;
use bevy::camera::{Camera, Camera3d, Projection, ShadowLodOrigin};
use bevy::light::cascade::{Cascade, Cascades};
use bevy::light::{CascadeShadowConfig, DirectionalLight, DirectionalLightShadowMap};
use bevy::math::Vec3A;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;

/// Refits of the stable cascades (main world; reported as `scene.shadow_cache.refits`).
#[derive(Resource, Default, Debug, Clone)]
pub struct StableCascades {
    /// (light, camera, cascade) -> fit
    fits: HashMap<(Entity, Entity, usize), Fit>,
    /// Cascade re-centres so far (each one re-renders that cascade's static casters once).
    pub refits: u64,
}

#[derive(Clone, Copy, Debug)]
struct Fit {
    rotation: Quat,
    map_size: f32,
    diameter: f32,
    centre: Vec2,
    z_near: f32,
    z_far: f32,
}

/// Light-space box of one frustum slice: xy min/max, z min/max, Bevy's diameter.
fn slice_box(corners: [Vec3A; 8], light_from_camera: Mat4) -> (Vec3, Vec3, f32) {
    let mut min = Vec3A::splat(f32::MAX);
    let mut max = Vec3A::splat(f32::MIN);
    for c in corners {
        let p = light_from_camera.transform_point3a(c);
        min = min.min(p);
        max = max.max(p);
    }
    // Same diameter rule as Bevy (`calculate_cascade`): rotation-independent, integer for stability.
    let body = (corners[0] - corners[6]).length_squared();
    let far = (corners[4] - corners[6]).length_squared();
    (min.into(), max.into(), body.max(far).sqrt().ceil())
}

/// The cascade for a fit (Bevy's construction, reverse-Z orthographic).
fn cascade_of(f: &Fit, world_from_light: Mat4) -> Cascade {
    let texel = f.diameter / f.map_size;
    let c = Vec3A::new(f.centre.x, f.centre.y, f.z_near);
    let t = world_from_light.transpose();
    let cascade_from_world = Mat4::from_cols(t.x_axis, t.y_axis, t.z_axis, (-c).extend(1.0));
    let world_from_cascade = Mat4::from_cols(world_from_light.x_axis, world_from_light.y_axis, world_from_light.z_axis, world_from_light * c.extend(1.0));
    let r = (f.z_near - f.z_far).max(1e-3).recip();
    let clip_from_cascade = Mat4::from_cols(
        Vec4::new(2.0 / f.diameter, 0.0, 0.0, 0.0),
        Vec4::new(0.0, 2.0 / f.diameter, 0.0, 0.0),
        Vec4::new(0.0, 0.0, r, 0.0),
        Vec4::new(0.0, 0.0, 1.0, 1.0),
    );
    Cascade { world_from_cascade, clip_from_cascade, clip_from_world: clip_from_cascade * cascade_from_world, texel_size: texel }
}

/// What to do with a cascade's current fit given the slice box.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum FitAction {
    Keep,
    /// Inside, but close to the edge: refit if this frame's budget allows.
    Soft,
    /// Outside (or the light/map/size changed): refit now.
    Hard,
}

fn classify(fit: Option<&Fit>, rot: Quat, map_size: f32, diameter: f32, min: Vec3, max: Vec3) -> FitAction {
    let Some(f) = fit else { return FitAction::Hard };
    if f.rotation.dot(rot).abs() < 0.999_999 || f.map_size != map_size || (f.diameter - diameter).abs() > 0.5 {
        return FitAction::Hard;
    }
    let half = f.diameter * 0.5;
    let lo = min.truncate() - f.centre;
    let hi = max.truncate() - f.centre;
    let reach = lo.abs().max(hi.abs()).max_element();
    if reach > half || max.z > f.z_near || min.z < f.z_far {
        return FitAction::Hard;
    }
    // margin = what the padding added on each side; refit early when half of it is used up
    let margin = (f.diameter - (max - min).truncate().max_element()) * 0.5;
    if reach > half - margin * 0.25 || max.z > f.z_near - (f.z_near - f.z_far) * 0.1 || min.z < f.z_far + (f.z_near - f.z_far) * 0.1 {
        return FitAction::Soft;
    }
    FitAction::Keep
}

fn refit(rot: Quat, map_size: f32, slice_diameter: f32, pad: f32, min: Vec3, max: Vec3) -> Fit {
    let diameter = (slice_diameter * (1.0 + pad)).ceil();
    let texel = diameter / map_size;
    let c = (min.truncate() + max.truncate()) * 0.5;
    let centre = (c / texel).floor() * texel;
    let zpad = (slice_diameter * pad).max(2.0);
    Fit { rotation: rot, map_size, diameter, centre, z_near: max.z + zpad, z_far: min.z - zpad }
}

/// After Bevy's cascade build: stable, padded cascades for the shadow-LOD camera (see the module docs).
#[allow(clippy::type_complexity)]
pub(crate) fn stabilize_cascades(
    settings: Res<ClusterSettings>,
    map: Res<DirectionalLightShadowMap>,
    mut state: ResMut<StableCascades>,
    cams: Query<(Entity, &Camera, &GlobalTransform, &Projection, Has<ShadowLodOrigin>), With<Camera3d>>,
    mut lights: Query<(Entity, &GlobalTransform, &DirectionalLight, &CascadeShadowConfig, &mut Cascades)>,
) {
    if !settings.shadows || !settings.shadow_cache {
        state.fits.clear();
        return;
    }
    // Every active 3D camera (the player's and planar-mirror cameras: each has its own cascades in Bevy);
    // the shadow-LOD camera first so the soft-refit budget goes to it.
    let mut list: Vec<_> = cams.iter().filter(|c| c.1.is_active).map(|c| (c.0, c.2.to_matrix(), c.3, (c.4, c.1.order))).collect();
    list.sort_by_key(|c| std::cmp::Reverse(c.3));
    let map_size = map.size as f32;
    let mut budget = 1u32;
    let mut seen: Vec<(Entity, Entity, usize)> = vec![];
    for (le, gt, light, cfg, mut cascades) in &mut lights {
        if !light.shadow_maps_enabled {
            continue;
        }
        let rot = gt.rotation();
        let world_from_light = Mat4::from_quat(rot);
      for &(cam_e, world_from_camera, proj, _) in &list {
        if !cascades.cascades.contains_key(&cam_e) {
            continue; // Bevy made none for it (inactive this frame)
        }
        let light_from_camera = world_from_light.transpose() * world_from_camera;
        let overlap = 1.0 - cfg.overlap_proportion;
        let nears = std::iter::once(cfg.minimum_distance).chain(cfg.bounds.iter().map(|b| overlap * b));
        let mut out = Vec::with_capacity(cfg.bounds.len());
        for (i, (near, far)) in nears.zip(cfg.bounds.iter().copied()).enumerate() {
            let corners = proj.get_frustum_corners(-near, -far);
            let (min, max, d) = slice_box(corners, light_from_camera);
            let key = (le, cam_e, i);
            seen.push(key);
            let action = classify(state.fits.get(&key), rot, map_size, (d * (1.0 + settings.shadow_cache_pad)).ceil(), min, max);
            let do_fit = match action {
                FitAction::Hard => true,
                FitAction::Soft if budget > 0 => true,
                _ => false,
            };
            if do_fit {
                budget = budget.saturating_sub(1);
                state.fits.insert(key, refit(rot, map_size, d, settings.shadow_cache_pad, min, max));
                state.refits += 1;
            }
            out.push(cascade_of(&state.fits[&key], world_from_light));
        }
        cascades.cascades.insert(cam_e, out);
      }
    }
    state.fits.retain(|k, _| seen.contains(k));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bx(cx: f32, cy: f32, h: f32) -> (Vec3, Vec3) {
        (Vec3::new(cx - h, cy - h, -20.0), Vec3::new(cx + h, cy + h, 5.0))
    }

    #[test]
    fn keeps_the_box_while_the_slice_is_inside() {
        let (min, max) = bx(0.0, 0.0, 10.0);
        let f = refit(Quat::IDENTITY, 1024.0, 20.0, 0.2, min, max);
        assert_eq!(f.diameter, 24.0);
        // small move: kept
        let (min, max) = bx(0.3, -0.2, 10.0);
        assert_eq!(classify(Some(&f), Quat::IDENTITY, 1024.0, 24.0, min, max), FitAction::Keep);
        // most of the margin used: soft
        let (min, max) = bx(1.6, 0.0, 10.0);
        assert_eq!(classify(Some(&f), Quat::IDENTITY, 1024.0, 24.0, min, max), FitAction::Soft);
        // outside: hard
        let (min, max) = bx(2.5, 0.0, 10.0);
        assert_eq!(classify(Some(&f), Quat::IDENTITY, 1024.0, 24.0, min, max), FitAction::Hard);
        // the light turned / the map size changed: hard
        let (min, max) = bx(0.0, 0.0, 10.0);
        assert_eq!(classify(Some(&f), Quat::from_rotation_x(0.01), 1024.0, 24.0, min, max), FitAction::Hard);
        assert_eq!(classify(Some(&f), Quat::IDENTITY, 512.0, 24.0, min, max), FitAction::Hard);
    }

    #[test]
    fn cascade_is_texel_snapped_and_maps_the_box() {
        let (min, max) = bx(3.37, -1.91, 10.0);
        let f = refit(Quat::IDENTITY, 1024.0, 20.0, 0.2, min, max);
        let texel = f.diameter / 1024.0;
        assert!((f.centre.x / texel).fract().abs() < 1e-3 && (f.centre.y / texel).fract().abs() < 1e-3);
        let c = cascade_of(&f, Mat4::IDENTITY);
        // the slice corners land inside clip space, depth inside [0, 1]
        for p in [min, max, Vec3::new(min.x, max.y, -1.0)] {
            let q = c.clip_from_world.project_point3(p);
            assert!(q.x.abs() <= 1.0 && q.y.abs() <= 1.0 && (0.0..=1.0).contains(&q.z), "{p} -> {q}");
        }
    }
}
