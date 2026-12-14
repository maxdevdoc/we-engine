//! Open sea and a dramatic sky (decision 0019).
//!
//! * [`Ocean`] — a camera-centred polar grid (dense near the camera, kilometres out to the horizon) displaced
//!   by a sum of Gerstner waves in the vertex shader (Tessendorf 2001 §3; Finch, GPU Gems ch. 1, 2004) with
//!   analytic normals and the Jacobian of the horizontal displacement (foam where the surface is compressed).
//!   Fragment: detail waves faded by pixel footprint (their lost slope variance widens the sun/moon glitter
//!   lobe, so the light path on the water forms by itself), Fresnel reflection of the analytic sky + clouds,
//!   light through thin crests (emerald subsurface term), procedural foam texture, horizon haze that blends
//!   into the sky's horizon colour. No reflection camera, no shadow maps, no prepass: one draw.
//! * [`Sky`] — a camera-centred cube drawn behind everything: gradient + sun/moon glow and disc, one cloud
//!   layer from a procedural fbm texture lit from behind (silver lining on thin parts and sun-facing edges),
//!   crepuscular rays (a few cloud taps toward the sun), stars. The sun/moon is the first `DirectionalLight`.
//! * [`OceanQuality`] — grid density, wave counts, foam texture, ray steps (`?ocean=high|medium|low`, fine keys
//!   `oceangrid=`, `oceanwaves=`, `oceandetail=`, `foam=0|1`, `rays=`). The facade maps the governor's
//!   `reflections` knob to it.
//!
//! Everything is procedural (no asset files): the 512² RGBA noise texture (cloud fbm, detail fbm, cellular
//! foam web, foam blotches) is generated at startup with mips.

use bevy::asset::{embedded_asset, RenderAssetUsages};
use bevy::camera::visibility::NoFrustumCulling;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::mesh::{Indices, MeshVertexBufferLayoutRef, PrimitiveTopology};
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, Extent3d, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError, TextureDimension, TextureFormat,
};
use bevy::shader::ShaderRef;
use std::f32::consts::PI;

/// Sea state presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Reflect)]
pub enum OceanWaves {
    /// Long low swell, glassy: moonlit or golden calm.
    Calm,
    /// Rolling swell with some whitecaps.
    #[default]
    Swell,
    /// Huge steep storm waves, foam streaks, glowing crests ("The Ninth Wave").
    Storm,
}

impl OceanWaves {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "calm" | "0" => Self::Calm,
            "swell" | "1" => Self::Swell,
            "storm" | "2" => Self::Storm,
            _ => return None,
        })
    }
    /// (peak wavelength m, shortest geometric wavelength m, steepness k·A of the peak wave, direction spread
    ///  rad, crest sharpening Σ Q·k·A, detail slope, foam)
    fn spectrum(self) -> (f32, f32, f32, f32, f32, f32, f32) {
        match self {
            Self::Calm => (34.0, 1.6, 0.06, 0.55, 0.6, 0.09, 0.12),
            Self::Swell => (75.0, 2.5, 0.13, 0.45, 0.9, 0.13, 0.5),
            Self::Storm => (95.0, 3.0, 0.34, 0.62, 1.3, 0.26, 1.0),
        }
    }
}

/// The open sea. Spawn one with a `Transform` whose `y` is the sea level (x/z are ignored: the surface
/// follows the camera out to the horizon): `commands.spawn((Ocean::new(OceanWaves::Storm), Transform::from_xyz(0.0, 0.0, 0.0)))`.
/// Lit by the first `DirectionalLight` (sun or moon); reflects the [`Sky`].
#[derive(Component, Clone, Debug, Reflect)]
#[require(Transform, Visibility)]
pub struct Ocean {
    pub waves: OceanWaves,
    /// Direction the waves travel (x, z).
    pub wind: Vec2,
    /// Wave height multiplier.
    pub height: f32,
    /// Horizontal sharpness of crests (Gerstner Q) multiplier, 0..1.2.
    pub choppiness: f32,
    /// Water body colour (seen through the surface, lit by the sky).
    pub deep_color: Color,
    /// Colour of light scattered through thin crests (emerald/turquoise).
    pub scatter_color: Color,
    /// Strength of the light through crests.
    pub scatter: f32,
    /// Foam amount multiplier (0 = none).
    pub foam: f32,
    /// Spray blown off the high crests (0 = none; storm default 1).
    pub spray: f32,
    /// Wave animation speed multiplier.
    pub speed: f32,
    /// Random seed of the wave directions/phases.
    pub seed: u32,
}

impl Ocean {
    pub fn new(waves: OceanWaves) -> Ocean {
        Ocean {
            waves,
            wind: Vec2::new(0.0, 1.0),
            height: 1.0,
            choppiness: 1.0,
            deep_color: Color::linear_rgb(0.02, 0.085, 0.09),
            scatter_color: Color::linear_rgb(0.06, 0.62, 0.42),
            scatter: 1.0,
            foam: 1.0,
            spray: match waves {
                OceanWaves::Storm => 1.0,
                OceanWaves::Swell => 0.35,
                OceanWaves::Calm => 0.0,
            },
            speed: 1.0,
            seed: 7,
        }
    }

    /// The geometric (vertex) waves for this sea state, `n` of them (longest first).
    pub fn waves(&self, n: usize) -> Vec<Wave> {
        let (lmax, lmin, steep, spread, chop, _, _) = self.waves.spectrum();
        build_waves(self, n, lmax, lmin, steep * self.height.max(0.0).sqrt(), spread, chop * self.choppiness, self.seed)
    }

    /// Small waves evaluated per pixel (normals only).
    pub fn detail_waves(&self, n: usize) -> Vec<Wave> {
        let (_, lmin, _, spread, _, slope, _) = self.waves.spectrum();
        let mut rng = self.seed.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
        let mut out = Vec::with_capacity(n);
        let wind = self.wind.normalize_or(Vec2::Y);
        let base = f32::atan2(wind.y, wind.x);
        for i in 0..n {
            let t = if n > 1 { i as f32 / (n - 1) as f32 } else { 0.0 };
            // from a few times the shortest vertex wave (normals where the grid is too coarse for it) down to 12 cm
            let lambda = lmin * 5.0 * (0.12 / (lmin * 5.0)).powf(t);
            let k = 2.0 * PI / lambda;
            let ang = base + (rnd(&mut rng) * 2.0 - 1.0) * (spread * 1.6 * (1.0 - t) + PI * t);
            let s = slope / (n as f32).sqrt() * (0.7 + 0.6 * rnd(&mut rng));
            out.push(Wave {
                dir: Vec2::new(ang.cos(), ang.sin()),
                k,
                amplitude: s / k,
                omega: (9.81 * k).sqrt() * self.speed,
                phase: rnd(&mut rng) * 2.0 * PI,
                q: 0.0,
            });
        }
        out
    }

    /// Sea surface height above the level at world (x, z) at time `t` (seconds of `Time`), from the same
    /// waves the vertex shader uses (all [`MAX_WAVES`]; lower quality drops only the shortest): float a boat,
    /// keep a camera above the crests.
    pub fn height_at(&self, x: f32, z: f32, t: f32) -> f32 {
        self.height_with(&self.waves(MAX_WAVES), x, z, t)
    }

    /// [`Ocean::height_at`] with precomputed [`Ocean::waves`] (no allocation per call).
    pub fn height_with(&self, waves: &[Wave], x: f32, z: f32, t: f32) -> f32 {
        // Gerstner moves points horizontally: find the rest position whose displaced position is (x, z)
        let target = Vec2::new(x, z);
        let mut p = target;
        for _ in 0..4 {
            let d = displace(waves, p, t);
            p = target - Vec2::new(d.x, d.z);
        }
        displace(waves, p, t).y
    }
}

impl Default for Ocean {
    fn default() -> Self {
        Ocean::new(OceanWaves::Swell)
    }
}

/// One Gerstner wave.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wave {
    pub dir: Vec2,
    /// Wavenumber 2π/λ (rad/m).
    pub k: f32,
    pub amplitude: f32,
    /// Angular frequency (deep water: √(g·k)), rad/s.
    pub omega: f32,
    pub phase: f32,
    /// Gerstner steepness Q (horizontal displacement factor).
    pub q: f32,
}

/// Displacement of the surface point with rest position `p` at time `t` (Σ Gerstner).
pub fn displace(waves: &[Wave], p: Vec2, t: f32) -> Vec3 {
    let mut d = Vec3::ZERO;
    for w in waves {
        let ph = w.k * w.dir.dot(p) - w.omega * t + w.phase;
        let (s, c) = ph.sin_cos();
        let qa = w.q * w.amplitude;
        d += Vec3::new(qa * w.dir.x * c, w.amplitude * s, qa * w.dir.y * c);
    }
    d
}

fn rnd(state: &mut u32) -> f32 {
    *state = state.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let mut x = *state;
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    (x >> 8) as f32 / (1u32 << 24) as f32
}

#[allow(clippy::too_many_arguments)]
fn build_waves(o: &Ocean, n: usize, lpeak: f32, lmin: f32, steep: f32, spread: f32, chop: f32, seed: u32) -> Vec<Wave> {
    let mut rng = seed.wrapping_add(0x9e37_79b9);
    let wind = o.wind.normalize_or(Vec2::Y);
    let base = f32::atan2(wind.y, wind.x);
    let n = n.max(1);
    let lmax = lpeak * 1.45;
    let mut out = Vec::with_capacity(n);
    let mut budget = 0.0;
    for i in 0..n {
        let t = if n > 1 { i as f32 / (n - 1) as f32 } else { 0.0 };
        // geometric wavelengths from 1.45× the peak down, jittered so no two waves lock into a pattern
        let lambda = lmax * (lmin / lmax).powf(t) * (0.92 + 0.16 * rnd(&mut rng));
        let k = 2.0 * PI / lambda;
        // slope spectrum: peaked at λp, falling fast for longer waves and slowly for shorter ones
        let x = lambda / lpeak;
        let shape = if x > 1.0 { (-(x - 1.0) * 4.0).exp() } else { x.powf(0.25) };
        let s = steep * shape * (0.8 + 0.4 * rnd(&mut rng));
        // the long rollers follow the wind (long-crested), shorter ones spread wider
        let ang = base + (rnd(&mut rng) * 2.0 - 1.0) * spread * (0.3 + 0.7 * t);
        // crest-sharpening budget goes mostly to the big waves
        let share = s * x.min(1.5);
        budget += share;
        out.push(Wave {
            dir: Vec2::new(ang.cos(), ang.sin()),
            k,
            amplitude: s / k,
            omega: (9.81 * k).sqrt() * o.speed,
            phase: rnd(&mut rng) * 2.0 * PI,
            q: share,
        });
    }
    // Q_i k_i A_i = chop · share_i / Σ share (GPU Gems ch.1: Σ Q k A ≤ 1 never loops; a storm allows a little
    // more: rare overlaps make sharp, slightly folded crests — where the foam goes)
    for w in &mut out {
        let s = w.k * w.amplitude;
        w.q = chop * w.q / budget.max(1.0e-6) / s.max(1.0e-6);
    }
    out
}

/// The sky dome. Spawn one: `commands.spawn(Sky::storm_dawn())`. The sun/moon direction and colour come
/// from the first `DirectionalLight`; [`Ocean`] reflects this sky.
#[derive(Component, Clone, Debug, Reflect)]
pub struct Sky {
    pub zenith: Color,
    pub horizon: Color,
    /// Gradient exponent: small = the horizon colour climbs high.
    pub horizon_curve: f32,
    /// Glow around the sun/moon (tint) and its strength.
    pub glow: Color,
    pub glow_strength: f32,
    /// Narrowness of the halo (8 = wide, 200 = tight).
    pub glow_power: f32,
    /// Apparent disc radius, degrees (painters exaggerate: 0.6–1.5).
    pub disc_deg: f32,
    /// Disc brightness (× the light).
    pub disc: f32,
    /// Cloud coverage 0..1 (0 = clear).
    pub clouds: f32,
    /// Unlit cloud body colour.
    pub cloud_color: Color,
    /// Silver lining tint (× the light colour).
    pub cloud_light: Color,
    /// Cloud feature size: larger = smaller clouds.
    pub cloud_scale: f32,
    /// Cloud drift (noise uv per second).
    pub cloud_wind: Vec2,
    /// Edge softness 0.05..0.6.
    pub cloud_softness: f32,
    /// Crepuscular rays strength (0 = off).
    pub rays: f32,
    /// Stars (0 = none).
    pub stars: f32,
    /// Horizon haze over the sea: 1/m (0.001 = a kilometre to the haze).
    pub haze: f32,
}

impl Default for Sky {
    fn default() -> Self {
        Sky::golden()
    }
}

impl Sky {
    /// Storm at dawn: dark heavy clouds, a low sun breaking through, golden-amber light ("The Ninth Wave").
    pub fn storm_dawn() -> Sky {
        Sky {
            zenith: Color::linear_rgb(0.045, 0.05, 0.075),
            horizon: Color::linear_rgb(0.78, 0.34, 0.07),
            horizon_curve: 0.28,
            glow: Color::linear_rgb(1.0, 0.52, 0.13),
            glow_strength: 1.8,
            glow_power: 22.0,
            disc_deg: 1.2,
            disc: 16.0,
            clouds: 0.72,
            cloud_color: Color::linear_rgb(0.065, 0.045, 0.075),
            cloud_light: Color::linear_rgb(1.0, 0.6, 0.26),
            cloud_scale: 0.22,
            cloud_wind: Vec2::new(0.003, 0.0012),
            cloud_softness: 0.22,
            rays: 1.4,
            stars: 0.0,
            haze: 1.0 / 2400.0,
        }
    }
    /// Moonlit night: deep blue-green sky, big moon with a halo, thin clouds, stars.
    pub fn moonlit() -> Sky {
        Sky {
            zenith: Color::linear_rgb(0.012, 0.03, 0.06),
            horizon: Color::linear_rgb(0.07, 0.14, 0.17),
            horizon_curve: 0.5,
            glow: Color::linear_rgb(0.55, 0.75, 0.8),
            glow_strength: 0.6,
            glow_power: 24.0,
            disc_deg: 1.3,
            disc: 18.0,
            clouds: 0.42,
            cloud_color: Color::linear_rgb(0.015, 0.03, 0.045),
            cloud_light: Color::linear_rgb(0.75, 0.9, 1.0),
            cloud_scale: 0.28,
            cloud_wind: Vec2::new(0.0015, 0.0006),
            cloud_softness: 0.45,
            rays: 0.35,
            stars: 1.2,
            haze: 1.0 / 2600.0,
        }
    }
    /// Calm golden evening: warm haze, scattered clouds.
    pub fn golden() -> Sky {
        Sky {
            zenith: Color::linear_rgb(0.13, 0.16, 0.27),
            horizon: Color::linear_rgb(0.95, 0.56, 0.24),
            horizon_curve: 0.38,
            glow: Color::linear_rgb(1.0, 0.6, 0.26),
            glow_strength: 1.2,
            glow_power: 16.0,
            disc_deg: 0.9,
            disc: 20.0,
            clouds: 0.5,
            cloud_color: Color::linear_rgb(0.2, 0.13, 0.16),
            cloud_light: Color::linear_rgb(1.0, 0.75, 0.5),
            cloud_scale: 0.3,
            cloud_wind: Vec2::new(0.002, 0.001),
            cloud_softness: 0.35,
            rays: 0.6,
            stars: 0.0,
            haze: 1.0 / 3000.0,
        }
    }
}

/// Cost knobs of the ocean and sky (the facade maps the governor's `reflections` knob onto the presets).
#[derive(Resource, Clone, Debug, PartialEq, Reflect)]
pub struct OceanQuality {
    /// Grid: angular segments and rings (vertices ≈ segments × rings).
    pub segments: u32,
    pub rings: u32,
    /// Gerstner waves in the vertex shader (≤ 16).
    pub waves: u32,
    /// Detail waves per pixel (≤ 12).
    pub detail: u32,
    /// Foam texture (off: flat foam tint from the Jacobian only).
    pub foam_texture: bool,
    /// Sun-facing cloud edge light (one more cloud tap per sky/reflection pixel).
    pub cloud_edges: bool,
    /// Crepuscular ray taps per sky pixel near the sun (0 = off).
    pub ray_steps: u32,
    /// Spray billboards: cells per side of the grid around the camera (0 = off).
    pub spray: u32,
}

impl OceanQuality {
    pub fn high() -> Self {
        OceanQuality { segments: 512, rings: 320, waves: 16, detail: 12, foam_texture: true, cloud_edges: true, ray_steps: 8, spray: 36 }
    }
    pub fn medium() -> Self {
        OceanQuality { segments: 384, rings: 224, waves: 12, detail: 8, foam_texture: true, cloud_edges: true, ray_steps: 5, spray: 24 }
    }
    pub fn low() -> Self {
        OceanQuality { segments: 256, rings: 144, waves: 8, detail: 4, foam_texture: true, cloud_edges: false, ray_steps: 0, spray: 0 }
    }
    pub fn preset(name: &str) -> Option<Self> {
        Some(match name {
            "high" | "2" => Self::high(),
            "medium" | "1" => Self::medium(),
            "low" | "0" => Self::low(),
            _ => return None,
        })
    }
    /// Page/CLI keys: `ocean=high|medium|low`, `oceangrid=<segments>` (rings follow), `oceanwaves=`,
    /// `oceandetail=`, `foam=0|1`, `rays=`, `spray=<cells per side>`. Returns whether the key was used.
    pub fn set(&mut self, k: &str, v: &str) -> bool {
        let n = |d: u32| v.parse::<u32>().unwrap_or(d);
        match k {
            "ocean" => {
                if let Some(p) = Self::preset(v) {
                    *self = p;
                }
            }
            "oceangrid" => {
                self.segments = n(self.segments).clamp(32, 1024);
                self.rings = (self.segments * 5 / 8).max(32);
            }
            "oceanwaves" => self.waves = n(self.waves).clamp(1, 16),
            "oceandetail" => self.detail = n(self.detail).min(12),
            "foam" => self.foam_texture = v != "0",
            "rays" => self.ray_steps = n(self.ray_steps).min(16),
            "spray" => self.spray = n(self.spray).min(64),
            _ => return false,
        }
        true
    }
    pub fn name(&self) -> &'static str {
        if *self == Self::high() {
            "high"
        } else if *self == Self::medium() {
            "medium"
        } else if *self == Self::low() {
            "low"
        } else {
            "custom"
        }
    }
}

impl Default for OceanQuality {
    fn default() -> Self {
        Self::medium()
    }
}

/// Gerstner waves of the full spectrum (the vertex shader uses the first `OceanQuality::waves`).
pub const MAX_WAVES: usize = 16;
const MAX_DETAIL: usize = 12;
/// Outer radius of the grid (m): beyond it the sky's horizon haze continues the sea.
pub const OCEAN_RADIUS: f32 = 12_000.0;
const INNER_RADIUS: f32 = 0.5;

#[derive(Clone, Copy, Debug, ShaderType, PartialEq)]
pub struct OceanUniform {
    pub sun: Vec4,
    pub sun_color: Vec4,
    pub zenith: Vec4,
    pub horizon: Vec4,
    pub glow: Vec4,
    pub cloud_dark: Vec4,
    pub cloud_lit: Vec4,
    pub cloud: Vec4,
    pub deep: Vec4,
    pub scatter: Vec4,
    pub misc: Vec4,
    pub light: Vec4,
    pub counts: UVec4,
    pub spray: Vec4,
    pub waves: [Vec4; MAX_WAVES],
    pub waves_b: [Vec4; MAX_WAVES],
    pub detail: [Vec4; MAX_DETAIL],
    pub detail_b: [Vec4; MAX_DETAIL],
}

impl Default for OceanUniform {
    fn default() -> Self {
        OceanUniform {
            sun: Vec4::new(0.0, 0.2, -1.0, 0.9999),
            sun_color: Vec4::ONE,
            zenith: Vec4::new(0.1, 0.15, 0.25, 1.0),
            horizon: Vec4::new(0.6, 0.5, 0.4, 0.5),
            glow: Vec4::new(1.0, 0.6, 0.3, 16.0),
            cloud_dark: Vec4::ZERO,
            cloud_lit: Vec4::ZERO,
            cloud: Vec4::new(0.3, 0.0, 0.0, 0.3),
            deep: Vec4::new(0.01, 0.03, 0.04, 0.001),
            scatter: Vec4::new(0.1, 0.6, 0.4, 1.0),
            misc: Vec4::new(0.0, 1.0, 1.0, 0.0),
            light: Vec4::new(1.0, 1.0, 0.05, 0.0004),
            counts: UVec4::ZERO,
            spray: Vec4::new(0.0, 9.0, 0.0, 0.0),
            waves: [Vec4::ZERO; MAX_WAVES],
            waves_b: [Vec4::ZERO; MAX_WAVES],
            detail: [Vec4::ZERO; MAX_DETAIL],
            detail_b: [Vec4::ZERO; MAX_DETAIL],
        }
    }
}

/// Ocean surface material (vertex Gerstner displacement + sea shading).
#[derive(Asset, AsBindGroup, TypePath, Clone, Debug)]
pub struct OceanMaterial {
    #[uniform(0)]
    pub params: OceanUniform,
    #[texture(1)]
    #[sampler(2)]
    pub noise: Handle<Image>,
}

/// Sky dome material (same parameters as the ocean so reflection and sky agree).
#[derive(Asset, AsBindGroup, TypePath, Clone, Debug)]
pub struct SkyMaterial {
    #[uniform(0)]
    pub params: OceanUniform,
    #[texture(1)]
    #[sampler(2)]
    pub noise: Handle<Image>,
}

/// Spray billboards over the crests (alpha blended).
#[derive(Asset, AsBindGroup, TypePath, Clone, Debug)]
pub struct SprayMaterial {
    #[uniform(0)]
    pub params: OceanUniform,
    #[texture(1)]
    #[sampler(2)]
    pub noise: Handle<Image>,
}

impl Material for SprayMaterial {
    fn vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Blend
    }
    fn enable_prepass() -> bool {
        false
    }
    fn enable_shadows() -> bool {
        false
    }
    fn specialize(
        _p: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        set_entries(descriptor, "spray_vertex", "spray_fragment");
        Ok(())
    }
}

/// The spray billboards of an [`Ocean`] (child entity).
#[derive(Component)]
pub struct OceanSpray;

const SHADER: &str = "embedded://we_light/ocean.wesl";

fn set_entries(descriptor: &mut RenderPipelineDescriptor, vs: &'static str, fs: &'static str) {
    descriptor.vertex.entry_point = Some(vs.into());
    if let Some(f) = descriptor.fragment.as_mut() {
        f.entry_point = Some(fs.into());
    }
    descriptor.primitive.cull_mode = None;
}

impl Material for OceanMaterial {
    fn vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
    fn enable_prepass() -> bool {
        false
    }
    fn enable_shadows() -> bool {
        false
    }
    fn specialize(
        _p: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        set_entries(descriptor, "ocean_vertex", "ocean_fragment");
        Ok(())
    }
}

impl Material for SkyMaterial {
    fn vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
    fn enable_prepass() -> bool {
        false
    }
    fn enable_shadows() -> bool {
        false
    }
    fn specialize(
        _p: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        set_entries(descriptor, "sky_vertex", "sky_fragment");
        Ok(())
    }
}

/// The procedural noise texture shared by sky and sea.
#[derive(Resource, Clone)]
pub struct OceanNoise(pub Handle<Image>);

/// Live numbers for reports (`scene.ocean`).
#[derive(Resource, Clone, Debug, Default)]
pub struct OceanStats {
    pub vertices: u32,
    pub triangles: u32,
    pub waves: u32,
    pub detail: u32,
    pub quality: String,
    /// Sum of the wave amplitudes (m): roughly half the highest crest-to-trough.
    pub amplitude: f32,
}

/// Marks the ocean surface mesh entity built from an [`Ocean`] (same entity).
#[derive(Component)]
struct OceanBuilt {
    quality: OceanQuality,
}

#[derive(Component)]
struct SkyBuilt;

pub struct OceanPlugin;

impl Plugin for OceanPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "ocean.wesl");
        app.add_plugins((MaterialPlugin::<OceanMaterial>::default(), MaterialPlugin::<SkyMaterial>::default(), MaterialPlugin::<SprayMaterial>::default()))
            .init_resource::<OceanQuality>()
            .init_resource::<OceanStats>()
            .register_type::<Ocean>()
            .register_type::<Sky>()
            .add_systems(PostUpdate, (build_ocean, build_sky, update_params).chain().before(bevy::transform::TransformSystems::Propagate));
    }
}

fn noise_handle(commands: &mut Commands, have: &Option<Res<OceanNoise>>, images: &mut Assets<Image>, made: &mut Option<Handle<Image>>) -> Handle<Image> {
    if let Some(n) = have {
        return n.0.clone();
    }
    if let Some(h) = made {
        return h.clone();
    }
    let h = images.add(noise_image(512));
    commands.insert_resource(OceanNoise(h.clone()));
    *made = Some(h.clone());
    h
}

#[allow(clippy::too_many_arguments)]
fn build_ocean(
    mut commands: Commands,
    q: Res<OceanQuality>,
    oceans: Query<(Entity, Option<&OceanBuilt>), With<Ocean>>,
    noise: Option<Res<OceanNoise>>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut mats: ResMut<Assets<OceanMaterial>>,
    mut spray_mats: ResMut<Assets<SprayMaterial>>,
    sprays: Query<(Entity, &ChildOf), With<OceanSpray>>,
    mut stats: ResMut<OceanStats>,
    mut made: Local<Option<Handle<Image>>>,
) {
    for (e, built) in &oceans {
        if built.is_some_and(|b| b.quality == *q) {
            continue;
        }
        let tex = noise_handle(&mut commands, &noise, &mut images, &mut made);
        let mesh = polar_grid(q.segments, q.rings);
        stats.vertices = (q.segments * q.rings + 1) as u32;
        stats.triangles = q.segments * (2 * q.rings - 1);
        stats.quality = q.name().into();
        let mat = mats.add(OceanMaterial { params: OceanUniform::default(), noise: tex });
        commands.entity(e).insert((
            Mesh3d(meshes.add(mesh)),
            MeshMaterial3d(mat),
            NoFrustumCulling,
            NotShadowCaster,
            NotShadowReceiver,
            OceanBuilt { quality: q.clone() },
        ));
        for (s, parent) in &sprays {
            if parent.parent() == e {
                commands.entity(s).despawn();
            }
        }
        if q.spray > 0 {
            let tex = noise_handle(&mut commands, &noise, &mut images, &mut made);
            commands.spawn((
                Mesh3d(meshes.add(spray_quads(q.spray * q.spray))),
                MeshMaterial3d(spray_mats.add(SprayMaterial { params: OceanUniform::default(), noise: tex })),
                Transform::default(),
                Visibility::default(),
                NoFrustumCulling,
                NotShadowCaster,
                NotShadowReceiver,
                OceanSpray,
                ChildOf(e),
            ));
        }
    }
}

/// `n` quads: position = (corner x, corner y, quad id); the vertex shader places them.
fn spray_quads(n: u32) -> Mesh {
    let mut pos: Vec<[f32; 3]> = Vec::with_capacity(n as usize * 4);
    let mut idx: Vec<u32> = Vec::with_capacity(n as usize * 6);
    for i in 0..n {
        let id = i as f32;
        pos.extend_from_slice(&[[-1.0, -1.0, id], [1.0, -1.0, id], [1.0, 1.0, id], [-1.0, 1.0, id]]);
        let b = i * 4;
        idx.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
    }
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD)
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
        .with_inserted_indices(Indices::U32(idx))
}

fn build_sky(
    mut commands: Commands,
    skies: Query<Entity, (With<Sky>, Without<SkyBuilt>)>,
    noise: Option<Res<OceanNoise>>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut mats: ResMut<Assets<SkyMaterial>>,
    mut made: Local<Option<Handle<Image>>>,
) {
    for e in &skies {
        let tex = noise_handle(&mut commands, &noise, &mut images, &mut made);
        let mat = mats.add(SkyMaterial { params: OceanUniform::default(), noise: tex });
        commands.entity(e).insert((
            Mesh3d(meshes.add(sky_cube())),
            MeshMaterial3d(mat),
            Transform::default(),
            Visibility::default(),
            NoFrustumCulling,
            NotShadowCaster,
            NotShadowReceiver,
            SkyBuilt,
        ));
    }
}

fn lin(c: Color) -> Vec3 {
    let l = c.to_linear();
    Vec3::new(l.red, l.green, l.blue)
}

/// Builds the shared uniform from the sky, the ocean, the first directional light and the quality.
pub fn make_uniform(sky: &Sky, ocean: Option<(&Ocean, f32)>, light: Option<(Vec3, Color, f32)>, q: &OceanQuality) -> OceanUniform {
    let (dir, color, lux) = light.unwrap_or((Vec3::new(0.0, 0.2, -1.0).normalize(), Color::WHITE, std::f32::consts::PI));
    let c = lin(color);
    let c = c / c.max_element().max(1.0e-4);
    let mut u = OceanUniform {
        sun: dir.normalize_or(Vec3::Y).extend(sky.disc_deg.to_radians().cos()),
        sun_color: c.extend(sky.disc),
        zenith: lin(sky.zenith).extend(sky.glow_strength),
        horizon: lin(sky.horizon).extend(sky.horizon_curve),
        glow: lin(sky.glow).extend(sky.glow_power),
        cloud_dark: lin(sky.cloud_color).extend(sky.clouds.clamp(0.0, 1.0)),
        cloud_lit: lin(sky.cloud_light).extend(sky.rays),
        cloud: Vec4::new(sky.cloud_scale, sky.cloud_wind.x, sky.cloud_wind.y, sky.cloud_softness),
        light: Vec4::new(lux / PI, 1.0, 0.05, 0.0004),
        counts: UVec4::new(0, 0, q.ray_steps, q.foam_texture as u32 | ((q.cloud_edges as u32) << 1)),
        ..default()
    };
    u.deep.w = sky.haze;
    u.misc.w = sky.stars;
    if let Some((o, level)) = ocean {
        // always the full spectrum, truncated: lower quality drops the shortest waves only
        let mut waves = o.waves(MAX_WAVES);
        waves.truncate(q.waves.clamp(1, MAX_WAVES as u32) as usize);
        let mut detail = o.detail_waves(MAX_DETAIL);
        detail.truncate(q.detail.min(MAX_DETAIL as u32) as usize);
        for (i, w) in waves.iter().enumerate() {
            u.waves[i] = Vec4::new(w.dir.x, w.dir.y, w.k, w.amplitude);
            u.waves_b[i] = Vec4::new(w.omega, w.phase, w.q, 0.0);
        }
        for (i, w) in detail.iter().enumerate() {
            u.detail[i] = Vec4::new(w.dir.x, w.dir.y, w.k, w.k * w.amplitude);
            u.detail_b[i] = Vec4::new(w.omega, w.phase, 0.0, 0.0);
        }
        u.counts.x = waves.len() as u32;
        u.counts.y = detail.len() as u32;
        let amp: f32 = waves.iter().map(|w| w.amplitude).sum();
        let (_, _, _, _, _, _, foam) = o.waves.spectrum();
        u.deep = lin(o.deep_color).extend(sky.haze);
        u.scatter = lin(o.scatter_color).extend(o.scatter);
        u.misc = Vec4::new(level, 1.0, foam * o.foam, sky.stars);
        u.spray = Vec4::new(q.spray as f32, 7.0, o.spray, 0.0);
        let ratio = (OCEAN_RADIUS / INNER_RADIUS).powf(1.0 / (q.rings.max(2) - 1) as f32) - 1.0;
        // base slope variance: the sub-pixel capillary roughness that is never modelled
        u.light = Vec4::new(lux / PI, amp.max(0.05), ratio, 0.0025 + 0.002 * foam);
    }
    u
}

#[allow(clippy::type_complexity)]
fn update_params(
    q: Res<OceanQuality>,
    skies: Query<&Sky>,
    oceans: Query<(&Ocean, &GlobalTransform, &MeshMaterial3d<OceanMaterial>)>,
    sky_mats_q: Query<&MeshMaterial3d<SkyMaterial>>,
    spray_q: Query<&MeshMaterial3d<SprayMaterial>>,
    mut spray_mats: ResMut<Assets<SprayMaterial>>,
    lights: Query<(&DirectionalLight, &GlobalTransform)>,
    mut ocean_mats: ResMut<Assets<OceanMaterial>>,
    mut sky_mats: ResMut<Assets<SkyMaterial>>,
    mut stats: ResMut<OceanStats>,
) {
    let default_sky = Sky::default();
    let sky = skies.iter().next().unwrap_or(&default_sky);
    let light = lights.iter().next().map(|(l, g)| (g.back().as_vec3(), l.color, l.illuminance));
    let first = oceans.iter().next();
    let u = make_uniform(sky, first.map(|(o, g, _)| (o, g.translation().y)), light, &q);
    if let Some((o, _, _)) = first {
        stats.waves = u.counts.x;
        stats.detail = u.counts.y;
        stats.amplitude = o.waves(MAX_WAVES).iter().take(q.waves as usize).map(|w| w.amplitude).sum();
    }
    for m in &spray_q {
        if spray_mats.get(&m.0).is_some_and(|mat| mat.params != u)
            && let Some(mut mat) = spray_mats.get_mut(&m.0)
        {
            mat.params = u;
        }
    }
    for (o, g, m) in &oceans {
        let u = make_uniform(sky, Some((o, g.translation().y)), light, &q);
        if ocean_mats.get(&m.0).is_some_and(|mat| mat.params != u)
            && let Some(mut mat) = ocean_mats.get_mut(&m.0)
        {
            mat.params = u;
        }
    }
    for m in &sky_mats_q {
        if sky_mats.get(&m.0).is_some_and(|mat| mat.params != u)
            && let Some(mut mat) = sky_mats.get_mut(&m.0)
        {
            mat.params = u;
        }
    }
}

/// Camera-centred polar grid (local xz; the vertex shader adds the camera position): a centre vertex and
/// `rings` rings of `segments` vertices, radii growing geometrically from 0.5 m to [`OCEAN_RADIUS`].
pub fn polar_grid(segments: u32, rings: u32) -> Mesh {
    let segments = segments.max(8);
    let rings = rings.max(2);
    let q = (OCEAN_RADIUS / INNER_RADIUS).powf(1.0 / (rings - 1) as f32);
    let mut pos: Vec<[f32; 3]> = Vec::with_capacity((segments * rings + 1) as usize);
    pos.push([0.0, 0.0, 0.0]);
    let mut r = INNER_RADIUS;
    for _ in 0..rings {
        for s in 0..segments {
            let a = s as f32 / segments as f32 * 2.0 * PI;
            pos.push([r * a.cos(), 0.0, r * a.sin()]);
        }
        r *= q;
    }
    let mut idx: Vec<u32> = Vec::with_capacity((segments * (rings * 2 - 1) * 3) as usize);
    for s in 0..segments {
        let a = 1 + s;
        let b = 1 + (s + 1) % segments;
        idx.extend_from_slice(&[0, b, a]);
    }
    for ring in 0..rings - 1 {
        let o0 = 1 + ring * segments;
        let o1 = o0 + segments;
        for s in 0..segments {
            let s1 = (s + 1) % segments;
            idx.extend_from_slice(&[o0 + s, o0 + s1, o1 + s, o0 + s1, o1 + s1, o1 + s]);
        }
    }
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD)
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
        .with_inserted_indices(Indices::U32(idx))
}

fn sky_cube() -> Mesh {
    let p = [
        [-1.0, -1.0, -1.0],
        [1.0, -1.0, -1.0],
        [1.0, 1.0, -1.0],
        [-1.0, 1.0, -1.0],
        [-1.0, -1.0, 1.0],
        [1.0, -1.0, 1.0],
        [1.0, 1.0, 1.0],
        [-1.0, 1.0, 1.0],
    ];
    let idx: Vec<u32> = vec![
        0, 1, 2, 0, 2, 3, 5, 4, 7, 5, 7, 6, 4, 0, 3, 4, 3, 7, 1, 5, 6, 1, 6, 2, 3, 2, 6, 3, 6, 7, 4, 5, 1, 4, 1, 0,
    ];
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD)
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, p.to_vec())
        .with_inserted_indices(Indices::U32(idx))
}

// ---- procedural noise texture ----------------------------------------------------------------------------

fn hash2(x: i32, y: i32, seed: u32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ seed.wrapping_mul(0xcb1a_b31f);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^ (h >> 15)
}

/// Tileable gradient noise with period `p` cells, value in about [-1, 1].
fn gradient(x: f32, y: f32, p: i32, seed: u32) -> f32 {
    let (xi, yi) = (x.floor() as i32, y.floor() as i32);
    let (fx, fy) = (x - xi as f32, y - yi as f32);
    let g = |i: i32, j: i32, dx: f32, dy: f32| {
        let h = hash2(i.rem_euclid(p), j.rem_euclid(p), seed);
        let a = (h & 0xffff) as f32 / 65536.0 * 2.0 * PI;
        a.cos() * dx + a.sin() * dy
    };
    let s = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (u, v) = (s(fx), s(fy));
    let a = g(xi, yi, fx, fy);
    let b = g(xi + 1, yi, fx - 1.0, fy);
    let c = g(xi, yi + 1, fx, fy - 1.0);
    let d = g(xi + 1, yi + 1, fx - 1.0, fy - 1.0);
    let ab = a + (b - a) * u;
    let cd = c + (d - c) * u;
    (ab + (cd - ab) * v) * 1.41
}

fn fbm(x: f32, y: f32, period: i32, octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut amp, mut norm, mut f) = (0.0, 0.5, 0.0, 1.0);
    for o in 0..octaves {
        sum += amp * gradient(x * f, y * f, period * f as i32, seed.wrapping_add(o * 101));
        norm += amp;
        amp *= 0.5;
        f *= 2.0;
    }
    sum / norm
}

/// Cellular (Worley) F2−F1: thin bright lines along cell borders — a foam web. Period `p` cells.
fn cellular(x: f32, y: f32, p: i32, seed: u32) -> f32 {
    let (xi, yi) = (x.floor() as i32, y.floor() as i32);
    let (mut f1, mut f2) = (9.0f32, 9.0f32);
    for j in -1..=1 {
        for i in -1..=1 {
            let (cx, cy) = (xi + i, yi + j);
            let h = hash2(cx.rem_euclid(p), cy.rem_euclid(p), seed);
            let px = cx as f32 + (h & 0xffff) as f32 / 65536.0;
            let py = cy as f32 + (h >> 16) as f32 / 65536.0;
            let d = (px - x).hypot(py - y);
            if d < f1 {
                f2 = f1;
                f1 = d;
            } else if d < f2 {
                f2 = d;
            }
        }
    }
    f2 - f1
}

/// 512² RGBA8 noise with a full mip chain: R cloud fbm (large), G detail fbm, B foam web, A foam blotches.
pub fn noise_image(size: u32) -> Image {
    let n = size as usize;
    let mut base = vec![0u8; n * n * 4];
    let inv = 1.0 / size as f32;
    for y in 0..n {
        for x in 0..n {
            let (u, v) = (x as f32 * inv, y as f32 * inv);
            let r = fbm(u * 4.0, v * 4.0, 4, 6, 11) * 0.5 + 0.5;
            let g = fbm(u * 16.0, v * 16.0, 16, 5, 23) * 0.5 + 0.5;
            // foam web: two scales of cell borders, warped a little by noise
            let wx = fbm(u * 8.0, v * 8.0, 8, 3, 41) * 0.35;
            let wy = fbm(u * 8.0 + 3.1, v * 8.0, 8, 3, 43) * 0.35;
            let c1 = cellular(u * 24.0 + wx * 4.0, v * 24.0 + wy * 4.0, 24, 57);
            let c2 = cellular(u * 56.0 + wy * 6.0, v * 56.0 + wx * 6.0, 56, 61);
            let web = (1.0 - (c1 / 0.4).min(1.0)).powf(1.2) * 0.7 + (1.0 - (c2 / 0.45).min(1.0)).powf(1.5) * 0.45;
            let blot = fbm(u * 6.0, v * 6.0, 6, 5, 71) * 0.5 + 0.5;
            let i = (y * n + x) * 4;
            base[i] = (r.clamp(0.0, 1.0) * 255.0) as u8;
            base[i + 1] = (g.clamp(0.0, 1.0) * 255.0) as u8;
            base[i + 2] = (web.clamp(0.0, 1.0) * 255.0) as u8;
            base[i + 3] = (blot.clamp(0.0, 1.0) * 255.0) as u8;
        }
    }
    // stretch R and A contrast to the full range (fbm clusters around 0.5)
    for ch in [0usize, 1, 3] {
        let (mut lo, mut hi) = (255u8, 0u8);
        for p in base.chunks_exact(4) {
            lo = lo.min(p[ch]);
            hi = hi.max(p[ch]);
        }
        let span = (hi - lo).max(1) as f32;
        for p in base.chunks_exact_mut(4) {
            p[ch] = ((p[ch] - lo) as f32 / span * 255.0) as u8;
        }
    }
    // mip chain (box filter)
    let mut data = base.clone();
    let mut levels = 1;
    let (mut cur, mut s) = (base, n);
    while s > 1 {
        let h = s / 2;
        let mut next = vec![0u8; h * h * 4];
        for y in 0..h {
            for x in 0..h {
                for c in 0..4 {
                    let at = |xx: usize, yy: usize| cur[(yy * s + xx) * 4 + c] as u32;
                    next[(y * h + x) * 4 + c] = ((at(2 * x, 2 * y) + at(2 * x + 1, 2 * y) + at(2 * x, 2 * y + 1) + at(2 * x + 1, 2 * y + 1) + 2) / 4) as u8;
                }
            }
        }
        data.extend_from_slice(&next);
        cur = next;
        s = h;
        levels += 1;
    }
    let mut img = Image::new_uninit(
        Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        TextureDimension::D2,
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::RENDER_WORLD,
    );
    img.texture_descriptor.mip_level_count = levels;
    img.data = Some(data);
    img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        label: Some("we_ocean_noise".into()),
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        anisotropy_clamp: 4,
        ..default()
    });
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gerstner_no_loops_and_height() {
        for w in [OceanWaves::Calm, OceanWaves::Swell, OceanWaves::Storm] {
            let o = Ocean::new(w);
            let waves = o.waves(16);
            let sum_qka: f32 = waves.iter().map(|w| w.q * w.k * w.amplitude).sum();
            assert!(sum_qka <= 1.3, "{w:?}: Σ Q k A = {sum_qka}");
            let amp: f32 = waves.iter().map(|w| w.amplitude).sum();
            // the inverted height lands on the displaced surface
            let (x, z, t) = (12.3, -40.0, 7.5);
            let h = o.height_with(&waves, x, z, t);
            assert!((h - o.height_at(x, z, t)).abs() < 1e-5);
            assert!(h.abs() <= amp + 1e-3);
            let mut p = Vec2::new(x, z);
            for _ in 0..4 {
                let d = displace(&waves, p, t);
                p = Vec2::new(x, z) - d.xz();
            }
            let d = displace(&waves, p, t);
            assert!((p + d.xz() - Vec2::new(x, z)).length() < 0.05, "{w:?}");
            assert!((d.y - h).abs() < 1e-4);
        }
        let storm: f32 = Ocean::new(OceanWaves::Storm).waves(16).iter().map(|w| w.amplitude).sum();
        eprintln!("storm amplitude sum {storm}");
        assert!(storm > 4.0, "storm amplitude {storm}");
    }

    #[test]
    fn grid_and_noise() {
        let m = polar_grid(64, 32);
        assert_eq!(m.count_vertices(), 64 * 32 + 1);
        let img = noise_image(32);
        assert_eq!(img.texture_descriptor.mip_level_count, 6);
        let mut q = OceanQuality::default();
        assert!(q.set("ocean", "low") && q == OceanQuality::low());
        assert!(q.set("oceanwaves", "40") && q.waves == 16);
        assert!(!q.set("nope", "1"));
    }
}
