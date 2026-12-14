//! Deterministic snapshots (copied from spikes/night-light; poses live in `scene.rs`). Extra: [`SnapGate`] —
//! the capture also waits until the app opens the gate (here: the probe cache has converged).
//!
//! * Named camera poses (see `scene::POSES`).
//! * Fixed virtual time: `TimeUpdateStrategy::ManualDuration(1/60 s)` — no wall clock.
//! * The frame is rendered by a dedicated camera into an offscreen `Rgba8UnormSrgb` image of a
//!   fixed size (default 640×360), so the result does not depend on window/canvas size or DPR.
//! * Capture happens once the render world reports no pipelines waiting to compile
//!   (stable for a few frames), plus `warm` more frames.
//! * Native: PNG + JSON sidecar written to disk, process exits. Web: PNG POSTed to
//!   `/snapshot?pose=..&run=..` on the serving origin.

use bevy::camera::RenderTarget;
use bevy::prelude::*;
use bevy::render::render_resource::{PipelineCache, TextureFormat};
use bevy::render::renderer::RenderAdapterInfo;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::render::{Render, RenderApp};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// Fixed virtual frame step used whenever a pose is pinned.
pub const FIXED_DT: Duration = Duration::from_nanos(16_666_667);

/// Snapshot configuration (CLI on native, URL query on web).
#[derive(Resource, Clone, Debug)]
pub struct SnapCfg {
    /// Pinned camera pose; `None` = the old orbiting camera (benchmark mode).
    pub pose: Option<String>,
    /// Take a snapshot and (native) exit.
    pub snapshot: bool,
    /// Native: output PNG path.
    pub out: String,
    pub size: (u32, u32),
    /// Frames to wait after pipelines are ready.
    pub warm: u32,
    /// Run id (web: forwarded to the server).
    pub run: String,
    /// Native: run without a window.
    pub headless: bool,
}

impl Default for SnapCfg {
    fn default() -> Self {
        Self { pose: None, snapshot: false, out: "snapshot.png".into(), size: (640, 360), warm: 10, run: "0".into(), headless: false }
    }
}

impl SnapCfg {
    /// Returns false for keys that are not snapshot options (the caller handles them).
    pub fn set(&mut self, k: &str, v: &str) -> bool {
        match k {
            "pose" => self.pose = Some(v.to_string()),
            "snapshot" => self.snapshot = v != "0",
            "out" => {
                self.out = v.to_string();
                self.snapshot = true;
            }
            "w" => self.size.0 = v.parse().unwrap_or(self.size.0),
            "h" => self.size.1 = v.parse().unwrap_or(self.size.1),
            "size" => {
                if let Some((w, h)) = v.split_once('x') {
                    self.size = (w.parse().unwrap_or(self.size.0), h.parse().unwrap_or(self.size.1));
                }
            }
            "warm" => self.warm = v.parse().unwrap_or(self.warm),
            "run" => self.run = v.to_string(),
            "windowed" => self.headless = false,
            _ => return false,
        }
        true
    }

    #[allow(dead_code)]
    /// `--pose cabin --out a.png --size 640x360 --warm 10 [--windowed]`
    pub fn from_args(args: impl Iterator<Item = String>) -> Self {
        let mut c = Self::default();
        let a: Vec<String> = args.collect();
        let mut i = 0;
        while i < a.len() {
            let k = a[i].trim_start_matches("--");
            if k == "windowed" || k == "snapshot" {
                c.set(k, "1");
            } else if let Some(v) = a.get(i + 1) {
                c.set(k, v);
                i += 1;
            }
            i += 1;
        }
        c.headless = c.snapshot && !a.iter().any(|x| x == "--windowed");
        c
    }

    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    /// `?pose=cabin&snapshot=1&run=abc&w=640&h=360&warm=10[&then=forest,start]`
    pub fn from_query(q: &str) -> Self {
        let mut c = Self::default();
        for kv in q.trim_start_matches('?').split('&').filter(|s| !s.is_empty()) {
            let (k, v) = kv.split_once('=').unwrap_or((kv, "1"));
            if k == "out" || k == "then" { continue; }
            c.set(k, v);
        }
        c
    }

    pub fn deterministic(&self) -> bool {
        self.pose.is_some() || self.snapshot
    }
}

/// Pipeline-cache state mirrored from the render world: (waiting, total).
#[derive(Resource, Clone, Default)]
struct PipelineStats(Arc<(AtomicU32, AtomicU32)>);

fn mirror_pipeline_stats(cache: Res<PipelineCache>, stats: Res<PipelineStats>) {
    stats.0.0.store(cache.waiting_pipelines().count() as u32, Ordering::Relaxed);
    stats.0.1.store(cache.pipelines().count() as u32, Ordering::Relaxed);
}

#[derive(Resource)]
struct SnapTarget(Handle<Image>);

/// The capture waits while this is `false` (set by the app every frame; default open).
#[derive(Resource)]
pub struct SnapGate(pub bool);

impl Default for SnapGate {
    fn default() -> Self {
        SnapGate(true)
    }
}

#[derive(Resource, Default)]
struct SnapState {
    frame: u32,
    stable: u32,
    last_total: u32,
    ready_frame: Option<u32>,
    requested: bool,
}

/// Marks the camera rig (cameras + flashlight) moved by the pose / orbit.
#[derive(Component)]
pub struct Rig;

const STABLE_FRAMES: u32 = 5;
const MAX_WAIT_FRAMES: u32 = 1800;

pub struct SnapPlugin(pub SnapCfg);

impl Plugin for SnapPlugin {
    fn build(&self, app: &mut App) {
        let cfg = self.0.clone();
        app.insert_resource(cfg.clone());
        if cfg.deterministic() {
            app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(FIXED_DT));
        }
        if !cfg.snapshot {
            return;
        }
        let stats = PipelineStats::default();
        app.insert_resource(stats.clone()).init_resource::<SnapState>().init_resource::<SnapGate>().add_systems(Update, drive_snapshot);
        app.sub_app_mut(RenderApp).insert_resource(stats).add_systems(Render, mirror_pipeline_stats);
    }
}

/// Spawn the offscreen snapshot camera as a child of the rig (`extra` must contain `Camera3d`).
pub fn spawn_snapshot_camera(commands: &mut Commands, images: &mut Assets<Image>, cfg: &SnapCfg, rig: Entity, extra: impl Bundle) {
    let mut img = Image::new_target_texture(cfg.size.0, cfg.size.1, TextureFormat::Rgba8UnormSrgb, None);
    img.asset_usage = bevy::asset::RenderAssetUsages::RENDER_WORLD;
    let handle = images.add(img);
    commands.insert_resource(SnapTarget(handle.clone()));
    // ShadowLodOrigin: headless has no window camera, so pin the LOD origin to this camera
    // to make native-headless and web (window + snapshot camera) pick the same origin.
    commands.entity(rig).with_child((Camera { order: 1, ..default() }, RenderTarget::from(handle), extra, bevy::camera::ShadowLodOrigin));
}

fn drive_snapshot(
    mut commands: Commands,
    mut st: ResMut<SnapState>,
    stats: Res<PipelineStats>,
    target: Option<Res<SnapTarget>>,
    cfg: Res<SnapCfg>,
    time: Res<Time>,
    adapter: Option<Res<RenderAdapterInfo>>,
    gate: Res<SnapGate>,
) {
    st.frame += 1;
    if st.requested {
        return;
    }
    let (waiting, total) = (stats.0.0.load(Ordering::Relaxed), stats.0.1.load(Ordering::Relaxed));
    if waiting == 0 && total > 0 && total == st.last_total { st.stable += 1 } else { st.stable = 0 }
    st.last_total = total;
    if st.ready_frame.is_none() && st.stable >= STABLE_FRAMES && gate.0 {
        st.ready_frame = Some(st.frame);
    }
    let timed_out = st.frame >= MAX_WAIT_FRAMES;
    let go = st.ready_frame.is_some_and(|r| st.frame >= r + cfg.warm) || timed_out;
    let Some(target) = target else { return };
    if !go {
        return;
    }
    st.requested = true;
    let meta = format!(
        "{{\"pose\":\"{}\",\"run\":\"{}\",\"width\":{},\"height\":{},\"frame\":{},\"ready_frame\":{},\"pipelines\":{},\"pipelines_ready\":{},\"virtual_time_s\":{:.6},\"adapter\":{:?},\"target\":\"{}\"}}",
        cfg.pose.as_deref().unwrap_or("orbit"),
        cfg.run,
        cfg.size.0,
        cfg.size.1,
        st.frame,
        st.ready_frame.map(|v| v as i64).unwrap_or(-1),
        total,
        !timed_out,
        time.elapsed_secs_f64(),
        adapter.map(|a| format!("{} / {:?} / {}", a.name, a.backend, a.driver)).unwrap_or_default(),
        if cfg!(target_arch = "wasm32") { "wasm32" } else { std::env::consts::OS },
    );
    info!("snapshot requested: {meta}");
    commands.spawn(Screenshot::image(target.0.clone())).observe(move |ev: On<ScreenshotCaptured>, mut commands: Commands, cfg: Res<SnapCfg>| {
        let img = &ev.image;
        let (w, h) = (img.width(), img.height());
        let fmt = img.texture_descriptor.format;
        let bgra = matches!(fmt, TextureFormat::Bgra8Unorm | TextureFormat::Bgra8UnormSrgb);
        let Some(data) = img.data.as_ref() else {
            error!("WE-0102 screenshot has no CPU data");
            return;
        };
        if data.len() != (w * h * 4) as usize {
            error!("WE-0103 unexpected screenshot format {fmt:?} ({} bytes for {w}x{h})", data.len());
            return;
        }
        let rgb = we_snapshot::Rgb8Image::from_rgba8(w, h, data, bgra);
        let png = we_snapshot::encode_png(&rgb);
        deliver(&cfg, &meta, &png);
        #[cfg(not(target_arch = "wasm32"))]
        commands.write_message(AppExit::Success);
        #[cfg(target_arch = "wasm32")]
        let _ = &mut commands;
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn deliver(cfg: &SnapCfg, meta: &str, png: &[u8]) {
    if let Some(dir) = std::path::Path::new(&cfg.out).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(&cfg.out, png).expect("write snapshot png");
    std::fs::write(format!("{}.json", cfg.out), meta).expect("write snapshot json");
    println!("SNAPSHOT {} {} bytes {meta}", cfg.out, png.len());
}

#[cfg(target_arch = "wasm32")]
fn deliver(cfg: &SnapCfg, meta: &str, png: &[u8]) {
    web::post_snapshot(cfg.pose.as_deref().unwrap_or("orbit"), &cfg.run, meta, png);
}

#[cfg(target_arch = "wasm32")]
pub mod web {
    use wasm_bindgen::prelude::*;
    #[wasm_bindgen(inline_js = r#"
export function query() { return location.search; }
export function post_snapshot(pose, run, meta, bytes) {
  const u = '/snapshot?pose=' + encodeURIComponent(pose) + '&run=' + encodeURIComponent(run) + '&meta=' + encodeURIComponent(meta);
  const hud = document.getElementById('hud');
  if (hud) hud.textContent = 'снимок ' + pose + ': отправка ' + bytes.length + ' Б…';
  fetch(u, { method: 'POST', body: bytes, headers: { 'Content-Type': 'image/png' } })
    .then(r => {
      if (hud) hud.textContent = 'снимок ' + pose + ': ' + (r.ok ? 'отправлен' : 'ошибка HTTP ' + r.status);
      document.title = 'snapshot ' + (r.ok ? 'ok' : 'fail'); window.__weSnapshot = r.ok ? 'ok' : 'fail';
      // &then=cabin,forest : reload the page at the next pose (fresh process state per pose).
      const q = new URLSearchParams(location.search); const rest = (q.get('then') || '').split(',').filter(Boolean);
      if (r.ok && rest.length) { q.set('pose', rest[0]); if (rest.length > 1) q.set('then', rest.slice(1).join(',')); else q.delete('then'); location.search = q.toString(); }
      else if (window.__weCloseTab) window.__weCloseTab();
    })
    .catch(e => { if (hud) hud.textContent = 'снимок ' + pose + ': ' + e; window.__weSnapshot = 'fail'; });
}
"#)]
    extern "C" {
        pub fn query() -> String;
        pub fn post_snapshot(pose: &str, run: &str, meta: &str, bytes: &[u8]);
    }
}
