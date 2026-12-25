//! Governor against a simulated GPU: ms = (base + k·pixels·msaa + m·triangles + shadows + fog·pixels) · load
//! · thermal · noise. Checks convergence, no oscillation, recovery, ranges, thermal detection, fallbacks.

use we_quality::profile::{DeviceProfile, FogQuality, Knobs};
use we_quality::{DecisionKind, FrameSample, Governor};

/// Deterministic xorshift noise.
struct Rng(u64);
impl Rng {
    fn f(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

struct Sim {
    /// Native panel megapixels.
    native_mpx: f32,
    /// Scene load multiplier (the demo's `?load=N` dial).
    load: f32,
    /// Thermal: starts at `thermal_t0` s, ramps to ×`thermal_max` over `thermal_ramp` s.
    thermal_t0: f32,
    thermal_ramp: f32,
    thermal_max: f32,
    noise: f32,
    /// Share of frames 30 % slower (default 2 %).
    spikes: f32,
    rng: Rng,
    t: f32,
    /// GPU timing available?
    gpu: bool,
    vsync_ms: f32,
    /// GPU timestamps arrive this many frames late (readback): the governor sees the cost of older knobs.
    lag: usize,
    /// Share of frames not timed (every timer slot still in flight).
    untimed: f32,
    /// The engine before ADR 0024: every frame fed the newest GPU sample (repeated while none arrived), untagged.
    feed_last: bool,
    /// (frames until it arrives, ms, epoch)
    queue: std::collections::VecDeque<(usize, f32, u64)>,
    last_seen: Option<f32>,
    /// Time of frames without a readback, given to the next sample.
    carry: f32,
}

impl Sim {
    fn new(p: &DeviceProfile, load: f32) -> Sim {
        Sim {
            native_mpx: (p.display.width * p.display.height) as f32 / 1e6,
            load,
            thermal_t0: f32::INFINITY,
            thermal_ramp: 30.0,
            thermal_max: 1.0,
            noise: 0.08,
            spikes: 0.02,
            rng: Rng(0x9e3779b97f4a7c15),
            t: 0.0,
            gpu: true,
            vsync_ms: 1000.0 / p.display.refresh_hz as f32,
            lag: 0,
            untimed: 0.0,
            feed_last: false,
            queue: Default::default(),
            last_seen: None,
            carry: 0.0,
        }
    }

    fn gpu_ms(&mut self, k: &Knobs) -> f32 {
        let mpx = self.native_mpx * k.resolution_scale * k.resolution_scale;
        let msaa = if k.msaa > 1 { 1.3 } else { 1.0 };
        let px = 5.0 * mpx * msaa; // 5 ms per Mpx (lit, fogless)
        let tris = 6.0 / k.cluster_lod_px; // 6 ms of geometry at 1 px, halves per LOD doubling
        let shadows = 1.2 * (k.shadow_map_size as f32 / 1024.0).powi(2) * k.shadow_cascades as f32;
        let fog = match k.fog {
            FogQuality::Off => 0.0,
            FogQuality::Low => 0.6,
            FogQuality::Medium => 1.5,
            FogQuality::High => 3.0,
        } * mpx;
        // planar mirror slot + glass copy + probe sampling (docs/decisions/0011-reflections.md)
        let refl = match k.reflections {
            FogQuality::Off | FogQuality::Low => 0.1,
            FogQuality::Medium => 0.6,
            FogQuality::High => 1.2,
        } * mpx;
        let thermal = if self.t < self.thermal_t0 {
            1.0
        } else {
            1.0 + (self.thermal_max - 1.0) * ((self.t - self.thermal_t0) / self.thermal_ramp).min(1.0)
        };
        let n = 1.0 + self.noise * (self.rng.f() * 2.0 - 1.0) + if self.rng.f() < self.spikes { 0.3 } else { 0.0 }; // 2% spikes
        (1.0 + px + tris + shadows + fog + refl) * self.load * thermal * n
    }

    /// One frame rendered with `k` at governor epoch `epoch`: the samples the engine feeds the governor
    /// (`we_quality::plugin::govern`: one per GPU readback that arrived this frame, the frame's time on the first;
    /// none = time carried to the next frame).
    fn frame(&mut self, k: &Knobs, epoch: u64) -> Vec<FrameSample> {
        let g = self.gpu_ms(k);
        // frame interval: GPU (+1 ms CPU overlap slack) rounded up to vsync
        let f = ((g + 1.0) / self.vsync_ms).ceil().max(1.0) * self.vsync_ms;
        self.t += f / 1000.0;
        if self.untimed <= 0.0 || self.rng.f() >= self.untimed {
            self.queue.push_back((self.lag, g, epoch));
        }
        let arrived: Vec<(f32, u64)> = self.queue.iter().filter(|q| q.0 == 0).map(|q| (q.1, q.2)).collect();
        self.queue.retain(|q| q.0 > 0);
        for q in self.queue.iter_mut() {
            q.0 -= 1;
        }
        let dt = f / 1000.0;
        if !self.gpu {
            return vec![FrameSample { dt_s: dt, gpu_ms: None, frame_ms: f, gpu_epoch: None }];
        }
        if self.feed_last {
            if let Some(a) = arrived.last() {
                self.last_seen = Some(a.0);
            }
            return vec![FrameSample { dt_s: dt, gpu_ms: self.last_seen.or(Some(g)), frame_ms: f, gpu_epoch: None }];
        }
        if arrived.is_empty() {
            self.carry += dt;
            return vec![];
        }
        let dt = dt + std::mem::take(&mut self.carry);
        arrived
            .iter()
            .enumerate()
            .map(|(i, a)| FrameSample { dt_s: if i == 0 { dt } else { 0.0 }, gpu_ms: Some(a.0), frame_ms: f, gpu_epoch: Some(a.1) })
            .collect()
    }
}

fn run(gov: &mut Governor, sim: &mut Sim, secs: f32, mut each: impl FnMut(&Governor, &FrameSample)) {
    let end = sim.t + secs;
    while sim.t < end {
        let k = gov.knobs().clone();
        for s in sim.frame(&k, gov.epoch()) {
            gov.tick(s);
            each(gov, &s);
        }
    }
}

fn changes_after(gov: &Governor, t: f64) -> usize {
    gov.decisions().iter().filter(|d| d.t_s > t && matches!(d.kind, DecisionKind::Up | DecisionKind::Down)).count()
}

fn p95_of(v: &mut [f32]) -> f32 {
    v.sort_by(f32::total_cmp);
    v[((v.len() - 1) as f32 * 0.95) as usize]
}

#[test]
fn converges_under_budget_from_heavy_load() {
    for id in ["iphone-11", "iphone-15", "mac-m1", "android-mid"] {
        let p = DeviceProfile::load(id).unwrap();
        let budget = p.gpu_budget_ms;
        let mut gov = Governor::new(p.clone());
        let mut sim = Sim::new(&p, 1.0);
        // find a load that is ~1.8x over budget at full quality but fits at the deepest rung
        let full = (0..200).map(|_| sim.gpu_ms(&p.knobs_at(0))).sum::<f32>() / 200.0;
        let deep = (0..200).map(|_| sim.gpu_ms(&p.knobs_at(p.ladder_len()))).sum::<f32>() / 200.0;
        sim.load = (1.8 * budget / full).min(0.7 * budget / deep);
        assert!(sim.load * full > budget * 1.2, "{id}: test load must start over budget");
        let mut first_ok = None;
        run(&mut gov, &mut sim, 30.0, |g, _| {
            if first_ok.is_none() && g.p95().is_some_and(|x| x <= budget) && g.level() > 0 {
                first_ok = Some(g.time_s());
            }
        });
        let t_ok = first_ok.unwrap_or_else(|| panic!("{id}: never under budget; log {:#?}", gov.decisions()));
        assert!(t_ok < 15.0, "{id}: converged only after {t_ok:.1} s");
        // then it stays: p95 over the next 60 s of GPU samples under budget
        let mut gpu = vec![];
        run(&mut gov, &mut sim, 60.0, |_, s| gpu.push(s.gpu_ms.unwrap()));
        let p95 = p95_of(&mut gpu);
        assert!(p95 <= budget * 1.02, "{id}: steady p95 {p95:.1} > budget {budget}");
        // and does not give up more than needed: one rung better would be over budget's up threshold
        if gov.level() == gov.max_level() {
            // a short ladder (iphone-11 has 7 rungs, ADR 0021) may need its deepest rung: only if the one above is over budget
            let above = (0..200).map(|_| sim.gpu_ms(&p.knobs_at(gov.max_level() - 1))).sum::<f32>() / 200.0;
            // mean cost here vs the step-up threshold on p95 (hysteresis band): staying down is right when the rung
            // above sits in or over the band
            let up_th = budget * p.governor.up_ratio;
            assert!(above > up_th, "{id}: took the deepest rung although rung {} is well under the up threshold ({above:.1} <= {up_th:.1} ms)", gov.max_level() - 1);
        }
        eprintln!("{id}: load {:.2}, converged at {t_ok:.1} s to rung {}/{}, steady p95 {p95:.1}/{budget} ms", sim.load, gov.level(), gov.max_level());
    }
}

#[test]
fn no_oscillation_across_load_sweep() {
    let p = DeviceProfile::load("iphone-15").unwrap();
    let mut worst = (0usize, 0.0f32);
    let mut load = 0.3f32;
    while load <= 3.0 {
        let mut gov = Governor::new(p.clone());
        let mut sim = Sim::new(&p, load);
        sim.rng = Rng(0x1234_5678 ^ (load * 1000.0) as u64);
        run(&mut gov, &mut sim, 60.0, |_, _| {});
        let t0 = gov.time_s();
        run(&mut gov, &mut sim, 240.0, |_, _| {});
        let n = changes_after(&gov, t0);
        if n > worst.0 {
            worst = (n, load);
        }
        assert!(n <= 3, "load {load:.2}: {n} level changes in 240 s steady state (oscillation): {:#?}", gov.decisions().iter().map(|d| d.line()).collect::<Vec<_>>());
        load += 0.05;
    }
    eprintln!("worst steady-state changes in 240 s: {} at load {:.2}", worst.0, worst.1);
}

#[test]
fn recovers_quality_when_load_drops() {
    let p = DeviceProfile::load("iphone-15").unwrap();
    let mut gov = Governor::new(p.clone());
    let mut sim = Sim::new(&p, 2.5);
    run(&mut gov, &mut sim, 40.0, |_, _| {});
    let heavy_level = gov.level();
    assert!(heavy_level >= 4, "heavy load should push several rungs down, got {heavy_level}");
    sim.load = 0.4;
    let t_drop = gov.time_s();
    let mut back_at = None;
    run(&mut gov, &mut sim, 120.0, |g, _| {
        if back_at.is_none() && g.level() == 0 {
            back_at = Some(g.time_s() - t_drop);
        }
    });
    let back = back_at.unwrap_or_else(|| panic!("never recovered to rung 0, at {}: {:#?}", gov.level(), gov.decisions().iter().map(|d| d.line()).collect::<Vec<_>>()));
    // slow up: one rung per up_hold_s (3 s) plus window refill — but it must get there
    assert!(back < 90.0, "recovery took {back:.1} s");
    assert!(back > 3.0, "recovery too fast ({back:.1} s): no hold");
    eprintln!("recovered from rung {heavy_level} to 0 in {back:.1} s");
}

#[test]
fn never_leaves_profile_ranges() {
    for (id, _) in we_quality::profile::BUILTIN {
        let p = DeviceProfile::load(id).unwrap();
        let mut gov = Governor::new(p.clone());
        let mut sim = Sim::new(&p, 1.0);
        let mut rng = Rng(42);
        for _ in 0..40 {
            sim.load = 0.1 + rng.f() * 6.0;
            run(&mut gov, &mut sim, 5.0, |g, _| {
                assert!(g.level() <= g.max_level());
                assert!(g.profile().in_range(g.knobs()), "{id}: {:?}", g.knobs());
            });
        }
    }
}

#[test]
fn saturates_and_reports_when_scene_is_too_heavy() {
    let p = DeviceProfile::load("iphone-11").unwrap();
    let mut gov = Governor::new(p.clone());
    let mut sim = Sim::new(&p, 20.0);
    run(&mut gov, &mut sim, 30.0, |_, _| {});
    assert_eq!(gov.level(), gov.max_level());
    assert!(gov.decisions().iter().any(|d| d.kind == DecisionKind::Saturated));
}

#[test]
fn detects_thermal_rise_at_fixed_settings() {
    let p = DeviceProfile::load("iphone-15").unwrap();
    let mut gov = Governor::new(p.clone());
    let mut sim = Sim::new(&p, 1.0);
    // best quality fits at ~60% of budget; throttling then raises it ×1.35 (still under budget, so only the
    // fixed-settings detector can notice)
    let full = (0..200).map(|_| sim.gpu_ms(&p.knobs_at(0))).sum::<f32>() / 200.0;
    sim.load = 0.6 * p.gpu_budget_ms / full;
    run(&mut gov, &mut sim, 40.0, |_, _| {});
    assert_eq!(gov.thermal_events(), 0, "no thermal at constant load: {:#?}", gov.decisions());
    sim.thermal_t0 = sim.t;
    sim.thermal_ramp = 20.0;
    sim.thermal_max = 1.35;
    let level = gov.level();
    assert_eq!(level, 0);
    run(&mut gov, &mut sim, 60.0, |_, _| {});
    let th: Vec<_> = gov.decisions().iter().filter(|d| d.kind == DecisionKind::Thermal).collect();
    assert!(!th.is_empty(), "thermal not detected; level {level}->{} {:#?}", gov.level(), gov.decisions().iter().map(|d| d.line()).collect::<Vec<_>>());
    eprintln!("{}", th[0].line());
    // HoldUpgrades: no upgrades inside the hold window
    let t_th = th[0].t_s;
    assert!(!gov.decisions().iter().any(|d| d.kind == DecisionKind::Up && d.t_s > t_th && d.t_s < t_th + p.thermal.hold_s as f64));
}

#[test]
fn falls_back_to_frame_interval_without_gpu_timing() {
    let p = DeviceProfile::load("iphone-15").unwrap();
    let mut gov = Governor::new(p.clone());
    let mut sim = Sim::new(&p, 2.0);
    sim.gpu = false;
    run(&mut gov, &mut sim, 40.0, |_, _| {});
    let d = gov.decisions();
    assert_eq!(d[0].kind, DecisionKind::Source);
    assert!(d[0].reason.contains("unavailable"));
    assert!(gov.level() > 0, "should step down on missed vsyncs");
    let mut f = vec![];
    run(&mut gov, &mut sim, 30.0, |_, s| f.push(s.frame_ms));
    assert!(p95_of(&mut f) <= p.frame_budget_ms * 1.25, "frame p95 {}", p95_of(&mut f));
}

#[test]
fn decisions_name_knobs_old_and_new() {
    let p = DeviceProfile::load("iphone-15").unwrap();
    let mut gov = Governor::new(p.clone());
    let mut sim = Sim::new(&p, 2.0);
    run(&mut gov, &mut sim, 20.0, |_, _| {});
    let d = gov.decisions().iter().find(|d| d.kind == DecisionKind::Down).unwrap();
    assert_eq!(d.level_from, 0);
    assert_eq!(d.changes[0].knob, "resolution_scale");
    assert_eq!(d.changes[0].from, serde_json::json!(0.67));
    assert!(d.p95_ms > d.budget_ms);
    let j = gov.to_json();
    assert!(j["vs_start"]["pixel_ratio"].as_f64().unwrap() < 1.0);
    assert!(j["decisions"].as_array().unwrap().len() >= 2);
    eprintln!("{}", d.line());
}

#[test]
fn disabled_governor_only_measures() {
    let p = DeviceProfile::load("iphone-15").unwrap();
    let mut gov = Governor::new(p.clone());
    gov.enabled = false;
    let mut sim = Sim::new(&p, 3.0);
    run(&mut gov, &mut sim, 10.0, |_, _| {});
    assert_eq!(gov.level(), 0);
    assert!(gov.p95().unwrap() > p.gpu_budget_ms);
}

#[test]
fn msaa_frozen_after_warmup_other_knobs_carry_the_load() {
    for id in ["iphone-11", "iphone-15", "mac-m1"] {
        let p = DeviceProfile::load(id).unwrap();
        let budget = p.gpu_budget_ms;
        let start_msaa = p.knobs_at(0).msaa;
        let mut gov = Governor::new(p.clone());
        let mut sim = Sim::new(&p, 1.0);
        let full = (0..200).map(|_| sim.gpu_ms(&p.knobs_at(0))).sum::<f32>() / 200.0;
        let deep = (0..200).map(|_| sim.gpu_ms(&p.knobs_at(p.ladder_len()))).sum::<f32>() / 200.0;
        // heavy enough that an unlocked governor would reach the MSAA rung
        sim.load = (2.2 * budget / full).min(0.6 * budget / deep);
        gov.lock_msaa("test: warm-up over");
        assert!(gov.lock_msaa("again").is_none());
        run(&mut gov, &mut sim, 60.0, |g, _| assert_eq!(g.knobs().msaa, start_msaa, "{id}: msaa changed after lock"));
        assert!(gov.decisions().iter().any(|d| d.kind == DecisionKind::Lock));
        // every down/up still changes something, and the load is carried by the rest
        for d in gov.decisions().iter().filter(|d| matches!(d.kind, DecisionKind::Up | DecisionKind::Down)) {
            assert!(!d.changes.is_empty(), "{id}: empty step {}", d.line());
            assert!(d.changes.iter().all(|c| c.knob != "msaa"), "{id}: {}", d.line());
        }
        let mut gpu = vec![];
        run(&mut gov, &mut sim, 30.0, |_, s| gpu.push(s.gpu_ms.unwrap()));
        let p95 = p95_of(&mut gpu);
        eprintln!("{id}: msaa {start_msaa}x frozen, rung {}/{}, steady p95 {p95:.1}/{budget} ms", gov.level(), gov.max_level());
        assert!(p95 <= budget * 1.1 || gov.level() == gov.max_level(), "{id}: p95 {p95:.1} over budget {budget} with levels left");
    }
}

#[test]
fn heavy_warmup_drops_msaa_once_then_frozen() {
    let p = DeviceProfile::load("iphone-15").unwrap();
    let min = *p.knobs.msaa.iter().min().unwrap();
    let mut gov = Governor::new(p.clone());
    let d = gov.decide_msaa(true, "test: heavy").unwrap();
    assert_eq!(gov.knobs().msaa, min);
    assert!(d.changes.iter().any(|c| c.knob == "msaa"), "{}", d.line());
    let mut sim = Sim::new(&p, 3.0);
    run(&mut gov, &mut sim, 40.0, |g, _| assert_eq!(g.knobs().msaa, min));
}

/// ADR 0022 "left": B2 on Mac Chrome started ~4x over budget (MSAA dropped at the veil), the 2-rungs-at-a-time descent
/// overshot to a deep rung and climbing back is one rung per 3 s, so a 5 s run ended rungs too low. Cause: GPU
/// readback lags the knobs (Chrome under load: ~6 frames, 28 % of frames untimed) and the engine fed the newest sample
/// every frame, so the window after a change still held the old rung's heavy frames. Now samples carry the knob epoch
/// (stale ones dropped: `stale_samples_of_the_old_rung_do_not_step_further`) and a window over budget in every
/// sample decides early. `SIM_FEED_LAST=1` feeds the newest sample every frame, untagged, as before.
#[test]
fn heavy_start_descends_without_overshoot() {
    let p = DeviceProfile::load("mac-m1").unwrap();
    let budget = p.gpu_budget_ms;
    let old = std::env::var("SIM_FEED_LAST").is_ok();
    for (lag, over) in [(0usize, 4.0f32), (6, 4.0), (6, 2.5), (10, 4.0), (6, 1.4)] {
        let mut gov = Governor::new(p.clone());
        gov.decide_msaa(true, "test: heavy at the veil");
        let mut sim = Sim::new(&p, 1.0);
        sim.vsync_ms = 1000.0 / 120.0;
        sim.lag = lag;
        sim.untimed = 0.28;
        sim.feed_last = old;
        sim.spikes = 0.0; // the descent alone (spikes near the budget step further down by design)
        let c0 = {
            let mut k = p.knobs_at(0);
            k.msaa = 1;
            (0..400).map(|_| sim.gpu_ms(&k)).sum::<f32>() / 400.0
        };
        sim.load = over * budget / c0;
        // the best rung whose p95 over 600 frames fits the budget, and the best one that fits with 10 % to spare (a
        // rung right at the budget may be left by noise: going one deeper is not an overshoot)
        let mut fits = |margin: f32| {
            (0..=p.ladder_len())
                .position(|l| {
                    let mut k = p.knobs_at(l);
                    k.msaa = 1;
                    let mut v: Vec<f32> = (0..600).map(|_| sim.gpu_ms(&k)).collect();
                    p95_of(&mut v) <= budget * margin
                })
                .expect("deepest rung fits")
        };
        let (need, need_spare) = (fits(1.0), fits(0.9));
        let mut deepest = 0;
        let mut at = vec![];
        run(&mut gov, &mut sim, 12.0, |g, _| {
            deepest = deepest.max(g.level());
            at.push((g.time_s(), g.level()));
        });
        let level_at = |t: f64| at.iter().rev().find(|(s, _)| *s <= t).map_or(0, |x| x.1);
        let log: Vec<String> = gov.decisions().iter().map(|d| format!("{:.2}s {}", d.t_s, d.line())).collect();
        eprintln!("lag {lag}, {over}x over: need rung {need} ({need_spare} with 10 % spare), deepest {deepest}, at 5 s {}, at 12 s {}, stale samples {}", level_at(5.0), gov.level(), gov.stale_samples());
        // never deeper than needed (+1: the MSAA rung frozen at the veil is skipped, so a step can span two rungs)
        let skip = (need + 1..=p.ladder_len()).take(1).filter(|&l| p.ladder[l - 1].knob() == we_quality::Knob::Msaa).count();
        let deep_ok = need_spare.max(need) + skip;
        assert!(deepest <= deep_ok, "lag {lag}, {over}x: overshot to rung {deepest} (needs {need}, {need_spare} with 10 % spare): {log:#?}");
        assert!(level_at(5.0) <= deep_ok, "lag {lag}, {over}x: at 5 s on rung {} (needs {need}): {log:#?}", level_at(5.0));
        assert!(gov.level() + 1 >= need && gov.level() <= deep_ok, "lag {lag}, {over}x: settled on rung {} (needs {need}): {log:#?}", gov.level());
    }
}

/// The overshoot mechanism itself: after a step down, readbacks of frames rendered at the old rung keep arriving
/// (heavy). Untagged (the engine before ADR 0024) they fill the new window and trigger more steps; tagged with the
/// knob epoch they are dropped and the cheap new rung is measured alone.
#[test]
fn stale_samples_of_the_old_rung_do_not_step_further() {
    let p = DeviceProfile::load("mac-m1").unwrap();
    let budget = p.gpu_budget_ms;
    for tagged in [true, false] {
        let mut gov = Governor::new(p.clone());
        let dt = 1.0 / 60.0;
        let tag = |e: u64| tagged.then_some(e);
        // heavy at rung 0 until the first step
        while gov.level() == 0 {
            let e = gov.epoch();
            gov.tick(FrameSample { dt_s: dt, gpu_ms: Some(budget * 2.0), frame_ms: 33.0, gpu_epoch: tag(e) });
            assert!(gov.time_s() < 5.0);
        }
        let (level, old) = (gov.level(), gov.epoch() - 1);
        // 12 late readbacks of the old rung, then the new rung fits (80 % of budget)
        for i in 0..240 {
            let (ms, e) = if i < 12 { (budget * 2.0, old) } else { (budget * 0.8, gov.epoch()) };
            gov.tick(FrameSample { dt_s: dt, gpu_ms: Some(ms), frame_ms: 16.7, gpu_epoch: tag(e) });
        }
        let downs = gov.decisions().iter().filter(|d| d.kind == DecisionKind::Down).count();
        eprintln!("tagged {tagged}: first step to rung {level}, then rung {} ({downs} down steps, {} stale dropped)", gov.level(), gov.stale_samples());
        if tagged {
            assert_eq!(gov.level(), level, "stale samples stepped further: {:#?}", gov.decisions().iter().map(|d| d.line()).collect::<Vec<_>>());
            assert_eq!(gov.stale_samples(), 12);
        } else {
            assert!(gov.level() > level, "untagged stale samples should (wrongly) step further");
        }
    }
}

// ---------------------------------------------------------------- a GPU that scales its clock (ADR 0027)

/// The engine's feed on a phone: every frame's interval to `observe_frame`, a GPU sample for every 8th frame.
/// `gpu(level, noise)` and `frame(noise)` are in ms; returns the seconds spent at each level.
fn drive(gov: &mut Governor, secs: f64, gpu: impl Fn(usize, f32) -> f32, frame: impl Fn(f32) -> f32) -> Vec<f64> {
    let mut rng = Rng(0x2545f4914f6cdd1d);
    let mut at = vec![0.0; gov.max_level() + 1];
    let (mut t, mut carry, mut n) = (0.0f64, 0.0f32, 0u64);
    while t < secs {
        let f = frame(rng.f());
        gov.observe_frame(f);
        t += f as f64 / 1000.0;
        at[gov.level()] += f as f64 / 1000.0;
        carry += f / 1000.0;
        n += 1;
        if n % 8 == 0 {
            // 15 % of the samples are 20 % slower: p95 sits ~20 % over the median, as measured on iPhone 11
            let noise = (0.95 + 0.1 * rng.f()) * if rng.f() < 0.15 { 1.2 } else { 1.0 };
            let g = gpu(gov.level(), noise);
            gov.tick(FrameSample { dt_s: std::mem::take(&mut carry), gpu_ms: Some(g), frame_ms: f, gpu_epoch: Some(gov.epoch()) });
        }
    }
    at
}

/// iPhone 11 at a 33 ms frame (ADR 0027): GPU p50 25.5 ms whatever the rung, frames on time. The governor tries a
/// rung, sees that it bought nothing, takes it back and waits longer before each next try.
#[test]
fn a_down_step_that_buys_nothing_is_undone() {
    let p = DeviceProfile::load("iphone-11").unwrap();
    let mut gov = Governor::new(p.clone());
    let at = drive(&mut gov, 600.0, |_, n| 25.5 * n, |r| 31.5 + 4.0 * r + if r > 0.97 { 6.0 } else { 0.0 });
    let downs = gov.decisions().iter().filter(|d| d.kind == DecisionKind::Down).count();
    assert!(gov.undone_steps() >= 2, "{:#?}", gov.decisions());
    assert_eq!(downs as u32, gov.undone_steps() + (gov.level() > 0) as u32, "every try was taken back: {:#?}", gov.decisions());
    // tries at about 0, 60, 180, 420 s: 4 in 10 minutes, not a walk down the ladder
    assert!(downs <= 5, "{downs} down-steps: {:#?}", gov.decisions());
    assert!(gov.decisions().iter().all(|d| d.level_to <= 1), "{:#?}", gov.decisions());
    assert!(at[0] > 0.85 * 600.0, "at the start knobs only {:.0} s of 600", at[0]);
    let undo = gov.decisions().iter().find(|d| d.kind == DecisionKind::Up).unwrap();
    assert!(undo.reason.contains("bought nothing"), "{}", undo.reason);
}

/// The same GPU numbers with late frames (45-52 ms): the rule does not apply, the governor goes down as before.
#[test]
fn late_frames_keep_the_descent() {
    let p = DeviceProfile::load("iphone-11").unwrap();
    let mut gov = Governor::new(p.clone());
    drive(&mut gov, 120.0, |_, n| 34.0 * n, |r| 45.0 + 7.0 * r);
    assert_eq!(gov.undone_steps(), 0, "{:#?}", gov.decisions());
    assert_eq!(gov.level(), gov.max_level(), "{:#?}", gov.decisions());
}

/// Frames on time and every rung lowers the GPU time by 15 %: the steps are kept until p95 is under the threshold.
/// (A rung worth less than ~10 % can be taken for one that buys nothing: the medians of two windows differ by a few
/// percent on their own. Harmless: frames were on time.)
#[test]
fn a_down_step_that_lowers_gpu_time_is_kept() {
    let p = DeviceProfile::load("iphone-11").unwrap();
    let mut gov = Governor::new(p.clone());
    drive(&mut gov, 120.0, |level, n| 27.0 * 0.85f32.powi(level as i32) * n, |r| 31.5 + 4.0 * r);
    assert_eq!(gov.undone_steps(), 0, "{:#?}", gov.decisions());
    assert!(gov.level() >= 2 && gov.level() < gov.max_level(), "rung {}: {:#?}", gov.level(), gov.decisions());
    assert!(gov.p95().unwrap() <= gov.thresholds(we_quality::Source::Gpu).0, "{:?}", gov.p95());
}

#[test]
fn browser_throttling_is_not_load() {
    use we_quality::governor::throttled;
    assert!(throttled(1000.0, Some(40.0)), "covered window: 1 frame/s, GPU idle in between");
    assert!(!throttled(33.0, Some(30.0)) && !throttled(120.0, Some(20.0)), "ordinary and CPU-bound frames count");
    assert!(!throttled(900.0, Some(850.0)), "a scene that really takes this long must step down");
    assert!(!throttled(1000.0, None), "without GPU time nobody can tell: count it");
}
