//! Planar mirrors of any orientation, budget-limited (generalises the water reflection camera).
//!
//! Put [`PlanarMirror`] on a mesh entity (the mirror plane = the entity's local `normal` through its origin).
//! Every frame [`PlanarMirrorPlugin`] scores the mirrors that face the main camera ([`ReflectedCamera`]) and
//! intersect its (last-frame) frustum, and gives the best `ReflectionQuality::mirrors` of them a
//! *slot*: a camera mirrored across the plane with an oblique near plane (= the mirror plane, so nothing behind
//! the mirror leaks in), rendering at `1/mirror_div` of the main view into an `Rgba16Float` image. The image
//! handle is written into [`PlanarMirror::texture`]; a mirror without a slot gets `None` and its material is
//! expected to fall back to a cheaper reflection (the `we-probes` surfaces use the probe cubemap).
//!
//! Mirror surfaces live on [`MIRROR_LAYER`] only: reflection cameras (layer 0) do not render them (no feedback
//! loop: a pass may not sample the texture it renders to; mirrors-in-mirrors are not shown). The main camera
//! must see layer 0 + [`MIRROR_LAYER`]: the plugin adds that to every [`ReflectedCamera`] without `RenderLayers`.
//!
//! Cost of one slot ≈ one more scene render at reduced resolution (all draw calls, its own moon cascades).

use bevy::camera::primitives::{Aabb, Frustum};
use bevy::camera::{visibility::RenderLayers, Exposure, Hdr, RenderTarget};
use bevy::pbr::ScreenSpaceTransmission;
use bevy::prelude::*;
use bevy::render::render_resource::{TextureFormat, TextureUsages};
use bevy::render::view::Tonemapping;

use crate::water::ReflectedCamera;
use crate::ReflectionQuality;

/// Render layer of mirror surfaces: seen by the main camera, not by reflection cameras.
pub const MIRROR_LAYER: usize = 30;

/// Layers a [`ReflectedCamera`] needs to see the world and the reflective surfaces.
pub fn main_camera_layers() -> RenderLayers {
    RenderLayers::from_layers(&[0, MIRROR_LAYER])
}

/// A planar mirror. The plane passes through the entity's origin with normal `normal` (local space; a
/// `Plane3d` mesh faces +Y, a `Rectangle` +Z).
#[derive(Component, Clone, Debug, Reflect)]
#[reflect(Component)]
pub struct PlanarMirror {
    /// Plane normal in local space (the reflective side).
    pub normal: Vec3,
    /// Selection weight when there are more visible mirrors than slots.
    pub priority: f32,
    /// Offset of the clip plane behind the surface, metres (hides seams where the mirror meets a wall).
    pub clip_bias: f32,
    /// Written by the plugin: the reflection image while this mirror holds a slot, else `None`.
    pub texture: Option<Handle<Image>>,
}

impl Default for PlanarMirror {
    fn default() -> Self {
        Self { normal: Vec3::Y, priority: 1.0, clip_bias: 0.002, texture: None }
    }
}

impl PlanarMirror {
    pub fn facing(normal: Vec3) -> Self {
        Self { normal, ..default() }
    }
}

/// Per-frame mirror statistics (for reports).
#[derive(Resource, Clone, Debug, Default)]
pub struct MirrorStats {
    pub mirrors: u32,
    pub candidates: u32,
    pub slots: u32,
    pub slot_size: UVec2,
}

/// Marks the cameras the plugin spawns for mirror slots.
#[derive(Component)]
pub struct MirrorCamera {
    pub slot: usize,
}

/// The mirror update (after transform propagation, before camera updates). Order your material sync after it.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MirrorSystems;

#[derive(Default)]
struct Slot {
    camera: Option<Entity>,
    image: Option<Handle<Image>>,
    size: UVec2,
}

#[derive(Resource, Default)]
struct Slots(Vec<Slot>);

pub struct PlanarMirrorPlugin;

impl Plugin for PlanarMirrorPlugin {
    fn build(&self, app: &mut App) {
        if app.is_plugin_added::<Self>() {
            return;
        }
        app.register_type::<PlanarMirror>()
            .init_resource::<Slots>()
            .init_resource::<MirrorStats>()
            .add_systems(
                PostUpdate,
                (layer_main_cameras, update_mirrors)
                    .chain()
                    .in_set(MirrorSystems)
                    .after(bevy::transform::TransformSystems::Propagate)
                    .before(bevy::camera::CameraUpdateSystems),
            );
    }
}

/// Reflection across the plane through `point` with unit normal `n`.
pub fn reflection_matrix(point: Vec3, n: Vec3) -> Mat4 {
    let m3 = Mat3::IDENTITY - 2.0 * Mat3::from_cols(n * n.x, n * n.y, n * n.z);
    Mat4::from_translation(point) * Mat4::from_mat3(m3) * Mat4::from_translation(-point)
}

/// World matrix and projection of a camera that sees `main`'s view mirrored across the plane (`point`, unit
/// `n` pointing to the reflective side). The near plane is replaced by the mirror plane (oblique clipping) so
/// geometry behind the mirror is cut; `bias` moves it behind the surface.
pub fn mirrored_view(main: &GlobalTransform, proj: &PerspectiveProjection, point: Vec3, n: Vec3, bias: f32) -> (Mat4, PerspectiveProjection) {
    let m = reflection_matrix(point, n) * main.to_matrix();
    let cam = main.translation();
    let d = n.dot(point) - bias;
    let n_view = (main.rotation().inverse() * -n).normalize();
    let mut pp = proj.clone();
    pp.near_clip_plane = n_view.extend(d - n.dot(cam));
    if (n.dot(cam) - n.dot(point)).abs() < 0.02 {
        pp.near_clip_plane = Vec4::new(0.0, 0.0, -1.0, -proj.near);
    }
    (m, pp)
}

fn layer_main_cameras(mut commands: Commands, cams: Query<Entity, (With<ReflectedCamera>, Without<RenderLayers>, Without<MirrorCamera>)>) {
    for e in &cams {
        commands.entity(e).insert(main_camera_layers());
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn update_mirrors(
    mut commands: Commands,
    q: Option<Res<ReflectionQuality>>,
    mut slots: ResMut<Slots>,
    mut stats: ResMut<MirrorStats>,
    mut images: ResMut<Assets<Image>>,
    main: Query<(&Camera, &GlobalTransform, &Projection, Option<&Exposure>, Option<&Frustum>, Option<Ref<DistanceFog>>), (With<ReflectedCamera>, Without<MirrorCamera>)>,
    mut mirrors: Query<(Entity, &mut PlanarMirror, &GlobalTransform, Option<&Aabb>), Without<MirrorCamera>>,
    mut cams: Query<(&mut Transform, &mut GlobalTransform, &mut Projection, &mut Camera), (With<MirrorCamera>, Without<PlanarMirror>, Without<ReflectedCamera>)>,
) {
    let budget = q.as_ref().map_or(1, |q| q.mirrors) as usize;
    let div = q.as_ref().map_or(2, |q| q.mirror_div).max(1);
    let main = main.iter().find(|(c, ..)| c.is_active);
    let frustum = main.as_ref().and_then(|m| m.4);
    stats.mirrors = mirrors.iter().count() as u32;
    // Score candidates: facing the camera, visible last frame, closer = better.
    let mut cand: Vec<(f32, Entity)> = vec![];
    if let Some((_, gt, Projection::Perspective(_), ..)) = &main {
        let cam = gt.translation();
        for (e, m, mgt, aabb) in &mirrors {
            let n = (mgt.rotation() * m.normal).normalize_or_zero();
            let p = mgt.translation();
            let side = n.dot(cam - p);
            // In the main camera's (last-frame) frustum? (ViewVisibility is reset before we run.)
            let outside = match (frustum, aabb) {
                (Some(f), Some(b)) => !f.intersects_obb(b, &mgt.affine(), true, true),
                _ => false,
            };
            if side <= 0.01 || outside {
                continue;
            }
            let d2 = (cam - p).length_squared().max(0.25);
            cand.push((m.priority / d2, e));
        }
    }
    cand.sort_by(|a, b| b.0.total_cmp(&a.0));
    let want = cand.len().min(budget);
    stats.candidates = cand.len() as u32;
    stats.slots = want as u32;
    let full = main.as_ref().and_then(|(c, ..)| c.physical_target_size()).unwrap_or(UVec2::new(1280, 720));
    let size = UVec2::new(full.x.div_ceil(div).max(16), full.y.div_ceil(div).max(16));
    stats.slot_size = if want > 0 { size } else { UVec2::ZERO };
    // Drop extra slots.
    while slots.0.len() > want {
        let s = slots.0.pop().unwrap();
        if let Some(c) = s.camera {
            commands.entity(c).despawn();
        }
        if let Some(i) = s.image {
            images.remove(i.id());
        }
    }
    let exposure = main.as_ref().and_then(|m| m.3.copied()).unwrap_or_default();
    // The mirrored world stands in the same haze (and draws with the same pipelines as the main view, not with a
    // second set without fog).
    let fog = main.as_ref().and_then(|m| m.5.as_ref()).map(|f| (f.is_changed(), DistanceFog::clone(f)));
    let mut assigned: Vec<(Entity, usize)> = vec![];
    for (i, (_, e)) in cand.iter().take(want).enumerate() {
        if slots.0.len() <= i {
            slots.0.push(Slot::default());
        }
        let slot = &mut slots.0[i];
        if slot.image.is_none() || slot.size != size {
            let mut img = Image::new_target_texture(size.x, size.y, TextureFormat::Rgba16Float, None);
            img.texture_descriptor.usage |= TextureUsages::TEXTURE_BINDING;
            img.asset_usage = bevy::asset::RenderAssetUsages::RENDER_WORLD;
            let h = images.add(img);
            if let Some(old) = slot.image.replace(h.clone()) {
                images.remove(old.id());
            }
            slot.size = size;
            if let Some(c) = slot.camera {
                commands.entity(c).insert(RenderTarget::from(h));
            }
        }
        let fresh = slot.camera.is_none();
        if fresh {
            let c = commands
                .spawn((
                    Camera3d::default(),
                    Camera { order: -2 - i as isize, invert_culling: true, clear_color: ClearColorConfig::Default, ..default() },
                    RenderTarget::from(slot.image.clone().unwrap()),
                    Projection::Perspective(PerspectiveProjection::default()),
                    Msaa::Off,
                    Hdr,
                    Tonemapping::None,
                    bevy::core_pipeline::tonemapping::DebandDither::Disabled,
                    ScreenSpaceTransmission { steps: 0, ..default() },
                    exposure,
                    RenderLayers::layer(0),
                    Transform::default(),
                    MirrorCamera { slot: i },
                    // no moon cascades of its own: samples the player camera's (cached) maps, like the water
                    // reflection (one frame old; mirrors render before the player camera)
                    crate::water::SharedShadowMaps,
                ))
                .id();
            slot.camera = Some(c);
        }
        if let (Some(c), Some((changed, f))) = (slot.camera, &fog)
            && (fresh || *changed)
        {
            commands.entity(c).insert(f.clone());
        }
        assigned.push((*e, i));
    }
    // Write textures into mirrors and place the cameras.
    let main_view = main.as_ref().and_then(|(_, gt, p, ..)| match p {
        Projection::Perspective(p) => Some((**gt, p.clone())),
        _ => None,
    });
    for (e, mut m, mgt, _) in &mut mirrors {
        let slot = assigned.iter().find(|(me, _)| *me == e).map(|(_, s)| *s);
        let tex = slot.and_then(|s| slots.0[s].image.clone());
        if m.texture != tex {
            m.texture = tex;
        }
        let (Some(s), Some((gt, pp))) = (slot, main_view.as_ref()) else { continue };
        let Some(cam_e) = slots.0[s].camera else { continue };
        let n = (mgt.rotation() * m.normal).normalize();
        let (mat, proj) = mirrored_view(gt, pp, mgt.translation(), n, m.clip_bias);
        if let Ok((mut t, mut g, mut pr, mut c)) = cams.get_mut(cam_e) {
            *t = Transform::from_matrix(mat);
            *g = GlobalTransform::from(mat);
            *pr = Projection::Perspective(proj);
            c.is_active = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reflection_is_involution_and_fixes_plane() {
        let n = Vec3::new(1.0, 0.3, -0.2).normalize();
        let p = Vec3::new(2.0, 1.0, -3.0);
        let r = reflection_matrix(p, n);
        let x = Vec3::new(0.3, 4.0, 1.0);
        assert!((r * r).abs_diff_eq(Mat4::IDENTITY, 1e-5));
        let on_plane = p + n.any_orthonormal_vector() * 2.0;
        assert!(r.transform_point3(on_plane).abs_diff_eq(on_plane, 1e-5));
        let rx = r.transform_point3(x);
        assert!((n.dot(rx - p) + n.dot(x - p)).abs() < 1e-5);
    }

    #[test]
    fn water_case_matches_old_formula() {
        // The water camera used: n_view = rot⁻¹·(−Y), w = h − bias − cam.y.
        let gt = GlobalTransform::from(Transform::from_xyz(1.0, 3.0, 2.0).looking_at(Vec3::new(0.0, 0.0, -5.0), Vec3::Y));
        let pp = PerspectiveProjection::default();
        let h = 0.5;
        let (_, p) = mirrored_view(&gt, &pp, Vec3::new(0.0, h, 0.0), Vec3::Y, 0.05);
        let n_view = (gt.rotation().inverse() * Vec3::NEG_Y).normalize();
        assert!(p.near_clip_plane.abs_diff_eq(n_view.extend(h - 0.05 - 3.0), 1e-5));
    }
}
