//! The physics world resource: Rapier rigid bodies + our XPBD deformables, ground heightfield, stats.

use crate::error::PhysError;
use crate::xpbd::{Contacts, Embedding, Hit, SoftBody};
use bevy::prelude::*;
use rapier3d::dynamics::{RigidBodyHandle, RigidBodyType};
use rapier3d::geometry::ColliderHandle;
use rapier3d::math::Pose;
use rapier3d::parry::bounding_volume::Aabb;
use rapier3d::pipeline::{PhysicsWorld, QueryFilter};
use std::collections::HashMap;
use we_quality::stats::Rolling;

/// Walkable ground for physics: a height grid (row-major, `h[z * nx + x]`). The facade fills it from the
/// `Terrain` heightfield; set it yourself for a custom ground (`Ground::flat(0.0, 100.0)`).
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct Ground {
    pub nx: usize,
    pub nz: usize,
    pub min: Vec2,
    pub cell: Vec2,
    pub h: Vec<f32>,
    /// Friction / restitution of the ground surface.
    pub friction: f32,
    pub restitution: f32,
}

impl Ground {
    pub fn flat(y: f32, half: f32) -> Ground {
        Ground { nx: 2, nz: 2, min: Vec2::splat(-half), cell: Vec2::splat(2.0 * half), h: vec![y; 4], friction: 0.7, restitution: 0.1 }
    }

    pub fn grid(nx: usize, nz: usize, min: Vec2, cell: Vec2, h: Vec<f32>) -> Ground {
        assert_eq!(h.len(), nx * nz);
        Ground { nx, nz, min, cell, h, friction: 0.7, restitution: 0.1 }
    }

    fn at(&self, i: usize, j: usize) -> f32 {
        self.h[j.min(self.nz - 1) * self.nx + i.min(self.nx - 1)]
    }

    /// Height at (x, z): the same triangulation Rapier's heightfield uses (two triangles per cell).
    pub fn height(&self, x: f32, z: f32) -> f32 {
        let g = ((Vec2::new(x, z) - self.min) / self.cell).clamp(Vec2::ZERO, Vec2::new((self.nx - 1) as f32 - 1e-4, (self.nz - 1) as f32 - 1e-4));
        let (i, j) = (g.x as usize, g.y as usize);
        let (fx, fz) = (g.x - i as f32, g.y - j as f32);
        let (h00, h10, h01, h11) = (self.at(i, j), self.at(i + 1, j), self.at(i, j + 1), self.at(i + 1, j + 1));
        // bilinear (matches the facade's walker heightfield; Rapier's triangles differ by < cell curvature)
        let a = h00 + (h10 - h00) * fx;
        let b = h01 + (h11 - h01) * fx;
        a + (b - a) * fz
    }

    pub fn normal(&self, x: f32, z: f32) -> Vec3 {
        let e = self.cell.min_element() * 0.5;
        let dx = self.height(x + e, z) - self.height(x - e, z);
        let dz = self.height(x, z + e) - self.height(x, z - e);
        Vec3::new(-dx, 2.0 * e, -dz).normalize_or(Vec3::Y)
    }

    pub fn min_height(&self) -> f32 {
        self.h.iter().copied().fold(f32::MAX, f32::min)
    }

    /// Rapier heightfield collider (+ its center position).
    pub(crate) fn collider(&self) -> rapier3d::geometry::Collider {
        // parry: heights_zx column-major (i = row along z, j = column along x): data[i + j * nrows]
        let (nr, nc) = (self.nz, self.nx);
        let mut data = vec![0.0f32; nr * nc];
        for j in 0..nc {
            for i in 0..nr {
                data[i + j * nr] = self.at(j, i);
            }
        }
        let size = Vec2::new(self.cell.x * (self.nx - 1) as f32, self.cell.y * (self.nz - 1) as f32);
        let center = self.min + size * 0.5;
        let hf = rapier3d::parry::utils::Array2::new(nr, nc, data);
        rapier3d::geometry::ColliderBuilder::heightfield(hf, Vec3::new(size.x, 1.0, size.y))
            .translation(Vec3::new(center.x, 0.0, center.y))
            .friction(self.friction)
            .restitution(self.restitution)
            .build()
    }
}

/// A deformable in the world.
pub struct SoftSlot {
    pub entity: Entity,
    pub name: String,
    pub body: SoftBody,
    pub emb: Embedding,
    pub mesh: Handle<Mesh>,
    pub indices: Vec<u32>,
    /// Pins follow the entity transform (cloth); otherwise the entity follows the centroid.
    pub pinned: bool,
    /// Owner transform at spawn (rot, pos, scale): reset target.
    pub spawn: (Quat, Vec3, Vec3),
    /// Waiting for a simulation slot (over `max_deformables`) or frozen by distance.
    pub waiting: bool,
    /// [`crate::Body::gravity_scale`].
    pub gravity_scale: f32,
    pub(crate) scratch: Vec<Vec3>,
    pub(crate) normals: Vec<Vec3>,
}

/// Rapier world + deformables. `we::advanced::Physics` for raw access (raycasts: `physics.rapier.cast_ray(..)`).
#[derive(Resource, Default)]
pub struct Physics {
    pub rapier: PhysicsWorld,
    pub soft: Vec<Option<SoftSlot>>,
    pub rigid_of: HashMap<Entity, RigidBodyHandle>,
    pub ground: Option<(Ground, ColliderHandle)>,
    /// Impulses from deformable contacts, applied before the next rigid step.
    pub pending: Vec<(RigidBodyHandle, Vec3, Vec3)>,
    pub(crate) acc: f32,
    pub(crate) alpha: f32,
    /// Dynamic body poses before the last step (render interpolation).
    pub(crate) prev_pose: HashMap<RigidBodyHandle, Pose>,
    /// Solid bodies were added, moved or removed since the queries (ray and shape casts) last saw the world.
    pub(crate) queries_stale: bool,
}

/// Collider `user_data`: the entity it belongs to (bits + 1, so 0 = none, e.g. the terrain) ...
const ENTITY_MASK: u128 = u64::MAX as u128;
/// ... and whether it is a walking body (the player's capsule), which other walkers handle themselves.
const WALKER_BIT: u128 = 1 << 64;

/// Entity a collider belongs to (`None`: the terrain).
pub fn collider_entity(c: &rapier3d::geometry::Collider) -> Option<Entity> {
    ((c.user_data & ENTITY_MASK) as u64).checked_sub(1).and_then(Entity::try_from_bits)
}

pub fn collider_is_walker(c: &rapier3d::geometry::Collider) -> bool {
    c.user_data & WALKER_BIT != 0
}

/// Value for [`rapier3d::geometry::ColliderBuilder::user_data`].
pub fn collider_tag(e: Entity, walker: bool) -> u128 {
    (e.to_bits() as u128 + 1) | if walker { WALKER_BIT } else { 0 }
}

impl Physics {
    /// Fixed collider (no body) — bridges like the facade's `Collider` footprints use this.
    pub fn add_static(&mut self, collider: rapier3d::geometry::Collider) -> ColliderHandle {
        self.queries_stale = true;
        self.rapier.insert_collider(collider, None)
    }

    pub fn remove_static(&mut self, h: ColliderHandle) {
        self.queries_stale = true;
        self.rapier.remove_collider(h);
    }

    /// Kinematic body (moved with `set_next_kinematic_position`) with one collider; e.g. the walker capsule.
    pub fn add_kinematic(&mut self, pos: Vec3, collider: rapier3d::geometry::Collider) -> RigidBodyHandle {
        let rb = rapier3d::dynamics::RigidBodyBuilder::kinematic_position_based().translation(pos).build();
        self.rapier.insert(rb, collider).0
    }

    pub fn move_kinematic(&mut self, h: RigidBodyHandle, pos: Vec3, rot: Quat) {
        if let Some(b) = self.rapier.bodies.get_mut(h) {
            b.set_next_kinematic_position(Pose::from_parts(pos, rot));
        }
    }

    pub fn soft_count(&self) -> usize {
        self.soft.iter().flatten().count()
    }

    /// Deformable state of an entity (particles, plastic strain…).
    pub fn soft_body(&self, e: Entity) -> Option<&SoftBody> {
        self.soft.iter().flatten().find(|s| s.entity == e).map(|s| &s.body)
    }
}

/// Numbers for the report (`we run` → `physics`).
#[derive(Resource, Debug)]
pub struct PhysicsStats {
    /// CPU ms spent in physics per frame (all fixed steps of that frame).
    pub frame_ms: Rolling,
    /// Per-frame samples for the whole run (report p50/p95/mean over the sampling window).
    pub all_ms: Vec<f32>,
    pub last_ms: f32,
    pub rigid_ms_last: f32,
    pub soft_ms_last: f32,
    pub steps_last_frame: u32,
    pub rigid_total: usize,
    pub rigid_dynamic: usize,
    pub rigid_awake: usize,
    pub colliders: usize,
    pub soft_total: usize,
    pub soft_active: usize,
    pub soft_asleep: usize,
    pub soft_waiting: usize,
    pub particles: usize,
    pub constraints: usize,
    pub contacts: u32,
    pub max_plastic: f32,
    /// New errors/warnings since the facade last drained them.
    pub new_errors: Vec<PhysError>,
    pub(crate) seen: Vec<&'static str>,
    pub error_count: usize,
}

impl Default for PhysicsStats {
    fn default() -> Self {
        PhysicsStats {
            frame_ms: Rolling::new(120),
            all_ms: vec![],
            last_ms: 0.0,
            rigid_ms_last: 0.0,
            soft_ms_last: 0.0,
            steps_last_frame: 0,
            rigid_total: 0,
            rigid_dynamic: 0,
            rigid_awake: 0,
            colliders: 0,
            soft_total: 0,
            soft_active: 0,
            soft_asleep: 0,
            soft_waiting: 0,
            particles: 0,
            constraints: 0,
            contacts: 0,
            max_plastic: 0.0,
            new_errors: vec![],
            seen: vec![],
            error_count: 0,
        }
    }
}

impl PhysicsStats {
    /// Records an error; warnings of the same code are reported once.
    pub fn push(&mut self, e: PhysError) {
        self.error_count += 1;
        if !e.is_fatal() && self.seen.contains(&e.code()) {
            return;
        }
        self.seen.push(e.code());
        if e.is_fatal() {
            bevy::log::error!("{e} — hint: {}", e.hint());
        } else {
            bevy::log::warn!("{e} — hint: {}", e.hint());
        }
        self.new_errors.push(e);
    }

    /// Report JSON over samples `from..` of `all_ms` (the facade passes its sampling start).
    pub fn to_json(&self, from: usize) -> serde_json::Value {
        let mut s: Vec<f32> = self.all_ms.get(from..).unwrap_or(&[]).to_vec();
        let mean = if s.is_empty() { 0.0 } else { s.iter().sum::<f32>() / s.len() as f32 };
        s.sort_by(f32::total_cmp);
        let pct = |q: f32| s.get(((s.len().max(1) - 1) as f32 * q) as usize).map(|v| (v * 1000.0).round() / 1000.0);
        serde_json::json!({
            "step_ms": { "p50": pct(0.5), "p95": pct(0.95), "max": pct(1.0), "mean": (mean * 1000.0).round() / 1000.0, "frames": s.len() },
            "rigid": { "total": self.rigid_total, "dynamic": self.rigid_dynamic, "awake": self.rigid_awake, "colliders": self.colliders },
            "deformable": { "total": self.soft_total, "active": self.soft_active, "asleep": self.soft_asleep, "waiting": self.soft_waiting,
                             "particles": self.particles, "constraints": self.constraints, "max_plastic_strain": (self.max_plastic * 1e4).round() / 1e4 },
            "contacts": self.contacts,
            "rigid_ms_last": self.rigid_ms_last, "soft_ms_last": self.soft_ms_last,
            "errors": self.error_count,
        })
    }
}

/// Contact candidates for one deformable step: colliders near its bounds + the ground.
pub(crate) struct WorldContacts<'a> {
    pub ground: Option<&'a Ground>,
    pub cands: Vec<Cand<'a>>,
}

pub(crate) struct Cand<'a> {
    pub shape: &'a dyn rapier3d::parry::shape::Shape,
    pub pose: Pose,
    pub body: Option<u32>,
    pub inv_mass: f32,
    pub lin: Vec3,
    pub ang: Vec3,
    pub com: Vec3,
    pub friction: f32,
    pub restitution: f32,
}

impl<'a> WorldContacts<'a> {
    /// Gathers colliders around `lo..hi`; movable bodies are numbered into `bodies`.
    pub fn gather(phys: &'a Physics, lo: Vec3, hi: Vec3, bodies: &mut Vec<RigidBodyHandle>) -> WorldContacts<'a> {
        let ground_h = phys.ground.as_ref().map(|g| g.1);
        let w = &phys.rapier;
        let mut cands = vec![];
        for (h, co) in w.intersect_aabb_conservative(Aabb::new(lo, hi), QueryFilter::default()) {
            if Some(h) == ground_h || co.is_sensor() {
                continue;
            }
            let mut c = Cand { shape: co.shape(), pose: *co.position(), body: None, inv_mass: 0.0, lin: Vec3::ZERO, ang: Vec3::ZERO, com: Vec3::ZERO, friction: co.friction(), restitution: co.restitution() };
            if let Some(ph) = co.parent()
                && let Some(rb) = w.bodies.get(ph)
            {
                c.lin = rb.linvel();
                c.ang = rb.angvel();
                c.com = rb.center_of_mass();
                if rb.body_type() == RigidBodyType::Dynamic && rb.mass() > 0.0 {
                    c.inv_mass = 1.0 / rb.mass();
                    let idx = bodies.iter().position(|b| *b == ph).unwrap_or_else(|| {
                        bodies.push(ph);
                        bodies.len() - 1
                    });
                    c.body = Some(idx as u32);
                }
            }
            cands.push(c);
        }
        WorldContacts { ground: phys.ground.as_ref().map(|g| &g.0), cands }
    }
}

impl Contacts for WorldContacts<'_> {
    fn hit(&self, p: Vec3, r: f32) -> Option<Hit> {
        let mut best: Option<Hit> = None;
        if let Some(g) = self.ground {
            let h = g.height(p.x, p.z);
            let d = h + r - p.y;
            if d > 0.0 {
                let n = g.normal(p.x, p.z);
                best = Some(Hit { normal: n, depth: d * n.y, body: None, inv_mass: 0.0, vel: Vec3::ZERO, friction: g.friction, restitution: g.restitution });
            }
        }
        for c in &self.cands {
            let proj = c.shape.project_point(&c.pose, p, false);
            // triangle meshes have no reliable inside: treat them as surfaces (particles bounce off the skin)
            let solid = c.shape.as_trimesh().is_none();
            let (n, depth) = if proj.is_inside && solid {
                let d = proj.point - p;
                let l = d.length();
                if l < 1e-7 {
                    continue;
                }
                (d / l, l + r)
            } else {
                let d = p - proj.point;
                let l = d.length();
                if l >= r || l < 1e-9 {
                    continue;
                }
                (d / l, r - l)
            };
            if best.is_none_or(|b| depth > b.depth) {
                best = Some(Hit {
                    normal: n,
                    depth,
                    body: c.body,
                    inv_mass: c.inv_mass,
                    vel: c.lin + c.ang.cross(p - c.com),
                    friction: c.friction,
                    restitution: c.restitution,
                });
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ground_height_and_collider() {
        let mut h = vec![];
        for j in 0..5 {
            for i in 0..5 {
                h.push(i as f32 * 0.5 + j as f32 * 0.0);
            }
        }
        let g = Ground::grid(5, 5, Vec2::new(-10.0, -10.0), Vec2::new(5.0, 5.0), h);
        assert!((g.height(-10.0, 0.0) - 0.0).abs() < 1e-4);
        assert!((g.height(-7.5, 3.0) - 0.25).abs() < 1e-4);
        let n = g.normal(0.0, 0.0);
        assert!(n.x < 0.0 && n.y > 0.9);
        // rapier heightfield agrees at grid points (ray down)
        let mut p = Physics::default();
        p.rapier.insert_collider(g.collider(), None);
        p.rapier.step();
        let ray = rapier3d::geometry::Ray::new(Vec3::new(0.0, 50.0, 2.5), Vec3::NEG_Y);
        let (_, toi) = p.rapier.cast_ray(&ray, 100.0, true, QueryFilter::default()).unwrap();
        assert!((50.0 - toi - g.height(0.0, 2.5)).abs() < 1e-3, "{toi}");
    }

    #[test]
    fn contacts_find_rigid_ball() {
        use rapier3d::dynamics::RigidBodyBuilder;
        use rapier3d::geometry::ColliderBuilder;
        let mut p = Physics::default();
        let rb = RigidBodyBuilder::dynamic().translation(Vec3::new(1.6, 0.9, 0.0)).build();
        p.rapier.insert(rb, ColliderBuilder::ball(0.22).density(2600.0).build());
        p.rapier.step();
        let mut bodies = vec![];
        let wc = WorldContacts::gather(&p, Vec3::new(1.1, -0.1, -0.4), Vec3::new(1.9, 0.9, 0.4), &mut bodies);
        assert_eq!(wc.cands.len(), 1, "gathered");
        let y = p.rapier.bodies.iter().next().unwrap().1.translation().y;
        let h = wc.hit(Vec3::new(1.5, y - 0.15, 0.0), 0.001).expect("inside the ball");
        assert!(h.normal.y < 0.0 && h.body == Some(0) && h.inv_mass > 0.0, "{h:?}");
    }

    #[test]
    fn pole_hull_hits_only_near() {
        use rapier3d::dynamics::RigidBodyBuilder;
        let mesh = Mesh::from(Cylinder::new(0.05, 3.3));
        let pts: Vec<Vec3> = match mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap() {
            bevy::mesh::VertexAttributeValues::Float32x3(v) => v.iter().map(|p| Vec3::from(*p)).collect(),
            _ => unreachable!(),
        };
        let col = crate::systems::collider_from_mesh(&pts, &[], true).unwrap().build();
        eprintln!("shape {:?}", col.shape().shape_type());
        let mut p = Physics::default();
        let rb = RigidBodyBuilder::fixed().translation(Vec3::new(0.0, 1.65, -4.0)).build();
        p.rapier.insert(rb, col);
        p.rapier.step();
        let mut bodies = vec![];
        let wc = WorldContacts::gather(&p, Vec3::new(-1.0, 2.0, -4.1), Vec3::new(2.0, 3.3, -3.9), &mut bodies);
        for x in [0.06f32, 0.08, 0.183, 0.3, 1.0, -0.3] {
            eprintln!("x {x} hit {:?}", wc.hit(Vec3::new(x, 2.7, -4.0), 0.02).map(|h| (h.normal, h.depth)));
        }
        assert!(wc.hit(Vec3::new(0.183, 2.7, -4.0), 0.02).is_none());
    }
}
