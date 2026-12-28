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
    /// Small lively water between piers and in bays: knee-high waves, a few whitecaps in a gust.
    Harbour,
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
            "harbour" | "harbor" | "3" => Self::Harbour,
            _ => return None,
        })
    }
    /// (peak wavelength m, shortest geometric wavelength m, steepness k·A of the peak wave, direction spread
    ///  rad, crest sharpening Σ Q·k·A, detail slope, foam)
    fn spectrum(self) -> (f32, f32, f32, f32, f32, f32, f32) {
        match self {
            Self::Harbour => (7.0, 0.9, 0.05, 0.9, 0.5, 0.15, 0.16),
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
    /// Small wind waves on top of the big ones, multiplier (0 = none: glassy).
    pub chop: f32,
    /// Foam amount multiplier (0 = none).
    pub foam: f32,
    /// Foam that stays on the water behind a crest, 0..1.
    pub foam_trail: f32,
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
            chop: 1.0,
            foam: 1.0,
            foam_trail: 0.8,
            spray: match waves {
                OceanWaves::Storm => 1.0,
                OceanWaves::Swell => 0.35,
                OceanWaves::Calm | OceanWaves::Harbour => 0.0,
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

    /// Sea surface height above the level at world (x, z) at time `t` (seconds of `Time`), from the same
    /// waves the vertex shader uses (all [`MAX_WAVES`]; lower quality drops only the shortest; without the small chop): float a boat,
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
    /// Patches of small waves read per pixel (≤ 3; two texture reads each).
    pub detail: u32,
    /// Earlier moments the foam behind a crest is looked up at (≤ 4).
    pub trail: u32,
    /// Lamps that glitter on the water (≤ 8, the strongest ones near the camera).
    pub lamps: u32,
    /// Flying droplets per spray cell.
    pub droplets: u32,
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
        OceanQuality { segments: 512, rings: 320, waves: 16, detail: 3, trail: 4, lamps: 8, droplets: 6, foam_texture: true, cloud_edges: true, ray_steps: 8, spray: 36 }
    }
    pub fn medium() -> Self {
        OceanQuality { segments: 384, rings: 224, waves: 12, detail: 3, trail: 3, lamps: 4, droplets: 4, foam_texture: true, cloud_edges: true, ray_steps: 5, spray: 24 }
    }
    pub fn low() -> Self {
        OceanQuality { segments: 256, rings: 144, waves: 8, detail: 2, trail: 2, lamps: 2, droplets: 0, foam_texture: true, cloud_edges: false, ray_steps: 0, spray: 0 }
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
            "oceandetail" => self.detail = n(self.detail).min(3),
            "oceantrail" => self.trail = n(self.trail).min(4),
            "oceanlamps" => self.lamps = n(self.lamps).min(MAX_LAMPS as u32),
            "droplets" => self.droplets = n(self.droplets).min(8),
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
const MAX_LAMPS: usize = 8;
const MAX_WAKES: usize = 4;
/// Largest patch of small waves (m) per metre of the shortest long wave, and its limits.
const CHOP_PATCH: (f32, f32, f32) = (9.0, 5.0, 31.0);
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
    pub chop: Vec4,
    pub wind: Vec4,
    pub extra: UVec4,
    pub lamp_pos: [Vec4; MAX_LAMPS],
    pub lamp_col: [Vec4; MAX_LAMPS],
    pub lamp_dir: [Vec4; MAX_LAMPS],
    pub wake_at: [Vec4; MAX_WAKES],
    pub wake_size: [Vec4; MAX_WAKES],
    pub waves: [Vec4; MAX_WAVES],
    pub waves_b: [Vec4; MAX_WAVES],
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
            chop: Vec4::new(0.0, 0.06, 24.0, 0.0),
            wind: Vec4::new(0.0, 1.0, 0.0, 0.0),
            extra: UVec4::ZERO,
            lamp_pos: [Vec4::ZERO; MAX_LAMPS],
            lamp_col: [Vec4::ZERO; MAX_LAMPS],
            lamp_dir: [Vec4::ZERO; MAX_LAMPS],
            wake_at: [Vec4::ZERO; MAX_WAKES],
            wake_size: [Vec4::ZERO; MAX_WAKES],
            waves: [Vec4::ZERO; MAX_WAVES],
            waves_b: [Vec4::ZERO; MAX_WAVES],
        }
    }
}

/// Which of the three draws of `ocean.wesl` a material is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum OceanKind {
    /// The sea surface (vertex Gerstner displacement + sea shading).
    #[default]
    Surface,
    /// The sky dome (same parameters as the sea so reflection and sky agree).
    Sky,
    /// Spray billboards over the crests (alpha blended).
    Spray,
}

impl From<&OceanMaterial> for OceanKind {
    fn from(m: &OceanMaterial) -> Self {
        m.kind
    }
}

/// The material of the sea surface, the sky dome and the spray: one shader, one set of parameters, the entry
/// points chosen by [`OceanKind`]. One material type instead of three: every `MaterialPlugin<M>` costs about
/// 200 KB of wasm before wasm-opt (ADR 0029).
#[derive(Asset, AsBindGroup, TypePath, Clone, Debug)]
#[bind_group_data(OceanKind)]
pub struct OceanMaterial {
    #[uniform(0)]
    pub params: OceanUniform,
    #[texture(1)]
    #[sampler(2)]
    pub noise: Handle<Image>,
    #[texture(3, dimension = "2d_array", visibility(vertex, fragment))]
    #[sampler(4, visibility(vertex, fragment))]
    pub chop: Handle<Image>,
    pub kind: OceanKind,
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
    fn alpha_mode(&self) -> AlphaMode {
        if self.kind == OceanKind::Spray { AlphaMode::Blend } else { AlphaMode::Opaque }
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
        key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        match key.bind_group_data {
            OceanKind::Surface => set_entries(descriptor, "ocean_vertex", "ocean_fragment"),
            OceanKind::Sky => set_entries(descriptor, "sky_vertex", "sky_fragment"),
            OceanKind::Spray => set_entries(descriptor, "spray_vertex", "spray_fragment"),
        }
        Ok(())
    }
}

/// The procedural textures shared by sky and sea: noise, and the loop of small waves ([`crate::chop`]).
#[derive(Resource, Clone)]
pub struct OceanNoise(pub Handle<Image>, pub Handle<Image>, f32);

impl FromWorld for OceanNoise {
    fn from_world(world: &mut World) -> Self {
        let chop = crate::chop::bake(7);
        let mut images = world.resource_mut::<Assets<Image>>();
        OceanNoise(images.add(noise_image(512)), images.add(crate::chop::image(&chop)), chop.height_per_slope)
    }
}

/// A boat on the [`Ocean`]: put it on an entity you move in x/z and turn around y. It rides the waves by itself
/// (height, pitch and roll, with the lag of a heavy body), foams around the hull and leaves a wake when it moves.
#[derive(Component, Clone, Debug, Reflect)]
#[require(Transform, Afloat)]
pub struct Floats {
    /// Hull length along local z (bow at −z) and width along x, m.
    pub length: f32,
    pub beam: f32,
    /// How deep the entity's origin sits under the surface, m (negative = above).
    pub draft: f32,
    /// Foam at the hull and behind it.
    pub wake: bool,
}

/// How a [`Floats`] boat moves right now (the engine fills it).
#[derive(Component, Clone, Debug, Default)]
pub struct Afloat(Option<Motion>);

impl Afloat {
    /// Speed over the water, m/s (what the wake shows).
    pub fn way(&self) -> f32 {
        self.0.as_ref().map_or(0.0, |s| s.way)
    }
}

#[derive(Clone, Debug)]
struct Motion {
    /// Height, pitch, roll and their speeds.
    now: Vec3,
    speed: Vec3,
    at: Vec2,
    /// Smoothed speed over the water, m/s.
    way: f32,
}

impl Floats {
    pub fn new(length: f32, beam: f32) -> Floats {
        Floats { length, beam, draft: 0.0, wake: true }
    }

    /// One step: `surface` = sea height at a world (x, z). Returns the entity's height and rotation.
    fn step(&self, state: &mut Afloat, at: Vec2, yaw: f32, dt: f32, surface: impl Fn(Vec2) -> f32) -> (f32, Quat) {
        let fwd = Vec2::new(-yaw.sin(), -yaw.cos());
        let side = Vec2::new(-fwd.y, fwd.x);
        let (l, b) = (self.length.max(0.1) * 0.4, self.beam.max(0.1) * 0.5);
        let (bow, stern, right, left) = (surface(at + fwd * l), surface(at - fwd * l), surface(at + side * b), surface(at - side * b));
        let want = Vec3::new((bow + stern + right + left) * 0.25, ((bow - stern) / (2.0 * l)).atan(), ((right - left) / (2.0 * b)).atan());
        let s = state.0.get_or_insert(Motion { now: want, speed: Vec3::ZERO, at, way: 0.0 });
        let dt = dt.clamp(0.0, 0.1);
        if dt > 0.0 {
            let way = s.at.distance(at) / dt;
            // a jump is a respawn, not a speed
            if way < 60.0 {
                s.way += (way - s.way) * (1.0 - (-2.0 * dt).exp());
            } else {
                (s.now, s.speed) = (want, Vec3::ZERO);
            }
        }
        s.at = at;
        // buoyancy as damped springs: heave of a hull that draws about a beam/4, slower roll, stiffer pitch
        let heave = (9.81 / (self.beam.max(0.4) * 0.25)).sqrt().min(5.0);
        let (w, zeta) = (Vec3::new(heave, heave * 1.2, heave * 0.75), Vec3::new(0.55, 0.6, 0.28));
        // half the step at a time: stable at 10 frames a second
        for _ in 0..4 {
            let h = dt * 0.25;
            s.speed += ((want - s.now) * w * w - s.speed * 2.0 * zeta * w) * h;
            s.now += s.speed * h;
        }
        (s.now.x - self.draft, Quat::from_rotation_y(yaw) * Quat::from_rotation_x(s.now.y) * Quat::from_rotation_z(s.now.z))
    }
}

/// Yaw of a boat whose rotation also carries pitch and roll.
fn yaw_of(r: Quat) -> f32 {
    let f = r * Vec3::NEG_Z;
    f32::atan2(-f.x, -f.z)
}

fn float_boats(time: Res<Time>, oceans: Query<(&Ocean, &GlobalTransform)>, mut boats: Query<(&Floats, &mut Afloat, &mut Transform)>) {
    let Some((ocean, level)) = oceans.iter().next() else { return };
    if boats.is_empty() {
        return;
    }
    let (waves, level, t) = (ocean.waves(MAX_WAVES), level.translation().y, time.elapsed_secs());
    for (f, mut state, mut tr) in &mut boats {
        let yaw = yaw_of(tr.rotation);
        let (y, rot) = f.step(&mut state, tr.translation.xz(), yaw, time.delta_secs(), |p| ocean.height_with(&waves, p.x, p.y, t));
        tr.translation.y = level + y;
        tr.rotation = rot;
    }
}

/// Live numbers for reports (`scene.ocean`).
#[derive(Resource, Clone, Debug, Default)]
pub struct OceanStats {
    pub vertices: u32,
    pub triangles: u32,
    pub waves: u32,
    pub detail: u32,
    pub lamps: u32,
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
        app.add_plugins(MaterialPlugin::<OceanMaterial>::default())
            .init_resource::<OceanQuality>()
            .init_resource::<OceanStats>()
            .register_type::<Ocean>()
            .register_type::<Sky>()
            .register_type::<Floats>()
            .add_systems(PostUpdate, (float_boats, build_ocean, build_sky, update_params).chain().before(bevy::transform::TransformSystems::Propagate));
    }
}

#[allow(clippy::too_many_arguments)]
fn build_ocean(
    mut commands: Commands,
    q: Res<OceanQuality>,
    oceans: Query<(Entity, Option<&OceanBuilt>), With<Ocean>>,
    noise: Option<Res<OceanNoise>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut mats: ResMut<Assets<OceanMaterial>>,
    sprays: Query<(Entity, &ChildOf), With<OceanSpray>>,
    mut stats: ResMut<OceanStats>,
) {
    // baked when the first sea or sky appears: a game without them pays nothing
    let Some(noise) = noise else {
        if !oceans.is_empty() {
            commands.init_resource::<OceanNoise>();
        }
        return;
    };
    for (e, built) in &oceans {
        if built.is_some_and(|b| b.quality == *q) {
            continue;
        }
        let mesh = polar_grid(q.segments, q.rings);
        stats.vertices = (q.segments * q.rings + 1) as u32;
        stats.triangles = q.segments * (2 * q.rings - 1);
        stats.quality = q.name().into();
        let mat = mats.add(OceanMaterial { params: OceanUniform::default(), noise: noise.0.clone(), chop: noise.1.clone(), kind: OceanKind::Surface });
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
                commands.spawn((
                Mesh3d(meshes.add(spray_quads(q.spray * q.spray * (1 + q.droplets)))),
                MeshMaterial3d(mats.add(OceanMaterial { params: OceanUniform::default(), noise: noise.0.clone(), chop: noise.1.clone(), kind: OceanKind::Spray })),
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
    mut meshes: ResMut<Assets<Mesh>>,
    mut mats: ResMut<Assets<OceanMaterial>>,
) {
    let Some(noise) = noise else {
        if !skies.is_empty() {
            commands.init_resource::<OceanNoise>();
        }
        return;
    };
    for e in &skies {
        let mat = mats.add(OceanMaterial { params: OceanUniform::default(), noise: noise.0.clone(), chop: noise.1.clone(), kind: OceanKind::Sky });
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
pub fn make_uniform(sky: &Sky, ocean: Option<(&Ocean, f32)>, light: Option<(Vec3, Color, f32)>, q: &OceanQuality, chop_height: f32) -> OceanUniform {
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
        for (i, w) in waves.iter().enumerate() {
            u.waves[i] = Vec4::new(w.dir.x, w.dir.y, w.k, w.amplitude);
            u.waves_b[i] = Vec4::new(w.omega, w.phase, w.q, 0.0);
        }
        u.counts.x = waves.len() as u32;
        let amp: f32 = waves.iter().map(|w| w.amplitude).sum();
        let (_, lmin, _, _, _, slope, foam) = o.waves.spectrum();
        let patch = (lmin * CHOP_PATCH.0).clamp(CHOP_PATCH.1, CHOP_PATCH.2);
        u.chop = Vec4::new(0.45 * slope * o.chop.max(0.0), chop_height, patch, q.detail.min(3) as f32);
        let wind = o.wind.normalize_or(Vec2::Y);
        u.wind = Vec4::new(wind.x, wind.y, o.foam_trail.clamp(0.0, 1.0), q.trail.min(4) as f32);
        u.deep = lin(o.deep_color).extend(sky.haze);
        u.scatter = lin(o.scatter_color).extend(o.scatter);
        u.misc = Vec4::new(level, 1.0, foam * o.foam, sky.stars);
        u.spray = Vec4::new(q.spray as f32, 7.0, o.spray, q.droplets as f32);
        let ratio = (OCEAN_RADIUS / INNER_RADIUS).powf(1.0 / (q.rings.max(2) - 1) as f32) - 1.0;
        // base slope variance: the sub-pixel capillary roughness that is never modelled
        u.light = Vec4::new(lux / PI, amp.max(0.05), ratio, 0.0025 + 0.002 * foam);
    }
    u
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn update_params(
    q: Res<OceanQuality>,
    noise: Option<Res<OceanNoise>>,
    skies: Query<&Sky>,
    oceans: Query<(&Ocean, &GlobalTransform, &MeshMaterial3d<OceanMaterial>)>,
    // the sky dome and the spray take the first ocean's parameters
    others: Query<(&MeshMaterial3d<OceanMaterial>, Has<Sky>), Without<Ocean>>,
    lights: Query<(&DirectionalLight, &GlobalTransform)>,
    points: Query<(&PointLight, &GlobalTransform, &ViewVisibility)>,
    spots: Query<(&SpotLight, &GlobalTransform, &ViewVisibility)>,
    boats: Query<(&Floats, &Afloat, &Transform)>,
    cams: Query<(&Camera, &GlobalTransform), With<Camera3d>>,
    mut mats: ResMut<Assets<OceanMaterial>>,
    mut stats: ResMut<OceanStats>,
) {
    let Some(noise) = noise else { return };
    let default_sky = Sky::default();
    let sky = skies.iter().next().unwrap_or(&default_sky);
    let light = lights.iter().next().map(|(l, g)| (g.back().as_vec3(), l.color, l.illuminance));
    let first = oceans.iter().next();
    let eye = cams.iter().find(|(c, _)| c.is_active).map_or(Vec3::ZERO, |(_, g)| g.translation());
    // colour × candela, range, spot (direction, inner, outer)
    let mut lamps: Vec<(f32, Vec3, Vec3, f32, Vec4, f32)> = vec![];
    let mut add = |at: Vec3, color: Color, lumens: f32, range: f32, dir: Vec4, outer: f32| {
        let c = lin(color) * lumens / (4.0 * PI);
        let far = (at.distance(eye) - range).max(0.0);
        if c.max_element() > 0.0 && far < 400.0 {
            lamps.push((c.max_element() / (400.0 + at.distance_squared(eye)), at, c, range, dir, outer));
        }
    };
    if first.is_some() && q.lamps > 0 {
        for (l, g, v) in &points {
            if v.get() {
                add(g.translation(), l.color, l.intensity, l.range, Vec4::ZERO, -2.0);
            }
        }
        for (l, g, v) in &spots {
            if v.get() {
                let inner = l.inner_angle.min(l.outer_angle - 0.01).cos();
                add(g.translation(), l.color, l.intensity, l.range, g.forward().as_vec3().extend(inner), l.outer_angle.cos());
            }
        }
    }
    lamps.sort_by(|a, b| b.0.total_cmp(&a.0));
    lamps.truncate(q.lamps.min(MAX_LAMPS as u32) as usize);
    let mut near: Vec<_> = boats.iter().filter(|(f, a, _)| f.wake && a.0.is_some()).collect();
    near.sort_by(|a, b| a.2.translation.distance_squared(eye).total_cmp(&b.2.translation.distance_squared(eye)));
    let full = |o: Option<(&Ocean, f32)>| {
        let mut u = make_uniform(sky, o, light, &q, noise.2);
        for (i, (_, at, c, range, dir, outer)) in lamps.iter().enumerate() {
            u.lamp_pos[i] = at.extend(1.0 / (range * range).max(1.0e-4));
            u.lamp_col[i] = (*c / u.light.x.max(1.0e-4)).extend(*outer);
            u.lamp_dir[i] = *dir;
        }
        u.extra.x = lamps.len() as u32;
        for (i, (f, a, tr)) in near.iter().take(MAX_WAKES).enumerate() {
            let yaw = yaw_of(tr.rotation);
            u.wake_at[i] = Vec4::new(tr.translation.x, tr.translation.z, -yaw.sin(), -yaw.cos());
            u.wake_size[i] = Vec4::new(f.length, f.beam, a.way(), 0.0);
            u.extra.y = i as u32 + 1;
        }
        u
    };
    if let Some((o, _, _)) = first {
        let amplitude = o.waves(MAX_WAVES).iter().take(q.waves as usize).map(|w| w.amplitude).sum();
        if (stats.detail, stats.lamps, stats.amplitude) != (q.detail, lamps.len() as u32, amplitude) {
            (stats.waves, stats.detail, stats.lamps, stats.amplitude) = (q.waves, q.detail, lamps.len() as u32, amplitude);
        }
    }
    let mut set = |m: &Handle<OceanMaterial>, u: &OceanUniform| {
        if mats.get(m).is_some_and(|mat| mat.params != *u)
            && let Some(mut mat) = mats.get_mut(m)
        {
            mat.params = *u;
        }
    };
    let u = full(first.map(|(o, g, _)| (o, g.translation().y)));
    // lamps and boats move every frame: the sky does not show them, so its buffer stays
    let still = make_uniform(sky, first.map(|(o, g, _)| (o, g.translation().y)), light, &q, noise.2);
    for (m, kind) in &others {
        set(&m.0, if kind { &still } else { &u });
    }
    for (o, g, m) in &oceans {
        set(&m.0, &full(Some((o, g.translation().y))));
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
        for w in [OceanWaves::Harbour, OceanWaves::Calm, OceanWaves::Swell, OceanWaves::Storm] {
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

    #[test]
    fn a_boat_rides_the_waves() {
        let o = Ocean::new(OceanWaves::Swell);
        let waves = o.waves(MAX_WAVES);
        for fps in [10.0f32, 60.0] {
            let (f, mut a) = (Floats::new(8.0, 3.0), Afloat::default());
            let (mut err, mut n, mut tilt) = (0.0f32, 0, 0.0f32);
            for i in 0..(fps * 40.0) as u32 {
                let t = i as f32 / fps;
                let at = Vec2::new(2.0 * t, -3.0 * t);
                let (y, r) = f.step(&mut a, at, 0.7, 1.0 / fps, |p| o.height_with(&waves, p.x, p.y, t));
                assert!((yaw_of(r) - 0.7).abs() < 0.12, "yaw kept: {}", yaw_of(r));
                err += (y - o.height_with(&waves, at.x, at.y, t)).abs();
                tilt = tilt.max((r * Vec3::Y).angle_between(Vec3::Y));
                n += 1;
            }
            let amp: f32 = waves.iter().map(|w| w.amplitude).sum();
            assert!(err / (n as f32) < amp * 0.12, "{fps} fps: mean error {} of {amp}", err / n as f32);
            assert!((0.03..0.6).contains(&tilt), "tilt {tilt}");
            assert!((a.way() - 13.0f32.sqrt()).abs() < 0.1, "way {}", a.way());
        }
        let (f, mut a) = (Floats::new(8.0, 3.0), Afloat::default());
        f.step(&mut a, Vec2::ZERO, 0.0, 0.016, |_| 0.0);
        f.step(&mut a, Vec2::new(500.0, 0.0), 0.0, 0.016, |_| 2.0);
        assert!(a.way() < 1.0, "a respawn is not a speed");
    }

    /// WE-0003: the sea shader parses and validates with no extra capabilities (its Bevy imports stubbed), the
    /// uniform has the size the Rust side writes; WE-0002: no texture bound to a `let`.
    #[test]
    fn shader_validates() {
        let src = include_str!("ocean.wesl");
        let mut out = String::from(
            "struct View { clip_from_view: mat4x4<f32>, world_from_view: mat4x4<f32>, world_position: vec3<f32>, exposure: f32, viewport: vec4<f32> }\n\
             struct Globals { time: f32 }\n\
             @group(0) @binding(0) var<uniform> view: View;\n@group(0) @binding(1) var<uniform> globals: Globals;\n\
             fn position_world_to_clip(p: vec3<f32>) -> vec4<f32> { return view.clip_from_view * vec4(p, 1.0); }\n",
        );
        let mut skip = false;
        for l in src.lines() {
            let t = l.trim_start();
            if t.starts_with("import ") || t.contains(") import ") {
                continue;
            }
            // the tone mapping block needs Bevy's own shader
            if t.starts_with("@if(") {
                skip = true;
            }
            if skip {
                skip = t != "}";
                continue;
            }
            assert!(!(t.starts_with("let ") && (t.contains("= noise_texture;") || t.contains("= chop_texture;") || t.contains("_sampler;"))), "{l}");
            assert!(!t.contains("textureSample("), "implicit-derivative sample: {l}");
            out.push_str(&l.replace("constants::MATERIAL_BIND_GROUP", "1"));
            out.push('\n');
        }
        let m = naga::front::wgsl::parse_str(&out).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&out)));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
            .validate(&m)
            .unwrap_or_else(|e| panic!("{e:?}"));
        let (_, ty) = m.types.iter().find(|(_, t)| t.name.as_deref() == Some("OceanUniform")).unwrap();
        let naga::TypeInner::Struct { span, .. } = ty.inner else { panic!() };
        assert_eq!(span as u64, OceanUniform::min_size().get());
    }
}
