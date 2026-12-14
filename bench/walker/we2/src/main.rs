//! «Поляна» — night walk to an abandoned log cabin by a lake (benchmark B2 on `we`).
//! Run: `sh tools/gen-assets.sh && we build web && we run --device mac-chrome --port 4570`.
use std::f32::consts::{PI, TAU};
use we::prelude::*;

/// Lake centre on the template terrain (`terrain-1.wecl`: a hollow there holds the water).
const LAKE: Vec2 = Vec2::new(-34.0, -28.0);
const POSES: [&str; 6] = ["start", "porch", "inside", "lake", "forest", "overview"];
/// Debug-only pose (top-down map), in the catalog only while pinned: `--query pose=top`.
const DEBUG_POSE: &str = "top";

fn main() {
    // Placeholder poses with the right names: `populate` replaces them once the cabin site is known.
    let mut cat = PoseCatalog::new();
    for n in POSES.iter().chain([&DEBUG_POSE]) {
        cat = cat.ground_pose(n, [0.0, 0.0], [0.0, -10.0]);
    }
    we::app("Поляна")
        .insert_resource(cat)
        .add_systems(Startup, (setup, tune_governor))
        .add_systems(Update, (populate.run_if(resource_added::<Heightfield>), look, flicker))
        .run();
}

/// Where the cabin stands (found on the terrain once it is loaded).
#[derive(Resource, Clone, Copy)]
struct Site {
    pos: Vec3,
    yaw: f32,
    /// Distance to open water straight out of the front door, m.
    shore: f32,
}
impl Site {
    /// Cabin-local (x, y, z) -> world.
    fn at(&self, x: f32, y: f32, z: f32) -> Vec3 {
        self.pos + Quat::from_rotation_y(self.yaw) * Vec3::new(x, y, z)
    }
}

#[derive(Component)]
struct Flicker(f32, f32);

fn setup(mut commands: Commands, assets: Res<AssetServer>, sounds: Res<Sounds>) {
    commands.spawn(sounds.ambient(SoundKind::Wind, 0.22));
    commands.spawn(sounds.at(SoundKind::Crickets, Vec3::new(LAKE.x + 14.0, 1.0, LAKE.y + 8.0), 0.45));
    let ground = ClusterMaterial { textures: ClusterTextures::load(&assets, "ground"), uv_scale: 6.0, perceptual_roughness: 1.0, ..default() };
    commands.spawn((ClusterMesh(assets.load("terrain-1.wecl")), ground, Terrain));
    // low moon behind the lake: long shafts through the trunks, a glitter path on the water
    commands.spawn(moonlight(Vec3::new(0.55, -0.45, 0.6), 1400.0));
    commands.spawn(Sky { stars: 1.4, clouds: 0.35, ..Sky::moonlit() });
    let (w, t) = Walker::looking(0.0, 14.0, Vec2::ZERO);
    commands.spawn((Walker { run_speed: 6.5, ..w }, t));
}

/// The fog that makes the flashlight beam and the moon shafts visible is this game's main look, and on the
/// iPhone 11 medium fog measured within noise of no fog (22.1 vs 22.2 ms GPU p50, same knobs), so the built-in
/// ladders are re-ordered: volumetric fog is given up last, after resolution and LOD.
fn tune_governor(mut gov: ResMut<we::advanced::QualityGovernor>, cfg: Res<RunConfig>, mut report: ResMut<SceneReport>) {
    use we_quality::{FogQuality, Governor, Step};
    if cfg.knobs.is_some() || cfg.get("tune").as_deref() == Some("0") {
        return; // pinned knobs or A/B against the stock ladder
    }
    let mut p = gov.profile().clone();
    let floor = if p.id.starts_with("iphone") || p.id.starts_with("android") { FogQuality::Medium } else { FogQuality::Medium };
    p.knobs.fog_max = p.knobs.fog_max.max(floor);
    p.start.fog = p.start.fog.max(floor);
    let fog_steps: Vec<Step> = p.ladder.iter().copied().filter(|s| matches!(s, Step::Fog(f) if *f < floor)).collect();
    p.ladder.retain(|s| !matches!(s, Step::Fog(f) if *f < floor));
    p.ladder.extend(fog_steps);
    // Desktop: start at the rung where this scene settled in every governed Mac run (res 0.67, MSAA off,
    // 2048 shadows, medium fog) instead of 4K + MSAA 4: no 5-10 s descent with dropped frames at startup.
    let start = if cfg.level > 0 { cfg.level } else if p.id.starts_with("mac") || p.id.starts_with("desktop") { 10 } else { 0 };
    let enabled = gov.0.enabled;
    gov.0 = Governor::with_level(p, start);
    gov.0.enabled = enabled;
    report.set("ladder", "fog last (game-tuned)");
}

/// Post effects on the walker camera: HDR + bloom (glowing windows, lamp, flashlight hot spot).
fn look(mut commands: Commands, cam: Option<Single<Entity, Added<WalkerCamera>>>, cfg: Res<RunConfig>) {
    if let Some(cam) = cam.filter(|_| cfg.get("bloom").as_deref() != Some("0")) {
        commands.entity(*cam).insert((we::bevy::camera::Hdr, we::bevy::post_process::bloom::Bloom { intensity: 0.12, ..we::bevy::post_process::bloom::Bloom::NATURAL }));
    }
}

/// Warm lights breathe a little (oil lamp, stove).
fn flicker(time: Res<Time>, mut q: Query<(&mut PointLight, &Flicker)>) {
    let t = time.elapsed_secs();
    for (mut l, f) in &mut q {
        let n = (t * 7.3 + f.1).sin() * 0.5 + (t * 13.1 + f.1 * 2.0).sin() * 0.3 + (t * 2.1).sin() * 0.2;
        l.intensity = f.0 * (1.0 + 0.08 * n);
    }
}

/// Flattest dry spot on the lake shore, front (+Z local) facing the water.
fn find_site(g: &Heightfield, water: f32) -> Site {
    let (min, max) = g.bounds();
    let mut best = (f32::MAX, Vec2::ZERO);
    for ri in 0..14 {
        for ai in 0..72 {
            let r = 18.0 + ri as f32 * 2.0;
            let a = ai as f32 / 72.0 * TAU;
            let c = LAKE + Vec2::new(a.cos(), a.sin()) * r;
            if c.x < min.x + 14.0 || c.y < min.y + 14.0 || c.x > max.x - 14.0 || c.y > max.y - 14.0 {
                continue;
            }
            let (mut lo, mut hi) = (f32::MAX, f32::MIN);
            for i in -2..=2 {
                for j in -2..=2 {
                    let h = g.height(c.x + i as f32 * 2.0, c.y + j as f32 * 2.0);
                    lo = lo.min(h);
                    hi = hi.max(h);
                }
            }
            if lo < water + 0.9 {
                continue;
            }
            // water within ~10 m toward the lake centre: a cabin *by* the lake
            let toward = (LAKE - c).normalize();
            let shore = (1..=20).find(|k| g.height(c.x + toward.x * *k as f32, c.y + toward.y * *k as f32) < water).map_or(30.0, |k| k as f32);
            let score = (hi - lo) * 3.0 + (shore - 9.0).abs() * 0.3;
            if score < best.0 {
                best = (score, c);
            }
        }
    }
    let c = best.1;
    let d = LAKE - c;
    let mut hi = f32::MIN;
    for i in -2..=2 {
        for j in -2..=2 {
            hi = hi.max(g.height(c.x + i as f32 * 1.6, c.y + j as f32 * 1.4));
        }
    }
    // face the nearest open water (not just the lake centre: a point of land may be in between)
    let mut face = (f32::MAX, d.x.atan2(d.y));
    for ai in 0..96 {
        let a = ai as f32 / 96.0 * TAU;
        let dir = Vec2::new(a.sin(), a.cos());
        if let Some(k) = (4..60).find(|k| g.height(c.x + dir.x * *k as f32, c.y + dir.y * *k as f32) < water - 0.3) {
            if (k as f32) < face.0 {
                face = (k as f32, a);
            }
        }
    }
    Site { pos: Vec3::new(c.x, hi + 0.05, c.y), yaw: face.1, shore: face.0 }
}

#[allow(clippy::too_many_arguments)]
fn populate(
    mut commands: Commands,
    ground: Res<Heightfield>,
    assets: Res<AssetServer>,
    sounds: Res<Sounds>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut mats: ResMut<Assets<StandardMaterial>>,
    mut report: ResMut<SceneReport>,
    mut walkers: Query<(&mut Walker, &mut Transform)>,
    cfg: Res<RunConfig>,
) {
    // A/B flags for measuring what costs what: ?grass=0..1 ?ferns=0..1 ?trees=0..1 ?spots=0|1 ?lamps=0|1
    let frac = |k: &str| cfg.get(k).and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.0);
    let g = &*ground;
    let water = g.height(LAKE.x, LAKE.y) + 1.2;
    commands.insert_resource(WalkArea { margin: 3.0, min_ground: Some(water + 0.15) });
    commands.insert_resource(Atmosphere {
        volumetric_density: 0.045,
        beam: 0.1,
        fog_height: Some(water + 1.2),
        fog_falloff: 0.45,
        fog_density: 0.025,
        ambient_brightness: 60.0,
        ..default()
    });
    commands.spawn((Water { ripple: 0.6, ..Water::new(110.0, 110.0) }, Transform::from_xyz(LAKE.x, water, LAKE.y)));

    let site = find_site(g, water);
    commands.insert_resource(site);
    report.set("cabin", format!("{:.1},{:.1},{:.1} yaw {:.2} shore {:.0} m", site.pos.x, site.pos.y, site.pos.z, site.yaw, site.shore));
    let s2 = |x: f32, z: f32| {
        let p = site.at(x, 0.0, z);
        [p.x, p.z]
    };
    let v3 = |p: Vec3| [p.x, p.y, p.z];
    // poses (ground poses: eye 1.65 m over the terrain)
    let mut cat = PoseCatalog::new()
            .ground_pose("start", s2(-12.0, -13.0), s2(0.0, 1.0))
            .ground_pose("porch", s2(1.5, 9.0), s2(0.0, 1.0))
            .pose("inside", v3(site.at(1.9, 1.6, 1.7)), v3(site.at(-1.2, 0.8, -1.5)))
            .ground_pose("lake", s2(-6.0, 9.5), s2(14.0, 34.0))
            .ground_pose("forest", s2(10.0, -16.0), { let f = Vec2::from(s2(10.0, -16.0)) + Vec2::new(-0.55, -0.6) * 25.0; [f.x, f.y] })
            .pose("overview", v3(site.at(3.0, 2.2, site.shore + 14.0)), v3(site.at(0.0, 1.8, 0.0)));
    if cfg.pose.as_deref() == Some(DEBUG_POSE) {
        cat = cat.pose(DEBUG_POSE, v3(site.at(0.0, 90.0, 12.0)), v3(site.at(0.0, 0.0, 11.0)));
    }
    commands.insert_resource(cat);
    // the walker starts at the edge of the woods, looking at the lit windows
    let start = Vec2::from(s2(-12.0, -13.0));
    let to = Vec2::from(s2(0.0, 1.0));
    for (mut w, mut t) in &mut walkers {
        let d = (to - start).normalize();
        w.yaw = f32::atan2(-d.x, -d.y);
        t.translation.x = start.x;
        t.translation.z = start.y;
    }

    // ---- the cabin: one cluster mesh (log walls, roof, porch, chimney, furniture), 7 material slots ----
    let rot = Quat::from_rotation_y(site.yaw);
    let slot = |c: Color, r: f32| ClusterSlot { base_color: c, perceptual_roughness: r, ..default() };
    let cabin_mat = ClusterMaterial {
        textures: ClusterTextures::load(&assets, "cabin"),
        base_color: Color::srgb(0.62, 0.52, 0.42), // slot 0: weathered logs
        perceptual_roughness: 0.95,
        uv_scale: 1.0,
        slots: vec![
            slot(Color::srgb(0.7, 0.58, 0.45), 0.85), // 1 planks
            slot(Color::srgb(0.55, 0.54, 0.52), 0.95), // 2 stone
            slot(Color::srgb(0.55, 0.16, 0.12), 1.0), // 3 fabric
            ClusterSlot { base_color: Color::srgb(0.12, 0.12, 0.13), perceptual_roughness: 0.45, metallic: 0.8, ..default() }, // 4 iron
            ClusterSlot { base_color: Color::srgb(1.0, 0.8, 0.5), emissive: LinearRgba::rgb(6.0, 3.2, 1.2), ..default() }, // 5 glow
            slot(Color::srgb(0.30, 0.28, 0.27), 0.9), // 6 shingles
        ],
        ..default()
    };
    commands.spawn((ClusterMesh(assets.load("cabin.wecl")), cabin_mat, Transform::from_translation(site.pos).with_rotation(rot)));
    // colliders: walls with a door gap, chimney, furniture, porch posts
    let rect = |cmd: &mut Commands, x: f32, z: f32, hx: f32, hz: f32| {
        cmd.spawn((Transform::from_translation(site.at(x, 0.0, z)).with_rotation(rot), Collider::Rect(Vec2::new(hx, hz))));
    };
    rect(&mut commands, 0.0, -2.5, 3.4, 0.2); // back
    rect(&mut commands, -3.0, 0.0, 0.2, 2.8); // left
    rect(&mut commands, 3.0, 0.0, 0.2, 2.8); // right
    rect(&mut commands, -2.0, 2.5, 1.4, 0.2); // front, left of the door
    rect(&mut commands, 2.0, 2.5, 1.4, 0.2); // front, right of the door
    rect(&mut commands, -3.55, 0.0, 0.45, 0.7); // chimney
    rect(&mut commands, 1.3, -1.2, 0.75, 0.45); // table
    rect(&mut commands, -1.8, -1.45, 0.55, 1.05); // bed
    rect(&mut commands, -2.25, 1.35, 0.4, 0.35); // stove
    for px in [-3.2f32, 3.2, -1.0, 1.0] {
        commands.spawn((Transform::from_translation(site.at(px, 0.0, 4.2)), Collider::Circle(0.15)));
    }
    rect(&mut commands, -2.1, 4.2, 1.1, 0.08); // porch rails
    rect(&mut commands, 2.1, 4.2, 1.1, 0.08);
    // warm lights: oil lamp on the table, stove glow, porch lantern, light spilling out of the windows
    let warm = Color::srgb(1.0, 0.62, 0.3);
    // review A/B flags (defaults = the game as written): ?lampshadow=1 = the oil lamp casts shadows (ADR 0023),
    // ?lamps=0 = no point lights at all
    let lamp_shadow = cfg.get("lampshadow").as_deref() == Some("1");
    if frac("lamps") > 0.0 {
    commands.spawn((PointLight { color: warm, intensity: 9_000.0, range: 6.0, radius: 0.1, shadow_maps_enabled: lamp_shadow, ..default() }, Transform::from_translation(site.at(0.75, 1.45, -1.35)), Flicker(9_000.0, 0.0)));
    commands.spawn((PointLight { color: Color::srgb(1.0, 0.42, 0.15), intensity: 2_500.0, range: 3.5, shadow_maps_enabled: false, ..default() }, Transform::from_translation(site.at(-1.85, 0.45, 1.35)), Flicker(2_500.0, 1.7)));
    commands.spawn((PointLight { color: warm, intensity: 3_000.0, range: 5.0, shadow_maps_enabled: false, ..default() }, Transform::from_translation(site.at(-1.0, 1.6, 3.0)), Flicker(3_000.0, 3.1)));
    }
    // window spill: spot lights just outside each window, aimed out and down (no shadow maps: cheap)
    if frac("spots") > 0.0 {
    for (x, z, dir) in [(1.75f32, 2.9f32, Vec3::new(0.0, -0.35, 1.0)), (-1.75, 2.9, Vec3::new(0.0, -0.35, 1.0)), (3.4, 0.0, Vec3::new(1.0, -0.35, 0.0)), (1.1, -2.9, Vec3::new(0.0, -0.35, -1.0))] {
        let p = site.at(x, 1.35, z);
        let d = rot * dir;
        commands.spawn((
            SpotLight { color: warm, intensity: 60_000.0, range: 14.0, outer_angle: 0.85, inner_angle: 0.3, shadow_maps_enabled: false, ..default() },
            Transform::from_translation(p).looking_to(d, Vec3::Y),
        ));
    }
    }
    commands.spawn(sounds.at(SoundKind::Crickets, site.at(0.0, 0.5, 6.0), 0.3));
    // the porch lantern's flame (small emissive bulb; the lantern body is in cabin.wecl)
    let flame = mats.add(StandardMaterial { base_color: Color::srgb(1.0, 0.85, 0.6), emissive: LinearRgba::rgb(8.0, 4.0, 1.5), ..default() });
    commands.spawn((Mesh3d(meshes.add(Sphere::new(0.035))), MeshMaterial3d(flame), Transform::from_translation(site.at(-1.0, 1.85, 2.66 + 0.25)), NotShadowCaster));

    // ---- forest ----
    let cabin_xz = site.pos.xz();
    let inv = Quat::from_rotation_y(-site.yaw);
    let corridor = move |p: Vec3| {
        let l = inv * (p - site.pos);
        l.z > 0.0 && l.z < site.shore + 2.0 && l.x.abs() < 3.0 + l.z * 0.35
    };
    let clear = move |p: Vec3, r: f32| p.xz().distance(cabin_xz) > r && !corridor(p);
    let dry = move |p: Vec3| p.y > water + 0.3;
    let (pa, pb) = (start, Vec2::from(s2(0.0, 5.0)));
    let on_path = move |p: Vec3| {
        // a walkable trail from the start to the porch
        let ab = pb - pa;
        let t = ((p.xz() - pa).dot(ab) / ab.length_squared()).clamp(0.0, 1.0);
        (pa + ab * t).distance(p.xz()) < 2.2 || p.xz().distance(pa) < 3.5
    };
    let trees = [assets.load("tree-1.wecl"), assets.load("tree-2.wecl"), assets.load("tree-3.wecl")];
    let leaves = ClusterSlot { alpha_cutoff: 0.5, perceptual_roughness: 0.8, ..default() };
    let tree_mat = ClusterMaterial { textures: ClusterTextures::load(&assets, "tree"), slots: vec![leaves], double_sided: true, uv_scale: 2.0, perceptual_roughness: 1.0, variation: 0.35, ..default() };
    let mut rng = Rng::new(7);
    let tree_pts = g.scatter((520.0 * frac("trees")) as usize, 1, 4.0, 2.6, |p| dry(p) && clear(p, 9.5) && !on_path(p));
    for (i, p) in tree_pts.iter().enumerate() {
        let s = rng.range(0.8, 1.35);
        let t = Transform::from_translation(*p - Vec3::Y * 0.2).with_rotation(Quat::from_rotation_y(rng.range(0.0, TAU))).with_scale(Vec3::splat(s));
        commands.spawn((ClusterMesh(trees[i % 3].clone()), tree_mat.clone(), t, Collider::Circle(0.3 * s)));
    }
    let rocks = [assets.load("rock-1.wecl"), assets.load("rock-7.wecl")];
    let rock_mat = ClusterMaterial { textures: ClusterTextures::load(&assets, "rock"), triplanar: true, uv_scale: 0.6, perceptual_roughness: 0.9, variation: 0.5, ..default() };
    let mut nrocks = 0;
    for (i, p) in g.scatter(180, 2, 4.0, 2.5, |p| clear(p, 8.0) && !on_path(p) && p.y > water - 1.0).into_iter().enumerate() {
        let s = rng.range(0.4, 1.9);
        let t = Transform::from_translation(p - Vec3::Y * 0.3 * s).with_rotation(Quat::from_rotation_y(rng.range(0.0, TAU))).with_scale(Vec3::splat(s));
        commands.spawn((ClusterMesh(rocks[i % 2].clone()), rock_mat.clone(), t, Collider::Circle(0.9 * s)));
        nrocks += 1;
    }
    // fallen logs and stumps
    let logs = [assets.load("log-1.wecl"), assets.load("log-2.wecl")];
    let log_mat = ClusterMaterial { textures: ClusterTextures::load(&assets, "log"), slots: vec![ClusterSlot { base_color: Color::srgb(0.85, 0.72, 0.55), ..default() }], uv_scale: 1.0, perceptual_roughness: 0.95, variation: 0.3, ..default() };
    let mut nlogs = 0;
    for (i, p) in g.scatter(46, 3, 5.0, 6.0, |p| dry(p) && clear(p, 9.0) && !on_path(p)).into_iter().enumerate() {
        let yaw = rng.range(0.0, TAU);
        let len = if i % 2 == 0 { 4.8 } else { 3.2 };
        let t = Transform::from_translation(p - Vec3::Y * 0.12).with_rotation(Quat::from_rotation_y(yaw));
        commands.spawn((ClusterMesh(logs[i % 2].clone()), log_mat.clone(), t, Collider::Rect(Vec2::new(len * 0.5, 0.3))));
        nlogs += 1;
    }
    let stump = assets.load("stump-1.wecl");
    for p in g.scatter(40, 4, 5.0, 4.0, |p| dry(p) && clear(p, 8.0) && !on_path(p)) {
        let s = rng.range(0.7, 1.3);
        commands.spawn((ClusterMesh(stump.clone()), log_mat.clone(), Transform::from_translation(p).with_rotation(Quat::from_rotation_y(rng.range(0.0, TAU))).with_scale(Vec3::splat(s)), Collider::Circle(0.4 * s)));
    }
    // a woodpile by the cabin's right wall (short logs = log-2 scaled)
    for k in 0..6 {
        let (row, col) = (k / 3, k % 3);
        let p = site.at(4.1, 0.0, -1.4 + col as f32 * 0.55);
        commands.spawn((ClusterMesh(logs[1].clone()), log_mat.clone(), Transform::from_translation(p + Vec3::Y * (row as f32 * 0.3)).with_rotation(rot * Quat::from_rotation_y(PI / 2.0)).with_scale(Vec3::splat(0.5))));
    }
    rect(&mut commands, 4.1, -0.85, 0.5, 1.0);
    // undergrowth: grass clumps and ferns, no shadow casting (keeps them out of every shadow map)
    let grass = [assets.load("grass-1.wecl"), assets.load("grass-2.wecl")];
    let grass_mat = ClusterMaterial { double_sided: true, perceptual_roughness: 0.85, variation: 0.4, ..default() };
    let mut ngrass = 0;
    for (i, p) in g.scatter((900.0 * frac("grass")) as usize, 5, 3.0, 2.4, |p| p.y > water + 0.05 && p.xz().distance(cabin_xz) > 5.5).into_iter().enumerate() {
        let s = rng.range(0.8, 1.2);
        commands.spawn((ClusterMesh(grass[i % 2].clone()), grass_mat.clone(), Transform::from_translation(p).with_rotation(Quat::from_rotation_y(rng.range(0.0, TAU))).with_scale(Vec3::splat(s)), NotShadowCaster));
        ngrass += 1;
    }
    let fern = assets.load("fern-1.wecl");
    let mut nfern = 0;
    for p in g.scatter((300.0 * frac("ferns")) as usize, 6, 3.0, 2.2, |p| dry(p) && clear(p, 6.0) && !on_path(p)) {
        let s = rng.range(0.7, 1.4);
        commands.spawn((ClusterMesh(fern.clone()), grass_mat.clone(), Transform::from_translation(p).with_rotation(Quat::from_rotation_y(rng.range(0.0, TAU))).with_scale(Vec3::splat(s)), NotShadowCaster));
        nfern += 1;
    }
    report.set("trees", tree_pts.len());
    report.set("rocks", nrocks);
    report.set("logs", nlogs);
    report.set("grass_clumps", ngrass);
    report.set("ferns", nfern);
}
