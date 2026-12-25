//! Fractal — the engine's polygon benchmark: a Mandelbulb of 0.5 M triangles, repeated on itself `?depth=1..5` times
//! (0.5 M to 468 M source triangles). `tools/bench.py` runs every depth and prints the table.
use we::advanced::{ClusterSettings, DeviceProfile, FogQuality};
use we::prelude::*;

/// Radius of the root bulb in metres, its radius in the mesh, and child size / parent size.
const ROOT: f32 = 10.0;
const MESH_RADIUS: f32 = 1.2;
const RATIO: f32 = 0.45;

fn main() {
    App::new()
        .add_plugins(WePlugins::new("Fractal").tune_quality(fixed_quality))
        .insert_resource(Heightfield::flat(-8.0, 200.0))
        .insert_resource(Atmosphere { fog_density: 0.0, volumetric_density: 0.0, ambient_brightness: 300.0, ..default() })
        .insert_resource(
            PoseCatalog::new()
                .pose("skin", [6.0, 6.5, 8.5], [0.0, 3.0, 0.0]) // the root's surface fills the frame
                .pose("near", [14.0, 9.0, 19.0], [2.0, 2.0, 0.0])
                .pose("inside", [9.0, 9.0, 9.0], [22.0, 0.0, 0.0]) // between the copies
                .pose("far", [30.0, 17.0, 37.0], [0.0, 0.0, 0.0])
                .pose("overview", [45.0, 25.0, 55.0], [0.0, 0.0, 0.0]),
        )
        .add_systems(Startup, setup)
        .run();
}

/// The numbers of two runs compare only at equal quality: the governor has no rungs to step down to
/// (`?gov=1` gives them back) and the fog pass, which has nothing to do with polygons, is off.
fn fixed_quality(p: &mut DeviceProfile, cfg: &RunConfig) {
    p.knobs.fog_min = FogQuality::Off;
    p.start.fog = FogQuality::Off;
    if cfg.get("gov").as_deref() != Some("1") {
        p.ladder.clear();
        p.knobs.msaa = vec![p.start.msaa]; // else the loading veil may drop it on the heavy depths
    }
}

fn setup(mut commands: Commands, assets: Res<AssetServer>, cfg: Res<RunConfig>, mut report: ResMut<SceneReport>, mut clusters: ResMut<ClusterSettings>) {
    clusters.max_triangles_per_batch = 32 << 20; // measure the load instead of dropping it
    let depth: u32 = cfg.get("depth").and_then(|d| d.parse().ok()).unwrap_or(4).clamp(1, 5);
    let sun = DirectionalLight { illuminance: 9000.0, shadow_maps_enabled: true, ..default() };
    commands.spawn(moonlight(Vec3::new(-0.5, -0.8, -0.6), 0.0)).insert(sun);
    commands.spawn((Walker { flashlight: false, ..Walker::looking(0.0, 60.0, Vec2::ZERO).0 }, Transform::from_xyz(0.0, 0.0, 60.0)));
    let bulb: Handle<_> = assets.load("bulb.wecl");
    let mut copies = 0u32;
    grow(Vec3::ZERO, ROOT, None, depth, &mut |at, radius| {
        copies += 1;
        let t = Transform::from_translation(at).with_scale(Vec3::splat(radius / MESH_RADIUS));
        commands.spawn((ClusterMesh(bulb.clone()), ClusterMaterial { perceptual_roughness: 0.75, ..default() }, t));
    });
    report.set("depth", depth);
    report.set("copies", copies);
}

/// One bulb and, until `depth` runs out, a smaller fractal on each of its six poles (five for a child: the side
/// it stands on is taken).
fn grow(at: Vec3, radius: f32, from: Option<Vec3>, depth: u32, place: &mut impl FnMut(Vec3, f32)) {
    place(at, radius);
    if depth <= 1 {
        return;
    }
    for dir in [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z] {
        if from != Some(dir) {
            grow(at + dir * radius * (1.0 + RATIO), radius * RATIO, Some(-dir), depth - 1, place);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_per_depth_and_no_overlap() {
        for (depth, want) in [(1, 1), (2, 7), (3, 37), (4, 187), (5, 937)] {
            let mut all = vec![];
            grow(Vec3::ZERO, ROOT, None, depth, &mut |at, r| all.push((at, r)));
            assert_eq!(all.len(), want);
            for (i, a) in all.iter().enumerate() {
                assert!(all[..i].iter().all(|b| a.0.distance(b.0) > (a.1 + b.1) * 0.99), "depth {depth}: copy {i} overlaps");
            }
        }
    }
}
