//! Walker Template — night forest walker on `we`. Run: `we build web && we run --device mac-chrome --port 4410`.
use we::prelude::*;

const CABIN: [f32; 2] = [6.0, -10.0];
const LAKE: [f32; 2] = [-34.0, -28.0];

fn main() {
    we::app("Walker Template")
        .insert_resource(
            PoseCatalog::new() // `we snapshot --poses start,cabin,lake,forest,overview`
                .ground_pose("start", [0.0, 14.0], CABIN)
                .ground_pose("cabin", [CABIN[0] + 1.0, CABIN[1] + 6.0], CABIN)
                .ground_pose("lake", [LAKE[0] + 16.0, LAKE[1] + 10.0], LAKE)
                .ground_pose("forest", [40.0, 30.0], [70.0, 60.0])
                .pose("overview", [20.0, 45.0, 45.0], [0.0, 5.0, -10.0]),
        )
        .add_systems(Startup, setup)
        .add_systems(Update, (populate.run_if(resource_added::<Heightfield>), drift))
        .run();
}

/// Your own components/resources derive like in any Bevy game (the template's Cargo.toml lists `bevy` without
/// features for that).
#[derive(Component)]
struct Firefly;
#[derive(Resource, Default)]
struct Fireflies(u32);

fn setup(mut commands: Commands, assets: Res<AssetServer>, sounds: Res<Sounds>) {
    commands.spawn(sounds.ambient(SoundKind::Wind, 0.25)); // procedural, no audio files
    commands.spawn(sounds.at(SoundKind::Crickets, Vec3::new(LAKE[0], 2.0, LAKE[1]), 0.5));
    // PBR materials: texture sets from tools/gen-assets.sh (`<name>.base|normal|orm.wetex`), factors like StandardMaterial
    let ground = ClusterMaterial { textures: ClusterTextures::load(&assets, "ground"), uv_scale: 6.0, perceptual_roughness: 1.0, ..default() };
    commands.spawn((ClusterMesh(assets.load("terrain-1.wecl")), ground, Terrain));
    commands.spawn(moonlight(Vec3::new(-0.35, -1.0, -0.5), 1500.0));
    commands.spawn(Walker::looking(0.0, 14.0, Vec2::from(CABIN)));
}

/// Runs once the terrain is loaded (heights known): lake, cabin, trees, rocks.
fn populate(mut commands: Commands, ground: Res<Heightfield>, assets: Res<AssetServer>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>) {
    let water = ground.height(LAKE[0], LAKE[1]) + 1.2;
    commands.insert_resource(WalkArea { margin: 3.0, min_ground: Some(water + 0.15) });
    // mist in the hollows and over the lake, thinning out above
    commands.insert_resource(Atmosphere { fog_height: Some(water + 1.5), fog_falloff: 0.35, ..default() });
    // a few warm fireflies near the cabin (own component + resource)
    let mut n = 0;
    for p in ground.scatter(6, 9, 2.0, 1.0, |p| p.xz().distance(Vec2::from(CABIN)) < 9.0) {
        commands.spawn((PointLight { color: Color::srgb(1.0, 0.8, 0.4), intensity: 600.0, range: 3.0, shadow_maps_enabled: false, ..default() }, Transform::from_translation(p + Vec3::Y * 1.2), Firefly));
        n += 1;
    }
    commands.insert_resource(Fireflies(n));
    commands.spawn((Water::new(90.0, 90.0), Transform::from_xyz(LAKE[0], water, LAKE[1]))); // reflects trees, rocks, cabin
    // cabin: walls + roof + warm window light (planks texture; ORM = occlusion R, roughness G, metallic B)
    let y = ground.height(CABIN[0], CABIN[1]);
    let orm = assets.load("planks.orm.wetex");
    let wood = mats.add(StandardMaterial {
        base_color_texture: Some(assets.load("planks.base.wetex")),
        metallic_roughness_texture: Some(orm.clone()),
        occlusion_texture: Some(orm),
        perceptual_roughness: 1.0,
        uv_transform: we::bevy::math::Affine2::from_scale(Vec2::new(2.0, 1.0)),
        ..default()
    });
    commands.spawn((Mesh3d(meshes.add(Cuboid::new(5.0, 2.8, 4.0))), MeshMaterial3d(wood.clone()), Transform::from_xyz(CABIN[0], y + 1.2, CABIN[1]), Collider::Rect(Vec2::new(2.5, 2.0))));
    commands.spawn((Mesh3d(meshes.add(Cuboid::new(5.6, 0.25, 4.8))), MeshMaterial3d(wood), Transform::from_xyz(CABIN[0], y + 2.75, CABIN[1])));
    commands.spawn((PointLight { color: Color::srgb(1.0, 0.62, 0.3), intensity: 120_000.0, range: 14.0, shadow_maps_enabled: false, ..default() }, Transform::from_xyz(CABIN[0], y + 1.4, CABIN[1] + 2.3)));
    // forest: instanced cluster-LOD meshes; colliders on trunks and rocks
    let away = |p: Vec3| p.y > water + 0.3 && p.xz().distance(Vec2::from(CABIN)) > 7.0 && p.xz().distance(Vec2::new(0.0, 14.0)) > 3.0;
    let trees = [assets.load("tree-1.wecl"), assets.load("tree-2.wecl")];
    // tree slots: 0 = bark (tubes), 1 = leaf cards (alpha mask); textures `tree.*.wetex` hold one layer per slot
    let leaves = ClusterSlot { alpha_cutoff: 0.5, perceptual_roughness: 0.8, ..default() };
    let tree_mat = ClusterMaterial { textures: ClusterTextures::load(&assets, "tree"), slots: vec![leaves], double_sided: true, uv_scale: 2.0, perceptual_roughness: 1.0, variation: 0.35, ..default() };
    let mut rng = Rng::new(7);
    for (i, p) in ground.scatter(320, 1, 4.0, 3.0, away).into_iter().enumerate() {
        let s = rng.range(0.8, 1.25);
        let t = Transform::from_translation(p - Vec3::Y * 0.2).with_rotation(Quat::from_rotation_y(rng.range(0.0, std::f32::consts::TAU))).with_scale(Vec3::splat(s));
        commands.spawn((ClusterMesh(trees[i % 2].clone()), tree_mat.clone(), t, Collider::Circle(0.3)));
    }
    let rocks = [assets.load("rock-1.wecl"), assets.load("rock-7.wecl")];
    // rocks have no good UVs: triplanar mapping (uv_scale = texture tiles per metre)
    let rock_mat = ClusterMaterial { textures: ClusterTextures::load(&assets, "rock"), triplanar: true, uv_scale: 0.6, perceptual_roughness: 1.0, variation: 0.5, ..default() };
    for (i, p) in ground.scatter(140, 2, 4.0, 2.5, away).into_iter().enumerate() {
        let s = rng.range(0.4, 1.8);
        let t = Transform::from_translation(p - Vec3::Y * 0.3 * s).with_rotation(Quat::from_rotation_y(rng.range(0.0, std::f32::consts::TAU))).with_scale(Vec3::splat(s));
        commands.spawn((ClusterMesh(rocks[i % 2].clone()), rock_mat.clone(), t, Collider::Circle(0.9)));
    }
}

/// Fireflies bob; their count goes into the `we run` report (`scene.fireflies`).
fn drift(time: Res<Time>, mut q: Query<&mut Transform, With<Firefly>>, n: Option<Res<Fireflies>>, mut report: ResMut<SceneReport>) {
    for (i, mut t) in q.iter_mut().enumerate() {
        t.translation.y += (time.elapsed_secs() * 1.7 + i as f32).sin() * 0.004;
    }
    if let Some(n) = n.filter(|n| n.is_added()) {
        report.set("fireflies", n.0);
    }
}
