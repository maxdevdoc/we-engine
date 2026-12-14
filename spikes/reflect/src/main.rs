#![cfg_attr(target_arch = "wasm32", allow(dead_code, unused_imports))]
//! Week 9 demo: mirrors, chrome and glass in a cabin at night (`we-probes` + `we-light`).
//!
//! A log room with a window (glass, refraction), a wall mirror (planar), a chrome kettle and lamp (probe
//! reflections), walls lit by the probe irradiance grid; moonlit firs and fog outside; a flashlight.
//!
//! Options (URL query on web, `--key value` natively): everything of `we_light::LightQuality::set`
//! (`q=`, `shadows=`, `fog=0|1`, `fogdiv=`, `fogsteps=`, …) and `ReflectionQuality::set` (`refl=low|medium|high`,
//! `mirrors=0..4`, `mirrordiv=`, `glass=0|1` refraction, `probesize=`, `rays=`, `spp=`); scene: `probes=0|1`
//! (no ProbeVolume), `lit=0|1` (walls on the probe grid or plain StandardMaterial), `bake=1` (load
//! `assets/reflect.weprobe`), `bake-out=<file>` (native: write the converged cache, then exit), `lamp=` (lm),
//! `lampshadow=0|1`, `flash=` (lm), `moon=` (lux), `ev=`, `msaa=1|4`, `bloom=0|1`, `frames=`, `big=N` (page).
//! Snapshots as spikes/night-light: `?pose=<name>&snapshot=1&run=<id>`; poses in `scene::POSES`. The capture
//! waits for the probe cache to converge.

use bevy::camera::Exposure;
use bevy::light::{GlobalAmbientLight, NotShadowCaster, PointLightShadowMap};
use bevy::post_process::bloom::Bloom;
use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;
use we_light::{water::ReflectedCamera, Flashlight, FogMode, LightQuality, Moon, NightFog, ReflectionQuality, WeLightPlugin};
use we_probes::{Chrome, Glass, Mirror, ProbeBake, ProbeIgnore, ProbeLit, ProbeSettings, ProbeSky, ProbeStats, ProbeVolume, WeProbesPlugin};
use we_quality::gpu_timing::{GpuTimingPlugin, GpuTimingShared};

mod scene;
mod snap;
mod variants;
use snap::{Rig, SnapCfg, SnapGate, SnapPlugin};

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
}

#[derive(Resource, Clone, Debug)]
struct SceneOpts {
    msaa: u32,
    bloom: bool,
    ev100: f32,
    lamp_lm: f32,
    lamp_shadow: bool,
    flash_lm: f32,
    moon_lux: f32,
    probes: bool,
    lit: bool,
    bake: bool,
    bake_out: Option<String>,
    frames: usize,
    surfdbg: u32,
    prepass: bool,
    /// Probe-lit wall shader variant (bisect, see variants.rs): full | std | min | alu | bind | irr | irr1 | cube.
    pl: String,
}

impl Default for SceneOpts {
    fn default() -> Self {
        Self {
            msaa: 4,
            bloom: true,
            ev100: 3.5,
            lamp_lm: 700.0,
            lamp_shadow: true,
            flash_lm: 2500.0,
            moon_lux: 6.0,
            probes: true,
            lit: true,
            bake: false,
            bake_out: None,
            frames: 300,
            surfdbg: 0,
            prepass: false,
            pl: "full".into(),
        }
    }
}

impl SceneOpts {
    fn set(&mut self, k: &str, v: &str) -> bool {
        let f = |d: f32| v.parse::<f32>().unwrap_or(d);
        match k {
            "msaa" => self.msaa = v.parse().unwrap_or(4),
            "bloom" => self.bloom = v != "0",
            "ev" => self.ev100 = f(self.ev100),
            "lamp" => self.lamp_lm = f(self.lamp_lm),
            "lampshadow" => self.lamp_shadow = v != "0",
            "flash" => self.flash_lm = f(self.flash_lm),
            "moon" => self.moon_lux = f(self.moon_lux),
            "probes" => self.probes = v != "0",
            "lit" => self.lit = v != "0",
            "bake" => self.bake = v != "0",
            "bake-out" => self.bake_out = Some(v.to_string()),
            "frames" => self.frames = v.parse().unwrap_or(self.frames),
            "surfdbg" => self.surfdbg = v.parse().unwrap_or(0),
            "prepass" => self.prepass = v != "0",
            "pl" => self.pl = v.to_string(),
            "big" | "dpr" => {}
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
            let flag = matches!(k.as_str(), "windowed" | "snapshot");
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
    t0: Option<f64>,
    first_frame_ms: Option<f64>,
    converged_ms: Option<f64>,
    converged_frame: Option<u32>,
    frame: u32,
    sample_from: Option<u32>,
    tracer_ms: Vec<f32>,
    gpu: Vec<f32>,
    done: bool,
}

const WARMUP_FRAMES: u32 = 30;

#[derive(Resource, Default)]
struct SceneStats {
    entities: usize,
}

fn main() {
    let kv = parse_kv();
    let mut snapc = SnapCfg::default();
    let mut quality = LightQuality::default();
    let mut opts = SceneOpts::default();
    // Indoors: fog light by default, planar water irrelevant.
    quality.fog_steps = 12;
    for k in ["q", "refl"] {
        if let Some((_, v)) = kv.iter().find(|(kk, _)| kk == k) {
            quality.set(k, v);
        }
    }
    for (k, v) in &kv {
        if matches!(k.as_str(), "q" | "refl" | "then") {
            continue;
        }
        let used = snapc.set(k, v) | quality.set(k, v) | opts.set(k, v);
        if !used {
            eprintln!("reflect: unknown option {k}={v}");
        }
    }
    snapc.headless = (snapc.snapshot || opts.bake_out.is_some()) && !kv.iter().any(|(k, _)| k == "windowed");

    let window = WindowPlugin {
        primary_window: Some(Window {
            title: "we reflect".into(),
            canvas: Some("#we".into()),
            fit_canvas_to_parent: true,
            prevent_default_event_handling: true,
            ..default()
        }),
        ..default()
    };
    #[cfg(not(target_arch = "wasm32"))]
    let assets = AssetPlugin { file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/web/assets").into(), ..default() };
    #[cfg(target_arch = "wasm32")]
    let assets = AssetPlugin { meta_check: bevy::asset::AssetMetaCheck::Never, ..default() };

    let mut app = App::new();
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
    let bench = !snapc.snapshot && opts.bake_out.is_none();
    app.add_plugins((WeLightPlugin, WeProbesPlugin, GpuTimingPlugin, SnapPlugin(snapc), variants::VariantsPlugin(opts.pl.clone())))
        .insert_resource(quality)
        .insert_resource(opts.clone())
        .insert_resource(ClearColor(Color::linear_rgb(0.004, 0.006, 0.014)))
        .insert_resource(GlobalAmbientLight { color: Color::linear_rgb(0.45, 0.55, 1.0), brightness: if opts.lit && opts.probes { 0.1 } else { 15.0 }, ..default() })
        .insert_resource(PointLightShadowMap { size: 1024 })
        .insert_resource(ProbeSky::default())
        .init_resource::<Probe>()
        .init_resource::<SceneStats>()
        .add_systems(Startup, setup)
        .add_systems(Update, (gate, bake_exit));
    if bench {
        app.add_systems(Update, (walk_camera, probe));
    }
    app.run();
}

fn lin(r: f32, g: f32, b: f32) -> Color {
    Color::linear_rgb(r, g, b)
}

#[allow(clippy::too_many_arguments)]
fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    mut settings: ResMut<ProbeSettings>,
    assets: Res<AssetServer>,
    cfg: Res<SnapCfg>,
    q: Res<LightQuality>,
    opts: Res<SceneOpts>,
    mut stats: ResMut<SceneStats>,
) {
    let mut ents = 0usize;
    if opts.bake {
        settings.bake = Some(assets.load::<ProbeBake>("reflect.weprobe"));
    }
    settings.debug = opts.surfdbg;
    if let Some(p) = &opts.bake_out {
        settings.bake_out = Some(p.into());
    }
    let mat = |m: &mut Assets<StandardMaterial>, c: Color, r: f32| m.add(StandardMaterial { base_color: c, perceptual_roughness: r, ..default() });
    let logs = mat(&mut materials, lin(0.3, 0.18, 0.09), 0.85);
    let floor = mat(&mut materials, lin(0.22, 0.13, 0.065), 0.6);
    let wood = mat(&mut materials, lin(0.33, 0.19, 0.09), 0.55);
    let lit = opts.lit && opts.probes;
    let spawn_mat = |commands: &mut Commands, mesh: Handle<Mesh>, m: Handle<StandardMaterial>, t: Transform| {
        let mut e = commands.spawn((Mesh3d(mesh), MeshMaterial3d(m), t));
        if lit {
            match opts.pl.as_str() {
                "full" => {
                    e.insert(ProbeLit);
                }
                "std" => {}
                _ => {
                    e.insert(variants::PlWall);
                }
            }
        }
    };
    for (i, s) in scene::shell().iter().enumerate() {
        let m = if i == 0 { floor.clone() } else { logs.clone() };
        spawn_mat(&mut commands, meshes.add(s.mesh()), m, s.transform());
        ents += 1;
    }
    for s in scene::furniture() {
        spawn_mat(&mut commands, meshes.add(s.mesh()), wood.clone(), s.transform());
        ents += 1;
    }
    for (s, c) in scene::books() {
        let m = mat(&mut materials, c, 0.7);
        spawn_mat(&mut commands, meshes.add(s.mesh()), m, s.transform());
        ents += 1;
    }
    // Rug.
    let rug = mat(&mut materials, lin(0.42, 0.05, 0.04), 0.95);
    spawn_mat(&mut commands, meshes.add(Cuboid::new(2.2, 0.01, 1.5)), rug, Transform::from_xyz(0.2, 0.005, 0.6));
    // Mug.
    let mug = mat(&mut materials, lin(0.05, 0.18, 0.45), 0.4);
    let t = scene::TABLE;
    spawn_mat(&mut commands, meshes.add(Cylinder::new(0.04, 0.1)), mug, Transform::from_xyz(t.x + 0.32, t.y + 0.05, t.z + 0.28));

    // Chrome kettle (body, lid knob, spout, handle).
    let kt = Vec3::new(t.x - 0.25, t.y, t.z + 0.05);
    let chrome = Chrome::default();
    commands.spawn((Mesh3d(meshes.add(Sphere::new(0.13).mesh().uv(48, 24))), chrome.clone(), Transform::from_translation(kt + Vec3::Y * 0.1).with_scale(Vec3::new(1.0, 0.8, 1.0))));
    commands.spawn((Mesh3d(meshes.add(Sphere::new(0.022).mesh().uv(16, 8))), Chrome::brass(), Transform::from_translation(kt + Vec3::Y * 0.205)));
    commands.spawn((
        Mesh3d(meshes.add(Cylinder::new(0.014, 0.16))),
        chrome.clone(),
        Transform::from_translation(kt + Vec3::new(0.15, 0.13, 0.0)).with_rotation(Quat::from_rotation_z(-0.9)),
    ));
    commands.spawn((
        Mesh3d(meshes.add(Torus::new(0.06, 0.08))),
        chrome.clone(),
        Transform::from_translation(kt + Vec3::new(-0.11, 0.14, 0.0)).with_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
    ));
    ents += 4;
    // Chrome desk lamp: base, pole, shade above an exposed warm bulb.
    let b = scene::LAMP_BULB;
    let base = Vec3::new(b.x, t.y, b.z);
    commands.spawn((Mesh3d(meshes.add(Cylinder::new(0.08, 0.02))), chrome.clone(), Transform::from_translation(base + Vec3::Y * 0.01)));
    let pole = b.y - t.y + 0.06;
    commands.spawn((Mesh3d(meshes.add(Cylinder::new(0.009, pole))), chrome.clone(), Transform::from_translation(base + Vec3::Y * (pole * 0.5))));
    commands.spawn((Mesh3d(meshes.add(Cone::new(0.13, 0.1))), Chrome::brushed(), Transform::from_translation(b + Vec3::Y * 0.1), NotShadowCaster));
    let bulb = materials.add(StandardMaterial { base_color: Color::BLACK, emissive: LinearRgba::rgb(1.0, 0.62, 0.3) * 60.0, ..default() });
    commands.spawn((Mesh3d(meshes.add(Sphere::new(0.035).mesh().ico(2).unwrap())), MeshMaterial3d(bulb), Transform::from_translation(b), NotShadowCaster));
    commands.spawn((
        PointLight { color: Color::srgb(1.0, 0.68, 0.38), intensity: opts.lamp_lm, range: 9.0, radius: 0.03, shadow_maps_enabled: opts.lamp_shadow, ..default() },
        Transform::from_translation(b),
    ));
    ents += 5;
    // Glass bottle (refracts the room) and the window pane.
    commands.spawn((
        Mesh3d(meshes.add(Cylinder::new(0.045, 0.26))),
        Glass { tint: Color::srgba(0.55, 0.85, 0.6, 0.25), roughness: 0.04, ior: 1.5, thickness: 0.08 },
        Transform::from_xyz(t.x + 0.05, t.y + 0.13, t.z - 0.2),
    ));
    commands.spawn((
        Mesh3d(meshes.add(Rectangle::new(scene::WIN_X.1 - scene::WIN_X.0, scene::WIN_Y.1 - scene::WIN_Y.0))),
        Glass::default(),
        Transform::from_xyz((scene::WIN_X.0 + scene::WIN_X.1) * 0.5, (scene::WIN_Y.0 + scene::WIN_Y.1) * 0.5, -scene::ROOM_HALF.z - scene::WALL * 0.5),
    ));
    // Window cross bars.
    let wc = Vec3::new(0.0, (scene::WIN_Y.0 + scene::WIN_Y.1) * 0.5, -scene::ROOM_HALF.z - scene::WALL * 0.5 + 0.02);
    spawn_mat(&mut commands, meshes.add(Cuboid::new(0.04, scene::WIN_Y.1 - scene::WIN_Y.0, 0.04)), wood.clone(), Transform::from_translation(wc));
    spawn_mat(&mut commands, meshes.add(Cuboid::new(scene::WIN_X.1 - scene::WIN_X.0, 0.04, 0.04)), wood.clone(), Transform::from_translation(wc));
    ents += 4;
    // Wall mirror (left wall, facing +x) with a wooden frame.
    let mc = scene::MIRROR_CENTER;
    commands.spawn((
        Mesh3d(meshes.add(Rectangle::new(1.0, 1.3))),
        Mirror::default(),
        Transform::from_translation(mc).with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2)),
    ));
    for (dz, dy, sz, sy) in [(-0.53, 0.0, 0.06, 1.42), (0.53, 0.0, 0.06, 1.42), (0.0, 0.68, 1.12, 0.06), (0.0, -0.68, 1.12, 0.06)] {
        spawn_mat(&mut commands, meshes.add(Cuboid::new(0.03, sy, sz)), wood.clone(), Transform::from_xyz(mc.x + 0.005, mc.y + dy, mc.z + dz));
    }
    ents += 5;

    // Outside: ground, firs, the moon.
    let ground = mat(&mut materials, lin(0.05, 0.06, 0.05), 0.95);
    commands.spawn((Mesh3d(meshes.add(Plane3d::default().mesh().size(90.0, 90.0))), MeshMaterial3d(ground), Transform::from_xyz(0.0, -0.08, 0.0)));
    let needles = mat(&mut materials, lin(0.025, 0.05, 0.03), 0.85);
    let bark = mat(&mut materials, lin(0.08, 0.05, 0.03), 0.9);
    let crown = meshes.add(Cone::new(1.0, 1.0));
    let trunk = meshes.add(Cylinder::new(0.12, 1.0));
    for (p, h) in scene::trees() {
        commands.spawn((Mesh3d(trunk.clone()), MeshMaterial3d(bark.clone()), Transform::from_translation(p + Vec3::Y * 0.5).with_scale(Vec3::new(1.0, 1.0, 1.0))));
        commands.spawn((Mesh3d(crown.clone()), MeshMaterial3d(needles.clone()), Transform::from_translation(p + Vec3::Y * (0.8 + h * 0.5)).with_scale(Vec3::new(h * 0.3, h, h * 0.3))));
        ents += 2;
    }
    let moon_dir = Vec3::new(0.25, 0.5, -0.83).normalize();
    commands.spawn((
        DirectionalLight { illuminance: opts.moon_lux, color: Color::srgb(0.6, 0.7, 1.0), shadow_maps_enabled: true, ..default() },
        Transform::from_translation(moon_dir).looking_at(Vec3::ZERO, Vec3::Y),
        Moon,
    ));
    let moon_mat = materials.add(StandardMaterial { base_color: Color::BLACK, emissive: LinearRgba::rgb(1.0, 0.97, 0.9) * 300.0, unlit: true, ..default() });
    commands.spawn((Mesh3d(meshes.add(Sphere::new(5.0).mesh().ico(3).unwrap())), MeshMaterial3d(moon_mat), Transform::from_translation(moon_dir * 380.0), NotShadowCaster, ProbeIgnore));

    // The cache volume = the room.
    if opts.probes {
        commands.spawn((ProbeVolume::room(scene::ROOM_HALF), Transform::from_translation(scene::ROOM_CENTER)));
    }
    stats.entities = ents;

    // Camera rig + flashlight.
    let fog = NightFog {
        density: 0.035,
        base_height: 0.5,
        height_falloff: 0.3,
        ambient: Color::linear_rgb(0.4, 0.5, 0.9),
        ambient_intensity: 0.6,
        anisotropy: 0.35,
        max_distance: 40.0,
        noise: 0.6,
        ..default()
    };
    let pose = cfg.pose.as_deref().map(|p| {
        let (eye, at) = scene::pose(p).unwrap_or_else(|| panic!("WE-0104 unknown pose '{p}'; known: {}", scene::POSES.iter().map(|p| p.0).collect::<Vec<_>>().join(", ")));
        Transform::from_translation(eye).looking_at(at, Vec3::Y)
    });
    let (eye, at) = scene::pose("room").unwrap();
    let rig = commands.spawn((Rig, pose.unwrap_or_else(|| Transform::from_translation(eye).looking_at(at, Vec3::Y)), Visibility::default())).id();
    commands.spawn((
        SpotLight { color: Color::srgb(1.0, 0.95, 0.85), intensity: opts.flash_lm, range: 25.0, outer_angle: 0.38, inner_angle: 0.14, shadow_maps_enabled: true, ..default() },
        Flashlight::default(),
        ProbeIgnore,
        Transform::from_xyz(0.25, -0.28, 0.1).looking_at(Vec3::new(0.02, -0.05, -10.0), Vec3::Y),
        ChildOf(rig),
    ));
    let cam_bundle = (
        Camera3d::default(),
        bevy::camera::Hdr,
        Exposure { ev100: opts.ev100 },
        Projection::Perspective(PerspectiveProjection { fov: 64f32.to_radians(), near: 0.05, ..default() }),
        fog,
        match opts.msaa {
            1 => Msaa::Off,
            _ => Msaa::Sample4,
        },
    );
    let distance_fog = DistanceFog { color: Color::linear_rgb(0.012, 0.016, 0.03), falloff: FogFalloff::Exponential { density: 0.03 }, ..default() };
    if !cfg.headless && !cfg.snapshot {
        let mut c = commands.spawn((cam_bundle.clone(), ReflectedCamera, ChildOf(rig)));
        if q.fog == FogMode::Off {
            c.insert(distance_fog.clone());
        }
        if opts.bloom {
            c.insert(Bloom::NATURAL);
        }
        if opts.prepass {
            c.insert(bevy::core_pipeline::prepass::DepthPrepass);
        }
    } else if !cfg.headless {
        commands.spawn((cam_bundle.clone(), Camera { is_active: false, ..default() }, ChildOf(rig)));
    }
    if cfg.snapshot {
        snap::spawn_snapshot_camera(&mut commands, &mut images, &cfg, rig, (cam_bundle, ReflectedCamera, Bloom::NATURAL));
    }
}

/// Snapshot waits for the cache.
fn gate(
    stats: Res<ProbeStats>,
    opts: Res<SceneOpts>,
    g: Option<ResMut<SnapGate>>,
    mut p: ResMut<Probe>,
    rq: Res<ReflectionQuality>,
    ms: Res<we_light::mirror::MirrorStats>,
    pm: Query<&we_light::PlanarMirror>,
) {
    p.frame += 1;
    let _ = (&rq, &ms, &pm);
    #[cfg(not(target_arch = "wasm32"))]
    if std::env::var_os("REFLECT_DEBUG").is_some() && p.frame % 10 == 0 {
        eprintln!(
            "frame {} probes {} {:.3} conv {} rays {} | refl {:?} | mirrors {:?} tex {:?}",
            p.frame, stats.source, stats.progress, stats.converged, stats.rays_total, rq.to_json(), *ms,
            pm.iter().map(|m| m.texture.is_some()).collect::<Vec<_>>()
        );
    }
    let ready = !opts.probes || stats.converged;
    if let Some(mut g) = g {
        g.0 = ready;
    }
    if ready && p.converged_frame.is_none() {
        p.converged_frame = Some(p.frame);
        p.converged_ms = p.t0.map(|t0| js::now() - t0);
    }
}

/// Native bake: exit once the file is written.
fn bake_exit(stats: Res<ProbeStats>, opts: Res<SceneOpts>, mut exit: MessageWriter<AppExit>, mut n: Local<u32>) {
    if opts.bake_out.is_none() {
        return;
    }
    *n += 1;
    if let Some(p) = &stats.bake_written {
        println!("{{\"bake_out\":\"{p}\",\"rays\":{},\"frames_tracing\":{},\"triangles\":{},\"progress\":{}}}", stats.rays_total, stats.frames_tracing, stats.triangles, stats.progress);
        exit.write(AppExit::Success);
    } else if let Some(e) = &stats.bake_error {
        eprintln!("bake failed: {e}");
        exit.write(AppExit::error());
    } else if *n > 20_000 {
        eprintln!("bake timed out: progress {}", stats.progress);
        exit.write(AppExit::error());
    }
}

/// Benchmark route: a slow walk around the room looking at the table.
fn walk_camera(time: Res<Time>, cfg: Res<SnapCfg>, mut q: Query<&mut Transform, With<Rig>>) {
    if cfg.pose.is_some() {
        return;
    }
    let t = time.elapsed_secs() * 0.25;
    let (x, z) = (1.7 * t.cos() + 0.2, 1.3 * t.sin() + 0.4);
    for mut tr in &mut q {
        *tr = Transform::from_xyz(x, 1.6, z).looking_at(Vec3::new(-0.6 * t.sin(), 1.05, -1.2), Vec3::Y);
    }
}

fn pct(v: &[f32], p: f64) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    Some(s[((s.len() - 1) as f64 * p) as usize] as f64)
}

#[allow(clippy::too_many_arguments)]
fn probe(
    mut p: ResMut<Probe>,
    adapter: Option<Res<RenderAdapterInfo>>,
    windows: Query<&Window>,
    q: Res<LightQuality>,
    rq: Res<ReflectionQuality>,
    opts: Res<SceneOpts>,
    cfg: Res<SnapCfg>,
    stats: Res<SceneStats>,
    mut ps: ResMut<ProbeStats>,
    mirrors: Res<we_light::mirror::MirrorStats>,
    gpu: Option<Res<GpuTimingShared>>,
) {
    if p.done {
        return;
    }
    let now = js::now();
    if p.t0.is_none() {
        p.t0 = Some(now);
    }
    if p.first_frame_ms.is_none() {
        p.first_frame_ms = Some(now);
    }
    let tracer: Vec<f32> = ps.gpu_ms.drain(..).collect();
    p.tracer_ms.extend(tracer);
    let gpu_samples: Vec<f32> = gpu.as_ref().map(|g| g.0.lock().unwrap().samples.drain(..).map(|s| s.0).collect()).unwrap_or_default();
    let sampling = p.converged_frame.is_some_and(|c| p.frame >= c + WARMUP_FRAMES);
    if sampling {
        if p.sample_from.is_none() {
            p.sample_from = Some(p.frame);
        }
        if let Some(last) = p.last {
            p.frames.push(now - last);
        }
        p.gpu.extend(gpu_samples);
    }
    p.last = Some(now);
    if p.frames.len() < opts.frames {
        return;
    }
    let f: Vec<f32> = p.frames.iter().map(|v| *v as f32).collect();
    let (w, h, scale) = windows.iter().next().map(|w| (w.physical_width(), w.physical_height(), w.scale_factor())).unwrap_or_default();
    let light: serde_json::Value = serde_json::from_str(&q.to_json()).unwrap_or_default();
    let refl: serde_json::Value = serde_json::from_str(&rq.to_json()).unwrap_or_default();
    let c = we_compat::stats();
    let tr = &p.tracer_ms;
    let json = serde_json::json!({
        "first_frame_abs_ms": p.first_frame_ms,
        "frame_ms_p50": pct(&f, 0.5), "frame_ms_p95": pct(&f, 0.95), "frame_ms_max": pct(&f, 1.0),
        "frames": opts.frames, "physical": [w, h], "scale_factor": scale,
        "adapter": adapter.map(|a| format!("{:?}", **a)).unwrap_or_default(),
        "pose": cfg.pose.clone().unwrap_or_else(|| "walk".into()),
        "light": light,
        "reflections": refl,
        "gpu_ms": { "p50": pct(&p.gpu, 0.5), "p95": pct(&p.gpu, 0.95), "max": pct(&p.gpu, 1.0), "samples": p.gpu.len(),
                    "source": "timestamp-query", "reason": if p.gpu.is_empty() { serde_json::json!("no-samples") } else { serde_json::Value::Null } },
        "wgsl_compat": { "hook": c.hook_installed, "shaders_seen": c.shaders_seen, "shaders_fixed": c.shaders_fixed,
                         "lets_inlined": c.lets_inlined, "unfixed": c.unfixed_issues },
        "scene": {
            "entities": stats.entities, "msaa": opts.msaa, "bloom": opts.bloom, "probes": opts.probes, "lit": opts.lit, "bake": opts.bake,
            "lamp_shadow": opts.lamp_shadow,
            "probe": {
                "source": ps.source, "converged": ps.converged, "progress": ps.progress,
                "converged_frame": p.converged_frame, "converged_ms": p.converged_ms,
                "frames_tracing": ps.frames_tracing, "rays_total": ps.rays_total,
                "tracer_gpu_ms": { "p50": pct(tr, 0.5), "p95": pct(tr, 0.95), "max": pct(tr, 1.0), "sum": tr.iter().sum::<f32>(), "samples": tr.len(), "available": ps.gpu_timing },
                "triangles": ps.triangles, "materials": ps.materials, "lights": ps.lights, "bvh_nodes": ps.bvh_nodes, "bvh_depth": ps.bvh_depth,
                "rebuilds": ps.rebuilds, "invalidations": ps.invalidations, "rebuild_ms": ps.rebuild_ms, "volumes": ps.volumes, "ns_per_ray": ps.ns_per_ray,
            },
            "mirrors": { "count": mirrors.mirrors, "candidates": mirrors.candidates, "slots": mirrors.slots, "slot_size": [mirrors.slot_size.x, mirrors.slot_size.y] },
        },
    });
    js::report(&json.to_string());
    p.done = true;
}
