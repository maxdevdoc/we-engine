//! What a game asks about the space around the player: who is inside a [`Zone`], what a ray hits ([`Rays`]).

use crate::mover::Mover;
use crate::snapshot::TourState;
use crate::walker::{Walker, WalkerCamera};
use crate::world::Heightfield;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use we_physics::rapier3d::geometry::{Capsule, Collider as RCollider, ColliderHandle, Ray};
use we_physics::rapier3d::math::Pose;
use we_physics::rapier3d::parry::query::RayCast;
use we_physics::rapier3d::pipeline::QueryFilter;
use we_physics::world::{collider_entity, collider_is_walker};
use we_physics::{Body, Motion};

/// A volume that notices who comes and goes: the player, [`Mover`]s and dynamic bodies. It blocks nobody.
/// `commands.spawn((Zone::cuboid(2.0, 1.5, 2.0), Transform::from_xyz(4.0, 1.5, 0.0)))`, then read [`ZoneEvent`]s,
/// or ask `zone.contains(entity)`. Turns and scales with its `Transform`; can be a child of a moving thing.
#[derive(Component, Clone, Debug)]
#[require(Transform)]
pub struct Zone {
    form: Form,
    inside: Vec<Entity>,
}

#[derive(Clone, Copy, Debug)]
enum Form {
    Box(Vec3),
    Ball(f32),
}

impl Zone {
    /// A box by half sizes, m.
    pub fn cuboid(x: f32, y: f32, z: f32) -> Zone {
        Zone { form: Form::Box(Vec3::new(x, y, z)), inside: Vec::new() }
    }
    pub fn ball(radius: f32) -> Zone {
        Zone { form: Form::Ball(radius), inside: Vec::new() }
    }
    /// Is this player, mover or body inside now?
    pub fn contains(&self, who: Entity) -> bool {
        self.inside.contains(&who)
    }
    pub fn inside(&self) -> &[Entity] {
        &self.inside
    }
    /// Does the vertical line from `feet`, `height` long, meet the zone placed at `at`?
    fn meets(&self, at: &GlobalTransform, feet: Vec3, height: f32) -> bool {
        let inv = at.affine().inverse();
        let (a, b) = (inv.transform_point3(feet), inv.transform_point3(feet + Vec3::Y * height));
        let d = b - a;
        match self.form {
            Form::Ball(r) => {
                let t = if d.length_squared() > 0.0 { (-a.dot(d) / d.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
                (a + d * t).length_squared() <= r * r
            }
            Form::Box(h) => {
                let (mut lo, mut hi) = (0.0f32, 1.0f32);
                for k in 0..3 {
                    if d[k].abs() < 1e-9 {
                        if a[k].abs() > h[k] {
                            return false;
                        }
                    } else {
                        let (t0, t1) = ((-h[k] - a[k]) / d[k], (h[k] - a[k]) / d[k]);
                        lo = lo.max(t0.min(t1));
                        hi = hi.min(t0.max(t1));
                    }
                }
                lo <= hi
            }
        }
    }
}

/// Somebody came into a [`Zone`] or left it (also by being despawned; then `who` is gone).
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZoneEvent {
    pub zone: Entity,
    pub who: Entity,
    /// `true` = came in, `false` = left.
    pub entered: bool,
}

/// After the player and physics have moved. A person counts by the line from the feet to the head, a body by its
/// centre. Nothing is sent before scene-ready or while a camera tour carries the player around.
#[allow(clippy::type_complexity)]
pub(crate) fn zones(
    mut zones: Query<(Entity, &mut Zone)>,
    global: TransformHelper,
    walkers: Query<(Entity, &Walker, &Transform)>,
    movers: Query<(Entity, &Mover, &Transform), Without<Walker>>,
    bodies: Query<(Entity, &Body, &Transform), (Without<Walker>, Without<Mover>)>,
    ready: Res<crate::report::SceneReady>,
    tour: Res<TourState>,
    mut out: MessageWriter<ZoneEvent>,
) {
    if zones.is_empty() || !ready.0 || tour.active {
        return;
    }
    let who: Vec<(Entity, Vec3, f32)> = walkers
        .iter()
        .map(|(e, w, t)| (e, t.translation, w.eye_height + 0.1))
        .chain(movers.iter().map(|(e, m, t)| (e, t.translation, m.height)))
        .chain(bodies.iter().filter(|(_, b, _)| b.motion == Motion::Dynamic).map(|(e, _, t)| (e, t.translation, 0.0)))
        .collect();
    for (zone, mut z) in &mut zones {
        let Ok(at) = global.compute_global_transform(zone) else { continue };
        let now: Vec<Entity> = who.iter().filter(|(_, feet, h)| z.meets(&at, *feet, *h)).map(|w| w.0).collect();
        if now == z.inside {
            continue;
        }
        out.write_batch(z.inside.iter().filter(|e| !now.contains(e)).map(|e| ZoneEvent { zone, who: *e, entered: false }));
        out.write_batch(now.iter().filter(|e| !z.inside.contains(e)).map(|e| ZoneEvent { zone, who: *e, entered: true }));
        z.inside = now;
    }
}

/// What a ray met first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    /// A body, a `Collider` footprint, a [`Mover`], the player; `None` = the terrain.
    pub entity: Option<Entity>,
    pub point: Vec3,
    /// Out of the surface.
    pub normal: Vec3,
    /// m from the start of the ray.
    pub distance: f32,
}

/// Rays through everything solid: shooting, picking up, "does it see me". A system parameter:
/// `fn use_key(rays: Rays, keys: Res<ButtonInput<KeyCode>>) { if let Some(hit) = rays.look(2.5) { .. } }`.
/// Deformables and drawn meshes without a [`Body`] are not hit; footprints are 20 m tall columns.
#[derive(SystemParam)]
pub struct Rays<'w, 's> {
    physics: Option<Res<'w, we_physics::Physics>>,
    ground: Option<Res<'w, Heightfield>>,
    walkers: Query<'w, 's, (Entity, &'static Walker, &'static Transform)>,
    movers: Query<'w, 's, (Entity, &'static Mover, &'static Transform), Without<Walker>>,
    cameras: Query<'w, 's, &'static GlobalTransform, With<WalkerCamera>>,
}

impl Rays<'_, '_> {
    /// First thing from `from` toward `dir` (any length) within `max` metres.
    pub fn cast(&self, from: Vec3, dir: Vec3, max: f32) -> Option<RayHit> {
        self.cast_except(None, from, dir, max)
    }

    /// The same, not hitting `skip` (who shoots, what is carried).
    pub fn cast_except(&self, skip: Option<Entity>, from: Vec3, dir: Vec3, max: f32) -> Option<RayHit> {
        let dir = dir.try_normalize()?;
        let ray = Ray::new(from, dir);
        let mut best: Option<RayHit> = None;
        let mut take = |entity: Option<Entity>, normal: Vec3, distance: f32| {
            if distance <= max && best.is_none_or(|b| distance < b.distance) {
                best = Some(RayHit { entity, point: from + dir * distance, normal, distance });
            }
        };
        if let Some(p) = &self.physics {
            // people are tested below, at their full height
            let wanted = |_: ColliderHandle, c: &RCollider| !collider_is_walker(c) && (skip.is_none() || collider_entity(c) != skip);
            let filter = QueryFilter::default().exclude_sensors().predicate(&wanted);
            if let Some((h, hit)) = p.rapier.cast_ray_and_get_normal(&ray, max, true, filter) {
                take(p.rapier.colliders.get(h).and_then(collider_entity), hit.normal, hit.time_of_impact);
            }
        } else if let Some(g) = &self.ground
            && dir.y < 0.0
        {
            // no physics plugin: at least the terrain, by steps
            let n = (max / 0.25).ceil() as u32;
            if let Some(d) = (0..=n).map(|i| (i as f32 * 0.25).min(max)).find(|d| (from + dir * *d).y <= g.height((from + dir * *d).x, (from + dir * *d).z)) {
                take(None, Vec3::Y, d);
            }
        }
        let people = self
            .walkers
            .iter()
            .map(|(e, w, t)| (e, t.translation, w.radius, w.eye_height + 0.1))
            .chain(self.movers.iter().map(|(e, m, t)| (e, t.translation, m.radius, m.height)));
        for (e, feet, r, h) in people {
            let half = (0.5 * h - r).max(0.01);
            if Some(e) != skip
                && let Some(hit) = Capsule::new_y(half, r).cast_ray_and_get_normal(&Pose::from_translation(feet + Vec3::Y * (half + r)), &ray, max, true)
            {
                take(Some(e), hit.normal, hit.time_of_impact);
            }
        }
        best
    }

    /// What the player looks at (the middle of the screen) within `max` metres of the player, in first and third
    /// person alike. Never the player.
    pub fn look(&self, max: f32) -> Option<RayHit> {
        let cam = self.cameras.iter().next()?;
        let player = self.walkers.iter().next();
        let (from, dir) = (cam.translation(), *cam.forward());
        // from behind the player's back: start level with them, or the wall behind the camera is "looked at"
        let ahead = player.map_or(0.0, |(_, w, t)| (t.translation + Vec3::Y * w.eye_height - from).dot(dir).max(0.0));
        self.cast_except(player.map(|p| p.0), from + dir * ahead, dir, max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_physics::{PhysicsClock, PhysicsPlugin, Shape};

    #[derive(Resource, Default)]
    struct Log(Vec<ZoneEvent>);

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default(), TransformPlugin)).init_asset::<Mesh>();
        app.add_plugins(PhysicsPlugin { governor: false, ..default() });
        app.insert_resource(PhysicsClock { fixed_frame_dt: Some(1.0 / 60.0), ..default() });
        app.insert_resource(crate::report::SceneReady(true)).init_resource::<TourState>().init_resource::<Log>().add_message::<ZoneEvent>();
        app.add_systems(PostUpdate, (zones, |mut r: MessageReader<ZoneEvent>, mut l: ResMut<Log>| l.0.extend(r.read().copied())).chain());
        app
    }

    fn put(app: &mut App, e: Entity, at: Vec3) {
        app.world_mut().get_mut::<Transform>(e).unwrap().translation = at;
        app.update();
    }

    #[test]
    fn a_zone_tells_once_who_came_and_left() {
        let mut app = app();
        let zone = app.world_mut().spawn((Zone::cuboid(1.0, 0.5, 1.0), Transform::from_xyz(5.0, 0.5, 0.0))).id();
        let man = app.world_mut().spawn((Mover::new(0.3), Transform::default())).id();
        app.update();
        put(&mut app, man, Vec3::new(4.5, 0.0, 0.0));
        app.update();
        assert!(app.world().get::<Zone>(zone).unwrap().contains(man));
        // on the floor above it is not inside
        put(&mut app, man, Vec3::new(5.0, 1.2, 0.0));
        put(&mut app, man, Vec3::new(5.0, 0.0, 0.0));
        app.world_mut().despawn(man);
        app.update();
        let seen: Vec<bool> = app.world().resource::<Log>().0.iter().map(|e| e.entered).collect();
        assert_eq!(seen, [true, false, true, false]);
    }

    #[test]
    fn a_falling_body_enters_a_turned_zone_and_a_ball() {
        let mut app = app();
        app.world_mut().spawn((Zone::cuboid(3.0, 0.2, 0.2), Transform::from_xyz(0.0, 0.0, 0.0).with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2))));
        app.world_mut().spawn((Zone::ball(0.5), Transform::from_xyz(0.0, -2.0, 2.0)));
        app.world_mut().spawn((Body::rigid(), Shape::Ball(0.1), Transform::from_xyz(0.0, 1.0, 2.0)));
        for _ in 0..90 {
            app.update();
        }
        let seen: Vec<bool> = app.world().resource::<Log>().0.iter().map(|e| e.entered).collect();
        assert_eq!(seen, [true, false, true, false]);
    }

    #[test]
    fn rays_meet_bodies_people_and_the_first_of_them() {
        #[derive(Resource, Default)]
        struct Hits(Vec<Option<RayHit>>);
        let mut app = app();
        app.init_resource::<Hits>();
        let wall = app.world_mut().spawn((Body::fixed(), Shape::Box(Vec3::new(0.5, 2.0, 2.0)), Transform::from_xyz(5.0, 0.0, 0.0))).id();
        let man = app.world_mut().spawn((Mover::new(0.3), Transform::from_xyz(3.0, 0.0, 0.0))).id();
        app.add_systems(PostUpdate, move |rays: Rays, mut h: ResMut<Hits>| {
            let eye = Vec3::Y;
            h.0 = vec![rays.cast(eye, Vec3::X * 7.0, 20.0), rays.cast_except(Some(man), eye, Vec3::X, 20.0), rays.cast(eye, Vec3::X, 2.0), rays.cast(eye, Vec3::ZERO, 2.0)];
        });
        app.update();
        app.update();
        let h = &app.world().resource::<Hits>().0;
        let (a, b) = (h[0].unwrap(), h[1].unwrap());
        assert_eq!((a.entity, b.entity), (Some(man), Some(wall)));
        assert!((a.distance - 2.7).abs() < 1e-3 && (b.distance - 4.5).abs() < 1e-3, "{a:?} {b:?}");
        assert!((b.normal - Vec3::NEG_X).length() < 1e-3 && (b.point.x - 4.5).abs() < 1e-3);
        assert_eq!((h[2], h[3]), (None, None));
    }
}
