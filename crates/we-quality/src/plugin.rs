//! Bevy runtime of the quality layer: GPU timing → rolling stats → governor → knobs applied to the scene.
//!
//! ```ignore
//! app.add_plugins(QualityPlugin::new(DeviceProfile::load("iphone-15")?));
//! commands.spawn((Camera3d::default(), GovernedCamera, ScaledCamera)); // MSAA + resolution scale governed
//! ```
//! Knobs applied by the plugin: `resolution_scale` (cameras with [`ScaledCamera`] render into a scaled image,
//! upscaled to the window by a blit pass), `msaa` ([`GovernedCamera`]), `shadow_map_size`
//! (`DirectionalLightShadowMap`), `shadow_cascades` (every directional light's `CascadeShadowConfig`),
//! `cluster_lod_px` ([`ClusterLodThreshold`], read by the cluster runtime), `point_shadow_size`
//! (`PointLightShadowMap`, shared with spot lights), `point_shadows` (of the `PointLight`s the game gave
//! `shadow_maps_enabled`, the nearest N to the camera keep it: [`PointShadowBudget`]), `shadow_filter`
//! (`ShadowFilteringMethod` on every `Camera3d`, written on new cameras and on a knob change: the knob owns it; a
//! game picks it with `DeviceProfile::start_shadow_filter` / `drop_knob`). `fog` is app-specific: read
//! [`QualityKnobs`] (change-detected) and map it to your fog/volumetric settings.

use crate::governor::{Decision, FrameSample, Governor};
use crate::gpu_timing::{GpuTimingPlugin, GpuTimingShared};
use crate::profile::{DeviceProfile, Knobs};
use crate::report::{GpuStatus, Timings};
use bevy::camera::{RenderTarget, Viewport};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::image::ImageSampler;
use bevy::light::{CascadeShadowConfig, CascadeShadowConfigBuilder, DirectionalLightShadowMap, PointLightShadowMap, ShadowFilteringMethod};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureFormat};
use bevy::render::view::Msaa;
use bevy::window::PrimaryWindow;
use serde_json::Value;

/// Cluster LOD error threshold in screen pixels (bigger = coarser = cheaper). Written by the governor
/// (knob `cluster_lod_px`), read by the cluster runtime.
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct ClusterLodThreshold(pub f32);

impl Default for ClusterLodThreshold {
    fn default() -> Self {
        ClusterLodThreshold(1.0)
    }
}

#[derive(Resource, Clone, Debug)]
pub struct ActiveProfile(pub DeviceProfile);

/// The governor (pure controller) as a resource.
#[derive(Resource, Deref, DerefMut)]
pub struct QualityGovernor(pub Governor);

/// Rolling GPU/frame statistics.
#[derive(Resource, Deref, DerefMut)]
pub struct FrameTimings(pub Timings);

/// Knob values currently applied (change-detected: react with `Res<QualityKnobs>::is_changed`).
#[derive(Resource, Clone, Debug, PartialEq, Deref)]
pub struct QualityKnobs(pub Knobs);

/// Decisions made in the current frame (cleared every frame) — forward them to logs/beacons.
#[derive(Resource, Default, Debug)]
pub struct NewDecisions(pub Vec<Decision>);

/// Camera whose `Msaa` follows the governor.
#[derive(Component, Default, Clone, Copy)]
pub struct GovernedCamera;

/// Camera that renders at `resolution_scale` of the window into an offscreen image which a blit pass then
/// stretches over the window (bilinear upscale).
#[derive(Component, Default, Clone, Copy)]
pub struct ScaledCamera;

/// The 2D camera that brings the scaled image to the window (bilinear blit, or the TAA present pass).
#[derive(Component, Default, Clone, Copy)]
pub struct UpscaleCamera;

/// Knob values pinned regardless of the governor (`?scale=`, `?upscale=` in the facade): measurements of one
/// setting with everything else on the ladder.
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub struct KnobOverrides {
    pub resolution_scale: Option<f32>,
    pub upscale: Option<crate::profile::Upscale>,
}

impl KnobOverrides {
    pub fn apply(&self, mut k: Knobs) -> Knobs {
        if let Some(s) = self.resolution_scale {
            k.resolution_scale = s.clamp(0.1, 2.0);
        }
        if let Some(u) = self.upscale {
            k.upscale = u;
        }
        k
    }
}

/// Offscreen target of the [`ScaledCamera`].
#[derive(Resource, Debug, Clone)]
pub struct ScaledTarget {
    pub image: Handle<Image>,
    /// Current offscreen size in pixels.
    pub size: UVec2,
    /// Window physical size it was derived from.
    pub window: UVec2,
    /// Allocated texture size: the window at the profile's largest resolution scale. Resolution changes only
    /// move the camera viewport inside it (no texture re-allocation: no pipeline/bind-group churn, no
    /// freed-texture hazards on WebGPU); only a window resize re-allocates.
    pub alloc: UVec2,
}

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum QualitySystems {
    Measure,
    Govern,
    Apply,
}

pub struct QualityPlugin {
    pub profile: DeviceProfile,
    /// Governor changes knobs (false = measure and report only).
    pub governor: bool,
    /// Add [`GpuTimingPlugin`].
    pub gpu_timing: bool,
    /// Initial ladder rung (0 = best quality).
    pub start_level: usize,
    /// Knobs pinned over the governor's choice.
    pub overrides: KnobOverrides,
    /// Per-pass GPU marks (`gpu_passes_ms`; small cost per mark, so off by default).
    pub gpu_passes: bool,
    /// Temporal upscaler tuning (`upscale = taa`).
    pub upscale_settings: crate::upscale::UpscaleSettings,
    /// GPU timestamps on every N-th frame only (profile `gpu_timing_every`; see [`crate::gpu_timing::GpuTimingEvery`]).
    pub gpu_timing_every: u32,
    /// Time 8 times fewer frames once the quality has settled: on iOS a timed frame comes late (ADR 0041). Only with
    /// `gpu_timing_every` > 1. Off for measurements, which need the samples.
    pub gpu_timing_rests: bool,
    /// End-of-frame timestamp from a compute pass instead of the swapchain load/store pass (`?gpuend=compute`).
    pub gpu_end_compute: bool,
    /// A/B of ADR 0024 (`?govfeed=last`): feed the governor the newest GPU sample every frame, untagged (repeated
    /// while no readback arrives, old-rung frames counted at the new rung), as before.
    pub feed_last: bool,
}

impl QualityPlugin {
    pub fn new(profile: DeviceProfile) -> Self {
        let every = profile.gpu_timing_every.unwrap_or(1).max(1);
        QualityPlugin { profile, governor: true, gpu_timing: true, start_level: 0, overrides: KnobOverrides::default(), gpu_passes: false, upscale_settings: Default::default(), gpu_timing_every: every, gpu_timing_rests: false, gpu_end_compute: false, feed_last: false }
    }
}

impl Plugin for QualityPlugin {
    fn build(&self, app: &mut App) {
        let mut gov = Governor::with_level(self.profile.clone(), self.start_level);
        gov.enabled = self.governor;
        let k = self.overrides.apply(gov.knobs().clone());
        let window = self.profile.governor.window_frames.max(60) * 2;
        let max_scale = (0..=self.profile.ladder_len())
            .map(|l| self.overrides.apply(self.profile.knobs_at(l)).resolution_scale)
            .fold(0.0f32, f32::max);
        app.insert_resource(MaxResolutionScale(max_scale))
            .insert_resource(ActiveProfile(self.profile.clone()))
            .insert_resource(ClusterLodThreshold(k.cluster_lod_px))
            .insert_resource(DirectionalLightShadowMap { size: k.shadow_map_size as usize })
            .insert_resource(PointLightShadowMap { size: k.point_shadow_size as usize })
            .insert_resource(QualityKnobs(k))
            .insert_resource(QualityGovernor(gov))
            .insert_resource(self.overrides.clone())
            .insert_resource(FrameTimings(Timings::new(window)))
            .init_resource::<NewDecisions>()
            .init_resource::<FreshGpu>()
            .init_resource::<FrameDivisor>()
            .insert_resource(FeedLast(self.feed_last))
            .insert_resource(TimingRest { on: self.gpu_timing_rests && self.gpu_timing_every > 1, ..default() })
            .configure_sets(Update, (QualitySystems::Measure, QualitySystems::Govern, QualitySystems::Apply).chain())
            .add_systems(Update, measure.in_set(QualitySystems::Measure))
            .add_systems(Update, govern.in_set(QualitySystems::Govern))
            .add_systems(
                Update,
                (
                    apply_knobs,
                    apply_new_cameras,
                    budget_point_shadows,
                    setup_scaled_camera,
                    update_scaled_target,
                    crate::upscale::apply_upscale,
                )
                    .chain()
                    .in_set(QualitySystems::Apply),
            );
        crate::upscale::build(app);
        crate::blit::build(app);
        app.insert_resource(self.upscale_settings.clone());
        if self.gpu_timing {
            if let Some(ra) = app.get_sub_app_mut(bevy::render::RenderApp) {
                ra.insert_resource(crate::gpu_timing::GpuPassMarks(self.gpu_passes));
                ra.insert_resource(crate::gpu_timing::GpuTimingEvery(self.gpu_timing_every.max(1)));
                ra.insert_resource(crate::gpu_timing::GpuEndCompute(self.gpu_end_compute));
            }
            app.add_plugins(GpuTimingPlugin);
        }
    }
}

#[derive(Resource)]
pub(crate) struct FeedLast(bool);

/// Seconds without a knob change after which frames are timed rarely.
const REST_AFTER_S: f32 = 15.0;

/// When to time frames rarely ([`QualityPlugin::gpu_timing_rests`]).
#[derive(Resource, Default)]
pub(crate) struct TimingRest {
    on: bool,
    epoch: u64,
    quiet_s: f32,
}

impl TimingRest {
    fn frame(&mut self, epoch: u64, dt_s: f32) -> bool {
        self.quiet_s = if epoch == self.epoch { self.quiet_s + dt_s.min(0.25) } else { 0.0 };
        self.epoch = epoch;
        self.on && self.quiet_s > REST_AFTER_S
    }
}

#[cfg(test)]
#[test]
fn timing_rests_until_a_knob_changes() {
    let mut r = TimingRest { on: true, ..default() };
    let run = |r: &mut TimingRest, epoch, frames| (0..frames).map(|_| r.frame(epoch, 1.0 / 60.0)).last().unwrap();
    assert!(!run(&mut r, 0, 600) && run(&mut r, 0, 600));
    assert!(!run(&mut r, 1, 1) && !run(&mut r, 1, 600) && run(&mut r, 1, 600));
    assert!(!run(&mut TimingRest::default(), 0, 6000));
}

/// GPU samples that arrived this frame, with their knob epoch (fed to the governor one by one).
#[derive(Resource, Default)]
pub(crate) struct FreshGpu(Vec<(f32, u64)>);

fn measure(time: Res<Time<Real>>, mut t: ResMut<FrameTimings>, shared: Option<Res<GpuTimingShared>>, mut fresh: ResMut<FreshGpu>) {
    fresh.0.clear();
    let dt = time.delta_secs() * 1000.0;
    if dt > 0.0 {
        t.push_frame(dt);
    }
    match shared {
        None => t.gpu_status = GpuStatus::Disabled,
        Some(sh) => {
            let mut sh = sh.0.lock().unwrap();
            for (ms, epoch) in sh.samples.drain(..) {
                t.push_gpu(ms);
                if ms.is_finite() && ms > 0.0 && ms < 10_000.0 {
                    fresh.0.push((ms, epoch));
                }
            }
            for (name, ms) in std::mem::take(&mut sh.stages) {
                t.push_stage(&name, ms);
            }
            t.gpu_invalid = sh.invalid as u64;
            if t.gpu_status != GpuStatus::Ok || sh.status != GpuStatus::Pending {
                t.gpu_status = sh.status;
            }
        }
    }
}

/// Refreshes per drawn frame when the page draws less often than the profile's target on purpose (an even half rate).
/// The governor divides frame intervals by it: a rate chosen by the game is not a late frame.
#[derive(Resource, Clone, Copy, Debug)]
pub struct FrameDivisor(pub f32);

impl Default for FrameDivisor {
    fn default() -> Self {
        FrameDivisor(1.0)
    }
}

/// Seconds after the first frame during which the governor only watches: the first frames carry pipeline
/// compilation and asset upload hitches that say nothing about steady-state cost.
pub const WARMUP_S: f32 = 2.0;
/// …and at least this many frames (cold starts on phones run at a few fps for seconds).
pub const WARMUP_FRAMES: u64 = 60;

#[allow(clippy::too_many_arguments)]
fn govern(
    time: Res<Time<Real>>,
    t: Res<FrameTimings>,
    mut gov: ResMut<QualityGovernor>,
    mut new: ResMut<NewDecisions>,
    mut warm: Local<f32>,
    fresh: Res<FreshGpu>,
    shared: Option<Res<GpuTimingShared>>,
    mut carry: Local<f32>,
    (feed_last, divisor, mut rest): (Res<FeedLast>, Res<FrameDivisor>, ResMut<TimingRest>),
    mut wall: Local<Option<bevy::platform::time::Instant>>,
) {
    new.0.clear();
    // The frame interval the player sees: the wall clock, not `Time` (pinned-pose runs step time by a fixed 1/60 s).
    let now = bevy::platform::time::Instant::now();
    let wall_ms = wall.replace(now).map(|prev| now.duration_since(prev).as_secs_f32() * 1000.0);
    // frames recorded from now on render with the current knobs (also after an MSAA decision made outside `govern`)
    let publish = |g: &Governor| {
        if let Some(sh) = &shared {
            sh.0.lock().unwrap().epoch = g.epoch();
        }
    };
    publish(&gov);
    let dt = time.delta_secs();
    let resting = rest.frame(gov.epoch(), dt);
    if let Some(sh) = &shared {
        sh.0.lock().unwrap().rest = resting;
    }
    if dt <= 0.0 || t.frames < 2 {
        return;
    }
    if *warm < WARMUP_S || t.frames < WARMUP_FRAMES {
        *warm += dt.min(0.25);
        return;
    }
    // Before the first GPU sample arrives (readback is 1-3 frames late) don't fall back to the frame
    // interval: that would log a spurious source switch. Wait up to ~1 s.
    if t.gpu_status == GpuStatus::Pending && t.frames < 60 {
        return;
    }
    let frame_ms = dt * 1000.0 / divisor.0;
    if wall_ms.is_some_and(|ms| crate::governor::throttled(ms, t.gpu_last())) {
        return;
    }
    if let Some(ms) = wall_ms {
        gov.observe_frame(ms / divisor.0);
    }
    let mut samples = vec![];
    if feed_last.0 {
        samples.push(FrameSample { dt_s: dt, gpu_ms: t.gpu_last(), frame_ms, gpu_epoch: None });
    } else if t.gpu_last().is_some() {
        // One tick per GPU readback that arrived, tagged with the knob epoch of its frame (readback lags several
        // frames: samples of the previous rung are dropped by the governor); none this frame = time carried.
        *carry += dt;
        for (i, &(ms, epoch)) in fresh.0.iter().enumerate() {
            let dt_s = if i == 0 { std::mem::take(&mut *carry) } else { 0.0 };
            samples.push(FrameSample { dt_s, gpu_ms: Some(ms), frame_ms, gpu_epoch: Some(epoch) });
        }
    } else {
        samples.push(FrameSample { dt_s: dt + std::mem::take(&mut *carry), gpu_ms: None, frame_ms, gpu_epoch: None });
    }
    for s in samples {
        for d in gov.tick(s) {
            info!("we-quality governor: {}", d.line());
            new.0.push(d);
        }
    }
    publish(&gov);
}

/// Bevy's filtering method for the knob.
pub fn shadow_filtering_method(f: crate::profile::ShadowFilter) -> ShadowFilteringMethod {
    match f {
        crate::profile::ShadowFilter::Hardware2x2 => ShadowFilteringMethod::Hardware2x2,
        crate::profile::ShadowFilter::Gaussian => ShadowFilteringMethod::Gaussian,
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_knobs(
    mut commands: Commands,
    gov: Res<QualityGovernor>,
    overrides: Res<KnobOverrides>,
    mut knobs: ResMut<QualityKnobs>,
    mut lod: ResMut<ClusterLodThreshold>,
    mut shadow: ResMut<DirectionalLightShadowMap>,
    mut point_map: ResMut<PointLightShadowMap>,
    mut cams: Query<&mut Msaa, With<GovernedCamera>>,
    mut cascades: Query<&mut CascadeShadowConfig, With<DirectionalLight>>,
    cams3d: Query<Entity, With<Camera3d>>,
) {
    let k = &overrides.apply(gov.knobs().clone());
    if *k == knobs.0 {
        return;
    }
    let old = std::mem::replace(&mut knobs.0, k.clone());
    if lod.0 != k.cluster_lod_px {
        lod.0 = k.cluster_lod_px;
    }
    if shadow.size != k.shadow_map_size as usize {
        shadow.size = k.shadow_map_size as usize;
    }
    if point_map.size != k.point_shadow_size as usize {
        point_map.size = k.point_shadow_size as usize;
    }
    if old.msaa != k.msaa {
        for mut m in &mut cams {
            *m = Msaa::from_samples(k.msaa);
        }
    }
    if old.shadow_cascades != k.shadow_cascades {
        for mut c in &mut cascades {
            *c = cascades_with(&c, k.shadow_cascades);
        }
    }
    if old.shadow_filter != k.shadow_filter {
        for e in &cams3d {
            commands.entity(e).insert(shadow_filtering_method(k.shadow_filter));
        }
    }
}

/// Same range as `cfg`, `n` cascades.
fn cascades_with(cfg: &CascadeShadowConfig, n: u32) -> CascadeShadowConfig {
    let max = cfg.bounds.last().copied().unwrap_or(150.0);
    let min = cfg.minimum_distance;
    let first = if n == 1 { max } else { (max * 0.08).max(min + 0.5).min(max * 0.9) };
    CascadeShadowConfigBuilder {
        num_cascades: n.max(1) as usize,
        minimum_distance: min,
        maximum_distance: max,
        first_cascade_far_bound: first,
        overlap_proportion: cfg.overlap_proportion.clamp(0.0, 0.95),
    }
    .build()
}

/// Newly spawned governed cameras/lights get the current knob values.
fn apply_new_cameras(
    mut commands: Commands,
    knobs: Res<QualityKnobs>,
    mut cams: Query<&mut Msaa, Added<GovernedCamera>>,
    mut lights: Query<&mut CascadeShadowConfig, Added<DirectionalLight>>,
    cams3d: Query<Entity, Added<Camera3d>>,
) {
    // every 3D camera (player, mirrors, water reflection) filters shadows the same way
    for e in &cams3d {
        commands.entity(e).insert(shadow_filtering_method(knobs.shadow_filter));
    }
    for mut m in &mut cams {
        *m = Msaa::from_samples(knobs.msaa);
    }
    for mut c in &mut lights {
        if c.bounds.len() != knobs.shadow_cascades as usize {
            *c = cascades_with(&c, knobs.shadow_cascades);
        }
    }
}

/// Shadow wish of a `PointLight` under the `point_shadows` budget (added by the quality plugin): `wants` = what the
/// game set (`shadow_maps_enabled`, re-read whenever the game changes it), the light keeps shadows while it is one
/// of the `point_shadows` wanting lights nearest the camera.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct PointShadowBudget {
    pub wants: bool,
    /// Last value this budget wrote (a different value on the light = the game changed it).
    written: bool,
}

/// Re-ranks every 15 frames (and at once on a knob change or a new/changed light).
const POINT_SHADOW_RANK_FRAMES: u32 = 15;
/// A light holding a shadow keeps it until a contender is this much closer (m): no flip-flop of two lamps at
/// similar distances (each swap re-renders the newcomer's 6 cube faces once).
const POINT_SHADOW_HYSTERESIS_M: f32 = 1.0;

/// Distance score of a point light for the shadow budget: 0 inside its range, else metres outside it.
pub fn point_shadow_score(camera: Vec3, light: Vec3, range: f32) -> f32 {
    (camera.distance(light) - range.max(0.0)).max(0.0)
}

/// Which wanting lights keep shadows: indices into `scores` (score, currently shadowed), at most `budget`,
/// nearest first with the hysteresis bonus for the current holders; ties by index (stable).
pub fn pick_point_shadows(scores: &[(f32, bool)], budget: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..scores.len()).collect();
    let key = |i: usize| scores[i].0 - if scores[i].1 { POINT_SHADOW_HYSTERESIS_M } else { 0.0 };
    order.sort_by(|a, b| key(*a).total_cmp(&key(*b)).then(a.cmp(b)));
    order.truncate(budget);
    order
}

#[allow(clippy::type_complexity)]
fn budget_point_shadows(
    mut commands: Commands,
    knobs: Res<QualityKnobs>,
    governed: Query<&GlobalTransform, With<GovernedCamera>>,
    cams: Query<(&GlobalTransform, &Camera), With<Camera3d>>,
    mut lights: Query<(Entity, &mut PointLight, &GlobalTransform, Option<&mut PointShadowBudget>)>,
    mut frame: Local<u32>,
) {
    *frame += 1;
    let mut dirty = knobs.is_changed() || *frame % POINT_SHADOW_RANK_FRAMES == 0;
    for (e, light, _, budget) in &mut lights {
        match budget {
            None => {
                commands.entity(e).insert(PointShadowBudget { wants: light.shadow_maps_enabled, written: light.shadow_maps_enabled });
                dirty = true;
            }
            Some(mut b) if b.written != light.shadow_maps_enabled => {
                *b = PointShadowBudget { wants: light.shadow_maps_enabled, written: light.shadow_maps_enabled };
                dirty = true;
            }
            _ => {}
        }
    }
    if !dirty {
        return;
    }
    let eye = governed
        .iter()
        .next()
        .or_else(|| cams.iter().filter(|(_, c)| c.is_active).max_by_key(|(_, c)| c.order).map(|(t, _)| t))
        .map_or(Vec3::ZERO, |t| t.translation());
    let wanting: Vec<(Entity, f32, bool)> = lights
        .iter()
        .filter(|(_, _, _, b)| b.is_some_and(|b| b.wants))
        .map(|(e, l, t, _)| (e, point_shadow_score(eye, t.translation(), l.range), l.shadow_maps_enabled))
        .collect();
    let scores: Vec<(f32, bool)> = wanting.iter().map(|w| (w.1, w.2)).collect();
    let keep: Vec<Entity> = pick_point_shadows(&scores, knobs.point_shadows as usize).into_iter().map(|i| wanting[i].0).collect();
    for (e, mut light, _, budget) in &mut lights {
        let Some(mut b) = budget else { continue };
        let want = b.wants && keep.contains(&e);
        if light.shadow_maps_enabled != want {
            light.shadow_maps_enabled = want;
            b.written = want;
        }
    }
}

/// Output size in physical pixels and the logical size: the window, or the [`UpscaleTarget`] image.
///
/// [`UpscaleTarget`]: crate::upscale::UpscaleTarget
fn output_size(win: &Window, out_img: Option<&crate::upscale::UpscaleTarget>, images: &Assets<Image>) -> (UVec2, Vec2) {
    if let Some(img) = out_img.and_then(|t| images.get(&t.0)) {
        let s = img.size().max(UVec2::ONE);
        return (s, s.as_vec2());
    }
    (UVec2::new(win.physical_width(), win.physical_height()).max(UVec2::ONE), Vec2::new(win.width(), win.height()))
}

fn scaled_size(window: UVec2, scale: f32) -> UVec2 {
    (window.as_vec2() * scale).round().as_uvec2().max(UVec2::ONE)
}

fn setup_scaled_camera(
    mut commands: Commands,
    cams: Query<Entity, Added<ScaledCamera>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    knobs: Res<QualityKnobs>,
    target: Option<Res<ScaledTarget>>,
    mut images: ResMut<Assets<Image>>,
    max_scale: Res<MaxResolutionScale>,
    out_img: Option<Res<crate::upscale::UpscaleTarget>>,
) {
    let Some(cam) = cams.iter().next() else { return };
    let Ok(win) = windows.single() else { return };
    let out = output_size(win, out_img.as_deref(), &images);
    let handle = match &target {
        Some(t) => t.image.clone(),
        None => {
            let wsize = out.0;
            let size = scaled_size(wsize, knobs.resolution_scale);
            let alloc = if VIEWPORT_SCALING { scaled_size(wsize, max_scale.0.max(knobs.resolution_scale)) } else { size };
            let mut img = Image::new_target_texture(alloc.x, alloc.y, TextureFormat::Rgba8UnormSrgb, None);
            img.sampler = ImageSampler::linear();
            let image = images.add(img);
            commands.insert_resource(ScaledTarget { image: image.clone(), size: UVec2::ZERO, window: wsize, alloc });
            let _ = size;
            // Upscale pass: a 2D camera on the window (or the snapshot image) drawing one bilinear blit (blit.rs)
            // of the offscreen image (`upscale = off`) or presenting the TAA history (`taa`).
            let mut c2 = commands.spawn((Camera2d, Camera { order: 1000, ..default() }, Tonemapping::None, Msaa::Off, UpscaleCamera, crate::blit::BlitPresent::fill(image.clone())));
            if let Some(t) = &out_img {
                c2.insert(RenderTarget::from(t.0.clone()));
            }
            image
        }
    };
    commands.entity(cam).insert(RenderTarget::from(handle));
}

fn update_scaled_target(
    knobs: Res<QualityKnobs>,
    windows: Query<&Window, With<PrimaryWindow>>,
    target: Option<ResMut<ScaledTarget>>,
    mut images: ResMut<Assets<Image>>,
    mut blits: Query<&mut crate::blit::BlitPresent, With<UpscaleCamera>>,
    mut cams: Query<&mut Camera, With<ScaledCamera>>,
    max_scale: Res<MaxResolutionScale>,
    out_img: Option<Res<crate::upscale::UpscaleTarget>>,
) {
    let (Some(mut t), Ok(win)) = (target, windows.single()) else { return };
    let (wsize, _) = output_size(win, out_img.as_deref(), &images);
    if wsize != t.window {
        // window resize: re-allocate once for the new window at the largest scale
        let alloc = scaled_size(wsize, if VIEWPORT_SCALING { max_scale.0.max(knobs.resolution_scale) } else { 1.0 });
        if let Some(mut img) = images.get_mut(&t.image) {
            img.resize(Extent3d { width: alloc.x, height: alloc.y, depth_or_array_layers: 1 });
        }
        t.alloc = alloc;
        t.window = wsize;
        t.size = UVec2::ZERO; // force the viewport/rect update below
    }
    let want = scaled_size(wsize, knobs.resolution_scale).min(t.alloc);
    if want != t.size {
        if VIEWPORT_SCALING {
            for mut c in &mut cams {
                c.viewport = Some(Viewport { physical_position: UVec2::ZERO, physical_size: want, depth: 0.0..1.0 });
            }
            for mut b in &mut blits {
                b.src = Some(want);
            }
        } else if let Some(mut img) = images.get_mut(&t.image) {
            img.resize(Extent3d { width: want.x, height: want.y, depth_or_array_layers: 1 });
        }
        t.size = want;
    }
}

/// Resolution changes move a viewport inside a target allocated at the largest scale (no re-allocation) instead
/// of resizing the target. Off: measured on iPhone 11, clears/resolves of the full-size attachments cost more
/// GPU than the rare re-allocation (GPU p95 19 vs 15 ms at scale 0.55 of 0.75).
const VIEWPORT_SCALING: bool = false;

/// Largest `resolution_scale` the profile can reach (its start value): the offscreen target's allocation.
#[derive(Resource, Clone, Copy, Debug)]
pub struct MaxResolutionScale(pub f32);

/// Report fields (frame p50/p95, `gpu_ms`, `governor`) for the page's final report.
pub fn report_json(t: &FrameTimings, gov: &QualityGovernor) -> Value {
    crate::report::to_json(&t.0, Some(&gov.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_shadow_budget_keeps_nearest_with_hysteresis() {
        let cam = Vec3::ZERO;
        // inside its range = score 0
        assert_eq!(point_shadow_score(cam, Vec3::new(3.0, 0.0, 0.0), 5.0), 0.0);
        assert_eq!(point_shadow_score(cam, Vec3::new(10.0, 0.0, 0.0), 4.0), 6.0);
        // two slots, four lamps: the two nearest
        let s = [(9.0, false), (1.0, false), (4.0, false), (0.0, false)];
        assert_eq!(pick_point_shadows(&s, 2), vec![3, 1]);
        // a holder 0.5 m farther than a contender keeps its slot; 2 m farther loses it
        assert_eq!(pick_point_shadows(&[(3.5, true), (3.0, false)], 1), vec![0]);
        assert_eq!(pick_point_shadows(&[(5.0, true), (3.0, false)], 1), vec![1]);
        assert!(pick_point_shadows(&s, 0).is_empty());
    }
}
