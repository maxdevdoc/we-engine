//! Weather spike (week 15, decision 0032): a night camp with a camp fire, and rain / snow / fog over the forest
//! and the lake. Everything comes from two things of the facade: the `Weather` resource and the `Fire` component.
//!
//! Page flags (`we run --query '…'`; natively `--weather rain`):
//! * `weather=clear|fog|rain|snow` (default clear), `wi=0.8` intensity, `wind=x,z` (m/s);
//! * `fire=0` no camp fire, `fires=N` extra fires in a ring (cost A/B), `fireshadow=0` no shadow from the fire;
//! * `flash=1` flashlight on (rain and snow light up in the beam);
//! * `hdr=1` HDR camera + bloom (the flames glow; four more pipelines: decision 0030);
//! * engine flags: `fx=off|low|medium|high` (particle budget), `particles=<scale>`, `fog=off|low|medium|high`.
//!
//! Poses: `fire` (close on the camp fire), `camp` (the camp from a few metres), `lake` (over the water: rain
//! rings), `forest` (into the trees: snowfall, fog). Assets: `sh tools/gen-assets.sh` (procedural, CC0).

use we::bevy::camera::Hdr;
use we::bevy::core_pipeline::tonemapping::Tonemapping;
use we::bevy::post_process::bloom::Bloom;
use we::prelude::*;

const CAMP: [f32; 2] = [3.0, 8.0];
const LAKE: [f32; 2] = [-34.0, -28.0];

fn main() {
    we::app("Weather")
        .add_systems(Startup, setup)
        .add_systems(Update, (populate.run_if(resource_added::<Heightfield>), camera_look))
        .run();
}

fn weather_from(cfg: &RunConfig) -> Weather {
    let i = cfg.get("wi").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.8);
    let mut w = match cfg.get("weather").as_deref() {
        Some("fog") => Weather::fog(i),
        Some("rain") => Weather::rain(i),
        Some("snow") => Weather::snow(i),
        _ => Weather::clear(),
    };
    if let Some(v) = cfg.get("wind") {
        let mut it = v.split(',').filter_map(|s| s.trim().parse::<f32>().ok());
        if let (Some(x), Some(z)) = (it.next(), it.next()) {
            w = w.with_wind(x, z);
        }
    }
    w
}

fn setup(mut commands: Commands, assets: Res<AssetServer>, cfg: Res<RunConfig>) {
    commands.insert_resource(weather_from(&cfg));
    let ground = ClusterMaterial { textures: ClusterTextures::load(&assets, "ground"), uv_scale: 6.0, perceptual_roughness: 1.0, ..default() };
    commands.spawn((ClusterMesh(assets.load("terrain-1.wecl")), ground, Terrain));
    commands.spawn(moonlight(Vec3::new(-0.35, -1.0, -0.5), 1200.0));
    let mut walker = Walker::looking(0.0, 14.0, Vec2::from(CAMP));
    walker.0.flashlight = cfg.get("flash").as_deref() == Some("1");
    commands.spawn(walker);
}

/// `?hdr=1`: HDR + bloom on the walker camera.
fn camera_look(mut commands: Commands, cams: Query<Entity, Added<WalkerCamera>>, cfg: Res<RunConfig>) {
    if cfg.get("hdr").as_deref() != Some("1") {
        return;
    }
    for e in &cams {
        commands.entity(e).insert((Hdr, Bloom { intensity: 0.2, ..Bloom::NATURAL }, Tonemapping::AcesFitted));
    }
}

/// Runs once the terrain is loaded: lake, camp, forest, poses.
fn populate(mut commands: Commands, ground: Res<Heightfield>, assets: Res<AssetServer>, cfg: Res<RunConfig>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>, mut report: ResMut<SceneReport>) {
    let water = ground.height(LAKE[0], LAKE[1]) + 1.2;
    commands.insert_resource(WalkArea { margin: 3.0, min_ground: Some(water + 0.15) });
    commands.insert_resource(Atmosphere { fog_height: Some(water + 2.5), fog_falloff: 0.25, ..default() });
    commands.spawn((Water::new(90.0, 90.0), Transform::from_xyz(LAKE[0], water, LAKE[1])));

    // the camp: a fire in a ring of stones, crossed logs, two logs to sit on
    let camp = Vec3::new(CAMP[0], ground.height(CAMP[0], CAMP[1]), CAMP[1]);
    let n_fires = if cfg.get("fire").as_deref() == Some("0") { 0 } else { 1 };
    let shadows = cfg.get("fireshadow").as_deref() != Some("0");
    if n_fires > 0 {
        commands.spawn((Fire { shadows, ..Fire::campfire() }, Transform::from_translation(camp)));
    }
    // `?fires=N`: more fires around the camp (cost of many fires)
    let extra = cfg.get("fires").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    for i in 0..extra {
        let a = i as f32 / extra.max(1) as f32 * std::f32::consts::TAU;
        let (x, z) = (camp.x + 7.0 * a.cos(), camp.z + 7.0 * a.sin());
        commands.spawn((Fire { shadows: false, ..Fire::torch() }, Transform::from_xyz(x, ground.height(x, z) + 1.2, z)));
    }
    report.set("fires", n_fires + extra);
    let stone = mats.add(StandardMaterial { base_color: Color::srgb(0.32, 0.31, 0.3), perceptual_roughness: 0.95, ..default() });
    let stone_mesh = meshes.add(Sphere::new(0.13).mesh().ico(2).unwrap());
    let mut rng = Rng::new(3);
    for i in 0..11 {
        let a = i as f32 / 11.0 * std::f32::consts::TAU;
        let s = rng.range(0.8, 1.3);
        commands.spawn((
            Mesh3d(stone_mesh.clone()),
            MeshMaterial3d(stone.clone()),
            Transform::from_xyz(camp.x + a.cos() * 0.55, ground.height(camp.x + a.cos() * 0.55, camp.z + a.sin() * 0.55) + 0.05, camp.z + a.sin() * 0.55).with_scale(Vec3::new(s, s * 0.7, s * rng.range(0.8, 1.2))),
        ));
    }
    let wood = mats.add(StandardMaterial { base_color: Color::srgb(0.16, 0.1, 0.06), perceptual_roughness: 0.9, ..default() });
    // burning logs: charred, glowing from inside
    let charred = mats.add(StandardMaterial { base_color: Color::srgb(0.42, 0.09, 0.02), unlit: true, ..default() });
    let log = meshes.add(Cylinder::new(0.055, 0.75));
    for i in 0..5 {
        let a = i as f32 / 5.0 * std::f32::consts::TAU + 0.3;
        // leaning toward the middle like a small teepee
        let t = Transform::from_translation(camp + Vec3::new(a.cos() * 0.17, 0.2, a.sin() * 0.17))
            .with_rotation(Quat::from_rotation_y(-a) * Quat::from_rotation_z(0.95));
        commands.spawn((Mesh3d(log.clone()), MeshMaterial3d(charred.clone()), t, NotShadowCaster));
    }
    let seat = meshes.add(Cylinder::new(0.17, 1.7));
    for (dx, dz, yaw) in [(-1.7_f32, 0.5_f32, 0.3_f32), (1.2, 1.6, 2.2)] {
        let (x, z) = (camp.x + dx, camp.z + dz);
        commands.spawn((
            Mesh3d(seat.clone()),
            MeshMaterial3d(wood.clone()),
            Transform::from_xyz(x, ground.height(x, z) + 0.15, z).with_rotation(Quat::from_rotation_y(yaw) * Quat::from_rotation_z(std::f32::consts::FRAC_PI_2)),
            Collider::Circle(0.5),
        ));
    }

    // forest and rocks, kept off the camp and the start
    let away = |p: Vec3| p.y > water + 0.3 && p.xz().distance(Vec2::from(CAMP)) > 4.5 && p.xz().distance(Vec2::new(0.0, 14.0)) > 3.0;
    let trees = [assets.load("tree-1.wecl"), assets.load("tree-2.wecl")];
    let leaves = ClusterSlot { alpha_cutoff: 0.5, perceptual_roughness: 0.8, ..default() };
    let tree_mat = ClusterMaterial { textures: ClusterTextures::load(&assets, "tree"), slots: vec![leaves], double_sided: true, uv_scale: 2.0, perceptual_roughness: 1.0, variation: 0.35, ..default() };
    for (i, p) in ground.scatter(320, 1, 4.0, 3.0, away).into_iter().enumerate() {
        let s = rng.range(0.8, 1.25);
        let t = Transform::from_translation(p - Vec3::Y * 0.2).with_rotation(Quat::from_rotation_y(rng.range(0.0, std::f32::consts::TAU))).with_scale(Vec3::splat(s));
        commands.spawn((ClusterMesh(trees[i % 2].clone()), tree_mat.clone(), t, Collider::Circle(0.3)));
    }
    let rocks = [assets.load("rock-1.wecl"), assets.load("rock-7.wecl")];
    let rock_mat = ClusterMaterial { textures: ClusterTextures::load(&assets, "rock"), triplanar: true, uv_scale: 0.6, perceptual_roughness: 1.0, variation: 0.5, ..default() };
    for (i, p) in ground.scatter(140, 2, 4.0, 2.5, away).into_iter().enumerate() {
        let s = rng.range(0.4, 1.8);
        let t = Transform::from_translation(p - Vec3::Y * 0.3 * s).with_rotation(Quat::from_rotation_y(rng.range(0.0, std::f32::consts::TAU))).with_scale(Vec3::splat(s));
        commands.spawn((ClusterMesh(rocks[i % 2].clone()), rock_mat.clone(), t, Collider::Circle(0.9)));
    }

    // poses (heights known now)
    let eye = |x: f32, z: f32, up: f32| [x, ground.height(x, z) + up, z];
    // the shore toward the camp: walk out of the lake until the ground is dry, then two steps more
    let dir = (Vec2::from(CAMP) - Vec2::from(LAKE)).normalize();
    let mut d = 0.0;
    while d < 60.0 && ground.height(LAKE[0] + dir.x * d, LAKE[1] + dir.y * d) < water + 0.25 {
        d += 0.5;
    }
    let shore = [LAKE[0] + dir.x * (d + 1.5), LAKE[1] + dir.y * (d + 1.5)];
    commands.insert_resource(
        PoseCatalog::new()
            .pose("fire", eye(camp.x - 1.6, camp.z + 2.4, 1.15), [camp.x, camp.y + 0.75, camp.z])
            .pose("camp", eye(camp.x - 3.5, camp.z + 6.5, 1.65), [camp.x, camp.y + 1.1, camp.z])
            .pose("lake", [shore[0], water.max(ground.height(shore[0], shore[1])) + 1.65, shore[1]], [LAKE[0] + dir.x * (d - 9.0), water, LAKE[1] + dir.y * (d - 9.0)])
            .pose("forest", eye(30.0, 26.0, 1.65), [60.0, ground.height(60.0, 52.0) + 3.0, 52.0]),
    );
}
