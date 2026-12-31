//! The film look of the whole game in one resource (decision 0038).

use crate::{RunConfig, WalkerCamera};
use bevy::camera::Hdr;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::core_pipeline::schedule::Core3d;
use bevy::post_process::bloom::{Bloom, BloomCompositeMode, BloomPrefilter};
use bevy::prelude::*;
use bevy::render::RenderApp;
use we_light::{ContactPass, ContactShade, Film, Glow};
use we_quality::plugin::{QualityGovernor, QualityKnobs};
use we_quality::FogQuality;

/// Glow around bright things, a film tone curve, colour grade, vignette, grain:
/// `app.insert_resource(Look::cinema())` before `run()`. Start from a preset, change fields:
/// `Look { glow: 0.3, ..Look::night() }`. Fields may change every frame (a flash, a fade to black: `film.exposure`).
///
/// Insert it before the first frame. The look takes the game's camera to HDR, so adding it in the middle of the game
/// rebuilds the shaders and freezes a phone for seconds. `?look=off|cinema|blockbuster|night|golden` overrides it.
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct Look {
    /// Glow of bright light, 0..1. Lamps glow when their `emissive` is well above 1 (5..50).
    pub glow: f32,
    /// How wide the glow spreads, 0..1: 0.7 = across the whole screen (haze), 0.2 = close around the lamp.
    pub glow_spread: f32,
    /// Only light brighter than this glows; 0 = everything a little. Under a bright sky set it above the sky's
    /// brightness: lamps keep their glow and the dark places stay clear.
    pub glow_from: f32,
    /// Stretches the glow sideways, 1 = round, 4 = the streaks of an anamorphic lens.
    pub streak: f32,
    /// Darker corners, gaps and ground under things, 0 = off, 1 = natural, 2 = heavy. Moving things too.
    pub contact: f32,
    /// How far things darken each other, metres: about half the size of the things that touch.
    pub contact_radius: f32,
    /// Tone curve and grade.
    pub film: Film,
}

impl Default for Look {
    fn default() -> Self {
        Look::cinema()
    }
}

impl Look {
    /// Teal shadows, warm light, soft glow: fits most games.
    pub fn cinema() -> Look {
        Look {
            glow: 0.16,
            glow_spread: 0.7,
            glow_from: 0.0,
            streak: 1.0,
            contact: 0.0,
            contact_radius: 0.5,
            film: Film {
                exposure: 0.25,
                contrast: 1.25,
                saturation: 1.18,
                warmth: 0.05,
                shadows: Color::srgb(0.0, 0.34, 0.6),
                highlights: Color::srgb(1.0, 0.6, 0.25),
                tint: 0.35,
                vignette: 0.35,
                grain: 0.25,
                ..default()
            },
        }
    }
    /// The trailer look: hard contrast, strong teal and orange, streaks from every lamp.
    pub fn blockbuster() -> Look {
        Look {
            glow: 0.26,
            streak: 3.0,
            film: Film { exposure: 0.45, contrast: 1.5, saturation: 1.35, warmth: 0.08, tint: 0.7, vignette: 0.55, grain: 0.35, ..Look::cinema().film },
            ..Look::cinema()
        }
    }
    /// Night in a city: deep blue shadows, every lamp blooms.
    pub fn night() -> Look {
        Look {
            glow: 0.3,
            streak: 1.0,
            film: Film { exposure: 0.4, contrast: 1.35, saturation: 1.25, warmth: 0.04, shadows: Color::srgb(0.12, 0.25, 0.8), tint: 0.5, vignette: 0.45, ..Look::cinema().film },
            ..Look::cinema()
        }
    }
    /// The hour before sunset: warm all over, gentle contrast. Only the sun and lamps glow: a glow of the whole bright
    /// sky lies on the dark places as haze.
    pub fn golden() -> Look {
        Look {
            glow: 0.16,
            glow_spread: 0.3,
            glow_from: 2.0,
            streak: 1.0,
            film: Film {
                exposure: 0.35,
                contrast: 1.2,
                saturation: 1.2,
                warmth: 0.3,
                shadows: Color::srgb(0.5, 0.25, 0.5),
                highlights: Color::srgb(1.0, 0.7, 0.2),
                tint: 0.4,
                vignette: 0.3,
                grain: 0.2,
                ..default()
            },
            ..Look::cinema()
        }
    }
    /// Black bars of the wide screen: `Look::cinema().bars(2.39)`.
    pub fn bars(mut self, aspect: f32) -> Look {
        self.film.bars = aspect;
        self
    }
    fn named(name: &str) -> Option<Look> {
        Some(match name {
            "cinema" => Look::cinema(),
            "blockbuster" => Look::blockbuster(),
            "night" => Look::night(),
            "golden" => Look::golden(),
            _ => return None,
        })
    }
    /// `?glow=`, `?glowfrom=`, `?glowspread=`, `?contact=`, `?contactradius=` win over the game's values.
    fn tuned(&self, cfg: &RunConfig) -> Look {
        let or = |k: &str, own: f32| cfg.get(k).and_then(|v| v.parse().ok()).unwrap_or(own);
        Look {
            glow: or("glow", self.glow),
            glow_from: or("glowfrom", self.glow_from),
            glow_spread: or("glowspread", self.glow_spread),
            contact: or("contact", self.contact),
            contact_radius: or("contactradius", self.contact_radius),
            ..self.clone()
        }
    }
    fn bloom(&self, phone: bool) -> Bloom {
        // the streaks need more levels sideways; a phone's screen is small enough for half the size
        let size = if self.streak > 1.5 { 1024 } else { 512 };
        let from = self.glow_from.max(0.0);
        Bloom {
            low_frequency_boost: self.glow_spread.clamp(0.0, 1.0),
            // with a threshold the glow is added: mixing it in would darken all that does not glow
            prefilter: BloomPrefilter { threshold: from, threshold_softness: 0.3 },
            composite_mode: if from > 0.0 { BloomCompositeMode::Additive } else { BloomCompositeMode::EnergyConserving },
            intensity: self.glow.clamp(0.0, 1.0),
            max_mip_dimension: if phone { size / 2 } else { size },
            scale: Vec2::new(self.streak.max(1.0), 1.0),
            ..Bloom::NATURAL
        }
    }
    /// None = no pass at all.
    fn contact(&self, level: FogQuality) -> Option<ContactShade> {
        let samples = match level {
            FogQuality::High => 12,
            FogQuality::Medium => 8,
            FogQuality::Low => 5,
            FogQuality::Off => 0,
        };
        (self.contact > 0.0 && samples > 0).then(|| ContactShade {
            strength: self.contact,
            radius: self.contact_radius.max(0.01),
            samples,
            lit: (-self.film.exposure).exp2(),
        })
    }
}

pub(crate) fn plugin(app: &mut App) {
    app.add_plugins((we_light::FilmPlugin, we_light::ContactPlugin, we_light::GlowPlugin))
        .add_systems(PreStartup, override_look)
        .add_systems(PostUpdate, (apply, contact));
    if let Some(ra) = app.get_sub_app_mut(RenderApp) {
        ra.configure_sets(Core3d, ContactPass.after(we_clusters_bevy::ClusterLatePass));
    }
}

fn override_look(mut commands: Commands, cfg: Res<RunConfig>) {
    match cfg.get("look").as_deref() {
        Some("off" | "0") => commands.remove_resource::<Look>(),
        Some(n) => {
            if let Some(l) = Look::named(n) {
                commands.insert_resource(l);
            }
        }
        None => {}
    }
}

/// The contact shading follows the look and the `effects` knob.
fn contact(
    mut commands: Commands,
    cfg: Res<RunConfig>,
    look: Option<Res<Look>>,
    knobs: Option<Res<QualityKnobs>>,
    cams: Query<(Entity, Option<&ContactShade>), With<WalkerCamera>>,
) {
    let want = look.and_then(|l| l.tuned(&cfg).contact(crate::weather::effects_level(&cfg, knobs.as_deref())));
    for (e, has) in &cams {
        if has != want.as_ref() {
            match want {
                Some(w) => commands.entity(e).insert(w),
                None => commands.entity(e).remove::<ContactShade>(),
            };
        }
    }
}

#[allow(clippy::type_complexity)]
fn apply(
    mut commands: Commands,
    cfg: Res<RunConfig>,
    look: Option<Res<Look>>,
    gov: Option<Res<QualityGovernor>>,
    cams: Query<(Entity, Has<Film>), With<WalkerCamera>>,
) {
    let Some(look) = look else {
        for (e, film) in &cams {
            if film {
                commands.entity(e).remove::<(Film, Glow, Hdr)>().insert(Tonemapping::default());
            }
        }
        return;
    };
    let phone = gov.is_some_and(|g| ["iphone", "android"].iter().any(|p| g.profile().id.starts_with(p)));
    for (e, film) in &cams {
        if film && !look.is_changed() {
            continue;
        }
        commands.entity(e).insert((Hdr, Tonemapping::None, look.film.clone(), Glow(look.tuned(&cfg).bloom(phone))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_has_a_name_for_the_query() {
        for (n, l) in [("cinema", Look::cinema()), ("blockbuster", Look::blockbuster()), ("night", Look::night()), ("golden", Look::golden())] {
            assert_eq!(Look::named(n), Some(l));
        }
        assert_eq!(Look::named("off"), None);
    }

    #[test]
    fn a_threshold_adds_the_glow_and_none_keeps_the_old_picture() {
        let old = Look::cinema().bloom(false);
        assert_eq!((old.composite_mode, old.prefilter.threshold), (BloomCompositeMode::EnergyConserving, 0.0));
        assert_eq!(old.low_frequency_boost, Bloom::NATURAL.low_frequency_boost);
        let new = Look { glow_from: 3.0, glow_spread: 0.2, ..Look::golden() }.bloom(false);
        assert_eq!((new.composite_mode, new.prefilter.threshold, new.low_frequency_boost), (BloomCompositeMode::Additive, 3.0, 0.2));
    }

    #[test]
    fn contact_shading_is_off_until_asked_for() {
        assert_eq!(Look::golden().contact(FogQuality::High), None);
        let l = Look { contact: 1.0, ..Look::golden() };
        assert_eq!(l.contact(FogQuality::Off), None);
        assert_eq!(l.contact(FogQuality::Medium).map(|c| c.samples), Some(8));
    }
}
