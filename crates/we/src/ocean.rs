//! Open sea and a dramatic sky: [`Ocean`] (one component; its `Transform.y` is the sea level) and [`Sky`]
//! (clouds lit from behind, sun/moon disc and glow, rays, stars). Built on `we-light`'s ocean
//! (docs/decisions/0019-ocean.md).
//!
//! ```ignore
//! commands.spawn((Ocean::new(OceanWaves::Storm), Transform::default()));
//! commands.spawn(Sky::storm_dawn());
//! commands.spawn((DirectionalLight { illuminance: 8000.0, ..default() }, Transform::default().looking_to(sun_dir.neg(), Vec3::Y)));
//! ```
//! Quality: the governor's `reflections` knob picks the preset (High → high, Medium → medium, Low/Off → low;
//! snapshots use medium); `?ocean=high|medium|low` pins it, fine keys `oceangrid=`, `oceanwaves=`,
//! `oceandetail=`, `foam=0|1`, `rays=`. Report: `scene.ocean {quality, vertices, triangles, waves, detail, amplitude_m}`.

use crate::config::RunConfig;
use crate::report::SceneReport;
use bevy::prelude::*;
use we_light::ocean::{OceanQuality, OceanStats};
use we_quality::FogQuality;
use we_quality::plugin::QualityKnobs;

pub use we_light::ocean::{Floats, Ocean, OceanWaves, Sky};

pub(crate) struct OceanFacadePlugin;

impl Plugin for OceanFacadePlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(we_light::OceanPlugin).add_systems(Update, (ocean_quality, ocean_report).after(we_quality::plugin::QualitySystems::Apply));
    }
}

fn ocean_quality(cfg: Res<RunConfig>, knobs: Option<Res<QualityKnobs>>, mut q: ResMut<OceanQuality>, oceans: Query<(), With<Ocean>>, skies: Query<(), With<Sky>>) {
    if oceans.is_empty() && skies.is_empty() {
        return;
    }
    let level = knobs.as_ref().map_or(FogQuality::High, |k| k.reflections);
    let level = if cfg.deterministic() && cfg.knobs.is_none() { FogQuality::Medium } else { level };
    let mut want = match level {
        FogQuality::High => OceanQuality::high(),
        FogQuality::Medium => OceanQuality::medium(),
        _ => OceanQuality::low(),
    };
    for k in ["ocean", "oceangrid", "oceanwaves", "oceandetail", "oceantrail", "oceanlamps", "droplets", "foam", "rays", "spray"] {
        if let Some(v) = cfg.get(k) {
            want.set(k, &v);
        }
    }
    if *q != want {
        *q = want;
    }
}

fn ocean_report(stats: Res<OceanStats>, mut report: ResMut<SceneReport>, oceans: Query<(), With<Ocean>>) {
    if oceans.is_empty() || !stats.is_changed() {
        return;
    }
    report.set(
        "ocean",
        serde_json::json!({
            "quality": stats.quality, "vertices": stats.vertices, "triangles": stats.triangles,
            "waves": stats.waves, "detail": stats.detail, "lamps": stats.lamps, "amplitude_m": (stats.amplitude * 100.0).round() / 100.0,
        }),
    );
}

