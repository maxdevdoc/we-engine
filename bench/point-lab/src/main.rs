//! Point-light shadow lab (ADR 0023): a room with a door and a window, a table, a chair, a lamp; outside a crate
//! under the window and a post by the door. Flags:
//!   ?mesh=cluster|bevy|mix   geometry as ClusterMesh (default), plain Mesh3d, or cluster shell + Mesh3d props
//!   ?shadow=0|1              lamp shadow_maps_enabled (default 1)
//!   ?move=1                  the lamp circles (shadow maps redrawn every frame)
//!   ?rooms=N                 N rooms in a row, 14 m apart, one lamp each (cost per light)
use we::prelude::*;

const BOXES: &str = include_str!("../boxes.txt");

fn main() {
    we::app("Point lab")
        .insert_resource(
            PoseCatalog::new()
                .pose("inside", [1.7, 1.7, 1.8], [-1.0, 0.4, -1.2])
                .pose("outside", [-7.5, 3.0, 4.5], [-2.0, 0.6, 0.0])
                .pose("door", [3.0, 1.7, 7.0], [0.6, 0.8, 1.5]),
        )
        .add_systems(Startup, setup)
        .add_systems(Update, move_lamp)
        .run();
}

#[derive(Component)]
struct Lamp(Vec3);

fn boxes(group: &str) -> Vec<(Vec3, Vec3)> {
    BOXES
        .lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() != 7 || f[0] != group {
                return None;
            }
            let n: Vec<f32> = f[1..].iter().map(|x| x.parse().unwrap()).collect();
            Some((Vec3::new(n[0], n[1], n[2]), Vec3::new(n[3], n[4], n[5])))
        })
        .collect()
}

fn setup(mut commands: Commands, assets: Res<AssetServer>, cfg: Res<RunConfig>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>) {
    let mode = cfg.get("mesh").unwrap_or_else(|| "cluster".into());
    let shadow = cfg.get("shadow").as_deref() != Some("0");
    let rooms = cfg.get("rooms").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).max(1);
    let colour = |g: &str| match g {
        "shell" => Color::srgb(0.75, 0.68, 0.58),
        "props" => Color::srgb(0.55, 0.35, 0.2),
        _ => Color::srgb(0.35, 0.4, 0.3),
    };
    let cluster = |g: &str| match mode.as_str() {
        "bevy" => false,
        "mix" => g != "props",
        _ => true,
    };
    let std_mat: Vec<(String, Handle<StandardMaterial>)> = ["shell", "props", "ground"]
        .iter()
        .map(|g| (g.to_string(), mats.add(StandardMaterial { base_color: colour(g), perceptual_roughness: 0.9, ..default() })))
        .collect();
    for room in 0..rooms {
        let o = Vec3::new(room as f32 * 14.0, 0.0, 0.0);
        for g in ["shell", "props"] {
            if cluster(g) {
                let m = ClusterMaterial { base_color: colour(g), perceptual_roughness: 0.9, ..default() };
                commands.spawn((ClusterMesh(assets.load(format!("{g}.wecl"))), m, Transform::from_translation(o)));
            } else {
                let mat = std_mat.iter().find(|(n, _)| n == g).unwrap().1.clone();
                for (lo, hi) in boxes(g) {
                    commands.spawn((Mesh3d(meshes.add(Cuboid::from_corners(lo, hi))), MeshMaterial3d(mat.clone()), Transform::from_translation(o + (lo + hi) * 0.5)));
                }
            }
        }
        let p = o + Vec3::new(0.0, 1.9, 0.0);
        commands.spawn((
            PointLight { color: Color::srgb(1.0, 0.78, 0.5), intensity: 80_000.0, range: 12.0, radius: 0.05, shadow_maps_enabled: shadow, ..default() },
            Transform::from_translation(p),
            Lamp(p),
        ));
        let bulb = mats.add(StandardMaterial { base_color: Color::BLACK, emissive: LinearRgba::rgb(40.0, 30.0, 18.0), ..default() });
        commands.spawn((Mesh3d(meshes.add(Sphere::new(0.06))), MeshMaterial3d(bulb), Transform::from_translation(p), NotShadowCaster, Lamp(p)));
    }
    let span = rooms as f32 * 14.0;
    let gm = colour("ground");
    if cluster("ground") {
        for room in 0..rooms {
            let m = ClusterMaterial { base_color: gm, perceptual_roughness: 0.9, ..default() };
            commands.spawn((ClusterMesh(assets.load("ground.wecl")), m, Transform::from_xyz(room as f32 * 14.0, 0.0, 0.0)));
        }
    } else {
        let mat = std_mat.iter().find(|(n, _)| n == "ground").unwrap().1.clone();
        let (lo, hi) = (Vec3::new(-15.0, -0.1, -15.0), Vec3::new(span + 1.0, 0.0, 15.0));
        commands.spawn((Mesh3d(meshes.add(Cuboid::from_corners(lo, hi))), MeshMaterial3d(mat), Transform::from_translation((lo + hi) * 0.5)));
    }
    commands.spawn(moonlight(Vec3::new(0.3, -1.0, -0.4), 12.0));
    let (w, t) = Walker::looking(1.7, 1.8, Vec2::new(-1.0, -1.2));
    commands.spawn((Walker { flashlight: false, ..w }, t));
}

fn move_lamp(time: Res<Time>, cfg: Res<RunConfig>, mut q: Query<(&mut Transform, &Lamp)>) {
    if cfg.get("move").as_deref() != Some("1") {
        return;
    }
    let t = time.elapsed_secs();
    for (mut tr, l) in &mut q {
        tr.translation = l.0 + Vec3::new(0.5 * t.cos(), 0.0, 0.5 * t.sin());
    }
}
