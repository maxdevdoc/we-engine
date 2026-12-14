//! Budget check: run report + dist sizes vs a device profile -> pass/fail per budget with `WE-05xx` codes.
//! Backs `we budget --profile <id> --report <run> [--dist <dir>]`.

use crate::codes;
use crate::profile::DeviceProfile;
use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pass,
    Fail,
    Warn,
    /// No data for this budget in the report.
    Skip,
}

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub id: &'static str,
    pub status: Status,
    pub measured: Option<f64>,
    pub budget: Option<f64>,
    pub unit: &'static str,
    /// Set when the status is fail/warn (or skip with a reason code).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<&'static str>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<&'static str>,
    /// Where the measured number comes from (e.g. "timestamp-query", "estimate: first_frame_ms - load_ms").
    pub source: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DistSizes {
    /// Bytes on the wire: brotli size when a `.br` sibling exists, else raw.
    pub transfer_bytes: u64,
    pub raw_bytes: u64,
    pub wasm_br_bytes: Option<u64>,
    pub wasm_raw_bytes: u64,
    pub files: usize,
}

/// Sizes of a `we build` dist directory (recursive; `.br` files count as the transfer size of their source).
pub fn dist_sizes(dir: &Path) -> Result<DistSizes, String> {
    fn walk(d: &Path, out: &mut Vec<std::path::PathBuf>) -> std::io::Result<()> {
        for e in std::fs::read_dir(d)? {
            let p = e?.path();
            if p.is_dir() {
                walk(&p, out)?;
            } else {
                out.push(p);
            }
        }
        Ok(())
    }
    let mut files = vec![];
    walk(dir, &mut files).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut s = DistSizes::default();
    let len = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    for p in &files {
        let name = p.to_string_lossy();
        if name.ends_with(".br") || name.ends_with(".gz") {
            continue;
        }
        let raw = len(p);
        let br = std::path::PathBuf::from(format!("{name}.br"));
        let tr = if br.is_file() { len(&br) } else { raw };
        s.raw_bytes += raw;
        s.transfer_bytes += tr;
        s.files += 1;
        if name.ends_with("_bg.wasm") {
            s.wasm_raw_bytes += raw;
            if br.is_file() {
                *s.wasm_br_bytes.get_or_insert(0) += tr;
            }
        }
    }
    Ok(s)
}

/// Finds the final report in any of: a final report object, a `we run` result (`frame_ms: {p50,p95}`),
/// an array of run-log lines, or JSONL text (last line with `frame_ms_p50`).
pub fn extract_final(text: &str) -> Result<Value, String> {
    let is_final = |v: &Value| v.get("frame_ms_p50").is_some() || v["frame_ms"].is_object();
    if let Ok(v) = serde_json::from_str::<Value>(text) {
        if let Some(a) = v.as_array() {
            return a.iter().rev().find(|l| is_final(l)).cloned().ok_or_else(|| "no final report in array".to_string());
        }
        if is_final(&v) {
            return Ok(v);
        }
        if let Some(d) = v.get("detail").or_else(|| v.get("error").and_then(|e| e.get("detail")))
            && is_final(d)
        {
            return Ok(d.clone());
        }
        return Err("JSON has no frame_ms_p50 / frame_ms".into());
    }
    text.lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(is_final)
        .ok_or_else(|| "no line with frame_ms_p50 (did the run finish?)".into())
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64()
}

#[derive(Debug, Clone, Serialize)]
pub struct BudgetReport {
    pub ok: bool,
    pub profile: String,
    pub failed: usize,
    pub warnings: usize,
    pub checks: Vec<Check>,
    /// Profile fields that are estimates (TODO measure) — the verdict is only as good as these.
    pub estimates: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub governor: Option<Value>,
}

impl BudgetReport {
    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// Human table: one line per check.
    pub fn table(&self) -> String {
        let mut s = format!(
            "budget check: profile {} -> {} ({} failed, {} warnings)\n",
            self.profile,
            if self.ok { "PASS" } else { "FAIL" },
            self.failed,
            self.warnings
        );
        for c in &self.checks {
            let f = |x: Option<f64>| x.map(|v| if v.abs() >= 100.0 { format!("{v:.0}") } else { format!("{v:.1}") }).unwrap_or("-".into());
            s.push_str(&format!(
                "  {:<5} {:<20} {:>10} / {:<10} {:<3} {}{}\n",
                format!("{:?}", c.status).to_uppercase(),
                c.id,
                f(c.measured),
                f(c.budget),
                c.unit,
                c.code.map(|c| format!("{c} ")).unwrap_or_default(),
                c.message
            ));
            if let (Some(h), Status::Fail | Status::Warn) = (c.hint, c.status) {
                s.push_str(&format!("        hint: {h}\n"));
            }
        }
        if !self.estimates.is_empty() {
            s.push_str(&format!("  note: profile numbers that are estimates (TODO measure): {}\n", self.estimates.join(", ")));
        }
        s
    }
}

struct B<'a> {
    checks: Vec<Check>,
    _p: &'a DeviceProfile,
}

impl B<'_> {
    #[allow(clippy::too_many_arguments)]
    fn le(&mut self, id: &'static str, code: &'static str, measured: Option<f64>, budget: f64, unit: &'static str, what: &str, source: String, warn_only: bool) {
        let (status, message) = match measured {
            None => (Status::Skip, format!("{what}: not in report")),
            Some(m) if m <= budget => (Status::Pass, format!("{what} within budget")),
            Some(m) => (
                if warn_only { Status::Warn } else { Status::Fail },
                format!("{what} {m:.1} {unit} > {budget:.1} {unit} (×{:.2})", m / budget),
            ),
        };
        let bad = matches!(status, Status::Fail | Status::Warn);
        self.checks.push(Check {
            id,
            status,
            measured: measured.map(|m| (m * 100.0).round() / 100.0),
            budget: Some((budget * 100.0).round() / 100.0),
            unit,
            code: bad.then_some(code),
            message,
            hint: bad.then(|| codes::hint(code)).filter(|h| !h.is_empty()).or(if bad && code == "WE-0109" { Some(WASM_HINT) } else { None }),
            source,
        });
    }
    fn note(&mut self, id: &'static str, status: Status, code: &'static str, message: String, source: &str) {
        let bad = matches!(status, Status::Fail | Status::Warn);
        self.checks.push(Check {
            id,
            status,
            measured: None,
            budget: None,
            unit: "",
            code: Some(code),
            message,
            hint: bad.then(|| codes::hint(code)),
            source: source.into(),
        });
    }
}

const WASM_HINT: &str = "Core budget is 4 MB brotli (goal C7). Trim features (bevy_log/tracing in release), run with --opt (wasm-opt), check the biggest crates with `twiggy top`.";

/// Compares a final run report (see [`extract_final`]) and optional dist sizes against the profile.
pub fn check(profile: &DeviceProfile, report: &Value, dist: Option<&DistSizes>) -> BudgetReport {
    let mut b = B { checks: vec![], _p: profile };
    let r = report;
    let pick = |a: &str, b: &str| num(&r[a]).or_else(|| num(&r["frame_ms"][b]));

    // GPU time
    let gpu = &r["gpu_ms"];
    let gpu_p95 = num(&gpu["p95"]);
    match gpu_p95 {
        Some(_) => b.le(
            "gpu_ms_p95",
            "WE-0501",
            gpu_p95,
            profile.gpu_budget_ms as f64,
            "ms",
            "p95 GPU frame time",
            format!("{} ({} samples)", gpu["source"].as_str().unwrap_or("timestamp-query"), gpu["samples"]),
            false,
        ),
        None => {
            let reason = gpu["reason"].as_str().unwrap_or(if gpu.is_null() { "not reported" } else { "unknown" });
            b.note("gpu_ms_p95", Status::Warn, "WE-0503", format!("GPU time unavailable ({reason}); judging by frame interval only"), "-");
        }
    }
    // Frame interval
    b.le(
        "frame_ms_p95",
        "WE-0502",
        pick("frame_ms_p95", "p95"),
        // the frame interval is quantized by vsync: allow 5% over the ideal interval
        profile.frame_budget_ms as f64 * 1.05,
        "ms",
        "p95 frame interval",
        "requestAnimationFrame interval (includes vsync waits)".into(),
        false,
    );
    // First frame
    b.le(
        "first_frame_ms",
        "WE-0504",
        num(&r["first_frame_ms"]),
        profile.download.first_frame_s as f64 * 1000.0,
        "ms",
        "first frame",
        "page clock: navigation start -> first engine frame".into(),
        false,
    );
    // Shader compile (estimate)
    let sc = num(&r["shader_compile_ms"]).map(|v| (v, "reported".to_string())).or_else(|| {
        match (num(&r["first_frame_ms"]), num(&r["load_ms"])) {
            (Some(f), Some(l)) if f >= l => Some((f - l, "estimate: first_frame_ms - load_ms (init + pipeline creation)".to_string())),
            _ => None,
        }
    });
    b.le(
        "shader_compile_ms",
        "WE-0509",
        sc.as_ref().map(|x| x.0),
        profile.shader_compile_ms as f64,
        "ms",
        "startup after wasm load",
        sc.map(|x| x.1).unwrap_or("-".into()),
        true,
    );
    // Scene counts
    let scene = &r["scene"];
    // `scene.triangles` (spike reports) or the facade's cluster counters: main view p50 + shadow views
    let (tris, tris_src) = match num(&scene["triangles"]) {
        Some(t) => (Some(t), scene["triangles_source"].as_str().unwrap_or("report.scene.triangles").to_string()),
        None => match num(&scene["triangles_drawn_p50"]) {
            Some(t) => (
                Some(t + num(&scene["shadow_triangles_drawn"]).unwrap_or(0.0)),
                "report.scene.triangles_drawn_p50 + shadow_triangles_drawn (cluster runtime)".to_string(),
            ),
            None => (None, "report.scene.triangles".to_string()),
        },
    };
    b.le("triangles", "WE-0506", tris, profile.max_triangles as f64, "tri", "triangles drawn", tris_src, false);
    b.le(
        "draw_calls",
        "WE-0507",
        num(&scene["draw_calls"]),
        profile.max_draw_calls as f64,
        "",
        "draw calls",
        scene["draw_calls_source"].as_str().unwrap_or("report.scene.draw_calls").into(),
        false,
    );
    b.le(
        "texture_mb",
        "WE-0508",
        num(&scene["texture_mb"]),
        profile.texture_memory_mb as f64,
        "MB",
        "texture memory",
        "report.scene.texture_mb".into(),
        false,
    );
    // Downloads
    let mb = |x: u64| x as f64 / 1_000_000.0;
    let (mut dl, wasm, mut dl_src) = match dist {
        Some(d) => (Some(mb(d.transfer_bytes)), d.wasm_br_bytes.map(mb), format!("dist: {} files, brotli where present", d.files)),
        None => (None, num(&r["wasm_bytes"]).filter(|v| *v > 0.0).map(|v| v / 1e6), "report.wasm_bytes (transfer size)".to_string()),
    };
    // streamed scene (ADR 0025): what the page received by scene-ready, measured, beats the size of all of dist
    if let Some(x) = scene["stream"]["scene_ready"]["mb"].as_f64() {
        dl = Some(x * 1_048_576.0 / 1e6);
        dl_src = "report.scene.stream.scene_ready.mb (bytes received by scene-ready, measured in the page)".into();
    }
    let dl_src_wasm = match dist {
        Some(d) => format!("dist: {} files, brotli where present", d.files),
        None => "report.wasm_bytes (transfer size)".to_string(),
    };
    b.le("download_mb", "WE-0505", dl, profile.download.first_frame_mb as f64, "MB", "download before first frame", dl_src.clone(), false);
    b.le("wasm_br_mb", "WE-0109", wasm, profile.download.wasm_br_mb as f64, "MB", "engine wasm (brotli)", dl_src_wasm, false);

    // Governor
    let g = &r["governor"];
    let mut gov = None;
    if g.is_object() {
        gov = Some(json!({ "level": g["level"], "max_level": g["max_level"], "knobs": g["knobs"], "vs_start": g["vs_start"], "decision_count": g["decision_count"] }));
        if let Some(p) = g["profile"].as_str()
            && p != profile.id
        {
            b.note("governor_profile", Status::Warn, "WE-0512", format!("run used profile '{p}', checking against '{}'", profile.id), "report.governor.profile");
        }
        let decisions = g["decisions"].as_array().cloned().unwrap_or_default();
        if let Some(d) = decisions.iter().rev().find(|d| d["kind"] == "saturated") {
            b.note("governor_saturated", Status::Fail, "WE-0510", d["reason"].as_str().unwrap_or("saturated").into(), "report.governor.decisions");
        }
        if let Some(d) = decisions.iter().rev().find(|d| d["kind"] == "thermal") {
            b.note("thermal", Status::Warn, "WE-0511", d["reason"].as_str().unwrap_or("thermal").into(), "report.governor.decisions");
        }
        if report["bound"] == "cpu" {
            b.note(
                "bound",
                Status::Warn,
                "WE-0515",
                format!("CPU-bound: cpu_ms p50 {} vs gpu_ms p50 {} (frame p50 {})", report["cpu_ms"]["p50"], report["gpu_ms"]["p50"], report["frame_ms"]["p50"]),
                "report.bound",
            );
        }
        if g["level"].as_u64().unwrap_or(0) > 0 {
            let ch: Vec<String> = g["vs_start"]["changes"]
                .as_array()
                .map(|a| a.iter().map(|c| format!("{} {}→{}", c["knob"].as_str().unwrap_or("?"), c["from"], c["to"])).collect())
                .unwrap_or_default();
            b.note(
                "governor_level",
                Status::Warn,
                "WE-0514",
                format!("held the budget at rung {}/{}: {} (pixels ×{})", g["level"], g["max_level"], ch.join(", "), g["vs_start"]["pixel_ratio"]),
                "report.governor",
            );
        }
    }
    let failed = b.checks.iter().filter(|c| c.status == Status::Fail).count();
    let warnings = b.checks.iter().filter(|c| c.status == Status::Warn).count();
    BudgetReport {
        ok: failed == 0,
        profile: profile.id.clone(),
        failed,
        warnings,
        checks: b.checks,
        estimates: profile.estimates().into_iter().map(String::from).collect(),
        governor: gov,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p() -> DeviceProfile {
        DeviceProfile::load("iphone-15").unwrap()
    }

    #[test]
    fn passes_and_fails_with_codes() {
        let r = json!({
            "frame_ms_p50": 33.0, "frame_ms_p95": 34.0, "first_frame_ms": 7000.0, "load_ms": 1500.0,
            "gpu_ms": { "p50": 20.0, "p95": 31.0, "samples": 300, "source": "timestamp-query" },
            "scene": { "triangles": 900000, "draw_calls": 250 },
            "wasm_bytes": 3_500_000,
        });
        let rep = check(&p(), &r, None);
        let st = |id: &str| rep.checks.iter().find(|c| c.id == id).unwrap().clone();
        assert_eq!(st("gpu_ms_p95").status, Status::Fail);
        assert_eq!(st("gpu_ms_p95").code, Some("WE-0501"));
        assert_eq!(st("frame_ms_p95").status, Status::Pass);
        assert_eq!(st("first_frame_ms").code, Some("WE-0504"));
        assert_eq!(st("shader_compile_ms").status, Status::Warn); // 5.5 s > 2 s, estimate -> warn
        assert_eq!(st("triangles").status, Status::Pass);
        assert_eq!(st("draw_calls").code, Some("WE-0507"));
        assert_eq!(st("texture_mb").status, Status::Skip);
        assert_eq!(st("wasm_br_mb").status, Status::Pass);
        assert!(!rep.ok);
        assert!(rep.table().contains("WE-0501"));
        assert!(rep.estimates.contains(&"max_triangles".to_string()));
    }

    #[test]
    fn facade_scene_counters_are_checked() {
        let r = json!({
            "frame_ms": { "p50": 16.7, "p95": 17.0 }, "first_frame_ms": 900.0,
            "gpu_ms": { "p50": 8.0, "p95": 9.0, "samples": 500 },
            "scene": { "triangles_drawn_p50": 1_400_000, "shadow_triangles_drawn": 50_000, "draw_calls": 44,
                       "draw_calls_source": "estimate" },
        });
        let rep = check(&p(), &r, None);
        let st = |id: &str| rep.checks.iter().find(|c| c.id == id).unwrap().clone();
        assert_ne!(st("triangles").status, Status::Skip, "{:?}", st("triangles"));
        assert_ne!(st("draw_calls").status, Status::Skip);
        assert!(st("triangles").source.contains("triangles_drawn_p50"));
    }

    #[test]
    fn gpu_missing_is_warning_and_governor_notes() {
        let r = json!({
            "frame_ms": { "p50": 16.7, "p95": 17.0 }, "first_frame_ms": 900.0,
            "gpu_ms": { "p50": null, "p95": null, "reason": "no-timestamp-query" },
            "governor": { "profile": "iphone-15", "level": 3, "max_level": 14,
                "vs_start": { "changes": [{ "knob": "resolution_scale", "from": 0.67, "to": 0.6 }], "pixel_ratio": 0.8 },
                "decisions": [{ "kind": "thermal", "reason": "rose" }] },
        });
        let rep = check(&p(), &r, None);
        assert!(rep.ok, "{}", rep.table());
        let codes: Vec<_> = rep.checks.iter().filter_map(|c| c.code).collect();
        assert!(codes.contains(&"WE-0503") && codes.contains(&"WE-0511") && codes.contains(&"WE-0514"), "{codes:?}");
    }

    #[test]
    fn extract_from_jsonl_and_summary() {
        let l = "{\"stage\":\"boot\"}\n{\"frame_ms_p50\":8.0,\"frame_ms_p95\":9.0}\n{\"stage\":\"heartbeat\"}\n";
        assert_eq!(extract_final(l).unwrap()["frame_ms_p95"], 9.0);
        let s = "{\"ok\":true,\"frame_ms\":{\"p50\":8.0,\"p95\":9.0}}";
        assert_eq!(extract_final(s).unwrap()["frame_ms"]["p95"], 9.0);
        assert!(extract_final("{\"stage\":\"boot\"}").is_err());
    }

    #[test]
    fn dist_sizes_prefer_brotli() {
        let d = std::env::temp_dir().join(format!("we-quality-dist-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("x_bg.wasm"), vec![0u8; 1000]).unwrap();
        std::fs::write(d.join("x_bg.wasm.br"), vec![0u8; 300]).unwrap();
        std::fs::write(d.join("index.html"), vec![0u8; 50]).unwrap();
        let s = dist_sizes(&d).unwrap();
        assert_eq!((s.transfer_bytes, s.raw_bytes, s.wasm_br_bytes, s.files), (350, 1050, Some(300), 2));
        let _ = std::fs::remove_dir_all(&d);
    }
}
