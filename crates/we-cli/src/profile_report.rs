//! `we report --profile <id> [--emulate | --device <dev> | --run <id>] [--poses a,b] [--skip-flip] [--skip-ms]`:
//! the quality compiler report for a device profile (goal C5). For every substitution the engine makes on the
//! profile vs maximum quality: download bytes, ms saved (one `we run` with that knob back at max) and FLIP vs
//! the max-quality frame (`we snapshot` of max quality with only that substitution), plus the overall mean FLIP
//! of the profile's frame on the poses, the budget check and a verdict line to paste.
//!
//! Logic of what is substituted and the verdict text: `we_quality::profile_report`; this module runs the page.

use crate::errors::{WeError, WeResult};
use crate::util::{nonce, state_dir};
use crate::{run, snapshot};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Instant;
use we_quality::budget;
use we_quality::physics::PhysicsKnobs;
use we_quality::profile::{DeviceProfile, Knobs};
use we_quality::profile_report::{self as pr, Plan, Source};

/// Frames sampled per toggle run (default): ~5 s at 60 fps after the scene settles.
pub const DEFAULT_FRAMES: u32 = 300;
/// Device that captures the FLIP frames (fixed 640×360 offscreen target: GPU-independent knob effects).
pub const FLIP_DEVICE: &str = "mac-chrome";

#[derive(Debug, Clone)]
pub struct ProfOpts {
    pub root: PathBuf,
    pub profile: String,
    pub emulate: bool,
    pub device: Option<String>,
    /// Take the chosen knobs from this finished run (`last` or an id) instead of a new governed run.
    pub from_run: Option<String>,
    pub poses: Option<Vec<String>>,
    pub skip_flip: bool,
    pub skip_ms: bool,
    pub frames: u32,
    pub port: Option<u16>,
    pub timeout_s: Option<u64>,
    pub dist: Option<PathBuf>,
}

fn log(m: &str) {
    eprintln!("we report: {m}");
}

fn human_device(d: &str) -> String {
    match d {
        "mac-chrome" => "Mac Chrome".into(),
        "win-chrome" => "Windows Chrome".into(),
        "mac-safari" => "Mac Safari".into(),
        d if d.starts_with("iphone") => "iPhone".into(),
        d => d.into(),
    }
}

/// Knobs from a report's `governor.knobs` JSON (fields as in `we_quality::governor::knobs_json`).
pub fn knobs_from_json(v: &Value, base: &Knobs) -> Option<Knobs> {
    if !v.is_object() {
        return None;
    }
    let mut parts = vec![];
    for (key, field) in [("res", "resolution_scale"), ("lod", "cluster_lod_px"), ("shadow", "shadow_map_size"), ("casc", "shadow_cascades"), ("fog", "fog"), ("msaa", "msaa"), ("refl", "reflections"), ("pshadow", "point_shadows"), ("psize", "point_shadow_size"), ("sfilter", "shadow_filter"), ("fx", "effects")] {
        match &v[field] {
            Value::Null => {}
            Value::String(s) => parts.push(format!("{key}:{s}")),
            x => parts.push(format!("{key}:{x}")),
        }
    }
    pr::parse_knobs(&parts.join(","), base).ok()
}

fn f(v: &Value) -> Option<f64> {
    v.as_f64()
}

/// The numbers a toggle compares (from a `we run` summary).
fn ms_of(s: &Value) -> Value {
    json!({
        "gpu_p50": s["gpu_ms"]["p50"], "gpu_p95": s["gpu_ms"]["p95"],
        "frame_p50": s["frame_ms"]["p50"], "frame_p95": s["frame_ms"]["p95"],
        "cpu_p50": s["cpu_ms"]["p50"], "physics_p50": s["physics"]["step_ms"]["p50"],
    })
}

/// `a − b` per field (positive = the substitution saves that much on the profile).
fn ms_delta(revert: &Value, base: &Value) -> Value {
    let mut o = serde_json::Map::new();
    for k in ["gpu_p50", "gpu_p95", "frame_p50", "frame_p95", "cpu_p50", "physics_p50"] {
        let d = match (f(&revert[k]), f(&base[k])) {
            (Some(a), Some(b)) => json!(((a - b) * 100.0).round() / 100.0),
            _ => Value::Null,
        };
        o.insert(k.into(), d);
    }
    Value::Object(o)
}

/// Download size of one texture variant over every `.wetex` in dist (brotli size when precompressed).
pub fn texture_bytes(dist: &Path, variant: &str) -> u64 {
    fn walk(d: &Path, suffix: &str, sum: &mut u64) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, suffix, sum);
            } else if p.to_string_lossy().ends_with(suffix) {
                let br = PathBuf::from(format!("{}.br", p.display()));
                *sum += std::fs::metadata(if br.is_file() { &br } else { &p }).map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    let mut sum = 0;
    walk(dist, &format!(".{variant}.ktx2"), &mut sum);
    sum
}

/// `we build web --release` writes `.gz` next to every precompressed file; iteration builds only `.br`.
fn is_release_dist(dist: &Path) -> bool {
    std::fs::read_dir(dist).into_iter().flatten().flatten().any(|e| e.file_name().to_string_lossy().ends_with("_bg.wasm.gz"))
}

/// Mean FLIP per pose from a `we snapshot` result.
fn flip_of(out: &Value) -> Value {
    let mut poses = serde_json::Map::new();
    let mut heat = serde_json::Map::new();
    let mut sum = 0.0;
    let mut n = 0;
    for p in out["poses"].as_array().into_iter().flatten() {
        if let (Some(name), Some(m)) = (p["pose"].as_str(), p["flip_mean"].as_f64()) {
            poses.insert(name.into(), json!(m));
            sum += m;
            n += 1;
            if let Some(h) = p["heatmap"].as_str() {
                heat.insert(name.into(), json!(h));
            }
        }
    }
    let mean = (n > 0).then(|| ((sum / n as f64) * 1e5).round() / 1e5);
    json!({ "mean": mean, "poses": poses, "heatmaps": heat })
}

struct Ctx<'a> {
    o: &'a ProfOpts,
    dist: PathBuf,
    /// Device the ms toggles run on and extra page query for it (emulation canvas size).
    ms_device: String,
    ms_extra: String,
    poses: Vec<String>,
    ref_dir: PathBuf,
    /// Extra snapshot query (`simt=0` when the scene has no bodies: no 4 s physics warm-up per pose).
    snap_extra: String,
    runs: u32,
    snaps: u32,
    warnings: Vec<Value>,
}

impl Ctx<'_> {
    fn measure(&mut self, query: &str) -> WeResult<Value> {
        let q = format!("{query}&frames={}{}", self.o.frames, self.ms_extra);
        let ro = run::RunOpts {
            root: self.o.root.clone(),
            device: self.ms_device.clone(),
            query: Some(q),
            timeout_s: self.o.timeout_s,
            port: self.o.port,
            host: None,
            dist: Some(self.dist.clone()),
            dry_run: false,
            keep_open: false,
        };
        let mut last = None;
        for attempt in 0..2 {
            self.runs += 1;
            match run::run(&ro) {
                Ok(s) => return Ok(s),
                // a hidden/covered tab or a slow first launch: one retry
                Err(e) if attempt == 0 && matches!(e.code, "WE-0302" | "WE-0308" | "WE-0309" | "WE-0310") => {
                    log(&format!("run failed with {} ({}), retrying once", e.code, e.message));
                    last = Some(e);
                }
                Err(e) => return Err(e),
            }
        }
        Err(last.unwrap_or_else(|| WeError::new("WE-1003", "run failed")))
    }

    fn snap(&mut self, query: &str, bless: bool) -> WeResult<Value> {
        let mut so = snapshot::SnapOpts::defaults(&self.o.root, FLIP_DEVICE);
        so.poses = self.poses.clone();
        so.ref_dir = self.ref_dir.clone();
        so.max_mean = 1.0; // never fail on the diff: the report judges FLIP itself
        so.update_ref = bless;
        so.port = self.o.port;
        so.dist = Some(self.dist.clone());
        so.query = Some(format!("{query}{}", self.snap_extra));
        so.upscale = true;
        so.timeout_s = self.o.timeout_s.map(|t| t * self.poses.len() as u64);
        self.snaps += 1;
        snapshot::snapshot(&so)
    }

    fn warn(&mut self, code: &'static str, msg: String, detail: Value) {
        log(&format!("{code} {msg}"));
        let mut e = WeError::new(code, msg).to_json();
        if !detail.is_null() {
            e["detail"] = detail;
        }
        self.warnings.push(e);
    }
}

/// Default poses: the game crate's `[package.metadata.we] poses`, else the snapshot defaults.
fn default_poses() -> Vec<String> {
    crate::new::project()
        .and_then(|p| p.poses)
        .map(|p| snapshot::parse_poses(&p))
        .unwrap_or_else(|| snapshot::parse_poses(snapshot::DEFAULT_POSES))
}

pub fn profile_report(o: &ProfOpts) -> WeResult<Value> {
    let t0 = Instant::now();
    let prof = DeviceProfile::load(&o.profile).map_err(|e| WeError::new("WE-0512", e))?;
    let dist = o.dist.clone().unwrap_or_else(|| o.root.join("dist"));
    if !dist.join("index.html").is_file() {
        return Err(WeError::new("WE-1005", format!("no index.html in {}", dist.display())));
    }
    let id = nonce();
    let dir = state_dir(&o.root).join("reports").join(&id);
    std::fs::create_dir_all(&dir).map_err(|e| WeError::new("WE-0605", format!("{}: {e}", dir.display())))?;

    // 1. what the profile runs with: device (governor after adaptation) or emulated (start knobs)
    let mut warnings = vec![];
    let mut governed: Option<Value> = None; // `we run` summary of the governed device run
    let (plan, ms_device) = if o.emulate {
        if o.from_run.is_some() {
            return Err(WeError::new("WE-0400", "--emulate measures the profile's start knobs; --run takes a device run: pick one"));
        }
        (Plan::emulated(&prof), o.device.clone().unwrap_or_else(|| crate::run::default_browser().into()))
    } else {
        let (summary, fin) = match &o.from_run {
            Some(r) => {
                // `last` = the newest governed run (not one of a previous report's pinned `knobs=` toggles)
                let rp = if r == "last" {
                    run::list_runs(&o.root)
                        .into_iter()
                        .map(|(id, _)| state_dir(&o.root).join("runs").join(format!("{id}.jsonl")))
                        .find(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains("\"frame_ms_p50\"") && !t.contains("knobs=")))
                        .ok_or_else(|| WeError::new("WE-1004", "no finished governed run in .we/runs (run `we run --device <dev> --query profile=<id>` first)"))?
                } else {
                    crate::budget::report_path(&o.root, r)?
                };
                let text = std::fs::read_to_string(&rp).map_err(|e| WeError::new("WE-0513", format!("{}: {e}", rp.display())))?;
                let fin = budget::extract_final(&text).map_err(|e| WeError::new("WE-1004", format!("{}: {e}", rp.display())))?;
                let rid = rp.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".jsonl")).unwrap_or(r).to_string();
                (run::summarize(&rid, &run::read_lines(&rp)), fin)
            }
            None => {
                let dev = match (&o.device, prof.id.as_str()) {
                    (Some(d), _) => d.clone(),
                    (None, "mac-m1" | "desktop-mid") => crate::run::default_browser().into(),
                    (None, p) => {
                        return Err(WeError::new(
                            "WE-0400",
                            format!("profile {p} needs its device: --device iphone (real numbers) or --emulate (estimate on this Mac)"),
                        ));
                    }
                };
                log(&format!("governed run on {dev} (profile {})", prof.id));
                let s = run::run(&run::RunOpts {
                    root: o.root.clone(),
                    device: dev,
                    query: Some(format!("profile={}&frames={}", prof.id, o.frames.max(DEFAULT_FRAMES))),
                    timeout_s: o.timeout_s,
                    port: o.port,
                    host: None,
                    dist: Some(dist.clone()),
                    dry_run: false,
                    keep_open: false,
                })?;
                let rp = state_dir(&o.root).join("runs").join(format!("{}.jsonl", s["run"].as_str().unwrap_or("")));
                let fin = budget::extract_final(&std::fs::read_to_string(&rp).unwrap_or_default()).map_err(|e| WeError::new("WE-1004", e))?;
                (s, fin)
            }
        };
        let g = &fin["governor"];
        let chosen = knobs_from_json(&g["knobs"], &prof.start)
            .ok_or_else(|| WeError::new("WE-1004", format!("run {} has no governor.knobs", summary["run"])).detail(json!({ "run": summary["run"] })))?;
        if let Some(p) = g["profile"].as_str()
            && p != prof.id
        {
            warnings.push(WeError::new("WE-0512", format!("run used profile '{p}', reporting for '{}'", prof.id)).to_json());
        }
        let phys = serde_json::from_value::<PhysicsKnobs>(fin["physics"]["governor"]["knobs"].clone()).unwrap_or_else(|_| prof.physics.start.clone());
        let dev = summary["device"].as_str().unwrap_or("mac-chrome").to_string();
        governed = Some(json!({ "summary": summary, "governor": { "level": g["level"], "max_level": g["max_level"],
            "decision_count": g["decision_count"], "vs_start": g["vs_start"],
            "decisions": g["decisions"].as_array().map(|a| a.iter().rev().take(16).rev().cloned().collect::<Vec<_>>()) } }));
        (Plan::new(&prof, Source::Device, chosen, phys), dev)
    };
    let emu = format!("{}x{}", prof.display.width, prof.display.height);
    let mut cx = Ctx {
        o,
        dist: dist.clone(),
        ms_extra: if o.emulate { format!("&emu={emu}") } else { String::new() },
        ms_device: ms_device.clone(),
        poses: o.poses.clone().filter(|p| !p.is_empty()).unwrap_or_else(default_poses),
        ref_dir: dir.join("ref"),
        snap_extra: String::new(),
        runs: 0,
        snaps: 0,
        warnings,
    };
    let mut subs = plan.substitutions();
    log(&format!(
        "profile {} ({:?}): {} substitution(s) vs max quality: {}",
        prof.id,
        plan.source,
        subs.len(),
        subs.iter().map(|s| s.id.as_str()).collect::<Vec<_>>().join(", ")
    ));

    // 2. base run: the chosen set pinned (headline numbers in emulation; the toggles' baseline)
    let t_ms = Instant::now();
    log(&format!("base run on {ms_device}: {}", plan.chosen_query()));
    let base = cx.measure(&plan.chosen_query())?;
    let base_ms = ms_of(&base);
    let no_bodies = base["physics"]["rigid"]["dynamic"].as_u64().unwrap_or(0) == 0
        && base["physics"]["deformable"]["total"].as_u64().unwrap_or(0) == 0;
    let loaded_tex = base["scene"]["texture_format"].as_str().unwrap_or("").to_string();
    if no_bodies {
        cx.snap_extra = "&simt=0".into();
    }

    // bytes (download delta) and the skips that need no measurement
    for s in subs.iter_mut() {
        s.bytes_delta = Some(0);
        match s.id.as_str() {
            "texture_format" => {
                let (a, b) = (texture_bytes(&dist, &plan.chosen_tex) as i64, texture_bytes(&dist, &plan.max_tex) as i64);
                s.bytes_delta = Some(a - b);
                if !loaded_tex.is_empty() && !loaded_tex.split(',').any(|v| v == plan.chosen_tex) {
                    s.notes.push(format!("{} has no {} sampling: its ms/FLIP were measured with {loaded_tex}", human_device(&ms_device), plan.chosen_tex));
                }
            }
            "physics" if no_bodies => {
                s.notes.push("no dynamic bodies in the scene: physics knobs have no effect (not measured)".into());
                s.ms_saved = Some(json!({ "gpu_p50": 0.0, "cpu_p50": 0.0, "physics_p50": 0.0, "skipped": "no bodies" }));
                s.flip = Some(json!({ "mean": 0.0, "poses": {}, "skipped": "no bodies" }));
            }
            _ => {}
        }
    }

    // 3. ms: one run per substitution with that knob back at max
    if !o.skip_ms {
        for i in 0..subs.len() {
            if subs[i].ms_saved.is_some() {
                continue;
            }
            log(&format!("toggle {} back to max ({}/{})", subs[i].id, i + 1, subs.len()));
            match cx.measure(&subs[i].revert_query.clone()) {
                Ok(r) => subs[i].ms_saved = Some(ms_delta(&ms_of(&r), &base_ms)),
                Err(e) => cx.warn("WE-1003", format!("ms toggle of {} failed: {} {}", subs[i].id, e.code, e.message), json!({ "code": e.code })),
            }
        }
    }
    let ms_runs_ms = t_ms.elapsed().as_millis() as u64;

    // 4. FLIP: max-quality reference, the profile's frame, and each substitution alone
    let t_flip = Instant::now();
    let mut overall = Value::Null;
    if !o.skip_flip {
        log(&format!("max-quality reference on {FLIP_DEVICE}: poses {}", cx.poses.join(",")));
        match cx.snap(&plan.max_query(), true) {
            Err(e) => {
                let d = json!({ "code": e.code, "message": e.message, "detail": e.detail });
                cx.warn("WE-1002", format!("max-quality reference failed: {} {}", e.code, e.message), d);
            }
            Ok(_) => {
                match cx.snap(&plan.chosen_query(), false) {
                    Ok(out) => overall = flip_of(&out),
                    Err(e) => cx.warn("WE-1003", format!("profile frame snapshot failed: {} {}", e.code, e.message), json!({ "code": e.code })),
                }
                for i in 0..subs.len() {
                    if subs[i].flip.is_some() {
                        continue;
                    }
                    log(&format!("FLIP of {} alone ({}/{})", subs[i].id, i + 1, subs.len()));
                    match cx.snap(&subs[i].alone_query.clone(), false) {
                        Ok(out) => subs[i].flip = Some(flip_of(&out)),
                        Err(e) => cx.warn("WE-1003", format!("FLIP of {} failed: {} {}", subs[i].id, e.code, e.message), json!({ "code": e.code })),
                    }
                }
            }
        }
    }
    let flip_ms = t_flip.elapsed().as_millis() as u64;

    // 5. budgets on the headline run (device: the governed run; emulated: the pinned base run)
    let head_run = governed.as_ref().map(|g| g["summary"].clone()).unwrap_or_else(|| base.clone());
    // download = what this device fetches: one texture variant, not all four that dist holds
    let mut sizes = budget::dist_sizes(&dist).ok();
    let mut size_notes = vec![];
    if let Some(sz) = sizes.as_mut() {
        let others: u64 = ["astc", "bc7", "etc2", "rgba"].iter().filter(|v| **v != plan.chosen_tex).map(|v| texture_bytes(&dist, v)).sum();
        sz.transfer_bytes = sz.transfer_bytes.saturating_sub(others);
        size_notes.push(format!("download counts only the {} textures this GPU loads ({} MB of other variants in dist excluded)", plan.chosen_tex, (others as f64 / 1e5).round() / 10.0));
        if !is_release_dist(&dist) {
            sz.wasm_br_bytes = None;
            size_notes.push("not a release build (no .gz next to the wasm): wasm size not checked; ship numbers need `we build web --release`".into());
        }
    }
    let b = budget::check(&prof, &head_run, sizes.as_ref());
    let compact = |st: budget::Status| -> Vec<Value> {
        b.checks.iter().filter(|c| c.status == st).map(|c| json!({ "id": c.id, "code": c.code, "message": c.message })).collect()
    };
    let budget_json = json!({ "ok": b.ok, "failed_checks": compact(budget::Status::Fail), "warning_checks": compact(budget::Status::Warn),
                              "run": head_run["run"], "notes": size_notes, "table": b.table() });

    if o.emulate {
        cx.warn(
            "WE-1006",
            format!("estimate: {} at {emu} with {}'s start knobs, no governor", human_device(&ms_device), prof.id),
            Value::Null,
        );
    }
    let flip_mean = overall["mean"].as_f64();
    if let Some(m) = flip_mean.filter(|m| *m > pr::FLIP_THRESHOLD) {
        cx.warn("WE-1001", format!("mean FLIP {m:.4} vs max quality > {}", pr::FLIP_THRESHOLD), Value::Null);
    }

    let head = &head_run;
    let mut report = json!({
        "schema": pr::SCHEMA,
        "report": id,
        "dir": dir,
        "profile": {
            "id": prof.id, "name": prof.name, "short": pr::short_name(&prof), "target_fps": prof.target_fps,
            "frame_budget_ms": prof.frame_budget_ms, "gpu_budget_ms": prof.gpu_budget_ms,
            "display": format!("{}×{}", prof.display.width, prof.display.height), "estimates": prof.estimates(),
        },
        "source": plan.source,
        "estimate": plan.source == Source::Emulated,
        "measured_on": human_device(&ms_device),
        "device": ms_device,
        "headline": {
            "run": head["run"], "frame_ms_p50": head["frame_ms"]["p50"], "frame_ms_p95": head["frame_ms"]["p95"],
            "gpu_ms_p50": head["gpu_ms"]["p50"], "gpu_ms_p95": head["gpu_ms"]["p95"], "gpu_reason": head["gpu_ms"]["reason"],
            "cpu_ms_p50": head["cpu_ms"]["p50"], "bound": head["bound"], "render_size": head["render_size"],
            "physical": head["physical"], "emulated_size": if o.emulate { json!(format!("{}×{}", prof.display.width, prof.display.height)) } else { Value::Null },
            "triangles_drawn_p50": head["scene"]["triangles_drawn_p50"], "draw_calls": head["scene"]["draw_calls"],
        },
        "knobs": {
            "max": we_quality::governor::knobs_json(&plan.max), "chosen": we_quality::governor::knobs_json(&plan.chosen),
            "max_query": plan.max_query(), "chosen_query": plan.chosen_query(),
        },
        "physics_knobs": { "max": plan.max_phys.to_json(), "chosen": plan.chosen_phys.to_json() },
        "texture": { "max": plan.max_tex, "chosen": plan.chosen_tex, "loaded": loaded_tex,
                     "bytes": { "chosen": texture_bytes(&dist, &plan.chosen_tex), "max": texture_bytes(&dist, &plan.max_tex) } },
        "governor": governed.as_ref().map(|g| g["governor"].clone()).unwrap_or(Value::Null),
        "substitutions": subs,
        "not_substituted": pr::not_substituted(),
        "flip": {
            "device": FLIP_DEVICE, "size": "640×360", "poses": overall["poses"], "mean": overall["mean"],
            "heatmaps": overall["heatmaps"], "ref_dir": cx.ref_dir, "threshold": pr::FLIP_THRESHOLD,
            "pass": flip_mean.map(|m| m <= pr::FLIP_THRESHOLD), "skipped": o.skip_flip,
        },
        "budget": budget_json,
        "runtime_ms": { "total": t0.elapsed().as_millis() as u64, "ms_toggles": ms_runs_ms, "flip": flip_ms, "runs": cx.runs, "snapshot_sets": cx.snaps },
    });
    let v = pr::verdict_from(&report);
    let (ru, en) = v.lines();
    report["ready"] = json!(v.ready());
    report["ok"] = json!(v.ready());
    report["verdict_ru"] = json!(ru);
    report["verdict_en"] = json!(en);
    report["warnings"] = json!(cx.warnings);
    let md = pr::markdown(&report);
    let (jp, mp) = (dir.join("report.json"), dir.join("report.md"));
    report["files"] = json!({ "json": jp, "md": mp });
    let _ = std::fs::write(&mp, &md);
    let _ = std::fs::write(&jp, serde_json::to_string_pretty(&report).unwrap_or_default());
    report["markdown"] = json!(md);
    log(&format!("{ru}  [{} s, {}]", t0.elapsed().as_secs(), mp.display()));
    if v.ready() {
        Ok(report)
    } else {
        Err(WeError::new("WE-1000", ru).detail(report))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knobs_json_round_trip_and_deltas() {
        let p = DeviceProfile::load("iphone-11").unwrap();
        let k = p.knobs_at(5);
        assert_eq!(knobs_from_json(&we_quality::governor::knobs_json(&k), &p.start), Some(k));
        assert_eq!(knobs_from_json(&Value::Null, &p.start), None);
        let base = json!({ "gpu_p50": 10.0, "gpu_p95": 12.0, "frame_p50": 16.7, "frame_p95": 17.0, "cpu_p50": 3.0, "physics_p50": null });
        let rev = json!({ "gpu_p50": 13.5, "gpu_p95": 15.25, "frame_p50": 16.7, "frame_p95": 18.0, "cpu_p50": 3.1, "physics_p50": 0.2 });
        let d = ms_delta(&rev, &base);
        assert_eq!((d["gpu_p50"].clone(), d["gpu_p95"].clone(), d["physics_p50"].clone()), (json!(3.5), json!(3.25), Value::Null));
    }

    #[test]
    fn flip_and_texture_bytes() {
        let out = json!({ "poses": [ { "pose": "a", "flip_mean": 0.1, "heatmap": "/x/a.heat.png" }, { "pose": "b", "flip_mean": 0.3 }, { "pose": "c", "code": "WE-0603" } ] });
        let f = flip_of(&out);
        assert_eq!(f["mean"], json!(0.2));
        assert_eq!(f["poses"]["b"], json!(0.3));
        assert_eq!(f["heatmaps"]["a"], json!("/x/a.heat.png"));
        let d = std::env::temp_dir().join(format!("we-prof-tex-{}", std::process::id()));
        std::fs::create_dir_all(d.join("assets")).unwrap();
        std::fs::write(d.join("assets/t.base.astc.ktx2"), vec![0u8; 1000]).unwrap();
        std::fs::write(d.join("assets/t.base.astc.ktx2.br"), vec![0u8; 400]).unwrap();
        std::fs::write(d.join("assets/t.base.rgba.ktx2"), vec![0u8; 4000]).unwrap();
        assert_eq!((texture_bytes(&d, "astc"), texture_bytes(&d, "rgba"), texture_bytes(&d, "bc7")), (400, 4000, 0));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The JSON an agent reads: every key the docs promise, built from a hand-made run (no browser).
    #[test]
    fn report_json_shape() {
        let p = DeviceProfile::load("iphone-11").unwrap();
        let plan = Plan::emulated(&p);
        let mut subs = plan.substitutions();
        subs[0].ms_saved = Some(json!({ "gpu_p50": 2.0 }));
        subs[0].flip = Some(json!({ "mean": 0.04, "poses": { "start": 0.04 } }));
        let r = json!({
            "schema": pr::SCHEMA, "source": plan.source, "measured_on": "Mac Chrome",
            "profile": { "id": p.id, "short": pr::short_name(&p), "frame_budget_ms": p.frame_budget_ms, "gpu_budget_ms": p.gpu_budget_ms },
            "headline": { "frame_ms_p95": 31.0, "gpu_ms_p95": 9.0 },
            "substitutions": subs, "not_substituted": pr::not_substituted(),
            "flip": { "mean": 0.05, "poses": { "start": 0.05 } },
            "budget": { "ok": true, "failed_checks": [] },
        });
        let s = &r["substitutions"][0];
        for k in ["id", "what_ru", "what_en", "from", "to", "from_ru", "to_ru", "revert_query", "alone_query", "bytes_delta", "ms_saved", "flip", "notes"] {
            assert!(s.get(k).is_some(), "substitution lacks {k}: {s}");
        }
        assert_eq!(r["source"], "emulated");
        let v = pr::verdict_from(&r);
        assert!(v.ready());
        let (ru, _) = v.lines();
        assert!(ru.starts_with("Готово для iPhone 11 (оценка: Mac Chrome без устройства): p95 31 мс (бюджет 33,3)"), "{ru}");
        assert!(ru.contains("заменено 12 вещей") && ru.contains("самое заметное — разрешение 3D 1 → 0,67 (FLIP 0,04)"), "{ru}");
    }
}
