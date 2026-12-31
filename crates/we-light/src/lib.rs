//! `we-light`: night lighting that looks good and fits a phone (week 6).
//!
//! * [`LightQuality`] — one resource with every knob the governor (L3) may turn: shadow-map sizes,
//!   shadow filtering, fog mode / resolution / steps, water mode / reflection resolution, baked light.
//!   Changing it at runtime re-applies the knobs to Bevy's resources and to the affected entities.
//! * [`fog`] — cheap volumetric fog: a low-resolution (1/2..1/8) ray-march over the spot + directional
//!   shadow maps with jitter, and a depth-aware (joint bilateral) upsample. Bevy's built-in
//!   `VolumetricFog` is kept as an alternative mode for comparison.
//! * [`water`] — lake surface: planar reflection camera at reduced resolution (oblique near plane) or a
//!   cheap analytic sky reflection, procedural ripples, Fresnel.
//! * [`ocean`] — open sea (Gerstner grid around the camera, foam, light through crests) and a dramatic
//!   sky (clouds lit from behind, rays, sun/moon): decision 0019.
//! * [`weather`] — rain, snow, splashes and camp fires (flames, embers, smoke, flickering light) in one
//!   particle pipeline, fogged and lit like the scene: decision 0032.
//! * [`bake`] — deterministic offline CPU baker: sky visibility (AO) + one bounce into lightmaps that
//!   Bevy's `Lightmap` component consumes at runtime.
//! * [`Flashlight`] — a spot light with a budgeted shadow map and optional cookie.
//! * [`webfix`] — GPU memory leak fixes for Bevy 0.20 + wgpu 30 on WebGPU (WE-0008); part of
//!   [`WeLightPlugin`], add [`webfix::WebGpuMemoryPlugin`] yourself otherwise.

use bevy::light::{DirectionalLightShadowMap, PointLightShadowMap, ShadowFilteringMethod, VolumetricLight};
use bevy::prelude::*;

pub mod bake;
pub mod contact;
pub mod film;
pub mod glow;
pub mod fog;
pub mod mirror;
pub mod chop;
pub mod ocean;
pub mod water;
pub mod weather;
pub mod webfix;
pub mod wet;

pub use contact::{ContactPass, ContactPlugin, ContactShade};
pub use film::{Film, FilmPlugin};
pub use glow::{Glow, GlowPlugin};
pub use wet::{Wet, WetPlugin};
pub use fog::{NightFog, NightFogPlugin};
pub use mirror::{PlanarMirror, PlanarMirrorPlugin, MIRROR_LAYER};
pub use water::Water;
pub use ocean::{Ocean, OceanPlugin, OceanQuality, OceanWaves, Sky};
pub use weather::{Fire, FireLight, Weather, WeatherCamera, WeatherGround, WeatherKind, WeatherPlugin, WeatherQuality, WeatherStats};

/// How shadow maps are filtered (per camera in Bevy; we apply it to every 3D camera).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Reflect)]
pub enum ShadowFilter {
    /// 1 hardware PCF tap (2×2 bilinear compare). Cheapest, hard edges.
    Hardware2x2,
    /// Castaño 13-tap-in-9 Gaussian. Soft, stable; Bevy default.
    Gaussian,
    /// Jimenez 8-tap rotated spiral, noisy without TAA.
    Temporal,
    /// Percentage-closer soft shadows (blocker search + variable kernel) on the flashlight only;
    /// other lights fall back to Gaussian. Most expensive, contact-hardening. Needs the `pcss`
    /// feature (native only: Bevy 0.20's PCSS WGSL is rejected by WebGPU); without it = Gaussian.
    Pcss,
}

impl ShadowFilter {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "hw" | "hardware" | "0" => Self::Hardware2x2,
            "gauss" | "gaussian" | "1" => Self::Gaussian,
            "temporal" | "2" => Self::Temporal,
            "pcss" | "3" => Self::Pcss,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Hardware2x2 => "hw",
            Self::Gaussian => "gauss",
            Self::Temporal => "temporal",
            Self::Pcss => "pcss",
        }
    }
    fn method(self) -> ShadowFilteringMethod {
        match self {
            Self::Hardware2x2 => ShadowFilteringMethod::Hardware2x2,
            Self::Gaussian | Self::Pcss => ShadowFilteringMethod::Gaussian,
            Self::Temporal => ShadowFilteringMethod::Temporal,
        }
    }
}

/// Volumetric fog implementation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Reflect)]
pub enum FogMode {
    /// Only Bevy's analytic `DistanceFog` (no light shafts, ~free).
    Off,
    /// Our low-res ray-march ([`fog`]): spot + directional shafts, `fog_div` / `fog_steps` knobs.
    Cheap,
    /// Bevy 0.20 built-in `VolumetricFog` + `FogVolume` (full resolution, one march per light).
    Bevy,
}

impl FogMode {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "0" | "off" => Self::Off,
            "1" | "cheap" | "we" => Self::Cheap,
            "2" | "bevy" => Self::Bevy,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Cheap => "cheap",
            Self::Bevy => "bevy",
        }
    }
}

/// Lake surface implementation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Reflect)]
pub enum WaterMode {
    /// Dark glossy PBR plane: only specular highlights of lights (moon, flashlight).
    Flat,
    /// + analytic sky/moon reflection and ripples in the shader (no extra pass).
    Sky,
    /// + planar reflection: second camera, mirrored, oblique near plane, at `water_div` resolution.
    Planar,
}

impl WaterMode {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "0" | "flat" => Self::Flat,
            "1" | "sky" => Self::Sky,
            "2" | "planar" => Self::Planar,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Flat => "flat",
            Self::Sky => "sky",
            Self::Planar => "planar",
        }
    }
}

/// Every lighting knob the quality governor may turn. Insert/modify it; [`WeLightPlugin`] applies it.
///
/// Costs (Mac Chrome, see docs/decisions/0008-night-lighting.md) are what the governor's ladder is ordered by.
#[derive(Resource, Clone, Debug, PartialEq, Reflect)]
#[reflect(Resource)]
pub struct LightQuality {
    /// Spot (flashlight) shadow map size — Bevy shares it with point lights (`PointLightShadowMap`).
    pub spot_shadow_size: u32,
    /// Moon cascade size (`DirectionalLightShadowMap`).
    pub sun_shadow_size: u32,
    /// Number of moon cascades (1..=4).
    pub sun_cascades: u32,
    /// Max distance covered by moon cascades, metres.
    pub sun_shadow_distance: f32,
    pub shadow_filter: ShadowFilter,
    /// Flashlight casts shadows at all.
    pub spot_shadows: bool,
    pub fog: FogMode,
    /// Fog ray-march resolution divisor (1 = full, 2 = half, 4 = quarter...). [`FogMode::Cheap`] only.
    pub fog_div: u32,
    /// Ray-march steps per pixel ([`FogMode::Cheap`] and [`FogMode::Bevy`]).
    pub fog_steps: u32,
    pub water: WaterMode,
    /// Planar reflection resolution divisor.
    pub water_div: u32,
    /// Moon shadows of the planar reflection: `true` = sample the player camera's cascades (no shadow passes
    /// of its own; docs/decisions/0016-water-cost.md), `false` = Bevy's default, its own cascades.
    pub water_shared_shadows: bool,
    /// Render the planar reflection every N-th frame (1 = every frame).
    pub water_rate: u32,
    /// Use the baked lightmaps (else: flat ambient).
    pub baked: bool,
    /// Mirrors, glass and the probe cache ([`ReflectionQuality`]; copied into that resource on change).
    pub reflections: ReflectionQuality,
}

impl Default for LightQuality {
    fn default() -> Self {
        Self::preset(QualityPreset::Medium)
    }
}

/// Named starting points for [`LightQuality`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QualityPreset {
    /// Phone at the edge of its budget.
    Low,
    /// iPhone 15 target.
    Medium,
    /// Laptop.
    High,
}

impl QualityPreset {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "low" | "0" => Self::Low,
            "medium" | "med" | "1" => Self::Medium,
            "high" | "2" => Self::High,
            _ => return None,
        })
    }
}

impl LightQuality {
    pub fn preset(p: QualityPreset) -> Self {
        match p {
            QualityPreset::Low => Self {
                spot_shadow_size: 512,
                sun_shadow_size: 1024,
                sun_cascades: 1,
                sun_shadow_distance: 40.0,
                shadow_filter: ShadowFilter::Hardware2x2,
                spot_shadows: true,
                fog: FogMode::Cheap,
                fog_div: 4,
                fog_steps: 8,
                water: WaterMode::Sky,
                water_div: 4,
                water_shared_shadows: true,
                water_rate: 1,
                baked: true,
                reflections: ReflectionQuality::preset(QualityPreset::Low),
            },
            QualityPreset::Medium => Self {
                spot_shadow_size: 1024,
                sun_shadow_size: 1024,
                sun_cascades: 2,
                sun_shadow_distance: 60.0,
                shadow_filter: ShadowFilter::Gaussian,
                spot_shadows: true,
                fog: FogMode::Cheap,
                fog_div: 4,
                fog_steps: 12,
                water: WaterMode::Planar,
                water_div: 4,
                water_shared_shadows: true,
                water_rate: 1,
                baked: true,
                reflections: ReflectionQuality::preset(QualityPreset::Medium),
            },
            QualityPreset::High => Self {
                spot_shadow_size: 2048,
                sun_shadow_size: 2048,
                sun_cascades: 3,
                sun_shadow_distance: 90.0,
                shadow_filter: ShadowFilter::Pcss,
                spot_shadows: true,
                fog: FogMode::Cheap,
                fog_div: 2,
                fog_steps: 24,
                water: WaterMode::Planar,
                water_div: 2,
                water_shared_shadows: true,
                water_rate: 1,
                baked: true,
                reflections: ReflectionQuality::preset(QualityPreset::High),
            },
        }
    }

    /// Apply `key=value` overrides (URL query or CLI). Unknown keys return `false`.
    /// Keys: `q=low|medium|high` (preset; apply first), `shadows=hw|gauss|temporal|pcss|off`,
    /// `spotmap=`, `sunmap=`, `cascades=`, `fog=0|1|2` (off|cheap|bevy), `fogdiv=`, `fogsteps=`,
    /// `water=0|1|2` (flat|sky|planar), `waterdiv=`, `watershadow=own|shared`, `waterrate=N`, `bake=0|1`.
    pub fn set(&mut self, k: &str, v: &str) -> bool {
        let num = |d: u32| v.parse::<u32>().unwrap_or(d);
        match k {
            "q" | "quality" => {
                if let Some(p) = QualityPreset::parse(v) {
                    *self = Self::preset(p);
                }
            }
            "shadows" => {
                if v == "off" || v == "none" {
                    self.spot_shadows = false;
                } else if let Some(f) = ShadowFilter::parse(v) {
                    self.spot_shadows = true;
                    self.shadow_filter = f;
                }
            }
            "spotmap" => self.spot_shadow_size = num(self.spot_shadow_size).clamp(128, 4096).next_power_of_two(),
            "sunmap" => self.sun_shadow_size = num(self.sun_shadow_size).clamp(256, 4096).next_power_of_two(),
            "cascades" => self.sun_cascades = num(self.sun_cascades).clamp(1, 4),
            "fog" => self.fog = FogMode::parse(v).unwrap_or(self.fog),
            "fogdiv" => self.fog_div = num(self.fog_div).clamp(1, 8),
            "fogsteps" => self.fog_steps = num(self.fog_steps).clamp(2, 128),
            "water" => self.water = WaterMode::parse(v).unwrap_or(self.water),
            "waterdiv" => self.water_div = num(self.water_div).clamp(1, 8),
            "watershadow" => self.water_shared_shadows = v != "own",
            "waterrate" => self.water_rate = num(self.water_rate).clamp(1, 4),
            "bake" => self.baked = v != "0",
            _ => return self.reflections.set(k, v),
        }
        true
    }

    /// Short machine-readable summary for reports.
    pub fn to_json(&self) -> String {
        format!(
            "{{\"spot_shadow_size\":{},\"sun_shadow_size\":{},\"sun_cascades\":{},\"shadow_filter\":\"{}\",\"spot_shadows\":{},\"fog\":\"{}\",\"fog_div\":{},\"fog_steps\":{},\"water\":\"{}\",\"water_div\":{},\"water_shadows\":\"{}\",\"water_rate\":{},\"baked\":{},\"reflections\":{}}}",
            self.spot_shadow_size,
            self.sun_shadow_size,
            self.sun_cascades,
            self.shadow_filter.name(),
            self.spot_shadows,
            self.fog.name(),
            self.fog_div,
            self.fog_steps,
            self.water.name(),
            self.water_div,
            if self.water_shared_shadows { "shared" } else { "own" },
            self.water_rate,
            self.baked,
            self.reflections.to_json()
        )
    }
}

/// Knobs for reflective surfaces (planar mirrors, glass) and the memoized probe cache (`we-probes`).
///
/// A resource of its own so it works without [`LightQuality`] (the `we` facade drives it from the governor);
/// with [`WeLightPlugin`], `LightQuality::reflections` is copied into it whenever `LightQuality` changes.
/// Ladder order (expensive first): `mirrors` 2→1→0 (a mirror without a planar slot falls back to the probe
/// reflection), `mirror_div` 2→3→4, `glass_refraction` on→off, `probe_rays` (only while the cache is filling).
#[derive(Resource, Clone, Debug, PartialEq, Reflect)]
#[reflect(Resource)]
pub struct ReflectionQuality {
    /// Planar mirrors rendered per frame (each one = one more scene render at `1/mirror_div`). 0 = none.
    pub mirrors: u32,
    /// Planar mirror resolution divisor (1 = full).
    pub mirror_div: u32,
    /// Glass refracts the scene behind it (Bevy screen-space transmission: one copy of the main target per
    /// frame while glass is on screen). Off = alpha-blended glass with probe reflections only.
    pub glass_refraction: bool,
    /// Reflection probe cube face size, px (power of two, 16..256). Changing it re-traces the cache.
    pub probe_size: u32,
    /// Ray budget of the probe cache per frame while it is (re)filling; 0 = frozen (baked/cached data only).
    pub probe_rays: u32,
    /// Samples per reflection texel at mip 0 (rough mips take more) and per irradiance direction ×8.
    pub probe_spp: u32,
    /// `ProbeLit` surfaces (walls/furniture) read the cache. Off = they fall back to their plain
    /// `StandardMaterial`: on Safari the probe-lit material costs ~3.7 ms/Mpx (docs/decisions/0011-reflections.md).
    pub probe_lit: bool,
}

impl Default for ReflectionQuality {
    fn default() -> Self {
        Self::preset(QualityPreset::Medium)
    }
}

impl ReflectionQuality {
    pub fn preset(p: QualityPreset) -> Self {
        match p {
            QualityPreset::Low => Self { mirrors: 0, mirror_div: 4, glass_refraction: false, probe_size: 32, probe_rays: 8192, probe_spp: 2, probe_lit: false },
            QualityPreset::Medium => Self { mirrors: 1, mirror_div: 2, glass_refraction: true, probe_size: 64, probe_rays: 32768, probe_spp: 4, probe_lit: true },
            QualityPreset::High => Self { mirrors: 2, mirror_div: 1, glass_refraction: true, probe_size: 128, probe_rays: 131072, probe_spp: 8, probe_lit: true },
        }
    }

    /// `key=value` overrides: `refl=low|medium|high` (preset), `mirrors=`, `mirrordiv=`, `glass=0|1`
    /// (refraction), `probesize=`, `rays=`, `spp=`, `probelit=0|1`. Unknown keys return `false`.
    pub fn set(&mut self, k: &str, v: &str) -> bool {
        let num = |d: u32| v.parse::<u32>().unwrap_or(d);
        match k {
            "refl" => {
                if let Some(p) = QualityPreset::parse(v) {
                    *self = Self::preset(p);
                }
            }
            "mirrors" => self.mirrors = num(self.mirrors).min(4),
            "mirrordiv" => self.mirror_div = num(self.mirror_div).clamp(1, 8),
            "glass" => self.glass_refraction = v != "0",
            "probesize" => self.probe_size = num(self.probe_size).clamp(16, 256).next_power_of_two(),
            "rays" => self.probe_rays = num(self.probe_rays).min(1 << 22),
            "spp" => self.probe_spp = num(self.probe_spp).clamp(1, 256),
            "probelit" => self.probe_lit = v != "0",
            _ => return false,
        }
        true
    }

    pub fn to_json(&self) -> String {
        format!(
            "{{\"mirrors\":{},\"mirror_div\":{},\"glass_refraction\":{},\"probe_size\":{},\"probe_rays\":{},\"probe_spp\":{},\"probe_lit\":{}}}",
            self.mirrors, self.mirror_div, self.glass_refraction, self.probe_size, self.probe_rays, self.probe_spp, self.probe_lit
        )
    }
}

/// A hand-held flashlight. Put it on an entity with a [`SpotLight`]; [`WeLightPlugin`] keeps the
/// shadow settings in sync with [`LightQuality`].
#[derive(Component, Clone, Debug, Reflect)]
pub struct Flashlight {
    /// Light source radius in metres (PCSS penumbra size).
    pub source_radius: f32,
}

impl Default for Flashlight {
    fn default() -> Self {
        Self { source_radius: 0.04 }
    }
}

/// Marks the moon (directional light whose cascades follow [`LightQuality`]).
#[derive(Component, Clone, Debug, Default, Reflect)]
pub struct Moon;

/// Main plugin: quality knobs + fog + water.
pub struct WeLightPlugin;

impl Plugin for WeLightPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LightQuality>()
            .init_resource::<ReflectionQuality>()
            .register_type::<LightQuality>()
            .add_plugins((fog::NightFogPlugin, water::WaterPlugin, mirror::PlanarMirrorPlugin, webfix::WebGpuMemoryPlugin))
            .add_systems(PostUpdate, (apply_quality, sync_reflections).before(bevy::transform::TransformSystems::Propagate));
    }
}

fn sync_reflections(q: Res<LightQuality>, mut r: ResMut<ReflectionQuality>) {
    if q.is_changed() && *r != q.reflections {
        *r = q.reflections.clone();
    }
}

/// Re-applies [`LightQuality`] whenever it changes (and to newly spawned lights/cameras).
#[allow(clippy::type_complexity)]
fn apply_quality(
    q: Res<LightQuality>,
    mut commands: Commands,
    mut spot_map: ResMut<PointLightShadowMap>,
    mut sun_map: ResMut<DirectionalLightShadowMap>,
    mut spots: Query<(Entity, &mut SpotLight, Ref<Flashlight>)>,
    suns: Query<(Entity, Ref<Moon>)>,
    cams: Query<(Entity, Ref<Camera3d>), Without<water::ReflectionCamera>>,
) {
    let changed = q.is_changed();
    if changed {
        if spot_map.size != q.spot_shadow_size as usize {
            spot_map.size = q.spot_shadow_size as usize;
        }
        if sun_map.size != q.sun_shadow_size as usize {
            sun_map.size = q.sun_shadow_size as usize;
        }
    }
    for (e, mut spot, fl) in &mut spots {
        if changed || fl.is_added() {
            spot.shadow_maps_enabled = q.spot_shadows;
            #[cfg(feature = "pcss")]
            {
                spot.soft_shadows_enabled = q.shadow_filter == ShadowFilter::Pcss;
            }
            spot.radius = fl.source_radius;
            // The fog ray-march only scatters lights flagged volumetric.
            commands.entity(e).insert(VolumetricLight);
        }
    }
    for (e, m) in &suns {
        if changed || m.is_added() {
            let n = q.sun_cascades.clamp(1, 4) as usize;
            commands.entity(e).insert((
                bevy::light::CascadeShadowConfigBuilder {
                    num_cascades: n,
                    maximum_distance: q.sun_shadow_distance,
                    first_cascade_far_bound: if n == 1 { q.sun_shadow_distance } else { (q.sun_shadow_distance / 5.0).max(8.0) },
                    ..default()
                }
                .build(),
                VolumetricLight,
            ));
        }
    }
    for (e, r) in &cams {
        if changed || r.is_added() {
            commands.entity(e).insert(q.shadow_filter.method());
        }
    }
}

/// Content stamp of the engine sources this crate was compiled from (`WE_ENGINE_REV`, set by `we build`;
/// reading it makes cargo recompile the crate when it changes, even in a target dir shared by several
/// checkouts — docs/decisions/0016-water-cost.md). `"unstamped"` = built by plain cargo.
pub const ENGINE_REV: &str = match option_env!("WE_ENGINE_REV") {
    Some(v) => v,
    None => "unstamped",
};
