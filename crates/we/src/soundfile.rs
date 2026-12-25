//! The game's own sound files: effects, voices, music ([`SoundFile`], [`Mixer`]; decision 0036). The browser decodes
//! them (mp3, m4a/aac, wav; ogg/opus not in every Safari), so no codec is in the wasm. Works without the `audio`
//! feature, which is only for the synthesized [`crate::Sounds`]. Natively nothing sounds.

use crate::config::RunConfig;
use crate::error::{WeError, report_warning};
use crate::page;
use crate::walker::WalkerCamera;
use bevy::prelude::*;
use serde_json::{Value, json};
use std::collections::HashMap;

/// A sound from `web/assets/`, playing while its entity lives.
///
/// ```ignore
/// commands.spawn(SoundFile::once("door.mp3"));                                             // once, everywhere
/// commands.spawn((SoundFile::once("shot.mp3").from_here(40.0), Transform::from_xyz(3., 1., 0.)));  // from a place
/// commands.spawn((SoundFile::looped("fire.mp3").volume(0.5).from_here(12.0), ChildOf(campfire)));
/// commands.spawn(SoundFile::music("theme.mp3").volume(0.6));                               // the old music fades out
/// ```
/// Change `volume`, `pitch` or the `Transform` while it plays; despawn the entity to stop it. `once` despawns its
/// entity at the end: give it one of its own, a child if it belongs to something.
#[derive(Component, Clone, Debug, PartialEq)]
#[require(Transform)]
pub struct SoundFile {
    path: String,
    kind: Kind,
    /// 1 = as recorded.
    pub volume: f32,
    /// Speed and pitch together, 1 = as recorded.
    pub pitch: f32,
    reach: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Once,
    Looped,
    Music,
    Interface,
}

/// Seconds one music takes to give way to another.
const CROSSFADE: f32 = 2.0;

impl SoundFile {
    fn new(path: &str, kind: Kind) -> SoundFile {
        SoundFile { path: path.into(), kind, volume: 1.0, pitch: 1.0, reach: 0.0 }
    }
    /// Plays once, then its entity is despawned.
    pub fn once(path: &str) -> SoundFile {
        SoundFile::new(path, Kind::Once)
    }
    /// Plays over and over.
    pub fn looped(path: &str) -> SoundFile {
        SoundFile::new(path, Kind::Looped)
    }
    /// Loops; one music at a time (a new one fades the old out and despawns it), goes on while the game is paused.
    /// Decoded it takes about 23 MB of memory per stereo minute: prefer loops of a minute or two on phones.
    pub fn music(path: &str) -> SoundFile {
        SoundFile::new(path, Kind::Music)
    }
    /// Once, also while the game is paused: menu clicks.
    pub fn interface(path: &str) -> SoundFile {
        SoundFile::new(path, Kind::Interface)
    }
    pub fn volume(mut self, v: f32) -> SoundFile {
        self.volume = v;
        self
    }
    pub fn pitch(mut self, p: f32) -> SoundFile {
        self.pitch = p;
        self
    }
    /// Heard from the entity's place: from its side, full at 1 m, silent `reach` metres away.
    pub fn from_here(mut self, reach: f32) -> SoundFile {
        self.reach = reach;
        self
    }
}

/// Volumes 0..=1 for the settings menu, and preloading.
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct Mixer {
    pub master: f32,
    pub music: f32,
    /// Everything but music.
    pub effects: f32,
    preload: Vec<String>,
}

impl Default for Mixer {
    fn default() -> Self {
        Mixer { master: 1.0, music: 1.0, effects: 1.0, preload: Vec::new() }
    }
}

impl Mixer {
    /// Loads files ahead, so that their first play is not late.
    pub fn preload(&mut self, paths: &[&str]) {
        self.preload.extend(paths.iter().map(|p| p.to_string()));
    }
}

#[derive(Default)]
pub(crate) struct Sent {
    /// Entity by id sent to the page, with what it last heard.
    playing: HashMap<Entity, (SoundFile, Vec3)>,
    mix: Option<[f32; 3]>,
    paused: bool,
    ear: Option<[Vec3; 3]>,
}

fn url(path: &str) -> String {
    format!("assets/{path}")
}

impl Sent {
    /// The page played it to the end; `true` = its entity goes too (loops only end by failing: they stay, silent).
    fn finish(&mut self, e: Entity) -> bool {
        let once = self.playing.get(&e).is_some_and(|(s, _)| matches!(s.kind, Kind::Once | Kind::Interface));
        if once {
            self.playing.remove(&e);
        }
        once
    }

    /// What to tell the page, `Null` if nothing.
    fn message(&mut self, now: &[(Entity, SoundFile, Vec3)], mix: [f32; 3], preload: &[String], paused: bool, ear: Option<[Vec3; 3]>, ended_music: &mut Vec<Entity>) -> Value {
        let (mut play, mut set, mut stop) = (Vec::new(), Vec::new(), Vec::new());
        self.playing.retain(|e, (s, _)| {
            let lives = now.iter().any(|n| n.0 == *e);
            if !lives {
                stop.push(json!([e.to_bits().to_string(), if s.kind == Kind::Music { CROSSFADE } else { 0.03 }]));
            }
            lives
        });
        for (e, s, at) in now {
            let id = e.to_bits().to_string();
            match self.playing.get_mut(e) {
                Some(old) if old.0.path == s.path && old.0.kind == s.kind => {
                    let moved = s.reach > 0.0 && old.1.distance_squared(*at) > 1e-6;
                    if old.0 != *s || moved {
                        set.push(json!({ "id": id, "volume": s.volume, "pitch": s.pitch, "at": moved.then(|| at.to_array()) }));
                        *old = (s.clone(), *at);
                    }
                }
                old => {
                    if old.is_some() {
                        stop.push(json!([id, 0.03]));
                    }
                    if s.kind == Kind::Music {
                        // before this one is noted: every other music gives way
                        ended_music.extend(self.playing.iter().filter(|(o, (m, _))| *o != e && m.kind == Kind::Music).map(|(o, _)| *o));
                    }
                    let bus = match s.kind {
                        Kind::Music => "music",
                        Kind::Interface => "ui",
                        _ => "fx",
                    };
                    let looped = matches!(s.kind, Kind::Looped | Kind::Music);
                    // places only make sense among the game's sounds (the others have no listener)
                    let reach = if bus == "fx" { s.reach } else { 0.0 };
                    play.push(json!({ "id": id, "url": url(&s.path), "bus": bus, "loop": looped, "volume": s.volume, "pitch": s.pitch, "reach": reach, "at": at.to_array(), "fade": CROSSFADE }));
                    self.playing.insert(*e, (s.clone(), *at));
                }
            }
        }
        let mut m = json!({ "play": play, "set": set, "stop": stop, "preload": preload.iter().map(|p| url(p)).collect::<Vec<_>>() });
        let mut news = !(play.is_empty() && set.is_empty() && stop.is_empty() && preload.is_empty());
        // the audio device is opened by the first sound, not by a volume nobody hears
        let used = news || !self.playing.is_empty() || self.mix.is_some();
        if used && self.mix != Some(mix) {
            self.mix = Some(mix);
            m["mix"] = json!(mix);
            news = true;
        }
        if self.paused != paused {
            self.paused = paused;
            m["paused"] = json!(paused);
            news = true;
        }
        if now.iter().any(|n| n.1.reach > 0.0) && ear != self.ear {
            self.ear = ear;
            m["ear"] = json!(ear.iter().flatten().flat_map(|v| v.to_array()).collect::<Vec<f32>>());
            news = true;
        }
        if news { m } else { Value::Null }
    }
}

#[allow(clippy::too_many_arguments)]
fn sync(
    mut commands: Commands,
    mut sent: Local<Sent>,
    mut mixer: ResMut<Mixer>,
    q: Query<(Entity, &SoundFile, &GlobalTransform)>,
    ear: Query<&GlobalTransform, With<WalkerCamera>>,
    time: Res<Time<Virtual>>,
    cfg: Res<RunConfig>,
) {
    if cfg.deterministic() {
        return; // still frames: no sound, no downloads
    }
    // despawned only after this system: must not be taken for new sounds below
    let mut ended = Vec::new();
    for e in page::sound_events() {
        let mut p = e.split('\n');
        match (p.next(), p.next()) {
            (Some("end"), Some(id)) => {
                if let Some(e) = id.parse().ok().and_then(Entity::try_from_bits)
                    && sent.finish(e)
                    && q.contains(e)
                {
                    ended.push(e);
                    commands.entity(e).despawn();
                }
            }
            (Some("fail"), Some(path)) => report_warning(&WeError::SoundLoad { path: path.into(), detail: p.next().unwrap_or_default().into() }),
            _ => {}
        }
    }
    let now: Vec<_> = q.iter().filter(|(e, ..)| !ended.contains(e)).map(|(e, s, t)| (e, s.clone(), t.translation())).collect();
    let ear = ear.iter().next().map(|t| [t.translation(), *t.forward(), *t.up()]);
    // measured runs are silent (`?sound=1` = not), but load everything: a missing file is found there
    let loud = cfg.run.is_none() || cfg.get("sound").as_deref() == Some("1");
    let mix = if loud { [mixer.master, mixer.music, mixer.effects] } else { [0.0; 3] };
    let preload = if mixer.preload.is_empty() { Vec::new() } else { std::mem::take(&mut mixer.preload) };
    let mut old = Vec::new();
    let m = sent.message(&now, mix, &preload, time.is_paused(), ear, &mut old);
    for e in old {
        commands.entity(e).despawn();
    }
    if !m.is_null() {
        page::sound_send(&m.to_string());
    }
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<Mixer>().add_systems(PostUpdate, sync.after(bevy::transform::TransformSystems::Propagate));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_news_is_sent_and_music_gives_way() {
        let mut w = World::new();
        let (a, b, c) = (w.spawn_empty().id(), w.spawn_empty().id(), w.spawn_empty().id());
        let mut s = Sent::default();
        let mut old = Vec::new();
        let ear = Some([Vec3::ZERO, Vec3::NEG_Z, Vec3::Y]);
        assert!(s.message(&[], [1.0; 3], &[], false, ear, &mut old).is_null(), "a silent game opens no audio device");
        let mut now = vec![(a, SoundFile::music("a.mp3"), Vec3::ZERO), (b, SoundFile::looped("fire.mp3").from_here(10.0), Vec3::X)];
        let m = s.message(&now, [1.0; 3], &[], false, ear, &mut old);
        assert_eq!((m["play"].as_array().unwrap().len(), &m["play"][0]["bus"], &m["play"][1]["url"]), (2, &json!("music"), &json!("assets/fire.mp3")));
        assert!(m["mix"].is_array() && m["ear"].as_array().unwrap().len() == 9);
        assert!(s.message(&now, [1.0; 3], &[], false, ear, &mut old).is_null());
        now[1].2 = Vec3::Y;
        now[0].1.volume = 0.5;
        let m = s.message(&now, [1.0; 3], &[], true, ear, &mut old);
        assert_eq!((m["set"].as_array().unwrap().len(), &m["paused"]), (2, &json!(true)));
        assert!(old.is_empty());
        now.push((c, SoundFile::music("c.mp3"), Vec3::ZERO));
        s.message(&now, [1.0; 3], &[], true, ear, &mut old);
        assert_eq!(old, [a]);
        now.remove(0);
        let m = s.message(&now, [1.0; 3], &[], true, ear, &mut old);
        assert_eq!(m["stop"], json!([[a.to_bits().to_string(), CROSSFADE]]));
        assert!(!s.finish(b) && !s.finish(a), "a loop stays, an unknown one is nobody");
    }

    #[test]
    fn a_finished_sound_is_not_played_again() {
        // `sync` with the page's answer put in: the entity still exists when the new state is gathered
        let mut w = World::new();
        let e = w.spawn(SoundFile::once("a.wav")).id();
        let mut s = Sent::default();
        let state = |w: &mut World, without: Option<Entity>| w.query::<(Entity, &SoundFile)>().iter(w).filter(|(e, _)| Some(*e) != without).map(|(e, s)| (e, s.clone(), Vec3::ZERO)).collect::<Vec<_>>();
        let first = s.message(&state(&mut w, None), [1.0; 3], &[], false, None, &mut vec![]);
        assert_eq!(first["play"].as_array().unwrap().len(), 1);
        assert!(s.finish(e));
        assert!(s.message(&state(&mut w, Some(e)), [1.0; 3], &[], false, None, &mut vec![]).is_null());
    }
}
