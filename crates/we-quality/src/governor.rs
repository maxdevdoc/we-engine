//! Quality governor: keeps p95 GPU frame time under the profile budget by walking the profile's degrade ladder.
//!
//! Pure logic (no Bevy): feed it one [`FrameSample`] per frame, read [`Governor::knobs`] and the decision log.
//!
//! Control rules (all thresholds from [`GovernorTuning`](crate::profile::GovernorTuning)):
//! * **Signal**: p95 of GPU ms over a rolling window when timestamp queries work; otherwise p95 of the frame
//!   interval against the frame budget (vsync hides headroom, so thresholds are looser and upgrades rely on
//!   failure backoff). A source switch clears the window and is logged.
//! * **Fast down**: p95 > budget × `down_ratio` → one rung down (two when > `panic_ratio`), at most every
//!   `down_cooldown_s`, after `settle_frames` and half a window of fresh samples.
//! * **Slow up**: p95 < budget × `up_ratio` for `up_hold_s` × backoff with a full window → one rung up, but only
//!   if the cost predicted from the last measurement at that rung stays under budget × `predict_ratio`.
//!   The band between `up_ratio` and `down_ratio` holds (hysteresis).
//! * **No oscillation**: a down-step within `fail_window_s` after an up-step doubles the hold for that upgrade.
//! * **Thermal**: at an unchanged rung, a smoothed p95 rising above the early baseline × `rise_ratio` for
//!   `sustained_s` is reported; with `HoldUpgrades` it also blocks upgrades for `hold_s`.
//! * **A down-step has to buy something** (ADR 0027): on phones the GPU changes its clock with the load, so
//!   over a wide range of settings the measured GPU time stays where it was (iPhone 11: 25.3-25.9 ms from
//!   resolution 0.5 to 0.85 at a 33 ms frame). When the frame intervals ([`Governor::observe_frame`]) were on time
//!   (p95 <= frame budget × [`FRAMES_LATE_RATIO`]) before a down-step and still are after it, and the median GPU
//!   time did not fall by [`STEP_MIN_GAIN`], the step is undone and further down-steps wait [`STEP_HOLD_S`]
//!   (doubling after each such step, at most 16×) or until frames are late. One step is judged at a time. Without
//!   `observe_frame` this rule is off.
//! * Every change is a [`Decision`] with knob old → new, reason and the measured p95.

use crate::profile::{DeviceProfile, Knobs, ThermalAction};
use crate::stats::Rolling;
use serde::Serialize;
use serde_json::{Value, json};

/// One frame of measurements.
#[derive(Debug, Clone, Copy)]
pub struct FrameSample {
    /// Wall time since the previous sample, seconds.
    pub dt_s: f32,
    /// GPU time of the frame (timestamp queries), if available.
    pub gpu_ms: Option<f32>,
    /// Frame interval (CPU side, includes vsync waits), ms.
    pub frame_ms: f32,
    /// [`Governor::epoch`] the GPU sample's frame was rendered with (`None` = unknown, taken as current). GPU
    /// readback lags the knobs by several frames (Mac Chrome under load: work done ~180 ms = 5 frames after submit),
    /// so samples of the old rung still arrive after a change: they only advance time.
    pub gpu_epoch: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// p95 of GPU timestamp-query ms vs `gpu_budget_ms`.
    Gpu,
    /// p95 of frame interval vs `frame_budget_ms` (fallback; GPU time unavailable).
    Frame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionKind {
    Down,
    Up,
    /// Over budget at the deepest rung: nothing left to give up.
    Saturated,
    /// Frame time rising at fixed settings (thermal/power throttling suspected).
    Thermal,
    /// Measurement source changed (e.g. GPU timing came online).
    Source,
    /// A knob was frozen for the rest of the session (MSAA after warm-up: switching it rebuilds every
    /// pipeline, a multi-second hitch on phones).
    Lock,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct KnobChange {
    pub knob: &'static str,
    pub from: Value,
    pub to: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Decision {
    pub t_s: f64,
    pub frame: u64,
    pub kind: DecisionKind,
    pub level_from: usize,
    pub level_to: usize,
    pub changes: Vec<KnobChange>,
    pub reason: String,
    pub p95_ms: f32,
    pub budget_ms: f32,
    pub source: Source,
}

impl Decision {
    /// One line for logs / the "what was replaced" report, e.g.
    /// `down 0→1: resolution_scale 0.67→0.6 (p95 GPU 31.2 ms > 28.0 ms)`.
    pub fn line(&self) -> String {
        let ch: Vec<String> = self.changes.iter().map(|c| format!("{} {}→{}", c.knob, c.from, c.to)).collect();
        let kind = match self.kind {
            DecisionKind::Down => "down",
            DecisionKind::Up => "up",
            DecisionKind::Saturated => "saturated",
            DecisionKind::Thermal => "thermal",
            DecisionKind::Source => "source",
            DecisionKind::Lock => "lock",
        };
        format!(
            "{kind} {}→{}: {} ({})",
            self.level_from,
            self.level_to,
            if ch.is_empty() { "-".to_string() } else { ch.join(", ") },
            self.reason
        )
    }
}

fn r3(x: f32) -> Value {
    json!((x as f64 * 1000.0).round() / 1000.0)
}

/// Knobs as report JSON (rounded floats, lower-case fog).
pub fn knobs_json(k: &Knobs) -> Value {
    json!({
        "resolution_scale": r3(k.resolution_scale), "cluster_lod_px": r3(k.cluster_lod_px),
        "shadow_map_size": k.shadow_map_size, "shadow_cascades": k.shadow_cascades,
        "fog": k.fog.as_str(), "msaa": k.msaa, "reflections": k.reflections.as_str(), "upscale": k.upscale.as_str(),
        "point_shadows": k.point_shadows, "point_shadow_size": k.point_shadow_size,
        "shadow_filter": k.shadow_filter.as_str(), "effects": k.effects.as_str(),
    })
}

pub fn diff_knobs(a: &Knobs, b: &Knobs) -> Vec<KnobChange> {
    let mut v = vec![];
    let mut f = |knob: &'static str, x: Value, y: Value| {
        if x != y {
            v.push(KnobChange { knob, from: x, to: y });
        }
    };
    f("resolution_scale", r3(a.resolution_scale), r3(b.resolution_scale));
    f("cluster_lod_px", r3(a.cluster_lod_px), r3(b.cluster_lod_px));
    f("shadow_map_size", json!(a.shadow_map_size), json!(b.shadow_map_size));
    f("shadow_cascades", json!(a.shadow_cascades), json!(b.shadow_cascades));
    f("fog", json!(a.fog.as_str()), json!(b.fog.as_str()));
    f("msaa", json!(a.msaa), json!(b.msaa));
    f("reflections", json!(a.reflections.as_str()), json!(b.reflections.as_str()));
    f("upscale", json!(a.upscale.as_str()), json!(b.upscale.as_str()));
    f("point_shadows", json!(a.point_shadows), json!(b.point_shadows));
    f("point_shadow_size", json!(a.point_shadow_size), json!(b.point_shadow_size));
    f("shadow_filter", json!(a.shadow_filter.as_str()), json!(b.shadow_filter.as_str()));
    f("effects", json!(a.effects.as_str()), json!(b.effects.as_str()));
    v
}

#[derive(Debug, Clone, Default)]
struct Thermal {
    level_since: f64,
    ema: Option<f32>,
    baseline: Option<f32>,
    over_since: Option<f64>,
    hold_until: f64,
    events: u32,
}

const MAX_LOG: usize = 512;

/// Frame intervals are "late" when their median is above the frame budget × [`FRAMES_LATE_P50`] (most frames miss
/// their slot) or their p95 above the budget × this (30 fps: 50 ms, one frame in twenty takes three refreshes of a
/// 60 Hz display). Measured on iPhone 11 at a 33 ms frame (ADR 0027): p50 33-34 / p95 36-42 ms whatever the load
/// while the GPU keeps up, 43-47 / 51-55 ms when it does not.
pub const FRAMES_LATE_RATIO: f32 = 1.5;
pub const FRAMES_LATE_P50: f32 = 1.15;
/// A down-step taken while frames were on time must lower the median GPU time by at least this share, else it is
/// undone (the median: p95 of a window moves by this much on its own).
pub const STEP_MIN_GAIN: f32 = 0.05;
/// After an undone down-step: seconds before the next one may be tried while frames stay on time.
pub const STEP_HOLD_S: f64 = 60.0;
/// Frame intervals kept for the "on time" test, and how many are enough to say.
const FRAME_WINDOW: usize = 120;
const FRAME_MIN: usize = 60;

/// The browser is holding frames back, the scene is not slow: a covered or background window gets about 1 frame/s
/// (Windows Chrome, `visibilityState` still says `visible`) while the GPU is idle in between. Lowering quality on
/// such frames buys nothing, and the GPU, clocked down, reports long times for them.
pub fn throttled(interval_ms: f32, gpu_ms: Option<f32>) -> bool {
    interval_ms >= 500.0 && gpu_ms.is_some_and(|g| g < interval_ms * 0.25)
}

#[derive(Debug, Clone)]
pub struct Governor {
    profile: DeviceProfile,
    /// When false the governor measures but never changes knobs.
    pub enabled: bool,
    /// MSAA frozen at this sample count (see [`Governor::lock_msaa`]); ladder rungs that only change MSAA are skipped.
    msaa_lock: Option<u32>,
    level: usize,
    knobs: Knobs,
    window: Rolling,
    source: Option<Source>,
    t: f64,
    frame: u64,
    frames_since_change: usize,
    last_down_t: Option<f64>,
    last_up_t: Option<f64>,
    under_since: Option<f64>,
    /// Hold multiplier for upgrading *into* level i.
    backoff: Vec<f32>,
    /// Cost ratio of rung boundary i: p95 at level i / p95 at level i+1, measured right around a change
    /// (so load drift cancels out). Used to predict an upgrade before trying it.
    ratio: Vec<Option<f32>>,
    /// (level before, p95 before, time) of the last adjacent change, until the first full window after it.
    pending_ratio: Option<(usize, f32, f64)>,
    /// Seconds of samples in the current window (time-based minimum for slow frame rates).
    window_s: f64,
    thermal: Thermal,
    saturated_t: Option<f64>,
    log: Vec<Decision>,
    log_dropped: usize,
    last_p95: Option<f32>,
    /// Bumped on every knob change ([`Governor::epoch`]).
    epoch: u64,
    /// GPU samples of an older epoch dropped so far (stale readbacks).
    stale: u64,
    /// Intervals of the last frames ([`Governor::observe_frame`]).
    frames: Rolling,
    /// A down-step taken while frames were on time: (level before, median GPU ms before), until its first full window.
    trial: Option<(usize, f32)>,
    /// [`Governor::observe_frame`] is in use.
    frames_fed: bool,
    /// No down-step before this time while frames are on time (after an undone step).
    hold_down_until: f64,
    /// Multiplier of [`STEP_HOLD_S`]: doubles with every undone step, back to 1 when a step lowers the GPU time.
    hold_backoff: f64,
    /// Down-steps undone so far.
    undone: u32,
}

impl Governor {
    pub fn new(profile: DeviceProfile) -> Self {
        Self::with_level(profile, 0)
    }

    /// Start at a given rung (e.g. a cached level from the previous session).
    pub fn with_level(profile: DeviceProfile, level: usize) -> Self {
        let n = profile.ladder_len();
        let level = level.min(n);
        let w = profile.governor.window_frames.max(4);
        Governor {
            knobs: profile.knobs_at(level),
            enabled: true,
            msaa_lock: None,
            level,
            window: Rolling::new(w),
            source: None,
            t: 0.0,
            frame: 0,
            frames_since_change: 0,
            last_down_t: None,
            last_up_t: None,
            under_since: None,
            backoff: vec![1.0; n + 1],
            ratio: vec![None; n + 1],
            pending_ratio: None,
            window_s: 0.0,
            thermal: Thermal::default(),
            saturated_t: None,
            log: vec![],
            log_dropped: 0,
            last_p95: None,
            epoch: 0,
            stale: 0,
            frames: Rolling::new(FRAME_WINDOW),
            trial: None,
            frames_fed: false,
            hold_down_until: 0.0,
            hold_backoff: 1.0,
            undone: 0,
            profile,
        }
    }

    pub fn profile(&self) -> &DeviceProfile {
        &self.profile
    }

    /// Freezes MSAA at its current value for the rest of the session. Changing the sample count rebuilds every
    /// render pipeline that draws into the MSAA target (measured: 3.4 s frozen frame on iPhone 11), so it may
    /// only change during warm-up / behind a loading screen. Afterwards rungs that only change MSAA are skipped
    /// in both directions and the other knobs carry the load. Returns the decision logged (None if already locked).
    pub fn lock_msaa(&mut self, why: &str) -> Option<Decision> {
        self.decide_msaa(false, why)
    }

    /// Like [`Governor::lock_msaa`], but first drops MSAA to the profile's lowest sample count when `drop` (the
    /// warm-up showed the scene is heavy for this device). Call it while the switch is still invisible
    /// (loading / warm-up): this is the one pipeline rebuild MSAA will cost.
    pub fn decide_msaa(&mut self, drop: bool, why: &str) -> Option<Decision> {
        if self.msaa_lock.is_some() {
            return None;
        }
        let old = self.knobs.clone();
        if drop {
            self.knobs.msaa = *self.profile.knobs.msaa.iter().min().unwrap_or(&1);
        }
        if self.knobs != old {
            self.epoch += 1;
            self.window.clear();
            self.window_s = 0.0;
            self.frames_since_change = 0;
        }
        self.msaa_lock = Some(self.knobs.msaa);
        let d = Decision {
            t_s: self.t,
            frame: self.frame,
            kind: DecisionKind::Lock,
            level_from: self.level,
            level_to: self.level,
            changes: diff_knobs(&old, &self.knobs),
            reason: format!("msaa frozen at {}x ({why}): switching rebuilds every pipeline (seconds on phones); other knobs carry the load", self.knobs.msaa),
            p95_ms: self.last_p95.unwrap_or(0.0),
            budget_ms: self.profile.gpu_budget_ms,
            source: self.source.unwrap_or(Source::Gpu),
        };
        self.push(d.clone());
        Some(d)
    }

    pub fn msaa_locked(&self) -> Option<u32> {
        self.msaa_lock
    }

    /// Knobs at `level` with the frozen MSAA applied.
    fn effective(&self, level: usize) -> Knobs {
        let mut k = self.profile.knobs_at(level);
        if let Some(m) = self.msaa_lock {
            k.msaa = m;
        }
        k
    }
    pub fn knobs(&self) -> &Knobs {
        &self.knobs
    }
    pub fn level(&self) -> usize {
        self.level
    }
    pub fn max_level(&self) -> usize {
        self.profile.ladder_len()
    }
    pub fn decisions(&self) -> &[Decision] {
        &self.log
    }
    pub fn source(&self) -> Option<Source> {
        self.source
    }
    pub fn time_s(&self) -> f64 {
        self.t
    }
    /// p95 of the current window (the controlled signal), if any samples.
    pub fn p95(&self) -> Option<f32> {
        self.last_p95
    }
    pub fn thermal_events(&self) -> u32 {
        self.thermal.events
    }
    /// Knob-change counter: tag each GPU sample with the epoch its frame was recorded at
    /// ([`FrameSample::gpu_epoch`]) so samples of the previous knobs are not measured against the new ones.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    /// GPU samples dropped because they were recorded before the last knob change.
    pub fn stale_samples(&self) -> u64 {
        self.stale
    }
    /// One frame interval of the wall clock, ms: call it for every frame (GPU samples may come for every N-th frame only, and on iOS
    /// those are the slow ones: a timed frame does not overlap the next). Lets the governor see whether the player
    /// gets the frames in time, which the GPU time alone does not say on devices that scale the GPU clock.
    pub fn observe_frame(&mut self, frame_ms: f32) {
        if frame_ms.is_finite() && frame_ms > 0.0 {
            self.frames.push(frame_ms);
            self.frames_fed = true;
        }
    }
    /// p95 of the last frame intervals (about 4 s at 30 fps), once enough of them were seen.
    pub fn frame_p95(&self) -> Option<f32> {
        if self.frames.len() >= FRAME_MIN { self.frames.p95() } else { None }
    }
    /// Whether frames arrive in time (see [`FRAMES_LATE_RATIO`]); `None` while unknown.
    fn frames_on_time(&self) -> Option<bool> {
        let b = self.profile.frame_budget_ms;
        self.frame_p95().map(|p| p <= b * FRAMES_LATE_RATIO && self.frames.p50().is_some_and(|m| m <= b * FRAMES_LATE_P50))
    }
    /// Down-steps undone because they did not lower the GPU time while frames were on time.
    pub fn undone_steps(&self) -> u32 {
        self.undone
    }

    fn budget(&self, src: Source) -> f32 {
        match src {
            Source::Gpu => self.profile.gpu_budget_ms,
            Source::Frame => self.profile.frame_budget_ms,
        }
    }

    /// (down threshold, up threshold) in ms for the source.
    pub fn thresholds(&self, src: Source) -> (f32, f32) {
        let g = &self.profile.governor;
        let b = self.budget(src);
        match src {
            Source::Gpu => (b * g.down_ratio, b * g.up_ratio),
            // Frame interval is quantized by vsync: no headroom visible; over = missing vsync often.
            Source::Frame => (b * 1.2, b * 1.05),
        }
    }

    fn push(&mut self, d: Decision) {
        if self.log.len() == MAX_LOG {
            self.log.remove(0);
            self.log_dropped += 1;
        }
        self.log.push(d);
    }

    /// Feed one frame. Returns the decisions made in this frame (usually none).
    pub fn tick(&mut self, s: FrameSample) -> Vec<Decision> {
        let before = self.log.len() + self.log_dropped;
        self.tick_inner(s);
        let after = self.log.len() + self.log_dropped;
        let n = (after - before).min(self.log.len());
        self.log[self.log.len() - n..].to_vec()
    }

    fn tick_inner(&mut self, s: FrameSample) {
        let dt = s.dt_s.max(0.0) as f64;
        self.t += dt;
        self.frame += 1;
        let (v, src) = match s.gpu_ms {
            Some(g) if g.is_finite() && g > 0.0 => (g, Source::Gpu),
            _ => (s.frame_ms, Source::Frame),
        };
        if src == Source::Gpu && s.gpu_epoch.is_some_and(|e| e != self.epoch) {
            self.stale += 1;
            return; // rendered with the previous knobs
        }
        if self.source != Some(src) {
            let prev = self.source;
            self.source = Some(src);
            self.window.clear();
            self.window_s = 0.0;
            self.frames_since_change = 0;
            self.thermal = Thermal { level_since: self.t, hold_until: self.thermal.hold_until, events: self.thermal.events, ..Default::default() };
            self.push(Decision {
                t_s: self.t,
                frame: self.frame,
                kind: DecisionKind::Source,
                level_from: self.level,
                level_to: self.level,
                changes: vec![],
                reason: match (prev, src) {
                    (None, Source::Gpu) => "controlling p95 GPU ms (timestamp queries)".into(),
                    (None, Source::Frame) => "GPU time unavailable: controlling p95 frame interval vs frame budget".into(),
                    (Some(_), Source::Gpu) => "GPU timing came online: switching to p95 GPU ms".into(),
                    (Some(_), Source::Frame) => "GPU timing lost: falling back to frame interval".into(),
                },
                p95_ms: v,
                budget_ms: self.budget(src),
                source: src,
            });
        }
        self.frames_since_change += 1;
        // Settle: skip the first frames after a change (re-created pipelines/textures), but never more than
        // ~0.3 s worth at very low frame rates. Epoch-tagged GPU samples are known to be of the new knobs already
        // (stale ones were dropped above): 3 are enough.
        let settle = if src == Source::Gpu && s.gpu_epoch.is_some() { self.profile.governor.settle_frames.min(3) } else { self.profile.governor.settle_frames };
        if self.window.is_empty() {
            self.window_s += dt; // time spent settling
            if self.frames_since_change <= settle && !(self.frames_since_change >= 2 && self.window_s > 0.3) {
                return;
            }
            self.window_s = 0.0;
        }
        self.window_s += dt;
        self.window.push(v);
        let min = (self.window.cap() / 2).max(4);
        // Over budget in every sample since the change: no need for half a window of evidence (a heavy scene runs
        // at a few fps: half a window is seconds per rung). Far over (> panic): 4 samples; over: 8 and 0.25 s.
        let g = &self.profile.governor;
        let low = self.window.min().unwrap_or(0.0);
        let n = self.window.len();
        let far = self.enabled
            && ((n >= 4 && self.window_s >= 0.1 && low > self.budget(src) * g.panic_ratio)
                || (n >= 8 && self.window_s >= 0.25 && low > self.thresholds(src).0));
        if self.window.len() < min && !(self.window.len() >= 4 && self.window_s >= 1.0) && !far {
            return;
        }
        let p95 = self.window.p95().unwrap_or(v);
        self.last_p95 = Some(p95);
        let budget = self.budget(src);
        let (down_th, up_th) = self.thresholds(src);
        let full = self.window.is_full() || (self.window.len() >= 8 && self.window_s >= 2.0);
        if full {
            if let Some((from, before, t)) = self.pending_ratio.take()
                && self.t - t < 15.0
                && from.abs_diff(self.level) == 1
                && p95 > 0.0
            {
                let (lo_cost, hi_cost) = if from < self.level { (before, p95) } else { (p95, before) };
                self.ratio[from.min(self.level)] = Some((lo_cost / hi_cost).max(1.0));
            }
            self.observe_thermal(p95, dt as f32, src);
        }
        if !self.enabled {
            return;
        }
        // The first full window after a down-step taken while frames were on time: did it buy anything?
        if full && let Some((from, before)) = self.trial.take() {
            let now = self.window.p50().unwrap_or(p95);
            if src == Source::Gpu && from < self.level && self.frames_on_time() == Some(true) && now > before * (1.0 - STEP_MIN_GAIN) {
                let hold = STEP_HOLD_S * self.hold_backoff;
                self.hold_down_until = self.t + hold;
                self.hold_backoff = (self.hold_backoff * 2.0).min(16.0);
                self.undone += 1;
                let reason = format!(
                    "rung {} bought nothing: median GPU {before:.1} → {now:.1} ms with frames on time (p95 {:.0} ms): the GPU time is not bound by the load here (clock scaling); next try in {hold:.0} s or when frames are late",
                    self.level,
                    self.frame_p95().unwrap_or(0.0)
                );
                self.change_level(from, DecisionKind::Up, reason, p95, budget, src);
                return;
            }
            self.hold_backoff = 1.0;
        }
        let g = self.profile.governor.clone();
        if p95 > down_th {
            self.under_since = None;
            if self.last_down_t.is_some_and(|d| self.t - d < g.down_cooldown_s as f64) {
                return;
            }
            // an undone step a moment ago: no new try while the player gets the frames in time
            // ADR 0027: with frames on time a step has to prove itself. Not known yet whether they are (the
            // first frames): wait, unless far over budget. An undone step a moment ago, or a step still
            // being judged: no new one while frames are not late.
            let on_time = if src == Source::Gpu && self.frames_fed { self.frames_on_time() } else { Some(false) };
            if on_time.is_none() && p95 <= budget * g.panic_ratio {
                return;
            }
            let on_time = on_time == Some(true);
            if on_time && (self.t < self.hold_down_until || self.trial.is_some()) {
                return;
            }
            if self.level >= self.max_level() {
                if self.saturated_t.is_none_or(|t| self.t - t > 10.0) {
                    self.saturated_t = Some(self.t);
                    self.push(Decision {
                        t_s: self.t,
                        frame: self.frame,
                        kind: DecisionKind::Saturated,
                        level_from: self.level,
                        level_to: self.level,
                        changes: vec![],
                        reason: format!(
                            "p95 {} {p95:.1} ms > {down_th:.1} ms at the deepest rung: scene too heavy for profile {}",
                            src_name(src),
                            self.profile.id
                        ),
                        p95_ms: p95,
                        budget_ms: budget,
                        source: src,
                    });
                }
                return;
            }
            // An upgrade that ends in a down-step soon after was a mistake: make the next one wait longer.
            if let Some(up) = self.last_up_t
                && self.t - up < g.fail_window_s as f64
            {
                let b = &mut self.backoff[self.level];
                *b = (*b * 2.0).min(32.0);
            }
            let steps = if p95 > budget * g.panic_ratio { 2 } else { 1 };
            // A down-step after a long stable stay at this rung means the load or the device changed
            // (content got heavier, or thermal/power throttling): say so in the log.
            let stable_s = self.t - self.thermal.level_since;
            let note = if stable_s > 30.0 { format!("; after {stable_s:.0} s stable at rung {}: heavier content or throttling", self.level) } else { String::new() };
            let mut to = (self.level + steps).min(self.max_level());
            // skip rungs that change nothing (an MSAA rung after MSAA was frozen)
            while to < self.max_level() && self.effective(to) == self.knobs {
                to += 1;
            }
            if self.effective(to) == self.knobs {
                return; // only frozen rungs left below: nothing to give up (saturation reported next time)
            }
            let reason = format!(
                "p95 {} {p95:.1} ms > {down_th:.1} ms{}",
                src_name(src),
                if steps > 1 { format!(" (> {:.0}% of budget: 2 rungs)", g.panic_ratio * 100.0) } else { String::new() }
            ) + &note;
            let (from, median) = (self.level, self.window.p50());
            self.change_level(to, DecisionKind::Down, reason, p95, budget, src);
            if on_time {
                self.trial = median.map(|m| (from, m));
            }
        } else if p95 < up_th && self.level > 0 {
            if !full || self.t < self.thermal.hold_until {
                return;
            }
            let since = *self.under_since.get_or_insert(self.t);
            let hold = g.up_hold_s as f64 * self.backoff[self.level - 1] as f64;
            if self.t - since < hold {
                return;
            }
            let mut target = self.level - 1;
            while target > 0 && self.effective(target) == self.knobs {
                target -= 1;
            }
            if self.effective(target) == self.knobs {
                return;
            }
            let predicted = self.predict(target, p95);
            if predicted.is_some_and(|p| p >= budget * g.predict_ratio) {
                // Known to be too expensive at the current load: keep waiting.
                self.under_since = Some(self.t);
                return;
            }
            let reason = match predicted {
                Some(p) => format!(
                    "p95 {} {p95:.1} ms < {up_th:.1} ms for {hold:.1} s; predicted {p:.1} ms at rung {target}",
                    src_name(src)
                ),
                None => format!("p95 {} {p95:.1} ms < {up_th:.1} ms for {hold:.1} s", src_name(src)),
            };
            self.change_level(target, DecisionKind::Up, reason, p95, budget, src);
        } else {
            // Dead band: hold.
            self.under_since = None;
        }
    }

    /// Predicted p95 one rung up: the current p95 times the cost ratio measured around the last change across
    /// that rung boundary. `None` = never measured (explore).
    fn predict(&self, target: usize, p95_now: f32) -> Option<f32> {
        // ratios of every boundary crossed (frozen rungs measure ~1.0 or were never measured)
        (target..self.level).try_fold(p95_now, |p, i| self.ratio[i].map(|r| p * r))
    }

    fn change_level(&mut self, to: usize, kind: DecisionKind, reason: String, p95: f32, budget: f32, src: Source) {
        let from = self.level;
        let new = self.effective(to);
        let changes = diff_knobs(&self.knobs, &new);
        self.level = to;
        self.knobs = new;
        self.epoch += 1;
        self.window.clear();
        self.window_s = 0.0;
        self.frames_since_change = 0;
        self.under_since = None;
        // (the frame window is kept: a few slow frames right after a change must not read as "late")
        self.trial = None;
        self.pending_ratio = Some((from, p95, self.t));
        match kind {
            DecisionKind::Down => self.last_down_t = Some(self.t),
            DecisionKind::Up => self.last_up_t = Some(self.t),
            _ => {}
        }
        self.thermal = Thermal { level_since: self.t, hold_until: self.thermal.hold_until, events: self.thermal.events, ..Default::default() };
        self.push(Decision { t_s: self.t, frame: self.frame, kind, level_from: from, level_to: to, changes, reason, p95_ms: p95, budget_ms: budget, source: src });
    }

    fn observe_thermal(&mut self, p95: f32, dt: f32, src: Source) {
        let pol = self.profile.thermal.clone();
        let th = &mut self.thermal;
        let a = (dt / 5.0).clamp(0.0, 1.0); // ~5 s EMA
        let ema = match th.ema {
            Some(e) => e + (p95 - e) * a,
            None => p95,
        };
        th.ema = Some(ema);
        let at_level = self.t - th.level_since;
        if at_level <= pol.baseline_s as f64 {
            th.baseline = Some(th.baseline.map_or(ema, |b| b.min(ema)));
            return;
        }
        let Some(base) = th.baseline else { return };
        if ema > base * pol.rise_ratio {
            let since = *th.over_since.get_or_insert(self.t);
            if self.t - since >= pol.sustained_s as f64 {
                th.events += 1;
                th.over_since = None;
                th.baseline = Some(ema); // re-arm on further drift
                let hold = matches!(pol.action, ThermalAction::HoldUpgrades);
                if hold {
                    th.hold_until = self.t + pol.hold_s as f64;
                }
                let d = Decision {
                    t_s: self.t,
                    frame: self.frame,
                    kind: DecisionKind::Thermal,
                    level_from: self.level,
                    level_to: self.level,
                    changes: vec![],
                    reason: format!(
                        "p95 {} rose {base:.1} → {ema:.1} ms (×{:.2}) at fixed settings for {:.0} s: thermal/power throttling suspected{}",
                        src_name(src),
                        ema / base,
                        pol.sustained_s,
                        if hold { format!("; upgrades held {:.0} s", pol.hold_s) } else { String::new() }
                    ),
                    p95_ms: p95,
                    budget_ms: self.budget(src),
                    source: src,
                };
                self.push(d);
            }
        } else {
            th.over_since = None;
        }
    }

    /// Governor state for the run report.
    pub fn to_json(&self) -> Value {
        let start = self.profile.knobs_at(0);
        let k = &self.knobs;
        let rel = k.resolution_scale as f64 / start.resolution_scale as f64;
        let recent: Vec<&Decision> = self.log.iter().rev().take(64).collect::<Vec<_>>().into_iter().rev().collect();
        json!({
            "profile": self.profile.id,
            "enabled": self.enabled,
            "source": self.source,
            "level": self.level,
            "max_level": self.max_level(),
            "start_level": self.profile.start_level,
            "ladder": self.profile.ladder.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>(),
            "knobs": knobs_json(k),
            "start_knobs": knobs_json(&start),
            "vs_start": {
                "changes": diff_knobs(&start, k),
                "pixel_ratio": (rel * rel * 1000.0).round() / 1000.0,
            },
            "p95_ms": self.last_p95.map(|x| (x as f64 * 100.0).round() / 100.0),
            "budget_ms": self.source.map(|s| self.budget(s)),
            "thermal_events": self.thermal.events,
            "stale_gpu_samples": self.stale,
            "undone_steps": self.undone,
            "frame_p95_ms": self.frame_p95(),
            "decision_count": self.log.len() + self.log_dropped,
            "decisions": recent,
            "t_s": self.t,
        })
    }
}

fn src_name(s: Source) -> &'static str {
    match s {
        Source::Gpu => "GPU",
        Source::Frame => "frame",
    }
}
