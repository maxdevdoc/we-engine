//! Week 7 demo: a heavy procedural night scene with a load dial, wired to `we-quality`
//! (GPU timestamp timing + governor) and the `we run` report protocol (`window.__weReport`, stage beacons).
//!
//! Web: `?load=4` (instances ×, default 1), `?dial=1,4,8&step=8` (load schedule, s per step),
//! `?profile=iphone-15` (default: mac-m1 on desktop UAs, iphone-15 on iPhone), `?secs=24` (final report after),
//! `?gov=0` (measure only), `?level=N` (start rung).
//! Native: `--load 4 --dial 1,4,8 --step 8 --profile mac-m1 --secs 24 --gov 0 --level N`.

use bevy::light::{CascadeShadowConfigBuilder, FogVolume, VolumetricFog, VolumetricLight};
use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;
use bevy::render::view::Msaa;
use serde_json::json;
use we_quality::plugin::{
    ClusterLodThreshold, FrameTimings, GovernedCamera, NewDecisions, QualityGovernor, QualityKnobs, QualityPlugin,
    ScaledCamera, ScaledTarget,
};
use we_quality::{DeviceProfile, FogQuality};

#[cfg(target_arch = "wasm32")]
mod js {
    use wasm_bindgen::prelude::*;
    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_namespace = window, js_name = __weReport)]
        pub fn report(json: &str);
        #[wasm_bindgen(js_namespace = window, js_name = __weStage)]
        pub fn stage(name: &str, json: &str);
        #[wasm_bindgen(js_namespace = window, js_name = __weHud)]
        pub fn hud(text: &str);
        #[wasm_bindgen(js_namespace = window, js_name = __weNow)]
        pub fn now() -> f64;
        #[wasm_bindgen(js_namespace = window, js_name = __weQuery)]
        pub fn query() -> String;
        #[wasm_bindgen(js_namespace = window, js_name = __weUa)]
        pub fn ua() -> String;
    }
}
#[cfg(not(target_arch = "wasm32"))]
mod js {
    pub fn report(json: &str) {
        println!("REPORT {json}");
    }
    pub fn stage(name: &str, json: &str) {
        println!("STAGE {name} {json}");
    }
    pub fn hud(_: &str) {}
    pub fn now() -> f64 {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64() * 1000.0
    }
    /// `--k v` args as a query string.
    pub fn query() -> String {
        let a: Vec<String> = std::env::args().skip(1).collect();
        a.chunks(2).filter_map(|c| Some(format!("{}={}", c[0].strip_prefix("--")?, c.get(1)?))).collect::<Vec<_>>().join("&")
    }
    pub fn ua() -> String {
        String::new()
    }
}

#[derive(Resource, Clone, Debug)]
struct Cfg {
    profile: String,
    /// Load schedule: one value per `step_s`; the last one holds.
    dial: Vec<f32>,
    step_s: f32,
    secs: f32,
    gov: bool,
    level: usize,
    query: String,
}

impl Cfg {
    fn parse(q: &str, ua_iphone: bool) -> Cfg {
        let get = |k: &str| {
            q.trim_start_matches('?').split('&').find_map(|kv| {
                let (a, b) = kv.split_once('=')?;
                (a == k).then(|| b.to_string())
            })
        };
        let load: f32 = get("load").and_then(|v| v.parse().ok()).unwrap_or(1.0);
        let dial = get("dial")
            .map(|d| d.replace("%2C", ",").split(',').filter_map(|x| x.parse().ok()).collect::<Vec<f32>>())
            .filter(|d| !d.is_empty())
            .unwrap_or(vec![load]);
        Cfg {
            profile: get("profile").unwrap_or_else(|| if ua_iphone { "iphone-15".into() } else { "mac-m1".into() }),
            step_s: get("step").and_then(|v| v.parse().ok()).unwrap_or(8.0),
            secs: get("secs").and_then(|v| v.parse().ok()).unwrap_or(24.0),
            gov: get("gov").is_none_or(|v| v != "0"),
            level: get("level").and_then(|v| v.parse().ok()).unwrap_or(0),
            dial,
            query: q.to_string(),
        }
    }
    fn load_at(&self, t: f32) -> f32 {
        let i = ((t / self.step_s.max(0.1)) as usize).min(self.dial.len() - 1);
        self.dial[i]
    }
}

/// Instances per unit of load.
const PER_LOAD: usize = 400;

#[derive(Component)]
struct Heavy(usize);
#[derive(Component)]
struct Rig;
#[derive(Component)]
struct MainCam;

#[derive(Resource)]
struct SceneAssets {
    /// Sphere LODs: icosphere subdivisions 1..=4 (80, 320, 1280, 5120 triangles).
    lods: Vec<(Handle<Mesh>, u32)>,
    mats: Vec<Handle<StandardMaterial>>,
    lod: usize,
}

#[derive(Resource, Default)]
struct Probe {
    first_frame_ms: Option<f64>,
    start_s: Option<f32>,
    last_beacon: f32,
    timeline: Vec<serde_json::Value>,
    done: bool,
    load: f32,
}

fn main() {
    let q = js::query();
    let cfg = Cfg::parse(&q, js::ua().contains("iPhone"));
    let profile = DeviceProfile::load(&cfg.profile).unwrap_or_else(|e| panic!("WE-0512 {e}"));
    let mut quality = QualityPlugin::new(profile);
    quality.governor = cfg.gov;
    quality.start_level = cfg.level;
    App::new()
        // must precede DefaultPlugins: the WGSL hook has to be in place before the first pipeline compiles
        .add_plugins(we_compat::WeCompatPlugin)
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "we governor demo".into(),
                canvas: Some("#we".into()),
                fit_canvas_to_parent: true,
                prevent_default_event_handling: true,
                ..default()
            }),
            ..default()
        }))
        .add_plugins(quality)
        .insert_resource(ClearColor(Color::srgb(0.01, 0.012, 0.025)))
        .insert_resource(cfg)
        .init_resource::<Probe>()
        .add_systems(Startup, setup)
        .add_systems(Update, (orbit, dial, apply_lod, apply_fog, probe).chain())
        .run();
}

fn rnd(seed: &mut u32) -> f32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    *seed as f32 / u32::MAX as f32
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    knobs: Res<QualityKnobs>,
) {
    let lods = (1..=4u32)
        .map(|s| {
            let m = Sphere::new(0.5).mesh().ico(s).unwrap();
            let tris = (m.indices().map(|i| i.len()).unwrap_or(0) / 3) as u32;
            (meshes.add(m), tris)
        })
        .collect();
    let mats = (0..8)
        .map(|i| {
            let h = i as f32 / 8.0;
            materials.add(StandardMaterial {
                base_color: Color::hsl(h * 360.0, 0.35, 0.45),
                perceptual_roughness: 0.35 + 0.08 * i as f32,
                metallic: if i % 3 == 0 { 0.8 } else { 0.0 },
                ..default()
            })
        })
        .collect();
    commands.insert_resource(SceneAssets { lods, mats, lod: 3 });
    // ground
    commands.spawn((
        Mesh3d(meshes.add(Plane3d::default().mesh().size(140.0, 140.0))),
        MeshMaterial3d(materials.add(StandardMaterial { base_color: Color::srgb(0.12, 0.14, 0.1), perceptual_roughness: 0.95, ..default() })),
    ));
    // moon: cascaded shadows + volumetric light
    commands.spawn((
        DirectionalLight { illuminance: 1500.0, color: Color::srgb(0.6, 0.7, 1.0), shadow_maps_enabled: true, ..default() },
        CascadeShadowConfigBuilder { num_cascades: knobs.shadow_cascades as usize, maximum_distance: 80.0, first_cascade_far_bound: 8.0, ..default() }.build(),
        VolumetricLight,
        Transform::from_xyz(20.0, 30.0, 10.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    // warm point lights (no shadows): per-fragment lighting cost
    let mut seed = 777u32;
    for i in 0..12 {
        let a = i as f32 / 12.0 * std::f32::consts::TAU;
        let r = 8.0 + 20.0 * rnd(&mut seed);
        commands.spawn((
            PointLight { intensity: 300_000.0, color: Color::hsl(30.0 + 20.0 * rnd(&mut seed), 0.8, 0.6), range: 14.0, shadow_maps_enabled: false, ..default() },
            Transform::from_xyz(r * a.cos(), 1.5, r * a.sin()),
        ));
    }
    // fog volume (used at fog quality medium/high)
    commands.spawn((FogVolume { density_factor: 0.04, ..default() }, Transform::from_scale(Vec3::new(140.0, 20.0, 140.0))));
    // camera rig with a shadowed flashlight
    commands
        .spawn((Rig, Transform::from_xyz(26.0, 3.0, 0.0).looking_at(Vec3::new(0.0, 1.0, 0.0), Vec3::Y), Visibility::default()))
        .with_child((
            SpotLight { intensity: 3_000_000.0, range: 50.0, outer_angle: 0.5, inner_angle: 0.3, shadow_maps_enabled: true, ..default() },
            Transform::from_xyz(0.3, -0.3, 0.0),
        ))
        .with_child((
            Camera3d::default(),
            MainCam,
            GovernedCamera,
            ScaledCamera,
            Msaa::from_samples(knobs.msaa),
        ));
}

/// Keeps the number of heavy instances at `PER_LOAD × load(t)`.
fn dial(
    mut commands: Commands,
    cfg: Res<Cfg>,
    time: Res<Time<Real>>,
    a: Res<SceneAssets>,
    q: Query<(Entity, &Heavy)>,
    mut probe: ResMut<Probe>,
) {
    let t = probe.start_s.map_or(0.0, |s| time.elapsed_secs() - s);
    let load = cfg.load_at(t);
    probe.load = load;
    let want = (PER_LOAD as f32 * load).round() as usize;
    let have = q.iter().count();
    if have < want {
        let mut seed = 12345u32.wrapping_add(have as u32 * 7919);
        for i in have..want {
            let (x, z) = (rnd(&mut seed) * 100.0 - 50.0, rnd(&mut seed) * 100.0 - 50.0);
            let s = 0.6 + 1.4 * rnd(&mut seed);
            commands.spawn((
                Mesh3d(a.lods[a.lod].0.clone()),
                MeshMaterial3d(a.mats[i % a.mats.len()].clone()),
                Transform::from_xyz(x, s * 0.5 + 2.0 * rnd(&mut seed), z).with_scale(Vec3::splat(s)),
                Heavy(i),
            ));
        }
    } else if have > want {
        for (e, h) in &q {
            if h.0 >= want {
                commands.entity(e).despawn();
            }
        }
    }
}

/// `ClusterLodThreshold` (px) → sphere LOD: 1 px → 5120 tris, 2 → 1280, 4 → 320, more → 80.
/// (Stand-in for the cluster runtime, which reads the same resource.)
fn apply_lod(lod: Res<ClusterLodThreshold>, mut a: ResMut<SceneAssets>, mut q: Query<&mut Mesh3d, With<Heavy>>) {
    let want = if lod.0 <= 1.0 { 3 } else if lod.0 <= 2.0 { 2 } else if lod.0 <= 4.0 { 1 } else { 0 };
    if want != a.lod {
        a.lod = want;
    }
    let h = &a.lods[a.lod].0;
    for mut m in &mut q {
        if m.0 != *h {
            m.0 = h.clone();
        }
    }
}

/// Fog knob → high: volumetric 48 steps; medium: volumetric 16 steps; low: distance fog only; off: none.
fn apply_fog(mut commands: Commands, knobs: Res<QualityKnobs>, cam: Query<Entity, With<MainCam>>, mut done: Local<Option<FogQuality>>) {
    if *done == Some(knobs.fog) {
        return;
    }
    let Ok(e) = cam.single() else { return };
    *done = Some(knobs.fog);
    let mut ec = commands.entity(e);
    let dist = DistanceFog { color: Color::srgb(0.04, 0.05, 0.08), falloff: FogFalloff::Exponential { density: 0.03 }, ..default() };
    match knobs.fog {
        FogQuality::High => ec.insert((dist, VolumetricFog { step_count: 48, ambient_intensity: 0.02, ..default() })),
        FogQuality::Medium => ec.insert((dist, VolumetricFog { step_count: 16, ambient_intensity: 0.02, ..default() })),
        FogQuality::Low => ec.insert(dist).remove::<VolumetricFog>(),
        FogQuality::Off => ec.remove::<(VolumetricFog, DistanceFog)>(),
    };
}

fn orbit(time: Res<Time>, mut q: Query<&mut Transform, With<Rig>>) {
    let t = time.elapsed_secs() * 0.1;
    for mut tr in &mut q {
        *tr = Transform::from_xyz(26.0 * t.cos(), 3.0, 26.0 * t.sin()).looking_at(Vec3::new(0.0, 1.0, 0.0), Vec3::Y);
    }
}

#[allow(clippy::too_many_arguments)]
fn probe(
    mut p: ResMut<Probe>,
    cfg: Res<Cfg>,
    time: Res<Time<Real>>,
    timings: Res<FrameTimings>,
    gov: Res<QualityGovernor>,
    new: Res<NewDecisions>,
    a: Res<SceneAssets>,
    heavy: Query<&ViewVisibility, With<Heavy>>,
    knobs: Res<QualityKnobs>,
    target: Option<Res<ScaledTarget>>,
    adapter: Option<Res<RenderAdapterInfo>>,
    windows: Query<&Window>,
) {
    if p.start_s.is_none() {
        p.first_frame_ms = Some(js::now());
        p.start_s = Some(time.elapsed_secs());
    }
    let t = time.elapsed_secs() - p.start_s.unwrap_or(0.0);
    for d in &new.0 {
        js::stage("governor-decision", &json!({ "t_s": t, "line": d.line(), "kind": d.kind, "level": d.level_to, "p95_ms": d.p95_ms }).to_string());
    }
    let visible = heavy.iter().filter(|v| v.get()).count();
    let tris = visible as u64 * a.lods[a.lod].1 as u64;
    let gpu = timings.gpu_json();
    if t - p.last_beacon >= 1.0 {
        p.last_beacon = t;
        let row = json!({
            "t": (t * 10.0).round() / 10.0, "load": p.load, "level": gov.level(),
            "gpu_p95": gpu["p95"], "frame_p95": timings.frame.p95().map(|x| (x * 10.0).round() / 10.0),
            "res": knobs.resolution_scale, "tris": tris,
        });
        p.timeline.push(row.clone());
        if p.timeline.len() % 4 == 0 {
            js::stage("governor", &row.to_string());
        }
        js::hud(&format!(
            "load {:.1} · rung {}/{} · res {:.2} · lod {} px · shadows {}×{} · fog {} · msaa {}\nGPU p95 {} ms · frame p95 {:.1} ms · GPU budget {} ms ({})\n{}",
            p.load,
            gov.level(),
            gov.max_level(),
            knobs.resolution_scale,
            knobs.cluster_lod_px,
            knobs.shadow_map_size,
            knobs.shadow_cascades,
            knobs.fog.as_str(),
            knobs.msaa,
            gpu["p95"],
            timings.frame.p95().unwrap_or(0.0),
            gov.profile().gpu_budget_ms,
            gov.profile().id,
            gov.decisions().last().map(|d| d.line()).unwrap_or_default()
        ));
    }
    if p.done || t < cfg.secs {
        return;
    }
    p.done = true;
    let (w, h, scale) = windows.iter().next().map(|w| (w.physical_width(), w.physical_height(), w.scale_factor())).unwrap_or_default();
    let mut r = we_quality::report::to_json(&timings.0, Some(&gov.0));
    let batches = a.mats.len() as u64;
    let shadow_views = 1 + knobs.shadow_cascades as u64; // spot + cascades
    let extra = json!({
        "first_frame_abs_ms": p.first_frame_ms,
        "physical": [w, h], "scale_factor": scale,
        "adapter": adapter.map(|a| format!("{:?}", **a)).unwrap_or_default(),
        "profile": gov.profile().id,
        "query": cfg.query,
        "secs": t,
        "render_size": target.map(|t| [t.size.x, t.size.y]),
        "scene": {
            "instances": heavy.iter().count(), "visible": visible, "load": p.load,
            "triangles": tris, "triangles_source": "visible heavy instances × LOD mesh triangles (main view; ground/shadows excluded)",
            "draw_calls": batches * (1 + shadow_views), "draw_calls_source": "estimate: material batches × (main + shadow views)",
        },
        "timeline": p.timeline,
    });
    for (k, v) in extra.as_object().unwrap() {
        r[k] = v.clone();
    }
    js::report(&r.to_string());
}
