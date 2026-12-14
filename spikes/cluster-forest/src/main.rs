//! Week-5 demo: a night forest of instanced cluster-LOD meshes (`.wecl`) through `we-clusters-bevy`.
//! Terrain 0.4 M + 2 rock assets × N instances (≈0.1 M each) + tree × M instances → ≥ 20 M source
//! triangles. Same probe/report protocol as `spikes/bevy-web` (`window.__weReport`), plus scene numbers.
//!
//! Query (web: `?k=v`, native: env `WE_QUERY="k=v&..."`): `threshold` px (1), `rocks` (220), `trees` (60),
//! `debug=1` cluster colors, `frames` sampled (300), `cull=0` no frustum culling, `msaa` 1|4 (4),
//! `indexed=0` v1 non-indexed draw (A/B of vertex reuse), `impostors=0`, `shadows=0` (no moon/flashlight
//! shadow maps), `flashlight=0`, `off=1` clusters off.
//! Assets: `tools/gen-forest-assets.sh` writes them to `web/assets/`.

use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;
use we_clusters_bevy::{ClusterMaterial, ClusterMesh, ClusterSettings, ClusterStats, WeClustersPlugin, WeclAsset};

#[cfg(target_arch = "wasm32")]
mod js {
    use wasm_bindgen::prelude::*;
    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_namespace = window, js_name = __weReport)]
        pub fn report(json: &str);
        #[wasm_bindgen(js_namespace = window, js_name = __weNow)]
        pub fn now() -> f64;
        #[wasm_bindgen(js_namespace = window, js_name = __weQuery)]
        pub fn query() -> String;
        #[wasm_bindgen(js_namespace = window, js_name = __weHud)]
        pub fn hud(text: &str);
        #[wasm_bindgen(js_namespace = window, js_name = __weStage)]
        pub fn stage(name: &str, json: &str);
    }
}
#[cfg(not(target_arch = "wasm32"))]
mod js {
    pub fn report(json: &str) {
        println!("REPORT {json}");
    }
    pub fn now() -> f64 {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64() * 1000.0
    }
    pub fn query() -> String {
        std::env::var("WE_QUERY").unwrap_or_default()
    }
    pub fn hud(text: &str) {
        eprintln!("{}", text.replace('\n', " | "));
    }
    pub fn stage(name: &str, json: &str) {
        eprintln!("STAGE {name} {json}");
    }
}

#[derive(Resource, Clone)]
struct Params {
    threshold: f32,
    rocks: usize,
    trees: usize,
    debug: bool,
    frames: usize,
    cull: bool,
    msaa: u32,
    off: bool,
    indexed: bool,
    impostors: bool,
    shadows: bool,
    flashlight: bool,
    far: bool,
}

impl Params {
    fn from_query(q: &str) -> Params {
        let mut p = Params { threshold: 1.0, rocks: 220, trees: 60, debug: false, frames: 300, cull: true, msaa: 4, off: false, indexed: true, impostors: true, shadows: true, flashlight: true, far: false };
        for kv in q.trim_start_matches('?').split('&') {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            match k {
                "threshold" => p.threshold = v.parse().unwrap_or(p.threshold),
                "rocks" => p.rocks = v.parse().unwrap_or(p.rocks),
                "trees" => p.trees = v.parse().unwrap_or(p.trees),
                "debug" => p.debug = v == "1",
                "frames" => p.frames = v.parse().unwrap_or(p.frames).max(10),
                "cull" => p.cull = v != "0",
                "msaa" => p.msaa = v.parse().unwrap_or(p.msaa),
                "off" => p.off = v == "1",
                "indexed" => p.indexed = v != "0",
                "impostors" => p.impostors = v != "0",
                "shadows" => p.shadows = v != "0",
                "flashlight" => p.flashlight = v != "0",
                "cam" => p.far = v == "far",
                _ => {}
            }
        }
        p
    }
}

#[derive(Resource)]
struct Handles {
    terrain: Handle<WeclAsset>,
    rocks: [Handle<WeclAsset>; 2],
    tree: Handle<WeclAsset>,
    spawned: bool,
    t_requested: f64,
}

/// Terrain height lookup built from the terrain's finest LOD level (CPU, once).
#[derive(Resource, Clone)]
struct Height {
    n: usize,
    min: Vec2,
    cell: Vec2,
    h: Vec<f32>,
}

impl Height {
    fn build(pos: &[Vec3], n: usize) -> Height {
        let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
        for p in pos {
            lo = lo.min(p.xz());
            hi = hi.max(p.xz());
        }
        let cell = (hi - lo) / (n - 1) as f32;
        let mut sum = vec![0.0f32; n * n];
        let mut cnt = vec![0u32; n * n];
        for p in pos {
            let g = ((p.xz() - lo) / cell).round();
            let i = (g.y as usize).min(n - 1) * n + (g.x as usize).min(n - 1);
            sum[i] += p.y;
            cnt[i] += 1;
        }
        let mut h: Vec<f32> = sum.iter().zip(&cnt).map(|(s, c)| if *c > 0 { s / *c as f32 } else { f32::NAN }).collect();
        // Fill empty cells from neighbours (only happens if the grid is finer than the mesh).
        for _ in 0..4 {
            let prev = h.clone();
            for j in 0..n {
                for i in 0..n {
                    if prev[j * n + i].is_nan() {
                        let nb = [(i.wrapping_sub(1), j), (i + 1, j), (i, j.wrapping_sub(1)), (i, j + 1)];
                        let v: Vec<f32> = nb.iter().filter(|(x, y)| *x < n && *y < n).map(|(x, y)| prev[y * n + x]).filter(|v| !v.is_nan()).collect();
                        if !v.is_empty() {
                            h[j * n + i] = v.iter().sum::<f32>() / v.len() as f32;
                        }
                    }
                }
            }
        }
        for v in &mut h {
            if v.is_nan() {
                *v = 0.0;
            }
        }
        Height { n, min: lo, cell, h }
    }
    fn at(&self, x: f32, z: f32) -> f32 {
        let g = ((Vec2::new(x, z) - self.min) / self.cell).clamp(Vec2::ZERO, Vec2::splat((self.n - 1) as f32 - 0.001));
        let (i, j) = (g.x as usize, g.y as usize);
        let f = g - Vec2::new(i as f32, j as f32);
        let s = |i: usize, j: usize| self.h[j.min(self.n - 1) * self.n + i.min(self.n - 1)];
        let a = s(i, j) * (1.0 - f.x) + s(i + 1, j) * f.x;
        let b = s(i, j + 1) * (1.0 - f.x) + s(i + 1, j + 1) * f.x;
        a * (1.0 - f.y) + b * f.y
    }
}

#[derive(Resource, Default)]
struct Probe {
    frames: Vec<f64>,
    last: Option<f64>,
    first_frame_ms: Option<f64>,
    scene_ready_ms: Option<f64>,
    tris: Vec<u64>,
    clusters: Vec<u64>,
    gpu_select: Vec<f32>,
    gpu_draw: Vec<f32>,
    done: bool,
    n: u64,
    exit_at: Option<u64>,
}

const WARMUP_FRAMES: usize = 30;

fn main() {
    let params = Params::from_query(&js::query());
    let asset_root = if cfg!(target_arch = "wasm32") { "assets" } else { "web/assets" };
    App::new()
        // WE-0002: before DefaultPlugins, so the WGSL pass is installed before the first pipeline.
        .add_plugins(we_compat::WeCompatPlugin)
        .add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "we cluster forest".into(),
                        canvas: Some("#we".into()),
                        fit_canvas_to_parent: true,
                        prevent_default_event_handling: true,
                        ..default()
                    }),
                    ..default()
                })
                .set(AssetPlugin { file_path: asset_root.into(), meta_check: bevy::asset::AssetMetaCheck::Never, ..default() }),
        )
        .add_plugins(WeClustersPlugin)
        .insert_resource(ClusterSettings {
            threshold_px: params.threshold,
            debug_cluster_colors: params.debug,
            frustum_culling: params.cull,
            enabled: !params.off,
            indexed: params.indexed,
            impostors: params.impostors,
            shadows: params.shadows,
            ..default()
        })
        .insert_resource(ClearColor(Color::srgb(0.02, 0.025, 0.05)))
        .insert_resource(GlobalAmbientLight { color: Color::srgb(0.5, 0.55, 0.8), brightness: 400.0, ..default() })
        .insert_resource(params)
        .init_resource::<Probe>()
        .add_systems(Startup, setup)
        .add_systems(Update, (spawn_forest, orbit_camera, probe, native_exit))
        .run();
}

fn setup(
    mut commands: Commands,
    assets: Res<AssetServer>,
    params: Res<Params>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    js::stage("assets-requested", "{}");
    commands.insert_resource(Handles {
        terrain: assets.load("terrain-1.wecl"),
        rocks: [assets.load("rock-1.wecl"), assets.load("rock-7.wecl")],
        tree: assets.load("tree-1.wecl"),
        spawned: false,
        t_requested: js::now(),
    });
    // Moonlight with Bevy's cascaded shadow map: clusters cast into it (own coarser cut per cascade)
    // and sample it, so trees shadow the ground, rocks and the Bevy cabin, and the cabin shadows clusters.
    commands.spawn((
        DirectionalLight { illuminance: 1500.0, color: Color::srgb(0.6, 0.7, 1.0), shadow_maps_enabled: params.shadows, ..default() },
        Transform::from_xyz(30.0, 60.0, 20.0).looking_at(Vec3::ZERO, Vec3::Y),
        bevy::light::CascadeShadowConfigBuilder { num_cascades: 3, maximum_distance: 90.0, first_cascade_far_bound: 12.0, ..default() }.build(),
    ));
    let msaa = match params.msaa {
        1 => Msaa::Off,
        _ => Msaa::Sample4,
    };
    let mut cam = commands.spawn((
        Camera3d::default(),
        msaa,
        Transform::from_xyz(40.0, 20.0, 40.0).looking_at(Vec3::ZERO, Vec3::Y),
        DistanceFog {
            color: Color::srgb(0.05, 0.06, 0.09),
            falloff: FogFalloff::Exponential { density: 0.012 },
            ..default()
        },
    ));
    if params.flashlight {
        // Flashlight: Bevy spot light held a bit right of and below the eye, with a shadow map that
        // clusters cast into and sample (point/spot lights are shaded in the cluster shader too).
        cam.with_child((
            SpotLight {
                intensity: 12_000_000.0,
                range: 45.0,
                color: Color::srgb(1.0, 0.92, 0.8),
                outer_angle: 0.38,
                inner_angle: 0.25,
                shadow_maps_enabled: params.shadows,
                ..default()
            },
            Transform::from_xyz(0.35, -0.3, 0.0),
        ));
    }
    // A regular Bevy PBR mesh in the same depth buffer (cabin), to show the two paths composite.
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(4.0, 2.6, 3.0))),
        MeshMaterial3d(materials.add(StandardMaterial { base_color: Color::srgb(0.35, 0.25, 0.18), ..default() })),
        Transform::from_xyz(0.0, -1000.0, 0.0),
        Cabin,
    ));
}

#[derive(Component)]
struct Cabin;

struct Rng(u64);
impl Rng {
    fn f(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }
    fn r(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.f()
    }
}

fn spawn_forest(
    mut commands: Commands,
    mut h: ResMut<Handles>,
    params: Res<Params>,
    wecl: Res<Assets<WeclAsset>>,
    server: Res<AssetServer>,
    mut cabin: Query<&mut Transform, With<Cabin>>,
) {
    if h.spawned {
        return;
    }
    let all = [h.terrain.clone(), h.rocks[0].clone(), h.rocks[1].clone(), h.tree.clone()];
    for handle in &all {
        if let Some(bevy::asset::LoadState::Failed(e)) = server.get_load_state(handle) {
            let msg = format!("asset load failed: {e}. Hint: run tools/gen-forest-assets.sh before `we build`");
            js::stage("asset-error", &serde_json::json!({ "error": msg }).to_string());
            js::hud(&msg);
            h.spawned = true;
            return;
        }
    }
    let (Some(terrain), Some(_), Some(_), Some(_)) = (wecl.get(&h.terrain), wecl.get(&h.rocks[0]), wecl.get(&h.rocks[1]), wecl.get(&h.tree)) else {
        return;
    };
    let height = Height::build(&terrain.finest_positions(), 256);
    // bytes = decoded .wecl bytes; the web shell adds the network transfer size (brotli) of assets/.
    let bytes: usize = [&h.terrain, &h.rocks[0], &h.rocks[1], &h.tree].iter().filter_map(|x| wecl.get(*x)).map(|a| a.bytes.len()).sum();
    js::stage("assets-loaded", &serde_json::json!({ "ms": js::now() - h.t_requested, "bytes": bytes }).to_string());
    commands.spawn((
        ClusterMesh(h.terrain.clone()),
        ClusterMaterial { base_color: Color::srgb(0.16, 0.2, 0.12), double_sided: false, perceptual_roughness: 0.9, ..default() },
        Transform::IDENTITY,
    ));
    let mut rng = Rng(42);
    let extent = 92.0;
    for i in 0..params.rocks {
        let (x, z) = (rng.r(-extent, extent), rng.r(-extent, extent));
        let s = rng.r(0.4, 2.2);
        let y = height.at(x, z) - 0.35 * s;
        let grey = rng.r(0.25, 0.45);
        commands.spawn((
            ClusterMesh(h.rocks[i % 2].clone()),
            ClusterMaterial { base_color: Color::srgb(grey, grey * 0.97, grey * 0.92), double_sided: false, perceptual_roughness: 0.9, ..default() },
            Transform::from_xyz(x, y, z).with_rotation(Quat::from_rotation_y(rng.r(0.0, 6.283))).with_scale(Vec3::splat(s)),
        ));
    }
    for _ in 0..params.trees {
        let (x, z) = (rng.r(-extent, extent), rng.r(-extent, extent));
        if x.abs() < 6.0 && z.abs() < 6.0 {
            continue;
        }
        let s = rng.r(0.7, 1.2);
        commands.spawn((
            ClusterMesh(h.tree.clone()),
            ClusterMaterial { base_color: Color::srgb(0.12, 0.2, 0.1), double_sided: true, perceptual_roughness: 0.9, ..default() },
            Transform::from_xyz(x, height.at(x, z) - 0.2, z).with_rotation(Quat::from_rotation_y(rng.r(0.0, 6.283))).with_scale(Vec3::splat(s)),
        ));
    }
    if let Ok(mut t) = cabin.single_mut() {
        t.translation = Vec3::new(0.0, height.at(0.0, 0.0) + 1.1, 0.0);
    }
    commands.insert_resource(height);
    h.spawned = true;
}

fn orbit_camera(time: Res<Time>, params: Res<Params>, height: Option<Res<Height>>, mut q: Query<&mut Transform, With<Camera3d>>) {
    let Some(height) = height else { return };
    if params.far {
        // `cam=far`: static view from the forest edge across the whole forest (impostor check).
        let eye = Vec3::new(-20.0, height.at(-20.0, -98.0) + 28.0, -98.0);
        let target = Vec3::new(10.0, height.at(10.0, 40.0) + 4.0, 40.0);
        for mut tr in &mut q {
            *tr = Transform::from_translation(eye).looking_at(target, Vec3::Y);
        }
        return;
    }
    let t = time.elapsed_secs() * 0.08;
    let r = 38.0;
    let (x, z) = (r * t.cos(), r * t.sin());
    let eye = Vec3::new(x, height.at(x, z) + 4.0, z);
    let target = Vec3::new(0.0, height.at(0.0, 0.0) + 2.0, 0.0);
    for mut tr in &mut q {
        *tr = Transform::from_translation(eye).looking_at(target, Vec3::Y);
    }
}

fn probe(
    mut p: ResMut<Probe>,
    params: Res<Params>,
    stats: Res<ClusterStats>,
    settings: Res<ClusterSettings>,
    adapter: Option<Res<RenderAdapterInfo>>,
    windows: Query<&Window>,
    #[allow(unused)] mut commands: Commands,
) {
    let now = js::now();
    p.n += 1;
    if p.first_frame_ms.is_none() {
        p.first_frame_ms = Some(now);
    }
    if p.n % 30 == 0 {
        js::hud(&format!(
            "source {:.1} M tris · {} instances\ndrawn {:.2} M tris · {} clusters (tested {}) · {} impostors · shadows {:.2} M in {} views\nGPU select {:.2} ms · draw {:.2} ms · threshold {} px{}",
            stats.source_triangles as f64 / 1e6,
            stats.instances,
            stats.triangles_drawn as f64 / 1e6,
            stats.clusters_drawn,
            stats.clusters_tested,
            stats.impostors_drawn,
            stats.shadow_triangles_drawn as f64 / 1e6,
            stats.shadow_views,
            stats.gpu_select_ms,
            stats.gpu_draw_ms,
            settings.threshold_px,
            if p.done { "\nотчёт отправлен" } else { "" }
        ));
    }
    if p.done {
        return;
    }
    // Start sampling once the GPU path is live (scene spawned and stats read back).
    if stats.readbacks == 0 && !(params.off && stats.instances > 0) {
        return;
    }
    if p.scene_ready_ms.is_none() {
        p.scene_ready_ms = Some(now);
        js::stage("scene-ready", &serde_json::json!({ "source_triangles": stats.source_triangles }).to_string());
    }
    if let Some(last) = p.last {
        p.frames.push(now - last);
        p.tris.push(stats.triangles_drawn);
        p.clusters.push(stats.clusters_drawn);
        p.gpu_select.push(stats.gpu_select_ms);
        p.gpu_draw.push(stats.gpu_draw_ms);
    }
    p.last = Some(now);
    if p.frames.len() < WARMUP_FRAMES + params.frames {
        return;
    }
    let mut f: Vec<f64> = p.frames[WARMUP_FRAMES..].to_vec();
    f.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pct = |q: f64| f[((f.len() - 1) as f64 * q) as usize];
    let med = |v: &[u64]| {
        let mut v = v[WARMUP_FRAMES..].to_vec();
        v.sort();
        v[v.len() / 2]
    };
    let medf = |v: &[f32]| {
        let mut v = v[WARMUP_FRAMES..].to_vec();
        v.sort_by(f32::total_cmp);
        (v[v.len() / 2] * 1000.0).round() / 1000.0
    };
    let max = |v: &[u64]| v[WARMUP_FRAMES..].iter().copied().max().unwrap_or(0);
    let (w, h, scale) = windows.iter().next().map(|w| (w.physical_width(), w.physical_height(), w.scale_factor())).unwrap_or_default();
    let info = adapter.map(|a| format!("{:?}", **a)).unwrap_or_default();
    let json = serde_json::json!({
        "first_frame_abs_ms": p.first_frame_ms,
        "scene_ready_abs_ms": p.scene_ready_ms,
        "frame_ms_p50": pct(0.5), "frame_ms_p95": pct(0.95), "frame_ms_max": pct(1.0),
        "frames": params.frames, "physical": [w, h], "scale_factor": scale,
        "adapter": info,
        "scene": {
            "source_triangles": stats.source_triangles,
            "instances": stats.instances,
            "triangles_drawn_p50": med(&p.tris),
            "triangles_drawn_max": max(&p.tris),
            "clusters_drawn_p50": med(&p.clusters),
            "clusters_tested": stats.clusters_tested,
            "gpu_select_ms_p50": medf(&p.gpu_select),
            "gpu_draw_ms_p50": medf(&p.gpu_draw),
            "vertices_drawn": stats.vertices_drawn,
            "impostors_drawn": stats.impostors_drawn,
            "shadow_views": stats.shadow_views,
            "shadow_triangles_drawn": stats.shadow_triangles_drawn,
            "indexed": stats.indexed,
            "shadows": params.shadows, "flashlight": params.flashlight, "impostors": params.impostors,
            "instances_in_frustum": stats.instances_in_frustum,
            "batches": stats.batches,
            "overflow": stats.overflow,
            "threshold_px": settings.threshold_px,
            "msaa": params.msaa,
            "rocks": params.rocks, "trees": params.trees,
        },
    });
    js::report(&json.to_string());
    p.done = true;
    #[cfg(not(target_arch = "wasm32"))]
    if let Ok(path) = std::env::var("WE_SHOT") {
        use bevy::render::view::screenshot::{Screenshot, save_to_disk};
        commands.spawn(Screenshot::primary_window()).observe(save_to_disk(path));
        p.exit_at = Some(p.n + 10); // give the capture a few frames
        return;
    }
    p.exit_at = Some(p.n);
}

/// Native runs are measurements: exit after the report unless WE_STAY=1.
fn native_exit(p: Res<Probe>, mut exit: MessageWriter<AppExit>) {
    if cfg!(not(target_arch = "wasm32")) && std::env::var("WE_STAY").is_err() && p.exit_at.is_some_and(|n| p.n >= n) {
        exit.write(AppExit::Success);
    }
}
