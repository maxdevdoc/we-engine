//! Device profiles: budgets, knob ranges and the degrade ladder, as RON data files in `profiles/`.
//!
//! A profile answers "what does this device afford": frame/GPU budget, triangles, draw calls, texture memory,
//! download and shader-compile budgets, feature flags and the order in which quality is given up.
//! Every number carries provenance (`measured …` or `estimate …, TODO measure`) in [`DeviceProfile::provenance`].

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Built-in profiles (ids). The files live in `crates/we-quality/profiles/<id>.ron`.
pub const BUILTIN: &[(&str, &str)] = &[
    ("iphone-11", include_str!("../profiles/iphone-11.ron")),
    ("iphone-15", include_str!("../profiles/iphone-15.ron")),
    ("iphone-16e", include_str!("../profiles/iphone-16e.ron")),
    ("mac-m1", include_str!("../profiles/mac-m1.ron")),
    ("desktop-mid", include_str!("../profiles/desktop-mid.ron")),
    ("android-mid", include_str!("../profiles/android-mid.ron")),
];

/// Tri-state capability: known yes/no, or not yet measured on a real device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Support {
    Yes,
    No,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Display {
    /// Native panel size in physical pixels (portrait for phones).
    pub width: u32,
    pub height: u32,
    pub dpr: f32,
    pub refresh_hz: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Range {
    pub min: f32,
    pub max: f32,
}

impl Range {
    pub fn clamp(&self, v: f32) -> f32 {
        v.clamp(self.min, self.max)
    }
    pub fn contains(&self, v: f32) -> bool {
        v >= self.min - 1e-6 && v <= self.max + 1e-6
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DownloadBudget {
    /// Bytes fetched before the first frame (roadmap goal C3: <= 30 MB).
    pub first_frame_mb: f32,
    /// Time to first frame over Wi-Fi (C3: <= 5 s).
    pub first_frame_s: f32,
    /// Engine wasm, brotli (C7: <= 4 MB).
    pub wasm_br_mb: f32,
}

/// Streaming of cluster levels and texture mips (ADR 0025): what the device affords per frame and in memory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamBudget {
    /// Bytes merged + uploaded to the GPU per frame (cluster pages and full textures), KB. At least one item per
    /// frame goes through, so a single large page can exceed it.
    pub upload_kb_per_frame: u32,
    /// GPU memory for streamed data (resident cluster levels + textures), MB; unused detail is evicted above it.
    pub gpu_mb: u32,
    /// Page / texture requests in flight at once.
    pub max_requests: u32,
}

impl Default for StreamBudget {
    fn default() -> Self {
        StreamBudget { upload_kb_per_frame: 4096, gpu_mb: 1024, max_requests: 6 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Features {
    pub webgpu: Support,
    pub timestamp_query: Support,
    pub shader_f16: Support,
    pub astc: Support,
}

/// What to do when frame time rises at fixed settings (thermal throttling or power saving).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThermalAction {
    /// Only report it.
    Report,
    /// Report, block quality upgrades for `hold_s`, and treat the drift as the new baseline.
    HoldUpgrades,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThermalPolicy {
    /// Smoothed p95 must exceed baseline × `rise_ratio` …
    pub rise_ratio: f32,
    /// … continuously for this long at an unchanged ladder level.
    pub sustained_s: f32,
    /// Baseline = best p95 seen during the first `baseline_s` at a level.
    pub baseline_s: f32,
    pub action: ThermalAction,
    pub hold_s: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FogQuality {
    Off,
    Low,
    Medium,
    High,
}

impl FogQuality {
    pub fn as_str(&self) -> &'static str {
        match self {
            FogQuality::Off => "off",
            FogQuality::Low => "low",
            FogQuality::Medium => "medium",
            FogQuality::High => "high",
        }
    }
}

/// Shadow-map filtering: Bevy's `ShadowFilteringMethod`, set on every 3D camera, so it covers every directional,
/// spot and point shadow of Bevy meshes and cluster meshes alike. Ordered cheap → soft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
pub enum ShadowFilter {
    /// One hardware 2×2 PCF tap: hard, slightly stair-stepped edges. Mac Safari, one lamp lighting the whole screen:
    /// +0.2 ms over no shadow vs +3.8 ms with `Gaussian` (ADR 0023); Chrome: no difference.
    Hardware2x2,
    /// Bevy's default: soft Gaussian (Castaño 9 taps for 2D maps, 8 taps on point-light cubes).
    #[default]
    Gaussian,
}

impl ShadowFilter {
    pub fn as_str(&self) -> &'static str {
        match self {
            ShadowFilter::Hardware2x2 => "hw",
            ShadowFilter::Gaussian => "gauss",
        }
    }
    pub fn parse(s: &str) -> Option<ShadowFilter> {
        match s {
            "hw" | "hardware" | "hardware2x2" | "0" => Some(ShadowFilter::Hardware2x2),
            "gauss" | "gaussian" | "1" => Some(ShadowFilter::Gaussian),
            _ => None,
        }
    }
}

/// How the internal resolution (`resolution_scale`) reaches the output size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Upscale {
    /// One bilinear stretch (cheapest; soft at 0.5–0.67).
    #[default]
    Off,
    /// Temporal upscaling: jittered internal frames accumulated at the output resolution, then sharpened
    /// (`we_quality::upscale`). Turns MSAA off (the jitter anti-aliases).
    Taa,
}

impl Upscale {
    pub fn as_str(&self) -> &'static str {
        match self {
            Upscale::Off => "off",
            Upscale::Taa => "taa",
        }
    }
    pub fn parse(s: &str) -> Option<Upscale> {
        match s {
            "off" | "0" | "bilinear" => Some(Upscale::Off),
            "taa" | "1" => Some(Upscale::Taa),
            _ => None,
        }
    }
}

/// Current value of every quality knob. The governor owns it; the app/runtime applies it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Knobs {
    /// Main-pass render scale relative to the physical surface (1.0 = native).
    pub resolution_scale: f32,
    /// Cluster LOD error threshold in screen pixels (`ClusterLodThreshold`); bigger = coarser.
    pub cluster_lod_px: f32,
    pub shadow_map_size: u32,
    pub shadow_cascades: u32,
    pub fog: FogQuality,
    /// MSAA sample count (WebGPU: 1 or 4).
    pub msaa: u32,
    /// Mirrors / glass refraction / probe-cache budget (`we_light::ReflectionQuality` presets: Low = probe
    /// reflections only, no planar mirror, no refraction; Medium = 1 mirror at 1/2 res; High = 2 at full res).
    /// Same four levels as fog; `Off` = Low here.
    #[serde(default = "refl_default")]
    pub reflections: FogQuality,
    /// Upscaler from the internal to the output resolution (a mode of the profile, not a ladder rung).
    #[serde(default)]
    pub upscale: Upscale,
    /// Point lights that keep their shadow maps (cube, 6 views each): the ones nearest the camera among those the
    /// game asked shadows for; the others light without shadows. 0 = no point shadows.
    #[serde(default = "point_shadows_default")]
    pub point_shadows: u32,
    /// Cube face size of point-light shadows (Bevy's `PointLightShadowMap`, shared with spot lights).
    #[serde(default = "point_shadow_size_default")]
    pub point_shadow_size: u32,
    /// Shadow-map filtering on every 3D camera (all shadows). Serde default `Gaussian` (Bevy's).
    #[serde(default)]
    pub shadow_filter: ShadowFilter,
    /// Weather and fire particles (`we_light::WeatherQuality`: High = full counts, Medium = half, Low = a
    /// quarter and no splashes, Off = none drawn; fire lights stay). Serde default `High`.
    #[serde(default = "refl_default")]
    pub effects: FogQuality,
}

fn refl_default() -> FogQuality {
    FogQuality::High
}
fn refl_min_default() -> FogQuality {
    FogQuality::Low
}
fn point_shadows_default() -> u32 {
    4
}
fn point_shadow_size_default() -> u32 {
    1024
}
fn point_shadows_range() -> Range {
    Range { min: 0.0, max: 8.0 }
}
fn point_shadow_size_range() -> Range {
    Range { min: 256.0, max: 2048.0 }
}

/// Allowed ranges of every knob on this device. The governor never leaves them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnobRanges {
    pub resolution_scale: Range,
    pub cluster_lod_px: Range,
    pub shadow_map_size: Range,
    pub shadow_cascades: Range,
    pub fog_min: FogQuality,
    pub fog_max: FogQuality,
    pub msaa: Vec<u32>,
    #[serde(default = "refl_min_default")]
    pub reflections_min: FogQuality,
    #[serde(default = "refl_default")]
    pub reflections_max: FogQuality,
    #[serde(default = "point_shadows_range")]
    pub point_shadows: Range,
    #[serde(default = "point_shadow_size_range")]
    pub point_shadow_size: Range,
}

/// One rung of the degrade ladder: sets one knob. Level N = `start` with steps 0..N applied.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Step {
    ResolutionScale(f32),
    ClusterLodPx(f32),
    ShadowMapSize(u32),
    ShadowCascades(u32),
    Fog(FogQuality),
    Msaa(u32),
    Reflections(FogQuality),
    /// At most this many shadowed point lights.
    PointShadows(u32),
    PointShadowSize(u32),
    /// Shadow filtering of every 3D camera (`Gaussian` → `Hardware2x2`).
    ShadowFilter(ShadowFilter),
    /// Weather/fire particle budget. No built-in ladder has it (a game without weather would spend a rung on
    /// nothing): add it with [`DeviceProfile::insert_step`].
    Effects(FogQuality),
}

/// The knob a ladder rung changes (for [`DeviceProfile::keep_last`] / [`DeviceProfile::drop_knob`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Knob {
    Resolution,
    ClusterLod,
    ShadowMapSize,
    ShadowCascades,
    Fog,
    Msaa,
    Reflections,
    PointShadows,
    PointShadowSize,
    ShadowFilter,
    Effects,
}

impl Step {
    pub fn knob(&self) -> Knob {
        match self {
            Step::ResolutionScale(_) => Knob::Resolution,
            Step::ClusterLodPx(_) => Knob::ClusterLod,
            Step::ShadowMapSize(_) => Knob::ShadowMapSize,
            Step::ShadowCascades(_) => Knob::ShadowCascades,
            Step::Fog(_) => Knob::Fog,
            Step::Msaa(_) => Knob::Msaa,
            Step::Reflections(_) => Knob::Reflections,
            Step::PointShadows(_) => Knob::PointShadows,
            Step::PointShadowSize(_) => Knob::PointShadowSize,
            Step::ShadowFilter(_) => Knob::ShadowFilter,
            Step::Effects(_) => Knob::Effects,
        }
    }
}

/// Governor tuning (defaults are fine for most profiles).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GovernorTuning {
    /// Rolling window of frame samples for p95.
    pub window_frames: usize,
    /// Samples discarded right after a change (pipeline/texture re-creation hitches).
    pub settle_frames: usize,
    /// Step down when p95 > budget × `down_ratio` …
    pub down_ratio: f32,
    /// … by two rungs when p95 > budget × `panic_ratio`.
    pub panic_ratio: f32,
    /// Step up only when p95 < budget × `up_ratio` (dead band between = hold: hysteresis) …
    pub up_ratio: f32,
    /// … continuously for `up_hold_s` (doubled after every failed upgrade at that level).
    pub up_hold_s: f32,
    /// Minimum time between two down-steps.
    pub down_cooldown_s: f32,
    /// A down-step within this time after an up-step marks that upgrade as failed (backoff ×2).
    pub fail_window_s: f32,
    /// Upgrade only if the predicted p95 at the better level stays below budget × `predict_ratio`.
    pub predict_ratio: f32,
}

impl Default for GovernorTuning {
    fn default() -> Self {
        GovernorTuning {
            window_frames: 60,
            settle_frames: 8,
            down_ratio: 1.0,
            panic_ratio: 1.5,
            up_ratio: 0.75,
            up_hold_s: 3.0,
            down_cooldown_s: 0.5,
            fail_window_s: 6.0,
            predict_ratio: 0.92,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceProfile {
    pub id: String,
    pub name: String,
    pub gpu_class: String,
    pub display: Display,
    pub target_fps: f32,
    /// 1000 / target_fps.
    pub frame_budget_ms: f32,
    /// GPU budget with headroom for compositor/CPU jitter (e.g. 30 fps -> 28 ms).
    pub gpu_budget_ms: f32,
    pub max_triangles: u64,
    pub max_draw_calls: u32,
    pub texture_memory_mb: u32,
    pub download: DownloadBudget,
    /// Shader/pipeline compilation before the first frame.
    pub shader_compile_ms: f32,
    pub features: Features,
    pub thermal: ThermalPolicy,
    pub knobs: KnobRanges,
    /// Best-quality state (ladder level 0).
    pub start: Knobs,
    /// Degrade ladder in order of perceptual cost (cheapest loss first).
    pub ladder: Vec<Step>,
    /// Rung the governor starts at (0 = `start`). `?level=N` overrides; a game sets it with
    /// [`DeviceProfile::start_at`] when its scene is known to settle lower (no descent at startup).
    #[serde(default)]
    pub start_level: usize,
    #[serde(default)]
    pub governor: GovernorTuning,
    /// `upscale: taa` with the lean resolve (5-tap cross clamp, one depth load, bilinear history:
    /// `we_quality::upscale::UpscaleSettings::variant` 1). The full resolve costs ~8 ms on iPhone 11 at
    /// 828×1792 (decision 0021); default false (full resolve).
    #[serde(default)]
    pub taa_lean: bool,
    /// Bevy's CPU light clustering instead of its GPU clustering (five compute pipelines and a per-view readback).
    /// iPhone 11, B2, 3 interleaved cold loads each: scene-ready 25.3 -> 23.2 s (mean), GPU p95 21.5 -> 19.5 ms,
    /// CPU +0-1 ms (ADR 0030). Default false (GPU clustering, Bevy's default on WebGPU); `?gpucluster=0|1`
    /// overrides either way.
    #[serde(default)]
    pub cpu_light_clustering: bool,
    /// Time every N-th frame with GPU timestamp queries (default 1 = every frame). On iOS Safari a frame with
    /// timestamp queries and their readback is not overlapped with the next frame's CPU work: frame = CPU + GPU;
    /// without them the GPU of frame n runs while the CPU prepares n+1 (iPhone 11: 23/26 → 18/20 ms, ADR 0021).
    #[serde(default)]
    pub gpu_timing_every: Option<u32>,
    /// Physics CPU budget and knob ladder (`we-physics`); defaults when absent.
    #[serde(default)]
    pub physics: crate::physics::PhysicsProfile,
    /// Streaming budget (defaults when absent: 4 MB/frame, 1 GB).
    #[serde(default)]
    pub streaming: StreamBudget,
    /// field -> "measured: …" | "estimate: …, TODO measure on device".
    pub provenance: BTreeMap<String, String>,
}

impl DeviceProfile {
    pub fn parse(src: &str) -> Result<DeviceProfile, String> {
        let p: DeviceProfile = ron::from_str(src).map_err(|e| e.to_string())?;
        p.validate()?;
        Ok(p)
    }

    /// Built-in profile by id (`iphone-15`, …) or a path to a `.ron` file.
    pub fn load(id_or_path: &str) -> Result<DeviceProfile, String> {
        if let Some((_, src)) = BUILTIN.iter().find(|(id, _)| *id == id_or_path) {
            return DeviceProfile::parse(src).map_err(|e| format!("profile {id_or_path}: {e}"));
        }
        let src = std::fs::read_to_string(id_or_path).map_err(|e| {
            format!(
                "profile '{id_or_path}' is neither built-in ({}) nor a readable file: {e}",
                builtin_ids().join(", ")
            )
        })?;
        DeviceProfile::parse(&src).map_err(|e| format!("{id_or_path}: {e}"))
    }

    pub fn ladder_len(&self) -> usize {
        self.ladder.len()
    }

    /// Knob state at ladder level `level` (0 = best quality), clamped to the profile ranges.
    pub fn knobs_at(&self, level: usize) -> Knobs {
        let mut k = self.start.clone();
        for s in self.ladder.iter().take(level) {
            match *s {
                Step::ResolutionScale(v) => k.resolution_scale = v,
                Step::ClusterLodPx(v) => k.cluster_lod_px = v,
                Step::ShadowMapSize(v) => k.shadow_map_size = v,
                Step::ShadowCascades(v) => k.shadow_cascades = v,
                Step::Fog(v) => k.fog = v,
                Step::Msaa(v) => k.msaa = v,
                Step::Reflections(v) => k.reflections = v,
                Step::PointShadows(v) => k.point_shadows = v,
                Step::PointShadowSize(v) => k.point_shadow_size = v,
                Step::ShadowFilter(v) => k.shadow_filter = v,
                Step::Effects(v) => k.effects = v,
            }
        }
        self.clamp(k)
    }

    pub fn clamp(&self, mut k: Knobs) -> Knobs {
        let r = &self.knobs;
        k.resolution_scale = r.resolution_scale.clamp(k.resolution_scale);
        k.cluster_lod_px = r.cluster_lod_px.clamp(k.cluster_lod_px);
        k.shadow_map_size = (r.shadow_map_size.clamp(k.shadow_map_size as f32)) as u32;
        k.shadow_cascades = (r.shadow_cascades.clamp(k.shadow_cascades as f32)) as u32;
        k.fog = k.fog.clamp(r.fog_min, r.fog_max);
        k.reflections = k.reflections.clamp(r.reflections_min, r.reflections_max);
        k.point_shadows = r.point_shadows.clamp(k.point_shadows as f32) as u32;
        k.point_shadow_size = r.point_shadow_size.clamp(k.point_shadow_size as f32) as u32;
        if !r.msaa.contains(&k.msaa) {
            k.msaa = *r.msaa.iter().min().unwrap_or(&1);
        }
        k
    }

    /// True if `k` is inside every range of this profile.
    pub fn in_range(&self, k: &Knobs) -> bool {
        let r = &self.knobs;
        r.resolution_scale.contains(k.resolution_scale)
            && r.cluster_lod_px.contains(k.cluster_lod_px)
            && r.shadow_map_size.contains(k.shadow_map_size as f32)
            && r.shadow_cascades.contains(k.shadow_cascades as f32)
            && k.fog >= r.fog_min
            && k.fog <= r.fog_max
            && r.msaa.contains(&k.msaa)
            && k.reflections >= r.reflections_min
            && k.reflections <= r.reflections_max
            && r.point_shadows.contains(k.point_shadows as f32)
            && r.point_shadow_size.contains(k.point_shadow_size as f32)
    }

    /// Consistency rules: budgets positive, GPU budget inside the frame budget, start and every ladder rung in
    /// range, every rung strictly degrades its knob (so a higher level never costs more).
    pub fn validate(&self) -> Result<(), String> {
        let e = |m: String| Err(format!("{}: {m}", self.id));
        if !(self.target_fps > 0.0) {
            return e("target_fps must be > 0".into());
        }
        let fb = 1000.0 / self.target_fps;
        if (self.frame_budget_ms - fb).abs() > 0.2 {
            return e(format!("frame_budget_ms {} != 1000/target_fps {fb:.1}", self.frame_budget_ms));
        }
        if !(self.gpu_budget_ms > 0.0 && self.gpu_budget_ms <= self.frame_budget_ms) {
            return e("gpu_budget_ms must be in (0, frame_budget_ms]".into());
        }
        if !self.in_range(&self.start) {
            return e(format!("start knobs out of range: {:?}", self.start));
        }
        let mut k = self.start.clone();
        for (i, s) in self.ladder.iter().enumerate() {
            let ok = match *s {
                Step::ResolutionScale(v) => v < k.resolution_scale && self.knobs.resolution_scale.contains(v),
                Step::ClusterLodPx(v) => v > k.cluster_lod_px && self.knobs.cluster_lod_px.contains(v),
                Step::ShadowMapSize(v) => v < k.shadow_map_size && self.knobs.shadow_map_size.contains(v as f32),
                Step::ShadowCascades(v) => v < k.shadow_cascades && self.knobs.shadow_cascades.contains(v as f32),
                Step::Fog(v) => v < k.fog && v >= self.knobs.fog_min,
                Step::Msaa(v) => v < k.msaa && self.knobs.msaa.contains(&v),
                Step::Reflections(v) => v < k.reflections && v >= self.knobs.reflections_min,
                Step::PointShadows(v) => v < k.point_shadows && self.knobs.point_shadows.contains(v as f32),
                Step::PointShadowSize(v) => v < k.point_shadow_size && self.knobs.point_shadow_size.contains(v as f32),
                Step::ShadowFilter(v) => v < k.shadow_filter,
                Step::Effects(v) => v < k.effects,
            };
            if !ok {
                return e(format!("ladder[{i}] {s:?} does not degrade from {k:?} or is out of range"));
            }
            k = self.knobs_at(i + 1);
        }
        self.physics.validate().map_err(|m| format!("{}: {m}", self.id))?;
        for key in REQUIRED_PROVENANCE {
            if !self.provenance.contains_key(*key) {
                return e(format!("provenance missing for '{key}' (say measured or estimate+TODO)"));
            }
        }
        Ok(())
    }

    // ---- game-side tuning (`WePlugins::tune_quality`): each keeps the profile valid ----

    /// Gives `knob` up last: its rungs move to the end of the ladder (relative order kept). Call it for several
    /// knobs in turn: the last call ends up last.
    pub fn keep_last(&mut self, knob: Knob) -> &mut Self {
        let (mine, rest): (Vec<Step>, Vec<Step>) = self.ladder.iter().partition(|s| s.knob() == knob);
        self.ladder = rest.into_iter().chain(mine).collect();
        self.reorder_fixup();
        self
    }

    /// Never gives `knob` up: its rungs leave the ladder (it stays at its `start` value).
    pub fn drop_knob(&mut self, knob: Knob) -> &mut Self {
        self.ladder.retain(|s| s.knob() != knob);
        self
    }

    /// Volumetric fog never below `min` (the flashlight beam and light shafts need `Low` or better; `Medium`
    /// is the usual look): rungs below it leave the ladder; `start` and the allowed range are raised to it.
    pub fn min_fog(&mut self, min: FogQuality) -> &mut Self {
        self.knobs.fog_min = self.knobs.fog_min.max(min);
        self.knobs.fog_max = self.knobs.fog_max.max(min);
        self.start.fog = self.start.fog.max(min);
        self.ladder.retain(|s| !matches!(s, Step::Fog(f) if *f < min));
        self.reorder_fixup();
        self
    }

    /// Starts with volumetric fog at `q` or better (a better start stays; the allowed range is raised if needed);
    /// fog rungs stay on the ladder (combine with `keep_last(Knob::Fog)` to give them up last).
    pub fn start_fog(&mut self, q: FogQuality) -> &mut Self {
        self.knobs.fog_max = self.knobs.fog_max.max(q);
        self.start.fog = self.start.fog.max(q).clamp(self.knobs.fog_min, self.knobs.fog_max);
        self.reorder_fixup();
        self
    }

    /// Starts with shadow filter `f` (every 3D camera, all shadows): `Hardware2x2` = hard edges, cheapest on
    /// Safari; `Gaussian` = soft. Filter rungs that no longer degrade leave the ladder (with `Gaussian` the
    /// `Hardware2x2` rung stays: combine with `drop_knob(Knob::ShadowFilter)` to keep it soft).
    pub fn start_shadow_filter(&mut self, f: ShadowFilter) -> &mut Self {
        self.start.shadow_filter = f;
        self.reorder_fixup();
        self
    }

    /// Starts with weather/fire particles at `q` (`Off` = none). Effects rungs that no longer degrade leave the
    /// ladder.
    pub fn start_effects(&mut self, q: FogQuality) -> &mut Self {
        self.start.effects = q;
        self.reorder_fixup();
        self
    }

    /// Puts a rung into the ladder at `index` (clamped; 0 = given up first). Rungs that do not degrade from the
    /// knobs before them are dropped, so the profile stays valid. For knobs no built-in ladder steps, e.g. a
    /// rainy game: `p.insert_step(1, Step::Effects(FogQuality::Medium))`.
    pub fn insert_step(&mut self, index: usize, step: Step) -> &mut Self {
        self.ladder.insert(index.min(self.ladder.len()), step);
        self.reorder_fixup();
        self
    }

    /// Starts the governor at rung `level` (clamped to the ladder) instead of the best quality: for a scene
    /// known to settle lower on this device, so the first seconds are not a descent with dropped frames.
    /// The governor can still step back up.
    pub fn start_at(&mut self, level: usize) -> &mut Self {
        self.start_level = level.min(self.ladder.len());
        self
    }

    /// After a reorder two rungs of one knob could end up out of order (validate demands strict degradation):
    /// keep each knob's rungs in degrading order and drop the ones that no longer change anything.
    fn reorder_fixup(&mut self) {
        let mut k = self.start.clone();
        let mut out = Vec::with_capacity(self.ladder.len());
        for s in self.ladder.clone() {
            let ok = match s {
                Step::ResolutionScale(v) => v < k.resolution_scale,
                Step::ClusterLodPx(v) => v > k.cluster_lod_px,
                Step::ShadowMapSize(v) => v < k.shadow_map_size,
                Step::ShadowCascades(v) => v < k.shadow_cascades,
                Step::Fog(v) => v < k.fog,
                Step::Msaa(v) => v < k.msaa,
                Step::Reflections(v) => v < k.reflections,
                Step::PointShadows(v) => v < k.point_shadows,
                Step::PointShadowSize(v) => v < k.point_shadow_size,
                Step::ShadowFilter(v) => v < k.shadow_filter,
                Step::Effects(v) => v < k.effects,
            };
            if ok {
                out.push(s);
                let mut t = self.clone();
                t.ladder = out.clone();
                k = t.knobs_at(out.len());
            }
        }
        self.ladder = out;
        self.start_level = self.start_level.min(self.ladder.len());
    }

    /// Fields whose provenance says "estimate" (to be measured on a device).
    pub fn estimates(&self) -> Vec<&str> {
        self.provenance
            .iter()
            .filter(|(_, v)| v.starts_with("estimate"))
            .map(|(k, _)| k.as_str())
            .collect()
    }
}

/// Every budget number must say where it came from.
pub const REQUIRED_PROVENANCE: &[&str] = &[
    "gpu_budget_ms",
    "max_triangles",
    "max_draw_calls",
    "texture_memory_mb",
    "download",
    "shader_compile_ms",
    "features",
    "knobs",
    "thermal",
];

pub fn builtin_ids() -> Vec<&'static str> {
    BUILTIN.iter().map(|(id, _)| *id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_builtin_profiles_parse_and_validate() {
        for (id, src) in BUILTIN {
            let p = DeviceProfile::parse(src).unwrap_or_else(|e| panic!("{id}: {e}"));
            assert_eq!(&p.id, id);
            // every ladder level is in range and the deepest level is the cheapest
            for l in 0..=p.ladder_len() {
                assert!(p.in_range(&p.knobs_at(l)), "{id} level {l}");
            }
            let last = p.knobs_at(p.ladder_len());
            assert!(last.resolution_scale <= p.start.resolution_scale);
        }
    }

    #[test]
    fn load_by_id_and_unknown() {
        assert_eq!(DeviceProfile::load("iphone-15").unwrap().target_fps, 30.0);
        let e = DeviceProfile::load("nokia-3310").unwrap_err();
        assert!(e.contains("iphone-15"), "{e}");
    }

    #[test]
    fn game_tuning_keeps_profiles_valid() {
        for (id, _) in BUILTIN {
            let mut p = DeviceProfile::load(id).unwrap();
            let n = p.ladder_len();
            p.keep_last(Knob::Fog).start_at(3);
            p.validate().unwrap_or_else(|e| panic!("{id}: {e}"));
            assert_eq!(p.ladder_len(), n, "{id}: keep_last only reorders");
            let fog_at = |p: &DeviceProfile| p.ladder.iter().position(|s| s.knob() == Knob::Fog);
            if let Some(i) = fog_at(&p) {
                assert!(p.ladder[i..].iter().all(|s| s.knob() == Knob::Fog), "{id}: fog rungs last");
            }
            assert_eq!(p.start_level, 3.min(n));
            p.start_fog(FogQuality::Medium).keep_last(Knob::Fog);
            p.validate().unwrap_or_else(|e| panic!("{id} start_fog: {e}"));
            assert!(p.knobs_at(0).fog >= FogQuality::Medium);
            p.min_fog(FogQuality::Medium);
            p.validate().unwrap_or_else(|e| panic!("{id} min_fog: {e}"));
            for l in 0..=p.ladder_len() {
                assert!(p.knobs_at(l).fog >= FogQuality::Medium, "{id} level {l}");
            }
            p.drop_knob(Knob::Resolution);
            p.validate().unwrap();
            assert!(p.ladder.iter().all(|s| s.knob() != Knob::Resolution));
        }
    }

    #[test]
    fn validate_rejects_non_degrading_rung() {
        let mut p = DeviceProfile::load("iphone-15").unwrap();
        p.ladder.insert(0, Step::ResolutionScale(1.5));
        assert!(p.validate().is_err());
    }
}
