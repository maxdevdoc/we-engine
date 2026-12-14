//! The facade promise: `we::prelude` stays small (docs/ARCHITECTURE.md L6: ≤ 150 items).

const LIMIT: usize = 150;

fn prelude_names() -> Vec<String> {
    let src = include_str!("../src/prelude.rs");
    let mut names = vec![];
    let mut in_use = false;
    let mut buf = String::new();
    for line in src.lines() {
        let l = line.split("//").next().unwrap_or("").trim();
        if l.starts_with("pub use ") {
            in_use = true;
            buf.clear();
        }
        if in_use {
            buf.push_str(l);
            buf.push(' ');
            if l.ends_with(';') {
                in_use = false;
                let body = buf.trim_start_matches("pub use ").trim_end().trim_end_matches(';');
                let list = match (body.find('{'), body.rfind('}')) {
                    (Some(a), Some(b)) => body[a + 1..b].to_string(),
                    _ => body.rsplit("::").next().unwrap_or(body).to_string(),
                };
                names.extend(list.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
            }
        }
    }
    names
}

#[test]
fn prelude_is_small_and_unique() {
    let names = prelude_names();
    let mut sorted = names.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), names.len(), "duplicate prelude names");
    println!("prelude items: {}", names.len());
    assert!(names.len() <= LIMIT, "prelude has {} items > {LIMIT}", names.len());
    assert!(names.len() > 40, "parser broke? {names:?}");
}

#[test]
fn prelude_compiles_for_a_tiny_game() {
    use we::prelude::*;
    fn setup(mut commands: Commands, assets: Res<AssetServer>) {
        commands.spawn((ClusterMesh(assets.load("terrain.wecl")), Terrain));
        commands.spawn(moonlight(Vec3::new(-0.3, -1.0, -0.4), 300.0));
        commands.spawn(Walker::at(0.0, 0.0));
    }
    fn forest(mut commands: Commands, ground: Res<Heightfield>) {
        for p in ground.scatter(10, 1, 5.0, 3.0, |_| true) {
            commands.spawn((Transform::from_translation(p), Collider::Circle(0.4)));
        }
    }
    fn cabin(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>) {
        commands.spawn((ProbeVolume::room(Vec3::new(3.0, 1.3, 2.5)), Transform::from_xyz(0.0, 1.3, 0.0)));
        commands.spawn((Mesh3d(meshes.add(Plane3d::default().mesh().size(1.0, 1.4))), Mirror::default(), Transform::from_xyz(-2.9, 1.4, 0.0)));
        commands.spawn((Mesh3d(meshes.add(Sphere::new(0.15))), Chrome::default(), Transform::from_xyz(0.0, 0.9, 0.0)));
        commands.spawn((Mesh3d(meshes.add(Cuboid::new(1.2, 0.9, 0.01))), Glass::default(), Transform::from_xyz(0.0, 1.4, -2.5)));
    }
    let _ = (setup, forest, cabin);
    let _ = PoseCatalog::new().ground_pose("start", [0.0, 0.0], [0.0, -10.0]);
    assert_eq!(Profile::IPhone15.id(), "iphone-15");
    let _: fn(&str) -> App = we::app;
}
