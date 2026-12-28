//! Frame pace (decision 0040): when a 60 Hz screen keeps missing frames (a phone that got hot slows its CPU and GPU
//! down), an even 30 fps looks better than a rate that jumps between 60 and 30. Browsers do not tell a page the
//! temperature, so [`Pacer`] judges by its effect, late frames, and drops to every second refresh. Later it tries the
//! full rate again, more and more rarely while that fails.

use crate::report::SceneReady;
use crate::{RunConfig, web};
use bevy::prelude::*;
use we_quality::plugin::{FrameDivisor, QualityGovernor};
use serde_json::{Value, json};

/// How often the game draws. Insert it as a resource to choose; the default is [`FramePace::Auto`].
/// `?pace=auto|full|half` overrides it; `?gov=0`, `?knobs=`, poses and snapshots draw at the full rate.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FramePace {
    /// Every refresh; every second one while the device cannot keep up. Only on 60 Hz screens and device profiles
    /// that aim at 30 fps (phones): on the others the quality governor defends the full rate.
    #[default]
    Auto,
    /// Every refresh, always.
    Full,
    /// An even 30 fps, always (saves battery in a calm game).
    Half,
}

/// Seconds per verdict.
const WINDOW_S: f32 = 5.0;
/// Seconds after scene-ready that are not judged (late assets still arrive).
const SETTLE_S: f32 = 10.0;
/// Bad windows in a row before the rate drops.
const BAD_WINDOWS: u32 = 2;
/// Halfway between one refresh of a 60 Hz screen and two: a longer interval is a late frame.
const LATE_MS: f32 = 25.0;
/// Half rate: the least time between two drawn frames. Two refreshes of a 60 Hz screen or four of a 120 Hz one, with
/// room for the jitter of the browser's timestamps (three of 120 Hz would be 25.0: now in, now out).
const HALF_MS: f64 = 28.0;
/// Share of late frames that makes a window bad. iPhone 11, coffee game: 1-5 % cool, 19-39 % hot.
const LATE_SHARE: f32 = 0.12;
/// Seconds at half rate before the full rate is tried again; doubles with every failed try.
const HOLD_S: f32 = 90.0;
const HOLD_MAX_S: f32 = 720.0;
/// A try that lasted this long was a success: the next hold is short again.
const PROVEN_S: f32 = 60.0;
/// Longer gaps are a hidden tab or a stall, not a pace.
const GAP_MS: f32 = 250.0;

/// The rule behind [`FramePace::Auto`]: fed with frame intervals, says when to change the rate.
#[derive(Debug, Clone)]
pub struct Pacer {
    pub half: bool,
    /// Median frame interval of the best window so far, ms (0 = not known yet): tells the screen's refresh rate.
    pub best_ms: f32,
    window: Vec<f32>,
    span_s: f32,
    bad: u32,
    /// Seconds since the rate changed (or since the start).
    since_s: f32,
    hold_s: f32,
    trying: bool,
}

impl Default for Pacer {
    fn default() -> Self {
        Pacer { half: false, best_ms: 0.0, window: vec![], span_s: 0.0, bad: 0, since_s: 0.0, hold_s: HOLD_S, trying: false }
    }
}

impl Pacer {
    /// One frame interval, ms. `Some(reason)` = the rate just changed (see `half`).
    pub fn frame(&mut self, dt_ms: f32) -> Option<String> {
        if dt_ms > GAP_MS {
            return None;
        }
        self.since_s += dt_ms / 1000.0;
        if self.half {
            if self.since_s < self.hold_s {
                return None;
            }
            self.switch(false);
            self.trying = true;
            return Some(format!("trying the full rate after {:.0} s", self.hold_s));
        }
        if self.trying && self.since_s > PROVEN_S {
            (self.trying, self.hold_s) = (false, HOLD_S);
        }
        self.window.push(dt_ms);
        self.span_s += dt_ms / 1000.0;
        if self.span_s < WINDOW_S {
            return None;
        }
        let mut w = std::mem::take(&mut self.window);
        self.span_s = 0.0;
        w.sort_by(f32::total_cmp);
        let median = w[w.len() / 2];
        self.best_ms = if self.best_ms > 0.0 { self.best_ms.min(median) } else { median };
        if !(14.0..LATE_MS).contains(&self.best_ms) {
            return None; // not a 60 Hz screen (or a browser that already saves power at 30)
        }
        let late = w.iter().filter(|d| **d > LATE_MS).count() as f32 / w.len() as f32;
        self.bad = if late >= LATE_SHARE { self.bad + 1 } else { 0 };
        if self.bad < if self.trying { 1 } else { BAD_WINDOWS } {
            return None;
        }
        if self.trying {
            self.hold_s = (self.hold_s * 2.0).min(HOLD_MAX_S);
        }
        self.switch(true);
        Some(format!("{:.0} % of frames late: even half rate for {:.0} s", late * 100.0, self.hold_s))
    }

    fn switch(&mut self, half: bool) {
        (self.half, self.since_s, self.span_s, self.bad, self.trying) = (half, 0.0, 0.0, 0, false);
        self.window.clear();
    }
}

/// State and history for the report (`frame_pace`).
#[derive(Resource, Default)]
pub(crate) struct PaceState {
    pacer: Pacer,
    mode: FramePace,
    set: bool,
    settle_s: f32,
    log: Vec<String>,
}

impl PaceState {
    pub fn to_json(&self) -> Value {
        json!({ "mode": format!("{:?}", self.mode).to_lowercase(), "half": self.set, "best_ms": self.pacer.best_ms, "log": self.log })
    }
}

fn mode(cfg: &RunConfig, game: FramePace) -> FramePace {
    if cfg.deterministic() {
        return FramePace::Full;
    }
    match cfg.get("pace").as_deref() {
        Some("auto") => FramePace::Auto,
        Some("full") => FramePace::Full,
        Some("half") => FramePace::Half,
        _ if !cfg.governor || cfg.knobs.is_some() => FramePace::Full,
        _ => game,
    }
}

fn pace(cfg: Res<RunConfig>, game: Option<Res<FramePace>>, ready: Res<SceneReady>, time: Res<Time<Real>>, gov: Res<QualityGovernor>, mut divisor: ResMut<FrameDivisor>, mut s: ResMut<PaceState>) {
    let aims_30 = gov.profile().target_fps < 45.0;
    s.mode = mode(&cfg, game.map_or(default(), |g| *g));
    if !ready.0 {
        return;
    }
    let dt = time.delta_secs();
    if s.settle_s < SETTLE_S {
        s.settle_s += dt;
    }
    let half = match s.mode {
        FramePace::Full => false,
        FramePace::Half => true,
        FramePace::Auto if s.settle_s < SETTLE_S || !aims_30 => false,
        FramePace::Auto => {
            if let Some(why) = s.pacer.frame(dt * 1000.0) {
                let line = format!("{:.0} ms: {} ({why})", web::now(), if s.pacer.half { "half" } else { "full" });
                info!("frame pace {line}");
                if s.log.len() < 40 {
                    s.log.push(line);
                }
            }
            s.pacer.half
        }
    };
    if half != s.set {
        s.set = half;
        divisor.0 = if half && !aims_30 { 2.0 } else { 1.0 };
        web::set_pace(if half { HALF_MS } else { 0.0 });
    }
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<PaceState>().add_systems(PreUpdate, pace);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds `secs` of frames, every `n`-th of them late (0 = none); the changes.
    fn run(p: &mut Pacer, secs: f32, n: usize) -> Vec<bool> {
        let (mut t, mut k, mut out) = (0.0, 0usize, vec![]);
        while t < secs * 1000.0 {
            k += 1;
            let dt = if p.half || (n > 0 && k % n == 0) { 33.4 } else { 16.7 };
            t += dt;
            if p.frame(dt).is_some() {
                out.push(p.half);
            }
        }
        out
    }

    #[test]
    fn even_frames_and_rare_misses_keep_the_full_rate() {
        let mut p = Pacer::default();
        assert!(run(&mut p, 120.0, 0).is_empty());
        assert!(run(&mut p, 120.0, 20).is_empty()); // 5 %: what a cool phone does
    }

    #[test]
    fn a_short_burst_is_not_heat() {
        let mut p = Pacer::default();
        run(&mut p, 5.1, 0);
        assert!(run(&mut p, 5.0, 3).is_empty());
        assert!(run(&mut p, 30.0, 0).is_empty());
    }

    #[test]
    fn heat_drops_the_rate_and_tries_get_rarer() {
        let mut p = Pacer::default();
        assert_eq!(run(&mut p, 11.5, 4), [true]);
        // still hot: 90 s, a try, 180 s, a try, 360 s, a try
        let c = run(&mut p, 700.0, 4);
        assert_eq!(c.iter().filter(|h| !**h).count(), 3, "{c:?}");
        assert!(p.half && p.hold_s == HOLD_MAX_S);
    }

    #[test]
    fn a_cool_phone_gets_its_rate_back() {
        let mut p = Pacer::default();
        run(&mut p, 11.5, 4);
        assert_eq!(run(&mut p, 200.0, 0), [false]);
        assert!(!p.trying && p.hold_s == HOLD_S);
    }

    #[test]
    fn other_screens_and_gaps_are_left_alone() {
        let mut p = Pacer::default();
        for k in 0..20_000 {
            assert!(p.frame(if k % 3 == 0 { 16.6 } else { 8.3 }).is_none()); // 120 Hz
        }
        let mut p = Pacer::default();
        for _ in 0..2_000 {
            assert!(p.frame(33.3).is_none()); // low power mode: the browser itself draws at 30
        }
        let mut p = Pacer::default();
        assert!((0..100).all(|_| p.frame(5_000.0).is_none()));
    }

    #[test]
    fn pinned_runs_draw_at_the_full_rate() {
        let m = |q: &str| mode(&RunConfig::from_query(q), FramePace::Auto);
        assert_eq!([m(""), m("gov=0"), m("knobs=res:0.5"), m("pose=a&pace=half"), m("gov=0&pace=half"), m("pace=full")], [FramePace::Auto, FramePace::Full, FramePace::Full, FramePace::Full, FramePace::Half, FramePace::Full]);
    }
}
