//! Спайк недели 1: Bevy 0.20 → wasm → WebGPU (Safari iOS 26).
//! Меряет: время до первого кадра, p50/p95 кадра за 300 кадров, адаптер/бэкенд.
//! Отчёт уходит в JS (`window.__weReport`), страница шлёт его POST-ом на сервер.

use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;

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
}
#[cfg(not(target_arch = "wasm32"))]
mod js {
    pub fn report(json: &str) { println!("REPORT {json}"); }
    pub fn now() -> f64 {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64() * 1000.0
    }
}

#[derive(Resource, Default)]
struct Probe {
    frames: Vec<f64>,
    last: Option<f64>,
    first_frame_ms: Option<f64>,
    done: bool,
}

const SAMPLE_FRAMES: usize = 300;
const WARMUP_FRAMES: usize = 30;

fn main() {
    // Снимки (неделя 2): натив — `--pose cabin --out a.png [--size 640x360] [--warm 10] [--windowed]`,
    // веб — `?pose=cabin&snapshot=1&run=<id>[&w=640&h=360]`.
    #[cfg(target_arch = "wasm32")]
    let cfg = SnapCfg::from_query(&snap::web::query());
    #[cfg(not(target_arch = "wasm32"))]
    let cfg = SnapCfg::from_args(std::env::args().skip(1));

    let window = WindowPlugin {
        primary_window: Some(Window {
            title: "we spike".into(),
            canvas: Some("#we".into()),
            fit_canvas_to_parent: true,
            prevent_default_event_handling: true,
            ..default()
        }),
        ..default()
    };
    let mut app = App::new();
    // WE-0002: до DefaultPlugins, чтобы проход WGSL стоял раньше первого пайплайна.
    app.add_plugins(we_compat::WeCompatPlugin);
    if cfg.headless {
        // Без окна: winit выключен, цикл крутит ScheduleRunnerPlugin, рендер идёт в текстуру.
        #[cfg(not(target_arch = "wasm32"))]
        app.add_plugins(
            DefaultPlugins
                .set(WindowPlugin { primary_window: None, exit_condition: bevy::window::ExitCondition::DontExit, close_when_requested: false, ..default() })
                .disable::<bevy::winit::WinitPlugin>(),
        )
        .add_plugins(bevy::app::ScheduleRunnerPlugin::run_loop(std::time::Duration::ZERO));
    } else {
        app.add_plugins(DefaultPlugins.set(window));
    }
    let bench = !cfg.deterministic();
    app.add_plugins(SnapPlugin(cfg))
        .insert_resource(ClearColor(Color::srgb(0.02, 0.025, 0.05)))
        .init_resource::<Probe>()
        .add_systems(Startup, setup);
    if bench {
        app.add_systems(Update, (orbit_camera, probe));
    }
    app.run();
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    cfg: Res<SnapCfg>,
) {
    // Земля
    commands.spawn((
        Mesh3d(meshes.add(Plane3d::default().mesh().size(80.0, 80.0))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::srgb(0.18, 0.22, 0.15),
            perceptual_roughness: 0.95,
            ..default()
        })),
    ));
    // «Лес»: 400 стволов-цилиндров и 400 крон-конусов (800 мешей, одна пара ассетов)
    let trunk = meshes.add(Cylinder::new(0.18, 3.0));
    let crown = meshes.add(Cone { radius: 1.2, height: 3.5 });
    let bark = materials.add(StandardMaterial { base_color: Color::srgb(0.25, 0.17, 0.1), perceptual_roughness: 0.9, ..default() });
    let needles = materials.add(StandardMaterial { base_color: Color::srgb(0.08, 0.18, 0.1), perceptual_roughness: 0.8, ..default() });
    let mut seed: u32 = 12345;
    let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; (seed as f32) / (u32::MAX as f32) };
    for _ in 0..400 {
        let (x, z) = (rnd() * 70.0 - 35.0, rnd() * 70.0 - 35.0);
        if x.abs() < 4.0 && z.abs() < 4.0 { continue; }
        commands.spawn((Mesh3d(trunk.clone()), MeshMaterial3d(bark.clone()), Transform::from_xyz(x, 1.5, z)));
        commands.spawn((Mesh3d(crown.clone()), MeshMaterial3d(needles.clone()), Transform::from_xyz(x, 4.2, z)));
    }
    // Домик
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(4.0, 2.6, 3.0))),
        MeshMaterial3d(materials.add(StandardMaterial { base_color: Color::srgb(0.35, 0.25, 0.18), ..default() })),
        Transform::from_xyz(0.0, 1.3, 0.0),
    ));
    // Луна (направленный свет с тенями)
    commands.spawn((
        DirectionalLight { illuminance: 800.0, color: Color::srgb(0.6, 0.7, 1.0), shadow_maps_enabled: true, ..default() },
        Transform::from_xyz(10.0, 20.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    // Тёплый свет из окна
    commands.spawn((
        PointLight { intensity: 200_000.0, color: Color::srgb(1.0, 0.7, 0.4), shadow_maps_enabled: false, range: 12.0, ..default() },
        Transform::from_xyz(0.0, 1.5, 1.8),
    ));
    // Камера + фонарик + туман. Риг двигается целиком (орбита или именованная поза);
    // в режиме снимка к нему добавляется камера, рисующая в текстуру фиксированного размера.
    let fog = DistanceFog {
        color: Color::srgb(0.05, 0.06, 0.09),
        falloff: FogFalloff::Exponential { density: 0.04 },
        ..default()
    };
    let pose = cfg.pose.as_deref().map(|p| snap::pose_transform(p).unwrap_or_else(|| panic!("WE-0104 unknown pose '{p}'; known: start, cabin, forest")));
    let rig = commands
        .spawn((Rig, pose.unwrap_or_else(|| Transform::from_xyz(12.0, 2.0, 12.0).looking_at(Vec3::new(0.0, 1.0, 0.0), Vec3::Y)), Visibility::default()))
        .with_child((
            SpotLight { intensity: 2_000_000.0, range: 40.0, outer_angle: 0.45, inner_angle: 0.3, shadow_maps_enabled: true, ..default() },
            Transform::from_xyz(0.3, -0.3, 0.0),
        ))
        .id();
    if !cfg.headless {
        commands.entity(rig).with_child((Camera3d::default(), fog.clone()));
    }
    if cfg.snapshot {
        snap::spawn_snapshot_camera(&mut commands, &mut images, &cfg, rig, fog);
    }
}

fn orbit_camera(time: Res<Time>, mut q: Query<&mut Transform, With<Rig>>) {
    let t = time.elapsed_secs() * 0.15;
    for mut tr in &mut q {
        *tr = Transform::from_xyz(14.0 * t.cos(), 2.0, 14.0 * t.sin()).looking_at(Vec3::new(0.0, 1.2, 0.0), Vec3::Y);
    }
}

fn probe(mut p: ResMut<Probe>, adapter: Option<Res<RenderAdapterInfo>>, windows: Query<&Window>) {
    if p.done { return; }
    let now = js::now();
    if p.first_frame_ms.is_none() { p.first_frame_ms = Some(now); }
    if let Some(last) = p.last { p.frames.push(now - last); }
    p.last = Some(now);
    if p.frames.len() < WARMUP_FRAMES + SAMPLE_FRAMES { return; }
    let mut f: Vec<f64> = p.frames[WARMUP_FRAMES..].to_vec();
    f.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pct = |q: f64| f[((f.len() - 1) as f64 * q) as usize];
    let (w, h, scale) = windows.iter().next().map(|w| (w.physical_width(), w.physical_height(), w.scale_factor())).unwrap_or_default();
    let info = adapter.map(|a| format!("{:?}", **a)).unwrap_or_default();
    let c = we_compat::stats();
    info!("we-compat: WE-0002 fixed {} of {} shaders ({} lets inlined, {} unfixed)", c.shaders_fixed, c.shaders_seen, c.lets_inlined, c.unfixed_issues);
    let json = serde_json::json!({
        "first_frame_abs_ms": p.first_frame_ms,
        "frame_ms_p50": pct(0.5), "frame_ms_p95": pct(0.95), "frame_ms_max": pct(1.0),
        "frames": SAMPLE_FRAMES, "physical": [w, h], "scale_factor": scale,
        "adapter": info,
        "wgsl_compat": { "hook": c.hook_installed, "shaders_seen": c.shaders_seen, "shaders_fixed": c.shaders_fixed,
                         "lets_inlined": c.lets_inlined, "unfixed": c.unfixed_issues },
    });
    js::report(&json.to_string());
    p.done = true;
}
