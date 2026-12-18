//! Weather and fire (decision 0032): rain, snow, splashes on ground and water, campfires (flames, embers,
//! smoke, a flickering shadowed light) — all drawn by **one** render pipeline whose only texture is the
//! depth buffer, because on WebKit every pipeline and every texture type a shader uses is paid in cold-load
//! seconds (decisions 0027, 0030).
//!
//! * [`Weather`] (resource): `Clear | Fog | Rain | Snow`, intensity 0..1, wind. The particles follow the
//!   camera; fog density/colour per weather comes from [`Weather::fog_look`] (the facade applies it to its
//!   `Atmosphere`).
//! * [`Fire`] (component): flames + embers + smoke at the entity, and a child `PointLight` ([`FireLight`])
//!   that flickers (intensity only: the light does not move, so cached point-light shadows stay cached).
//! * [`WeatherCamera`] (marker): the 3D cameras that draw the particles.
//! * [`WeatherQuality`] (resource): particle budget (the governor's `effects` knob in the facade).
//! * [`WeatherGround`] (resource): a 16 × 16 height grid around the camera with a water mask, so splashes land
//!   on the terrain and ripples on lakes without reading any texture.
//!
//! Particles are stateless (position = f(index, time), see `weather.wgsl` for the sources), drawn after the
//! volumetric fog composite into the camera's main texture, lit per vertex by ambient + sun/moon + the four
//! lights that matter most at the camera, fogged per vertex with the camera's `DistanceFog` and [`NightFog`].

use crate::fog::NightFog;
use bevy::camera::Camera3dDepthTextureUsage;
use bevy::core_pipeline::schedule::{Core3d, Core3dSystems};
use bevy::light::VolumetricLight;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::camera::{ExtractedCamera, TemporalJitter};
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery};
use bevy::render::sync_world::RenderEntity;
use bevy::render::view::{ExtractedView, Msaa, ViewDepthStencilTexture, ViewTarget};
use bevy::render::{Extract, ExtractSchedule, Render, RenderApp, RenderSystems};

const WEATHER_WGSL: &str = include_str!("weather.wgsl");

/// The shader text for a single-sampled or multisampled depth buffer (`#ifdef MULTISAMPLED` blocks resolved).
pub fn weather_wgsl(multisampled: bool) -> String {
    let mut out = String::with_capacity(WEATHER_WGSL.len());
    // None = outside a block; Some(true) = inside the branch that is kept
    let mut keep: Option<bool> = None;
    for line in WEATHER_WGSL.lines() {
        match line.trim() {
            "#ifdef MULTISAMPLED" => keep = Some(multisampled),
            "#else" => keep = keep.map(|k| !k),
            "#endif" => keep = None,
            _ => {
                if keep != Some(false) {
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
    }
    out
}

/// What falls from the sky.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Reflect)]
pub enum WeatherKind {
    #[default]
    Clear,
    /// No particles: thicker, brighter fog.
    Fog,
    Rain,
    Snow,
}

impl WeatherKind {
    pub fn as_str(self) -> &'static str {
        match self {
            WeatherKind::Clear => "clear",
            WeatherKind::Fog => "fog",
            WeatherKind::Rain => "rain",
            WeatherKind::Snow => "snow",
        }
    }
    pub fn parse(s: &str) -> Option<WeatherKind> {
        Some(match s {
            "clear" | "none" | "0" => WeatherKind::Clear,
            "fog" => WeatherKind::Fog,
            "rain" => WeatherKind::Rain,
            "snow" => WeatherKind::Snow,
            _ => return None,
        })
    }
}

/// The weather around the player (resource; change it any time, e.g. `*weather = Weather::rain(0.7)`).
#[derive(Resource, Clone, Copy, Debug, PartialEq, Reflect)]
pub struct Weather {
    pub kind: WeatherKind,
    /// 0..1: drizzle → downpour, a few flakes → heavy snowfall, haze → thick fog.
    pub intensity: f32,
    /// Wind over the ground (x, z), m/s: slants the rain, carries snow and smoke, leans flames.
    pub wind: Vec2,
}

impl Default for Weather {
    fn default() -> Self {
        Weather::clear()
    }
}

/// How a [`Weather`] changes the fog (multipliers on the game's own fog settings).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FogLook {
    /// × distance fog density.
    pub distance: f32,
    /// × volumetric fog density.
    pub volumetric: f32,
    /// Fog colour: `colour × brighten`, then mixed toward grey (its own luminance) by `grey`.
    pub brighten: f32,
    pub grey: f32,
}

impl Weather {
    pub fn clear() -> Weather {
        Weather { kind: WeatherKind::Clear, intensity: 0.0, wind: Vec2::ZERO }
    }
    pub fn fog(intensity: f32) -> Weather {
        Weather { kind: WeatherKind::Fog, intensity, wind: Vec2::ZERO }
    }
    pub fn rain(intensity: f32) -> Weather {
        Weather { kind: WeatherKind::Rain, intensity, wind: Vec2::new(1.5, 0.5) }
    }
    pub fn snow(intensity: f32) -> Weather {
        Weather { kind: WeatherKind::Snow, intensity, wind: Vec2::new(0.6, 0.2) }
    }
    /// The same weather with this wind (x, z in m/s).
    pub fn with_wind(mut self, x: f32, z: f32) -> Weather {
        self.wind = Vec2::new(x, z);
        self
    }

    /// Fog per weather: rain greys the air and thickens it a little, snow brightens it (flakes scatter
    /// light) and shortens the view, fog does both strongly. `Clear` leaves the fog as the game set it.
    pub fn fog_look(&self) -> FogLook {
        let i = self.intensity.clamp(0.0, 1.0);
        match self.kind {
            WeatherKind::Clear => FogLook { distance: 1.0, volumetric: 1.0, brighten: 1.0, grey: 0.0 },
            WeatherKind::Fog => FogLook { distance: 1.0 + 5.0 * i, volumetric: 1.0 + 3.0 * i, brighten: 1.0 + 1.5 * i, grey: 0.5 * i },
            WeatherKind::Rain => FogLook { distance: 1.0 + 1.5 * i, volumetric: 1.0 + 1.0 * i, brighten: 1.0 + 0.3 * i, grey: 0.6 * i },
            WeatherKind::Snow => FogLook { distance: 1.0 + 2.5 * i, volumetric: 1.0 + 1.5 * i, brighten: 1.0 + 2.0 * i, grey: 0.7 * i },
        }
    }
}

/// A fire: flames, embers and smoke at the entity's position (its base on the ground), plus a flickering
/// point light. `commands.spawn((Fire::campfire(), Transform::from_xyz(x, ground, z)))`.
#[derive(Component, Clone, Debug, PartialEq, Reflect)]
#[require(Transform, Visibility)]
pub struct Fire {
    /// Radius of the burning base, m.
    pub size: f32,
    /// Flame height, m.
    pub height: f32,
    /// Brightness of the flames, the embers and the light (1 = a camp fire at night; 0 = out: only smoke).
    pub intensity: f32,
    /// Flame tint (white = the natural red → yellow ramp).
    pub tint: Color,
    /// Colour of the light.
    pub color: Color,
    /// Power of the light in lumens at `intensity` 1 (Bevy `PointLight::intensity`); 0 = flames only.
    pub light: f32,
    pub light_range: f32,
    /// The light casts shadows (the device profile decides how many point lights really do).
    pub shadows: bool,
    /// Flicker depth of the light, 0..1.
    pub flicker: f32,
    /// Smoke amount, 0..1.
    pub smoke: f32,
    /// Flying sparks, 0..1.
    pub embers: f32,
}

impl Fire {
    /// A camp fire: 0.7 m across, flames about a metre high, warm light for ~15 m with shadows.
    pub fn campfire() -> Fire {
        Fire {
            size: 0.35,
            height: 1.1,
            intensity: 1.0,
            tint: Color::WHITE,
            color: Color::srgb(1.0, 0.58, 0.24),
            light: 400_000.0,
            light_range: 18.0,
            shadows: true,
            flicker: 0.35,
            smoke: 0.6,
            embers: 0.7,
        }
    }
    /// A torch or a brazier flame: small, little smoke, no shadow.
    pub fn torch() -> Fire {
        Fire { size: 0.08, height: 0.3, light: 60_000.0, light_range: 9.0, shadows: false, smoke: 0.15, embers: 0.25, ..Fire::campfire() }
    }
    /// A fire `scale` times the camp fire (2.0 = a bonfire).
    pub fn scaled(scale: f32) -> Fire {
        let c = Fire::campfire();
        let s = scale.max(0.05);
        Fire { size: c.size * s, height: c.height * s, light: c.light * s * s, light_range: c.light_range * s.sqrt(), ..c }
    }
}

impl Default for Fire {
    fn default() -> Self {
        Fire::campfire()
    }
}

/// The point light of a [`Fire`] (its child entity).
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct FireLight;

/// 3D cameras that draw weather and fire particles.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct WeatherCamera;

/// Particle budget.
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct WeatherQuality {
    /// Scale of every particle count (1 = full, 0 = nothing is drawn; fire lights stay).
    pub particles: f32,
    /// Fires drawn (nearest the camera first).
    pub max_fires: u32,
    /// Splashes and ripples under rain.
    pub splashes: bool,
    /// Cameras that resolve temporally (`TemporalJitter` on the camera: TAA upscaling) get a reactive mask:
    /// the pass clears the alpha of the camera's main texture where particles are, and the resolve takes the
    /// current frame there (`we_quality::upscale::UpscaleSettings::reactive`). Without it a streak or a flake
    /// that lives one frame in a pixel is averaged to ~1/8 of its brightness.
    pub temporal: bool,
}

impl WeatherQuality {
    pub fn high() -> Self {
        WeatherQuality { particles: 1.0, max_fires: 8, splashes: true, temporal: false }
    }
    pub fn medium() -> Self {
        WeatherQuality { particles: 0.5, max_fires: 4, splashes: true, temporal: false }
    }
    pub fn low() -> Self {
        WeatherQuality { particles: 0.25, max_fires: 2, splashes: false, temporal: false }
    }
    pub fn off() -> Self {
        WeatherQuality { particles: 0.0, max_fires: 0, splashes: false, temporal: false }
    }
}

impl Default for WeatherQuality {
    fn default() -> Self {
        WeatherQuality::high()
    }
}

/// Side of the ground grid (nodes).
pub const GROUND_N: usize = 16;

/// Ground heights around the camera for splashes: `heights[z * 16 + x]` at `min + (x, z) * cell`, and one bit
/// per cell (`water[cell / 32] >> (cell % 32)`, cell = z * 16 + x) where the surface is water (then the height
/// is the water level). Written by the game/facade when the camera moves to another cell; `valid: false` = no
/// splashes.
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct WeatherGround {
    pub min: Vec2,
    pub cell: f32,
    pub heights: [f32; GROUND_N * GROUND_N],
    pub water: [u32; 8],
    pub valid: bool,
}

impl Default for WeatherGround {
    fn default() -> Self {
        WeatherGround { min: Vec2::ZERO, cell: 2.0, heights: [0.0; GROUND_N * GROUND_N], water: [0; 8], valid: false }
    }
}

impl WeatherGround {
    /// Grid origin for a camera at `xz`: snapped to cells, the camera in the middle.
    pub fn origin_for(xz: Vec2, cell: f32) -> Vec2 {
        (xz / cell).floor() * cell - Vec2::splat(cell * (GROUND_N as f32 - 1.0) * 0.5).floor()
    }
    /// Fills the grid from a height function and a "water level here?" function.
    pub fn build(xz: Vec2, cell: f32, ground: impl Fn(f32, f32) -> f32, water: impl Fn(f32, f32) -> Option<f32>) -> WeatherGround {
        let min = Self::origin_for(xz, cell);
        let mut g = WeatherGround { min, cell, heights: [0.0; GROUND_N * GROUND_N], water: [0; 8], valid: true };
        for z in 0..GROUND_N {
            for x in 0..GROUND_N {
                let (wx, wz) = (min.x + x as f32 * cell, min.y + z as f32 * cell);
                let h = ground(wx, wz);
                let i = z * GROUND_N + x;
                g.heights[i] = match water(wx, wz) {
                    Some(level) if level > h => level,
                    _ => h,
                };
                // the cell's flag: water at its centre
                if x + 1 < GROUND_N && z + 1 < GROUND_N {
                    let (cx, cz) = (wx + cell * 0.5, wz + cell * 0.5);
                    if water(cx, cz).is_some_and(|l| l > ground(cx, cz)) {
                        g.water[i / 32] |= 1 << (i % 32);
                    }
                }
            }
        }
        g
    }
}

/// What was drawn last frame (for reports).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct WeatherStats {
    /// Particles (quads) submitted per camera.
    pub particles: u32,
    /// Draw calls per camera.
    pub draws: u32,
    pub fires: u32,
    pub fires_drawn: u32,
}

// ------------------------------------------------------------------------------------------- GPU layout

const KIND_RAIN: f32 = 0.0;
const KIND_SNOW: f32 = 1.0;
const KIND_SPLASH: f32 = 2.0;
const KIND_FLAME: f32 = 3.0;
const KIND_EMBER: f32 = 4.0;
const KIND_SMOKE: f32 = 5.0;

/// Luminance of the flame core in cd/m² at `Fire::intensity` 1 (× the camera's exposure in the shader).
const FLAME_NITS: f32 = 5500.0;
const EMBER_NITS: f32 = 30000.0;

#[derive(Clone, Copy, ShaderType, Default, Debug, PartialEq)]
struct EmitterGpu {
    origin: Vec4,
    p0: Vec4,
    p1: Vec4,
    p2: Vec4,
    color: Vec4,
}

#[derive(Clone, Copy, ShaderType, Default)]
struct LightGpu {
    pos_range: Vec4,
    color: Vec4,
    dir_cone: Vec4,
}

#[derive(Clone, ShaderType)]
struct ViewGpu {
    clip_from_world: Mat4,
    cam_pos: Vec4,
    right: Vec4,
    up: Vec4,
    screen: Vec4,
    ambient: Vec4,
    sun_dir: Vec4,
    sun_color: Vec4,
    fog_color: Vec4,
    fog_vol: Vec4,
    grid: Vec4,
    water: [UVec4; 2],
    lights: [LightGpu; 4],
    heights: [Vec4; 64],
}

/// A light in photometric units (before exposure).
#[derive(Clone, Copy, Default, Debug)]
struct LightCpu {
    pos: Vec3,
    range: f32,
    /// Linear colour × luminous intensity (cd).
    color: Vec3,
    dir: Vec3,
    cos_inner: f32,
    /// -2 = point light.
    cos_outer: f32,
}

/// Everything the render world needs this frame (built in the main world, extracted by clone).
#[derive(Resource, Clone, Default)]
struct WeatherFrame {
    /// (emitter, vertices)
    emitters: Vec<(EmitterGpu, u32)>,
    lights: [LightCpu; 4],
    sun_dir: Vec3,
    /// Linear colour × illuminance (lux).
    sun: Vec3,
    /// Linear colour × luminance (cd/m²).
    ambient: Vec3,
    time: f32,
    /// `WeatherQuality::temporal`.
    temporal: bool,
    ground: WeatherGround,
}

/// Particle counts of the weather emitters: (rain streaks, snowflakes, splashes).
fn weather_counts(w: &Weather, q: &WeatherQuality) -> (u32, u32, u32) {
    let i = w.intensity.clamp(0.0, 1.0);
    let s = q.particles.clamp(0.0, 4.0);
    let n = |full: f32| (full * s * i).round() as u32;
    match w.kind {
        WeatherKind::Rain => (n(9000.0), 0, if q.splashes { n(700.0) } else { 0 }),
        WeatherKind::Snow => (0, n(10000.0), 0),
        _ => (0, 0, 0),
    }
}

/// Particle counts of one fire: (flame tongues, embers, smoke puffs).
fn fire_counts(f: &Fire, q: &WeatherQuality) -> (u32, u32, u32) {
    let s = q.particles.clamp(0.0, 4.0);
    if s <= 0.0 {
        return (0, 0, 0);
    }
    let flames = (6.0 + 10.0 * s).round() as u32;
    let embers = if f.embers > 0.0 { (48.0 * s).round().max(8.0) as u32 } else { 0 };
    let smoke = if f.smoke > 0.0 { (36.0 * s * f.smoke.clamp(0.0, 1.0).sqrt()).round().max(6.0) as u32 } else { 0 };
    (flames, embers, smoke)
}

fn linear(c: Color) -> Vec3 {
    let l = c.to_linear();
    Vec3::new(l.red, l.green, l.blue)
}

fn flicker(t: f32, seed: f32, depth: f32) -> f32 {
    let n = 0.45 * (t * 9.7 + seed).sin() + 0.3 * (t * 17.3 + seed * 2.1).sin() + 0.25 * (t * 31.1 + seed * 0.7).sin();
    (1.0 + depth.clamp(0.0, 1.0) * 0.6 * n).max(0.05)
}

/// Spawns each fire's light and makes it flicker.
fn fire_lights(
    mut commands: Commands,
    time: Res<Time>,
    new: Query<(Entity, &Fire), Added<Fire>>,
    fires: Query<&Fire>,
    mut lights: Query<(Entity, &ChildOf, &mut PointLight, &mut Transform), With<FireLight>>,
) {
    for (e, f) in &new {
        commands.spawn((
            PointLight { color: f.color, intensity: f.light * f.intensity.max(0.0), range: f.light_range, radius: f.size * 0.5, shadow_maps_enabled: f.shadows, ..default() },
            Transform::from_xyz(0.0, f.height * 0.4, 0.0),
            // the fog march scatters lights flagged volumetric: the fire glows in the fog
            VolumetricLight,
            FireLight,
            ChildOf(e),
        ));
    }
    let t = time.elapsed_secs_wrapped();
    for (e, parent, mut light, mut tf) in &mut lights {
        let Ok(f) = fires.get(parent.parent()) else {
            commands.entity(e).despawn();
            continue;
        };
        let want = f.light * f.intensity.max(0.0) * flicker(t, e.index_u32() as f32 * 1.37, f.flicker);
        if light.intensity != want {
            light.intensity = want;
        }
        if light.color != f.color || light.range != f.light_range || light.shadow_maps_enabled != f.shadows {
            light.color = f.color;
            light.range = f.light_range;
            light.shadow_maps_enabled = f.shadows;
        }
        let y = f.height * 0.4;
        if tf.translation.y != y {
            tf.translation.y = y;
        }
    }
}

/// The particle pass reads the depth buffer in its shader.
fn depth_readable(mut cams: Query<&mut Camera3d, With<WeatherCamera>>) {
    for mut cam3d in &mut cams {
        let usage = TextureUsages::from_bits_retain(cam3d.depth_texture_usages.0);
        if !usage.contains(TextureUsages::TEXTURE_BINDING) {
            cam3d.depth_texture_usages = Camera3dDepthTextureUsage::from(usage | TextureUsages::TEXTURE_BINDING);
        }
    }
}

/// Main world: emitters and lights for this frame.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn build_frame(
    time: Res<Time>,
    weather: Res<Weather>,
    quality: Res<WeatherQuality>,
    ground: Res<WeatherGround>,
    ambient: Option<Res<GlobalAmbientLight>>,
    cams: Query<(&GlobalTransform, &Camera), With<WeatherCamera>>,
    fires: Query<(Entity, &Fire, &GlobalTransform, &InheritedVisibility)>,
    points: Query<(&PointLight, &GlobalTransform, &InheritedVisibility)>,
    spots: Query<(&SpotLight, &GlobalTransform, &InheritedVisibility)>,
    suns: Query<(&DirectionalLight, &GlobalTransform, &InheritedVisibility)>,
    mut frame: ResMut<WeatherFrame>,
    mut stats: ResMut<WeatherStats>,
) {
    let frame = frame.bypass_change_detection();
    frame.emitters.clear();
    let mut st = WeatherStats { fires: fires.iter().len() as u32, ..default() };
    let Some(cam) = cams.iter().find(|(_, c)| c.is_active).map(|(gt, _)| gt.translation()) else {
        if *stats != st {
            *stats = st;
        }
        return;
    };
    frame.time = time.elapsed_secs_wrapped();
    frame.temporal = quality.temporal;
    let wind = weather.wind;

    // fires, nearest first
    let mut near: Vec<(f32, Entity, &Fire, Vec3)> =
        fires.iter().filter(|(.., vis)| vis.get()).map(|(e, f, gt, _)| (gt.translation().distance_squared(cam), e, f, gt.translation())).collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, e, f, at) in near.into_iter().take(quality.max_fires as usize) {
        let (flames, embers, smoke) = fire_counts(f, &quality);
        if flames == 0 {
            continue;
        }
        st.fires_drawn += 1;
        let seed = (e.index_u32() % 4096) as f32 * 64.0;
        let tint = linear(f.tint);
        if smoke > 0 {
            frame.emitters.push((
                EmitterGpu {
                    origin: (at + Vec3::Y * f.height * 0.8).extend(KIND_SMOKE),
                    // start radius, rise scale, 0, growth
                    p0: Vec4::new(f.size * 0.8, f.height, 0.0, 2.4),
                    p1: Vec4::new(wind.x, wind.y, 0.0, 0.0),
                    p2: Vec4::new(seed, 0.0, 0.0, 0.0),
                    color: Vec4::new(0.3, 0.3, 0.32, 0.15 * f.smoke.clamp(0.0, 1.0).sqrt()),
                },
                smoke * 6,
            ));
        }
        // `intensity` 0 = the fire is out: smoke only
        let burning = f.intensity > 0.0;
        if burning {
            frame.emitters.push((
                EmitterGpu {
                    origin: at.extend(KIND_FLAME),
                    p0: Vec4::new(f.size, f.height, FLAME_NITS * f.intensity, flames as f32),
                    p1: Vec4::new(wind.x, wind.y, 1.0, 0.0),
                    p2: Vec4::new(seed + 1000.0, 0.0, 0.0, 0.0),
                    color: tint.extend(0.0),
                },
                flames * 6,
            ));
        }
        if embers > 0 && burning {
            frame.emitters.push((
                EmitterGpu {
                    origin: at.extend(KIND_EMBER),
                    // base radius, flame height, luminance, size
                    p0: Vec4::new(f.size, f.height, EMBER_NITS * f.intensity, 0.008 + 0.012 * f.size),
                    // .., share of the sparks alive
                    p1: Vec4::new(wind.x, wind.y, 0.0, f.embers.clamp(0.0, 1.0)),
                    p2: Vec4::new(seed + 2000.0, 0.0, 0.0, 0.0),
                    color: tint.extend(0.0),
                },
                embers * 6,
            ));
        }
    }

    // rain / snow around the camera
    let (rain, snow, splash) = weather_counts(&weather, &quality);
    let i = weather.intensity.clamp(0.0, 1.0);
    if splash > 0 && ground.valid {
        frame.emitters.push((
            EmitterGpu {
                origin: Vec4::new(0.0, 0.0, 0.0, KIND_SPLASH),
                // radius, lifetime, ring size on ground, ring size on water
                p0: Vec4::new(9.0, 0.45, 0.07, 0.2),
                p1: Vec4::ZERO,
                p2: Vec4::new(500_000.0, 0.0, 1.6, 0.0),
                color: Vec4::new(0.8, 0.85, 0.9, 0.9),
            },
            splash * 6,
        ));
    }
    if rain > 0 {
        // heavier rain falls faster in longer streaks
        frame.emitters.push((
            EmitterGpu {
                origin: Vec4::new(0.0, 0.0, 0.0, KIND_RAIN),
                // box radius, box height, fall speed, streak length
                p0: Vec4::new(11.0, 9.0, 7.5 + 2.5 * i, 0.35 + 0.3 * i),
                // wind, width, 0
                p1: Vec4::new(wind.x, wind.y, 0.006, 0.0),
                // seed, minimum width px, brightness
                p2: Vec4::new(100_000.0, 1.1, 1.5, 0.0),
                color: Vec4::new(0.75, 0.82, 0.9, 0.55),
            },
            rain * 6,
        ));
    }
    if snow > 0 {
        frame.emitters.push((
            EmitterGpu {
                origin: Vec4::new(0.0, 0.0, 0.0, KIND_SNOW),
                // box radius, box height, fall speed, flake radius
                p0: Vec4::new(9.0, 7.0, 1.1, 0.011),
                // wind, wobble amplitude
                p1: Vec4::new(wind.x, wind.y, 0.12, 0.0),
                // seed, minimum radius px, brightness
                p2: Vec4::new(300_000.0, 0.9, 2.2, 0.0),
                color: Vec4::new(0.95, 0.97, 1.0, 0.9),
            },
            snow * 6,
        ));
    }
    st.draws = frame.emitters.len() as u32;
    st.particles = frame.emitters.iter().map(|(_, v)| v / 6).sum();
    if *stats != st {
        *stats = st;
    }
    if frame.emitters.is_empty() {
        return;
    }

    // the lights that matter most at the camera
    let mut all: Vec<(f32, LightCpu)> = Vec::new();
    let score = |pos: Vec3, range: f32, cd: f32| {
        let d = pos.distance(cam);
        cd / (d * d + 4.0) * if d < range + 11.0 { 1.0 } else { 0.0 }
    };
    for (l, gt, vis) in &points {
        if !vis.get() || l.intensity <= 0.0 {
            continue;
        }
        let cd = l.intensity / (4.0 * std::f32::consts::PI);
        let s = score(gt.translation(), l.range, cd);
        if s > 0.0 {
            all.push((s, LightCpu { pos: gt.translation(), range: l.range, color: linear(l.color) * cd, dir: Vec3::NEG_Y, cos_inner: 1.0, cos_outer: -2.0 }));
        }
    }
    for (l, gt, vis) in &spots {
        if !vis.get() || l.intensity <= 0.0 {
            continue;
        }
        let cd = l.intensity / (4.0 * std::f32::consts::PI);
        let s = score(gt.translation(), l.range, cd);
        if s > 0.0 {
            all.push((
                s,
                LightCpu {
                    pos: gt.translation(),
                    range: l.range,
                    color: linear(l.color) * cd,
                    dir: gt.forward().as_vec3(),
                    cos_inner: l.inner_angle.cos(),
                    cos_outer: l.outer_angle.cos().min(l.inner_angle.cos() - 1e-3),
                },
            ));
        }
    }
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    frame.lights = [LightCpu::default(); 4];
    for (slot, (_, l)) in frame.lights.iter_mut().zip(all) {
        *slot = l;
    }
    match suns.iter().find(|(l, _, vis)| vis.get() && l.illuminance > 0.0) {
        Some((l, gt, _)) => {
            frame.sun_dir = gt.back().as_vec3();
            frame.sun = linear(l.color) * l.illuminance;
        }
        None => {
            frame.sun_dir = Vec3::Y;
            frame.sun = Vec3::ZERO;
        }
    }
    frame.ambient = ambient.map_or(Vec3::ZERO, |a| linear(a.color) * a.brightness);
    if frame.ground != *ground {
        frame.ground = ground.clone();
    }
}

// ------------------------------------------------------------------------------------------- render world

/// Render-world view component: this camera draws the particles, with this fog.
#[derive(Component, Clone, Copy)]
struct WeatherView {
    /// rgb linear distance-fog colour, a density.
    fog_color: Vec4,
    /// extinction, base height, falloff.
    fog_vol: Vec3,
}

#[derive(Component, Clone, Copy)]
struct WeatherViewOffset {
    offset: u32,
    /// This view writes the reactive mask (temporal resolve).
    mask: bool,
}

struct Pipes {
    /// [single-sampled depth, multisampled depth]
    layouts: [BindGroupLayout; 2],
    pipeline_layouts: [PipelineLayout; 2],
    /// by (target format, multisampled depth, reactive mask)
    pipelines: HashMap<(TextureFormat, bool, bool), RenderPipeline>,
}

#[derive(Resource, Default)]
struct WeatherGpu {
    views: DynamicUniformBuffer<ViewGpu>,
    emitters: DynamicUniformBuffer<EmitterGpu>,
    /// (dynamic offset, vertices) per emitter, in draw order.
    draws: Vec<(u32, u32)>,
    pipes: Option<Pipes>,
}

fn extract_weather(
    mut commands: Commands,
    frame: Extract<Res<WeatherFrame>>,
    cams: Extract<Query<(RenderEntity, &Camera, Option<&DistanceFog>, Option<&NightFog>), With<WeatherCamera>>>,
) {
    commands.insert_resource(frame.clone());
    for (re, cam, dfog, nfog) in &cams {
        let mut ec = commands.entity(re);
        if !cam.is_active || frame.emitters.is_empty() {
            ec.remove::<(WeatherView, WeatherViewOffset)>();
            continue;
        }
        let fog_color = dfog.map_or(Vec4::ZERO, |f| {
            let density = match f.falloff {
                FogFalloff::Exponential { density } | FogFalloff::ExponentialSquared { density } => density,
                _ => 0.0,
            };
            linear(f.color).extend(density)
        });
        let fog_vol = nfog.map_or(Vec3::ZERO, |f| Vec3::new(f.density, f.base_height, f.height_falloff));
        ec.insert(WeatherView { fog_color, fog_vol });
    }
}

fn prepare_weather(
    mut commands: Commands,
    frame: Option<Res<WeatherFrame>>,
    views: Query<(Entity, &ExtractedView, &WeatherView, Option<&TemporalJitter>, Option<&ExtractedCamera>)>,
    mut gpu: ResMut<WeatherGpu>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
) {
    let gpu = &mut *gpu;
    gpu.draws.clear();
    let Some(frame) = frame else { return };
    if frame.emitters.is_empty() || views.is_empty() {
        return;
    }
    {
        let Some(mut writer) = gpu.emitters.get_writer(frame.emitters.len(), &device, &queue) else { return };
        for (e, verts) in &frame.emitters {
            gpu.draws.push((writer.write(e), *verts));
        }
    }
    let Some(mut writer) = gpu.views.get_writer(views.iter().len(), &device, &queue) else {
        gpu.draws.clear();
        return;
    };
    let g = &frame.ground;
    let mut heights = [Vec4::ZERO; 64];
    for (i, h) in g.heights.iter().enumerate() {
        heights[i / 4][i % 4] = *h;
    }
    let water = [UVec4::new(g.water[0], g.water[1], g.water[2], g.water[3]), UVec4::new(g.water[4], g.water[5], g.water[6], g.water[7])];
    for (e, view, wv, jitter, cam) in &views {
        let size = Vec2::new(view.viewport.z.max(1) as f32, view.viewport.w.max(1) as f32);
        let mut clip_from_view = view.clip_from_view;
        if let Some(j) = jitter {
            j.jitter_projection(&mut clip_from_view, size);
        }
        let world_from_view = view.world_from_view.to_matrix();
        let exposure = cam.map_or(1.0 / 998.0, |c| c.exposure);
        let mask = frame.temporal && jitter.is_some();
        let hdr = matches!(view.target_format, TextureFormat::Rgba16Float | TextureFormat::Rg11b10Ufloat | TextureFormat::Rgba32Float);
        let k = exposure / std::f32::consts::PI;
        let mut lights = [LightGpu::default(); 4];
        for (dst, l) in lights.iter_mut().zip(frame.lights.iter()) {
            *dst = LightGpu { pos_range: l.pos.extend(l.range.max(0.001)), color: (l.color * k).extend(l.cos_inner), dir_cone: l.dir.extend(l.cos_outer) };
        }
        let u = ViewGpu {
            clip_from_world: clip_from_view * world_from_view.inverse(),
            cam_pos: world_from_view.w_axis.truncate().extend(frame.time),
            right: world_from_view.x_axis.truncate().normalize_or(Vec3::X).extend(clip_from_view.w_axis.z),
            up: world_from_view.y_axis.truncate().normalize_or(Vec3::Y).extend(size.y * 0.5 * clip_from_view.y_axis.y.abs()),
            screen: Vec4::new(size.x, size.y, if hdr { 1.0 } else { 0.0 }, if mask { 1.0 } else { 0.0 }),
            ambient: (frame.ambient * exposure).extend(exposure),
            sun_dir: frame.sun_dir.extend(0.0),
            sun_color: (frame.sun * k).extend(0.0),
            fog_color: wv.fog_color,
            fog_vol: wv.fog_vol.extend(0.0),
            grid: Vec4::new(g.min.x, g.min.y, 1.0 / g.cell.max(0.01), if g.valid { 1.0 } else { 0.0 }),
            water,
            lights,
            heights,
        };
        commands.entity(e).insert(WeatherViewOffset { offset: writer.write(&u), mask });
    }
}

fn create_pipes(device: &RenderDevice) -> Pipes {
    let layout = |ms: bool| {
        device.create_bind_group_layout(
            "we_weather_layout",
            &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::VERTEX_FRAGMENT,
                    ty: BindingType::Buffer { ty: BufferBindingType::Uniform, has_dynamic_offset: true, min_binding_size: Some(ViewGpu::min_size()) },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::VERTEX,
                    ty: BindingType::Buffer { ty: BufferBindingType::Uniform, has_dynamic_offset: true, min_binding_size: Some(EmitterGpu::min_size()) },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 2,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture { sample_type: TextureSampleType::Depth, view_dimension: TextureViewDimension::D2, multisampled: ms },
                    count: None,
                },
            ],
        )
    };
    let layouts = [layout(false), layout(true)];
    let pl = |l: &BindGroupLayout| {
        device.create_pipeline_layout(&PipelineLayoutDescriptor { label: Some("we_weather_pl"), bind_group_layouts: &[Some(&**l)], immediate_size: 0 })
    };
    let pipeline_layouts = [pl(&layouts[0]), pl(&layouts[1])];
    Pipes { layouts, pipeline_layouts, pipelines: HashMap::default() }
}

fn create_pipeline(device: &RenderDevice, layout: &PipelineLayout, format: TextureFormat, ms: bool, mask: bool) -> RenderPipeline {
    let mut blend = BlendState::PREMULTIPLIED_ALPHA_BLENDING;
    if mask {
        // reactive mask in the target's alpha: dst.a × (1 − src.a)
        blend.alpha = BlendComponent { src_factor: BlendFactor::Zero, dst_factor: BlendFactor::OneMinusSrcAlpha, operation: BlendOperation::Add };
    }
    // one module per pipeline (WebKit: a second pipeline from a module that built one costs the full compile,
    // decision 0027)
    let module = device.wgpu_device().create_shader_module(ShaderModuleDescriptor { label: Some("we_weather"), source: ShaderSource::Wgsl(weather_wgsl(ms).into()) });
    device.create_render_pipeline(&RawRenderPipelineDescriptor {
        label: Some("we_weather"),
        layout: Some(layout),
        vertex: RawVertexState { module: &module, entry_point: Some("vs"), compilation_options: default(), buffers: &[] },
        primitive: PrimitiveState { cull_mode: None, ..default() },
        depth_stencil: None,
        multisample: MultisampleState::default(),
        fragment: Some(RawFragmentState {
            module: &module,
            entry_point: Some("fs"),
            compilation_options: default(),
            // premultiplied: alpha 0 = additive (flames, embers), alpha > 0 = cover (smoke, flakes)
            targets: &[Some(ColorTargetState { format, blend: Some(blend), write_mask: ColorWrites::ALL })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// One render pass over the camera's main texture (after the fog composite, before post-processing): a draw
/// per emitter, `6 × particles` vertices each, no vertex buffers.
fn weather_pass(
    view: ViewQuery<(&ViewTarget, &ViewDepthStencilTexture, &ExtractedView, &WeatherViewOffset, &Msaa), With<WeatherView>>,
    mut gpu: ResMut<WeatherGpu>,
    mut ctx: RenderContext,
) {
    let (target, depth, ev, offset, msaa) = view.into_inner();
    let gpu = &mut *gpu;
    if gpu.draws.is_empty() {
        return;
    }
    let (Some(views), Some(emitters)) = (gpu.views.binding(), gpu.emitters.binding()) else { return };
    let Some(depth_view) = depth.attachment.depth_stencil_views().depth_only_view() else { return };
    let device = ctx.render_device().clone();
    let pipes = gpu.pipes.get_or_insert_with(|| create_pipes(&device));
    let ms = *msaa != Msaa::Off;
    let key = (ev.target_format, ms, offset.mask);
    if !pipes.pipelines.contains_key(&key) {
        let p = create_pipeline(&device, &pipes.pipeline_layouts[ms as usize], key.0, ms, key.2);
        pipes.pipelines.insert(key, p);
    }
    let bg = device.create_bind_group(
        "we_weather_bg",
        &pipes.layouts[ms as usize],
        &[
            BindGroupEntry { binding: 0, resource: views },
            BindGroupEntry { binding: 1, resource: emitters },
            BindGroupEntry { binding: 2, resource: BindingResource::TextureView(depth_view) },
        ],
    );
    let mut pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
        label: Some("we_weather"),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: target.main_texture_view(),
            depth_slice: None,
            resolve_target: None,
            ops: Operations { load: LoadOp::Load, store: StoreOp::Store },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(&pipes.pipelines[&key]);
    for (em_offset, verts) in &gpu.draws {
        pass.set_bind_group(0, Some(&*bg), &[offset.offset, *em_offset]);
        pass.draw(0..*verts, 0..1);
    }
}

/// Weather particles and fires. Add [`WeatherCamera`] to the cameras that should draw them.
pub struct WeatherPlugin;

impl Plugin for WeatherPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Weather>()
            .init_resource::<WeatherQuality>()
            .init_resource::<WeatherGround>()
            .init_resource::<WeatherStats>()
            .init_resource::<WeatherFrame>()
            .add_systems(Update, fire_lights)
            .add_systems(PostUpdate, (depth_readable, build_frame.after(bevy::transform::TransformSystems::Propagate)));
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_resource::<WeatherGpu>()
            .add_systems(ExtractSchedule, extract_weather)
            .add_systems(Render, prepare_weather.in_set(RenderSystems::PrepareResources))
            .add_systems(
                Core3d,
                weather_pass.after(Core3dSystems::MainPass).after(crate::fog::FogPass).before(Core3dSystems::EarlyPostProcess),
            );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn validate(label: &str, src: &str) -> naga::Module {
        let m = naga::front::wgsl::parse_str(src).unwrap_or_else(|e| panic!("{label}: {}", e.emit_to_string(src)));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
            .validate(&m)
            .unwrap_or_else(|e| panic!("{label}: {e:?}"));
        m
    }

    fn struct_size(m: &naga::Module, name: &str) -> u32 {
        let (_, t) = m.types.iter().find(|(_, t)| t.name.as_deref() == Some(name)).unwrap_or_else(|| panic!("struct {name}"));
        match t.inner {
            naga::TypeInner::Struct { span, .. } => span,
            _ => panic!("{name} is not a struct"),
        }
    }

    /// WE-0003: both variants parse and validate (uniformity included) with no extra capabilities; WE-0002: no
    /// texture bound to a `let`; the uniform structs have the size the Rust side writes.
    #[test]
    fn shaders_validate() {
        for ms in [false, true] {
            let src = weather_wgsl(ms);
            assert!(!src.contains("#ifdef") && !src.contains("#else") && !src.contains("#endif"));
            assert_eq!(src.contains("texture_depth_multisampled_2d"), ms);
            assert_eq!(src.matches("var depth_tex").count(), 1);
            let m = validate(if ms { "weather multisampled" } else { "weather" }, &src);
            assert_eq!(struct_size(&m, "View") as u64, ViewGpu::min_size().get());
            assert_eq!(struct_size(&m, "Emitter") as u64, EmitterGpu::min_size().get());
            for l in src.lines() {
                let t = l.trim_start();
                assert!(!(t.starts_with("let ") && t.contains("= depth_tex")), "{l}");
                assert!(!t.contains("textureSample("), "implicit-derivative sample: {l}");
            }
            // the only texture type the pipeline uses is the depth buffer (decision 0027: ~0.2 s each on A13)
            assert_eq!(src.matches("texture_").count(), 1, "one texture binding");
        }
    }

    #[test]
    fn counts_follow_intensity_and_quality() {
        let hi = WeatherQuality::high();
        let (r, s, sp) = weather_counts(&Weather::rain(1.0), &hi);
        assert!(r > 5000 && s == 0 && sp > 0);
        let (r2, _, sp2) = weather_counts(&Weather::rain(0.5), &WeatherQuality::medium());
        assert!(r2 * 3 < r && r2 * 5 > r && sp2 < sp);
        assert_eq!(weather_counts(&Weather::rain(1.0), &WeatherQuality::low()).2, 0, "no splashes at low");
        assert_eq!(weather_counts(&Weather::rain(1.0), &WeatherQuality::off()), (0, 0, 0));
        assert_eq!(weather_counts(&Weather::fog(1.0), &hi), (0, 0, 0));
        assert_eq!(weather_counts(&Weather::clear(), &hi), (0, 0, 0));
        let (r, s, _) = weather_counts(&Weather::snow(1.0), &hi);
        assert!(r == 0 && s > 3000);
        let f = Fire::campfire();
        let (a, b, c) = fire_counts(&f, &hi);
        let (a2, b2, c2) = fire_counts(&f, &WeatherQuality::low());
        assert!(a > a2 && b > b2 && c > c2 && a2 >= 6);
        assert_eq!(fire_counts(&f, &WeatherQuality::off()), (0, 0, 0));
        assert_eq!(fire_counts(&Fire { smoke: 0.0, embers: 0.0, ..f }, &hi).1, 0);
    }

    #[test]
    fn fog_thickens_with_weather() {
        assert_eq!(Weather::clear().fog_look(), FogLook { distance: 1.0, volumetric: 1.0, brighten: 1.0, grey: 0.0 });
        for w in [Weather::fog(1.0), Weather::rain(1.0), Weather::snow(1.0)] {
            let (full, half) = (w.fog_look(), Weather { intensity: 0.5, ..w }.fog_look());
            assert!(full.distance > half.distance && half.distance > 1.0, "{w:?}");
            assert!(full.volumetric > half.volumetric && half.volumetric > 1.0);
        }
        assert!(Weather::fog(1.0).fog_look().distance > Weather::rain(1.0).fog_look().distance);
        assert!(Weather::snow(1.0).fog_look().brighten > Weather::rain(1.0).fog_look().brighten);
        // out-of-range intensity is clamped
        assert_eq!(Weather::fog(7.0).fog_look(), Weather::fog(1.0).fog_look());
    }

    #[test]
    fn ground_grid_marks_water() {
        // ground slopes along x; a lake at level 1 where the ground is below it (x < 10)
        let g = WeatherGround::build(Vec2::new(3.0, 5.0), 2.0, |x, _| x * 0.1, |x, _| (x < 10.0).then_some(1.0));
        assert!(g.valid);
        assert_eq!(g.min, WeatherGround::origin_for(Vec2::new(3.9, 4.1), 2.0), "same cell, same grid");
        let at = |x: usize, z: usize| g.heights[z * GROUND_N + x];
        let wet = |x: usize, z: usize| g.water[(z * GROUND_N + x) / 32] >> ((z * GROUND_N + x) % 32) & 1 == 1;
        for x in 0..GROUND_N {
            let wx = g.min.x + x as f32 * 2.0;
            let want = if wx < 10.0 { 1.0 } else { wx * 0.1 };
            assert!((at(x, 3) - want).abs() < 1e-5, "x {wx}: {} vs {want}", at(x, 3));
            if x + 1 < GROUND_N {
                assert_eq!(wet(x, 3), wx + 1.0 < 10.0, "cell at {wx}");
            }
        }
        // the camera is inside the grid, near its middle
        let c = (Vec2::new(3.0, 5.0) - g.min) / 2.0;
        assert!(c.x > 6.0 && c.x < 9.0 && c.y > 6.0 && c.y < 9.0, "{c}");
    }

    #[test]
    fn flicker_stays_positive_and_varies() {
        let v: Vec<f32> = (0..200).map(|i| flicker(i as f32 * 0.016, 3.0, 1.0)).collect();
        let (lo, hi) = v.iter().fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(*x), b.max(*x)));
        assert!(lo > 0.0 && hi < 1.7 && hi - lo > 0.3, "{lo} {hi}");
        assert_eq!(flicker(1.0, 3.0, 0.0), 1.0);
    }
}
