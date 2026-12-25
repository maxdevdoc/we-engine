//! First-person walker: desktop WASD + mouse look (pointer lock on click), Shift run, F flashlight;
//! touch: left-half virtual stick, right-half drag look, on-screen flashlight button (drawn by the page bridge).
//! Stays on the [`Heightfield`] and on solid bodies (floors, stairs, bridges: footing.rs), inside the [`WalkArea`],
//! and outside every [`Collider`].

use crate::config::RunConfig;
use crate::footing::{Footing, Frame, Solids, Wish};
use crate::web;
use crate::world::Collider;
use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::light::VolumetricLight;
use bevy::prelude::*;
use bevy::render::view::Msaa;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use we_quality::plugin::{GovernedCamera, ScaledCamera};

/// The player. Spawn one: `commands.spawn(Walker::at(0.0, 0.0))`. The facade adds the camera
/// ([`WalkerCamera`]) and, if `flashlight`, a [`Flashlight`] as children.
#[derive(Component, Clone, Debug)]
#[require(Transform, Visibility, Footing)]
pub struct Walker {
    /// Walk speed, m/s (Shift = `run_speed`).
    pub speed: f32,
    pub run_speed: f32,
    /// Camera height above the ground, m.
    pub eye_height: f32,
    /// Body radius against [`Collider`]s, m.
    pub radius: f32,
    /// Heading (radians, 0 = looking toward -Z) and pitch (radians, + = up).
    pub yaw: f32,
    pub pitch: f32,
    /// Mouse/touch look sensitivity (radians per pixel).
    pub look_sensitivity: f32,
    /// Spawn a flashlight on the camera.
    pub flashlight: bool,
    /// Vertical field of view, degrees.
    pub fov_deg: f32,
    /// Highest step taken without a jump, m (stairs, kerbs).
    pub step_height: f32,
    /// Jump apex, m; 0 (default) = no jump. With [`crate::ThirdPerson`] its own `jump_height` counts.
    pub jump_height: f32,
}

impl Default for Walker {
    fn default() -> Self {
        Walker { speed: 2.2, run_speed: 5.0, eye_height: 1.65, radius: 0.35, yaw: 0.0, pitch: 0.0, look_sensitivity: 0.0022, flashlight: true, fov_deg: 65.0, step_height: 0.35, jump_height: 0.0 }
    }
}

impl Walker {
    /// Walker standing at (x, z) on the ground (height comes from the [`Heightfield`]).
    pub fn at(x: f32, z: f32) -> (Walker, Transform) {
        (Walker::default(), Transform::from_xyz(x, 0.0, z))
    }
    /// Walker at (x, z) facing `toward` (x, z).
    pub fn looking(x: f32, z: f32, toward: Vec2) -> (Walker, Transform) {
        let d = toward - Vec2::new(x, z);
        (Walker { yaw: f32::atan2(-d.x, -d.y), ..default() }, Transform::from_xyz(x, 0.0, z))
    }
}

/// The walker's camera (child of the [`Walker`]). Query it to add post effects or change projection.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct WalkerCamera;

/// Hand-held spot light with a shadow map and a volumetric beam. F / touch button toggles `on`.
#[derive(Component, Clone, Debug)]
pub struct Flashlight {
    pub on: bool,
    /// Candela-ish intensity (Bevy lumens for spot lights).
    pub intensity: f32,
    pub range: f32,
    /// Cone half-angle, radians.
    pub angle: f32,
    pub color: Color,
}

impl Default for Flashlight {
    fn default() -> Self {
        Flashlight { on: true, intensity: 4_000_000.0, range: 40.0, angle: 0.42, color: Color::srgb(1.0, 0.93, 0.82) }
    }
}

/// Player input this frame (read it for gameplay). Filled from keyboard/mouse and the touch UI.
#[derive(Resource, Clone, Debug, Default)]
pub struct WalkInput {
    /// Move vector: x = strafe right, y = forward, length ≤ 1.
    pub movement: Vec2,
    /// Look delta in pixels.
    pub look: Vec2,
    pub run: bool,
    /// Flashlight toggle pressed this frame.
    pub toggle_flashlight: bool,
    /// Touch controls are in use.
    pub touch: bool,
    /// Jump pressed this frame (Space / the touch jump button; used by [`crate::ThirdPerson`]).
    pub jump: bool,
    /// Attack pressed this frame: left mouse button, J, or the touch ATK button ([`crate::ThirdPerson::action_buttons`]).
    /// The engine does nothing with it: it is yours (`c.play_once("Sword_Attack")`).
    pub attack: bool,
    /// Block held: right mouse button, K, or the touch BLK button. Yours as well.
    pub block: bool,
}

/// Frames a new [`WalkerCamera`] has existed without rendering (see [`start_walker_camera`]).
#[derive(Component)]
pub(crate) struct CameraWarmup(u8);

/// The walker's camera renders from the third frame of its life. It is spawned bare (4x MSAA, no HDR, the window
/// as its target) and gets its real configuration over the next frame: MSAA, render target and upscaler from the
/// quality plugin, HDR and bloom from the atmosphere. A frame rendered before that builds pipelines no later frame
/// uses: the sky at 4x MSAA into an sRGB target was 1.7 s of cold shader compile on iPhone 11 (ADR 0027).
pub(crate) fn start_walker_camera(mut commands: Commands, mut cams: Query<(Entity, &mut Camera, &mut CameraWarmup)>) {
    for (e, mut cam, mut warm) in &mut cams {
        warm.0 += 1;
        if warm.0 > 2 {
            cam.is_active = true;
            commands.entity(e).remove::<CameraWarmup>();
        }
    }
}

pub(crate) fn spawn_walker_parts(
    mut commands: Commands,
    q: Query<(Entity, &Walker), Added<Walker>>,
    cfg: Res<RunConfig>,
    mut images: ResMut<Assets<Image>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    knobs: Option<Res<we_quality::plugin::QualityKnobs>>,
) {
    for (e, w) in &q {
        let proj = Projection::Perspective(PerspectiveProjection { fov: w.fov_deg.to_radians(), near: 0.05, far: 500.0, ..default() });
        let cam_t = Transform::from_xyz(0.0, w.eye_height, 0.0).with_rotation(Quat::from_rotation_x(w.pitch));
        let cam = commands
            .spawn((
                Camera3d::default(),
                Camera { is_active: false, ..default() },
                CameraWarmup(0),
                proj,
                cam_t,
                WalkerCamera,
                GovernedCamera,
                Msaa::Sample4,
                bevy::camera::ShadowLodOrigin,
                ChildOf(e),
            ))
            // mirrors follow this camera; it sees the mirror layer
            .insert(we_light::water::ReflectedCamera)
            .id();
        if cfg.snapshot {
            // fixed-size offscreen target: same pixels on every device / window size
            // `?knobs=` pinned: the snapshot renders at the pinned resolution scale (the CLI upsamples it to
            // the reference size bilinearly, like the upscale pass does on screen)
            // `?scale=` / `?upscale=` / pinned `up:taa`: the internal resolution + upscaler path writes the
            // full-size snapshot image (FLIP of the upscaler against a native-resolution reference)
            let upscaled = cfg.get("scale").is_some()
                || cfg.get("upscale").is_some()
                || (cfg.knobs.is_some() && knobs.as_ref().is_some_and(|k| k.upscale == we_quality::Upscale::Taa));
            let scale = match (&cfg.knobs, &knobs) {
                (Some(_), Some(k)) if !upscaled => k.resolution_scale.clamp(0.1, 1.0),
                _ => 1.0,
            };
            let size = (cfg.size.as_vec2() * scale).round().as_uvec2().max(UVec2::splat(16));
            let mut img = Image::new_target_texture(size.x, size.y, bevy::render::render_resource::TextureFormat::Rgba8UnormSrgb, None);
            img.asset_usage = bevy::asset::RenderAssetUsages::RENDER_WORLD;
            let h = images.add(img);
            commands.insert_resource(crate::snapshot::SnapTarget(h.clone()));
            if upscaled {
                commands.insert_resource(we_quality::upscale::UpscaleTarget(h.clone()));
                commands.entity(cam).insert(ScaledCamera);
            } else {
                commands.entity(cam).insert(bevy::camera::RenderTarget::from(h.clone()));
            }
            // Show the capture on the canvas (letterboxed). Besides letting a person see the pose, it makes every
            // frame present to the canvas: with nothing presented, iOS Safari stopped backing new mappedAtCreation
            // buffers a few seconds after scene-ready (getMappedRange -> 0 bytes, `RangeError: Length out of range
            // of buffer`, device lost; walker-template, every snapshot run on iPhone 11).
            let win = windows.iter().next().map(|w| Vec2::new(w.width(), w.height())).unwrap_or(Vec2::new(640.0, 360.0));
            let aspect = cfg.size.x as f32 / cfg.size.y.max(1) as f32;
            let fit = if win.x / win.y.max(1.0) > aspect { Vec2::new(win.y * aspect, win.y) } else { Vec2::new(win.x, win.x / aspect) };
            let preview = we_quality::blit::BlitPresent { image: h, src: None, dst: fit / win.max(Vec2::ONE), enabled: true };
            commands.spawn((Camera2d, Camera { order: 1001, ..default() }, bevy::core_pipeline::tonemapping::Tonemapping::None, Msaa::Off, preview));
        } else {
            commands.entity(cam).insert(ScaledCamera);
        }
        if w.jump_height > 0.0 {
            web::set_jump_ui(true);
        }
        if w.flashlight {
            let f = Flashlight::default();
            commands.spawn((
                SpotLight { intensity: f.intensity, range: f.range, color: f.color, outer_angle: f.angle, inner_angle: f.angle * 0.6, shadow_maps_enabled: true, ..default() },
                VolumetricLight,
                we_probes::ProbeIgnore, // moves with the player: not part of the cached lighting
                f,
                Transform::from_xyz(0.25, -0.25, 0.0),
                ChildOf(cam),
            ));
        }
    }
}

pub(crate) fn read_input(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    mut input: ResMut<WalkInput>,
    mut cursor: Query<&mut CursorOptions, With<PrimaryWindow>>,
    cfg: Res<RunConfig>,
    ui: Res<crate::Ui>,
) {
    if cfg.deterministic() {
        *input = WalkInput::default();
        return;
    }
    if ui.any_open() {
        // a menu is open: the presses and drags meanwhile are not the player's
        let t = web::read_input();
        *input = WalkInput { touch: t[5] > 0.0, ..default() };
        return;
    }
    let k = |c: KeyCode| keys.pressed(c) as i32 as f32;
    let mut mv = Vec2::new(k(KeyCode::KeyD) + k(KeyCode::ArrowRight) - k(KeyCode::KeyA) - k(KeyCode::ArrowLeft), k(KeyCode::KeyW) + k(KeyCode::ArrowUp) - k(KeyCode::KeyS) - k(KeyCode::ArrowDown));
    let t = web::read_input();
    let touch_mv = Vec2::new(t[0], t[1]);
    if touch_mv.length_squared() > 0.0 {
        mv = touch_mv;
    }
    let mut look = Vec2::new(t[2], t[3]);
    if cfg!(not(target_arch = "wasm32")) {
        // native: grab the cursor on click, Esc releases; raw mouse motion while grabbed
        if let Ok(mut c) = cursor.single_mut() {
            if mouse.just_pressed(MouseButton::Left) {
                c.grab_mode = CursorGrabMode::Locked;
                c.visible = false;
            }
            if keys.just_pressed(KeyCode::Escape) {
                c.grab_mode = CursorGrabMode::None;
                c.visible = true;
            }
            if c.grab_mode != CursorGrabMode::None {
                look += motion.delta;
            }
        }
    }
    *input = WalkInput {
        movement: mv.clamp_length_max(1.0),
        look,
        run: keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight) || touch_mv.length() > 0.95,
        toggle_flashlight: keys.just_pressed(KeyCode::KeyF) || t[4] > 0.0,
        touch: t[5] > 0.0,
        jump: keys.just_pressed(KeyCode::Space) || t.get(6).is_some_and(|v| *v > 0.0),
        attack: mouse.just_pressed(MouseButton::Left) || keys.just_pressed(KeyCode::KeyJ) || t.get(7).is_some_and(|v| *v > 0.0),
        block: mouse.pressed(MouseButton::Right) || keys.pressed(KeyCode::KeyK) || t.get(8).is_some_and(|v| *v > 0.0),
    };
}

/// Fall acceleration of the player and the movers, m/s² (snappier than 9.81, as games do).
pub(crate) const FALL: f32 = 18.0;
/// Frames after scene-ready before anyone walks: the solids spawned last are in the physics world by then.
const SETTLE: u32 = 3;

/// Counts the frames since scene-ready; `true` once bodies may move.
pub(crate) fn world_is_solid(ready: bool, frames: &mut u32) -> bool {
    *frames = if ready { (*frames + 1).min(SETTLE) } else { 0 };
    *frames >= SETTLE
}

/// Moves walkers from [`WalkInput`]: look, walk, climb steps, jump, fall (footing.rs).
#[allow(clippy::type_complexity)]
pub(crate) fn walk(
    time: Res<Time>,
    input: Res<WalkInput>,
    solids: Solids,
    ready: Res<crate::report::SceneReady>,
    mut walkers: Query<(&mut Walker, &mut Transform, &mut Footing, &Children, Option<&crate::ThirdPerson>)>,
    mut cams: Query<&mut Transform, (With<WalkerCamera>, Without<Walker>)>,
    tour: Res<crate::snapshot::TourState>,
    mut frames: Local<u32>,
) {
    let dt = time.delta_secs().min(0.1);
    let go = world_is_solid(ready.0, &mut frames);
    for (mut w, mut t, mut foot, children, third) in &mut walkers {
        if tour.active {
            foot.replace();
        } else {
            w.yaw -= input.look.x * w.look_sensitivity;
            w.pitch = (w.pitch - input.look.y * w.look_sensitivity).clamp(-1.45, 1.45);
            if go && dt > 0.0 {
                let speed = if input.run { w.run_speed } else { w.speed };
                let fwd = Vec2::new(-w.yaw.sin(), -w.yaw.cos());
                let right = Vec2::new(-fwd.y, fwd.x);
                let (jump_height, gravity) = third.map_or((w.jump_height, FALL), |t| (t.jump_height, t.gravity));
                let wish = Wish { delta: (right * input.movement.x + fwd * input.movement.y) * speed * dt, jump: input.jump.then_some(jump_height), gravity, dt };
                let frame = Frame { radius: w.radius, height: w.eye_height + 0.1, step: w.step_height };
                t.translation = solids.advance(t.translation, &frame, &mut foot, wish);
            } else if !go && t.translation.y == 0.0 && let Some(g) = &solids.ground {
                t.translation.y = g.height(t.translation.x, t.translation.z);
            }
        }
        t.rotation = Quat::from_rotation_y(w.yaw);
        for c in children.iter() {
            if let Ok(mut ct) = cams.get_mut(c) {
                ct.translation.y = w.eye_height + foot.eye_offset;
                ct.rotation = Quat::from_rotation_x(w.pitch);
            }
        }
    }
}

/// Pushes a circle at `p` out of every collider (two passes handle corners between neighbours).
pub(crate) fn resolve(mut p: Vec2, r: f32, colliders: &Query<(&Collider, &GlobalTransform), Without<Walker>>) -> Vec2 {
    for _ in 0..2 {
        for (c, gt) in colliders.iter() {
            p = push_out(p, r, c, gt);
        }
    }
    p
}

pub(crate) fn push_out(p: Vec2, r: f32, c: &Collider, gt: &GlobalTransform) -> Vec2 {
    let (scale, rot, pos) = gt.to_scale_rotation_translation();
    let s = scale.x.abs().max(scale.z.abs());
    let center = pos.xz();
    match *c {
        Collider::Circle(cr) => {
            let d = p - center;
            let min = cr * s + r;
            let l = d.length();
            if l < min {
                center + if l > 1e-5 { d / l } else { Vec2::X } * min
            } else {
                p
            }
        }
        Collider::Rect(half) => {
            // into the box's local XZ (yaw only)
            let fwd = rot * Vec3::X;
            let yaw = f32::atan2(-fwd.z, fwd.x);
            let (sn, cs) = yaw.sin_cos();
            let d = p - center;
            let local = Vec2::new(d.x * cs - d.y * sn, d.x * sn + d.y * cs);
            let h = half * Vec2::new(scale.x.abs(), scale.z.abs());
            let q = local.clamp(-h, h);
            let diff = local - q;
            let out = if diff.length_squared() > 1e-10 {
                let l = diff.length();
                if l >= r {
                    return p;
                }
                q + diff / l * r
            } else {
                // inside: leave through the nearest face
                let gap = h - local.abs();
                if gap.x < gap.y { Vec2::new((h.x + r) * local.x.signum(), local.y) } else { Vec2::new(local.x, (h.y + r) * local.y.signum()) }
            };
            center + Vec2::new(out.x * cs + out.y * sn, -out.x * sn + out.y * cs)
        }
    }
}

pub(crate) fn flashlight(input: Res<WalkInput>, mut q: Query<(&mut Flashlight, &mut SpotLight)>) {
    for (mut f, mut s) in &mut q {
        if input.toggle_flashlight {
            f.on = !f.on;
            web::set_flash_ui(f.on);
        }
        let want = if f.on { f.intensity } else { 0.0 };
        if s.intensity != want || s.range != f.range || s.outer_angle != f.angle {
            s.intensity = want;
            s.range = f.range;
            s.outer_angle = f.angle;
            s.inner_angle = f.angle * 0.6;
            s.color = f.color;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_out_circle_and_rect() {
        let gt = GlobalTransform::from(Transform::from_xyz(10.0, 0.0, 0.0));
        let p = push_out(Vec2::new(10.5, 0.0), 0.35, &Collider::Circle(0.5), &gt);
        assert!((p.distance(Vec2::new(10.0, 0.0)) - 0.85).abs() < 1e-4);
        let far = Vec2::new(20.0, 0.0);
        assert_eq!(push_out(far, 0.35, &Collider::Circle(0.5), &gt), far);
        // rotated 90°: half extents (2, 1) become (1, 2) in world
        let gt = GlobalTransform::from(Transform::from_xyz(0.0, 0.0, 0.0).with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2)));
        let p = push_out(Vec2::new(0.0, 1.5), 0.3, &Collider::Rect(Vec2::new(2.0, 1.0)), &gt);
        assert!((p.y - 2.3).abs() < 1e-3 && p.x.abs() < 1e-3, "{p}");
        let p = push_out(Vec2::new(1.2, 0.0), 0.3, &Collider::Rect(Vec2::new(2.0, 1.0)), &gt);
        assert!((p.x - 1.3).abs() < 1e-3, "{p}");
    }
}
