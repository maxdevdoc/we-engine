//! Sound (feature `audio`): procedural sounds on Bevy audio (rodio → cpal → WebAudio on the web), so a game
//! ships no audio files and no codec (no vorbis/mp3 decoder in the wasm).
//!
//! ```ignore
//! fn setup(mut commands: Commands, sounds: Res<Sounds>) {
//!     commands.spawn(sounds.ambient(SoundKind::Wind, 0.35));              // looping, everywhere
//!     commands.spawn(sounds.at(SoundKind::Crickets, Vec3::new(5., 0., -8.), 0.6)); // looping, positional
//!     commands.spawn(sounds.once(SoundKind::Click, 0.8));                 // one-shot, despawns itself
//! }
//! ```
//! The walker camera is the listener. Browsers start audio only after a user gesture: the page bridge resumes
//! every AudioContext on the first tap/click/key (iOS Safari needs this).

use bevy::asset::{Asset, Assets, Handle};
use bevy::audio::{AddAudioSource, AudioPlayer, ChannelCount, Decodable, PlaybackSettings, SampleRate, Source, Volume};
use bevy::prelude::*;
use bevy::reflect::TypePath;
use std::num::NonZero;
use std::time::Duration;

/// Built-in procedural sounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SoundKind {
    /// Low, slowly gusting filtered noise (loop).
    Wind,
    /// Chirping insects: bursts of a ~4.5 kHz tone with amplitude modulation (loop).
    Crickets,
    /// Soft rain: high-passed noise with sparse drops (loop).
    Rain,
    /// One footstep on forest floor (~0.26 s): a soft heel thud, a crackle of litter, a quieter toe scuff. The seed
    /// picks one of the variants ([`Sounds`] keeps four and the walker rotates them: one sample repeated reads as a
    /// machine).
    Step,
    /// Flashlight switch click (~0.03 s).
    Click,
}

const RATE: u32 = 22_050;
const STEP_SECONDS: f32 = 0.26;
/// Footstep variants kept by [`Sounds`].
const STEP_VARIANTS: usize = 4;

/// Sound asset: a [`SoundKind`] synthesized on the fly (no file, no decoder).
#[derive(Asset, TypePath, Clone, Debug)]
pub struct Synth {
    pub kind: SoundKind,
    pub seed: u32,
}

impl Decodable for Synth {
    type Decoder = SynthDecoder;
    fn decoder(&self) -> SynthDecoder {
        SynthDecoder { kind: self.kind, i: 0, seed: self.seed, rng: self.seed | 1, lp: 0.0, lp2: 0.0, hp_prev: 0.0, hp: 0.0 }
    }
}

/// Sample generator for a [`Synth`] (mono, 22.05 kHz).
pub struct SynthDecoder {
    kind: SoundKind,
    i: u64,
    seed: u32,
    rng: u32,
    lp: f32,
    lp2: f32,
    hp_prev: f32,
    hp: f32,
}

impl SynthDecoder {
    fn noise(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
    fn len(&self) -> Option<u64> {
        match self.kind {
            SoundKind::Step => Some((RATE as f32 * STEP_SECONDS) as u64),
            SoundKind::Click => Some((RATE as f32 * 0.03) as u64),
            _ => None,
        }
    }
}

impl Iterator for SynthDecoder {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if self.len().is_some_and(|n| self.i >= n) {
            return None;
        }
        let t = self.i as f32 / RATE as f32;
        self.i += 1;
        let tau = std::f32::consts::TAU;
        let v = match self.kind {
            SoundKind::Wind => {
                let n = self.noise();
                // two one-pole low-passes -> rumble; gusts by a slow LFO
                self.lp += 0.02 * (n - self.lp);
                self.lp2 += 0.05 * (self.lp - self.lp2);
                let gust = 0.55 + 0.45 * (tau * 0.07 * t).sin() * (tau * 0.013 * t + 1.0).sin();
                self.lp2 * 6.0 * gust
            }
            SoundKind::Crickets => {
                // chirp trains: 4 pulses per chirp, chirps every ~0.9 s, two detuned insects
                let chirp = |phase: f32, hz: f32| {
                    let c = (t + phase) % 0.9;
                    let pulse = if c < 0.24 { ((c * 16.6).fract() < 0.55) as i32 as f32 } else { 0.0 };
                    pulse * (tau * hz * t).sin()
                };
                0.25 * chirp(0.0, 4600.0) + 0.18 * chirp(0.37, 4300.0)
            }
            SoundKind::Rain => {
                let n = self.noise();
                // high-pass: hiss; sparse drops
                self.hp = 0.9 * (self.hp + n - self.hp_prev);
                self.hp_prev = n;
                let drop = if self.noise() > 0.9995 { 1.0 } else { 0.0 };
                self.lp += 0.3 * (drop - self.lp);
                0.18 * self.hp + 0.6 * self.lp
            }
            SoundKind::Step => {
                // per-variant character from the seed: weight of the heel, when the toe lands, how bright the litter is
                let var = (self.seed % 97) as f32 / 97.0;
                let var2 = (self.seed % 31) as f32 / 31.0;
                // heel: a thud whose pitch falls 95 -> ~55 Hz, plus a short 180 Hz knock small speakers can play
                let thud = (tau * (95.0 * t - 160.0 * t * t)).sin() * (-t * 50.0).exp();
                let knock = (tau * (170.0 + 30.0 * var) * t).sin() * (-t * 95.0).exp();
                // litter: band-passed noise (high-pass, then low-pass) chopped into ~3 ms grains of random loudness
                let n = self.noise();
                self.hp = 0.86 * (self.hp + n - self.hp_prev);
                self.hp_prev = n;
                self.lp += (0.30 + 0.25 * var2) * (self.hp - self.lp);
                if self.i % 64 == 1 {
                    let g = self.noise().abs();
                    self.lp2 = g * g;
                }
                let toe_at = 0.085 + 0.04 * var;
                let attack = (t * 250.0).min(1.0);
                let heel_env = attack * (-t * 24.0).exp();
                let toe_env = if t > toe_at { 0.55 * (-(t - toe_at) * 38.0).exp() } else { 0.0 };
                let crunch = self.lp * (0.35 + 0.65 * self.lp2) * (heel_env + toe_env);
                // fade the tail so the sample ends at zero
                let tail = ((STEP_SECONDS - t) * 60.0).clamp(0.0, 1.0);
                ((0.40 + 0.15 * var) * thud + 0.18 * knock + 0.9 * crunch) * tail
            }
            SoundKind::Click => {
                let env = (-t * 220.0).exp();
                (tau * 2200.0 * t).sin() * env * 0.8 + self.noise() * env * 0.3
            }
        };
        Some(v.clamp(-1.0, 1.0))
    }
}

impl Source for SynthDecoder {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        NonZero::new(1).unwrap()
    }
    fn sample_rate(&self) -> SampleRate {
        NonZero::new(RATE).unwrap()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.len().map(|n| Duration::from_secs_f32(n as f32 / RATE as f32))
    }
}

/// Handles of the built-in sounds; spawn the bundles it returns.
#[derive(Resource, Clone)]
pub struct Sounds {
    handles: Vec<(SoundKind, Handle<Synth>)>,
    /// Footstep variants ([`Sounds::step`]).
    steps: Vec<Handle<Synth>>,
}

impl Sounds {
    fn handle(&self, k: SoundKind) -> Handle<Synth> {
        self.handles.iter().find(|(x, _)| *x == k).map(|(_, h)| h.clone()).unwrap_or_default()
    }
    /// Looping, non-positional (wind, rain, music bed).
    pub fn ambient(&self, kind: SoundKind, volume: f32) -> impl Bundle {
        (AudioPlayer(self.handle(kind)), PlaybackSettings::LOOP.with_volume(Volume::Linear(volume)))
    }
    /// One-shot, non-positional; the entity despawns when done.
    pub fn once(&self, kind: SoundKind, volume: f32) -> impl Bundle {
        (AudioPlayer(self.handle(kind)), PlaybackSettings::DESPAWN.with_volume(Volume::Linear(volume)))
    }
    /// One footstep: variant `n` of the four, at `speed` x pitch (the walker varies both so steps do not repeat).
    pub fn step(&self, n: usize, volume: f32, speed: f32) -> impl Bundle {
        let h = self.steps.get(n % self.steps.len().max(1)).cloned().unwrap_or_default();
        (AudioPlayer(h), PlaybackSettings::DESPAWN.with_volume(Volume::Linear(volume)).with_speed(speed))
    }
    /// Looping, positional (3D panning/attenuation relative to the walker camera).
    pub fn at(&self, kind: SoundKind, pos: Vec3, volume: f32) -> impl Bundle {
        (
            AudioPlayer(self.handle(kind)),
            PlaybackSettings::LOOP.with_volume(Volume::Linear(volume)).with_spatial(true),
            Transform::from_translation(pos),
        )
    }
}

pub(crate) fn build(app: &mut App) {
    app.add_audio_source::<Synth>();
    let mut assets = app.world_mut().resource_mut::<Assets<Synth>>();
    let kinds = [SoundKind::Wind, SoundKind::Crickets, SoundKind::Rain, SoundKind::Step, SoundKind::Click];
    let handles = kinds.iter().enumerate().map(|(i, k)| (*k, assets.add(Synth { kind: *k, seed: 0x9E37_79B9 ^ (i as u32 * 7919) }))).collect();
    let steps = (0..STEP_VARIANTS).map(|i| assets.add(Synth { kind: SoundKind::Step, seed: 0x51ED_270B ^ (i as u32 * 104_729) })).collect();
    app.insert_resource(Sounds { handles, steps });
    app.add_systems(Update, (attach_listener, walker_sounds));
}

/// The walker camera hears.
fn attach_listener(mut commands: Commands, cams: Query<Entity, (Added<crate::walker::WalkerCamera>, Without<bevy::audio::SpatialListener>)>) {
    for e in &cams {
        commands.entity(e).insert(bevy::audio::SpatialListener::new(0.25));
    }
}

/// Footsteps every ~0.9 m walked (1.45 m running: a runner's stride is longer, the cadence only a little faster)
/// and the flashlight click.
fn walker_sounds(
    mut commands: Commands,
    sounds: Res<Sounds>,
    input: Res<crate::walker::WalkInput>,
    walkers: Query<&GlobalTransform, With<crate::walker::Walker>>,
    mut last: Local<Option<Vec3>>,
    mut dist: Local<f32>,
    mut count: Local<u32>,
    cfg: Res<crate::config::RunConfig>,
) {
    if cfg.deterministic() || cfg.run.is_some() {
        return; // snapshots and measured tours stay silent
    }
    if input.toggle_flashlight {
        commands.spawn(sounds.once(SoundKind::Click, 0.6));
    }
    let Some(p) = walkers.iter().next().map(|g| g.translation()) else { return };
    if let Some(l) = *last {
        *dist += (p - l).xz().length();
    }
    *last = Some(p);
    // a jump between poses is not a walk
    if *dist > 4.0 {
        *dist = 0.0;
    }
    let stride = if input.run { 1.45 } else { 0.9 };
    if *dist >= stride {
        *dist -= stride;
        *count = count.wrapping_add(1);
        // a cheap hash of the step number: which variant, +-12 % loudness, +-7 % pitch; left and right feet differ
        let h = count.wrapping_mul(2_654_435_761);
        let (a, b) = (((h >> 8) & 0xff) as f32 / 255.0, ((h >> 16) & 0xff) as f32 / 255.0);
        let foot = if *count % 2 == 0 { 0.97 } else { 1.03 };
        let volume = (if input.run { 0.42 } else { 0.28 }) * (0.88 + 0.24 * a);
        commands.spawn(sounds.step((h >> 24) as usize, volume, foot * (0.93 + 0.14 * b)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synth_shapes() {
        for k in [SoundKind::Wind, SoundKind::Crickets, SoundKind::Rain] {
            let d = Synth { kind: k, seed: 7 }.decoder();
            assert!(d.total_duration().is_none());
            let v: Vec<f32> = d.take(RATE as usize).collect();
            let rms = (v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32).sqrt();
            assert!(rms > 0.005 && v.iter().all(|x| x.abs() <= 1.0), "{k:?} rms {rms}");
        }
        let step: Vec<f32> = Synth { kind: SoundKind::Step, seed: 1 }.decoder().collect();
        assert_eq!(step.len(), (RATE as f32 * STEP_SECONDS) as usize);
        // audible, not clipped, silent at the end (no click), and the variants differ
        let rms = |v: &[f32]| (v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32).sqrt();
        let peak = step.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(rms(&step) > 0.02 && peak < 0.98, "rms {} peak {peak}", rms(&step));
        assert!(step[step.len() - 1].abs() < 0.01 && step[0].abs() < 0.05);
        let other: Vec<f32> = Synth { kind: SoundKind::Step, seed: 0x51ED_270B ^ 104_729 }.decoder().collect();
        let diff: Vec<f32> = step.iter().zip(&other).map(|(a, b)| a - b).collect();
        assert!(rms(&diff) > 0.01, "variants are the same sample");
        assert!(Synth { kind: SoundKind::Click, seed: 1 }.decoder().total_duration().is_some());
    }
}
