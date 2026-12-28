//! Week 20 demo (not a game) of decision 0039: a valley of thousands of models. The far ones are cards.
//!
//! `?cards=0` far models stay meshes, `?trees=1500`, `?rocks=700`, `?clusterdbg=1`, `?look=off|…`.
use we::prelude::*;

fn main() {
    we::app("we valley")
        .insert_resource(PoseCatalog::new().ground_pose("start", [0.0, 60.0], [-10.0, -40.0]).pose("hill", [20.0, 34.0, 118.0], [0.0, 0.0, 0.0]).pose("above", [90.0, 80.0, 90.0], [0.0, 0.0, 0.0]))
        .insert_resource(Look::golden())
        .insert_resource(Atmosphere {
            sky: Color::srgb(0.85, 0.6, 0.42),
            ambient: Color::srgb(0.75, 0.75, 1.0),
            ambient_brightness: 1400.0,
            fog_color: Color::srgb(0.85, 0.6, 0.42),
            fog_density: 0.0015,
            volumetric_density: 0.0,
            beam: 0.0,
            ..default()
        })
        .add_systems(Startup, setup)
        .add_systems(Update, plant.run_if(resource_added::<Heightfield>))
        .run();
}

fn setup(mut commands: Commands, assets: Res<AssetServer>) {
    commands.spawn((ClusterMesh(assets.load("terrain.wecl")), ClusterMaterial::asset(), Terrain));
    commands.spawn((
        DirectionalLight { illuminance: 9000.0, color: Color::srgb(1.0, 0.72, 0.45), shadow_maps_enabled: true, ..default() },
        Transform::default().looking_to(Vec3::new(-0.8, -0.45, -0.35), Vec3::Y),
    ));
    commands.spawn(Walker { flashlight: false, ..Walker::looking(0.0, 60.0, Vec2::new(-10.0, -40.0)).0 }).insert(Transform::from_xyz(0.0, 0.0, 60.0));
}

fn plant(mut commands: Commands, cfg: Res<RunConfig>, ground: Res<Heightfield>, assets: Res<AssetServer>) {
    let count = |k: &str, n: usize| cfg.get(k).and_then(|v| v.parse().ok()).unwrap_or(n);
    let mut rng = Rng::new(5);
    let mut put = |names: [&'static str; 2], n: usize, seed: u32, gap: f32, size: (f32, f32), sink: f32| {
        let models = names.map(|n| assets.load(n));
        for (i, p) in ground.scatter(n, seed.into(), 3.0, gap, |p| p.xz().distance(Vec2::new(0.0, 60.0)) > 5.0 && (p.x * 0.045).sin() + (p.z * 0.06 + p.x * 0.02).cos() > -0.35).into_iter().enumerate() {
            let s = rng.range(size.0, size.1);
            commands.spawn((
                ClusterMesh(models[i % 2].clone()),
                ClusterMaterial { variation: 0.3, ..ClusterMaterial::asset() },
                Transform::from_translation(p - Vec3::Y * sink * s).with_scale(Vec3::splat(s)).with_rotation(Quat::from_rotation_y(rng.range(0.0, 6.28))),
            ));
        }
    };
    put(["tree-a.wecl", "tree-b.wecl"], count("trees", 1500), 1, 3.0, (0.35, 0.65), 0.0);
    put(["rock-a.wecl", "rock-b.wecl"], count("rocks", 700), 2, 1.5, (0.3, 0.9), 0.25);
}
