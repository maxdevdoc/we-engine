//! Probe and final report (what `we run` returns): stage beacons, first frame, scene-ready, frame p50/p95/max
//! over N frames after the scene is ready, GPU timestamps + governor (we-quality), cluster stats, WGSL compat.
//! Add your own numbers with [`SceneReport`].

use crate::config::RunConfig;
use crate::error::{WeError, report_fatal};
use crate::web;
use bevy::asset::LoadState;
use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;
use serde_json::{Value, json};
use we_clusters_bevy::{ClusterMesh, ClusterSettings, ClusterStats, ClusterStreaming, StreamStats};
use we_quality::plugin::{ClusterLodThreshold, FrameTimings, NewDecisions, QualityGovernor, QualityKnobs, ScaledTarget};

/// `true` once every `ClusterMesh` asset is loaded and the cluster GPU path has produced stats
/// (or right away in a scene without cluster meshes). The report starts sampling then.
#[derive(Resource, Default, Debug, Clone, Copy)]
pub struct SceneReady(pub bool);

/// Extra fields for the final report's `scene` object (`we run` passes them through):
/// `report.set("lights", 12)`.
#[derive(Resource, Default, Debug, Clone)]
pub struct SceneReport(pub serde_json::Map<String, Value>);

impl SceneReport {
    pub fn set(&mut self, key: &str, v: impl Into<Value>) {
        self.0.insert(key.into(), v.into());
    }
}

/// Files other than cluster meshes that scene-ready waits for (character models): paths still loading, rewritten
/// every frame by their owner.
#[derive(Resource, Default)]
pub(crate) struct ExtraLoads(pub(crate) Vec<String>);

#[derive(Resource, Default)]
pub(crate) struct Probe {
    first_frame_ms: Option<f64>,
    requested_ms: f64,
    ready_ms: Option<f64>,
    last: Option<f64>,
    frames: Vec<f64>,
    tris: Vec<u64>,
    /// per sampled frame: shadow triangles and the shadow views by cache use [direct, rebuild, hit]
    shadow_tris: Vec<u64>,
    /// Occlusion culling counters per sampled frame (tested, deferred, late, culled clusters; culled, late triangles; passes ran).
    occ: Vec<[u64; 7]>,
    cache_views: [u64; 3],
    done: bool,
    /// Sampled frames in which clusters were dropped (a full visible list or index buffer).
    overflow_frames: u64,
    /// `RunConfig::frames` once sampling runs (0 before).
    sample_frames: usize,
    hud_t: f64,
    failed: bool,
    exit: bool,
    /// Last governor decision (page clock, ms) and when sampling started.
    last_decision_ms: f64,
    /// per sampled frame: [total, main, extract, render, cluster extract, cluster prepare]
    cpu: Vec<[f32; 6]>,
    split: Vec<[f32; 7]>,
    /// sampled frames over 250 ms: [{t_ms, frame_ms, cpu_ms}] (first 12) — compare with governor-decision stages
    hitches: Vec<Value>,
    /// frames rendered since the MSAA decision (its pipeline rebuild is one multi-second frame on phones)
    frames_since_lock: Option<u32>,
    sample_from_ms: Option<f64>,
    /// Index into `PhysicsStats::all_ms` where sampling started.
    phys_from: usize,
    /// per sampled frame: [draw calls, render passes, compute dispatches] counted in the page (web only)
    draws: Vec<[f32; 3]>,
    /// governor decisions made in the previous frame (a frame that changes a knob renders the *next* frame
    /// interval: a hitch is blamed on these) and the pipeline count then
    prev_decisions: Vec<String>,
    /// decisions made outside the governor this frame (the MSAA lock at the loading veil)
    pending_decisions: Vec<String>,
    prev_pipelines: u32,
    /// every frame over READY_HITCH_MS after scene-ready (warm-up and sampling, first 24) with its cause
    ready_hitches: Vec<Value>,
    ready_frames: u32,
    ready_over: u32,
    ready_max_ms: f64,
    /// frames since an MSAA change made behind the loading veil (scene-ready waits for its pipeline rebuild)
    veil_frames: Option<u32>,
}

impl Probe {
    /// 0..1: how much of the sampled window has passed (`?tour=lap`).
    pub(crate) fn sampled_share(&self) -> f32 {
        if self.sample_frames == 0 { 0.0 } else { (self.frames.len() as f32 / (WARMUP_FRAMES + self.sample_frames) as f32).min(1.0) }
    }
}

/// A frame this long after scene-ready is a visible stall (ROADMAP C3 target: none on iPhone).
const READY_HITCH_MS: f64 = 100.0;
/// Frames scene-ready waits after an MSAA switch at the loading veil (the rebuild lands in the first one).
const VEIL_FRAMES: u32 = 10;
/// Frames the MSAA decision waits for the governor's first p95 (≈3 s at 120 Hz, 6 s at 60 Hz).
const MSAA_WAIT_FRAMES: u32 = 360;

const WARMUP_FRAMES: usize = 30;
/// Sampling starts once the governor has made no decision for this long (it is still settling the quality
/// for this device otherwise), or at the latest `SETTLE_MAX_MS` after the scene is ready. `settle_ms` in the
/// report says how long that took; every decision is in `governor.decisions`.
const SETTLE_QUIET_MS: f64 = 3000.0;
/// The governor only watches for its first ~2 s + 60 frames (we_quality::plugin::WARMUP_S): quiet before that means nothing.
const SETTLE_MIN_MS: f64 = 4000.0;
const SETTLE_MAX_MS: f64 = 20000.0;
const SCENE_TIMEOUT_S: f64 = 90.0;
/// Frames with everything requested loaded before scene-ready: systems that spawn on load get their frame, and
/// what they spawn is requested (which restarts the count).
const SETTLE_FRAMES: u32 = 10;
/// Frames the `Heightfield` must have existed: systems on `resource_added::<Heightfield>` have spawned by then.
const GROUND_FRAMES: u32 = 4;
/// Consecutive frames without a new or compiling pipeline and without a stalled frame before scene-ready
/// (ADR 0027: WebKit compiles a pipeline in its GPU process after `createRenderPipeline` returned and presents
/// nothing meanwhile: 0.3-9 s frames on iPhone 11 when the scene arrived after scene-ready).
const QUIET_FRAMES: u32 = 8;
/// Settled frames after which a scene that never gets quiet (a device slower than 10 fps) is shown anyway.
const QUIET_CAP_FRAMES: u32 = 900;

/// One frame of what scene-ready waits for (see [`ReadyGate`]).
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct GateFrame {
    /// A requested `ClusterMesh` asset is not loaded yet.
    pub pending: bool,
    /// Streaming pins (a terrain without `.wehf`) or, with `?stream=0`, any asset or texture incomplete.
    pub blockers: bool,
    /// Pipelines were created last frame, are compiling, or Bevy's cache grew.
    pub pipelines_busy: bool,
    /// Interval since the previous frame, ms.
    pub frame_ms: f64,
}

/// The scene-ready gate. `settled` counts frames since anything was still loading: it used to keep counting while
/// the pinned terrain pages loaded, so scene-ready fired in the frame the `Heightfield` appeared, before the game's
/// `populate.run_if(resource_added::<Heightfield>)` had spawned the scene (18 of 63 loads of B2 on iPhone 11,
/// docs/device-runs/2026-12-15-b2-iphone11.md). `quiet` counts consecutive frames that neither built a pipeline
/// nor stalled; `ground` the frames the heightfield has existed.
#[derive(Default, Debug)]
pub(crate) struct ReadyGate {
    pub settled: u32,
    pub quiet: u32,
    pub ground: u32,
}

impl ReadyGate {
    /// Feeds one frame; `true` once nothing is loading for [`SETTLE_FRAMES`] (the caller then checks atlases,
    /// probes and takes the MSAA decision, which releases a held heightfield).
    pub fn step(&mut self, f: GateFrame, has_ground: bool) -> bool {
        self.quiet = if f.pipelines_busy || f.frame_ms > READY_HITCH_MS { 0 } else { self.quiet + 1 };
        if has_ground {
            self.ground += 1;
        }
        if f.pending || f.blockers {
            self.settled = 0;
            return false;
        }
        self.settled += 1;
        self.settled >= SETTLE_FRAMES
    }
    /// The last check: the terrain's heightfield is a few frames old (what was spawned on it is requested, so
    /// `step` saw it pending), every pipeline of what is on screen is built and frames flow.
    pub fn open(&self, terrain: bool) -> bool {
        (!terrain || self.ground >= GROUND_FRAMES) && (self.quiet >= QUIET_FRAMES || self.settled >= QUIET_CAP_FRAMES)
    }
}

/// Streaming knobs from the device profile (`streaming`) and the page flags `?stream=0` (load everything up front,
/// A/B), `?streamkb=` (upload KB per frame), `?streammb=` (GPU MB for streamed data).
pub(crate) fn configure_streaming(cfg: Res<RunConfig>, profile: Res<we_quality::plugin::ActiveProfile>, mut s: ResMut<ClusterStreaming>) {
    let b = &profile.0.streaming;
    s.enabled = cfg.get("stream").as_deref() != Some("0");
    s.upload_bytes_per_frame = cfg.get("streamkb").and_then(|v| v.parse::<u64>().ok()).unwrap_or(b.upload_kb_per_frame as u64) << 10;
    s.gpu_budget_bytes = cfg.get("streammb").and_then(|v| v.parse::<u64>().ok()).unwrap_or(b.gpu_mb as u64) << 20;
    s.max_requests = b.max_requests.max(1) as usize;
    // detail waits for scene-ready (the coarse scene first); `?streamhold=0` requests it while loading too
    s.hold_detail = s.enabled && cfg.get("streamhold").as_deref() != Some("0");
    we_clusters_bevy::stream::STREAMING.store(s.enabled, std::sync::atomic::Ordering::Relaxed);
}

/// Streaming milestones and the frames while detail streams in (ADR 0025): `scene.stream` in the report.
#[derive(Resource, Default)]
pub(crate) struct StreamProbe {
    /// [page ms, bytes received, requests] at the first frame, scene-ready and fully detailed (stream idle).
    first_frame: Option<[f64; 3]>,
    ready: Option<[f64; 3]>,
    detailed: Option<[f64; 3]>,
    /// GPU live MB (page estimate) at scene-ready / detailed / max.
    gpu_mb: [f64; 3],
    /// Frame intervals between scene-ready and fully detailed, and the frames over 100 ms then.
    frames: Vec<f64>,
    /// Streaming CPU ms (merges + GPU writes) of frames that uploaded something, and the largest upload.
    upload_ms: Vec<f32>,
    upload_bytes_max: u64,
    last: Option<f64>,
}

fn net_now(now: f64) -> [f64; 3] {
    let n = web::net_bytes();
    [now.round(), n.first().copied().unwrap_or(0.0), n.get(1).copied().unwrap_or(0.0)]
}

pub(crate) fn stream_probe(
    mut sp: ResMut<StreamProbe>,
    ready: Res<SceneReady>,
    ss: Res<StreamStats>,
    mut cs: ResMut<ClusterStreaming>,
    mut warned: Local<usize>,
) {
    if ready.0 && cs.hold_detail {
        cs.hold_detail = false;
    }
    let now = web::now();
    for f in ss.failed.iter().skip(*warned) {
        crate::error::report_warning(&WeError::StreamLoad { path: f.clone() });
    }
    *warned = ss.failed.len();
    let gpu_mb = web::frame_counters().get(5).copied().unwrap_or(0.0);
    sp.gpu_mb[2] = sp.gpu_mb[2].max(gpu_mb);
    if sp.first_frame.is_none() {
        sp.first_frame = Some(net_now(now));
    }
    if !ready.0 {
        sp.last = Some(now);
        return;
    }
    if sp.ready.is_none() {
        sp.ready = Some(net_now(now));
        sp.gpu_mb[0] = gpu_mb;
    }
    if sp.detailed.is_none() {
        if let Some(l) = sp.last {
            sp.frames.push(now - l);
        }
        if ss.upload_bytes_frame > 0 {
            sp.upload_ms.push(ss.upload_ms_frame);
            sp.upload_bytes_max = sp.upload_bytes_max.max(ss.upload_bytes_frame);
        }
        if ss.idle {
            let d = net_now(now);
            sp.detailed = Some(d);
            sp.gpu_mb[1] = gpu_mb;
            web::stage("stream-detailed", &json!({ "t_ms": d[0], "bytes": d[1], "requests": d[2], "pages": ss.pages_merged, "textures_full": ss.textures_full }).to_string());
        }
    }
    sp.last = Some(now);
}

impl StreamProbe {
    fn to_json(&self, ss: &StreamStats) -> Value {
        let q = |v: &[f64], x: f64| -> Option<f64> {
            if v.is_empty() {
                return None;
            }
            let mut v = v.to_vec();
            v.sort_by(f64::total_cmp);
            Some((v[((v.len() - 1) as f64 * x) as usize] * 10.0).round() / 10.0)
        };
        let up: Vec<f64> = self.upload_ms.iter().map(|x| *x as f64).collect();
        let mb = |b: f64| (b / 1048576.0 * 100.0).round() / 100.0;
        let at = |m: &Option<[f64; 3]>| m.map(|m| json!({ "t_ms": m[0], "mb": mb(m[1]), "requests": m[2] }));
        let total = net_now(web::now());
        json!({
            "enabled": ss.enabled,
            "first_frame": at(&self.first_frame),
            "scene_ready": at(&self.ready),
            // first frame after scene-ready with nothing wanted, requested or in flight (the view is fully detailed)
            "detailed": at(&self.detailed),
            "total": { "mb": mb(total[1]), "requests": total[2] },
            "gpu_live_mb": { "scene_ready": self.gpu_mb[0], "detailed": self.gpu_mb[1], "max": self.gpu_mb[2] },
            // frames between scene-ready and detailed
            "streaming_frames": { "n": self.frames.len(), "p50": q(&self.frames, 0.5), "p95": q(&self.frames, 0.95), "max": q(&self.frames, 1.0),
                                  "over_100ms": self.frames.iter().filter(|f| **f > READY_HITCH_MS).count() },
            "upload_ms": { "frames": up.len(), "p50": q(&up, 0.5), "p95": q(&up, 0.95), "max": q(&up, 1.0), "max_bytes": self.upload_bytes_max },
            "assets": ss.assets, "assets_complete": ss.assets_complete,
            "pages": { "requested": ss.pages_requested, "merged": ss.pages_merged, "failed": ss.pages_failed, "mb": mb(ss.page_bytes as f64) },
            "pending": ss.in_flight, "wanted": ss.wanted,
            "textures": { "streamed": ss.textures, "full": ss.textures_full, "pending": ss.textures_pending },
            "resident_mb": mb(ss.resident_bytes as f64), "full_mb": mb(ss.full_bytes as f64), "evictions": ss.evictions,
            "failed": ss.failed,
        })
    }
}

pub(crate) fn startup(cfg: Res<RunConfig>, mut p: ResMut<Probe>, profile: Res<we_quality::plugin::ActiveProfile>) {
    web::install_input();
    p.requested_ms = web::now();
    web::stage("wasm-start", &json!({ "profile": profile.0.id, "pose": cfg.pose, "snapshot": cfg.snapshot }).to_string());
}

/// Governor LOD knob → cluster runtime threshold.
pub(crate) fn bridge_lod(lod: Res<ClusterLodThreshold>, mut s: ResMut<ClusterSettings>, cfg: Res<RunConfig>, profile: Option<Res<we_quality::plugin::ActiveProfile>>, mut once: Local<bool>) {
    if !*once {
        *once = true;
        // the runtime drops clusters past this cap: it must not sit below what the profile allows on screen
        if let Some(p) = profile {
            s.max_triangles_per_batch = s.max_triangles_per_batch.max(p.0.max_triangles as u32);
        }
        // `?clusterdbg=N`: cluster shading A/B switches (ClusterSettings::debug_flags).
        if let Some(v) = cfg.get("clusterdbg").and_then(|v| v.parse().ok()) {
            s.debug_flags = v;
        }
        // `?cards=0`: far models stay meshes (A/B of the model cards, decision 0039)
        if cfg.get("cards").as_deref() == Some("0") {
            s.impostors = false;
        }
        // `?shadowcache=0`: draw every shadow caster every frame (A/B of the cached shadow maps);
        // `?shadowpad=0.2`: padding of the stable cascades
        if cfg.get("shadowcache").as_deref() == Some("0") {
            s.shadow_cache = false;
        }
        if let Some(v) = cfg.get("shadowpad").and_then(|v| v.parse().ok()) {
            s.shadow_cache_pad = v;
        }
        // `?hiz=0`: no occlusion culling of clusters (A/B of the depth pyramid, decision 0028)
        // (`hiz=1` always on; default `auto`: views without MSAA, suspended while it culls under 350 K triangles a frame)
        match cfg.get("hiz").as_deref() {
            Some("0") => s.occlusion_culling = we_clusters_bevy::OcclusionCulling::Off,
            Some("1") => s.occlusion_culling = we_clusters_bevy::OcclusionCulling::On,
            Some("auto") => s.occlusion_culling = we_clusters_bevy::OcclusionCulling::Auto,
            _ => {}
        }
    }
    if lod.is_changed() && s.threshold_px != lod.0 {
        s.threshold_px = lod.0;
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn track_ready(
    mut ready: ResMut<SceneReady>,
    mut p: ResMut<Probe>,
    meshes: Query<&ClusterMesh>,
    server: Res<AssetServer>,
    stats: Res<ClusterStats>,
    wecl: Res<Assets<we_clusters_bevy::WeclAsset>>,
    probes: Option<Res<we_probes::ProbeStats>>,
    (mut gov, cfg, pipes, sstats): (ResMut<QualityGovernor>, Res<RunConfig>, Res<crate::snapshot::PipelineStats>, Res<StreamStats>),
    atlases: Option<Res<we_clusters_bevy::ImpostorAtlases>>,
    (terrain, ground, extra, solids): (Query<(), With<crate::world::Terrain>>, Option<Res<crate::world::Heightfield>>, Res<ExtraLoads>, Query<&crate::SolidMesh>),
    mut frames: Local<u32>,
    mut gate: Local<ReadyGate>,
    mut msaa_seen: Local<(u32, u32)>,
    mut prev: Local<(f64, u32)>,
) {
    *frames += 1;
    if ready.0 || p.failed {
        return;
    }
    let now = web::now();
    // [time, pipelines in Bevy's cache] of the previous frame
    let (last_ms, last_pipes) = *prev;
    *prev = (now, pipes.total());
    let created = web::frame_counters().get(3).copied().unwrap_or(0.0) > 0.0;
    let mut frame = GateFrame {
        pipelines_busy: created || pipes.waiting() > 0 || pipes.total() != last_pipes,
        frame_ms: if last_ms > 0.0 { now - last_ms } else { 0.0 },
        ..default()
    };
    let timed_out = now - p.requested_ms > SCENE_TIMEOUT_S * 1000.0;
    // (MSAA sample count, frame it last changed): a ladder step may change it just before the lock below
    let msaa_now = gov.knobs().msaa;
    if msaa_seen.0 != msaa_now {
        *msaa_seen = (msaa_now, if msaa_seen.0 == 0 { 0 } else { *frames });
    }
    let mut pending = vec![];
    let mut seen = std::collections::HashSet::new();
    // collision meshes first: nobody should walk through a house that has not arrived
    let handles = solids.iter().map(|s| s.0.clone().untyped()).chain(meshes.iter().filter(|m| seen.insert(m.0.id())).map(|m| m.0.clone().untyped()));
    for m in handles {
        match server.get_load_state(&m) {
            Some(LoadState::Failed(e)) => {
                p.failed = true;
                let path = m.path().map(|x| x.to_string()).unwrap_or_default();
                report_fatal(&WeError::AssetLoad { path, detail: e.to_string() });
                return;
            }
            Some(LoadState::Loaded) => {}
            _ => pending.push(m.path().map(|x| x.to_string()).unwrap_or_default()),
        }
    }
    pending.extend(extra.0.iter().cloned());
    if !pending.is_empty() {
        frame.pending = true;
        gate.step(frame, ground.is_some());
        if timed_out {
            p.failed = true;
            report_fatal(&WeError::SceneTimeout { seconds: SCENE_TIMEOUT_S as f32, pending });
        }
        return;
    }
    // Everything requested so far is loaded. The settle frames (systems that spawn on load get their meshes in)
    // are counted only while nothing else is loading either: streaming pins (ADR 0025: a terrain without a `.wehf`;
    // with `?stream=0` everything). Then the cluster GPU path must have reported.
    frame.blockers = sstats.ready_blockers > 0 && !timed_out;
    let has = !seen.is_empty();
    if !gate.step(frame, ground.is_some()) || (has && stats.readbacks == 0) || *frames < 3 {
        return;
    }
    let settled = gate.settled;
    // impostor atlases (PNG decode + CPU mips + upload, one per frame) behind the veil too (cap ~20 s of frames)
    if atlases.as_ref().is_some_and(|a| a.pending(&server) > 0) && settled < 1200 {
        return;
    }
    // ProbeVolumes: wait for the cache to fill (≈ 30–60 frames at the default ray budget; cap 10 s of frames)
    if let Some(ps) = &probes
        && ps.volumes > 0
        && !ps.converged
        && settled < 600
    {
        return;
    }
    // Loading veil for MSAA: switching the sample count rebuilds every pipeline that draws into the MSAA target
    // (6.5 s frozen frame measured on iPhone 11 with benchmark B), so it is decided here, before scene-ready, and
    // frozen for the session (ladder rungs that only change MSAA are skipped; the other knobs carry the load).
    // If the governor already found the scene heavy for this device (>= 3 rungs down while loading, or GPU p95 over
    // budget) MSAA drops to the profile minimum now and scene-ready waits until the rebuild is done. Phone profiles
    // that always end up at 1x (iphone-11) start at 1x, so nothing is rebuilt at all.
    if gov.msaa_locked().is_none() {
        // No measurement yet (GPU timing starts after a ~2 s warm-up): wait for one behind the veil, else a heavy
        // scene keeps 4x MSAA for the session and the governor must give up everything else instead (B2 on Mac
        // Chrome: locked at 4x on no data, descended to fog low / LOD 4 / res 0.5 — ADR 0022).
        let can_drop = gov.knobs().msaa > gov.profile().knobs.msaa.iter().copied().min().unwrap_or(1);
        if cfg.governor && can_drop && gov.p95().is_none() && settled < MSAA_WAIT_FRAMES {
            return;
        }
        let heavy = cfg.governor && (gov.level() >= 3 || gov.p95().is_some_and(|x| x > gov.profile().gpu_budget_ms));
        if let Some(d) = gov.decide_msaa(heavy, if heavy { "loading: heavy for this device" } else { "loading done" }) {
            web::stage("governor-decision", &json!({ "line": d.line(), "kind": d.kind, "level": d.level_to, "p95_ms": d.p95_ms }).to_string());
            p.pending_decisions.push(d.line());
            p.frames_since_lock = Some(0);
            // The governor's ladder may have taken its MSAA rung in the last frames (even this one): then the lock
            // changes nothing, but every pipeline is being rebuilt all the same and the veil must cover it (B2 on
            // Mac Safari: a 790 ms frame right after scene-ready, 3 runs of 3, decision 0026).
            let ladder_step = msaa_seen.1 > 0 && *frames - msaa_seen.1 < 120;
            if !d.changes.is_empty() || ladder_step {
                p.veil_frames = Some(0);
            }
        }
    }
    if let Some(n) = p.veil_frames.as_mut() {
        *n += 1;
        if *n < VEIL_FRAMES || pipes.waiting() > 0 {
            return;
        }
    }
    // the terrain's heightfield (its `.wehf`, decision 0026; held until the MSAA decision above): the scatter and
    // the walker stand on it, and what the scatter spawns is waited for by the checks above
    // (a few frames after it appears: systems running on `resource_added::<Heightfield>` have spawned by then, and
    // what they load is pending above, which restarts the settle count). And every pipeline of what is on screen
    // is built and frames flow again (they do not while WebKit compiles, ADR 0027).
    if !gate.open(!terrain.is_empty()) && !timed_out {
        return;
    }
    ready.0 = true;
    p.ready_ms = Some(now);
    let bytes: usize = seen.iter().filter_map(|id| wecl.get(*id)).map(|a| a.bytes.len()).sum();
    let _ = &sstats;
    if has {
        web::stage("assets-loaded", &json!({ "ms": now - p.requested_ms, "bytes": bytes, "assets": seen.len() }).to_string());
    }
    web::stage("scene-ready", &json!({ "t_ms": now, "source_triangles": stats.source_triangles, "instances": stats.instances }).to_string());
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn probe(
    mut p: ResMut<Probe>,
    cfg: Res<RunConfig>,
    ready: Res<SceneReady>,
    stats: Res<ClusterStats>,
    settings: Res<ClusterSettings>,
    timings: Res<FrameTimings>,
    gov: Res<QualityGovernor>,
    new: Res<NewDecisions>,
    knobs: Res<QualityKnobs>,
    extra: Res<SceneReport>,
    cat: Res<crate::snapshot::PoseCatalog>,
    target: Option<Res<ScaledTarget>>,
    (adapter, cpu, pipes, pipelined, sprobe, sstats, pace): (
        Option<Res<RenderAdapterInfo>>,
        Res<crate::cpu::CpuFrame>,
        Res<crate::snapshot::PipelineStats>,
        Option<Res<crate::pipelined::Pipelined>>,
        Res<StreamProbe>,
        Res<StreamStats>,
        Res<crate::pace::PaceState>,
    ),
    (windows, meshes): (Query<&Window>, Query<(), With<Mesh3d>>),
    (lights, probes, mirrors, refl, point_lights): (
        Query<(), Or<(With<PointLight>, With<SpotLight>, With<DirectionalLight>)>>,
        Option<Res<we_probes::ProbeStats>>,
        Option<Res<we_light::mirror::MirrorStats>>,
        Option<Res<we_light::ReflectionQuality>>,
        Query<(&PointLight, Option<&we_quality::plugin::PointShadowBudget>)>,
    ),
    phys: (Option<Res<we_physics::PhysicsStats>>, Option<Res<we_physics::PhysicsGovernorRes>>, Option<Res<we_physics::PhysicsClock>>),
) {
    let (pstats, pgov, pclock) = phys;
    let now = web::now();
    if p.first_frame_ms.is_none() {
        p.first_frame_ms = Some(now);
    }
    // [draws, passes, dispatches, pipelines created, ms creating them, GPU live MB] of the previous frame (web)
    let fc = web::frame_counters();
    let fcv = |i: usize| fc.get(i).copied().unwrap_or(0.0);
    let pipes_total = pipes.total();
    if ready.0
        && !cfg.snapshot
        && let Some(l) = p.last
    {
        let dt = now - l;
        p.ready_frames += 1;
        p.ready_max_ms = p.ready_max_ms.max(dt);
        if dt > READY_HITCH_MS {
            p.ready_over += 1;
            if p.ready_hitches.len() < 24 {
                let h = json!({
                    "t_ms": l.round(), "frame_ms": dt.round(), "cpu_ms": cpu.total, "level": gov.level(),
                    "phase": if p.sample_from_ms.is_some() { "sampling" } else { "settle" },
                    "decisions": p.prev_decisions,
                    "pipelines_new": pipes_total.saturating_sub(p.prev_pipelines),
                    "pipelines_created": fcv(3), "pipeline_create_ms": (fcv(4) * 10.0).round() / 10.0,
                    "gpu_live_mb": fcv(5),
                });
                p.ready_hitches.push(h);
            }
        }
    }
    p.prev_decisions = std::mem::take(&mut p.pending_decisions);
    p.prev_decisions.extend(new.0.iter().map(|d| d.line()));
    p.prev_pipelines = pipes_total;
    if !new.0.is_empty() {
        p.last_decision_ms = now;
    }
    for d in &new.0 {
        web::stage("governor-decision", &json!({ "line": d.line(), "kind": d.kind, "level": d.level_to, "p95_ms": d.p95_ms }).to_string());
    }
    if (cfg.hud || cfg.get("hud").is_some()) && now - p.hud_t > 500.0 && !cfg.snapshot {
        p.hud_t = now;
        let g = timings.gpu_json();
        web::hud(&(format!(
            "{} · rung {}/{} · res {:.2} · lod {} px · fog {}\nframe p95 {:.1} ms · GPU p95 {} ms\ndrawn {:.2} M of {:.1} M tris · {} instances{}",
            gov.profile().id,
            gov.level(),
            gov.max_level(),
            knobs.resolution_scale,
            knobs.cluster_lod_px,
            knobs.fog.as_str(),
            timings.frame.p95().unwrap_or(0.0),
            g["p95"],
            stats.triangles_drawn as f64 / 1e6,
            stats.source_triangles as f64 / 1e6,
            stats.instances,
            if p.done { "\nreport sent" } else { "" }
        ) + &if let (Some(pstats), Some(pgov)) = (&pstats, &pgov)
            && pstats.rigid_total + pstats.soft_total > 0
        {
            format!(
                "\nphysics {:.2} ms p95 {:.2} · rung {}/{} · {} dyn ({} awake) · {} soft ({} active)",
                pstats.last_ms,
                pstats.frame_ms.p95().unwrap_or(0.0),
                pgov.0.level(),
                pgov.0.max_level(),
                pstats.rigid_dynamic,
                pstats.rigid_awake,
                pstats.soft_total,
                pstats.soft_active
            )
        } else {
            String::new()
        }));
    }
    if let Some(n) = p.frames_since_lock.as_mut() {
        *n += 1;
    }
    if p.done || !ready.0 || cfg.snapshot {
        p.last = Some(now);
        return;
    }
    if p.sample_from_ms.is_none() {
        let since_ready = now - p.ready_ms.unwrap_or(now);
        let quiet = now - p.last_decision_ms.max(p.ready_ms.unwrap_or(now) + SETTLE_MIN_MS);
        // also wait until no pipeline is compiling (the knobs chosen in warm-up are "prewarmed" by then)
        // and until the MSAA decision's rebuild frame is behind us (time alone passes *inside* that frame)
        let compiling = pipes.waiting() > 0 || (cfg.governor && p.frames_since_lock.is_none_or(|n| n < 30));
        if !cfg.governor || (quiet >= SETTLE_QUIET_MS && !compiling) || since_ready >= SETTLE_MAX_MS {
            p.sample_from_ms = Some(now);
            p.phys_from = pstats.as_ref().map_or(0, |s| s.all_ms.len());
            web::stage("sampling", &json!({ "settle_ms": since_ready, "level": gov.level() }).to_string());
        } else {
            p.last = Some(now);
            return;
        }
    }
    if let Some(l) = p.last {
        p.frames.push(now - l);
        p.tris.push(stats.triangles_drawn);
        if p.frames.len() > WARMUP_FRAMES && stats.overflow > 0 {
            p.overflow_frames += 1;
        }
        p.shadow_tris.push(stats.shadow_triangles_drawn);
        p.occ.push([stats.occlusion_tested, stats.occlusion_deferred, stats.occlusion_late, stats.occlusion_culled, stats.occlusion_culled_triangles, stats.occlusion_late_triangles, (stats.hiz_views > 0) as u64]);
        for (a, b) in p.cache_views.iter_mut().zip(stats.shadow_cache_views) {
            *a += b as u64;
        }
        p.cpu.push([cpu.total, cpu.main, cpu.extract, cpu.render, stats.cpu_extract_ms, stats.cpu_prepare_ms]);
        p.split.push(cpu.split);
        p.draws.push([fcv(0) as f32, fcv(1) as f32, fcv(2) as f32]);
        if now - l > 250.0 && p.hitches.len() < 12 {
            // the decisions are the previous frame's (already moved into the ready_hitches entry of this frame)
            let cause = p.ready_hitches.last().filter(|h| h["t_ms"] == json!(l.round())).map(|h| h["decisions"].clone()).unwrap_or(json!([]));
            p.hitches.push(json!({ "t_ms": (l.round()), "frame_ms": ((now - l).round()), "cpu_ms": cpu.total, "level": gov.level(), "decisions": cause }));
        }
    }
    p.last = Some(now);
    p.sample_frames = cfg.frames;
    if p.frames.len() < WARMUP_FRAMES + cfg.frames {
        return;
    }
    p.done = true;
    let mut f: Vec<f64> = p.frames[WARMUP_FRAMES..].to_vec();
    f.sort_by(f64::total_cmp);
    let pct = |q: f64| (f[((f.len() - 1) as f64 * q) as usize] * 100.0).round() / 100.0;
    let mut tris = p.tris[WARMUP_FRAMES..].to_vec();
    tris.sort();
    let mut stris = p.shadow_tris[WARMUP_FRAMES.min(p.shadow_tris.len())..].to_vec();
    stris.sort();
    let stris_mean = stris.iter().sum::<u64>() / stris.len().max(1) as u64;
    let (w, h, scale) = windows.iter().next().map(|w| (w.physical_width(), w.physical_height(), w.scale_factor())).unwrap_or_default();
    let mut r = we_quality::report::to_json(&timings.0, Some(&gov.0));
    r["frame_pace"] = pace.to_json();
    r["engine_rev"] = serde_json::Value::from(crate::engine_rev());
    // CPU per frame (sampled frames after warmup) and what bounds the frame rate
    let cpu_rows = &p.cpu[WARMUP_FRAMES.min(p.cpu.len())..];
    let col = |i: usize, q: f64| -> Option<f64> {
        let mut v: Vec<f32> = cpu_rows.iter().map(|r| r[i]).filter(|x| *x > 0.0).collect();
        if v.is_empty() {
            return None;
        }
        v.sort_by(f32::total_cmp);
        Some((v[((v.len() - 1) as f64 * q) as usize] as f64 * 100.0).round() / 100.0)
    };
    let gpu_p50 = timings.gpu_json()["p50"].as_f64();
    let budget = gov.profile().frame_budget_ms as f64;
    let bound = crate::cpu::bound(pct(0.5), pct(0.95), gpu_p50, col(0, 0.5), budget);
    let bound_hint = match bound {
        "cpu" => "WE-0515: CPU-bound (cpu_ms is most of the frame): GPU knobs (resolution, MSAA, shadow map size) will not raise the frame rate. Cut CPU work: fewer instances/batches and shadow views, fewer entities/systems; cpu_phases_ms shows where the time goes.",
        "gpu" => "GPU-bound: the governor's GPU knobs apply (resolution, MSAA, shadows, fog, cluster LOD).",
        "cpu+gpu" => "CPU and GPU run one after the other (no overlap; iOS Safari does this for frames with GPU timestamp queries: profile gpu_timing_every / ?gpuevery=, see frame_pipeline.overlap_share): frame ≈ cpu_ms + gpu_ms + present_ms. Cutting either side helps, the larger first.",
        "present" => "neither CPU nor GPU time explains the frame (present_ms): vsync, compositor or stalls (see hitches).",
        "none" => "frame p95 within the profile's frame budget.",
        _ => "no GPU or CPU timing: cannot tell which side limits the frame.",
    };
    let present_ms = match (gpu_p50, col(0, 0.5)) {
        (Some(g), Some(c)) => Some(((pct(0.5) - g - c).max(0.0) * 10.0).round() / 10.0),
        _ => None,
    };
    let c = we_compat::stats();
    let draw_col = |i: usize, q: f64| -> Option<u64> {
        let rows = &p.draws[WARMUP_FRAMES.min(p.draws.len())..];
        let mut v: Vec<f32> = rows.iter().map(|r| r[i]).collect();
        if v.is_empty() || v.iter().all(|x| *x == 0.0) {
            return None;
        }
        v.sort_by(f32::total_cmp);
        Some(v[((v.len() - 1) as f64 * q) as usize] as u64)
    };
    let draw_p50 = draw_col(0, 0.5);
    let draw_estimate = (stats.batches as u64 / (1 + stats.shadow_views as u64).max(1) + meshes.iter().count() as u64) * (1 + stats.shadow_views as u64);
    let occ_rows = &p.occ[WARMUP_FRAMES.min(p.occ.len())..];
    let occ_q = |i: usize, q: f64| -> u64 {
        let mut v: Vec<u64> = occ_rows.iter().map(|r| r[i]).collect();
        v.sort();
        v.get(((v.len().max(1) - 1) as f64 * q) as usize).copied().unwrap_or(0)
    };
    let occ = |i: usize| occ_q(i, 0.5);
    let occ_max = |i: usize| occ_q(i, 1.0);
    let mut scene = json!({
        "source_triangles": stats.source_triangles,
        "instances": stats.instances,
        "triangles_drawn_p50": tris[tris.len() / 2],
        "triangles_drawn_max": tris.last(),
        "clusters_drawn": stats.clusters_drawn,
        "impostors_drawn": stats.impostors_drawn,
        "shadow_views": stats.shadow_views,
        "shadow_triangles_drawn": stats.shadow_triangles_drawn,
        "shadow_triangles_p50": stris.get(stris.len() / 2),
        "shadow_triangles_mean": stris_mean,
        // cached shadow maps (we-clusters-bevy shadow_cache.rs): shadow views × frames by how their static
        // casters were drawn; hit = cache blitted + moving casters only
        "shadow_cache": {
            "on": settings.shadow_cache && settings.shadows,
            "direct": p.cache_views[0], "rebuild": p.cache_views[1], "hit": p.cache_views[2],
        },
        // occlusion culling of clusters in the main views (decision 0028), p50 of the sampled frames: clusters of the
        // cut inside the frustum (tested), not confirmed visible by last frame's depth pyramid (deferred), deferred
        // and drawn by the late pass (late), hidden (culled) with their triangles; GPU ms of the pyramid build and
        // of the late selection + draw (0 without timestamp queries)
        "occlusion": {
            "mode": format!("{:?}", settings.occlusion_culling).to_lowercase(),
            // share of the sampled frames that ran the occlusion passes (auto suspends them while little is culled)
            "active_share": (occ_rows.iter().filter(|r| r[6] > 0).count() as f64 / occ_rows.len().max(1) as f64 * 100.0).round() / 100.0,
            "clusters_tested_p50": occ(0), "clusters_deferred_p50": occ(1), "clusters_late_p50": occ(2), "clusters_culled_p50": occ(3),
            "triangles_culled_p50": occ(4), "triangles_late_p50": occ(5), "triangles_late_max": occ_max(5),
            "gpu_pyramid_ms": stats.gpu_hiz_ms, "gpu_late_ms": stats.gpu_late_ms,
        },
        "reflection_triangles_drawn": stats.reflection_triangles_drawn,
        "batches": stats.batches,
        "overflow": stats.overflow,
        "overflow_frames": p.overflow_frames,
        "gpu_select_ms": stats.gpu_select_ms,
        "gpu_draw_ms": stats.gpu_draw_ms,
        "threshold_px": settings.threshold_px,
        "bevy_meshes": meshes.iter().count(),
        // counted in the page (every draw* call on a render pass, all passes of the frame): p50 of the sampled frames;
        // natively (no WebGPU wrappers) the estimate (cluster batches per view + Bevy meshes) × (main + shadow views)
        "draw_calls": draw_p50.unwrap_or(draw_estimate),
        "draw_calls_source": if draw_p50.is_some() { "counted: draw/drawIndexed/drawIndirect/drawIndexedIndirect per frame, p50 of sampled frames" } else { "estimate: (cluster batches per view + Bevy meshes) × (main + shadow views)" },
        "draw_calls_estimate": draw_estimate,
        "lights": lights.iter().count(),
        // point lights the game gave shadow maps (`wanted`) and those the `point_shadows` knob lets keep them
        "point_shadows": {
            "wanted": point_lights.iter().filter(|(l, b)| b.map_or(l.shadow_maps_enabled, |b| b.wants)).count(),
            "shadowed": point_lights.iter().filter(|(l, _)| l.shadow_maps_enabled).count(),
            "budget": knobs.point_shadows,
            "cube_px": knobs.point_shadow_size,
        },
    });
    if let Some(ps) = &probes
        && ps.volumes > 0
    {
        scene["probes"] = json!({
            "volumes": ps.volumes, "source": ps.source, "converged": ps.converged, "progress": ps.progress,
            "rays_total": ps.rays_total, "frames_tracing": ps.frames_tracing, "triangles": ps.triangles,
            "lights": ps.lights, "rebuilds": ps.rebuilds, "invalidations": ps.invalidations,
        });
    }
    if let Some(m) = &mirrors
        && m.mirrors > 0
    {
        scene["mirrors"] = json!({ "count": m.mirrors, "slots": m.slots, "slot_size": [m.slot_size.x, m.slot_size.y] });
    }
    if let Some(q) = &refl {
        scene["reflections"] = serde_json::from_str(&q.to_json()).unwrap_or_default();
    }
    // `.wetex` variants this GPU loaded (astc|bc7|etc2|rgba; `?texfmt=` forces one when supported)
    if let Ok(v) = we_clusters_bevy::texture::LOADED_VARIANTS.lock()
        && !v.is_empty()
    {
        scene["texture_format"] = json!(v.join(","));
    }
    if sstats.assets > 0 || sstats.textures > 0 {
        scene["stream"] = sprobe.to_json(&sstats);
    }
    for (k, v) in &extra.0 {
        scene[k] = v.clone();
    }
    let render_split = {
        let rows = &p.split[WARMUP_FRAMES.min(p.split.len())..];
        let mut m = serde_json::Map::new();
        for (i, name) in crate::cpu::SPLIT_NAMES.iter().enumerate() {
            let mut v: Vec<f32> = rows.iter().map(|r| r[i]).collect();
            v.sort_by(f32::total_cmp);
            if let Some(x) = v.get(v.len() / 2) {
                m.insert(name.to_string(), json!((*x as f64 * 100.0).round() / 100.0));
            }
        }
        serde_json::Value::Object(m)
    };
    let fields = json!({
        // the facade's own frame list (page clock, after scene-ready + warmup), not the governor window
        "frame_ms_p50": pct(0.5), "frame_ms_p95": pct(0.95), "frame_ms_max": pct(1.0),
        "frames": f.len(),
        "first_frame_ms": p.first_frame_ms,
        "scene_ready_ms": p.ready_ms,
        "bound": bound,
        "bound_hint": bound_hint,
        "frame_budget_ms": budget,
        "present_ms": present_ms,
        "hitches": p.hitches,
        // every frame over 100 ms after scene-ready (warm-up included) with the governor decisions of the frame
        // before it and the pipelines created in it: what stalled
        "ready_hitches": p.ready_hitches,
        "after_ready": { "frames": p.ready_frames, "over_100ms": p.ready_over, "frame_max_ms": p.ready_max_ms.round() },
        "draw_calls": { "p50": draw_p50, "p95": draw_col(0, 0.95), "max": draw_col(0, 1.0),
                        "passes_p50": draw_col(1, 0.5), "dispatches_p50": draw_col(2, 0.5),
                        "source": if draw_p50.is_some() { "counted (GPURenderPassEncoder draw* per frame)" } else { "not counted (native)" } },
        "cpu_ms": { "p50": col(0, 0.5), "p95": col(0, 0.95), "max": col(0, 1.0),
                    "source": if cfg!(target_arch = "wasm32") { "raf-callback" } else { "phases" } },
        // render world by Bevy set (p50; `graph_submit` = command encoding of every pass + queue.submit)
        "cpu_render_split_ms": render_split,
        "cpu_phases_ms": { "main_p50": col(1, 0.5), "extract_p50": col(2, 0.5), "render_p50": col(3, 0.5),
                           "cluster_extract_p50": col(4, 0.5), "cluster_prepare_p50": col(5, 0.5),
                           "main_p95": col(1, 0.95), "render_p95": col(3, 0.95) },
        // render world of frame n runs at the start of update n+1 (`?pipelined=`, pipelined.rs)
        "pipelined": pipelined.is_some_and(|x| x.0),
        "settle_ms": p.sample_from_ms.zip(p.ready_ms).map(|(a, b)| a - b),
        "load_ms": p.requested_ms,
        "physical": [w, h], "scale_factor": scale,
        "render_size": target.map(|t| [t.size.x, t.size.y]),
        "adapter": adapter.map(|a| format!("{} / {:?} / {}", a.name, a.backend, a.driver)).unwrap_or_default(),
        "profile": gov.profile().id,
        "tour": cfg.tour && !cat.0.is_empty(),
        "poses": cat.names(),
        "query": cfg.query,
        "scene": scene,
        "wgsl_compat": { "hook": c.hook_installed, "shaders_seen": c.shaders_seen, "shaders_fixed": c.shaders_fixed, "shaders_reordered": c.shaders_reordered,
                         "lets_inlined": c.lets_inlined, "unfixed": c.unfixed_issues },
    });
    for (k, v) in fields.as_object().unwrap() {
        r[k] = v.clone();
    }
    if let (Some(pstats), Some(pgov), Some(pclock)) = (pstats, pgov, pclock) {
        let mut ph = pstats.to_json(p.phys_from);
        ph["governor"] = pgov.0.to_json();
        ph["sim_time_s"] = json!(pclock.sim_time);
        ph["steps"] = json!(pclock.steps);
        r["physics"] = ph;
    }
    web::report(&r.to_string());
    if cfg!(not(target_arch = "wasm32")) && cfg.run.is_some() {
        p.exit = true; // native measurement: exit after the report
    }
}

/// Native `--run x`: exit once the report is printed.
pub(crate) fn native_exit(p: Res<Probe>, mut exit: MessageWriter<AppExit>) {
    if cfg!(not(target_arch = "wasm32")) && p.exit {
        exit.write(AppExit::Success);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Replays a load: `frames[i]` = (frame, heightfield exists). Returns the frame at which scene-ready fires.
    fn open_frame(frames: &[(GateFrame, bool)], terrain: bool) -> Option<usize> {
        let mut g = ReadyGate::default();
        frames.iter().position(|(f, ground)| g.step(*f, *ground) && g.open(terrain))
    }

    /// The premature scene-ready of the B2 review: the terrain base is loaded (nothing pending) while its pinned
    /// pages still load for longer than the settle count; the `Heightfield` appears in the frame the last page
    /// lands and the game spawns its scene one frame later. The gate must stay shut until that scene is loaded
    /// and its pipelines are built.
    #[test]
    fn ready_waits_for_the_scene_spawned_on_the_heightfield() {
        let ok = GateFrame { frame_ms: 16.0, ..Default::default() };
        let mut f = vec![];
        f.extend([(GateFrame { pending: true, ..ok }, false); 20]); // terrain base loading
        f.extend([(GateFrame { blockers: true, ..ok }, false); 40]); // pinned pages: far more than SETTLE_FRAMES
        let heightfield = f.len();
        f.push((ok, true)); // Heightfield inserted this frame
        f.push((ok, true)); // `populate` runs (its spawns are applied after this frame's check)
        let spawned = f.len();
        f.extend([(GateFrame { pending: true, ..ok }, true); 30]); // cabin, trees, ... loading
        f.extend([(GateFrame { pipelines_busy: true, frame_ms: 400.0, ..ok }, true); 3]); // their pipelines compile
        let compiled = f.len();
        f.extend([(ok, true); 40]);
        let at = open_frame(&f, true).expect("opens");
        assert!(at >= spawned + 30, "opened at {at} before the spawned scene was loaded");
        assert!(at >= compiled + QUIET_FRAMES as usize - 1, "opened at {at} while pipelines were compiling");
        assert!(at < compiled + 12, "opened late: {at}");
        // the rule before ADR 0027 (settle frames counted while blockers were pending) opened in the frame the
        // heightfield arrived:
        let mut settled = 0;
        let old = f.iter().position(|(x, _)| {
            if x.pending {
                settled = 0;
                return false;
            }
            settled += 1;
            settled >= 10 && !x.blockers
        });
        assert_eq!(old, Some(heightfield));
    }

    #[test]
    fn ready_without_terrain_stalls_and_slow_devices() {
        let ok = GateFrame { frame_ms: 16.0, ..Default::default() };
        // no terrain: opens after the settle frames
        assert_eq!(open_frame(&[(ok, false); 30], false), Some(SETTLE_FRAMES as usize - 1));
        // a terrain whose heightfield is held (until the MSAA decision) keeps the gate shut, then GROUND_FRAMES
        let mut f = vec![(ok, false); 50];
        f.extend([(ok, true); 20]);
        assert_eq!(open_frame(&f, true), Some(50 + GROUND_FRAMES as usize - 1));
        // a stalled frame (a compile seen only as a long frame) restarts the quiet count
        let mut f = vec![(ok, false); 6];
        f.push((GateFrame { frame_ms: 2600.0, ..ok }, false));
        f.extend([(ok, false); 20]);
        assert_eq!(open_frame(&f, false), Some(6 + QUIET_FRAMES as usize));
        // a device that never gets under 100 ms per frame is not held forever
        let slow = (GateFrame { frame_ms: 150.0, ..ok }, false);
        assert_eq!(open_frame(&vec![slow; 2000], false), Some(QUIET_CAP_FRAMES as usize - 1));
    }
}
