//! `we-quality` — engine layer L3: device profiles, budgets, GPU timing, the quality governor and the
//! budget report. The agent answers "done for the iPhone 15 profile; here is what was replaced and how much
//! it differs" from this crate's report instead of guessing.
//!
//! * [`profile`] — `profiles/*.ron`: budgets, knob ranges, degrade ladder, provenance of every number.
//! * [`governor`] — pure controller (hysteresis, fast-down/slow-up, failure backoff, thermal detection).
//! * [`physics`] — physics CPU budget and knob ladder (substeps, iterations, deformables, step rate).
//! * [`budget`] — run report + dist sizes vs profile → pass/fail with `WE-05xx` codes (`we budget`).
//! * [`profile_report`] — `we report --profile`: substitutions vs max quality (bytes, ms, FLIP) + verdict.
//! * [`report`] — JSON fields added to the page's final report (`gpu_ms`, `governor`).
//! * `plugin` (feature `bevy`) — [`plugin::QualityPlugin`]: GPU timestamp timing + governor runtime.

pub mod budget;
pub mod codes;
pub mod governor;
pub mod physics;
pub mod profile;
pub mod profile_report;
pub mod report;
pub mod stats;

#[cfg(feature = "bevy")]
pub mod blit;
#[cfg(feature = "bevy")]
pub mod gpu_timing;
#[cfg(feature = "bevy")]
pub mod plugin;
#[cfg(feature = "bevy")]
pub mod upscale;

pub use governor::{Decision, DecisionKind, FrameSample, Governor, Source};
pub use profile::{DeviceProfile, FogQuality, Knob, Knobs, ShadowFilter, Step, Upscale};

/// Content stamp of the engine sources this crate was compiled from (`WE_ENGINE_REV`, set by `we build`;
/// reading it makes cargo recompile the crate when it changes, even in a target dir shared by several
/// checkouts — docs/decisions/0016-water-cost.md). `"unstamped"` = built by plain cargo.
pub const ENGINE_REV: &str = match option_env!("WE_ENGINE_REV") {
    Some(v) => v,
    None => "unstamped",
};
