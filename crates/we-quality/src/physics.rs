//! Physics budget and governor: CPU milliseconds of the physics step per frame vs the profile's
//! `physics.budget_ms`, and a ladder of physics knobs (XPBD substeps, Rapier solver iterations, max
//! simulated deformables, freeze distance, step rate) walked like the GPU governor walks the render ladder.
//!
//! Pure logic (no Bevy): feed one [`PhysicsGovernor::sample`] per frame with the physics ms of that frame,
//! read [`PhysicsGovernor::knobs`]. Rules: p95 over a window > budget → one rung down (cooldown); p95 <
//! budget × `up_ratio` for `up_hold_s` → one rung up (hold doubles after an upgrade that failed within
//! `fail_window_s`). Every change is a [`PhysicsDecision`].

use crate::stats::Rolling;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Physics knobs (what the governor turns). Level 0 = the profile's `start`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhysicsKnobs {
    /// Fixed simulation rate, Hz (rigid and deformable). Rendering interpolates between steps.
    pub step_hz: f32,
    /// XPBD substeps per step for deformables and cloth (Macklin et al. 2019, "Small Steps").
    pub substeps: u32,
    /// Rapier solver iterations per step (rigid bodies).
    pub solver_iterations: u32,
    /// Deformables simulated at once (nearest to the camera first); the rest keep their shape and wait.
    pub max_deformables: u32,
    /// Bodies farther than this from the camera are put to sleep / not stepped, m.
    pub freeze_distance: f32,
}

impl Default for PhysicsKnobs {
    fn default() -> Self {
        PhysicsKnobs { step_hz: 60.0, substeps: 10, solver_iterations: 4, max_deformables: 8, freeze_distance: 80.0 }
    }
}

impl PhysicsKnobs {
    pub fn to_json(&self) -> Value {
        json!({ "step_hz": self.step_hz, "substeps": self.substeps, "solver_iterations": self.solver_iterations,
                "max_deformables": self.max_deformables, "freeze_distance": self.freeze_distance })
    }
}

/// One rung of the physics ladder (each one is cheaper than the previous state).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum PhysicsStep {
    Substeps(u32),
    SolverIterations(u32),
    MaxDeformables(u32),
    FreezeDistance(f32),
    StepHz(f32),
}

/// `physics:` section of a device profile. Missing in a `.ron` = these defaults (desktop-ish).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhysicsProfile {
    /// CPU ms per frame the physics step may take (p95).
    pub budget_ms: f32,
    pub start: PhysicsKnobs,
    pub ladder: Vec<PhysicsStep>,
    /// Step up when p95 < budget × `up_ratio` for `up_hold_s`.
    pub up_ratio: f32,
    pub up_hold_s: f32,
    pub down_cooldown_s: f32,
    pub fail_window_s: f32,
    /// Frames in the p95 window.
    pub window_frames: usize,
}

impl Default for PhysicsProfile {
    fn default() -> Self {
        PhysicsProfile {
            budget_ms: 4.0,
            start: PhysicsKnobs::default(),
            ladder: vec![
                PhysicsStep::Substeps(8),
                PhysicsStep::MaxDeformables(6),
                PhysicsStep::Substeps(6),
                PhysicsStep::FreezeDistance(50.0),
                PhysicsStep::SolverIterations(2),
                PhysicsStep::MaxDeformables(3),
                PhysicsStep::Substeps(4),
                PhysicsStep::StepHz(30.0),
                PhysicsStep::FreezeDistance(30.0),
                PhysicsStep::MaxDeformables(1),
            ],
            up_ratio: 0.5,
            up_hold_s: 3.0,
            down_cooldown_s: 1.0,
            fail_window_s: 6.0,
            window_frames: 60,
        }
    }
}

impl PhysicsProfile {
    pub fn knobs_at(&self, level: usize) -> PhysicsKnobs {
        let mut k = self.start.clone();
        for s in self.ladder.iter().take(level) {
            match *s {
                PhysicsStep::Substeps(v) => k.substeps = v,
                PhysicsStep::SolverIterations(v) => k.solver_iterations = v,
                PhysicsStep::MaxDeformables(v) => k.max_deformables = v,
                PhysicsStep::FreezeDistance(v) => k.freeze_distance = v,
                PhysicsStep::StepHz(v) => k.step_hz = v,
            }
        }
        k
    }

    /// Start values sane, every rung strictly cheaper than the state before it.
    pub fn validate(&self) -> Result<(), String> {
        let s = &self.start;
        if !(self.budget_ms > 0.0) {
            return Err("physics.budget_ms must be > 0".into());
        }
        if !(10.0..=240.0).contains(&s.step_hz) || s.substeps == 0 || s.solver_iterations == 0 || !(s.freeze_distance > 0.0) {
            return Err(format!("physics.start out of range: {s:?} (step_hz 10..240, substeps/iterations >= 1)"));
        }
        let mut k = s.clone();
        for (i, st) in self.ladder.iter().enumerate() {
            let ok = match *st {
                PhysicsStep::Substeps(v) => v >= 1 && v < k.substeps,
                PhysicsStep::SolverIterations(v) => v >= 1 && v < k.solver_iterations,
                PhysicsStep::MaxDeformables(v) => v < k.max_deformables,
                PhysicsStep::FreezeDistance(v) => v > 0.0 && v < k.freeze_distance,
                PhysicsStep::StepHz(v) => v >= 10.0 && v < k.step_hz,
            };
            if !ok {
                return Err(format!("physics.ladder[{i}] {st:?} does not degrade from {k:?}"));
            }
            k = self.knobs_at(i + 1);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PhysicsDecision {
    pub t_s: f64,
    pub kind: &'static str,
    pub level_from: usize,
    pub level_to: usize,
    pub knobs: Value,
    pub p95_ms: f32,
    pub budget_ms: f32,
}

impl PhysicsDecision {
    pub fn line(&self) -> String {
        format!("physics {} {}→{} (p95 {:.2} ms vs {:.2} ms) {}", self.kind, self.level_from, self.level_to, self.p95_ms, self.budget_ms, self.knobs)
    }
}

/// The controller. `enabled = false` (`?gov=0`) keeps level 0.
#[derive(Debug, Clone)]
pub struct PhysicsGovernor {
    pub profile: PhysicsProfile,
    pub enabled: bool,
    level: usize,
    window: Rolling,
    last_down_t: f64,
    last_up_t: f64,
    under_since: Option<f64>,
    hold_mult: Vec<f32>,
    settle: usize,
    pub log: Vec<PhysicsDecision>,
}

impl PhysicsGovernor {
    pub fn new(profile: PhysicsProfile) -> Self {
        let n = profile.ladder.len();
        PhysicsGovernor {
            window: Rolling::new(profile.window_frames.max(8)),
            profile,
            enabled: true,
            level: 0,
            last_down_t: f64::NEG_INFINITY,
            last_up_t: f64::NEG_INFINITY,
            under_since: None,
            hold_mult: vec![1.0; n + 1],
            settle: 0,
            log: vec![],
        }
    }

    pub fn level(&self) -> usize {
        self.level
    }
    pub fn max_level(&self) -> usize {
        self.profile.ladder.len()
    }
    pub fn knobs(&self) -> PhysicsKnobs {
        self.profile.knobs_at(self.level)
    }
    pub fn p95(&self) -> Option<f32> {
        self.window.p95()
    }

    /// Pins a level (`?physlevel=N`).
    pub fn set_level(&mut self, level: usize) {
        self.level = level.min(self.max_level());
        self.window.clear();
    }

    /// One frame: `t_s` page time in seconds, `ms` CPU time physics took this frame. Returns a decision if
    /// the level changed.
    pub fn sample(&mut self, t_s: f64, ms: f32) -> Option<PhysicsDecision> {
        if !self.enabled {
            return None;
        }
        if self.settle > 0 {
            self.settle -= 1;
            return None;
        }
        self.window.push(ms);
        if self.window.len() < self.window.cap() / 2 {
            return None;
        }
        let p95 = self.window.p95()?;
        let budget = self.profile.budget_ms;
        if p95 > budget && self.level < self.max_level() && t_s - self.last_down_t >= self.profile.down_cooldown_s as f64 {
            if t_s - self.last_up_t < self.profile.fail_window_s as f64 {
                self.hold_mult[self.level] *= 2.0;
            }
            return Some(self.change(t_s, self.level + 1, "down", p95));
        }
        if p95 < budget * self.profile.up_ratio && self.level > 0 && self.window.is_full() {
            let since = *self.under_since.get_or_insert(t_s);
            let hold = self.profile.up_hold_s * self.hold_mult[self.level - 1];
            if t_s - since >= hold as f64 {
                return Some(self.change(t_s, self.level - 1, "up", p95));
            }
        } else {
            self.under_since = None;
        }
        None
    }

    fn change(&mut self, t_s: f64, to: usize, kind: &'static str, p95: f32) -> PhysicsDecision {
        let d = PhysicsDecision {
            t_s,
            kind,
            level_from: self.level,
            level_to: to,
            knobs: self.profile.knobs_at(to).to_json(),
            p95_ms: (p95 * 1000.0).round() / 1000.0,
            budget_ms: self.profile.budget_ms,
        };
        if kind == "down" {
            self.last_down_t = t_s;
        } else {
            self.last_up_t = t_s;
        }
        self.level = to;
        self.under_since = None;
        self.window.clear();
        self.settle = 10;
        if self.log.len() < 256 {
            self.log.push(d.clone());
        }
        d
    }

    pub fn to_json(&self) -> Value {
        json!({ "level": self.level, "max_level": self.max_level(), "budget_ms": self.profile.budget_ms,
                "p95_ms": self.p95(), "knobs": self.knobs().to_json(), "decisions": self.log, "enabled": self.enabled })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_ladder_degrades() {
        let p = PhysicsProfile::default();
        p.validate().unwrap();
        let last = p.knobs_at(p.ladder.len());
        assert!(last.substeps < p.start.substeps && last.step_hz < p.start.step_hz && last.max_deformables < p.start.max_deformables);
    }

    #[test]
    fn rejects_non_degrading() {
        let mut p = PhysicsProfile::default();
        p.ladder.insert(0, PhysicsStep::Substeps(20));
        assert!(p.validate().is_err());
    }

    #[test]
    fn steps_down_over_budget_and_back_up() {
        let mut g = PhysicsGovernor::new(PhysicsProfile::default());
        let mut t = 0.0;
        let mut downs = 0;
        for _ in 0..600 {
            t += 1.0 / 60.0;
            if let Some(d) = g.sample(t, 9.0) {
                assert_eq!(d.kind, "down");
                downs += 1;
            }
        }
        assert!(downs >= 3, "downs {downs}");
        let lvl = g.level();
        for _ in 0..2000 {
            t += 1.0 / 60.0;
            g.sample(t, 0.5);
        }
        assert!(g.level() < lvl);
        assert!(g.log.iter().any(|d| d.kind == "up"));
    }

    #[test]
    fn disabled_holds_level() {
        let mut g = PhysicsGovernor::new(PhysicsProfile::default());
        g.enabled = false;
        for i in 0..500 {
            assert!(g.sample(i as f64 / 60.0, 50.0).is_none());
        }
        assert_eq!(g.level(), 0);
    }
}
