//! How the player and the [`crate::Mover`]s stand and move (decision 0035): on the terrain, and on every solid body
//! of the game: floors above floors, stairs, bridges, crates, lifts.
//!
//! The body is a capsule whose lower end floats one step height above the feet, so stairs and kerbs pass under it
//! and walls stop it. What the feet stand on is found by rays going down. Rapier holds the solids
//! (`Body::fixed()`, `Body::kinematic()`, `SolidMesh`; dynamic bodies carry but do not block: they are pushed).
//! Without solids in the scene none of its queries run and the walk is the terrain walk it always was.

use crate::walker::Walker;
use crate::world::{Collider, Heightfield, WalkArea};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use we_physics::rapier3d::dynamics::RigidBodyHandle;
use we_physics::rapier3d::geometry::{Capsule, Collider as RCollider, ColliderHandle, Ray};
use we_physics::rapier3d::math::Pose;
use we_physics::rapier3d::parry::query::{ShapeCastOptions, contact};
use we_physics::rapier3d::pipeline::QueryFilter;
use we_physics::world::{collider_entity, collider_is_walker};

/// Steepest floor one can stand on: 50 degrees from level.
const FLOOR_Y: f32 = 0.643;
/// Longest move resolved at once, m: a step up is looked for this often.
const CHUNK: f32 = 0.15;
/// Kept free around the body, m.
const SKIN: f32 = 0.01;
/// A jump still works this long after running off an edge, s.
const COYOTE: f32 = 0.1;
/// Falling this far below the last floor, m, puts the body back there.
const LOST: f32 = 60.0;
/// Speed on slopes too steep to stand on, m/s.
const SLIDE: f32 = 3.0;

/// Where a [`Walker`] or [`crate::Mover`] stands (the engine writes it, the game reads it).
#[derive(Component, Clone, Copy, Debug)]
pub struct Footing {
    pub grounded: bool,
    /// The body under the feet; `None` = the terrain, or in the air.
    pub floor: Option<Entity>,
    /// m/s, + = up.
    pub vertical_speed: f32,
    /// Feet above what is below them, m (0 on the ground).
    pub altitude: f32,
    /// Eases the camera over steps, m.
    pub(crate) eye_offset: f32,
    platform: Option<(RigidBodyHandle, Pose)>,
    placed: bool,
    air_time: f32,
    slide: Vec2,
    safe: Vec3,
    last: Vec3,
}

impl Default for Footing {
    fn default() -> Self {
        Footing { grounded: true, floor: None, vertical_speed: 0.0, altitude: 0.0, eye_offset: 0.0, platform: None, placed: false, air_time: 0.0, slide: Vec2::ZERO, safe: Vec3::ZERO, last: Vec3::ZERO }
    }
}

impl Footing {
    /// The body was put somewhere (a pose, a respawn): find the floor there anew instead of falling to it.
    pub(crate) fn replace(&mut self) {
        self.placed = false;
    }
}

/// The size of a walking body.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Frame {
    pub radius: f32,
    pub height: f32,
    pub step: f32,
}

/// One frame's wish.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Wish {
    /// Horizontal move, m.
    pub delta: Vec2,
    /// Start a jump of this height, m.
    pub jump: Option<f32>,
    pub gravity: f32,
    pub dt: f32,
}

#[derive(Clone, Copy, Debug)]
struct Support {
    y: f32,
    normal: Vec3,
    body: Option<ColliderHandle>,
}

/// Everything a walking body can stand on or bump into.
#[derive(SystemParam)]
pub(crate) struct Solids<'w, 's> {
    pub ground: Option<Res<'w, Heightfield>>,
    pub area: Res<'w, WalkArea>,
    pub footprints: Query<'w, 's, (&'static Collider, &'static GlobalTransform), Without<Walker>>,
    physics: Option<Res<'w, we_physics::Physics>>,
}

fn solid(_: ColliderHandle, c: &RCollider) -> bool {
    // no parent: the terrain and `Collider` footprints, both handled without rapier
    c.parent().is_some() && !collider_is_walker(c)
}

impl Solids<'_, '_> {
    /// The rapier world, if the game has any solid body in it.
    fn world(&self) -> Option<&we_physics::rapier3d::pipeline::PhysicsWorld> {
        let w = &self.physics.as_ref()?.rapier;
        w.bodies.iter().any(|(_, b)| b.colliders().iter().any(|c| w.colliders.get(*c).is_some_and(|c| !collider_is_walker(c)))).then_some(w)
    }

    /// Moves a body standing at `feet`; returns where it stands now.
    pub(crate) fn advance(&self, feet: Vec3, f: &Frame, s: &mut Footing, wish: Wish) -> Vec3 {
        let world = self.world();
        let dt = wish.dt;
        let mut p = feet;
        // moved by the game or a pose since the last frame: a new place, not a fall
        if !s.placed || p.distance_squared(s.last) > 1.0 {
            // `Walker::at(x, z)` leaves y at 0: "on the terrain"
            if let Some(g) = &self.ground
                && p.y == 0.0
            {
                p.y = g.height(p.x, p.z);
            }
            if let Some(b) = self.support(world, p, f, p.y) {
                p.y = b.y;
            }
            *s = Footing { placed: true, safe: p, ..default() };
        }
        // a lift or a turning platform takes along whoever stands on it
        if let (Some(w), Some((h, was))) = (world, s.platform)
            && let Some(b) = w.bodies.get(h)
            && *b.position() != was
        {
            p = *b.position() * (was.inverse() * p);
        }
        if s.grounded && let Some(j) = wish.jump.filter(|j| *j > 0.0) {
            s.vertical_speed = (2.0 * wish.gravity * j).sqrt();
            s.grounded = false;
            s.air_time = COYOTE;
        } else if s.air_time < COYOTE && s.vertical_speed <= 0.0 && let Some(j) = wish.jump.filter(|j| *j > 0.0) {
            s.vertical_speed = (2.0 * wish.gravity * j).sqrt();
            s.air_time = COYOTE;
        }
        if let Some(w) = world {
            p = push_out_of_solids(w, p, f);
        }
        let delta = wish.delta + s.slide * dt;
        let n = (delta.length() / CHUNK).ceil().max(1.0);
        for _ in 0..n as u32 {
            let d = delta / n;
            p = [d, Vec2::new(d.x, 0.0), Vec2::new(0.0, d.y)].into_iter().find_map(|d| self.shift(world, p, d, f, s)).unwrap_or(p);
        }
        // vertical
        let below = self.support(world, p, f, p.y);
        let mut on = None;
        if s.grounded {
            match below {
                // the terrain never lets go on a slope a body can stand on; solids: one step down at most
                Some(b) if p.y - b.y <= f.step.max(CHUNK * 1.2) => {
                    if b.body.is_some() && (b.y - p.y).abs() > 0.03 {
                        s.eye_offset += p.y - b.y;
                    }
                    p.y = b.y;
                    on = Some(b);
                }
                Some(_) => s.grounded = false,
                None if self.ground.is_some() || world.is_some() => s.grounded = false,
                None => {} // an empty world: stand where you were put
            }
        }
        if !s.grounded && on.is_none() {
            s.air_time += dt;
            s.vertical_speed = (s.vertical_speed - wish.gravity * dt).max(-50.0);
            let mut dy = s.vertical_speed * dt;
            if dy > 0.0 && let Some(w) = world && let Some(free) = headroom(w, p, f, dy) {
                dy = free;
                s.vertical_speed = 0.0;
            }
            p.y += dy;
            match below {
                Some(b) if p.y <= b.y && s.vertical_speed <= 0.0 => {
                    p.y = b.y;
                    on = Some(b);
                }
                None if self.ground.is_none() && world.is_none() && p.y <= s.safe.y && s.vertical_speed <= 0.0 => {
                    p.y = s.safe.y;
                    s.grounded = true;
                }
                _ => {}
            }
        }
        s.slide = Vec2::ZERO;
        s.floor = None;
        s.platform = None;
        if let Some(b) = on {
            // steep solids do not hold a body; the terrain always did, and does
            s.grounded = b.body.is_none() || b.normal.y >= FLOOR_Y;
            s.vertical_speed = 0.0;
            if s.grounded {
                s.air_time = 0.0;
            } else {
                s.slide = b.normal.xz().normalize_or_zero() * SLIDE;
            }
            let mut firm = s.grounded;
            if let (Some(w), Some(h)) = (world, b.body)
                && let Some(c) = w.colliders.get(h)
                && let Some((h, body)) = c.parent().and_then(|h| Some((h, w.bodies.get(h)?)))
            {
                s.floor = collider_entity(c);
                s.platform = body.is_kinematic().then(|| (h, *body.position()));
                firm &= body.is_fixed();
            }
            if firm {
                s.safe = p;
            }
        } else if s.grounded {
            s.air_time = 0.0;
        }
        s.altitude = if s.grounded { 0.0 } else { below.map_or(p.y - s.safe.y, |b| p.y - b.y).max(0.0) };
        if p.y < s.safe.y - LOST {
            p = s.safe;
            s.replace();
        }
        s.eye_offset *= (-12.0 * dt).exp();
        if s.eye_offset.abs() < 1e-3 {
            s.eye_offset = 0.0;
        }
        s.last = p;
        p
    }

    /// Tries one horizontal piece of the move; `None` = that way is closed (deep water, no headroom on the step).
    fn shift(&self, world: Option<&we_physics::rapier3d::pipeline::PhysicsWorld>, p: Vec3, d: Vec2, f: &Frame, s: &mut Footing) -> Option<Vec3> {
        if d == Vec2::ZERO && world.is_none() {
            // standing still: footprints may still have moved into the body
            return Some(self.keep_inside(p, f));
        }
        let mut q = self.keep_inside(p + Vec3::new(d.x, 0.0, d.y), f);
        if let Some(w) = world {
            q = slide(w, p, q - p, f);
        }
        let b = self.support(world, q, f, p.y);
        if let (Some(g), Some(min)) = (&self.ground, self.area.min_ground)
            && b.is_none_or(|b| b.body.is_none())
            && g.height(q.x, q.z) < min
            && g.height(q.x, q.z) < g.height(p.x, p.z) + 1e-4
        {
            return None;
        }
        // climb or descend with every piece, so that a fast run up the stairs meets each step
        if s.grounded && let Some(b) = b && b.normal.y >= FLOOR_Y && q.y - b.y <= f.step {
            let up = b.y - q.y;
            if up > 0.02 && world.is_some_and(|w| blocked(w, Vec3 { y: b.y, ..q }, f)) {
                return None;
            }
            if b.body.is_some() && up.abs() > 0.03 {
                s.eye_offset -= up;
            }
            q.y = b.y;
        }
        Some(q)
    }

    /// Out of the footprints, inside the walk area.
    fn keep_inside(&self, p: Vec3, f: &Frame) -> Vec3 {
        let mut q = crate::walker::resolve(p.xz(), f.radius, &self.footprints);
        if let Some(g) = &self.ground {
            let (lo, hi) = g.bounds();
            let m = Vec2::splat(self.area.margin);
            q = q.clamp(lo + m, (hi - m).max(lo + m));
        }
        Vec3::new(q.x, p.y, q.y)
    }

    /// The floor under a body at `p` whose feet were at `from_y`: the highest thing not above one step.
    fn support(&self, world: Option<&we_physics::rapier3d::pipeline::PhysicsWorld>, p: Vec3, f: &Frame, from_y: f32) -> Option<Support> {
        let terrain = self.ground.as_ref().map(|g| Support { y: g.height(p.x, p.z), normal: Vec3::Y, body: None });
        let Some(w) = world else { return terrain };
        let top = from_y + f.step;
        // from inside the capsule's lower end, where nothing solid can be
        let start = top + 0.2 * f.radius;
        let cast = |x: f32, z: f32| {
            let filter = QueryFilter::default().exclude_sensors().predicate(&solid);
            let ray = Ray::new(Vec3::new(p.x + x, start, p.z + z), Vec3::NEG_Y);
            let (h, hit) = w.cast_ray_and_get_normal(&ray, LOST + 20.0, true, filter)?;
            let y = start - hit.time_of_impact;
            (hit.time_of_impact > 1e-4 && y <= top + 1e-3).then_some(Support { y, normal: hit.normal, body: Some(h) })
        };
        let near = |b: &Support| from_y - b.y <= f.step;
        let mut best = cast(0.0, 0.0);
        if !best.as_ref().is_some_and(near) && !terrain.as_ref().is_some_and(near) {
            // the middle of the body is over a gap or past an edge: the rest of the sole may still hold
            let r = 0.6 * f.radius;
            for (x, z) in [(r, 0.0), (-r, 0.0), (0.0, r), (0.0, -r)] {
                if let Some(b) = cast(x, z)
                    && best.is_none_or(|a| b.y > a.y)
                {
                    best = Some(b);
                }
            }
        }
        match (best, terrain) {
            (Some(b), Some(t)) => Some(if b.y >= t.y { b } else { t }),
            (b, t) => b.or(t),
        }
    }
}

/// The body without its lowest step: shape and centre for feet at `p`.
fn upper(p: Vec3, f: &Frame) -> (Capsule, Pose) {
    let len = (f.height - f.step).max(2.0 * f.radius + 0.02);
    let half = 0.5 * len - f.radius;
    (Capsule::new_y(half, f.radius), Pose::from_translation(p + Vec3::Y * (f.step + 0.5 * len)))
}

fn walls<'a>() -> QueryFilter<'a> {
    QueryFilter::exclude_dynamic().exclude_sensors().predicate(&solid)
}

fn blocked(w: &we_physics::rapier3d::pipeline::PhysicsWorld, p: Vec3, f: &Frame) -> bool {
    let (c, at) = upper(p, &Frame { radius: f.radius - SKIN, height: f.height - SKIN, ..*f });
    w.intersect_shape(at, &c, walls()).next().is_some()
}

/// How far up the body can go if less than `dy`.
fn headroom(w: &we_physics::rapier3d::pipeline::PhysicsWorld, p: Vec3, f: &Frame, dy: f32) -> Option<f32> {
    let (c, at) = upper(p, f);
    let o = ShapeCastOptions { max_time_of_impact: 1.0, target_distance: SKIN, stop_at_penetration: false, compute_impact_geometry_on_penetration: true };
    let (_, hit) = w.cast_shape(&at, Vec3::Y * dy, &c, o, walls())?;
    // brushing a wall is not a ceiling
    (hit.normal1.y < -0.3).then_some(dy * hit.time_of_impact)
}

/// Moves along `d` (horizontal), sliding along what is in the way.
fn slide(w: &we_physics::rapier3d::pipeline::PhysicsWorld, from: Vec3, d: Vec3, f: &Frame) -> Vec3 {
    let (mut p, mut left) = (from, d);
    let o = ShapeCastOptions { max_time_of_impact: 1.0, target_distance: SKIN, stop_at_penetration: false, compute_impact_geometry_on_penetration: true };
    let mut first: Option<Vec3> = None;
    for _ in 0..4 {
        if left.length_squared() < 1e-10 {
            break;
        }
        let (c, at) = upper(p, f);
        let Some((_, hit)) = w.cast_shape(&at, left, &c, o, walls()) else {
            return p + left;
        };
        p += left * hit.time_of_impact;
        left *= 1.0 - hit.time_of_impact;
        // out of the obstacle, level
        let n = Vec3::new(hit.normal1.x, 0.0, hit.normal1.z).normalize_or_zero();
        if n == Vec3::ZERO {
            break;
        }
        left -= n * left.dot(n).min(0.0);
        // an inner corner: only along the edge between the two walls, which is no way at all when level
        if first.is_some_and(|a| left.dot(a) < -1e-6) {
            break;
        }
        first = Some(n);
    }
    p
}

/// A door swung into the body, a lift came up beside it: move out, level.
fn push_out_of_solids(w: &we_physics::rapier3d::pipeline::PhysicsWorld, p: Vec3, f: &Frame) -> Vec3 {
    let mut p = p;
    for _ in 0..4 {
        let (c, at) = upper(p, f);
        let mut out = Vec3::ZERO;
        for (_, o) in w.intersect_shape(at, &c, walls()) {
            if let Ok(Some(k)) = contact(&at, &c, o.position(), o.shape(), 0.0) {
                let n = Vec3::new(k.normal2.x, 0.0, k.normal2.z);
                // mostly from above or below: not something a step aside solves
                if n.length_squared() > 0.1 && -k.dist > out.length() {
                    out = n.normalize() * (-k.dist / n.length() + SKIN);
                }
            }
        }
        if out == Vec3::ZERO {
            break;
        }
        p += out;
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_physics::{Body, PhysMaterial, PhysicsClock, PhysicsPlugin, Shape};

    const DT: f32 = 1.0 / 60.0;
    const MAN: Frame = Frame { radius: 0.35, height: 1.75, step: 0.35 };

    #[derive(Resource)]
    struct Man {
        at: Vec3,
        foot: Footing,
        go: Vec2,
        jump: bool,
        dt: f32,
    }

    /// A world with this terrain (if any) and these fixed boxes (centre, half size); the man stands at `at`.
    fn world(ground: Option<Heightfield>, at: Vec3, boxes: &[(Vec3, Vec3)]) -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default(), TransformPlugin)).init_asset::<Mesh>();
        app.add_plugins(PhysicsPlugin { governor: false, ..default() });
        app.insert_resource(PhysicsClock { fixed_frame_dt: Some(DT), ..default() });
        app.init_resource::<WalkArea>();
        if let Some(g) = ground {
            app.insert_resource(g);
        }
        for (c, h) in boxes {
            app.world_mut().spawn((Transform::from_translation(*c), Body::fixed(), Shape::Box(*h)));
        }
        app.update();
        app.update();
        app.insert_resource(Man { at, foot: default(), go: Vec2::ZERO, jump: false, dt: DT });
        app.add_systems(PostUpdate, |s: Solids, mut m: ResMut<Man>| {
            let m = &mut *m;
            let wish = Wish { delta: m.go * m.dt, jump: m.jump.then_some(0.9), gravity: 18.0, dt: m.dt };
            m.at = s.advance(m.at, &MAN, &mut m.foot, wish);
            m.jump = false;
        });
        app.update();
        app
    }

    fn walk(app: &mut App, go: Vec2, seconds: f32) -> Vec3 {
        let dt = app.world().resource::<Man>().dt;
        app.world_mut().resource_mut::<Man>().go = go;
        for _ in 0..(seconds / dt).round() as usize {
            app.update();
        }
        app.world().resource::<Man>().at
    }

    fn flat() -> Option<Heightfield> {
        Some(Heightfield::flat(0.0, 40.0))
    }

    /// Ten steps of 20 cm along +X from x = 1, a floor at 2 m behind them, and a wall at its far end.
    fn stairs() -> Vec<(Vec3, Vec3)> {
        let mut v: Vec<_> = (0..10).map(|i| (Vec3::new(1.15 + 0.3 * i as f32, 0.1 * (i + 1) as f32, 0.0), Vec3::new(0.15, 0.1 * (i + 1) as f32, 1.0))).collect();
        v.push((Vec3::new(6.5, 1.9, 0.0), Vec3::new(2.5, 0.1, 3.0)));
        v.push((Vec3::new(9.1, 3.0, 0.0), Vec3::new(0.1, 1.2, 3.0)));
        v
    }

    #[test]
    fn stairs_up_along_the_floor_to_the_wall_and_down_again() {
        for (dt, speed) in [(DT, 2.2), (DT, 5.0), (0.1, 5.0)] {
            let mut app = world(flat(), Vec3::ZERO, &stairs());
            app.world_mut().resource_mut::<Man>().dt = dt;
            let up = walk(&mut app, Vec2::X * speed, 12.0 / speed);
            assert!((up.y - 2.0).abs() < 1e-3, "dt {dt}, {speed} m/s: {up}");
            assert!((up.x - 8.65).abs() < 0.03, "stopped by the wall: {up}");
            let foot = app.world().resource::<Man>().foot;
            assert!(foot.grounded && foot.floor.is_some());
            let mut lowest_grounded = true;
            app.world_mut().resource_mut::<Man>().go = Vec2::NEG_X * speed;
            for _ in 0..(9.5 / speed / dt) as usize {
                app.update();
                lowest_grounded &= app.world().resource::<Man>().foot.grounded;
            }
            let down = app.world().resource::<Man>().at;
            assert!(down.y.abs() < 1e-3 && down.x < 1.0, "dt {dt}: {down}");
            assert!(lowest_grounded, "walking down stairs is not falling (dt {dt}, {speed} m/s)");
        }
    }

    #[test]
    fn a_floor_above_a_floor() {
        let slab = [(Vec3::new(5.0, 2.6, 0.0), Vec3::new(5.0, 0.1, 5.0))];
        let mut app = world(flat(), Vec3::new(-1.0, 0.0, 0.0), &slab);
        let under = walk(&mut app, Vec2::X * 3.0, 2.0);
        assert!(under.y.abs() < 1e-3 && under.x > 4.5, "{under}");
        let mut app = world(flat(), Vec3::new(5.0, 2.8, 0.0), &slab);
        let over = walk(&mut app, Vec2::X * 1.0, 1.0);
        assert!((over.y - 2.7).abs() < 1e-3, "{over}");
    }

    #[test]
    fn walls_stop_and_slide_at_any_frame_rate() {
        let wall = [(Vec3::new(2.0, 1.5, 0.0), Vec3::new(0.05, 1.5, 20.0))];
        for dt in [1.0 / 120.0, DT, 0.1] {
            let mut app = world(flat(), Vec3::ZERO, &wall);
            app.world_mut().resource_mut::<Man>().dt = dt;
            let p = walk(&mut app, Vec2::new(8.0, 1.0), 3.0);
            assert!((p.x - 1.6).abs() < 0.03, "dt {dt}: {p}");
            assert!((p.z - 3.0).abs() < 0.2, "slides along: {p}");
        }
        // an inner corner holds
        let corner = [wall[0], (Vec3::new(0.0, 1.5, 2.0), Vec3::new(20.0, 1.5, 0.05))];
        let mut app = world(flat(), Vec3::ZERO, &corner);
        let p = walk(&mut app, Vec2::new(5.0, 4.0), 3.0);
        assert!((p.x - 1.6).abs() < 0.03 && (p.z - 1.6).abs() < 0.03, "{p}");
    }

    #[test]
    fn a_low_beam_blocks_and_a_doorway_lets_through() {
        let beam = [(Vec3::new(2.0, 1.5, 0.0), Vec3::new(0.1, 0.3, 5.0))];
        let p = walk(&mut world(flat(), Vec3::ZERO, &beam), Vec2::X * 2.0, 3.0);
        assert!(p.x < 1.7, "{p}");
        // 0.9 m wide, 2 m high
        let door = [(Vec3::new(2.0, 1.5, 2.45), Vec3::new(0.1, 1.5, 2.0)), (Vec3::new(2.0, 1.5, -2.45), Vec3::new(0.1, 1.5, 2.0)), (Vec3::new(2.0, 2.5, 0.0), Vec3::new(0.1, 0.5, 0.45))];
        let p = walk(&mut world(flat(), Vec3::ZERO, &door), Vec2::X * 2.0, 3.0);
        assert!(p.x > 5.0, "{p}");
    }

    #[test]
    fn a_bridge_crosses_the_water() {
        // a basin 4 m wide: ground at -2 between x = 3 and x = 7, no way below -0.5
        let pts: Vec<Vec3> = (0..41 * 41).map(|k| Vec3::new((k % 41) as f32 * 0.5 - 5.0, 0.0, (k / 41) as f32 * 0.5 - 10.0)).map(|p| Vec3 { y: if (3.0..=7.0).contains(&p.x) { -2.0 } else { 0.0 }, ..p }).collect();
        let lake = || Some(Heightfield::from_points(&pts, 41));
        let area = WalkArea { margin: 0.5, min_ground: Some(-0.5) };
        let mut app = world(lake(), Vec3::ZERO, &[]);
        app.insert_resource(area);
        let p = walk(&mut app, Vec2::X * 3.0, 4.0);
        assert!(p.x < 3.1, "the shore holds: {p}");
        let mut app = world(lake(), Vec3::ZERO, &[(Vec3::new(5.0, 0.1, 0.0), Vec3::new(3.0, 0.1, 1.0))]);
        app.insert_resource(area);
        let p = walk(&mut app, Vec2::X * 3.0, 4.0);
        assert!(p.x > 9.0 && p.y.abs() < 1e-3, "over the bridge: {p}");
    }

    #[test]
    fn jumps_onto_a_crate_and_falls_off_it() {
        let mut app = world(flat(), Vec3::ZERO, &[(Vec3::new(2.0, 0.4, 0.0), Vec3::new(1.0, 0.4, 1.0))]);
        let p = walk(&mut app, Vec2::X * 2.0, 1.0);
        assert!(p.x < 0.7 && p.y == 0.0, "80 cm is not a step: {p}");
        app.world_mut().resource_mut::<Man>().jump = true;
        let p = walk(&mut app, Vec2::X * 2.0, 0.7);
        assert!((p.y - 0.8).abs() < 1e-3, "{p}");
        let mut top = 0.0f32;
        for _ in 0..90 {
            app.update();
            top = top.max(app.world().resource::<Man>().foot.altitude);
        }
        let m = app.world().resource::<Man>();
        assert!(m.at.x > 3.0 && m.at.y.abs() < 1e-3 && m.foot.grounded, "{:?}", m.at);
        assert!(top > 0.5, "fell through the air, was not snapped down: {top}");
    }

    #[test]
    fn jump_height_and_ceiling() {
        let apex = |boxes: &[(Vec3, Vec3)]| {
            let mut app = world(flat(), Vec3::ZERO, boxes);
            app.world_mut().resource_mut::<Man>().jump = true;
            let mut top = 0.0f32;
            for _ in 0..60 {
                app.update();
                top = top.max(app.world().resource::<Man>().at.y);
            }
            assert_eq!(app.world().resource::<Man>().at.y, 0.0);
            top
        };
        assert!((0.8..0.95).contains(&apex(&[])), "{}", apex(&[]));
        let low = apex(&[(Vec3::new(0.0, 2.35, 0.0), Vec3::new(2.0, 0.1, 2.0))]);
        assert!((0.4..=0.5).contains(&low), "ceiling at 2.25, man 1.75: {low}");
    }

    #[test]
    fn slopes_up_to_50_degrees() {
        for (deg, climbs) in [(30.0f32, true), (45.0, true), (60.0, false)] {
            let mut app = world(flat(), Vec3::ZERO, &[]);
            // a plank rising along +X from the ground at x = 1
            let rot = Quat::from_rotation_z(deg.to_radians());
            app.world_mut().spawn((Transform::from_translation(Vec3::new(1.0, 0.0, 0.0) + rot * Vec3::new(3.0, -0.1, 0.0)).with_rotation(rot), Body::fixed(), Shape::Box(Vec3::new(3.0, 0.1, 1.0))));
            let p = walk(&mut app, Vec2::X * 2.0, 1.4);
            assert_eq!(p.y > 0.8, climbs, "{deg} degrees: {p}");
        }
    }

    #[test]
    fn a_lift_and_a_ferry_carry() {
        let mut app = world(flat(), Vec3::new(0.0, 0.0, 0.0), &[]);
        let lift = app.world_mut().spawn((Transform::from_xyz(0.0, 0.05, 0.0), Body::kinematic(), Shape::Box(Vec3::new(1.0, 0.05, 1.0)))).id();
        walk(&mut app, Vec2::ZERO, 0.1);
        for _ in 0..120 {
            let mut t = app.world_mut().get_mut::<Transform>(lift).unwrap();
            t.translation += Vec3::new(0.02, 0.03, 0.0);
            app.update();
        }
        let p = walk(&mut app, Vec2::ZERO, 0.1);
        assert!((p.y - 3.7).abs() < 0.02 && (p.x - 2.4).abs() < 0.05, "{p}");
        assert_eq!(app.world().resource::<Man>().foot.floor, Some(lift));
    }

    #[test]
    fn a_closing_door_pushes_out() {
        let mut app = world(flat(), Vec3::ZERO, &[]);
        let door = app.world_mut().spawn((Transform::from_xyz(-1.0, 1.0, 0.0), Body::kinematic(), Shape::Box(Vec3::new(0.05, 1.0, 1.0)))).id();
        for _ in 0..60 {
            app.world_mut().get_mut::<Transform>(door).unwrap().translation.x += 0.02;
            app.update();
        }
        let p = walk(&mut app, Vec2::ZERO, 0.1);
        assert!((0.55..0.7).contains(&p.x), "{p}");
    }

    #[test]
    fn stands_on_a_loose_crate_and_comes_back_from_the_void() {
        let mut app = world(None, Vec3::new(0.0, 1.0, 0.0), &[(Vec3::new(0.0, -0.5, 0.0), Vec3::new(4.0, 0.5, 4.0))]);
        app.world_mut().spawn((Transform::from_xyz(2.0, 0.15, 0.0), Body::rigid(), Shape::Box(Vec3::new(0.5, 0.15, 0.5)), PhysMaterial::WOOD));
        let p = walk(&mut app, Vec2::X * 2.0, 1.0);
        assert!((p.y - 0.3).abs() < 0.02, "on the crate: {p}");
        let mut void = false;
        for _ in 0..400 {
            app.update();
            void |= app.world().resource::<Man>().at.y < -30.0;
        }
        app.world_mut().resource_mut::<Man>().go = Vec2::ZERO;
        assert!(void, "no terrain: off the edge is down");
        for _ in 0..300 {
            app.update();
        }
        let p = app.world().resource::<Man>().at;
        assert!(p.y.abs() < 0.31 && p.x < 4.5, "back at the last firm floor: {p}");
    }

    #[test]
    fn terrain_alone_is_followed_exactly() {
        let hills: Vec<Vec3> = (0..81 * 81).map(|k| ((k % 81) as f32 - 40.0, (k / 81) as f32 - 40.0)).map(|(x, z)| Vec3::new(x, (x * 0.4).sin() * 3.0 - 5.0, z)).collect();
        let g = Heightfield::from_points(&hills, 81);
        let mut app = world(Some(g.clone()), Vec3::new(-20.0, 0.0, 0.0), &[]);
        app.world_mut().resource_mut::<Man>().dt = 0.05;
        app.world_mut().resource_mut::<Man>().go = Vec2::new(5.0, 1.0);
        for _ in 0..120 {
            app.update();
            let m = app.world().resource::<Man>();
            assert!((m.at.y - g.height(m.at.x, m.at.z)).abs() < 1e-3 && m.foot.grounded, "{}", m.at);
        }
    }
}
