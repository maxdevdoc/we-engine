//! Third-person player: [`ThirdPerson`] next to a [`Walker`] turns the first-person walker into a body you see
//! with an orbit camera behind it. Same controls (WASD / stick = move relative to the camera, mouse / right-half
//! drag = orbit, Shift / full stick = run) plus Space / the touch jump button.
//!
//! The camera never leaves the walker entity: it is the walker's [`WalkerCamera`] child pulled back along its view
//! direction, shortened so it stays above the [`Heightfield`], outside [`Collider`] footprints and in front of
//! fixed physics bodies (walls, cabins).
//!
//! The body is a child entity that turns toward the movement direction. Without a [`Character`] on the walker it
//! is a grey capsule; with one it is the animated model, and the controller feeds `Character::speed` / `airborne`.

use crate::character::Character;
use crate::config::RunConfig;
use crate::snapshot::TourState;
use crate::walker::{WalkInput, Walker, WalkerCamera};
use crate::world::{Collider, Heightfield};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

/// Third-person body and orbit camera for a [`Walker`]:
/// `commands.spawn((Walker::at(0.0, 0.0), ThirdPerson::default()))`. Add a [`Character`] for an animated model.
///
/// Poses: a `ground_pose` puts the player there with the camera behind it (what the player sees); a free
/// `pose(eye, target)` is the exact camera, and the body stays where it last stood. While a free pose is pinned
/// (`?pose=`, snapshots) `facing`, `altitude` and the [`Character`] state are yours: set them to show a state.
#[derive(Component, Clone, Debug)]
pub struct ThirdPerson {
    /// Camera distance behind the pivot, m (shortened by collisions).
    pub distance: f32,
    /// Never closer than this, m.
    pub min_distance: f32,
    /// Orbit pivot above the feet, m (about shoulder height).
    pub height: f32,
    /// Sideways offset of the pivot, m (+ = over the right shoulder).
    pub shoulder: f32,
    /// How fast the body turns toward the movement direction, rad/s.
    pub turn_speed: f32,
    /// Jump apex above the ground, m (0 = no jump). The jump is the body's arc; the walker capsule stays on the ground.
    pub jump_height: f32,
    /// Fall acceleration of the jump, m/s².
    pub gravity: f32,
    /// The camera swings behind the body while it moves: how fast the orbit eases toward the body's facing, 1/s
    /// (0 = never, the camera turns only by mouse / drag). It waits 0.6 s after the last look input and does not
    /// swing round when the body runs toward the camera.
    pub follow: f32,
    /// Show the touch ATK and BLK buttons (they fill `WalkInput::attack` / `block`, like the mouse buttons and J / K).
    pub action_buttons: bool,
    /// State: world yaw the body faces (radians, 0 = toward -Z). Yours to set while a free pose is pinned.
    pub facing: f32,
    /// State: height of the feet above the ground, m (> 0 while jumping). Yours to set while a free pose is pinned.
    pub altitude: f32,
    /// State (read): horizontal speed, m/s.
    pub speed: f32,
    /// State (read): camera distance after collisions, m.
    pub camera_distance: f32,
}

impl Default for ThirdPerson {
    fn default() -> Self {
        ThirdPerson {
            distance: 3.6,
            min_distance: 0.6,
            height: 1.45,
            shoulder: 0.0,
            turn_speed: 12.0,
            jump_height: 0.9,
            gravity: 18.0,
            follow: 1.6,
            action_buttons: false,
            facing: 0.0,
            altitude: 0.0,
            speed: 0.0,
            camera_distance: 3.6,
        }
    }
}

/// The body pivot of a third-person walker (child of the walker; the capsule or the character model hangs under it).
#[derive(Component, Clone, Copy, Debug)]
pub struct PlayerBody;

#[derive(Component)]
pub(crate) struct ThirdPersonRig {
    pub(crate) body: Entity,
    /// Where the body stands (feet, world): follows the walker except on free camera poses.
    anchor: Vec3,
    last: Option<Vec3>,
    vertical: f32,
    /// Seconds since the player last turned the camera.
    look_idle: f32,
}

/// Camera keeps this far from what it hit, m.
const CAMERA_MARGIN: f32 = 0.25;
/// ...and this far above the ground, m.
const GROUND_CLEARANCE: f32 = 0.3;

pub(crate) fn init(
    mut commands: Commands,
    mut q: Query<(Entity, &Walker, &Transform, &mut ThirdPerson, Has<Character>), Added<ThirdPerson>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    for (e, w, t, mut tp, has_character) in &mut q {
        tp.facing = w.yaw;
        tp.camera_distance = tp.distance;
        let body = commands.spawn((PlayerBody, Transform::default(), Visibility::default(), ChildOf(e))).id();
        if !has_character {
            let h = w.eye_height + 0.1;
            let r = w.radius.min(h * 0.5 - 0.01);
            commands.spawn((
                Mesh3d(meshes.add(Capsule3d::new(r, h - 2.0 * r))),
                MeshMaterial3d(materials.add(StandardMaterial { base_color: Color::srgb(0.62, 0.62, 0.66), perceptual_roughness: 0.7, ..default() })),
                Transform::from_xyz(0.0, h * 0.5, 0.0),
                we_probes::ProbeIgnore,
                ChildOf(body),
            ));
        }
        commands.entity(e).insert(ThirdPersonRig { body, anchor: t.translation, last: None, vertical: 0.0, look_idle: 0.0 });
        crate::web::set_jump_ui(tp.jump_height > 0.0);
        crate::web::set_action_ui(tp.action_buttons);
    }
}

/// What the camera can hit: terrain, footprints and (with the `physics` feature) fixed bodies.
#[derive(SystemParam)]
pub(crate) struct CameraWorld<'w, 's> {
    ground: Option<Res<'w, Heightfield>>,
    colliders: Query<'w, 's, (&'static Collider, &'static GlobalTransform), Without<Walker>>,
    #[cfg(feature = "physics")]
    physics: Option<Res<'w, we_physics::Physics>>,
    #[cfg(feature = "physics")]
    capsules: Query<'w, 's, &'static crate::physics::WalkerBody>,
}

impl CameraWorld<'_, '_> {
    /// Free distance from `from` along unit `dir`, at most `max`.
    fn free_distance(&self, walker: Entity, from: Vec3, dir: Vec3, max: f32) -> f32 {
        let mut d = max;
        if let Some(g) = &self.ground {
            d = d.min(ground_hit(g, from, dir, max));
        }
        for (c, gt) in &self.colliders {
            if let Some(t) = footprint_hit(from, dir, c, gt) {
                d = d.min(t);
            }
        }
        #[cfg(feature = "physics")]
        if let Some(p) = &self.physics {
            use we_physics::rapier3d::{geometry::Ray, pipeline::QueryFilter};
            let mut filter = QueryFilter::exclude_dynamic().exclude_sensors();
            if let Ok(b) = self.capsules.get(walker) {
                filter = filter.exclude_rigid_body(b.0);
            }
            // the terrain is done above with a clearance; rapier adds fixed bodies (and repeats the footprints)
            if let Some((_, t)) = p.rapier.cast_ray(&Ray::new(from, dir), d, true, filter) {
                d = d.min(t);
            }
        }
        #[cfg(not(feature = "physics"))]
        let _ = walker;
        d
    }
}

/// Distance along the ray at which it comes closer than [`GROUND_CLEARANCE`] to the terrain (`max` if never).
pub(crate) fn ground_hit(g: &Heightfield, from: Vec3, dir: Vec3, max: f32) -> f32 {
    let above = |s: f32| {
        let p = from + dir * s;
        p.y - g.height(p.x, p.z) - GROUND_CLEARANCE
    };
    if above(0.0) <= 0.0 {
        return max; // the pivot itself is in the ground (steep slope): nothing sensible to shorten to
    }
    let step = 0.25;
    let mut s0 = 0.0;
    while s0 < max {
        let s1 = (s0 + step).min(max);
        if above(s1) <= 0.0 {
            let (mut lo, mut hi) = (s0, s1);
            for _ in 0..6 {
                let mid = 0.5 * (lo + hi);
                if above(mid) <= 0.0 { hi = mid } else { lo = mid }
            }
            return lo;
        }
        s0 = s1;
    }
    max
}

/// Distance along the ray to a footprint (vertical extrusion), if it is entered from outside.
pub(crate) fn footprint_hit(from: Vec3, dir: Vec3, c: &Collider, gt: &GlobalTransform) -> Option<f32> {
    let (scale, rot, pos) = gt.to_scale_rotation_translation();
    let o = from.xz() - pos.xz();
    let d = dir.xz();
    if d.length_squared() < 1e-8 {
        return None;
    }
    match *c {
        Collider::Circle(r) => {
            let r = r * scale.x.abs().max(scale.z.abs());
            let (a, b, cc) = (d.length_squared(), o.dot(d), o.length_squared() - r * r);
            let disc = b * b - a * cc;
            if cc <= 0.0 || disc < 0.0 {
                return None; // inside, or missed
            }
            let t = (-b - disc.sqrt()) / a;
            (t > 0.0).then_some(t)
        }
        Collider::Rect(half) => {
            // same local frame as the walker's push-out (yaw only)
            let fwd = rot * Vec3::X;
            let (sn, cs) = f32::atan2(-fwd.z, fwd.x).sin_cos();
            let lo = Vec2::new(o.x * cs - o.y * sn, o.x * sn + o.y * cs);
            let ld = Vec2::new(d.x * cs - d.y * sn, d.x * sn + d.y * cs);
            let h = half * Vec2::new(scale.x.abs(), scale.z.abs());
            let (mut t0, mut t1) = (0.0f32, f32::MAX);
            for k in 0..2 {
                if ld[k].abs() < 1e-8 {
                    if lo[k].abs() > h[k] {
                        return None;
                    }
                    continue;
                }
                let (a, b) = ((-h[k] - lo[k]) / ld[k], (h[k] - lo[k]) / ld[k]);
                t0 = t0.max(a.min(b));
                t1 = t1.min(a.max(b));
            }
            (t0 > 0.0 && t0 <= t1).then_some(t0)
        }
    }
}

fn turn_toward(from: f32, to: f32, max: f32) -> f32 {
    let d = (to - from + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
    from + d.clamp(-max, max)
}

/// How far the orbit yaw moves this frame toward the body's `facing` (radians, signed): an exponential ease at
/// `rate` 1/s; nothing when the body faces the camera (more than 150 degrees away), so backing up or running at the
/// camera does not spin it.
fn follow_step(facing: f32, yaw: f32, rate: f32, dt: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    let d = (facing - yaw + PI).rem_euclid(TAU) - PI;
    if d.abs() < 0.01 || d.abs() > 150f32.to_radians() {
        return 0.0;
    }
    d * (1.0 - (-rate * dt).exp())
}

/// Body state (speed, facing, jump), body placement and the orbit camera. Runs after the walker moved.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn drive(
    time: Res<Time>,
    input: Res<WalkInput>,
    tour: Res<TourState>,
    cfg: Res<RunConfig>,
    world: CameraWorld,
    mut players: Query<(Entity, &mut Walker, &mut ThirdPerson, &mut ThirdPersonRig, &Transform, &Children, Option<&mut Character>)>,
    mut cams: Query<&mut Transform, (With<WalkerCamera>, Without<Walker>, Without<PlayerBody>)>,
    mut bodies: Query<&mut Transform, (With<PlayerBody>, Without<Walker>, Without<WalkerCamera>)>,
) {
    let dt = time.delta_secs().min(0.1);
    // a pinned pose (`?pose=`, snapshots): nothing moves; on a free pose the game owns facing / altitude / Character state
    let pinned = cfg.pose.is_some();
    for (e, mut w, mut tp, mut rig, t, children, character) in &mut players {
        let free_camera = tour.active && tour.free;
        if !free_camera {
            let here = t.translation;
            if !pinned && dt > 0.0 {
                let v = rig.last.map_or(Vec2::ZERO, |l| (here.xz() - l.xz()) / dt);
                // jumps between poses are not running
                let v = if v.length() > 30.0 { Vec2::ZERO } else { v };
                let k = 1.0 - (-dt / 0.08).exp();
                tp.speed += (v.length() - tp.speed) * k;
                if v.length() > 0.3 {
                    tp.facing = turn_toward(tp.facing, f32::atan2(-v.x, -v.y), tp.turn_speed * dt);
                }
                // the camera follows the back: movement is camera-relative, so walking sideways curves into a turn
                rig.look_idle = if input.look.length_squared() > 1e-6 { 0.0 } else { rig.look_idle + dt };
                if tp.follow > 0.0 && !tour.active && rig.look_idle > 0.6 && tp.speed > 0.5 {
                    let d = follow_step(tp.facing, w.yaw, tp.follow, dt);
                    if d != 0.0 {
                        w.yaw += d;
                    }
                }
                if input.jump && !tour.active && tp.altitude <= 0.0 && tp.jump_height > 0.0 {
                    rig.vertical = (2.0 * tp.gravity * tp.jump_height).sqrt();
                }
                if rig.vertical != 0.0 || tp.altitude > 0.0 {
                    tp.altitude += rig.vertical * dt;
                    rig.vertical -= tp.gravity * dt;
                    if tp.altitude <= 0.0 {
                        tp.altitude = 0.0;
                        rig.vertical = 0.0;
                    }
                }
            }
            if pinned {
                // standing at a ground pose: looking where the pose looks
                (tp.facing, tp.speed, tp.altitude) = (w.yaw, 0.0, 0.0);
            }
            rig.last = Some(here);
            rig.anchor = here;
        } else if let Some(g) = &world.ground {
            rig.anchor.y = g.height(rig.anchor.x, rig.anchor.z);
            rig.last = None;
        }
        if !(pinned && free_camera) && let Some(mut c) = character {
            let (speed, airborne) = (if free_camera { 0.0 } else { tp.speed }, tp.altitude > 0.02);
            if (c.speed - speed).abs() > 1e-3 || c.airborne != airborne {
                c.speed = speed;
                c.airborne = airborne;
            }
        }
        // body: at the anchor (expressed in the walker's frame), turned to `facing`, lifted by the jump
        let inv = t.compute_affine().inverse();
        if let Ok(mut b) = bodies.get_mut(rig.body) {
            let local = inv.transform_point3(rig.anchor + Vec3::Y * tp.altitude);
            let rot = Quat::from_rotation_y(tp.facing - w.yaw);
            if b.translation.distance_squared(local) > 1e-10 || b.rotation.angle_between(rot) > 1e-5 {
                *b = Transform { translation: local, rotation: rot, scale: Vec3::ONE };
            }
        }
        // on a free pose the camera is the pose's: at the walker's eye, like first person
        if free_camera {
            for c in children.iter() {
                if let Ok(mut ct) = cams.get_mut(c) {
                    ct.translation = Vec3::new(0.0, w.eye_height, 0.0);
                    ct.rotation = Quat::from_rotation_x(w.pitch);
                }
            }
            tp.camera_distance = 0.0;
            continue;
        }
        let pivot_local = Vec3::new(tp.shoulder, tp.height, 0.0);
        let back_local = Quat::from_rotation_x(w.pitch) * Vec3::Z;
        let (pivot, back) = (t.transform_point(pivot_local), t.rotation * back_local);
        let free = world.free_distance(e, pivot, back, tp.distance + CAMERA_MARGIN) - CAMERA_MARGIN;
        let want = free.clamp(tp.min_distance.min(tp.distance), tp.distance);
        // pull in at once (never show the inside of a wall), ease back out
        tp.camera_distance = if want < tp.camera_distance || pinned || tour.active { want } else { (tp.camera_distance + 6.0 * dt).min(want) };
        for c in children.iter() {
            if let Ok(mut ct) = cams.get_mut(c) {
                ct.translation = pivot_local + back_local * tp.camera_distance;
                ct.rotation = Quat::from_rotation_x(w.pitch);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_follows_the_back_but_not_a_body_coming_at_it() {
        // body turned 90 degrees left of the camera: the yaw eases toward it and never overshoots
        let mut yaw = 0.0f32;
        for _ in 0..600 {
            yaw += follow_step(1.5, yaw, 1.6, 1.0 / 60.0);
        }
        assert!((yaw - 1.5).abs() < 0.02 && yaw <= 1.5, "{yaw}");
        // across the +-pi seam it takes the short way
        assert!(follow_step(-3.0, 3.0, 1.6, 0.016) > 0.0);
        // running at the camera (175 degrees) or already behind: no swing
        assert_eq!(follow_step(175f32.to_radians(), 0.0, 1.6, 0.016), 0.0);
        assert_eq!(follow_step(0.3, 0.3, 1.6, 0.016), 0.0);
    }

    #[test]
    fn camera_stops_at_footprints() {
        let gt = GlobalTransform::from(Transform::from_xyz(0.0, 0.0, 3.0));
        let from = Vec3::new(0.0, 1.4, 0.0);
        // a trunk 3 m behind the player on the camera ray
        let t = footprint_hit(from, Vec3::Z, &Collider::Circle(0.5), &gt).unwrap();
        assert!((t - 2.5).abs() < 1e-4, "{t}");
        // beside the ray: no hit; behind the start: no hit
        assert!(footprint_hit(from + Vec3::X, Vec3::Z, &Collider::Circle(0.5), &gt).is_none());
        assert!(footprint_hit(from, Vec3::NEG_Z, &Collider::Circle(0.5), &gt).is_none());
        // a wall rotated 90°: half extents (2, 0.2) become (0.2, 2) in world
        let wall = GlobalTransform::from(Transform::from_xyz(4.0, 0.0, 0.0).with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2)));
        let t = footprint_hit(from, Vec3::X, &Collider::Rect(Vec2::new(2.0, 0.2)), &wall).unwrap();
        assert!((t - 3.8).abs() < 1e-3, "{t}");
        // pitched ray: the distance is along the 3D ray
        let dir = Vec3::new(0.0, 0.6, 0.8);
        let t = footprint_hit(from, dir, &Collider::Circle(0.5), &gt).unwrap();
        assert!((t - 2.5 / 0.8).abs() < 1e-3, "{t}");
        // starting inside a footprint: ignored (the player is pushed out by the walker, not the camera)
        assert!(footprint_hit(Vec3::new(0.0, 1.0, 3.1), Vec3::Z, &Collider::Circle(0.5), &gt).is_none());
    }

    #[test]
    fn camera_stays_above_the_ground() {
        // a slope rising toward +Z: 1 m up per 2 m
        let pts: Vec<Vec3> = (0..9).flat_map(|j| (0..9).map(move |i| Vec3::new(i as f32 * 2.0 - 8.0, (j as f32 * 2.0 - 8.0) * 0.5, j as f32 * 2.0 - 8.0))).collect();
        let g = Heightfield::from_points(&pts, 9);
        let from = Vec3::new(0.0, g.height(0.0, 0.0) + 1.45, 0.0);
        // level ray backwards up the slope: ground reaches pivot height - clearance after (1.45 - 0.3) / 0.5 = 2.3 m
        let d = ground_hit(&g, from, Vec3::Z, 6.0);
        assert!((d - 2.3).abs() < 0.05, "{d}");
        // down the slope nothing is in the way
        assert_eq!(ground_hit(&g, from, Vec3::NEG_Z, 6.0), 6.0);
    }

    #[test]
    fn turning_takes_the_short_way() {
        let a = turn_toward(3.0, -3.0, 10.0);
        assert!((a - (std::f32::consts::TAU - 3.0)).abs() < 1e-4, "{a}");
        assert!((turn_toward(0.0, 1.0, 0.25) - 0.25).abs() < 1e-6);
    }
}
