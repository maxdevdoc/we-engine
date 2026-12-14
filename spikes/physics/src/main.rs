//! Week 9 physics demo on the `we` facade: one `PhysMaterial` per mesh decides how it behaves.
//! Wood crates tumble (rigid), a rubber ball bounces, a stone ball dents a sheet-metal can (plastic
//! deformable), a jelly cube wobbles (elastic deformable) under a falling ball, a flag waves in the wind
//! (cloth), and the walker shoves crates out of its way (kinematic capsule).
//!
//! Page flags (besides the facade's): `crates=N` extra falling crates (load test), `jellies=N` extra jelly
//! cubes, `kick=S` throws those up every S seconds (active-body cost), `cells=N` lattice resolution of the deformables, `simt=S` simulated seconds before a deterministic
//! snapshot (default 4), `wind=0` calm. Poses: overview, crates, can, jelly, flag, push (walker walks +X
//! from the pose and pushes the crate row).
use std::f32::consts::FRAC_PI_2;
use we::advanced::{Physics, PhysicsClock};
use we::bevy::light::CascadeShadowConfigBuilder;
use we::bevy::render::render_resource::Face;
use we::prelude::*;

const CAN: [f32; 2] = [1.5, 0.0];
const JELLY: [f32; 2] = [4.6, 0.0];
const PUSH_Z: f32 = 3.0;

#[derive(Component)]
struct Can;
#[derive(Component)]
struct Jelly;
#[derive(Component)]
struct PushCrate(Vec3);
#[derive(Component)]
struct Bouncy;
/// Load-test body (`crates=` / `jellies=`) and its mass: `kick=S` throws it up every S simulated seconds.
#[derive(Component)]
struct Load(f32);

fn main() {
    we::app("we physics")
        .insert_resource(
            PoseCatalog::new()
                .pose("overview", [0.0, 4.2, 9.5], [0.3, 0.8, -1.0])
                .pose("crates", [-4.2, 1.9, 4.2], [-4.2, 0.5, 0.0])
                .pose("can", [CAN[0] + 0.3, 1.2, 2.4], [CAN[0], 0.35, CAN[1]])
                .pose("jelly", [JELLY[0] - 0.4, 1.6, 3.0], [JELLY[0], 0.45, JELLY[1]])
                .pose("flag", [1.4, 2.3, 0.6], [0.9, 2.45, -4.0])
                .ground_pose("push", [-10.0, PUSH_Z], [-3.0, PUSH_Z]),
        )
        .insert_resource(Heightfield::flat(0.0, 40.0))
        .insert_resource(Atmosphere {
            sky: Color::srgb(0.42, 0.56, 0.78),
            ambient: Color::srgb(0.8, 0.85, 1.0),
            ambient_brightness: 900.0,
            fog_color: Color::srgb(0.55, 0.65, 0.8),
            fog_density: 0.012,
            volumetric_density: 0.0,
            beam: 0.0,
            ..default()
        })
        .insert_resource(Wind { velocity: Vec3::new(4.0, 0.0, 1.5), gust: 0.5 })
        .add_systems(Startup, setup)
        .add_systems(Update, push_walk.after(we::advanced::WeSet::Player).before(we::advanced::PhysicsSet::Sync))
        .add_systems(Update, report.after(we::advanced::PhysicsSet::Writeback))
        .add_systems(Update, agitate.before(we::advanced::PhysicsSet::Sync))
        .run();
}

fn setup(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>, cfg: Res<RunConfig>) {
    let num = |k: &str, d: u32| cfg.get(k).and_then(|v| v.parse().ok()).unwrap_or(d);
    if cfg.get("wind").as_deref() == Some("0") {
        commands.insert_resource(Wind::default());
    }
    let cells = num("cells", 3);
    let mat = |m: &mut Assets<StandardMaterial>, c: Color, rough: f32, metal: f32| m.add(StandardMaterial { base_color: c, perceptual_roughness: rough, metallic: metal, ..default() });
    // sun + ground
    commands.spawn((
        DirectionalLight { illuminance: 9000.0, color: Color::srgb(1.0, 0.95, 0.86), shadow_maps_enabled: true, ..default() },
        Transform::default().looking_to(Vec3::new(-0.45, -1.0, -0.6), Vec3::Y),
        CascadeShadowConfigBuilder { num_cascades: 2, maximum_distance: 40.0, first_cascade_far_bound: 8.0, ..default() }.build(),
    ));
    let grass = mat(&mut mats, Color::srgb(0.32, 0.42, 0.26), 0.95, 0.0);
    commands.spawn((Mesh3d(meshes.add(Plane3d::default().mesh().size(80.0, 80.0))), MeshMaterial3d(grass)));
    commands.spawn(Walker { flashlight: false, ..Walker::looking(0.0, 9.0, Vec2::new(0.0, -2.0)).0 }).insert(Transform::from_xyz(0.0, 0.0, 9.0));

    // wood crates: tumbling stack (rigid, Rapier)
    let wood = mat(&mut mats, Color::srgb(0.55, 0.38, 0.2), 0.85, 0.0);
    let crate_mesh = meshes.add(Cuboid::new(0.7, 0.7, 0.7));
    let stack = [(-4.6, 0.35, 0.0, 0.0), (-3.8, 0.35, 0.1, 0.2), (-4.2, 1.6, 0.0, 0.6), (-4.4, 2.8, -0.2, 0.3), (-3.9, 4.0, 0.2, 1.1), (-4.3, 5.3, 0.1, 0.4)];
    for (x, y, z, yaw) in stack {
        commands.spawn((Mesh3d(crate_mesh.clone()), MeshMaterial3d(wood.clone()), Transform::from_xyz(x, y, z).with_rotation(Quat::from_euler(EulerRot::YXZ, yaw, yaw * 0.5, 0.0)), Body::dynamic(), PhysMaterial::WOOD));
    }
    // a row on the walker's path (pose `push`)
    for i in 0..3 {
        let p = Vec3::new(-7.5 + i as f32 * 0.75, 0.35, PUSH_Z + (i as f32 - 1.0) * 0.12);
        commands.spawn((Mesh3d(crate_mesh.clone()), MeshMaterial3d(wood.clone()), Transform::from_translation(p), Body::dynamic(), PhysMaterial::WOOD, PushCrate(p)));
    }
    // load test: N more crates raining in a grid
    let extra = num("crates", 0);
    for i in 0..extra {
        let (gx, gz, gy) = ((i % 8) as f32, ((i / 8) % 8) as f32, (i / 64) as f32);
        let p = Vec3::new(-14.0 + gx * 1.1, 1.0 + gy * 1.2 + (i % 3) as f32 * 0.4, -12.0 + gz * 1.1);
        commands.spawn((Mesh3d(crate_mesh.clone()), MeshMaterial3d(wood.clone()), Transform::from_translation(p).with_rotation(Quat::from_rotation_y(i as f32 * 0.7)), Body::dynamic(), PhysMaterial::WOOD, Load(0.343 * 600.0)));
    }

    // rubber ball: bounces (restitution 0.82)
    let red = mat(&mut mats, Color::srgb(0.85, 0.12, 0.1), 0.45, 0.0);
    let ball = meshes.add(Sphere::new(0.3).mesh().uv(32, 18));
    commands.spawn((Mesh3d(ball.clone()), MeshMaterial3d(red.clone()), Transform::from_xyz(-2.2, 4.0, 0.5), Body::dynamic().mass(0.6).velocity(Vec3::new(0.4, 0.0, -0.3)), PhysMaterial::RUBBER, Bouncy)); // hollow: 0.6 kg

    // sheet-metal can (hollow: 2 kg) + a stone ball dropped on it -> permanent dent
    let tin = mat(&mut mats, Color::srgb(0.75, 0.77, 0.8), 0.3, 0.9);
    let can = meshes.add(Cylinder::new(0.3, 0.8).mesh().resolution(28).segments(8));
    commands.spawn((Mesh3d(can), MeshMaterial3d(tin), Transform::from_xyz(CAN[0], 0.4, CAN[1]), Body::dynamic().mass(2.0).cells(cells.max(4)), PhysMaterial::METAL, Can));
    let stone = mat(&mut mats, Color::srgb(0.45, 0.44, 0.42), 0.9, 0.0);
    commands.spawn((Mesh3d(meshes.add(Sphere::new(0.22).mesh().ico(3).unwrap())), MeshMaterial3d(stone), Transform::from_xyz(CAN[0] + 0.03, 3.2, CAN[1]), Body::dynamic().fast(), PhysMaterial::STONE));

    // jelly cube + a rubber ball landing on it later
    let green = mats.add(StandardMaterial { base_color: Color::srgba(0.35, 0.85, 0.3, 0.85), perceptual_roughness: 0.2, alpha_mode: AlphaMode::Blend, ..default() });
    let cube = meshes.add(Cuboid::new(0.9, 0.9, 0.9));
    let jellies = 1 + num("jellies", 0);
    for i in 0..jellies {
        let p = if i == 0 { Vec3::new(JELLY[0], 1.0, JELLY[1]) } else { Vec3::new(8.0 + (i % 5) as f32 * 1.4, 1.0 + (i / 5) as f32 * 1.2, -3.0 + ((i / 5) % 3) as f32 * 1.5) };
        let mut e = commands.spawn((Mesh3d(cube.clone()), MeshMaterial3d(green.clone()), Transform::from_translation(p).with_rotation(Quat::from_rotation_y(0.3)), Body::dynamic().cells(cells), PhysMaterial::JELLY));
        if i == 0 {
            e.insert(Jelly);
        } else {
            e.insert(Load(0.729 * 1050.0));
        }
    }
    commands.spawn((Mesh3d(ball), MeshMaterial3d(red), Transform::from_xyz(JELLY[0] + 0.1, 5.0, JELLY[1]), Body::dynamic().mass(4.0), PhysMaterial::RUBBER)); // medicine ball

    // flag on a pole (cloth pinned at its left edge, waving in the wind)
    let pole = mat(&mut mats, Color::srgb(0.25, 0.25, 0.27), 0.5, 0.8);
    commands.spawn((Mesh3d(meshes.add(Cylinder::new(0.05, 3.3))), MeshMaterial3d(pole), Transform::from_xyz(0.0, 1.65, -4.0), Body::fixed(), PhysMaterial::METAL));
    let cloth = mats.add(StandardMaterial { base_color: Color::srgb(0.12, 0.3, 0.85), perceptual_roughness: 0.8, double_sided: true, cull_mode: None::<Face>, ..default() });
    let flag = meshes.add(Plane3d::default().mesh().size(1.6, 1.0).subdivisions(11));
    commands.spawn((Mesh3d(flag), MeshMaterial3d(cloth), Transform::from_xyz(0.85, 2.7, -4.0).with_rotation(Quat::from_rotation_x(FRAC_PI_2)), Body::cloth().pinned(Pin::Left), PhysMaterial::CLOTH));
}

/// Load test `kick=S`: every S simulated seconds throw the load bodies up (keeps them awake: active cost).
fn agitate(mut commands: Commands, cfg: Res<RunConfig>, clock: Res<PhysicsClock>, q: Query<(Entity, &Load)>, mut last: Local<i64>) {
    let Some(every) = cfg.get("kick").and_then(|v| v.parse::<f64>().ok()) else { return };
    let k = (clock.sim_time / every).floor() as i64;
    if k <= *last {
        return;
    }
    *last = k;
    for (i, (e, l)) in q.iter().enumerate() {
        let side = if i % 2 == 0 { 0.6 } else { -0.6 };
        commands.entity(e).insert(Kick(Vec3::new(side, 4.0, 0.3) * l.0));
    }
}

/// Pose `push`: the walker walks +X at 1.3 m/s (after 0.5 s) and shoves the crate row. Deterministic: driven
/// by simulated time.
fn push_walk(cfg: Res<RunConfig>, clock: Res<PhysicsClock>, mut q: Query<&mut Transform, With<Walker>>) {
    if cfg.pose.as_deref() != Some("push") && cfg.get("walk").is_none() {
        return;
    }
    let d = 1.3 * (clock.sim_time as f32 - 0.5).clamp(0.0, 5.0);
    for mut t in &mut q {
        t.translation.x += d;
    }
}

fn report(
    mut rep: ResMut<SceneReport>,
    phys: Res<Physics>,
    can: Query<Entity, With<Can>>,
    jelly: Query<Entity, With<Jelly>>,
    pushed: Query<(&Transform, &PushCrate)>,
    ball: Query<&Transform, With<Bouncy>>,
    clock: Res<PhysicsClock>,
) {
    if let Some(sb) = can.iter().next().and_then(|e| phys.soft_body(e)) {
        let (lo, hi) = sb.aabb();
        rep.set("can_plastic_strain", (sb.plastic_strain() * 1e4).round() / 1e4);
        rep.set("can_height_m", ((hi.y - lo.y) * 1e3).round() / 1e3);
    }
    if let Some(sb) = jelly.iter().next().and_then(|e| phys.soft_body(e)) {
        let (lo, hi) = sb.aabb();
        rep.set("jelly_height_m", ((hi.y - lo.y) * 1e3).round() / 1e3);
        rep.set("jelly_plastic_strain", sb.plastic_strain());
    }
    let dx: f32 = pushed.iter().map(|(t, p)| t.translation.distance(p.0)).fold(0.0, f32::max);
    rep.set("pushed_crate_m", (dx * 1e3).round() / 1e3);
    if let Some(b) = ball.iter().next() {
        rep.set("rubber_ball_y", (b.translation.y * 1e3).round() / 1e3);
    }
    rep.set("sim_time_s", clock.sim_time);
}
