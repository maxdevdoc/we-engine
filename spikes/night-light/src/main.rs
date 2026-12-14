#![cfg_attr(target_arch = "wasm32", allow(dead_code, unused_imports))]
//! Week 6 demo: night clearing (cabin, lake, fir forest) lit by a flashlight, the moon and a warm
//! window, with cheap volumetric fog, water reflections and baked indirect light (`we-light`).
//!
//! Feature toggles (URL query on web, `--key value` natively), see `we_light::LightQuality::set`:
//! `q=low|medium|high`, `shadows=hw|gauss|temporal|pcss|off`, `spotmap=`, `sunmap=`, `cascades=`,
//! `fog=0|1|2` (off | we low-res | bevy built-in), `fogdiv=`, `fogsteps=`, `water=0|1|2`
//! (flat | sky | planar), `waterdiv=`, `bake=0|1`; scene: `dpr=` (render scale override),
//! `msaa=1|4`, `bloom=0|1`, `cookie=0|1`, `ev=` (exposure EV100), `flash=` (lumens), `moon=` (lux).
//! Snapshot protocol as spikes/bevy-web: `?pose=<name>&snapshot=1&run=<id>`; poses in `scene::POSES`.
//! Native bake: `night-light --bake [--samples 256]` writes `web/assets/bake/*.welm`.

use bevy::camera::Exposure;
use bevy::light::{GlobalAmbientLight, NotShadowCaster, SpotLightTexture};
use bevy::pbr::Lightmap;
use bevy::post_process::bloom::Bloom;
use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;
use we_light::{
    bake::{self, BakeLight, BakeSettings, Sky, WelmLoader},
    water::{ReflectedCamera, WaterExt, WaterMaterial, WaterParams},
    FogMode, Flashlight, LightQuality, Moon, NightFog, Water, WeLightPlugin,
};

mod scene;
mod snap;
use snap::{Rig, SnapCfg, SnapPlugin};

#[cfg(target_arch = "wasm32")]
mod js {
    use wasm_bindgen::prelude::*;
    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_namespace = window, js_name = __weReport)]
        pub fn report(json: &str);
        #[wasm_bindgen(js_namespace = window, js_name = __weNow)]
        pub fn now() -> f64;
    }
    #[wasm_bindgen(inline_js = "export function set_wasm_mb(v) { window.__weWasmMb = v; }")]
    extern "C" {
        pub fn set_wasm_mb(v: f64);
    }
    /// Linear memory of this wasm instance, MB (grows, never shrinks).
    pub fn wasm_mb() -> f64 {
        (core::arch::wasm32::memory_size(0) * 65536) as f64 / 1048576.0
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
    pub fn set_wasm_mb(_v: f64) {}
    pub fn wasm_mb() -> f64 {
        0.0
    }
}

/// Publishes the wasm heap size to the page (heartbeats, error beacons) every 30 frames.
fn mem_beacon(mut n: Local<u32>) {
    if *n % 30 == 0 {
        js::set_wasm_mb(js::wasm_mb().round());
    }
    *n += 1;
}

/// Scene-level options (not lighting quality).
#[derive(Resource, Clone, Debug)]
struct SceneOpts {
    dpr: Option<f32>,
    msaa: u32,
    bloom: bool,
    cookie: bool,
    ev100: f32,
    flash_lm: f32,
    moon_lux: f32,
    run_bake: bool,
    samples: u32,
    frames: usize,
}

impl Default for SceneOpts {
    fn default() -> Self {
        Self {
            dpr: None,
            msaa: 4,
            bloom: true,
            cookie: true,
            ev100: 4.0,
            flash_lm: 14_000.0,
            moon_lux: 9.0,
            run_bake: false,
            samples: 256,
            frames: 300,
        }
    }
}

impl SceneOpts {
    fn set(&mut self, k: &str, v: &str) -> bool {
        let f = |d: f32| v.parse::<f32>().unwrap_or(d);
        match k {
            "dpr" => self.dpr = v.parse().ok(),
            "msaa" => self.msaa = v.parse().unwrap_or(4),
            "bloom" => self.bloom = v != "0",
            "cookie" => self.cookie = v != "0",
            "ev" => self.ev100 = f(self.ev100),
            "flash" => self.flash_lm = f(self.flash_lm),
            "moon" => self.moon_lux = f(self.moon_lux),
            "samples" => self.samples = v.parse().unwrap_or(self.samples),
            "frames" => self.frames = v.parse().unwrap_or(self.frames),
            _ => return false,
        }
        true
    }
}

fn parse_kv() -> Vec<(String, String)> {
    #[cfg(target_arch = "wasm32")]
    {
        let q = snap::web::query();
        q.trim_start_matches('?')
            .split('&')
            .filter(|s| !s.is_empty())
            .map(|kv| {
                let (k, v) = kv.split_once('=').unwrap_or((kv, "1"));
                (k.to_string(), v.to_string())
            })
            .collect()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let a: Vec<String> = std::env::args().skip(1).collect();
        let mut out = vec![];
        let mut i = 0;
        while i < a.len() {
            let k = a[i].trim_start_matches("--").to_string();
            let flag = matches!(k.as_str(), "windowed" | "snapshot" | "run-bake");
            match a.get(i + 1) {
                Some(v) if !flag && !v.starts_with("--") => {
                    out.push((k, v.clone()));
                    i += 2;
                }
                _ => {
                    out.push((k, "1".into()));
                    i += 1;
                }
            }
        }
        out
    }
}

#[derive(Resource, Default)]
struct Probe {
    frames: Vec<f64>,
    last: Option<f64>,
    first_frame_ms: Option<f64>,
    done: bool,
}

const WARMUP_FRAMES: usize = 30;

#[derive(Resource, Default)]
struct SceneStats {
    source_tris: usize,
    entities: usize,
}

fn main() {
    let kv = parse_kv();
    let mut snapc = SnapCfg::default();
    let mut quality = LightQuality::default();
    let mut opts = SceneOpts::default();
    // preset first so explicit keys override it
    if let Some((_, v)) = kv.iter().find(|(k, _)| k == "q") {
        quality.set("q", v);
    }
    for (k, v) in &kv {
        match k.as_str() {
            "q" | "then" => continue,
            "run-bake" => {
                opts.run_bake = true;
                continue;
            }
            _ => {}
        }
        let used = snapc.set(k, v) | quality.set(k, v) | opts.set(k, v);
        if !used {
            eprintln!("night-light: unknown option {k}={v}");
        }
    }
    snapc.headless = snapc.snapshot && !kv.iter().any(|(k, _)| k == "windowed");

    #[cfg(not(target_arch = "wasm32"))]
    if opts.run_bake {
        run_bake(opts.samples);
        return;
    }

    let window = WindowPlugin {
        primary_window: Some(Window {
            title: "we night-light".into(),
            canvas: Some("#we".into()),
            fit_canvas_to_parent: true,
            prevent_default_event_handling: true,
            resolution: match opts.dpr {
                Some(d) => bevy::window::WindowResolution::default().with_scale_factor_override(d),
                None => default(),
            },
            ..default()
        }),
        ..default()
    };
    #[cfg(not(target_arch = "wasm32"))]
    let assets = AssetPlugin { file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/web/assets").into(), ..default() };
    #[cfg(target_arch = "wasm32")]
    let assets = AssetPlugin { meta_check: bevy::asset::AssetMetaCheck::Never, ..default() };

    let mut app = App::new();
    // WE-0002: before DefaultPlugins so the WGSL pass is in place before the first pipeline (no-op natively).
    app.add_plugins(we_compat::WeCompatPlugin);
    if snapc.headless {
        #[cfg(not(target_arch = "wasm32"))]
        app.add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: bevy::window::ExitCondition::DontExit,
                    close_when_requested: false,
                    ..default()
                })
                .set(assets)
                .disable::<bevy::winit::WinitPlugin>(),
        )
        .add_plugins(bevy::app::ScheduleRunnerPlugin::run_loop(std::time::Duration::ZERO));
    } else {
        app.add_plugins(DefaultPlugins.set(window).set(assets));
    }
    let bench = !snapc.snapshot;
    app.init_asset_loader::<WelmLoader>()
        .add_plugins((WeLightPlugin, SnapPlugin(snapc)))
        .insert_resource(quality)
        .insert_resource(opts)
        .insert_resource(ClearColor(Color::linear_rgb(0.004, 0.006, 0.014)))
        .insert_resource(GlobalAmbientLight { color: Color::linear_rgb(0.45, 0.55, 1.0), brightness: 1.2, ..default() })
        .init_resource::<Probe>()
        .init_resource::<SceneStats>()
        .add_systems(Startup, setup)
        .add_systems(Last, mem_beacon);
    if bench {
        app.add_systems(Update, (walk_camera, probe));
    }
    app.run();
}

#[cfg(not(target_arch = "wasm32"))]
fn run_bake(samples: u32) {
    let t0 = std::time::Instant::now();
    let (meshes, ti, ci) = scene::bake_scene();
    let tris: usize = meshes.iter().map(|m| m.indices.len() / 3).sum();
    let moon_dir = moon_direction();
    let warm = Vec3::new(1.0, 0.62, 0.3);
    let lights = vec![
        BakeLight::Directional { dir: moon_dir, irradiance: Vec3::new(0.6, 0.7, 1.0) * 9.0 },
        // window spill + interior lamp (warm), as radiant intensity (lm / 4π)
        BakeLight::Point { pos: Vec3::new(1.7, 1.8, 2.6), intensity: warm * 250.0, range: 14.0 },
        BakeLight::Point { pos: Vec3::new(-3.4, 1.8, 0.0), intensity: warm * 250.0, range: 14.0 },
        BakeLight::Point { pos: Vec3::new(0.8, 2.0, 0.2), intensity: warm * 160.0, range: 6.0 },
    ];
    let sky = Sky { zenith: Vec3::new(0.55, 0.7, 1.4), horizon: Vec3::new(0.35, 0.4, 0.6), ground: Vec3::splat(0.02) };
    let settings = BakeSettings { samples, ..default() };
    eprintln!("bake: {} meshes, {tris} triangles, {samples} spp, {} threads", meshes.len(), settings.threads);
    let lms = bake::bake(&meshes, &lights, sky, &settings);
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/web/assets/bake");
    std::fs::create_dir_all(dir).unwrap();
    for lm in &lms {
        let name = if lm.mesh == ti {
            "terrain"
        } else if lm.mesh == ci {
            "cabin"
        } else {
            "mesh"
        };
        let path = format!("{dir}/{name}.welm");
        let bytes = bake::encode_welm(lm);
        std::fs::write(&path, &bytes).unwrap();
        let mean = lm.texels.iter().copied().sum::<Vec3>() / lm.texels.len() as f32;
        eprintln!("bake: {path} {}x{} {} bytes, mean {mean:.3}", lm.width, lm.height, bytes.len());
    }
    println!("{{\"bake_ms\":{},\"triangles\":{tris},\"samples\":{samples},\"lightmaps\":{}}}", t0.elapsed().as_millis(), lms.len());
}

fn moon_direction() -> Vec3 {
    Vec3::new(0.45, 0.55, -0.70).normalize()
}

fn cookie_image() -> Image {
    // Flashlight cookie: hot centre, a soft bright ring (reflector), dim spill, slight lens grime.
    let n = 128u32;
    let mut data = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let u = (x as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let v = (y as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let r = (u * u + v * v).sqrt();
            let core = (-r * r * 9.0).exp();
            let ring = (-((r - 0.55) * 9.0).powi(2)).exp() * 0.35;
            let spill = (1.0 - r).clamp(0.0, 1.0) * 0.25;
            let grime = 0.92 + 0.08 * ((u * 37.0).sin() * (v * 29.0).cos());
            let val = ((core + ring + spill) * grime).clamp(0.0, 1.0);
            let b = (val * 255.0) as u8;
            data.extend_from_slice(&[b, b, b, 255]);
        }
    }
    Image::new(
        bevy::render::render_resource::Extent3d { width: n, height: n, depth_or_array_layers: 1 },
        bevy::render::render_resource::TextureDimension::D2,
        data,
        bevy::render::render_resource::TextureFormat::Rgba8Unorm,
        bevy::asset::RenderAssetUsages::RENDER_WORLD,
    )
}

#[allow(clippy::too_many_arguments)]
fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut water_mats: ResMut<Assets<WaterMaterial>>,
    mut images: ResMut<Assets<Image>>,
    assets: Res<AssetServer>,
    cfg: Res<SnapCfg>,
    q: Res<LightQuality>,
    opts: Res<SceneOpts>,
    mut stats: ResMut<SceneStats>,
) {
    let lin = |c: Vec3| Color::linear_rgb(c.x, c.y, c.z);
    let mut tris = 0usize;
    let mut ents = 0usize;

    // Terrain
    let t = scene::terrain();
    tris += t.tri_count();
    let ground = materials.add(StandardMaterial { base_color: lin(scene::ALBEDO_GROUND), perceptual_roughness: 0.95, ..default() });
    let mut e = commands.spawn((Mesh3d(meshes.add(t.to_mesh())), MeshMaterial3d(ground)));
    if q.baked {
        e.insert(Lightmap { image: assets.load("bake/terrain.welm"), ..default() });
    }
    ents += 1;

    // Cabin
    let (cab, glass, windows) = scene::cabin();
    tris += cab.tri_count() + glass.tri_count();
    let logs = materials.add(StandardMaterial { base_color: lin(scene::ALBEDO_LOGS), perceptual_roughness: 0.85, ..default() });
    let mut e = commands.spawn((Mesh3d(meshes.add(cab.to_mesh())), MeshMaterial3d(logs)));
    if q.baked {
        e.insert(Lightmap { image: assets.load("bake/cabin.welm"), ..default() });
    }
    let glass_mat = materials.add(StandardMaterial {
        base_color: Color::srgb(0.9, 0.6, 0.3),
        emissive: LinearRgba::rgb(1.0, 0.55, 0.22) * 14.0,
        perceptual_roughness: 0.2,
        ..default()
    });
    commands.spawn((Mesh3d(meshes.add(glass.to_mesh())), MeshMaterial3d(glass_mat), NotShadowCaster));
    ents += 2;
    // Warm window light: a wide, shadowless spot per window aimed outward-down + interior lamp.
    for (p, n) in &windows {
        commands.spawn((
            SpotLight {
                color: Color::srgb(1.0, 0.62, 0.3),
                intensity: 3_000.0,
                range: 14.0,
                outer_angle: 1.05,
                inner_angle: 0.35,
                shadow_maps_enabled: false,
                ..default()
            },
            Transform::from_translation(*p - *n * 0.3).looking_to(*n - Vec3::Y * 0.35, Vec3::Y),
            bevy::light::VolumetricLight,
        ));
    }
    commands.spawn((
        PointLight { color: Color::srgb(1.0, 0.6, 0.28), intensity: 2_000.0, range: 3.2, shadow_maps_enabled: false, ..default() },
        Transform::from_xyz(0.8, 2.0, 0.2),
    ));

    // Forest
    let (trunk, crown) = scene::fir();
    let (trees, rocks) = scene::scatter();
    let trunk_h = meshes.add(trunk.to_mesh());
    let crown_h = meshes.add(crown.to_mesh());
    let bark = materials.add(StandardMaterial { base_color: lin(scene::ALBEDO_BARK), perceptual_roughness: 0.9, ..default() });
    let needles = materials.add(StandardMaterial { base_color: lin(scene::ALBEDO_NEEDLES), perceptual_roughness: 0.8, ..default() });
    for i in &trees {
        let tr = Transform { translation: i.pos, rotation: i.rot, scale: i.scale };
        commands.spawn((Mesh3d(trunk_h.clone()), MeshMaterial3d(bark.clone()), tr));
        commands.spawn((Mesh3d(crown_h.clone()), MeshMaterial3d(needles.clone()), tr));
    }
    tris += trees.len() * (trunk.tri_count() + crown.tri_count());
    ents += trees.len() * 2;
    let rock = scene::rock();
    let rock_h = meshes.add(rock.to_mesh());
    let rock_m = materials.add(StandardMaterial { base_color: lin(scene::ALBEDO_ROCK), perceptual_roughness: 0.8, ..default() });
    for i in &rocks {
        commands.spawn((Mesh3d(rock_h.clone()), MeshMaterial3d(rock_m.clone()), Transform { translation: i.pos, rotation: i.rot, scale: i.scale }));
    }
    tris += rocks.len() * rock.tri_count();
    ents += rocks.len();

    // Lake
    let wp = scene::water_plane();
    tris += wp.tri_count();
    let moon_dir = moon_direction();
    let water_mat = water_mats.add(WaterMaterial {
        base: StandardMaterial {
            base_color: Color::linear_rgb(0.01, 0.014, 0.018),
            perceptual_roughness: 0.08,
            reflectance: 0.3,
            ..default()
        },
        extension: WaterExt { params: WaterParams { moon: moon_dir.extend(0.9996), ..default() }, reflection: None },
    });
    commands.spawn((Mesh3d(meshes.add(wp.to_mesh())), MeshMaterial3d(water_mat), Water { height: scene::WATER_LEVEL }, NotShadowCaster));
    ents += 1;

    // Moon: directional light + emissive disc far away.
    commands.spawn((
        DirectionalLight { illuminance: opts.moon_lux, color: Color::srgb(0.6, 0.7, 1.0), shadow_maps_enabled: true, ..default() },
        Transform::from_translation(moon_dir).looking_at(Vec3::ZERO, Vec3::Y),
        Moon,
    ));
    let moon_mat = materials.add(StandardMaterial {
        base_color: Color::BLACK,
        emissive: LinearRgba::rgb(1.0, 0.97, 0.9) * 400.0,
        unlit: true,
        ..default()
    });
    commands.spawn((
        Mesh3d(meshes.add(Sphere::new(5.0).mesh().ico(3).unwrap())),
        MeshMaterial3d(moon_mat),
        Transform::from_translation(moon_dir * 380.0),
        NotShadowCaster,
    ));
    stats.source_tris = tris;
    stats.entities = ents;

    // Camera rig: camera + flashlight. Pose from the query or the walk path.
    let fog = NightFog {
        density: 0.05,
        base_height: 0.3,
        height_falloff: 0.35,
        ambient: Color::linear_rgb(0.4, 0.5, 0.9),
        ambient_intensity: 0.9,
        anisotropy: 0.35,
        max_distance: 50.0,
        noise: 0.7,
        ..default()
    };
    let pose = cfg.pose.as_deref().map(|p| {
        let (eye, at) = scene::pose(p).unwrap_or_else(|| {
            panic!("WE-0104 unknown pose '{p}'; known: {}", scene::POSES.iter().map(|p| p.0).collect::<Vec<_>>().join(", "))
        });
        Transform::from_translation(eye).looking_at(at, Vec3::Y)
    });
    let (eye, at) = scene::pose("start").unwrap();
    let rig = commands
        .spawn((Rig, pose.unwrap_or_else(|| Transform::from_translation(eye).looking_at(at, Vec3::Y)), Visibility::default()))
        .id();
    let mut flash = commands.spawn((
        SpotLight {
            color: Color::srgb(1.0, 0.95, 0.85),
            intensity: opts.flash_lm,
            range: 40.0,
            outer_angle: 0.36,
            inner_angle: 0.12,
            shadow_maps_enabled: true,
            ..default()
        },
        Flashlight::default(),
        // hand-held: right of and below the eye, aimed slightly inwards
        Transform::from_xyz(0.25, -0.28, 0.1).looking_at(Vec3::new(0.02, -0.05, -10.0), Vec3::Y),
        ChildOf(rig),
    ));
    if opts.cookie {
        flash.insert(SpotLightTexture { image: images.add(cookie_image()) });
    }
    let cam_bundle = (
        Camera3d::default(),
        bevy::camera::Hdr,
        Exposure { ev100: opts.ev100 },
        Projection::Perspective(PerspectiveProjection { fov: 62f32.to_radians(), near: 0.05, ..default() }),
        fog,
        match opts.msaa {
            1 => Msaa::Off,
            2 => Msaa::Sample2,
            8 => Msaa::Sample8,
            _ => Msaa::Sample4,
        },
    );
    let distance_fog = DistanceFog {
        color: Color::linear_rgb(0.012, 0.016, 0.03),
        falloff: FogFalloff::Exponential { density: 0.03 },
        ..default()
    };
    if !cfg.headless && !cfg.snapshot {
        let mut c = commands.spawn((cam_bundle.clone(), ReflectedCamera, ChildOf(rig)));
        if q.fog == FogMode::Off {
            c.insert(distance_fog.clone());
        }
        if opts.bloom {
            c.insert(Bloom::NATURAL);
        }
    } else if !cfg.headless {
        // Web snapshot: keep the canvas camera but inactive, so web and native render the same views.
        commands.spawn((cam_bundle.clone(), Camera { is_active: false, ..default() }, ChildOf(rig)));
    }
    if cfg.snapshot {
        if q.fog == FogMode::Off {
            snap::spawn_snapshot_camera(&mut commands, &mut images, &cfg, rig, (cam_bundle, ReflectedCamera, distance_fog));
        } else {
            snap::spawn_snapshot_camera(&mut commands, &mut images, &cfg, rig, (cam_bundle, ReflectedCamera));
        }
    }
}

/// Benchmark route: a slow loop around the clearing, looking at the cabin, past the lake.
fn walk_camera(time: Res<Time>, cfg: Res<SnapCfg>, mut q: Query<&mut Transform, With<Rig>>) {
    if cfg.pose.is_some() {
        return;
    }
    let t = time.elapsed_secs() * 0.12;
    let r = 15.0 + 3.0 * (t * 2.0).sin();
    let (x, z) = (r * t.cos(), r * t.sin() + 3.0);
    let y = scene::height(x, z).max(0.0) + 1.7;
    for mut tr in &mut q {
        *tr = Transform::from_xyz(x, y, z).looking_at(Vec3::new(-4.0 * t.sin(), 1.3, 2.0), Vec3::Y);
    }
}

#[allow(clippy::too_many_arguments)]
fn probe(
    mut p: ResMut<Probe>,
    adapter: Option<Res<RenderAdapterInfo>>,
    windows: Query<&Window>,
    q: Res<LightQuality>,
    opts: Res<SceneOpts>,
    cfg: Res<SnapCfg>,
    stats: Res<SceneStats>,
) {
    if p.done {
        return;
    }
    let now = js::now();
    if p.first_frame_ms.is_none() {
        p.first_frame_ms = Some(now);
    }
    if let Some(last) = p.last {
        p.frames.push(now - last);
    }
    p.last = Some(now);
    if p.frames.len() < WARMUP_FRAMES + opts.frames {
        return;
    }
    let mut f: Vec<f64> = p.frames[WARMUP_FRAMES..].to_vec();
    f.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pct = |x: f64| f[((f.len() - 1) as f64 * x) as usize];
    let mean = f.iter().sum::<f64>() / f.len() as f64;
    let (w, h, scale) = windows.iter().next().map(|w| (w.physical_width(), w.physical_height(), w.scale_factor())).unwrap_or_default();
    let info = adapter.map(|a| format!("{:?}", **a)).unwrap_or_default();
    let light: serde_json::Value = serde_json::from_str(&q.to_json()).unwrap_or_default();
    let c = we_compat::stats();
    let json = serde_json::json!({
        "first_frame_abs_ms": p.first_frame_ms,
        "frame_ms_p50": pct(0.5), "frame_ms_p95": pct(0.95), "frame_ms_max": pct(1.0), "frame_ms_mean": mean,
        "frames": opts.frames, "physical": [w, h], "scale_factor": scale, "wasm_memory_mb": js::wasm_mb(), "gpu_reaper": { "textures": we_light::webfix::reaper_stats().0, "mb": we_light::webfix::reaper_stats().1 },
        "adapter": info,
        "pose": cfg.pose.clone().unwrap_or_else(|| "walk".into()),
        "light": light,
        "wgsl_compat": { "hook": c.hook_installed, "shaders_seen": c.shaders_seen, "shaders_fixed": c.shaders_fixed,
                         "lets_inlined": c.lets_inlined, "unfixed": c.unfixed_issues },
        "scene": { "source_tris": stats.source_tris, "entities": stats.entities, "msaa": opts.msaa, "bloom": opts.bloom, "cookie": opts.cookie, "dpr": opts.dpr },
    });
    js::report(&json.to_string());
    p.done = true;
}
