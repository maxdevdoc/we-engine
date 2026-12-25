//! Named camera poses: deterministic snapshots (`?pose=x&snapshot=1`, used by `we snapshot`), pinned views
//! (`?pose=x`), and the automated tour that `we run` measures along (poses in order).

use crate::config::RunConfig;
use crate::error::{WeError, report_fatal, report_warning};
use crate::walker::{Walker, WalkerCamera};
use crate::world::{Collider, Heightfield};
use bevy::prelude::*;
use bevy::render::render_resource::{PipelineCache, TextureFormat};
use bevy::render::renderer::RenderAdapterInfo;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::render::{Render, RenderApp};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

/// One named view. `ground`: `eye.y`/`target.y` are heights above the [`Heightfield`] (walker poses).
#[derive(Clone, Debug, PartialEq)]
pub struct Pose {
    pub name: String,
    pub eye: Vec3,
    pub target: Vec3,
    pub ground: bool,
    /// With `ground`: `eye.y` and `target.y` are world heights all the same (standing on a floor, `floor_pose`).
    pub floor: bool,
}

/// The game's named views. Insert it as a resource; `we snapshot --poses a,b` and `we run` (tour) use it.
///
/// ```ignore
/// app.insert_resource(PoseCatalog::new()
///     .ground_pose("start", [0.0, 0.0], [10.0, -20.0])      // standing at (0,0) looking toward (10,-20)
///     .pose("overview", [40.0, 30.0, 40.0], [0.0, 0.0, 0.0])); // absolute eye/target
/// ```
#[derive(Resource, Clone, Debug, Default)]
pub struct PoseCatalog(pub Vec<Pose>);

impl PoseCatalog {
    pub fn new() -> PoseCatalog {
        PoseCatalog(vec![])
    }
    /// Absolute eye and target.
    pub fn pose(mut self, name: &str, eye: [f32; 3], target: [f32; 3]) -> Self {
        self.0.push(Pose { name: name.into(), eye: Vec3::from(eye), target: Vec3::from(target), ground: false, floor: false });
        self
    }
    /// Walker standing at `at` (x, z), eye height 1.65 m, looking level toward `toward` (x, z).
    pub fn ground_pose(mut self, name: &str, at: [f32; 2], toward: [f32; 2]) -> Self {
        self.0.push(Pose { name: name.into(), eye: Vec3::new(at[0], 1.65, at[1]), target: Vec3::new(toward[0], 1.65, toward[1]), ground: true, floor: false });
        self
    }
    /// Walker standing on a floor at `feet` (x, y, z), eye height 1.65 m, looking level toward `toward` (x, z).
    pub fn floor_pose(mut self, name: &str, feet: [f32; 3], toward: [f32; 2]) -> Self {
        let y = feet[1] + 1.65;
        self.0.push(Pose { name: name.into(), eye: Vec3::new(feet[0], y, feet[2]), target: Vec3::new(toward[0], y, toward[1]), ground: true, floor: true });
        self
    }
    pub fn get(&self, name: &str) -> Option<&Pose> {
        self.0.iter().find(|p| p.name == name)
    }
    pub fn names(&self) -> Vec<String> {
        self.0.iter().map(|p| p.name.clone()).collect()
    }
    /// World eye/target (ground poses resolved on the heightfield).
    pub fn resolve(p: &Pose, g: Option<&Heightfield>) -> (Vec3, Vec3) {
        match (p.ground && !p.floor, g) {
            (true, Some(g)) => (
                p.eye + Vec3::Y * g.height(p.eye.x, p.eye.z),
                p.target + Vec3::Y * g.height(p.target.x, p.target.z).max(g.height(p.eye.x, p.eye.z)),
            ),
            _ => (p.eye, p.target),
        }
    }
}

/// Automated tour state (`we run` measurement): the walker glides through the poses.
#[derive(Resource, Default, Debug)]
pub struct TourState {
    pub active: bool,
    pub t: f32,
    /// The camera is on a free pose (`PoseCatalog::pose`, absolute eye/target) rather than standing on the ground
    /// (`ground_pose`): a [`crate::ThirdPerson`] player stays where it was and the camera leaves it.
    pub free: bool,
}

#[derive(Resource)]
pub(crate) struct SnapTarget(pub Handle<Image>);

#[derive(Resource, Clone, Default)]
pub(crate) struct PipelineStats(Arc<(AtomicU32, AtomicU32)>);

impl PipelineStats {
    /// Render pipelines still compiling (mirrored from the render world each frame).
    pub(crate) fn waiting(&self) -> u32 {
        self.0.0.load(Ordering::Relaxed)
    }
    /// Render pipelines known to the cache (queued, compiling, ready or failed).
    pub(crate) fn total(&self) -> u32 {
        self.0.1.load(Ordering::Relaxed)
    }
}

fn mirror_pipeline_stats(cache: Res<PipelineCache>, stats: Res<PipelineStats>) {
    stats.0.0.store(cache.waiting_pipelines().count() as u32, Ordering::Relaxed);
    stats.0.1.store(cache.pipelines().count() as u32, Ordering::Relaxed);
}

pub(crate) fn build(app: &mut App) {
    let stats = PipelineStats::default();
    app.insert_resource(stats.clone()).init_resource::<TourState>();
    if let Some(r) = app.get_sub_app_mut(RenderApp) {
        r.insert_resource(stats).add_systems(Render, mirror_pipeline_stats);
    }
}

/// Puts the walker exactly at a pose (yaw/pitch from the look direction).
fn place(w: &mut Walker, t: &mut Transform, eye: Vec3, target: Vec3) {
    let d = (target - eye).normalize_or(Vec3::NEG_Z);
    w.yaw = f32::atan2(-d.x, -d.z);
    w.pitch = d.y.clamp(-1.0, 1.0).asin();
    t.translation = eye - Vec3::Y * w.eye_height;
}

/// Frames after scene-ready a pinned `?pose=` may still be missing from the catalog (built late by the game)
/// before WE-0701.
const LATE_POSE_FRAMES: u32 = 30;
/// Clearance of a pose eye from collider footprints, m (camera near plane + a little: no trunk filling the view).
const POSE_CLEARANCE: f32 = 0.3;
/// Poses higher than this above the ground are not checked against colliders (vertical extrusions).
const POSE_COLLIDER_MAX_HEIGHT: f32 = 3.0;

/// Moves an eye out of every [`Collider`] footprint (unless it is high above the ground). Returns the new eye
/// and how far it moved.
pub(crate) fn clear_of_colliders(eye: Vec3, ground: Option<&Heightfield>, colliders: &Query<(&Collider, &GlobalTransform), Without<Walker>>) -> (Vec3, f32) {
    let h = ground.map_or(eye.y, |g| eye.y - g.height(eye.x, eye.z));
    if h > POSE_COLLIDER_MAX_HEIGHT || colliders.is_empty() {
        return (eye, 0.0);
    }
    let p = crate::walker::resolve(eye.xz(), POSE_CLEARANCE, colliders);
    let moved = p.distance(eye.xz());
    if moved < 1e-4 {
        return (eye, 0.0);
    }
    // keep the height above the ground (ground poses) when the footprint moved
    let y = match ground {
        Some(g) => g.height(p.x, p.y) + h,
        None => eye.y,
    };
    (Vec3::new(p.x, y, p.y), moved)
}

/// Pinned pose / tour driver.
#[allow(clippy::too_many_arguments)]
pub(crate) fn drive_pose(
    cfg: Res<RunConfig>,
    cat: Res<PoseCatalog>,
    ground: Option<Res<Heightfield>>,
    time: Res<Time>,
    mut tour: ResMut<TourState>,
    ready: Res<crate::report::SceneReady>,
    probe: Option<Res<crate::report::Probe>>,
    mut walkers: Query<(&mut Walker, &mut Transform)>,
    colliders: Query<(&Collider, &GlobalTransform), Without<Walker>>,
    mut reported: Local<bool>,
    mut ready_frames: Local<u32>,
    mut warned: Local<Vec<String>>,
) {
    if ready.0 {
        *ready_frames += 1;
    }
    // A pose inside a collider footprint is moved out; every such pose is reported once, a few frames after
    // scene-ready (colliders and late catalogs come from the game's load systems), toured or not.
    if *ready_frames == LATE_POSE_FRAMES {
        for p in &cat.0 {
            let (eye, _) = PoseCatalog::resolve(p, ground.as_deref());
            let (eye2, moved) = clear_of_colliders(eye, ground.as_deref(), &colliders);
            if moved > 0.01 && !warned.iter().any(|w| *w == p.name) {
                warned.push(p.name.clone());
                report_warning(&WeError::PoseInCollider { pose: p.name.clone(), moved_m: moved, at: [eye2.x, eye2.z] });
            }
        }
    }
    let clear = |_name: &str, eye: Vec3| -> Vec3 { clear_of_colliders(eye, ground.as_deref(), &colliders).0 };
    if let Some(name) = &cfg.pose {
        let Some(p) = cat.get(name) else {
            // Games may build their catalog once the terrain is in (poses on a found site): only an unknown pose
            // still missing a while after scene-ready is an error.
            if !*reported && *ready_frames > LATE_POSE_FRAMES {
                *reported = true;
                report_fatal(&WeError::UnknownPose { pose: name.clone(), known: cat.names() });
            }
            return;
        };
        let (eye, target) = PoseCatalog::resolve(p, ground.as_deref());
        let eye = clear(name, eye);
        for (mut w, mut t) in &mut walkers {
            place(&mut w, &mut t, eye, target);
        }
        tour.active = true; // input off
        tour.free = !p.ground;
        return;
    }
    if !cfg.tour || cat.0.is_empty() {
        tour.active = false;
        tour.free = false;
        return;
    }
    if !ready.0 {
        // Behind the loading veil: stand at the tour's first pose already, so the first frames after scene-ready
        // do not teleport the camera (new shadow-cache fills, cluster cuts, first use of textures: one 105-153 ms
        // frame right after scene-ready on iPhone 11, ADR 0021). Input stays with the player until ready.
        if let Some(p) = cat.0.first() {
            let (eye, target) = PoseCatalog::resolve(p, ground.as_deref());
            let eye = clear(&p.name, eye);
            for (mut w, mut t) in &mut walkers {
                place(&mut w, &mut t, eye, target);
            }
        }
        tour.active = false;
        tour.free = false;
        return;
    }
    tour.active = true;
    // 5 s per leg (eye and target lerp), wraps
    let leg = 5.0;
    let n = cat.0.len();
    if cfg.get("tour").as_deref() == Some("lap") {
        // one lap over the sampled frames, whatever the frame rate: every run measures the same views
        tour.t = probe.map_or(0.0, |p| p.sampled_share()) * leg * n as f32;
    } else {
        tour.t += time.delta_secs();
    }
    let i = (tour.t / leg) as usize % n;
    let f = (tour.t / leg).fract();
    let f = f * f * (3.0 - 2.0 * f);
    let (e0, t0) = PoseCatalog::resolve(&cat.0[i], ground.as_deref());
    let (e1, t1) = PoseCatalog::resolve(&cat.0[(i + 1) % n], ground.as_deref());
    let (e0, e1) = (clear(&cat.0[i].name, e0), clear(&cat.0[(i + 1) % n].name, e1));
    let (eye, target) = (e0.lerp(e1, f), t0.lerp(t1, f));
    tour.free = !(cat.0[i].ground && cat.0[(i + 1) % n].ground);
    let on_terrain = |p: &Pose| p.ground && !p.floor;
    let eye = match (&ground, on_terrain(&cat.0[i]) && on_terrain(&cat.0[(i + 1) % n])) {
        (Some(g), true) => Vec3::new(eye.x, g.height(eye.x, eye.z) + 1.65, eye.z),
        _ => eye,
    };
    // the leg between two poses may cross a trunk too (no warning: only the poses themselves are reported)
    let eye = clear_of_colliders(eye, ground.as_deref(), &colliders).0;
    for (mut w, mut t) in &mut walkers {
        place(&mut w, &mut t, eye, target);
    }
}

#[derive(Default)]
pub(crate) struct SnapState {
    frame: u32,
    stable: u32,
    last_total: u32,
    ready_frame: Option<u32>,
    requested: bool,
    /// Video: frames requested so far (native only).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    video_frames: u32,
}

const STABLE_FRAMES: u32 = 5;
const WARM_FRAMES: u32 = 12;
/// Extra frames before a snapshot with `upscale = taa` (history convergence).
const TAA_FRAMES: u32 = 64;
const MAX_WAIT_FRAMES: u32 = 3600;

/// Captures the snapshot camera once assets are in and every pipeline has compiled (stable for a few frames).
#[allow(clippy::too_many_arguments)]
pub(crate) fn drive_snapshot(
    mut commands: Commands,
    mut st: Local<SnapState>,
    stats: Res<PipelineStats>,
    target: Option<Res<SnapTarget>>,
    cfg: Res<RunConfig>,
    ready: Res<crate::report::SceneReady>,
    time: Res<Time>,
    adapter: Option<Res<RenderAdapterInfo>>,
    cams: Query<&GlobalTransform, With<WalkerCamera>>,
    clock: Option<Res<we_physics::PhysicsClock>>,
    knobs: Option<Res<we_quality::plugin::QualityKnobs>>,
    // `?knobs=` snapshots (`we report --profile`): virtual time stands still until the pipelines are ready, so
    // time-animated shading (water ripples, fog noise) is at the same phase in every knob set
    mut strategy: Option<ResMut<bevy::time::TimeUpdateStrategy>>,
    stream: Res<we_clusters_bevy::StreamStats>,
) {
    if !cfg.snapshot || st.requested {
        return;
    }
    if cfg.knobs.is_none() {
        strategy = None;
    }
    // deterministic physics: wait until the simulation reached `?simt=` (same state on every run)
    let sim_pending = clock.as_ref().is_some_and(|c| c.stop_at.is_some() && !c.settled());
    st.frame += 1;
    let (waiting, total) = (stats.0.0.load(Ordering::Relaxed), stats.0.1.load(Ordering::Relaxed));
    // streaming: the view's detail is all in (no level or texture wanted, requested or in flight) before capturing
    if ready.0 && waiting == 0 && total > 0 && total == st.last_total && stream.idle {
        st.stable += 1
    } else {
        st.stable = 0
    }
    st.last_total = total;
    if st.ready_frame.is_none() && st.stable >= STABLE_FRAMES {
        st.ready_frame = Some(st.frame);
        if let Some(t) = strategy.as_mut() {
            **t = bevy::time::TimeUpdateStrategy::ManualDuration(crate::FIXED_DT);
        }
    }
    let timed_out = st.frame >= MAX_WAIT_FRAMES;
    // temporal upscaling converges over a few dozen frames (history weight ~0.12, 8 jitter phases)
    let warm = WARM_FRAMES + if knobs.is_some_and(|k| k.upscale == we_quality::Upscale::Taa) { TAA_FRAMES } else { 0 };
    let go = (st.ready_frame.is_some_and(|r| st.frame >= r + warm) && !sim_pending) || timed_out;
    let Some(target) = target else { return };
    if !go {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(path) = cfg.video.clone() {
        let total = (cfg.video_secs * cfg.video_fps as f32).round().max(1.0) as u32;
        let i = st.video_frames;
        st.video_frames += 1;
        if i == 0 {
            info!("we: video {path}: {total} frames at {} fps, virtual time {:.2} s", cfg.video_fps, time.elapsed_secs_f64());
        }
        if i >= total {
            return;
        }
        let stills: Vec<u32> = cfg.get("stills").map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect()).unwrap_or_default();
        let still = stills.contains(&i).then(|| format!("{}.f{i:04}.png", path.trim_end_matches(".mp4")));
        let (fps, path2) = (cfg.video_fps, path.clone());
        commands.spawn(Screenshot::image(target.0.clone())).observe(move |ev: On<ScreenshotCaptured>, mut commands: Commands| {
            let img = &ev.image;
            let (w, h) = (img.width(), img.height());
            let bgra = matches!(img.texture_descriptor.format, TextureFormat::Bgra8Unorm | TextureFormat::Bgra8UnormSrgb);
            let Some(data) = img.data.as_ref().filter(|d| d.len() == (w * h * 4) as usize) else {
                report_fatal(&WeError::Snapshot { detail: format!("video frame {i}: no CPU data") });
                return;
            };
            let rgb = we_snapshot::Rgb8Image::from_rgba8(w, h, data, bgra);
            if let Some(p) = &still {
                let _ = std::fs::write(p, we_snapshot::encode_png(&rgb));
                println!("STILL {p}");
            }
            if video::push(&path2, fps, total, i, rgb) {
                commands.write_message(AppExit::Success);
            }
        });
        return;
    }
    st.requested = true;
    let cam = cams.iter().next().map(|g| g.translation()).unwrap_or_default();
    let pose = cfg.pose.clone().unwrap_or_else(|| "spawn".into());
    let meta = serde_json::json!({
        "pose": pose, "run": cfg.run, "width": cfg.size.x, "height": cfg.size.y, "frame": st.frame,
        "ready_frame": st.ready_frame, "pipelines": total, "pipelines_ready": !timed_out, "scene_ready": ready.0,
        "virtual_time_s": time.elapsed_secs_f64(), "eye": [cam.x, cam.y, cam.z],
        "sim_time_s": clock.as_ref().map(|c| c.sim_time), "sim_steps": clock.as_ref().map(|c| c.steps),
        "adapter": adapter.map(|a| format!("{} / {:?} / {}", a.name, a.backend, a.driver)).unwrap_or_default(),
        "target": if cfg!(target_arch = "wasm32") { "wasm32" } else { std::env::consts::OS },
    })
    .to_string();
    info!("we: snapshot requested {meta}");
    commands.spawn(Screenshot::image(target.0.clone())).observe(move |ev: On<ScreenshotCaptured>, mut commands: Commands, cfg: Res<RunConfig>| {
        let img = &ev.image;
        let (w, h) = (img.width(), img.height());
        let fmt = img.texture_descriptor.format;
        let bgra = matches!(fmt, TextureFormat::Bgra8Unorm | TextureFormat::Bgra8UnormSrgb);
        let Some(data) = img.data.as_ref().filter(|d| d.len() == (w * h * 4) as usize) else {
            report_fatal(&WeError::Snapshot { detail: format!("no/odd CPU data for {w}x{h} {fmt:?}") });
            return;
        };
        let png = we_snapshot::encode_png(&we_snapshot::Rgb8Image::from_rgba8(w, h, data, bgra));
        deliver(&cfg, &meta, &png);
        if cfg!(not(target_arch = "wasm32")) {
            commands.write_message(AppExit::Success);
        }
    });
}

/// Native video sink: frames arrive from screenshot readbacks (in any order), are written to ffmpeg's stdin in
/// order (raw RGB24 → H.264 yuv420p, CRF from `WE_VIDEO_CRF`, default 20).
#[cfg(not(target_arch = "wasm32"))]
mod video {
    use std::collections::BTreeMap;
    use std::io::Write;
    use std::process::{Child, Command, Stdio};
    use std::sync::Mutex;

    struct Sink {
        child: Child,
        next: u32,
        pending: BTreeMap<u32, Vec<u8>>,
    }

    static SINK: Mutex<Option<Sink>> = Mutex::new(None);

    fn ffmpeg() -> String {
        if let Ok(f) = std::env::var("WE_FFMPEG") {
            return f;
        }
        for c in ["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"] {
            if std::path::Path::new(c).exists() {
                return c.into();
            }
        }
        "ffmpeg".into()
    }

    /// Queue frame `i`; returns true once the last frame is encoded and ffmpeg exited.
    pub(super) fn push(path: &str, fps: u32, total: u32, i: u32, img: we_snapshot::Rgb8Image) -> bool {
        let mut g = SINK.lock().unwrap();
        if g.is_none() {
            if let Some(dir) = std::path::Path::new(path).parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let crf = std::env::var("WE_VIDEO_CRF").unwrap_or_else(|_| "20".into());
            let child = Command::new(ffmpeg())
                .args(["-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s"])
                .arg(format!("{}x{}", img.width, img.height))
                .args(["-r", &fps.to_string(), "-i", "-", "-c:v", "libx264", "-preset", "slow", "-crf", &crf, "-pix_fmt", "yuv420p", "-movflags", "+faststart"])
                .arg(path)
                .stdin(Stdio::piped())
                .spawn()
                .expect("we: --video needs ffmpeg (WE_FFMPEG or PATH)");
            *g = Some(Sink { child, next: 0, pending: BTreeMap::new() });
        }
        let s = g.as_mut().unwrap();
        s.pending.insert(i, img.data);
        while let Some(f) = s.pending.remove(&s.next) {
            if let Some(stdin) = s.child.stdin.as_mut() {
                let _ = stdin.write_all(&f);
            }
            s.next += 1;
            if s.next % 60 == 0 {
                println!("VIDEO {path} {}/{total}", s.next);
            }
        }
        if s.next >= total {
            drop(s.child.stdin.take());
            let ok = s.child.wait().map(|st| st.success()).unwrap_or(false);
            println!("VIDEO {path} done ({total} frames, ffmpeg ok: {ok})");
            *g = None;
            return true;
        }
        false
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn deliver(cfg: &RunConfig, meta: &str, png: &[u8]) {
    let out = cfg.out.clone().unwrap_or_else(|| format!("{}.png", cfg.pose.as_deref().unwrap_or("snapshot")));
    if let Some(dir) = std::path::Path::new(&out).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&out, png).and_then(|_| std::fs::write(format!("{out}.json"), meta)) {
        report_fatal(&WeError::Snapshot { detail: format!("write {out}: {e}") });
        return;
    }
    println!("SNAPSHOT {out} {} bytes {meta}", png.len());
}

#[cfg(target_arch = "wasm32")]
fn deliver(cfg: &RunConfig, meta: &str, png: &[u8]) {
    crate::web::post_snapshot(cfg.pose.as_deref().unwrap_or("spawn"), cfg.run.as_deref().unwrap_or("0"), meta, png);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_and_place() {
        let c = PoseCatalog::new().pose("a", [0.0, 5.0, 10.0], [0.0, 5.0, 0.0]).ground_pose("b", [1.0, 2.0], [1.0, -8.0]);
        assert_eq!(c.names(), vec!["a", "b"]);
        let g = Heightfield::flat(3.0, 100.0);
        let (e, t) = PoseCatalog::resolve(c.get("b").unwrap(), Some(&g));
        assert!((e.y - 4.65).abs() < 1e-4 && (t.y - 4.65).abs() < 1e-4);
        let mut w = Walker::default();
        let mut tr = Transform::default();
        place(&mut w, &mut tr, Vec3::new(0.0, 5.0, 10.0), Vec3::new(0.0, 5.0, 0.0));
        assert!(w.yaw.abs() < 1e-5 && w.pitch.abs() < 1e-5);
        assert!((tr.translation.y - (5.0 - w.eye_height)).abs() < 1e-5);
    }
}
