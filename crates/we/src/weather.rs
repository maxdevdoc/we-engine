//! Weather and fire: the [`Weather`] resource (`Clear | Fog | Rain | Snow`, intensity, wind) and the [`Fire`]
//! component (flames, embers, smoke, a flickering shadowed light). Built on `we-light`'s single particle
//! pipeline (docs/decisions/0032-weather-fire.md).
//!
//! ```ignore
//! commands.insert_resource(Weather::rain(0.7));                                     // or *weather = Weather::snow(0.5)
//! commands.spawn((Fire::campfire(), Transform::from_xyz(x, ground.height(x, z), z)));
//! ```
//! The walker's camera draws the particles (another camera: `we::advanced::WeatherCamera`). Fog follows the
//! weather (`world::apply_atmosphere`: the game's `Atmosphere` × `Weather::fog_look`). Rain splashes land on the
//! [`Heightfield`](crate::Heightfield) and make rings on [`Water`](crate::Water).
//! Quality: governor knob `effects` (High/Medium/Low/Off = particle counts ×1 / ×0.5 / ×0.25 / none);
//! `?fx=off|low|medium|high` pins it, `?particles=<scale>` sets the count scale directly.
//! Report: `scene.weather {kind, intensity, quality, particles, draws, fires, fires_drawn}`.

use crate::config::RunConfig;
use crate::report::SceneReport;
use crate::walker::WalkerCamera;
use crate::water::Water;
use crate::world::Heightfield;
use bevy::prelude::*;
use we_light::weather::{FireLight, WeatherCamera, WeatherGround, WeatherQuality, WeatherStats};
use we_quality::FogQuality;
use we_quality::plugin::QualityKnobs;

pub use we_light::weather::{Fire, Weather, WeatherKind};

pub(crate) struct WeatherFacadePlugin;

impl Plugin for WeatherFacadePlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(we_light::WeatherPlugin).add_systems(
            Update,
            (mark_camera, fire_light_is_dynamic, weather_quality, weather_ground, reactive_mask, weather_report).after(we_quality::plugin::QualitySystems::Apply),
        );
    }
}

fn mark_camera(mut commands: Commands, cams: Query<Entity, Added<WalkerCamera>>) {
    for e in &cams {
        commands.entity(e).insert(WeatherCamera);
    }
}

/// A fire's light flickers every frame: it is not part of the cached (probe) lighting.
fn fire_light_is_dynamic(mut commands: Commands, lights: Query<Entity, Added<FireLight>>) {
    for e in &lights {
        commands.entity(e).insert(we_probes::ProbeIgnore);
    }
}

fn level_name(q: FogQuality) -> &'static str {
    q.as_str()
}

/// The `effects` knob in force (`?fx=` wins; snapshots without pinned knobs use High: the same picture on every device).
pub(crate) fn effects_level(cfg: &RunConfig, knobs: Option<&QualityKnobs>) -> FogQuality {
    let level = knobs.map_or(FogQuality::High, |k| k.effects);
    let level = if cfg.snapshot && cfg.knobs.is_none() { FogQuality::High } else { level };
    match cfg.get("fx").as_deref() {
        Some("off") | Some("0") => FogQuality::Off,
        Some("low") => FogQuality::Low,
        Some("medium") => FogQuality::Medium,
        Some("high") => FogQuality::High,
        _ => level,
    }
}

fn weather_quality(cfg: Res<RunConfig>, knobs: Option<Res<QualityKnobs>>, mut q: ResMut<WeatherQuality>) {
    let mut want = match effects_level(&cfg, knobs.as_deref()) {
        FogQuality::High => WeatherQuality::high(),
        FogQuality::Medium => WeatherQuality::medium(),
        FogQuality::Low => WeatherQuality::low(),
        FogQuality::Off => WeatherQuality::off(),
    };
    if let Some(s) = cfg.get("particles").and_then(|v| v.parse::<f32>().ok()) {
        want.particles = s.clamp(0.0, 4.0);
    }
    want.temporal = knobs.as_ref().is_some_and(|k| k.upscale == we_quality::Upscale::Taa);
    if *q != want {
        *q = want;
    }
}

/// Ground heights and water under the rain, around the walker camera; rebuilt when it enters another 2 m cell.
fn weather_ground(
    weather: Res<Weather>,
    hf: Option<Res<Heightfield>>,
    waters: Query<(&Water, &GlobalTransform)>,
    cams: Query<&GlobalTransform, With<WalkerCamera>>,
    mut ground: ResMut<WeatherGround>,
    mut seen: Local<(usize, bool)>,
) {
    if weather.kind != WeatherKind::Rain {
        return;
    }
    let Some(cam) = cams.iter().next() else { return };
    let xz = cam.translation().xz();
    let state = (waters.iter().len(), hf.is_some());
    let cell = 2.0;
    if ground.valid && ground.min == WeatherGround::origin_for(xz, cell) && *seen == state && !hf.as_ref().is_some_and(|h| h.is_changed()) {
        return;
    }
    *seen = state;
    if hf.is_none() && waters.is_empty() {
        return;
    }
    let rects: Vec<(Vec2, Vec2, f32)> = waters.iter().map(|(w, gt)| (gt.translation().xz(), w.size * 0.5, gt.translation().y)).collect();
    *ground = WeatherGround::build(
        xz,
        cell,
        // no terrain: only water takes splashes
        |x, z| hf.as_ref().map_or(-1.0e4, |h| h.height(x, z)),
        |x, z| rects.iter().find(|(c, half, _)| (x - c.x).abs() <= half.x && (z - c.y).abs() <= half.y).map(|r| r.2),
    );
}

/// TAA upscaling: the resolve reads the particle pass's reactive mask while particles are drawn (`?react=0..1`
/// overrides the strength, 0 = off: A/B).
fn reactive_mask(cfg: Res<RunConfig>, q: Res<WeatherQuality>, stats: Res<WeatherStats>, settings: Option<ResMut<we_quality::upscale::UpscaleSettings>>) {
    let Some(mut s) = settings else { return };
    let strength = cfg.get("react").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.9);
    let want = if q.temporal && stats.particles > 0 { strength } else { 0.0 };
    if s.reactive != want {
        s.reactive = want;
    }
}

fn weather_report(
    cfg: Res<RunConfig>,
    knobs: Option<Res<QualityKnobs>>,
    weather: Res<Weather>,
    q: Res<WeatherQuality>,
    stats: Res<WeatherStats>,
    mut report: ResMut<SceneReport>,
    mut warned: Local<bool>,
) {
    if !(stats.is_changed() || weather.is_changed()) || (stats.fires == 0 && weather.kind == WeatherKind::Clear) {
        return;
    }
    // WE-0709 (once): fires beyond the budget have a light but no flames
    if !*warned && q.particles > 0.0 && stats.fires_drawn == q.max_fires && stats.fires > q.max_fires {
        *warned = true;
        crate::error::report_warning(&crate::WeError::FireBudget {
            fires: stats.fires,
            drawn: stats.fires_drawn,
            quality: level_name(effects_level(&cfg, knobs.as_deref())).into(),
        });
    }
    report.set(
        "weather",
        serde_json::json!({
            "kind": weather.kind.as_str(), "intensity": (weather.intensity as f64 * 100.0).round() / 100.0,
            "quality": level_name(effects_level(&cfg, knobs.as_deref())),
            "particles": stats.particles, "draws": stats.draws, "fires": stats.fires, "fires_drawn": stats.fires_drawn,
        }),
    );
}
