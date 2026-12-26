//! The film look of the whole game in one resource (decision 0038).

use crate::{RunConfig, WalkerCamera};
use bevy::camera::Hdr;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::post_process::bloom::Bloom;
use bevy::prelude::*;
use we_light::Film;
use we_quality::plugin::QualityGovernor;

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
    /// Stretches the glow sideways, 1 = round, 4 = the streaks of an anamorphic lens.
    pub streak: f32,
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
            streak: 1.0,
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
        }
    }
    /// Night in a city: deep blue shadows, every lamp blooms.
    pub fn night() -> Look {
        Look {
            glow: 0.3,
            streak: 1.0,
            film: Film { exposure: 0.4, contrast: 1.35, saturation: 1.25, warmth: 0.04, shadows: Color::srgb(0.12, 0.25, 0.8), tint: 0.5, vignette: 0.45, ..Look::cinema().film },
        }
    }
    /// The hour before sunset: warm all over, gentle contrast.
    pub fn golden() -> Look {
        Look {
            glow: 0.22,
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
    fn bloom(&self, phone: bool) -> Bloom {
        // the streaks need more levels sideways; a phone's screen is small enough for half the size
        let size = if self.streak > 1.5 { 1024 } else { 512 };
        Bloom {
            intensity: self.glow.clamp(0.0, 1.0),
            max_mip_dimension: if phone { size / 2 } else { size },
            scale: Vec2::new(self.streak.max(1.0), 1.0),
            ..Bloom::NATURAL
        }
    }
}

pub(crate) fn plugin(app: &mut App) {
    app.add_plugins(we_light::FilmPlugin).add_systems(PreStartup, override_look).add_systems(PostUpdate, apply);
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

#[allow(clippy::type_complexity)]
fn apply(
    mut commands: Commands,
    look: Option<Res<Look>>,
    gov: Option<Res<QualityGovernor>>,
    cams: Query<(Entity, Has<Film>), With<WalkerCamera>>,
) {
    let Some(look) = look else {
        for (e, film) in &cams {
            if film {
                commands.entity(e).remove::<(Film, Bloom, Hdr)>().insert(Tonemapping::default());
            }
        }
        return;
    };
    let phone = gov.is_some_and(|g| ["iphone", "android"].iter().any(|p| g.profile().id.starts_with(p)));
    for (e, film) in &cams {
        if film && !look.is_changed() {
            continue;
        }
        commands.entity(e).insert((Hdr, Tonemapping::None, look.film.clone(), look.bloom(phone)));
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
}
