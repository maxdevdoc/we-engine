//! ECS side: create bodies from components, run fixed steps, write transforms and deformed meshes back.

use crate::error::PhysError;
use crate::world::{Physics, PhysicsStats, SoftSlot, WorldContacts, collider_entity, collider_tag};
use crate::xpbd::{SoftBody, SoftKind, smooth_normals};
use crate::{Body, ColliderMesh, Deform, Gravity, Impact, Kick, Motion, PhysMaterial, PhysicsClock, PhysicsFocus, PhysicsGovernorRes, Pin, Shape, SolidMesh, Velocity, Wind};
use bevy::camera::visibility::NoFrustumCulling;
use bevy::mesh::{Indices, VertexAttributeValues};
use bevy::platform::time::Instant;
use bevy::prelude::*;
use rapier3d::dynamics::{RigidBodyBuilder, RigidBodyHandle, RigidBodyType};
use rapier3d::dynamics::CoefficientCombineRule;
use rapier3d::geometry::{ColliderBuilder, ColliderHandle};
use rapier3d::math::Pose;
use std::collections::{HashMap, HashSet};

/// Rapier body of an entity (+ the pose before the last step, for interpolation).
#[derive(Component, Clone, Copy, Debug)]
pub struct RigidLink {
    pub handle: RigidBodyHandle,
}

/// Index of the entity's deformable in [`Physics::soft`].
#[derive(Component, Clone, Copy, Debug)]
pub struct SoftLink(pub usize);

/// Body could not be created (error reported); not retried.
#[derive(Component)]
pub struct BodyFailed;

const MESH_WAIT_S: f32 = 10.0;
const CLOTH_MAX: usize = 4096;
const EMBED_MAX: usize = 65536;
/// Cloth mass = density × area × 0.5 mm (CLOTH preset: 0.15 kg/m², a flag fabric).
const CLOTH_THICKNESS: f32 = 0.0005;

fn label(e: Entity, name: Option<&Name>) -> String {
    match name {
        Some(n) => format!("'{n}' ({e})"),
        None => format!("{e}"),
    }
}

fn positions(mesh: &Mesh) -> Option<Vec<Vec3>> {
    match mesh.attribute(Mesh::ATTRIBUTE_POSITION)? {
        VertexAttributeValues::Float32x3(v) => Some(v.iter().map(|p| Vec3::from(*p)).collect()),
        _ => None,
    }
}

fn indices(mesh: &Mesh) -> Vec<u32> {
    match mesh.indices() {
        Some(Indices::U16(v)) => v.iter().map(|i| *i as u32).collect(),
        Some(Indices::U32(v)) => v.clone(),
        None => (0..mesh.count_vertices() as u32).collect(),
    }
}

/// Closed-mesh volume (divergence theorem); 0 for open meshes.
fn mesh_volume(p: &[Vec3], idx: &[u32]) -> f32 {
    idx.chunks_exact(3).map(|t| p[t[0] as usize].dot(p[t[1] as usize].cross(p[t[2] as usize])) / 6.0).sum::<f32>().abs()
}

fn mesh_area(p: &[Vec3], idx: &[u32]) -> f32 {
    idx.chunks_exact(3).map(|t| 0.5 * (p[t[1] as usize] - p[t[0] as usize]).cross(p[t[2] as usize] - p[t[0] as usize]).length()).sum()
}

/// Every vertex lies behind every face?
fn is_convex(p: &[Vec3], idx: &[u32], tol: f32) -> bool {
    idx.chunks_exact(3).all(|t| {
        let (a, b, c) = (p[t[0] as usize], p[t[1] as usize], p[t[2] as usize]);
        let n = (b - a).cross(c - a).normalize_or_zero();
        p.iter().all(|v| n.dot(*v - a) <= tol)
    })
}

/// Collider for a mesh in local space (scale applied): cuboid if every vertex sits on the AABB corners,
/// ball if all are equidistant from the center, trimesh for fixed meshes that are concave or big (> 512 vertices),
/// convex hull otherwise.
pub(crate) fn collider_from_mesh(pts: &[Vec3], idx: &[u32], fixed: bool) -> Option<ColliderBuilder> {
    if pts.is_empty() {
        return None;
    }
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for p in pts {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    let c = (lo + hi) * 0.5;
    let half = ((hi - lo) * 0.5).max(Vec3::splat(0.005));
    let tol = half.max_element() * 1e-3;
    let on = |v: f32, a: f32, b: f32| (v - a).abs() < tol || (v - b).abs() < tol;
    if pts.iter().all(|p| on(p.x, lo.x, hi.x) && on(p.y, lo.y, hi.y) && on(p.z, lo.z, hi.z)) {
        return Some(ColliderBuilder::cuboid(half.x, half.y, half.z).translation(c));
    }
    let (mut rmin, mut rmax) = (f32::MAX, 0.0f32);
    for p in pts {
        let r = p.distance(c);
        rmin = rmin.min(r);
        rmax = rmax.max(r);
    }
    // equidistant vertices *and* a cubic bounding box (a cylinder's rim vertices are equidistant too)
    let cubic = (half.max_element() - half.min_element()) / half.max_element() < 0.03;
    if cubic && rmax > 0.0 && (rmax - rmin) / rmax < 0.03 {
        return Some(ColliderBuilder::ball(rmax).translation(c));
    }
    // a fixed mesh keeps its doorways and inner corners: a hull would close them
    if fixed && idx.len() >= 3 && (pts.len() > 512 || !is_convex(pts, idx, tol)) {
        let tris: Vec<[u32; 3]> = idx.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
        if let Ok(b) = ColliderBuilder::trimesh(pts.to_vec(), tris) {
            return Some(b);
        }
    }
    ColliderBuilder::convex_hull(pts).or_else(|| Some(ColliderBuilder::cuboid(half.x, half.y, half.z).translation(c)))
}

fn collider_from_shape(s: &Shape, scale: Vec3) -> ColliderBuilder {
    let m = scale.abs().max_element();
    match *s {
        Shape::Ball(r) => ColliderBuilder::ball(r * m),
        Shape::Box(h) => ColliderBuilder::cuboid(h.x * scale.x.abs(), h.y * scale.y.abs(), h.z * scale.z.abs()),
        Shape::Capsule { radius, half_height } => ColliderBuilder::capsule_y(half_height * scale.y.abs(), radius * scale.x.abs().max(scale.z.abs())),
        Shape::Cylinder { radius, half_height } => ColliderBuilder::cylinder(half_height * scale.y.abs(), radius * scale.x.abs().max(scale.z.abs())),
    }
}

type NewBody<'a> = (Entity, &'a Body, Option<&'a PhysMaterial>, Option<&'a Shape>, Option<&'a Mesh3d>, &'a Transform, Option<&'a Name>, Option<&'a SolidMesh>, Has<ChildOf>);

#[allow(clippy::too_many_arguments)]
pub(crate) fn init_bodies(
    mut commands: Commands,
    mut phys: ResMut<Physics>,
    mut stats: ResMut<PhysicsStats>,
    mut meshes: ResMut<Assets<Mesh>>,
    q: Query<NewBody, (Without<RigidLink>, Without<SoftLink>, Without<BodyFailed>)>,
    time: Res<Time>,
    solids: Res<Assets<ColliderMesh>>,
    global: TransformHelper,
    mut waiting: Local<HashMap<Entity, f32>>,
) {
    for (e, body, mat, shape, mesh3d, t, name, solid, child) in &q {
        // a fixed or kinematic part of a bigger object (a door on its hinge) stands where its parents put it
        let t = &if child && body.motion != Motion::Dynamic { global.compute_global_transform(e).map_or(*t, |g| g.compute_transform()) } else { *t };
        let mat = mat.copied().unwrap_or_default();
        if let Err(err) = mat.validate() {
            stats.push(err);
            commands.entity(e).insert(BodyFailed);
            continue;
        }
        let soft = body.is_deformable(&mat);
        let mesh = mesh3d.and_then(|m| meshes.get(&m.0)).cloned();
        let solid_data = solid.map(|s| solids.get(&s.0));
        if (solid.is_none() && mesh3d.is_some() && mesh.is_none()) || matches!(solid_data, Some(None)) {
            // asset still loading
            let w = waiting.entry(e).or_insert(0.0);
            *w += time.delta_secs();
            if *w > MESH_WAIT_S {
                stats.push(PhysError::MeshNotLoaded { entity: label(e, name), seconds: *w });
                commands.entity(e).insert(BodyFailed);
                waiting.remove(&e);
            }
            continue;
        }
        waiting.remove(&e);
        if soft {
            let Some(mesh) = mesh.as_ref() else {
                stats.push(PhysError::NeedsMesh { entity: label(e, name), detail: "no Mesh3d".into() });
                commands.entity(e).insert(BodyFailed);
                continue;
            };
            let Some(local) = positions(mesh) else {
                stats.push(PhysError::NeedsMesh { entity: label(e, name), detail: "mesh has no Float32x3 positions".into() });
                commands.entity(e).insert(BodyFailed);
                continue;
            };
            let idx = indices(mesh);
            let cloth = body.deform == Deform::Cloth;
            if cloth && idx.len() < 3 {
                stats.push(PhysError::NeedsMesh { entity: label(e, name), detail: "cloth needs triangles".into() });
                commands.entity(e).insert(BodyFailed);
                continue;
            }
            let max = if cloth { CLOTH_MAX } else { EMBED_MAX };
            if local.len() > max {
                stats.push(PhysError::MeshTooBig { entity: label(e, name), vertices: local.len(), max });
                commands.entity(e).insert(BodyFailed);
                continue;
            }
            let world: Vec<Vec3> = local.iter().map(|p| t.transform_point(*p)).collect();
            let (mut sb, emb) = if cloth {
                let tris: Vec<[u32; 3]> = idx.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
                let mass = body.mass.unwrap_or(mat.density * mesh_area(&world, &idx) * CLOTH_THICKNESS);
                SoftBody::cloth(&world, &tris, &mat, mass.max(1e-3))
            } else {
                let vol = mesh_volume(&world, &idx);
                let vol = if vol > 1e-6 {
                    vol
                } else {
                    let (lo, hi) = world.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(*p), b.max(*p)));
                    (hi - lo).max(Vec3::splat(0.01)).element_product()
                };
                SoftBody::lattice(&world, body.cells, &mat, body.mass.unwrap_or(mat.density * vol).max(1e-3))
            };
            sb.set_frame(t.rotation, t.translation, t.scale);
            let pinned = body.pin != Pin::None;
            if pinned {
                let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
                for p in &sb.rest_local {
                    lo = lo.min(*p);
                    hi = hi.max(*p);
                }
                let eps = (hi - lo).max_element() * 1e-3 + 1e-5;
                let pin = body.pin;
                sb.pin_where(|p| match pin {
                    Pin::Left => p.x < lo.x + eps,
                    Pin::Right => p.x > hi.x - eps,
                    Pin::Back => p.z < lo.z + eps,
                    Pin::Front => p.z > hi.z - eps,
                    Pin::Top => p.y > hi.y - eps,
                    Pin::LeftCorners => p.x < lo.x + eps && (p.z < lo.z + eps || p.z > hi.z - eps),
                    Pin::None => false,
                });
            }
            for v in sb.v.iter_mut() {
                *v = body.velocity;
            }
            let handle = meshes.add(mesh.clone());
            let slot = SoftSlot {
                entity: e,
                name: label(e, name),
                body: sb,
                emb,
                mesh: handle.clone(),
                indices: idx,
                pinned,
                spawn: (t.rotation, t.translation, t.scale),
                waiting: false,
                gravity_scale: body.gravity_scale,
                scratch: vec![],
                normals: vec![],
            };
            let i = phys.soft.iter().position(|s| s.is_none()).unwrap_or_else(|| {
                phys.soft.push(None);
                phys.soft.len() - 1
            });
            phys.soft[i] = Some(slot);
            commands.entity(e).insert((Mesh3d(handle), SoftLink(i), NoFrustumCulling, Velocity { linear: body.velocity, angular: Vec3::ZERO }));
            continue;
        }
        // rigid
        let solid_mesh = solid_data.flatten().and_then(|d| {
            let pts: Vec<Vec3> = d.0.points.iter().map(|p| Vec3::from(*p) * t.scale).collect();
            ColliderBuilder::trimesh(pts, d.0.triangles.clone()).ok()
        });
        let builder = match (shape, mesh.as_ref()) {
            _ if solid.is_some() => solid_mesh,
            (Some(s), _) => Some(collider_from_shape(s, t.scale)),
            (None, Some(m)) => positions(m).and_then(|p| {
                let p: Vec<Vec3> = p.iter().map(|v| *v * t.scale).collect();
                collider_from_mesh(&p, &indices(m), body.motion == Motion::Fixed)
            }),
            (None, None) => None,
        };
        let Some(builder) = builder else {
            stats.push(PhysError::NoShape { entity: label(e, name) });
            commands.entity(e).insert(BodyFailed);
            continue;
        };
        let mut col = builder
            .density(mat.density)
            .friction(mat.friction)
            .restitution(mat.restitution)
            .restitution_combine_rule(CoefficientCombineRule::Max)
            .user_data(collider_tag(e, false));
        if let Some(m) = body.mass {
            col = col.mass(m);
        }
        let rb = match body.motion {
            Motion::Dynamic => RigidBodyBuilder::dynamic(),
            Motion::Fixed => RigidBodyBuilder::fixed(),
            Motion::Kinematic => RigidBodyBuilder::kinematic_position_based(),
        }
        .pose(Pose::from_parts(t.translation, t.rotation))
        .linvel(body.velocity)
        .angvel(body.spin)
        .linear_damping(mat.drag)
        .angular_damping(mat.drag)
        .gravity_scale(body.gravity_scale)
        .ccd_enabled(body.fast)
        .user_data(e.to_bits() as u128)
        .build();
        let (h, _) = phys.rapier.insert(rb, col.build());
        phys.rigid_of.insert(e, h);
        phys.queries_stale = true;
        commands.entity(e).insert((RigidLink { handle: h }, Velocity { linear: body.velocity, angular: body.spin }));
    }
}

/// Ground resource → Rapier heightfield collider.
pub(crate) fn sync_ground(mut phys: ResMut<Physics>, ground: Option<Res<crate::Ground>>) {
    let Some(g) = ground else { return };
    if !g.is_changed() && phys.ground.is_some() {
        return;
    }
    if let Some((_, h)) = phys.ground.take() {
        phys.rapier.remove_collider(h);
    }
    let h = phys.rapier.insert_collider(g.collider(), None);
    phys.ground = Some((g.clone(), h));
    phys.queries_stale = true;
}

/// Kinematic bodies follow their Transform; fixed ones are teleported when it changes. Parts of a bigger object
/// follow their parents too.
#[allow(clippy::type_complexity)]
pub(crate) fn sync_kinematic(
    mut phys: ResMut<Physics>,
    q: Query<(Entity, &RigidLink, &Body, &Transform, Has<ChildOf>), Or<(Changed<Transform>, Changed<GlobalTransform>)>>,
    global: TransformHelper,
) {
    for (e, l, b, t, child) in &q {
        if b.motion == Motion::Dynamic {
            continue;
        }
        let t = if child { global.compute_global_transform(e).map_or(*t, |g| g.compute_transform()) } else { *t };
        let Some(rb) = phys.rapier.bodies.get(l.handle) else { continue };
        let p = if b.motion == Motion::Kinematic { rb.next_position() } else { rb.position() };
        if p.translation.distance_squared(t.translation) < 1e-12 && p.rotation.angle_between(t.rotation) < 1e-5 {
            continue;
        }
        phys.queries_stale = true;
        match b.motion {
            Motion::Kinematic => phys.move_kinematic(l.handle, t.translation, t.rotation),
            _ => {
                if let Some(rb) = phys.rapier.bodies.get_mut(l.handle) {
                    rb.set_position(Pose::from_parts(t.translation, t.rotation), true);
                }
            }
        }
    }
}

pub(crate) fn apply_kicks(mut commands: Commands, mut phys: ResMut<Physics>, q: Query<(Entity, &Kick, Option<&RigidLink>, Option<&SoftLink>)>) {
    for (e, k, r, s) in &q {
        if let Some(r) = r
            && let Some(rb) = phys.rapier.bodies.get_mut(r.handle)
        {
            rb.apply_impulse(k.0, true);
        }
        if let Some(s) = s
            && let Some(Some(slot)) = phys.soft.get_mut(s.0)
        {
            let dv = k.0 / slot.body.mass.max(1e-6);
            for (v, w) in slot.body.v.iter_mut().zip(&slot.body.w) {
                if *w > 0.0 {
                    *v += dv;
                }
            }
            if slot.body.asleep {
                slot.body.wake();
            }
        }
        // not linked yet (spawned this frame): keep the kick for the next frame
        if r.is_some() || s.is_some() {
            commands.entity(e).remove::<Kick>();
        }
    }
}

/// Without a simulation step nothing tells ray and shape casts about new or moved solids: do that alone, and only
/// when there are any (the full step costs 1-2 ms a frame on an iPhone 11 with 460 footprints).
fn refresh_queries(phys: &mut Physics) {
    if phys.queries_stale {
        phys.queries_stale = false;
        phys.rapier.detect_collisions(&(), &());
    }
}

/// Pose of every dynamic body before the current step (render interpolation).
#[derive(Default)]
pub(crate) struct PrevPoses(HashMap<RigidBodyHandle, Pose>);

/// Contacts of the last step, to tell a new one from a lasting one, and the velocities before the step.
#[derive(Default)]
pub(crate) struct Touching {
    pairs: HashSet<(ColliderHandle, ColliderHandle)>,
    next: HashSet<(ColliderHandle, ColliderHandle)>,
    speeds: HashMap<RigidBodyHandle, Vec3>,
}

/// Slower contacts are a body settling, not an impact, m/s.
const IMPACT_MIN: f32 = 0.3;

impl Touching {
    fn send_new(&mut self, w: &rapier3d::pipeline::PhysicsWorld, out: &mut MessageWriter<Impact>) {
        self.next.clear();
        for pair in w.narrow_phase.contact_pairs().filter(|p| p.has_any_active_contact()) {
            let key = (pair.collider1, pair.collider2);
            self.next.insert(key);
            if self.pairs.contains(&key) {
                continue;
            }
            let (Some(c1), Some(c2)) = (w.colliders.get(key.0), w.colliders.get(key.1)) else { continue };
            let body = |c: &rapier3d::geometry::Collider| c.parent().and_then(|h| w.bodies.get(h).map(|b| (h, b)));
            let dynamic = |c| body(c).is_some_and(|(_, b)| b.is_dynamic());
            let velocity = |c| body(c).map_or(Vec3::ZERO, |(h, b)| self.speeds.get(&h).copied().unwrap_or(b.linvel()));
            let Some((m, point)) = pair.manifolds().iter().find_map(|m| m.points.first().map(|p| (m, c1.position() * m.subshape_pos1().map_or(p.local_p1, |s| *s * p.local_p1)))) else { continue };
            let speed = (velocity(c1) - velocity(c2)).dot(m.data.normal).abs();
            let (a, b) = if dynamic(c1) { (c1, c2) } else { (c2, c1) };
            if speed >= IMPACT_MIN
                && dynamic(a)
                && let Some(e) = collider_entity(a)
            {
                out.write(Impact { a: e, b: collider_entity(b), point, speed });
            }
        }
        std::mem::swap(&mut self.pairs, &mut self.next);
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn step(
    time: Res<Time>,
    mut phys: ResMut<Physics>,
    mut stats: ResMut<PhysicsStats>,
    mut clock: ResMut<PhysicsClock>,
    gravity: Res<Gravity>,
    wind: Res<Wind>,
    focus: Res<PhysicsFocus>,
    mut gov: ResMut<PhysicsGovernorRes>,
    soft_q: Query<&Transform, With<SoftLink>>,
    mut prev: Local<PrevPoses>,
    mut touching: Local<Touching>,
    mut impacts: MessageWriter<Impact>,
) {
    let knobs = gov.0.knobs();
    let dt = 1.0 / knobs.step_hz;
    if !clock.running {
        // no query refresh here: before the first step it would reorder contacts, and falling stacks settle differently
        return;
    }
    let t0 = Instant::now();
    let mut n_steps = 0u32;
    if let Some(fd) = clock.fixed_frame_dt {
        n_steps = (fd / dt).round().max(1.0) as u32;
        phys.acc = 0.0;
    } else {
        phys.acc += time.delta_secs().min(0.1);
        while phys.acc >= dt && n_steps < 4 {
            phys.acc -= dt;
            n_steps += 1;
        }
        if n_steps == 4 {
            phys.acc = phys.acc.min(dt);
        }
    }
    if let Some(stop) = clock.stop_at {
        let left = ((stop - clock.sim_time) / dt as f64 + 0.01).floor().max(0.0) as u32;
        n_steps = n_steps.min(left);
    }
    let (mut rigid_ms, mut soft_ms) = (0.0f32, 0.0f32);
    let mut contacts = 0u32;
    // Nothing to simulate (no dynamic rigid body, no deformable): only static footprints and kinematic bodies
    // such as the walker capsule. Skip the Rapier step (broad phase over every static collider: ~1–2 ms per
    // frame on iPhone 11 in a scene with 460 tree/rock footprints) and keep kinematics at their targets.
    let idle = !phys.rapier.bodies.iter().any(|(_, b)| b.is_dynamic()) && phys.soft.iter().all(|s| s.is_none());
    if idle && n_steps > 0 {
        for (_, rb) in phys.rapier.bodies.iter_mut() {
            if rb.is_kinematic() {
                let next = *rb.next_position();
                rb.set_position(next, false);
            }
        }
        refresh_queries(&mut phys);
        clock.sim_time += dt as f64 * n_steps as f64;
        clock.steps += n_steps as u64;
        n_steps = 0;
    }
    // resting bodies sleep: a new gravity has to wake them
    if n_steps > 0 && phys.rapier.gravity != gravity.0 {
        phys.rapier.gravity = gravity.0;
        phys.rapier.wake_up_all(true);
        phys.soft.iter_mut().flatten().filter(|s| s.body.asleep).for_each(|s| s.body.wake());
    }
    for _ in 0..n_steps {
        let ta = Instant::now();
        let phys = &mut *phys;
        // deformable → rigid impulses from the last step
        for (h, j, at) in phys.pending.drain(..) {
            if let Some(rb) = phys.rapier.bodies.get_mut(h) {
                rb.apply_impulse_at_point(j, at, true);
            }
        }
        prev.0.clear();
        touching.speeds.clear();
        let f = focus.0;
        for (h, rb) in phys.rapier.bodies.iter_mut() {
            if rb.body_type() != RigidBodyType::Dynamic {
                continue;
            }
            prev.0.insert(h, *rb.position());
            touching.speeds.insert(h, rb.linvel());
            if let Some(f) = f
                && !rb.is_sleeping()
                && rb.translation().distance(f) > knobs.freeze_distance
                // only what lies on something: nothing would wake a body frozen in mid-air
                && rb.colliders().iter().any(|c| phys.rapier.narrow_phase.contact_pairs_with(*c).any(|p| p.has_any_active_contact()))
            {
                rb.sleep();
            }
        }
        phys.rapier.integration_parameters.dt = dt;
        phys.rapier.integration_parameters.num_solver_iterations = knobs.solver_iterations.max(1) as usize;
        phys.rapier.step();
        phys.queries_stale = false;
        touching.send_new(&phys.rapier, &mut impacts);
        let tb = Instant::now();
        rigid_ms += (tb - ta).as_secs_f32() * 1000.0;
        // deformables: wake on nearby moving rigid bodies, nearest first up to max_deformables
        let mut order: Vec<(f32, usize)> = vec![];
        for i in 0..phys.soft.len() {
            let Some(s) = phys.soft[i].as_ref() else { continue };
            let c = s.body.centroid();
            let d = f.map_or(0.0, |f| c.distance(f));
            let far = f.is_some() && d > knobs.freeze_distance;
            let mut awake = !s.body.asleep;
            if !awake && !far {
                let (lo, hi) = s.body.aabb();
                let aabb = rapier3d::parry::bounding_volume::Aabb::new(lo - Vec3::splat(0.05), hi + Vec3::splat(0.05));
                let w = &phys.rapier;
                awake = w.intersect_aabb_conservative(aabb, Default::default()).any(|(_, co)| {
                    co.parent().and_then(|p| w.bodies.get(p)).is_some_and(|rb| !rb.is_fixed() && !rb.is_sleeping() && rb.linvel().length() > 0.05)
                });
            }
            if awake && !far {
                order.push((d, i));
            } else if let Some(s) = phys.soft[i].as_mut() {
                s.waiting = far;
            }
        }
        order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let max = knobs.max_deformables as usize;
        if order.len() > max {
            stats.push(PhysError::DeformableBudget { active: max, total: order.len() });
        }
        let wind_now = {
            let t = clock.sim_time as f32;
            wind.velocity * (1.0 + wind.gust * (0.5 * (1.3 * t).sin() + 0.3 * (3.7 * t + 1.0).sin()))
        };
        let mut bodies = vec![];
        let mut imps = vec![];
        for (k, &(_, i)) in order.iter().enumerate() {
            let mut slot = phys.soft[i].take().expect("slot");
            slot.waiting = k >= max;
            if slot.waiting {
                // no slot: keep the shape, move as one rigid lump under gravity on the ground (no mid-air freeze)
                let ground = phys.ground.as_ref().map(|g| &g.0);
                slot.body.fall_rigid(dt, gravity.0 * slot.gravity_scale, |x, z| ground.map_or(f32::MIN, |g| g.height(x, z)));
                phys.soft[i] = Some(slot);
                continue;
            }
            if slot.body.asleep {
                slot.body.wake();
            }
            let frame = soft_q.get(slot.entity).map(|t| (t.rotation, t.translation, t.scale)).unwrap_or(slot.spawn);
            let (lo, hi) = slot.body.aabb();
            let margin = Vec3::splat(0.1 + 2.0 * dt * slot.body.v.iter().map(|v| v.length()).fold(0.0, f32::max));
            bodies.clear();
            imps.clear();
            let res = {
                let wc = WorldContacts::gather(phys, lo - margin, hi + margin, &mut bodies);
                let w = if slot.body.kind == SoftKind::Cloth { wind_now } else { Vec3::ZERO };
                slot.body.step(dt, knobs.substeps, gravity.0 * slot.gravity_scale, w, frame, &wc, &mut imps)
            };
            match res {
                Ok(st) => contacts += st.contacts,
                Err(()) => {
                    stats.push(PhysError::Unstable { entity: slot.name.clone() });
                    slot.body.reset(slot.spawn.0, slot.spawn.1, slot.spawn.2);
                }
            }
            for im in &imps {
                if let Some(h) = bodies.get(im.body as usize) {
                    phys.pending.push((*h, im.impulse, im.at));
                }
            }
            // support: a deformable held by the ground pushes back like a stiff spring -> stop the body's
            // approach (scaled by stiffness: a ball sinks into jelly, stops on a can after denting it)
            let st = slot.body.stiffness.clamp(0.0, 1.0);
            for sp in &slot.body.support {
                if let Some(h) = bodies.get(sp.body as usize)
                    && let Some(rb) = phys.rapier.bodies.get(*h)
                {
                    let vn = rb.linvel().dot(sp.normal);
                    if vn > 0.0 {
                        let j = -sp.normal * rb.mass() * vn * st;
                        phys.pending.push((*h, j, rb.center_of_mass()));
                    }
                }
            }
            phys.soft[i] = Some(slot);
        }
        soft_ms += tb.elapsed().as_secs_f32() * 1000.0;
        clock.sim_time += dt as f64;
        clock.steps += 1;
    }
    phys.alpha = if clock.fixed_frame_dt.is_some() || n_steps == 0 && clock.settled() { 1.0 } else { (phys.acc / dt).clamp(0.0, 1.0) };
    if n_steps > 0 {
        // interpolation source poses for this frame
        let p = &mut *phys;
        p.prev_poses_swap(&mut prev.0);
    }
    let ms = t0.elapsed().as_secs_f32() * 1000.0;
    stats.last_ms = ms;
    stats.rigid_ms_last = rigid_ms;
    stats.soft_ms_last = soft_ms;
    stats.steps_last_frame = n_steps;
    stats.frame_ms.push(ms);
    if stats.all_ms.len() < 100_000 {
        stats.all_ms.push(ms);
    }
    if n_steps > 0 {
        stats.contacts = contacts;
    }
    let now = time.elapsed_secs_f64();
    if let Some(d) = gov.0.sample(now, ms) {
        bevy::log::info!("we-physics: {}", d.line());
    }
    if gov.0.level() == gov.0.max_level()
        && let Some(p95) = gov.0.p95()
        && p95 > gov.0.profile.budget_ms
        && gov.0.enabled
    {
        let budget = gov.0.profile.budget_ms;
        stats.push(PhysError::OverBudget { p95_ms: p95, budget_ms: budget });
    }
    // counts
    let w = &phys.rapier;
    stats.rigid_total = w.bodies.len();
    stats.rigid_dynamic = w.bodies.iter().filter(|(_, b)| b.is_dynamic()).count();
    stats.rigid_awake = w.bodies.iter().filter(|(_, b)| b.is_dynamic() && !b.is_sleeping()).count();
    stats.colliders = w.colliders.len();
    let soft: Vec<&SoftSlot> = phys.soft.iter().flatten().collect();
    stats.soft_total = soft.len();
    stats.soft_asleep = soft.iter().filter(|s| s.body.asleep).count();
    stats.soft_waiting = soft.iter().filter(|s| s.waiting && !s.body.asleep).count();
    stats.soft_active = stats.soft_total - stats.soft_asleep - stats.soft_waiting;
    stats.particles = soft.iter().map(|s| s.body.x.len()).sum();
    stats.constraints = soft.iter().map(|s| s.body.edges.len() + s.body.tets.len()).sum();
    stats.max_plastic = soft.iter().map(|s| s.body.plastic_strain()).fold(0.0, f32::max);
}

impl Physics {
    fn prev_poses_swap(&mut self, prev: &mut HashMap<RigidBodyHandle, Pose>) {
        std::mem::swap(&mut self.prev_pose, prev);
    }
}

pub(crate) fn write_rigid(
    mut commands: Commands,
    mut phys: ResMut<Physics>,
    mut stats: ResMut<PhysicsStats>,
    mut q: Query<(Entity, &RigidLink, &Body, &mut Transform, Option<&mut Velocity>, Option<&Name>)>,
) {
    let kill = phys.ground.as_ref().map_or(-200.0, |g| g.0.min_height() - 50.0);
    let a = phys.alpha;
    let mut dead = vec![];
    for (e, l, b, mut t, v, name) in &mut q {
        if b.motion != Motion::Dynamic {
            continue;
        }
        let Some(rb) = phys.rapier.bodies.get(l.handle) else { continue };
        let cur = *rb.position();
        if cur.translation.y < kill {
            dead.push((e, l.handle, cur.translation.y, name.cloned()));
            continue;
        }
        if rb.is_sleeping() && !t.is_changed() && t.translation == cur.translation {
            continue;
        }
        let p = phys.prev_pose.get(&l.handle).copied().unwrap_or(cur);
        let pos = p.translation.lerp(cur.translation, a);
        let rot = p.rotation.slerp(cur.rotation, a);
        if t.translation != pos || t.rotation != rot {
            t.translation = pos;
            t.rotation = rot;
        }
        if let Some(mut v) = v {
            let nv = Velocity { linear: rb.linvel(), angular: rb.angvel() };
            if *v != nv {
                *v = nv;
            }
        }
    }
    for (e, h, y, name) in dead {
        stats.push(PhysError::FellOut { entity: label(e, name.as_ref()), y });
        phys.rapier.remove_body(h);
        phys.rigid_of.remove(&e);
        commands.entity(e).remove::<RigidLink>().insert((BodyFailed, Visibility::Hidden));
    }
}

pub(crate) fn write_soft(mut phys: ResMut<Physics>, mut meshes: ResMut<Assets<Mesh>>, mut q: Query<(&SoftLink, &mut Transform, Option<&mut Velocity>)>) {
    let a = phys.alpha;
    for (l, mut t, v) in &mut q {
        let Some(Some(slot)) = phys.soft.get_mut(l.0) else { continue };
        if (slot.body.asleep || slot.waiting) && !t.is_added() && slot.normals.len() == slot.emb.vertex_count() {
            continue;
        }
        let mut world = std::mem::take(&mut slot.scratch);
        slot.body.embed(&slot.emb, a, &mut world);
        if slot.pinned {
            let inv = t.rotation.inverse();
            for p in world.iter_mut() {
                *p = inv * (*p - t.translation) / t.scale;
            }
        } else {
            let c = slot.body.centroid();
            if t.translation != c || t.rotation != Quat::IDENTITY || t.scale != Vec3::ONE {
                *t = Transform::from_translation(c);
            }
            for p in world.iter_mut() {
                *p -= c;
            }
        }
        if let Some(mut v) = v {
            let lin = slot.body.v.iter().zip(&slot.body.m).map(|(v, m)| *v * *m).sum::<Vec3>() / slot.body.mass.max(1e-6);
            v.linear = lin;
        }
        smooth_normals(&world, &slot.indices, &mut slot.normals);
        if let Some(mut mesh) = meshes.get_mut(&slot.mesh) {
            mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, world.iter().map(|p| p.to_array()).collect::<Vec<_>>());
            mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, slot.normals.iter().map(|p| p.to_array()).collect::<Vec<_>>());
        }
        slot.scratch = world;
    }
}

/// Bodies whose entity (or `Body`) went away leave the simulation.
pub(crate) fn despawned(mut phys: ResMut<Physics>, mut removed: RemovedComponents<Body>) {
    for e in removed.read() {
        if let Some(h) = phys.rigid_of.remove(&e) {
            phys.rapier.remove_body(h);
            phys.queries_stale = true;
        }
        for s in phys.soft.iter_mut() {
            if s.as_ref().is_some_and(|s| s.entity == e) {
                *s = None;
            }
        }
    }
}
