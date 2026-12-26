//! Scene helpers: terrain heightfield, scattering, colliders, night atmosphere (fog + ambient), moonlight.

use crate::config::RunConfig;
use bevy::light::{CascadeShadowConfigBuilder, FogVolume, VolumetricFog, VolumetricLight};
use bevy::prelude::*;
use bevy::asset::LoadState;
use we_clusters_bevy::heightgrid::HeightGrid;
use we_clusters_bevy::{ClusterMesh, WeclAsset, WeclHeights};
use we_quality::FogQuality;
use we_light::NightFog;
use we_quality::plugin::QualityKnobs;

/// Marks the terrain `ClusterMesh`: the walkable [`Heightfield`] comes from the height grid `we-cluster` writes next
/// to it (`<stem>.wehf`; `gen --kind terrain` does it, older files: `we-cluster heightfield <terrain.wecl>`), so the
/// terrain mesh streams like any other. Without that file, from the mesh's finest LOD (downloaded whole first).
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct Terrain;

/// Ground height lookup (bilinear over a grid), built from the [`Terrain`]'s height grid when it loads.
/// Its arrival (`resource_added::<Heightfield>`) is the moment to scatter things on the ground.
#[derive(Resource, Clone, Debug)]
pub struct Heightfield {
    n: usize,
    min: Vec2,
    cell: Vec2,
    h: Vec<f32>,
}

impl Heightfield {
    /// Flat ground at `y` over `[-half, half]²`.
    pub fn flat(y: f32, half: f32) -> Heightfield {
        Heightfield { n: 2, min: Vec2::splat(-half), cell: Vec2::splat(2.0 * half), h: vec![y; 4] }
    }

    /// From world-space vertex positions (any order), averaged into an `n × n` grid (the same averaging
    /// `we-cluster` uses for the `.wehf` height grid it writes next to a terrain).
    pub fn from_points(pos: &[Vec3], n: usize) -> Heightfield {
        let pts: Vec<[f32; 3]> = pos.iter().map(|p| p.to_array()).collect();
        let g = HeightGrid::from_points(&pts, n);
        Heightfield { n: g.n, min: Vec2::from(g.min), cell: Vec2::from(g.cell), h: g.h }
    }

    /// Grid size, min corner, cell size and heights (`h[z * n + x]`) — the physics ground is built from it.
    #[cfg_attr(not(feature = "physics"), allow(dead_code))]
    pub(crate) fn grid(&self) -> (usize, Vec2, Vec2, &[f32]) {
        (self.n, self.min, self.cell, &self.h)
    }

    /// Ground height at world (x, z); clamped at the edges.
    pub fn height(&self, x: f32, z: f32) -> f32 {
        let g = ((Vec2::new(x, z) - self.min) / self.cell).clamp(Vec2::ZERO, Vec2::splat((self.n - 1) as f32 - 0.001));
        let (i, j) = (g.x as usize, g.y as usize);
        let f = g - Vec2::new(i as f32, j as f32);
        let s = |i: usize, j: usize| self.h[j.min(self.n - 1) * self.n + i.min(self.n - 1)];
        let a = s(i, j) * (1.0 - f.x) + s(i + 1, j) * f.x;
        let b = s(i, j + 1) * (1.0 - f.x) + s(i + 1, j + 1) * f.x;
        a * (1.0 - f.y) + b * f.y
    }

    /// World XZ rectangle covered: (min, max).
    pub fn bounds(&self) -> (Vec2, Vec2) {
        (self.min, self.min + self.cell * (self.n - 1) as f32)
    }

    /// `count` points on the ground inside the bounds (shrunk by `margin`), deterministic for a `seed`,
    /// at least `spacing` apart, kept only where `keep(point)` is true. Returns fewer if space runs out.
    pub fn scatter(&self, count: usize, seed: u64, margin: f32, spacing: f32, keep: impl Fn(Vec3) -> bool) -> Vec<Vec3> {
        let (lo, hi) = self.bounds();
        let (lo, hi) = (lo + Vec2::splat(margin), hi - Vec2::splat(margin));
        let mut rng = Rng::new(seed);
        let mut out: Vec<Vec3> = Vec::with_capacity(count);
        let cell = spacing.max(0.01);
        let mut grid: std::collections::HashMap<(i32, i32), Vec<usize>> = Default::default();
        let mut tries = 0;
        while out.len() < count && tries < count * 30 + 100 {
            tries += 1;
            let (x, z) = (rng.range(lo.x, hi.x), rng.range(lo.y, hi.y));
            let p = Vec3::new(x, self.height(x, z), z);
            let k = ((x / cell).floor() as i32, (z / cell).floor() as i32);
            let near = (-1..=1).flat_map(|a| (-1..=1).map(move |b| (k.0 + a, k.1 + b))).any(|c| {
                grid.get(&c).is_some_and(|v| v.iter().any(|&i| out[i].xz().distance(p.xz()) < spacing))
            });
            if near || !keep(p) {
                continue;
            }
            grid.entry(k).or_default().push(out.len());
            out.push(p);
        }
        out
    }
}

/// Small deterministic RNG (splitmix64) for placement.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed ^ 0x5DEE_CE66_D1CE_4E5B)
    }
    /// Uniform in [0, 1).
    pub fn f(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.f()
    }
}

/// Solid footprint for the walker (vertical extrusion, XZ plane). Put it on any entity with a `Transform`
/// (tree, rock, cabin); its translation, yaw and uniform scale apply.
#[derive(Component, Clone, Copy, Debug)]
pub enum Collider {
    /// Circle of this radius (trunks, rocks).
    Circle(f32),
    /// Box with these half extents in local X and Z (walls, cabins). Rotated by the entity's yaw.
    Rect(Vec2),
}

/// Where the walker may stand: the [`Heightfield`] bounds shrunk by `margin`, and no ground lower than
/// `min_ground` (a lake surface: the walker stops at the shore).
#[derive(Resource, Clone, Copy, Debug)]
pub struct WalkArea {
    pub margin: f32,
    pub min_ground: Option<f32>,
}

impl Default for WalkArea {
    fn default() -> Self {
        WalkArea { margin: 2.0, min_ground: None }
    }
}

/// Night look: background, ambient, distance fog and (governor permitting) volumetric fog that makes the
/// flashlight beam visible. Applied to the walker camera; change it any time.
#[derive(Resource, Clone, Debug)]
pub struct Atmosphere {
    pub sky: Color,
    pub ambient: Color,
    pub ambient_brightness: f32,
    pub fog_color: Color,
    /// Exponential distance fog density (0.02 = light haze, 0.06 = thick).
    pub fog_density: f32,
    /// Volumetric fog density in the volume around the player (0 = off). Quality knob `fog` scales the steps.
    pub volumetric_density: f32,
    /// How strongly lights scatter in the volumetric fog (flashlight beam, moon shafts). 1 = physical, which
    /// for a hand-held spot light washes the frame out; ~0.02 reads as a visible beam.
    pub beam: f32,
    /// Height fog: below this world height (m) the volumetric fog has full `volumetric_density`; above it the
    /// density falls off as `exp(-fog_falloff · (y - fog_height))`. `None` = uniform fog everywhere.
    /// E.g. `Some(water_level + 1.0)` with `fog_falloff: 0.35` keeps mist in hollows and over a lake.
    pub fog_height: Option<f32>,
    /// Exponential falloff above `fog_height`, 1/m (0.2 = soft, 1.0 = a sharp layer).
    pub fog_falloff: f32,
}

impl Default for Atmosphere {
    fn default() -> Self {
        Atmosphere {
            sky: Color::srgb(0.012, 0.016, 0.03),
            ambient: Color::srgb(0.45, 0.5, 0.75),
            ambient_brightness: 80.0,
            fog_color: Color::srgb(0.03, 0.04, 0.065),
            fog_density: 0.03,
            volumetric_density: 0.02,
            beam: 0.05,
            fog_height: None,
            fog_falloff: 0.3,
        }
    }
}

/// A moon: shadowed directional light with cascades (the governor tunes their count and map size) and
/// volumetric shafts. Spawn with `commands.spawn(moonlight(Vec3::new(-0.4, -1.0, -0.3), 400.0))`.
pub fn moonlight(direction: Vec3, illuminance: f32) -> impl Bundle {
    (
        DirectionalLight { illuminance, color: Color::srgb(0.62, 0.7, 1.0), shadow_maps_enabled: true, ..default() },
        Transform::default().looking_to(direction.normalize_or(Vec3::NEG_Y), Vec3::Y),
        CascadeShadowConfigBuilder { num_cascades: 3, maximum_distance: 80.0, first_cascade_far_bound: 10.0, ..default() }.build(),
        VolumetricLight,
    )
}

/// Follows the walker: the volumetric fog box.
#[derive(Component)]
pub(crate) struct FogBox;

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_heightfield(
    mut commands: Commands,
    q: Query<(&ClusterMesh, &GlobalTransform), With<Terrain>>,
    assets: Res<Assets<WeclAsset>>,
    grids: Res<Assets<WeclHeights>>,
    server: Res<AssetServer>,
    have: Option<Res<Heightfield>>,
    mut streaming: ResMut<we_clusters_bevy::ClusterStreaming>,
    mut file: Local<Option<Handle<WeclHeights>>>,
    gov: Option<Res<we_quality::plugin::QualityGovernor>>,
    mut held: Local<u32>,
) {
    if have.is_some() {
        return;
    }
    let Some((m, gt)) = q.iter().next() else { return };
    // the height grid next to the terrain (decision 0026): a few hundred KB instead of the whole terrain mesh,
    // the same in streamed and `?stream=0` runs
    if file.is_none()
        && let Some(p) = m.0.path()
        && let Some(stem) = p.path().file_stem().and_then(|s| s.to_str())
        && let Ok(hp) = p.resolve_embed_str(&format!("{stem}.wehf"))
    {
        *file = Some(server.load(hp));
    }
    if let Some(h) = file.as_ref() {
        match server.get_load_state(h.id()) {
            Some(LoadState::Failed(_)) => {}
            _ => {
                let Some(g) = grids.get(h) else { return };
                // The grid arrives long before the terrain used to (it is small), and with it the scatter. Hold it
                // until the loading-time MSAA decision (report::track_ready: one GPU measurement of the bare
                // terrain, as when the terrain was loaded whole first): changing MSAA rebuilds every pipeline, and
                // WebKit would compile the whole scene's pipelines twice (Mac Safari: scene-ready 16 s instead of
                // 9 s on walker-template, decision 0026). Capped at ~15 s of frames.
                if gov.as_ref().is_some_and(|g| g.msaa_locked().is_none()) && *held < 900 {
                    *held += 1;
                    return;
                }
                // grid nodes to world space (exact for translation / axis scale; rotated terrains are resampled)
                let pts: Vec<Vec3> = g.0.nodes().map(|p| gt.transform_point(Vec3::from(p))).collect();
                commands.insert_resource(Heightfield::from_points(&pts, g.0.n));
                return;
            }
        }
    }
    // no `.wehf` (assets made before decision 0026): the finest level, so a streamed terrain loads completely
    // first (ADR 0025)
    if !streaming.pinned.contains(&m.0.id()) {
        streaming.pin(m.0.id());
    }
    let Some(a) = assets.get(&m.0) else { return };
    if !a.is_complete() {
        return;
    }
    let pts: Vec<Vec3> = a.finest_positions().into_iter().map(|p| gt.transform_point(p)).collect();
    let n = ((pts.len() as f32).sqrt() as usize).clamp(16, 512);
    commands.insert_resource(Heightfield::from_points(&pts, n));
}

/// Atmosphere + fog quality knob → ClearColor, ambient, DistanceFog/VolumetricFog on 3D cameras, fog volume.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_atmosphere(
    mut commands: Commands,
    atm: Res<Atmosphere>,
    weather: Res<we_light::Weather>,
    knobs: Option<Res<QualityKnobs>>,
    cfg: Res<RunConfig>,
    cams: Query<Entity, (With<Camera3d>, With<crate::walker::WalkerCamera>)>,
    new_cams: Query<Entity, (With<Camera3d>, Added<crate::walker::WalkerCamera>)>,
    mut fogbox: Query<(Entity, &mut FogVolume), With<FogBox>>,
    walkers: Query<&GlobalTransform, With<crate::walker::Walker>>,
    mut boxes: Query<&mut Transform, With<FogBox>>,
) {
    if let Some(w) = walkers.iter().next()
        && let Ok(mut t) = boxes.single_mut()
    {
        t.translation = w.translation();
    }
    let knob_changed = knobs.as_ref().is_some_and(|k| k.is_changed());
    if !atm.is_changed() && !knob_changed && new_cams.is_empty() && !weather.is_changed() {
        return;
    }
    // Fog per weather (`Weather::fog_look`): the game's fog × the weather's multipliers; the sky sinks into the
    // fog as it thickens. `Clear` leaves everything as the game set it.
    let look = weather.fog_look();
    let fog_color = {
        let c = atm.fog_color.to_linear();
        let c = Vec3::new(c.red, c.green, c.blue) * look.brighten;
        let grey = Vec3::splat(c.dot(Vec3::new(0.2126, 0.7152, 0.0722)));
        let c = c.lerp(grey, look.grey);
        Color::linear_rgb(c.x, c.y, c.z)
    };
    let fog_density = atm.fog_density * look.distance;
    let volumetric_density = atm.volumetric_density * look.volumetric;
    let hidden = ((look.distance - 1.0) / 4.0).clamp(0.0, 0.92);
    let sky = if hidden > 0.0 { bevy::color::Mix::mix(&atm.sky, &fog_color, hidden) } else { atm.sky };
    commands.insert_resource(ClearColor(sky));
    commands.insert_resource(GlobalAmbientLight { color: atm.ambient, brightness: atm.ambient_brightness, ..default() });
    // TAA averages a per-frame jittered march (the static dither pattern of the fog goes away)
    let taa = knobs.as_ref().is_some_and(|k| k.upscale == we_quality::Upscale::Taa);
    let fog_q = knobs.map(|k| k.fog).unwrap_or(FogQuality::Medium);
    // snapshots: fixed, mid quality volumetrics (deterministic and comparable across devices)
    // (unless `?knobs=` pins the knobs: `we report --profile` snapshots each knob set as it runs)
    let fog_q = if cfg.deterministic() && cfg.knobs.is_none() { FogQuality::Medium } else { fog_q };
    // `?fog=off|low|medium|high` pins it (A/B of the fog cost and look)
    let fog_q = match cfg.get("fog").as_deref() {
        Some("off") => FogQuality::Off,
        Some("low") => FogQuality::Low,
        Some("medium") => FogQuality::Medium,
        Some("high") => FogQuality::High,
        _ => fog_q,
    };
    // Volumetric fog: we-light's low-res ray-march (fog shafts for spot + moon at 1/2..1/8 resolution,
    // ~0.3 ms per Mpx at 1/4×12 on Mac Chrome) by default; `?volfog=bevy` = Bevy's full-res VolumetricFog (A/B; ~20 ms
    // at 16 steps on a 3024×1654 canvas, see docs/decisions/0008-night-lighting.md).
    let bevy_vol = cfg.get("volfog").as_deref() == Some("bevy");
    let (div, steps) = we_quality::profile_report::fog_params(fog_q);
    let vol = steps > 0 && volumetric_density > 0.0;
    let bevy_steps = if bevy_vol && vol { if fog_q == FogQuality::High { 32 } else { 12 } } else { 0 };
    match (bevy_steps > 0, fogbox.single_mut()) {
        (true, Ok((_, mut fv))) => {
            fv.density_factor = volumetric_density;
            fv.light_intensity = atm.beam;
        }
        (true, Err(_)) => {
            commands.spawn((FogVolume { density_factor: volumetric_density, light_intensity: atm.beam, ..default() }, Transform::from_scale(Vec3::new(160.0, 24.0, 160.0)), FogBox));
        }
        (false, Ok((e, _))) => commands.entity(e).despawn(),
        (false, Err(_)) => {}
    }
    for e in &cams {
        let mut ec = commands.entity(e);
        // Distance fog stays on at every quality: it costs a few ALU ops per pixel, but adding/removing
        // `DistanceFog` flips `MeshPipelineKey::DISTANCE_FOG` and recompiles every mesh pipeline (a multi-second
        // frozen frame on iPhone 11 when the governor reached `fog off` mid-game). `Off` drops the volumetric part.
        ec.insert(DistanceFog { color: fog_color, falloff: FogFalloff::Exponential { density: fog_density }, ..default() });
        if fog_q == FogQuality::Off {
            ec.remove::<(VolumetricFog, NightFog)>();
            continue;
        }
        if bevy_steps > 0 {
            ec.remove::<NightFog>();
            ec.insert(VolumetricFog { step_count: bevy_steps, ambient_intensity: 0.0, ..default() });
        } else if vol {
            ec.remove::<VolumetricFog>();
            // Calibrated to look like Bevy's FogVolume with the same knobs: uniform density, in-scatter =
            // scattering(0.3) × beam; Bevy applies no phase function to local lights, ours does (≈1/4π).
            ec.insert(NightFog {
                albedo: Color::WHITE,
                density: volumetric_density,
                base_height: atm.fog_height.unwrap_or(1.0e4),
                height_falloff: if atm.fog_height.is_some() { atm.fog_falloff.max(0.0) } else { 0.0 },
                // fog and snow light the air itself (ambient in-scatter); clear nights and rain do not
                ambient: atm.ambient,
                ambient_intensity: atm.ambient_brightness * (look.brighten - 1.0).max(0.0) * 0.5,
                max_distance: 60.0,
                noise: 0.4,
                sun_scale: atm.beam * 0.3,
                local_scale: atm.beam * 0.3 * 4.0 * std::f32::consts::PI,
                div,
                steps,
                temporal_jitter: taa,
                ..default()
            });
        } else {
            ec.remove::<(VolumetricFog, NightFog)>();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heightfield_bilinear_and_scatter() {
        let mut pts = vec![];
        for j in 0..=10 {
            for i in 0..=10 {
                let (x, z) = (i as f32 * 10.0 - 50.0, j as f32 * 10.0 - 50.0);
                pts.push(Vec3::new(x, x * 0.1, z));
            }
        }
        let h = Heightfield::from_points(&pts, 11);
        assert!((h.height(5.0, 3.0) - 0.5).abs() < 1e-3);
        assert!((h.height(500.0, 0.0) - 5.0).abs() < 1e-2);
        let s = h.scatter(50, 7, 5.0, 4.0, |p| p.x > 0.0);
        assert_eq!(s.len(), 50);
        assert!(s.iter().all(|p| p.x > 0.0 && (p.y - p.x * 0.1).abs() < 1e-3));
        for (i, a) in s.iter().enumerate() {
            for b in &s[i + 1..] {
                assert!(a.xz().distance(b.xz()) >= 4.0);
            }
        }
        assert_eq!(s, h.scatter(50, 7, 5.0, 4.0, |p| p.x > 0.0));
    }
}

/// Governor knob `reflections` (or `?refl=low|medium|high`, plus the fine keys of
/// `we_light::ReflectionQuality::set`: `mirrors=`, `mirrordiv=`, `glass=`, `probesize=`, `rays=`, `spp=`) →
/// `ReflectionQuality` (mirror slots, glass refraction, probe cache budget).
pub(crate) fn apply_reflections(
    knobs: Option<Res<QualityKnobs>>,
    cfg: Res<RunConfig>,
    mut q: ResMut<we_light::ReflectionQuality>,
    wet: Query<(), With<we_light::Wet>>,
    mut last: Local<Option<we_light::ReflectionQuality>>,
) {
    use we_light::{QualityPreset, ReflectionQuality};
    let level = knobs.map(|k| k.reflections).unwrap_or(FogQuality::High);
    let level = if cfg.deterministic() && cfg.knobs.is_none() { FogQuality::Medium } else { level };
    let mut want = ReflectionQuality::preset(match level {
        FogQuality::High => QualityPreset::High,
        FogQuality::Medium => QualityPreset::Medium,
        FogQuality::Low | FogQuality::Off => QualityPreset::Low,
    });
    // A wet street without its mirror image is a dark street: it keeps one quarter-size mirror at Low
    // (iPhone 11: about 1 ms of GPU, decision 0038).
    if level != FogQuality::Off && !wet.is_empty() {
        want.mirrors = want.mirrors.max(1);
    }
    if let Some(v) = cfg.get("refl") {
        want.set("refl", &v);
    }
    for k in ["mirrors", "mirrordiv", "glass", "probesize", "rays", "spp", "probelit"] {
        if let Some(v) = cfg.get(k) {
            want.set(k, &v);
        }
    }
    if last.as_ref() != Some(&want) {
        *q = want.clone();
        *last = Some(want);
    }
}

