//! # we — 3D games for the web (WebGPU PWA) written by agents
//!
//! One import, one plugin group, everything measured:
//!
//! ```ignore
//! use we::prelude::*;
//! fn main() {
//!     we::app("Night walk")
//!         .insert_resource(PoseCatalog::new().ground_pose("start", [0.0, 0.0], [0.0, -20.0]))
//!         .add_systems(Startup, setup)
//!         .run();
//! }
//! fn setup(mut commands: Commands, assets: Res<AssetServer>) {
//!     commands.spawn((ClusterMesh(assets.load("terrain.wecl")), Terrain));
//!     commands.spawn(moonlight(Vec3::new(-0.3, -1.0, -0.4), 300.0));
//!     commands.spawn(Walker::at(0.0, 0.0));
//! }
//! ```
//!
//! [`WePlugins`] = WebGPU WGSL compat (first), Bevy `DefaultPlugins` on canvas `#we`, cluster LOD runtime
//! and quality (device profile, GPU timing, governor), the walker, poses/snapshots and the page report that
//! `we run` / `we snapshot` read.
//!
//! The curated API is [`prelude`] (≤ 150 names, counted in a test); anything else in Bevy is at [`bevy`].

pub use bevy;
/// For save types: `#[derive(Serialize, Deserialize)] #[serde(crate = "we::serde")]` ([`Saves`]).
pub use serde;

mod character;
mod config;
mod cpu;
mod error;
mod footing;
mod look;
mod mover;
mod ocean;
#[cfg(feature = "physics")]
mod physics;
mod pace;
mod page;
mod pipelined;
pub mod prelude;
mod report;
mod saves;
mod sense;
mod snapshot;
#[cfg(feature = "audio")]
mod sound;
mod soundfile;
mod third_person;
mod ui;
mod walker;
mod water;
mod weather;
mod web;
mod world;

pub use character::{ActionPhase, BoneSocket, Character, CharacterEvent, Prop, sweep_hits};
pub use look::Look;
pub use we_light::{Film, Wet};
pub use mover::Mover;
pub use pace::FramePace;
pub use config::{Profile, RunConfig};
pub use error::WeError;
pub use footing::Footing;
pub use cpu::CpuFrame;
pub use report::{SceneReady, SceneReport};
pub use saves::{SaveSlot, Saves};
pub use sense::{RayHit, Rays, Zone, ZoneEvent};
pub use snapshot::{Pose, PoseCatalog, TourState};
#[cfg(feature = "audio")]
pub use sound::{SoundKind, Sounds, Synth};
pub use soundfile::{Mixer, SoundFile};
pub use third_person::ThirdPerson;
pub use ui::{Anchor, Panel, Ui};
pub use walker::{Flashlight, WalkInput, Walker, WalkerCamera};
pub use water::Water;
pub use ocean::{Floats, Ocean, OceanWaves, Sky};
pub use weather::{Fire, Weather, WeatherKind};
pub use world::{Atmosphere, Collider, Heightfield, Rng, Terrain, WalkArea, moonlight};
pub use we_physics::{Body, Gravity, Impact, Kick, PhysMaterial, PhysError, Pin, Shape, SolidMesh, Velocity, Wind};
/// Reflective surfaces and the memoized lighting cache (`we-probes`): one component each on a `Mesh3d` entity.
pub use we_probes::{Chrome, Glass, Mirror, ProbeLit, ProbeVolume};

/// Escape hatches below the facade (no stability promise): the crates the facade is built from.
pub mod advanced {
    pub use we_clusters_bevy::{AssetMaterials, MovingCaster, BakedLight, BakedLightAsset, ClusterLodScale, ClusterSettings, ClusterStats, ClusterStreaming, OcclusionCulling, StreamStats, WeClustersPlugin, WeclAsset, WetexLoader};
    pub use we_compat::WeCompatPlugin;
    pub use we_quality::plugin::{ClusterLodThreshold, FrameTimings, GovernedCamera, QualityGovernor, QualityKnobs, QualityPlugin, ScaledCamera};
    pub use we_quality::{DeviceProfile, FogQuality, Knob, ShadowFilter, Step};
    pub use we_quality::physics::{PhysicsKnobs, PhysicsProfile};
    pub use crate::WeSet;
    pub use crate::character::{locomotion_mix, state_weights};
    pub use crate::third_person::PlayerBody;
    pub use we_physics::{Deform, Ground, Motion, Physics, PhysicsClock, PhysicsFocus, PhysicsGovernorRes, PhysicsPlugin, PhysicsSet, PhysicsStats, PhysicsSystems};
    pub use we_physics::rapier3d;
    pub use we_physics::xpbd::{SoftBody, SoftKind};
    pub use we_light::{PlanarMirror, ReflectionQuality};
    pub use we_light::ocean::{OceanQuality, OceanStats, Wave, displace};
    pub use we_light::weather::{FireLight, FogLook, WeatherCamera, WeatherGround, WeatherPlugin, WeatherQuality, WeatherStats};
    pub use we_probes::{ProbeIgnore, ProbeSettings, ProbeSky, ProbeStats, SurfaceMaterial};
}

use bevy::app::PluginGroupBuilder;
use bevy::prelude::*;

/// Fixed virtual frame step while a pose is pinned / a snapshot is taken.
pub const FIXED_DT: std::time::Duration = std::time::Duration::from_nanos(16_666_667);

/// Everything a `we` game needs, in the right order. `App::new().add_plugins(WePlugins::new("title"))`
/// or simply [`app`].
#[derive(Clone, Debug)]
pub struct WePlugins {
    pub title: String,
    pub profile: Profile,
    /// Asset folder (default: `assets` on the web = `web/assets/` in the project, `web/assets` natively).
    pub assets: Option<String>,
    /// Game-side edit of the loaded device profile (degrade ladder order, fog floor, start rung):
    /// see [`WePlugins::tune_quality`].
    pub tune: Option<fn(&mut we_quality::DeviceProfile, &RunConfig)>,
}

impl WePlugins {
    pub fn new(title: &str) -> WePlugins {
        WePlugins { title: title.into(), profile: Profile::Auto, assets: None, tune: None }
    }
    pub fn profile(mut self, p: Profile) -> Self {
        self.profile = p;
        self
    }
    /// Tunes the quality governor for this game: `f` edits the device profile picked for this run (built-in
    /// or `?profile=`) before the governor starts. Helpers keep it valid: `keep_last(Knob::Fog)` (give a knob up
    /// last), `min_fog(FogQuality::Medium)` (never below), `drop_knob(..)`, `start_at(rung)`; branch on `p.id`
    /// (`"iphone-11"`, `"mac-m1"`, …) for per-device choices and on `cfg.get(..)` for your own A/B flags.
    /// `?knobs=` / `?level=` still override it.
    /// An invalid result is WE-0708.
    pub fn tune_quality(mut self, f: fn(&mut we_quality::DeviceProfile, &RunConfig)) -> Self {
        self.tune = Some(f);
        self
    }
}

impl PluginGroup for WePlugins {
    fn build(self) -> PluginGroupBuilder {
        let cfg = RunConfig::from_query(&web::query());
        // startup timeline: the wasm module is compiled and instantiated, the app is being built (next: adapter, device)
        web::stage("main", "{}");
        if let Some(f) = cfg.get("texfmt") {
            let _ = we_clusters_bevy::texture::FORCE_VARIANT.set(f);
        }
        // `?stream=0`: no streaming (every page and full texture up front, A/B); read by the `.wetex` loader
        we_clusters_bevy::stream::STREAMING.store(cfg.get("stream").as_deref() != Some("0"), std::sync::atomic::Ordering::Relaxed);
        let profile = match self.profile.load() {
            Ok(p) => p,
            Err(e) => {
                error::report_fatal(&e);
                we_quality::DeviceProfile::load("mac-m1").expect("built-in profile")
            }
        };
        let mut profile = profile;
        if let Some(tune) = self.tune {
            let mut p = profile.clone();
            tune(&mut p, &cfg);
            match p.validate() {
                Ok(()) => {
                    p.provenance.insert("ladder".into(), format!("game-tuned (WePlugins::tune_quality) from {}", profile.id));
                    profile = p;
                }
                Err(detail) => error::report_fatal(&WeError::BadQualityTuning { profile: profile.id.clone(), detail }),
            }
        }
        // `?knobs=` / `?phys=` pin the quality and physics knobs (`we report --profile` toggles one at a time)
        let mut pinned = false;
        if let Some(spec) = &cfg.knobs {
            match we_quality::profile_report::parse_knobs(spec, &profile.knobs_at(cfg.level)) {
                Ok(k) => {
                    profile = profile.pinned(&k);
                    pinned = true;
                }
                Err(detail) => error::report_fatal(&WeError::UnknownProfile { id: format!("knobs={spec}"), detail }),
            }
        }
        if let Some(spec) = &cfg.phys {
            match we_quality::profile_report::parse_phys(spec, &profile.physics.start) {
                Ok(k) => {
                    profile.physics.start = k;
                    profile.physics.ladder.clear();
                }
                Err(detail) => error::report_fatal(&WeError::UnknownProfile { id: format!("phys={spec}"), detail }),
            }
        }
        let mut quality = we_quality::plugin::QualityPlugin::new(profile);
        quality.governor = cfg.governor && !pinned;
        quality.start_level = if pinned { 0 } else if cfg.get("level").is_some() { cfg.level } else { quality.profile.start_level };
        // `?scale=0.5` pins the internal resolution, `?upscale=off|taa` the upscaler (measurements, A/B).
        quality.overrides = we_quality::plugin::KnobOverrides {
            resolution_scale: cfg.get("scale").and_then(|v| v.parse().ok()),
            upscale: cfg.get("upscale").and_then(|v| we_quality::Upscale::parse(&v)),
        };
        // TAA tuning for A/B (`?taaalpha=0.12&taagamma=1.25&taasharp=0.5`)
        {
            let f = |k: &str| cfg.get(k).and_then(|v| v.parse::<f32>().ok());
            let mut u = we_quality::upscale::UpscaleSettings::default();
            u.variant = if quality.profile.taa_lean { 1 } else { 0 };
            u.alpha = f("taaalpha").unwrap_or(u.alpha);
            u.gamma = f("taagamma").unwrap_or(u.gamma);
            u.sharpen = f("taasharp").unwrap_or(u.sharpen);
            u.jitter_sign = f("taasign").unwrap_or(u.jitter_sign);
            u.debug = f("taadebug").unwrap_or(u.debug);
            u.kernel = f("taak").unwrap_or(u.kernel);
            u.variant = f("taav").map_or(u.variant, |v| v as u32);
            u.present = f("taap").map_or(u.present, |v| v as u32);
            quality.upscale_settings = u;
        }
        // `?passes=1`: GPU ms per pass (`gpu_passes_ms`: shadow, main, post, upscale, present, mirror.*)
        quality.gpu_passes = cfg.get("passes").as_deref() == Some("1");
        // `?gputime=0`: no timestamp queries / per-frame readback (A/B of their cost; the governor then uses frame time)
        quality.gpu_timing = cfg.get("gputime").as_deref() != Some("0");
        // `?gpuevery=N`: timestamp queries on every N-th frame (profile `gpu_timing_every`)
        quality.gpu_end_compute = cfg.get("gpuend").as_deref() == Some("compute");
        // `?govfeed=last`: the governor's pre-ADR-0024 sample feed (A/B)
        quality.feed_last = cfg.get("govfeed").as_deref() == Some("last");
        if let Some(n) = cfg.get("gpuevery").and_then(|v| v.parse::<u32>().ok()) {
            quality.gpu_timing_every = n.max(1);
        }
        // A player's phone times few frames once the quality has settled; a measuring run (`?run=`) keeps the samples
        // it reports, unless `?gpurest=1` asks for what the player gets.
        quality.gpu_timing_rests = match cfg.get("gpurest").as_deref() {
            Some(v) => v != "0",
            None => cfg.run.is_none() && cfg.get("gpuevery").is_none(),
        };
        let assets = self.assets.clone().unwrap_or_else(default_asset_dir);
        // physics knobs from the same profile; governor off for deterministic snapshots, `?physlevel=N` pins
        #[cfg(feature = "physics")]
        let physics = we_physics::PhysicsPlugin {
            profile: Some(quality.profile.physics.clone()),
            governor: cfg.governor && !cfg.deterministic() && cfg.get("physgov").as_deref() != Some("0"),
            level: cfg.get("physlevel").and_then(|v| v.parse().ok()),
        };
        let group = PluginGroupBuilder::start::<Self>()
            // WE-0002: the WGSL pass must be installed before the first pipeline compiles
            .add(we_compat::WeCompatPlugin)
            .add_group(
                DefaultPlugins
                    .set(WindowPlugin {
                        primary_window: Some(Window {
                            title: self.title.clone(),
                            canvas: Some("#we".into()),
                            // `?emu=WxH`: a fixed canvas of that many physical pixels (a phone's panel on a desktop)
                            fit_canvas_to_parent: cfg.emu.is_none(),
                            resolution: cfg
                                .emu
                                .map(|e| bevy::window::WindowResolution::new(e.x, e.y).with_scale_factor_override(1.0))
                                .unwrap_or_default(),
                            prevent_default_event_handling: true,
                            ..default()
                        }),
                        ..default()
                    })
                    .set(AssetPlugin { file_path: assets, meta_check: bevy::asset::AssetMetaCheck::Never, ..default() })
                    // Bevy logs an error per tonemapping pipeline when its `tonemapping_luts` feature is off; the LUT
                    // comes from we-compat instead (ADR 0029), so that message is false here
                    .set(bevy::log::LogPlugin {
                        filter: format!("{},bevy_core_pipeline::tonemapping=off", bevy::log::DEFAULT_FILTER),
                        ..default()
                    }),
            )
            .add(we_clusters_bevy::WeClustersPlugin)
            .add(quality);
        #[cfg(feature = "physics")]
        let group = group.add(physics);
        // `?pipelined=1|0`: the render world of frame n runs at the start of update n+1 (pipelined.rs); last, so its
        // `cleanup` takes the RenderApp after every other plugin set it up
        // (default on the web, where Bevy's threaded pipelining is unavailable; `?pipelined=0` = Bevy's serial order)
        let pipelined = match cfg.get("pipelined").as_deref() {
            Some("1") => true,
            Some("0") => false,
            _ => cfg!(target_arch = "wasm32"),
        };
        let group = group.add(WeRuntimePlugin(cfg));
        if pipelined { group.add(pipelined::DeferredRenderPlugin) } else { group }
    }
}

/// Facade system sets in `Update`. `Player`: heightfield, input, poses/tour, walker movement, third-person body and camera — order camera
/// scripts `.after(WeSet::Player)`; physics (`we::advanced::PhysicsSet`) runs after it.
#[derive(bevy::ecs::schedule::SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WeSet {
    Player,
}

/// Walker, atmosphere, poses/snapshots, report. Part of [`WePlugins`].
pub struct WeRuntimePlugin(pub RunConfig);

impl Plugin for WeRuntimePlugin {
    fn build(&self, app: &mut App) {
        let cfg = self.0.clone();
        if cfg.deterministic() {
            // `?knobs=` snapshots start with time stopped (released once the pipelines are ready: snapshot.rs)
            let dt = if cfg.snapshot && cfg.knobs.is_some() { std::time::Duration::ZERO } else { FIXED_DT };
            // `--video out.mp4 --fps 30`: one virtual frame per video frame (smooth regardless of load)
            let dt = if cfg.video.is_some() { std::time::Duration::from_secs_f64(1.0 / cfg.video_fps as f64) } else { dt };
            app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(dt));
        }
        // Low-res volumetric fog pass (we-light): the default for the `fog` quality knob.
        app.add_plugins((we_light::NightFogPlugin, we_light::webfix::WebGpuMemoryPlugin, water::WaterFacadePlugin, ocean::OceanFacadePlugin, weather::WeatherFacadePlugin));
        // Mirrors / chrome / glass + the probe cache (budgeted by the governor's `reflections` knob).
        app.add_plugins(we_probes::WeProbesPlugin);
        // Film look and wet ground (decision 0038).
        app.add_plugins((look::plugin, we_light::WetPlugin));
        // GPU stage markers (`gpu_passes_ms`): "after shadows" also after the cluster shadow pass.
        if let Some(ra) = app.get_sub_app_mut(bevy::render::RenderApp) {
            ra.configure_sets(
                bevy::core_pipeline::Core3d,
                we_quality::gpu_timing::GpuMarkSystems::AfterShadows.after(we_clusters_bevy::ClusterShadowPass),
            );
        }
        #[cfg(feature = "physics")]
        physics::plugin(app, &cfg);
        app.insert_resource(cfg)
            .init_resource::<WalkInput>()
            .init_resource::<WalkArea>()
            .init_resource::<Atmosphere>()
            .init_resource::<PoseCatalog>()
            .add_message::<ZoneEvent>()
            .init_resource::<SceneReport>()
            .init_resource::<SceneReady>()
            .init_resource::<report::Probe>()
            .init_resource::<report::StreamProbe>()
            .init_resource::<report::ExtraLoads>()
            .add_systems(Startup, (report::startup, report::configure_streaming, light_clustering))
            .configure_sets(Update, WeSet::Player.after(we_quality::plugin::QualitySystems::Apply))
            .add_systems(
                Update,
                (world::build_heightfield, report::track_ready, walker::spawn_walker_parts, third_person::init, walker::start_walker_camera, walker::read_input, snapshot::drive_pose, walker::walk, mover::drive, third_person::drive)
                    .chain()
                    .in_set(WeSet::Player),
            )
            .add_systems(
                Update,
                (
                    walker::flashlight,
                    world::apply_atmosphere,
                    world::apply_reflections,
                    report::bridge_lod,
                    report::stream_probe,
                    report::probe,
                    snapshot::drive_snapshot,
                    report::native_exit,
                )
                    .chain()
                    .after(WeSet::Player),
            );
        #[cfg(feature = "physics")]
        app.add_systems(Update, sense::zones.after(WeSet::Player).after(we_physics::PhysicsSet::Writeback));
        #[cfg(not(feature = "physics"))]
        app.add_systems(Update, sense::zones.after(WeSet::Player));
        // physics between the walker and the snapshot/report: walker capsule current, bodies written back
        #[cfg(feature = "physics")]
        app.configure_sets(Update, we_physics::PhysicsSet::Sync.after(WeSet::Player))
            .configure_sets(Update, we_physics::PhysicsSet::Writeback.before(snapshot::drive_snapshot))
            .add_systems(Update, physics::bridge.in_set(we_physics::PhysicsSet::Sync).before(we_physics::PhysicsSystems::First))
            .add_systems(Update, physics::forward_errors.after(we_physics::PhysicsSet::Writeback).before(report::probe));
        let cfg = app.world().resource::<RunConfig>().clone();
        saves::build(app, &cfg);
        ui::build(app);
        soundfile::build(app);
        snapshot::build(app);
        character::build(app);
        cpu::build(app);
        pace::build(app);
        #[cfg(feature = "audio")]
        sound::build(app);
    }
}

/// Bevy's CPU light clustering instead of its GPU clustering (Bevy's default on WebGPU: five compute pipelines and
/// a readback of cluster metadata every frame per view) when the device profile asks for it
/// (`cpu_light_clustering`, ADR 0030) or with `?gpucluster=0`; `?gpucluster=1` keeps the GPU path. Runs at
/// Startup, before any mesh pipeline is specialized.
fn light_clustering(
    cfg: Res<RunConfig>,
    profile: Option<Res<we_quality::plugin::ActiveProfile>>,
    settings: Option<ResMut<bevy::light::cluster::GlobalClusterSettings>>,
) {
    let gpu = match cfg.get("gpucluster").as_deref() {
        Some("0") => false,
        Some(_) => true,
        None => !profile.is_some_and(|p| p.0.cpu_light_clustering),
    };
    if let Some(mut s) = settings
        && !gpu
        && s.gpu_clustering.is_some()
    {
        s.gpu_clustering = None;
    }
}

/// `assets` on the web; natively `web/assets` under the crate (cargo run) or the current directory (a binary
/// started directly, e.g. by `we snapshot --device native`, where Bevy would look next to the executable).
fn default_asset_dir() -> String {
    if cfg!(target_arch = "wasm32") {
        return "assets".into();
    }
    if std::env::var_os("BEVY_ASSET_ROOT").is_some() || std::env::var_os("CARGO_MANIFEST_DIR").is_some() {
        return "web/assets".into();
    }
    std::env::current_dir().map(|d| d.join("web/assets").display().to_string()).unwrap_or_else(|_| "web/assets".into())
}

/// A ready app: `App::new()` + [`WePlugins`]. Add your systems and `.run()`.
pub fn app(title: &str) -> App {
    let mut app = App::new();
    app.add_plugins(WePlugins::new(title));
    app
}

/// Content stamp of the engine sources this crate was compiled from (`WE_ENGINE_REV`, set by `we build`;
/// reading it makes cargo recompile the crate when it changes, even in a target dir shared by several
/// checkouts — docs/decisions/0016-water-cost.md). `"unstamped"` = built by plain cargo.
pub const ENGINE_REV: &str = match option_env!("WE_ENGINE_REV") {
    Some(v) => v,
    None => "unstamped",
};

/// The engine stamp every engine crate in this wasm was compiled with: one value, or `mixed:<crate>=<rev>,…`
/// when they differ (stale crates reused from a shared target dir; `we run` reports WE-0110).
pub fn engine_rev() -> String {
    let all = [
        ("we", ENGINE_REV),
        ("we-light", we_light::ENGINE_REV),
        ("we-clusters-bevy", we_clusters_bevy::ENGINE_REV),
        ("we-quality", we_quality::ENGINE_REV),
        ("we-compat", we_compat::ENGINE_REV),
        ("we-physics", we_physics::ENGINE_REV),
        ("we-probes", we_probes::ENGINE_REV),
        ("we-snapshot", we_snapshot::ENGINE_REV),
    ];
    if all.iter().all(|(_, r)| *r == ENGINE_REV) {
        ENGINE_REV.to_string()
    } else {
        format!("mixed:{}", all.iter().map(|(c, r)| format!("{c}={r}")).collect::<Vec<_>>().join(","))
    }
}
