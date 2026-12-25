//! Facade bridge to `we-physics`: terrain → physics ground, walker footprints (`Collider`) → static
//! colliders, the walker → a kinematic capsule that pushes bodies, camera → freeze focus, scene-ready →
//! simulation start, deterministic snapshots (fixed step, stop at `?simt=` seconds), errors → page report.

use crate::config::RunConfig;
use crate::walker::{Walker, WalkerCamera};
use crate::world::{Collider, Heightfield};
use bevy::prelude::*;
use rapier3d::dynamics::RigidBodyHandle;
use rapier3d::geometry::{ColliderBuilder, ColliderHandle};
use we_physics::rapier3d;
use we_physics::world::collider_tag;
use we_physics::{Ground, Physics, PhysicsClock, PhysicsFocus, PhysicsStats};

/// Default simulated time before a deterministic snapshot (`?simt=`), seconds.
pub const SNAPSHOT_SIM_S: f64 = 4.0;

/// Static colliders created for `Collider` footprints (entity → handle).
#[derive(Component)]
#[allow(dead_code)]
pub(crate) struct FootprintCollider(ColliderHandle);

/// The walker's kinematic capsule.
#[derive(Component)]
pub(crate) struct WalkerBody(pub(crate) RigidBodyHandle);

pub(crate) fn plugin(app: &mut App, cfg: &RunConfig) {
    let mut clock = PhysicsClock { running: false, ..default() };
    if cfg.deterministic() {
        clock.fixed_frame_dt = Some(crate::FIXED_DT.as_secs_f32());
        clock.stop_at = Some(cfg.get("simt").and_then(|v| v.parse().ok()).unwrap_or(SNAPSHOT_SIM_S));
    }
    app.insert_resource(clock);
}

/// Heightfield → Ground (once), footprints → static cylinders/boxes, walker capsule, focus, start.
#[allow(clippy::too_many_arguments)]
pub(crate) fn bridge(
    mut commands: Commands,
    hf: Option<Res<Heightfield>>,
    ground: Option<Res<Ground>>,
    mut phys: ResMut<Physics>,
    mut clock: ResMut<PhysicsClock>,
    mut focus: ResMut<PhysicsFocus>,
    ready: Res<crate::report::SceneReady>,
    new_colliders: Query<(Entity, &Collider, &GlobalTransform), Without<FootprintCollider>>,
    walkers: Query<(Entity, &Walker, &Transform, Option<&WalkerBody>)>,
    cams: Query<&GlobalTransform, With<WalkerCamera>>,
    terrain: Query<(), With<crate::world::Terrain>>,
) {
    if let Some(hf) = hf
        && ground.is_none()
    {
        let (n, min, cell, h) = hf.grid();
        commands.insert_resource(Ground::grid(n, n, min, cell, h.to_vec()));
    }
    // footprints are vertical extrusions: tall fixed shapes (trees stop rolling balls; walls stop crates)
    for (e, c, gt) in &new_colliders {
        let (scale, rot, pos) = gt.to_scale_rotation_translation();
        let s = scale.x.abs().max(scale.z.abs());
        let yaw = Quat::from_rotation_y({
            let f = rot * Vec3::X;
            f32::atan2(-f.z, f.x)
        });
        let col = match *c {
            Collider::Circle(r) => ColliderBuilder::cylinder(20.0, r * s),
            Collider::Rect(half) => ColliderBuilder::cuboid(half.x * scale.x.abs(), 20.0, half.y * scale.z.abs()),
        }
        .position(rapier3d::math::Pose::from_parts(pos, yaw))
        .friction(0.6)
        .user_data(collider_tag(e, false))
        .build();
        let h = phys.add_static(col);
        commands.entity(e).insert(FootprintCollider(h));
    }
    for (e, w, t, body) in &walkers {
        let half = (w.eye_height * 0.5).max(w.radius);
        let center = t.translation + Vec3::Y * (half + w.radius * 0.5);
        match body {
            Some(b) if clock.running => phys.move_kinematic(b.0, center, Quat::IDENTITY),
            // not simulating yet (poses being placed): teleport, so the first step does not sweep the capsule
            Some(b) => {
                if let Some(rb) = phys.rapier.bodies.get_mut(b.0) {
                    let p = rapier3d::math::Pose::from_parts(center, Quat::IDENTITY);
                    rb.set_position(p, true);
                    rb.set_next_kinematic_position(p);
                }
            }
            None => {
                let col = ColliderBuilder::capsule_y((half - w.radius).max(0.05), w.radius).friction(0.3).user_data(collider_tag(e, true)).build();
                let h = phys.add_kinematic(center, col);
                commands.entity(e).insert(WalkerBody(h));
            }
        }
    }
    focus.0 = cams.iter().next().map(|c| c.translation()).or(focus.0);
    // start once the scene is in (and the ground, if there is a terrain)
    if !clock.running && ready.0 && (terrain.is_empty() || phys.ground.is_some()) {
        clock.running = true;
    }
}

/// Physics errors → page report: fatal ones end the run, warnings appear in `we run` `errors[]`.
pub(crate) fn forward_errors(mut stats: ResMut<PhysicsStats>) {
    for e in stats.new_errors.drain(..) {
        let msg = format!("{e} | hint: {}", e.hint());
        if e.is_fatal() {
            crate::web::fatal(e.code(), &msg);
        } else {
            crate::web::stage("warning", &serde_json::json!({ "code": e.code(), "error": msg }).to_string());
        }
    }
}
