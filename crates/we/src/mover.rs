//! [`Mover`]: the simplest way to make a non-player [`Character`] (or anything) walk: set a velocity, the entity
//! moves over the [`Heightfield`] inside the [`WalkArea`], keeps out of [`Collider`] footprints, other movers and walkers, turns to face
//! where it goes and tells its `Character` how fast it moves (idle / walk / run blend).

use crate::character::Character;
use crate::config::RunConfig;
use crate::walker::Walker;
use crate::world::{Collider, Heightfield, WalkArea};
use bevy::prelude::*;

/// Ground movement for a non-player entity: `commands.spawn((Character::new("spider.glb"), Mover::new(0.5),
/// Transform::from_xyz(4.0, 0.0, -6.0)))`, then each frame `mover.velocity = toward_player * 2.0`
/// (`Vec2::ZERO` = stand). The entity's `Transform` is moved and turned for you.
#[derive(Component, Clone, Debug)]
#[require(Transform)]
pub struct Mover {
    /// Wanted ground velocity (x, z), m/s.
    pub velocity: Vec2,
    /// Body radius against footprints, walkers and other movers, m.
    pub radius: f32,
    /// How fast it turns toward its velocity, rad/s.
    pub turn_speed: f32,
    /// State (read): the speed it really moved at last frame, m/s (less than `velocity` when blocked).
    pub speed: f32,
}

impl Mover {
    pub fn new(radius: f32) -> Mover {
        Mover { velocity: Vec2::ZERO, radius, turn_speed: 8.0, speed: 0.0 }
    }
    /// Sets the velocity toward `target` (world x, z) at `speed`, stopping within `stop` metres. Returns the distance.
    pub fn go_to(&mut self, from: Vec3, target: Vec3, speed: f32, stop: f32) -> f32 {
        let d = (target - from).xz();
        let dist = d.length();
        self.velocity = if dist > stop { d / dist * speed } else { Vec2::ZERO };
        dist
    }
}

/// Pushes circle `p` (radius `r`) out of circle `q` (radius `qr`).
fn apart(p: Vec2, r: f32, q: Vec2, qr: f32) -> Vec2 {
    let d = p - q;
    let (l, min) = (d.length(), r + qr);
    if l >= min {
        p
    } else if l > 1e-5 {
        q + d / l * min
    } else {
        q + Vec2::X * min
    }
}

#[allow(clippy::type_complexity)]
pub(crate) fn drive(
    time: Res<Time>,
    cfg: Res<RunConfig>,
    ground: Option<Res<Heightfield>>,
    area: Res<WalkArea>,
    colliders: Query<(&Collider, &GlobalTransform), Without<Walker>>,
    walkers: Query<(&Walker, &Transform), Without<Mover>>,
    mut movers: Query<(Entity, &mut Mover, &mut Transform, Option<&mut Character>)>,
) {
    let dt = time.delta_secs().min(0.1);
    // a pinned pose is a still frame: movers stay where the game put them
    if dt <= 0.0 || cfg.pose.is_some() {
        return;
    }
    let others: Vec<(Entity, Vec2, f32)> = movers.iter().map(|(e, m, t, _)| (e, t.translation.xz(), m.radius)).collect();
    for (e, mut m, mut t, character) in &mut movers {
        let old = t.translation.xz();
        let mut p = old + m.velocity * dt;
        p = crate::walker::resolve(p, m.radius, &colliders);
        for (w, wt) in &walkers {
            p = apart(p, m.radius, wt.translation.xz(), w.radius);
        }
        for (other, q, r) in &others {
            if *other != e {
                // half the way each: two movers meeting head on both give
                p = p.lerp(apart(p, m.radius, *q, *r), 0.5);
            }
        }
        // the walker's rules: inside the walk area, never onto ground below `min_ground` (water)
        if let Some(g) = &ground {
            let (lo, hi) = g.bounds();
            p = p.clamp(lo + Vec2::splat(area.margin), hi - Vec2::splat(area.margin));
            if let Some(min) = area.min_ground
                && g.height(p.x, p.y) < min
            {
                let (a, b) = (Vec2::new(p.x, old.y), Vec2::new(old.x, p.y));
                p = if g.height(a.x, a.y) >= min { a } else if g.height(b.x, b.y) >= min { b } else { old };
            }
        }
        let moved = (p - old).length() / dt;
        let speed = m.speed + (moved - m.speed) * (1.0 - (-dt / 0.08).exp());
        if (speed - m.speed).abs() > 1e-4 {
            m.speed = speed;
        }
        if p != old || ground.is_some() {
            let y = ground.as_ref().map_or(t.translation.y, |g| g.height(p.x, p.y));
            let to = Vec3::new(p.x, y, p.y);
            if t.translation.distance_squared(to) > 1e-12 {
                t.translation = to;
            }
        }
        if m.velocity.length_squared() > 0.01 {
            let want = Quat::from_rotation_y(f32::atan2(-m.velocity.x, -m.velocity.y));
            let angle = t.rotation.angle_between(want);
            if angle > 1e-4 {
                t.rotation = t.rotation.slerp(want, (m.turn_speed * dt / angle).min(1.0));
            }
        }
        if let Some(mut c) = character
            && (c.speed - m.speed).abs() > 1e-3
        {
            c.speed = m.speed;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_to_stops_in_reach() {
        let mut m = Mover::new(0.4);
        let d = m.go_to(Vec3::ZERO, Vec3::new(3.0, 5.0, 4.0), 2.0, 1.0);
        assert!((d - 5.0).abs() < 1e-5 && (m.velocity - Vec2::new(1.2, 1.6)).length() < 1e-5);
        m.go_to(Vec3::ZERO, Vec3::new(0.3, 0.0, 0.4), 2.0, 1.0);
        assert_eq!(m.velocity, Vec2::ZERO);
        assert!((apart(Vec2::new(0.1, 0.0), 0.4, Vec2::ZERO, 0.5).x - 0.9).abs() < 1e-5);
        assert_eq!(apart(Vec2::new(2.0, 0.0), 0.4, Vec2::ZERO, 0.5), Vec2::new(2.0, 0.0));
    }
}
