//! Daylight check of cluster PBR (decision 0012): textured terrain/trees/rocks, metallic and emissive
//! cluster instances next to Bevy `StandardMaterial` spheres with the same factors, and a lake whose
//! planar reflection must show the trees. Uses the walker template's generated assets:
//!
//! ```sh
//! (cd examples/walker-template && sh tools/gen-assets.sh)
//! cargo build -p we --example pbr_check
//! CARGO_MANIFEST_DIR=$PWD/examples/walker-template target/debug/examples/pbr_check --pose lake --out lake.png
//! ```
//! Poses: `lake`, `lakeview` (reflection from above), `materials` (cluster vs Bevy PBR side by side), `forest`.
use we::prelude::*;

const LAKE: [f32; 2] = [-34.0, -28.0];

fn main() {
    we::app("PBR check")
        .insert_resource(Atmosphere {
            sky: Color::srgb(0.35, 0.5, 0.75),
            ambient: Color::srgb(0.6, 0.7, 0.9),
            ambient_brightness: 1500.0,
            fog_color: Color::srgb(0.5, 0.6, 0.75),
            fog_density: 0.004,
            volumetric_density: 0.0,
            beam: 0.0,
            ..default()
        })
        .insert_resource(
            PoseCatalog::new()
                .ground_pose("lake", [LAKE[0] + 22.0, LAKE[1] + 14.0], [LAKE[0] - 10.0, LAKE[1] - 8.0])
                .ground_pose("materials", [7.5, 20.0], [7.5, 14.0])
                .ground_pose("forest", [40.0, 30.0], [70.0, 60.0])
                .pose("lakeview", [-30.0, 9.0, -14.0], [-26.0, 4.0, -40.0]),
        )
        .add_systems(Startup, setup)
        .add_systems(Update, populate.run_if(resource_added::<Heightfield>))
        .run();
}

fn setup(mut commands: Commands, assets: Res<AssetServer>, cfg: Res<RunConfig>, mut atm: ResMut<Atmosphere>) {
    // `--sun <lux>` / `--amb <brightness>`: isolate the direct and ambient terms when comparing with Bevy.
    let sun: f32 = cfg.get("sun").and_then(|v| v.parse().ok()).unwrap_or(8000.0);
    if let Some(a) = cfg.get("amb").and_then(|v| v.parse().ok()) {
        atm.ambient_brightness = a;
    }
    let ground = ClusterMaterial { textures: ClusterTextures::load(&assets, "ground"), uv_scale: 6.0, perceptual_roughness: 1.0, ..default() };
    commands.spawn((ClusterMesh(assets.load("terrain-1.wecl")), ground, Terrain));
    commands.spawn(moonlight(Vec3::new(-0.4, -0.8, -0.45), sun));
    commands.spawn(Walker::looking(0.0, 14.0, Vec2::new(6.0, -10.0)));
}

fn populate(mut commands: Commands, ground: Res<Heightfield>, assets: Res<AssetServer>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>) {
    let water = ground.height(LAKE[0], LAKE[1]) + 1.2;
    // Strong reflection: the planar mirror (cluster trees at the reflection LOD) must dominate the surface.
    commands.spawn((Water { reflection: 4.0, ripple: 0.05, ..Water::new(90.0, 90.0) }, Transform::from_xyz(LAKE[0], water, LAKE[1])));
    let tree = assets.load("tree-1.wecl");
    let leaves = ClusterSlot { alpha_cutoff: 0.5, perceptual_roughness: 0.8, ..default() };
    let tree_mat = ClusterMaterial { textures: ClusterTextures::load(&assets, "tree"), slots: vec![leaves], double_sided: true, uv_scale: 2.0, perceptual_roughness: 1.0, variation: 0.35, ..default() };
    let away = |p: Vec3| p.y > water + 0.3 && p.xz().distance(Vec2::new(8.0, 14.0)) > 9.0;
    for p in ground.scatter(260, 1, 4.0, 3.0, away) {
        commands.spawn((ClusterMesh(tree.clone()), tree_mat.clone(), Transform::from_translation(p - Vec3::Y * 0.2)));
    }
    // Trees standing in the shallows in front of the `lake` pose: their mirror images must show.
    for (x, z) in [(-27.0, -25.0), (-31.0, -21.0), (-24.0, -31.0)] {
        commands.spawn((ClusterMesh(tree.clone()), tree_mat.clone(), Transform::from_xyz(x, water - 0.5, z)));
    }
    let rock_mat = ClusterMaterial { textures: ClusterTextures::load(&assets, "rock"), triplanar: true, uv_scale: 0.6, perceptual_roughness: 1.0, ..default() };
    let rock = assets.load("rock-1.wecl");
    // A row of cluster rocks with plain factors (no textures) next to Bevy spheres with the same
    // factors: the cluster shader must match StandardMaterial's response.
    let row = [(0.9, 0.0, Color::srgb(0.6, 0.6, 0.6), LinearRgba::BLACK), (0.35, 0.0, Color::srgb(0.7, 0.2, 0.15), LinearRgba::BLACK), (0.25, 1.0, Color::srgb(0.95, 0.75, 0.4), LinearRgba::BLACK), (0.5, 0.0, Color::srgb(0.1, 0.1, 0.1), LinearRgba::rgb(4.0, 1.2, 0.3))];
    for (i, (rough, metal, color, emissive)) in row.into_iter().enumerate() {
        let x = 3.0 + i as f32 * 3.0;
        let y = ground.height(x, 14.0);
        let m = ClusterMaterial { base_color: color, perceptual_roughness: rough, metallic: metal, emissive, ..default() };
        commands.spawn((ClusterMesh(rock.clone()), m, Transform::from_xyz(x - 0.6, y + 1.0, 14.0).with_scale(Vec3::splat(0.4))));
        let sm = mats.add(StandardMaterial { base_color: color, perceptual_roughness: rough, metallic: metal, emissive, ..default() });
        commands.spawn((Mesh3d(meshes.add(Sphere::new(0.6))), MeshMaterial3d(sm), Transform::from_xyz(x + 0.7, y + 1.0, 14.0)));
    }
    let mut rng = Rng::new(3);
    for p in ground.scatter(40, 2, 4.0, 3.0, away) {
        let s = rng.range(0.6, 1.6);
        commands.spawn((ClusterMesh(rock.clone()), rock_mat.clone(), Transform::from_translation(p - Vec3::Y * 0.3 * s).with_scale(Vec3::splat(s))));
    }
}
