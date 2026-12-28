//! Ocean spike (week 10): the engine's open sea and sky in the manner of Ivan Aivazovsky.
//!
//! Presets (`?preset=` on the web, `--preset` natively):
//! * `storm` — «Девятый вал»: huge rolling storm waves at dawn, a low sun breaking through heavy clouds,
//!   light shining through the crests (emerald), foam streaks, golden-amber haze;
//! * `moon` — «Лунная ночь»: long calm swell under a big moon, a glittering moon path, thin silvery clouds;
//! * `golden` — calm golden evening.
//!
//! The camera drifts slowly along a path and rides above the waves (`Ocean::height_at`). Poses per preset for
//! `we run` / `we snapshot` (`--query preset=moon`). Cost A/B: `?sea=0` (no ocean), `?sky=0` (no sky), `?ocean=low|medium|high`,
//! `?spray=0`, `?rays=0`, `?tm=tony|aces|agx`, `?ev=` (exposure offset). Native offline video (fixed 1/30 s step, every frame
//! through ffmpeg): `cargo run -p ocean --profile native-fast -- --preset storm --video out.mp4 --secs 20
//! --w 1920 --h 1080 --ocean high`.

use we::bevy::camera::{Exposure, Hdr};
use we::bevy::core_pipeline::tonemapping::Tonemapping;
use we::bevy::post_process::bloom::Bloom;
use we::bevy::color::Mix;
use we::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Preset {
    Storm,
    Moon,
    Golden,
    /// A tug with a searchlight in a night storm, a lighthouse, lightning.
    Night,
    /// Small water at a quay under two lamps.
    Harbour,
}

impl Preset {
    fn from_cfg(cfg: &RunConfig) -> Preset {
        match cfg.get("preset").as_deref() {
            Some("moon") => Preset::Moon,
            Some("golden") => Preset::Golden,
            Some("night") => Preset::Night,
            Some("harbour") => Preset::Harbour,
            _ => Preset::Storm,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Preset::Storm => "storm",
            Preset::Moon => "moon",
            Preset::Golden => "golden",
            Preset::Night => "night",
            Preset::Harbour => "harbour",
        }
    }
}

#[derive(Resource, Clone, Copy)]
struct Scene {
    preset: Preset,
    /// Light direction (to the sun/moon).
    light: Vec3,
    lux: f32,
}

/// Camera rides the sea: smoothed height state.
#[derive(Resource, Default)]
struct Ride {
    y: Option<f32>,
}

fn main() {
    we::app("Ocean — Aivazovsky")
        .init_resource::<Ride>()
        .add_systems(Startup, (choose, setup).chain())
        .add_systems(Update, (camera_look, report, steam, lightning))
        .add_systems(Update, fly.before(we::advanced::WeSet::Player))
        .run();
}

/// Preset from `?preset=` → light, poses.
fn choose(mut commands: Commands, cfg: Res<RunConfig>) {
    let preset = Preset::from_cfg(&cfg);
    let poses = match preset {
        Preset::Storm => PoseCatalog::new()
            .pose("wave", [0.0, 12.0, 40.0], [0.0, 8.0, -60.0])
            .pose("crest", [-30.0, 15.0, 20.0], [40.0, 7.0, -70.0])
            .pose("wide", [10.0, 30.0, 90.0], [0.0, 4.0, -200.0]),
        Preset::Moon => PoseCatalog::new()
            .pose("path", [0.0, 6.0, 30.0], [0.0, 8.0, -100.0])
            .pose("ship", [40.0, 9.0, 40.0], [-20.0, 5.0, -140.0])
            .pose("wide", [0.0, 22.0, 80.0], [0.0, 10.0, -200.0]),
        Preset::Golden => PoseCatalog::new()
            .pose("sun", [0.0, 5.0, 30.0], [0.0, 6.0, -100.0])
            .pose("wide", [0.0, 20.0, 60.0], [0.0, 4.0, -200.0]),
        Preset::Night => PoseCatalog::new()
            .pose("tug", [14.0, 9.0, 34.0], [0.0, 3.0, 0.0])
            .pose("wide", [30.0, 24.0, 70.0], [0.0, 2.0, -60.0]),
        Preset::Harbour => PoseCatalog::new()
            .pose("quay", [0.0, 3.2, 14.0], [0.0, 0.0, -8.0])
            .pose("wide", [6.0, 9.0, 24.0], [0.0, 0.0, -20.0]),
    };
    let (light, lux) = match preset {
        // low dawn sun ahead (−z), a little to the right
        Preset::Storm => (Vec3::new(0.18, 0.075, -1.0).normalize(), 12_000.0),
        Preset::Moon => (Vec3::new(-0.08, 0.20, -1.0).normalize(), 2_000.0),
        Preset::Golden => (Vec3::new(-0.25, 0.06, -1.0).normalize(), 15_000.0),
        Preset::Night | Preset::Harbour => (Vec3::new(-0.45, 0.5, -1.0).normalize(), 60.0),
    };
    commands.insert_resource(poses);
    commands.insert_resource(Scene { preset, light, lux });
}

fn setup(mut commands: Commands, scene: Res<Scene>, cfg: Res<RunConfig>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>) {
    let (ocean, sky) = match scene.preset {
        Preset::Storm => {
            let mut o = Ocean::new(OceanWaves::Storm);
            o.wind = Vec2::new(-0.12, 1.0); // waves roll toward the camera, away from the sun
            (o, Sky::storm_dawn())
        }
        Preset::Moon => {
            let mut o = Ocean::new(OceanWaves::Swell);
            o.height = 0.45;
            o.wind = Vec2::new(0.35, 1.0);
            o.foam = 0.25;
            o.deep_color = Color::linear_rgb(0.004, 0.022, 0.03);
            o.scatter_color = Color::linear_rgb(0.05, 0.4, 0.38);
            o.scatter = 0.7;
            (o, Sky::moonlit())
        }
        Preset::Golden => {
            let mut o = Ocean::new(OceanWaves::Calm);
            o.wind = Vec2::new(0.2, 1.0);
            (o, Sky::golden())
        }
        Preset::Night => {
            let mut o = Ocean::new(OceanWaves::Storm);
            o.height = 0.6;
            o.wind = Vec2::new(0.45, 1.0);
            o.deep_color = Color::linear_rgb(0.008, 0.022, 0.036);
            o.scatter_color = Color::linear_rgb(0.06, 0.2, 0.26);
            let mut s = Sky::moonlit();
            s.clouds = 0.85;
            s.stars = 0.0;
            s.disc = 0.0;
            s.haze = 1.0 / 700.0;
            (o, s)
        }
        Preset::Harbour => {
            let mut o = Ocean::new(OceanWaves::Harbour);
            o.wind = Vec2::new(0.6, 1.0);
            o.deep_color = Color::linear_rgb(0.004, 0.02, 0.028);
            (o, Sky::moonlit())
        }
    };
    let light_color = match scene.preset {
        Preset::Storm => Color::linear_rgb(1.0, 0.78, 0.5),
        Preset::Moon => Color::linear_rgb(0.78, 0.9, 1.0),
        Preset::Golden => Color::linear_rgb(1.0, 0.72, 0.45),
        Preset::Night | Preset::Harbour => Color::linear_rgb(0.6, 0.8, 1.0),
    };
    // haze for ordinary meshes (DistanceFog) ≈ the sea's horizon colour
    let haze = sky.horizon.mix(&sky.glow, 0.25);
    commands.insert_resource(Atmosphere {
        sky: sky.horizon,
        ambient: sky.zenith.mix(&sky.horizon, 0.5),
        ambient_brightness: 400.0,
        fog_color: haze,
        fog_density: sky.haze,
        volumetric_density: 0.0,
        ..default()
    });
    // `?sea=0` / `?sky=0` drop the ocean / the sky (cost A/B)
    if cfg.get("sea").as_deref() != Some("0") {
        commands.spawn((ocean, Transform::from_xyz(0.0, 0.0, 0.0)));
    }
    if cfg.get("sky").as_deref() != Some("0") {
        commands.spawn(sky);
    }
    commands.spawn((
        DirectionalLight { illuminance: scene.lux, color: light_color, shadow_maps_enabled: false, ..default() },
        Transform::default().looking_to(-scene.light, Vec3::Y),
    ));
    if scene.preset == Preset::Night {
        spawn_tug(&mut commands, &mut meshes, &mut mats, Vec3::ZERO);
        spawn_lighthouse(&mut commands, &mut meshes, &mut mats, Vec3::new(-60.0, 0.0, -150.0));
    }
    if scene.preset == Preset::Harbour {
        spawn_tug(&mut commands, &mut meshes, &mut mats, Vec3::new(-6.0, 0.0, -9.0));
        spawn_quay(&mut commands, &mut meshes, &mut mats);
    }
    if matches!(scene.preset, Preset::Moon | Preset::Golden) {
        // a sailing ship, dark against the moon / sun path, riding the swell
        let at = if scene.preset == Preset::Moon { Vec3::new(-34.0, 0.0, -250.0) } else { Vec3::new(40.0, 0.0, -300.0) };
        spawn_ship(&mut commands, &mut meshes, &mut mats, at, 0.5);
    }
    let mut w = Walker::default();
    w.flashlight = false;
    w.fov_deg = match scene.preset {
        Preset::Storm => 42.0,
        _ => 48.0,
    };
    w.eye_height = 0.0;
    commands.spawn((w, Transform::from_xyz(0.0, 8.0, 40.0)));
}

/// Painterly camera: HDR, bloom on the sun/moon and glowing crests, exposure so that a white surface lit by the
/// sun/moon is ~1.0 before tone mapping.
fn camera_look(mut commands: Commands, cams: Query<Entity, Added<WalkerCamera>>, scene: Res<Scene>, cfg: Res<RunConfig>) {
    for e in &cams {
        let ev100 = (scene.lux / (std::f32::consts::PI * 1.2 * 1.0)).log2();
        let bloom = match scene.preset {
            Preset::Night | Preset::Harbour => Bloom { intensity: 0.12, ..Bloom::NATURAL },
            Preset::Moon => Bloom { intensity: 0.22, ..Bloom::NATURAL },
            _ => Bloom { intensity: 0.28, ..Bloom::NATURAL },
        };
        // `?tm=tony|aces|agx|blender` (look A/B), `?ev=` exposure offset (stops)
        let tm = match cfg.get("tm").as_deref() {
            Some("tony") => Tonemapping::TonyMcMapface,
            Some("agx") => Tonemapping::AgX,
            Some("blender") => Tonemapping::BlenderFilmic,
            _ => Tonemapping::AcesFitted,
        };
        let ev = cfg.get("ev").and_then(|v| v.parse::<f32>().ok()).unwrap_or(if scene.preset == Preset::Golden { 0.8 } else { 0.0 });
        commands.entity(e).insert((Hdr, bloom, tm, Exposure { ev100: ev100 + ev }));
    }
}

/// Slow camera path (when no pose is pinned and no `we run` tour): drifts, sways and rides the waves.
#[allow(clippy::type_complexity)]
fn fly(
    time: Res<Time>,
    cfg: Res<RunConfig>,
    scene: Res<Scene>,
    mut ride: ResMut<Ride>,
    oceans: Query<(&Ocean, &GlobalTransform)>,
    mut walkers: Query<(&mut Walker, &mut Transform)>,
) {
    if cfg.pose.is_some() || cfg.tour {
        return;
    }
    let Some((ocean, ogt)) = oceans.iter().next() else { return };
    let t = time.elapsed_secs();
    let level = ogt.translation().y;
    // (x, z, base height above level, clearance above the local crest, yaw, pitch)
    let (x, z, base, clear, yaw, pitch) = match scene.preset {
        Preset::Storm => (
            6.0 * (t * 0.05).sin(),
            40.0 - 1.6 * t,
            3.5,
            1.8,
            -0.10 + 0.16 * (t * 0.07).sin(),
            0.035 + 0.02 * (t * 0.16).sin(),
        ),
        Preset::Moon => (-10.0 + 1.0 * t, 30.0 - 0.8 * t, 6.0, 2.5, 0.12 - 0.012 * t, 0.06 + 0.01 * (t * 0.2).sin()),
        Preset::Golden => (0.0, 30.0 - 1.2 * t, 4.5, 2.0, 0.1 * (t * 0.1).sin(), 0.04),
        // beside the tug, which steams along −z
        Preset::Night => (15.0, 24.0 - TUG_SPEED * t, 6.0, 2.5, 0.42 + 0.05 * (t * 0.2).sin(), -0.13),
        Preset::Harbour => (1.5 * (t * 0.1).sin(), 13.0, 2.6, 1.5, 0.04 * (t * 0.13).sin(), -0.13),
    };
    // the crest under the camera and a little ahead of it (near plane)
    let fwd = Vec2::new(-yaw.sin(), -yaw.cos());
    let h = ocean.height_at(x, z, t).max(ocean.height_at(x + fwd.x * 4.0, z + fwd.y * 4.0, t));
    let want = level + (h + clear).max(base);
    let dt = time.delta_secs().clamp(0.0, 0.1);
    let y = match ride.y {
        // rise quickly over a crest, sink slowly into a trough (a boat on a swell)
        Some(y) => {
            let k = if want > y { 3.5 } else { 0.9 };
            y + (want - y) * (1.0 - (-k * dt).exp())
        }
        None => want,
    };
    ride.y = Some(y.max(level + h + 0.8));
    for (mut w, mut tr) in &mut walkers {
        w.yaw = yaw;
        w.pitch = pitch;
        tr.translation = Vec3::new(x, ride.y.unwrap(), z);
    }
}

fn report(mut r: ResMut<SceneReport>, scene: Res<Scene>, mut done: Local<bool>) {
    if !*done {
        *done = true;
        r.set("preset", scene.preset.name());
    }
}

/// Speed of the tug, m/s.
const TUG_SPEED: f32 = 4.0;

fn spawn_ship(commands: &mut Commands, meshes: &mut Assets<Mesh>, mats: &mut Assets<StandardMaterial>, at: Vec3, heading: f32) {
    let dark = mats.add(StandardMaterial { base_color: Color::srgb(0.035, 0.03, 0.03), perceptual_roughness: 0.9, ..default() });
    let sail = mats.add(StandardMaterial { base_color: Color::srgb(0.32, 0.3, 0.27), perceptual_roughness: 1.0, double_sided: true, cull_mode: None, ..default() });
    let ship = commands
        .spawn((Floats { draft: 1.2, ..Floats::new(26.0, 6.0) }, Transform::from_translation(at).with_rotation(Quat::from_rotation_y(heading)), Visibility::default()))
        .id();
    let hull = meshes.add(Cuboid::new(6.0, 3.2, 24.0));
    let bow = meshes.add(Cone { radius: 3.0, height: 6.0 });
    let mast = meshes.add(Cylinder::new(0.22, 1.0));
    let yard = meshes.add(Cylinder::new(0.1, 1.0));
    let canvas = meshes.add(Cuboid::new(1.0, 1.0, 0.08));
    let mut child = |m: &Handle<Mesh>, mat: &Handle<StandardMaterial>, t: Transform| {
        commands.spawn((Mesh3d(m.clone()), MeshMaterial3d(mat.clone()), t, NotShadowCaster, ChildOf(ship)));
    };
    child(&hull, &dark, Transform::from_xyz(0.0, 0.9, 0.0));
    child(&bow, &dark, Transform::from_xyz(0.0, 0.9, -14.5).with_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)).with_scale(Vec3::new(1.0, 1.0, 0.55)));
    child(&hull, &dark, Transform::from_xyz(0.0, 2.9, 9.0).with_scale(Vec3::new(0.95, 0.5, 0.25)));
    // three masts with square sails (a little billowed: scaled cuboids), bowsprit
    for (z, h, w) in [(-7.0f32, 22.0f32, 11.0f32), (1.0, 26.0, 13.0), (8.5, 19.0, 9.5)] {
        child(&mast, &dark, Transform::from_xyz(0.0, h * 0.5, z).with_scale(Vec3::new(1.0, h, 1.0)));
        for (k, y) in [0.42f32, 0.66, 0.86].iter().enumerate() {
            let sw = w * (1.0 - 0.18 * k as f32);
            let sh = h * 0.2;
            child(&canvas, &sail, Transform::from_xyz(0.0, h * y, z + 0.3).with_scale(Vec3::new(sw, sh, 1.0)).with_rotation(Quat::from_rotation_y(0.25)));
            child(&yard, &dark, Transform::from_xyz(0.0, h * y + sh * 0.5, z).with_rotation(Quat::from_rotation_z(std::f32::consts::FRAC_PI_2) * Quat::from_rotation_x(0.0)).with_scale(Vec3::new(1.0, sw * 1.05, 1.0)));
        }
    }
    child(&yard, &dark, Transform::from_xyz(0.0, 4.0, -18.0).with_rotation(Quat::from_rotation_x(1.2)).with_scale(Vec3::new(1.5, 11.0, 1.5)));
}

/// Steams forward (the engine's `Floats` does the rest).
#[derive(Component)]
struct Steams;

fn steam(time: Res<Time>, cfg: Res<RunConfig>, scene: Res<Scene>, mut tugs: Query<&mut Transform, With<Steams>>) {
    if scene.preset == Preset::Night && cfg.pose.is_none() && !cfg.tour {
        for mut t in &mut tugs {
            t.translation.z = -TUG_SPEED * time.elapsed_secs();
        }
    }
}

/// Lightning: two short flashes every seven seconds or so.
fn lightning(time: Res<Time>, scene: Res<Scene>, mut lights: Query<&mut DirectionalLight>) {
    if scene.preset != Preset::Night {
        return;
    }
    let t = (time.elapsed_secs() + 3.2) % 7.0;
    let flash = |at: f32| if t > at { (-(t - at) * 11.0).exp() } else { 0.0 };
    let lux = scene.lux * (1.0 + 9.0 * flash(6.0).max(0.6 * flash(6.25)));
    for mut l in &mut lights {
        if (l.illuminance - lux).abs() > 0.5 {
            l.illuminance = lux;
        }
    }
}

fn spawn_tug(commands: &mut Commands, meshes: &mut Assets<Mesh>, mats: &mut Assets<StandardMaterial>, at: Vec3) {
    let mut paint = |r: f32, g: f32, b: f32, glow: f32| {
        mats.add(StandardMaterial { base_color: Color::srgb(r, g, b), emissive: LinearRgba::rgb(1.0, 0.6, 0.25) * glow, perceptual_roughness: 0.6, ..default() })
    };
    let (red, white, dark, window) = (paint(0.5, 0.08, 0.05, 0.0), paint(0.75, 0.74, 0.7, 0.0), paint(0.06, 0.06, 0.07, 0.0), paint(0.9, 0.7, 0.4, 60.0));
    let block = meshes.add(Cuboid::new(1.0, 1.0, 1.0));
    let pipe = meshes.add(Cylinder::new(0.5, 1.0));
    let tug = commands.spawn((Steams, Floats { draft: 0.2, ..Floats::new(9.0, 3.4) }, Transform::from_translation(at), Visibility::default())).id();
    let mut part = |m: &Handle<Mesh>, mat: &Handle<StandardMaterial>, p: [f32; 3], size: [f32; 3], turn: Quat| {
        commands.spawn((Mesh3d(m.clone()), MeshMaterial3d(mat.clone()), Transform::from_translation(p.into()).with_scale(size.into()).with_rotation(turn), ChildOf(tug)));
    };
    let q = Quat::IDENTITY;
    part(&block, &dark, [0.0, 0.0, 0.6], [3.2, 1.2, 7.4], q);
    part(&block, &red, [0.0, 0.85, 0.6], [3.4, 0.6, 7.6], q);
    // a square turned on its corner makes the bow
    part(&block, &dark, [0.0, 0.0, -3.0], [2.3, 1.2, 2.3], Quat::from_rotation_y(std::f32::consts::FRAC_PI_4));
    part(&block, &red, [0.0, 0.95, -3.0], [2.42, 0.8, 2.42], Quat::from_rotation_y(std::f32::consts::FRAC_PI_4));
    part(&block, &white, [0.0, 1.9, 0.4], [2.2, 1.7, 2.8], q);
    part(&block, &white, [0.0, 3.3, -0.1], [1.8, 1.2, 1.6], q);
    part(&block, &window, [0.0, 3.4, -0.1], [1.84, 0.5, 1.3], q);
    part(&block, &window, [0.0, 3.4, -0.1], [1.5, 0.5, 1.64], q);
    part(&pipe, &red, [0.0, 3.2, 1.3], [0.7, 1.8, 0.7], q);
    part(&pipe, &dark, [0.0, 5.0, 0.2], [0.1, 2.4, 0.1], q);
    commands.spawn((
        SpotLight { intensity: 900_000.0, color: Color::linear_rgb(1.0, 0.8, 0.5), range: 90.0, inner_angle: 0.12, outer_angle: 0.3, shadow_maps_enabled: false, ..default() },
        Transform::from_xyz(0.0, 4.3, -1.0).looking_to(Vec3::new(0.12, -0.2, -1.0), Vec3::Y),
        ChildOf(tug),
    ));
    commands.spawn((
        PointLight { intensity: 14_000.0, color: Color::linear_rgb(1.0, 0.6, 0.28), range: 26.0, shadow_maps_enabled: false, ..default() },
        Transform::from_xyz(0.0, 5.6, 1.9),
        ChildOf(tug),
    ));
}

fn spawn_lighthouse(commands: &mut Commands, meshes: &mut Assets<Mesh>, mats: &mut Assets<StandardMaterial>, at: Vec3) {
    let stone = mats.add(StandardMaterial { base_color: Color::srgb(0.3, 0.29, 0.28), perceptual_roughness: 0.95, ..default() });
    let lamp = mats.add(StandardMaterial { base_color: Color::WHITE, emissive: LinearRgba::rgb(1.0, 0.75, 0.4) * 4000.0, ..default() });
    let tower = meshes.add(Cylinder::new(2.6, 26.0));
    commands.spawn((Mesh3d(tower), MeshMaterial3d(stone.clone()), Transform::from_translation(at + Vec3::Y * 15.0)));
    commands.spawn((Mesh3d(meshes.add(Sphere::new(12.0))), MeshMaterial3d(stone), Transform::from_translation(at - Vec3::Y * 6.0).with_scale(Vec3::new(1.4, 1.0, 1.1))));
    commands.spawn((Mesh3d(meshes.add(Sphere::new(1.6))), MeshMaterial3d(lamp), Transform::from_translation(at + Vec3::Y * 29.5)));
    commands.spawn((
        PointLight { intensity: 30_000_000.0, color: Color::linear_rgb(1.0, 0.75, 0.42), range: 260.0, shadow_maps_enabled: false, ..default() },
        Transform::from_translation(at + Vec3::Y * 29.5),
    ));
}

fn spawn_quay(commands: &mut Commands, meshes: &mut Assets<Mesh>, mats: &mut Assets<StandardMaterial>) {
    let stone = mats.add(StandardMaterial { base_color: Color::srgb(0.25, 0.24, 0.23), perceptual_roughness: 0.95, ..default() });
    let bulb = mats.add(StandardMaterial { base_color: Color::WHITE, emissive: LinearRgba::rgb(1.0, 0.6, 0.25) * 300.0, ..default() });
    let (wall, post, ball) = (meshes.add(Cuboid::new(60.0, 4.0, 6.0)), meshes.add(Cylinder::new(0.09, 4.0)), meshes.add(Sphere::new(0.22)));
    commands.spawn((Mesh3d(wall), MeshMaterial3d(stone.clone()), Transform::from_xyz(0.0, -0.9, -17.0)));
    for x in [-11.0f32, 0.5, 11.0] {
        commands.spawn((Mesh3d(post.clone()), MeshMaterial3d(stone.clone()), Transform::from_xyz(x, 3.1, -14.6)));
        commands.spawn((Mesh3d(ball.clone()), MeshMaterial3d(bulb.clone()), Transform::from_xyz(x, 5.2, -14.6)));
        commands.spawn((
            PointLight { intensity: 60_000.0, color: Color::linear_rgb(1.0, 0.66, 0.34), range: 40.0, shadow_maps_enabled: false, ..default() },
            Transform::from_xyz(x, 5.2, -14.3),
        ));
    }
}
