//! `we snapshot --device <mac-chrome|mac-safari|iphone|native> --poses start,cabin,forest [--ref dir]
//!  [--max-mean X] [--max-p95 X] [--update-ref]`: capture deterministic frames at named poses and diff them
//! against reference PNGs with LDR-FLIP + PSNR (crate we-snapshot). Web: one page load per pose via
//! `?pose=..&snapshot=1&run=..&then=..` (the page POSTs PNGs to /snapshot); native: the spike binary with
//! `--pose X --out file`. PNGs land in .we/snapshots/<run>/<pose>.png, heatmaps next to them.

use crate::errors::{WeError, WeResult};
use crate::run;
use crate::util::{nonce, sanitize, state_dir, unix_ms};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use we_snapshot::{DiffOptions, diff, heatmap, load_png, save_png};

/// Same GPU + backend is expected to be bit-identical; Safari vs Chrome on one Mac stays < 1e-5
/// (docs/decisions/0003-snapshots.md). Cross-GPU needs an explicit, looser --max-mean.
pub const DEFAULT_MAX_MEAN: f32 = 0.001;
pub const DEFAULT_POSES: &str = "start,cabin,forest";

#[derive(Debug, Clone)]
pub struct SnapOpts {
    pub root: PathBuf,
    pub device: String,
    pub poses: Vec<String>,
    pub ref_dir: PathBuf,
    pub max_mean: f32,
    pub max_p95: Option<f32>,
    pub update_ref: bool,
    pub timeout_s: Option<u64>,
    pub port: Option<u16>,
    pub host: Option<String>,
    pub dist: Option<PathBuf>,
    /// native: binary (default: newest of target/{release,debug}/bevy-web-spike)
    pub bin: Option<PathBuf>,
    /// extra page query (web) e.g. `w=1280&h=720`
    pub query: Option<String>,
    /// leave the browser tab open after the snapshots arrive (default: close it)
    pub keep_open: bool,
    /// A capture smaller than its reference (resolution-scaled, `?knobs=res:..`) is upsampled bilinearly to
    /// the reference size before the diff instead of failing with WE-0602 (`we report --profile`).
    pub upscale: bool,
}

impl SnapOpts {
    pub fn defaults(root: &Path, device: &str) -> Self {
        SnapOpts {
            root: root.to_path_buf(),
            device: device.to_string(),
            poses: parse_poses(DEFAULT_POSES),
            ref_dir: root.join("spikes/bevy-web/ref"),
            max_mean: DEFAULT_MAX_MEAN,
            max_p95: None,
            update_ref: false,
            timeout_s: None,
            port: None,
            host: None,
            dist: None,
            bin: None,
            query: None,
            keep_open: false,
            upscale: false,
        }
    }
}

pub fn parse_poses(s: &str) -> Vec<String> {
    let mut v: Vec<String> = vec![];
    for p in s.split(',').map(str::trim).filter(|p| !p.is_empty()).map(sanitize) {
        if !v.contains(&p) {
            v.push(p);
        }
    }
    v
}

fn log(m: &str) {
    eprintln!("we snapshot: {m}");
}

pub fn snapshot(o: &SnapOpts) -> WeResult<Value> {
    if o.poses.is_empty() {
        return Err(WeError::new("WE-0400", "--poses is empty"));
    }
    let run_id = nonce();
    let dir = state_dir(&o.root).join("snapshots").join(&run_id);
    std::fs::create_dir_all(&dir).map_err(|e| WeError::new("WE-0605", format!("{}: {e}", dir.display())))?;
    let t0 = Instant::now();
    let mut out = json!({ "run": run_id, "dir": dir, "ref_dir": o.ref_dir,
                          "thresholds": { "max_mean": r4(o.max_mean), "max_p95": o.max_p95.map(r4) } });
    if o.device == "native" {
        out["device"] = json!("native");
        capture_native(o, &dir, &mut out)?;
    } else {
        capture_web(o, &run_id, &dir, &mut out)?;
    }
    out["capture_ms"] = json!(t0.elapsed().as_millis() as u64);
    compare(o, &dir, &mut out);
    out["wall_ms"] = json!(t0.elapsed().as_millis() as u64);
    let _ = std::fs::write(dir.join("result.json"), serde_json::to_string_pretty(&out).unwrap_or_default());
    if out["ok"] == true {
        return Ok(out);
    }
    let first = out["poses"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["ok"] != true))
        .cloned()
        .unwrap_or_default();
    let code = first["code"].as_str().and_then(crate::errors::lookup).map(|e| e.0).unwrap_or("WE-0600");
    let failed: Vec<&str> = out["poses"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["ok"] != true)
        .filter_map(|p| p["pose"].as_str())
        .collect();
    Err(WeError::new(
        code,
        format!("{} of {} pose(s) failed ({}): {}", failed.len(), o.poses.len(), failed.join(","), first["message"].as_str().unwrap_or("")),
    )
    .detail(out))
}

fn native_bin(o: &SnapOpts) -> WeResult<PathBuf> {
    if let Some(b) = &o.bin {
        return if b.is_file() {
            Ok(b.clone())
        } else {
            Err(WeError::new("WE-0604", format!("{} not found", b.display())))
        };
    }
    ["release", "debug"]
        .iter()
        .map(|p| o.root.join("target").join(p).join("bevy-web-spike"))
        .filter(|p| p.is_file())
        .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
        .ok_or_else(|| WeError::new("WE-0604", "target/{release,debug}/bevy-web-spike not built"))
}

fn capture_native(o: &SnapOpts, dir: &Path, out: &mut Value) -> WeResult<()> {
    let bin = native_bin(o)?;
    out["bin"] = json!(bin);
    let timeout = Duration::from_secs(o.timeout_s.unwrap_or(120));
    for pose in &o.poses {
        let png = dir.join(format!("{pose}.png"));
        log(&format!("native {pose} -> {}", png.display()));
        let mut child = Command::new(&bin)
            .args(["--pose", pose, "--out"])
            .arg(&png)
            .current_dir(&o.root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| WeError::new("WE-0604", format!("{}: {e}", bin.display())))?;
        let t = Instant::now();
        let status = loop {
            if let Some(s) = child.try_wait().map_err(|e| WeError::new("WE-0604", e.to_string()))? {
                break Some(s);
            }
            if t.elapsed() > timeout {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        if status.is_some_and(|s| s.success()) && png.is_file() {
            continue;
        }
        let mut err = String::new();
        if let Some(mut e) = child.stderr.take() {
            use std::io::Read;
            let _ = e.read_to_string(&mut err);
        }
        let tail: String = err.lines().rev().take(15).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
        let msg = match status {
            None => format!("pose {pose}: no PNG after {}s", timeout.as_secs()),
            Some(s) => format!("pose {pose}: {} exited with {s}", bin.display()),
        };
        return Err(WeError::new("WE-0604", msg).detail(json!({ "stderr_tail": tail })));
    }
    Ok(())
}

fn capture_web(o: &SnapOpts, run_id: &str, dir: &Path, out: &mut Value) -> WeResult<()> {
    let dev = run::resolve_device(&o.device)?;
    let tls = dev.needs_tls();
    let (server, started) = run::ensure_server(&o.root, o.port, o.dist.as_deref(), tls)?;
    let mut warnings = vec![];
    let host = run::pick_host(&o.root, &dev, o.host.as_deref(), &mut warnings)?;
    let scheme = if tls { "https" } else { "http" };
    let mut url = format!("{scheme}://{host}:{}/?pose={}&snapshot=1&run={run_id}", server.port, o.poses[0]);
    if o.poses.len() > 1 {
        url.push_str(&format!("&then={}", o.poses[1..].join(",")));
    }
    if let Some(q) = o.query.as_deref().map(|q| q.trim_start_matches(['?', '&'])).filter(|q| !q.is_empty()) {
        url.push('&');
        url.push_str(q);
    }
    if o.keep_open {
        url.push_str("&keep=1");
    }
    let cmd = run::launch_cmd(&dev, &url);
    let shell = run::shell_join(&cmd);
    let state = state_dir(&o.root);
    let log_path = state.join("runs").join(format!("{run_id}.jsonl"));
    let _ = std::fs::create_dir_all(state.join("runs"));
    let meta = json!({ "stage": "we-run", "kind": "snapshot", "run": run_id, "device": dev.name(), "url": url, "cmd": shell,
                       "_t": unix_ms(), "server": server.to_json(), "server_started_here": started, "poses": o.poses });
    let _ = std::fs::write(&log_path, format!("{meta}\n"));
    out["device"] = json!(dev.name());
    out["url"] = json!(url);
    out["cmd"] = json!(shell);
    out["server"] = server.to_json();
    log(&format!("{} -> {shell}", dev.name()));
    let attempts = run::launch_confirmed(&o.root, o.dist.as_deref(), &dev, &url, server.port, &log_path, &mut warnings)?;
    if !attempts.is_empty() {
        out["launch_attempts"] = json!(attempts);
    }
    if !warnings.is_empty() {
        out["warnings"] = json!(warnings);
    }
    let r = wait_web(o, run_id, dir, &log_path, &url, tls);
    if !o.keep_open {
        let c = run::close_tabs(&dev, run_id);
        if !c["warning"].is_null() {
            log(&format!("{}", c["warning"]["message"]));
            out["warnings"].as_array_mut().map(|a| a.push(c["warning"].clone())).unwrap_or_else(|| out["warnings"] = json!([c["warning"]]));
        }
        out["tabs_closed"] = c["closed"].clone();
        if dev.needs_tls() {
            out["tabs_closed"] = json!(run::page_closed_tabs(&log_path));
        }
    }
    r
}

fn wait_web(o: &SnapOpts, run_id: &str, dir: &Path, log_path: &Path, url: &str, tls: bool) -> WeResult<()> {
    let per_pose = if tls { 40 } else { 30 };
    let timeout = Duration::from_secs(o.timeout_s.unwrap_or(if tls { 90 } else { 30 } + per_pose * o.poses.len() as u64));
    let t0 = Instant::now();
    loop {
        let have: Vec<&String> = o.poses.iter().filter(|p| dir.join(format!("{p}.png")).is_file()).collect();
        if have.len() == o.poses.len() {
            // the server writes the PNG before its sidecar; give the last write a moment
            std::thread::sleep(Duration::from_millis(100));
            return Ok(());
        }
        let s = run::summarize(run_id, &run::read_lines(log_path));
        if !s["fatal"].is_null() {
            let code = s["fatal"]["code"].as_str().and_then(crate::errors::lookup).map(|e| e.0).unwrap_or("WE-0005");
            return Err(WeError::new(code, format!("page failed before all snapshots: {}", s["fatal"]["message"].as_str().unwrap_or("")))
                .detail(json!({ "run": s, "snapshots_so_far": have })));
        }
        if t0.elapsed() > timeout {
            let missing: Vec<&String> = o.poses.iter().filter(|p| !have.contains(p)).collect();
            let last = s["stages"].as_array().and_then(|a| a.last()).map(|x| x["stage"].clone()).unwrap_or(Value::Null);
            let early = run::no_report_error(&s, timeout.as_secs());
            if have.is_empty() && early.code != "WE-0302" {
                return Err(early.detail(json!({ "run": s, "got": have, "url": url })));
            }
            return Err(WeError::new(
                "WE-0603",
                format!("no snapshot for {missing:?} after {}s; last stage: {last}", timeout.as_secs()),
            )
            .detail(json!({ "run": s, "got": have, "url": url })));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn r4(x: f32) -> Value {
    json!(((x as f64) * 1e6).round() / 1e6)
}

/// Diffs every captured pose against `<ref_dir>/<pose>.png`; fills `out.poses[]` and `out.ok`.
fn compare(o: &SnapOpts, dir: &Path, out: &mut Value) {
    let mut poses = vec![];
    let mut all_ok = true;
    for pose in &o.poses {
        let png = dir.join(format!("{pose}.png"));
        let refp = o.ref_dir.join(format!("{pose}.png"));
        let heat = dir.join(format!("{pose}.heat.png"));
        let mut p = json!({ "pose": pose, "png": png, "ref": refp });
        let fail = |p: &mut Value, code: &'static str, msg: String| {
            let e = WeError::new(code, msg);
            p["ok"] = json!(false);
            p["code"] = json!(e.code);
            p["message"] = json!(e.message);
            p["hint"] = json!(e.hint);
        };
        match load_png(&png) {
            Err(e) => fail(&mut p, "WE-0605", format!("{}: {e}", png.display())),
            Ok(test) => {
                p["width"] = json!(test.width);
                p["height"] = json!(test.height);
                let reference = refp.is_file().then(|| load_png(&refp));
                let test = match &reference {
                    Some(Ok(r)) if o.upscale && !o.update_ref && (r.width, r.height) != (test.width, test.height) && test.width <= r.width => {
                        p["upscaled_from"] = json!([test.width, test.height]);
                        test.resize_bilinear(r.width, r.height)
                    }
                    _ => test,
                };
                match reference {
                    None if o.update_ref => p["ok"] = json!(true),
                    None => fail(&mut p, "WE-0601", format!("no reference {}", refp.display())),
                    Some(Err(_)) if o.update_ref => p["ok"] = json!(true),
                    Some(Err(e)) => fail(&mut p, "WE-0605", format!("{}: {e}", refp.display())),
                    Some(Ok(r)) if (r.width, r.height) != (test.width, test.height) && o.update_ref => {
                        p["ok"] = json!(true);
                        p["previous_size"] = json!([r.width, r.height]);
                    }
                    Some(Ok(r)) if (r.width, r.height) != (test.width, test.height) => fail(
                        &mut p,
                        "WE-0602",
                        format!("{pose}: {}x{} vs reference {}x{}", test.width, test.height, r.width, r.height),
                    ),
                    Some(Ok(r)) => match diff(&r, &test, DiffOptions::default()) {
                        Err(e) => fail(&mut p, "WE-0602", e.to_string()),
                        Ok((d, map)) => {
                            let _ = save_png(&heat, &heatmap(&map));
                            p["heatmap"] = json!(heat);
                            p["flip_mean"] = r4(d.flip_mean);
                            p["flip_p95"] = r4(d.flip_p95);
                            p["flip_max"] = r4(d.flip_max);
                            p["psnr_db"] = if d.psnr_db.is_finite() { json!((d.psnr_db * 100.0).round() / 100.0) } else { Value::Null };
                            p["pct_over"] = r4(d.pct_over);
                            p["pixels_changed"] = json!(d.pixels_changed);
                            p["identical"] = json!(d.pixels_changed == 0);
                            let mut why = vec![];
                            if d.flip_mean > o.max_mean {
                                why.push(format!("flip_mean {:.6} > {}", d.flip_mean, o.max_mean));
                            }
                            if let Some(m) = o.max_p95
                                && d.flip_p95 > m
                            {
                                why.push(format!("flip_p95 {:.6} > {m}", d.flip_p95));
                            }
                            if why.is_empty() || o.update_ref {
                                p["ok"] = json!(true);
                            } else {
                                fail(&mut p, "WE-0600", format!("{pose}: {} (heatmap {})", why.join(", "), heat.display()));
                            }
                        }
                    },
                }
                if o.update_ref && p["ok"] == true {
                    let _ = std::fs::create_dir_all(&o.ref_dir);
                    match std::fs::copy(&png, &refp) {
                        Ok(_) => p["updated_ref"] = json!(true),
                        Err(e) => fail(&mut p, "WE-0605", format!("write {}: {e}", refp.display())),
                    }
                }
            }
        }
        all_ok &= p["ok"] == true;
        poses.push(p);
    }
    out["ok"] = json!(all_ok);
    out["poses"] = json!(poses);
    if o.update_ref {
        out["update_ref"] = json!(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_snapshot::{Rgb8Image, encode_png};

    fn img(w: u32, h: u32, v: u8) -> Rgb8Image {
        Rgb8Image::new(w, h, (0..w * h * 3).map(|i| (i as u8).wrapping_mul(7) ^ v).collect())
    }

    #[test]
    fn compare_pass_fail_missing_and_update() {
        let root = std::env::temp_dir().join(format!("we-snap-test-{}-{}", std::process::id(), unix_ms()));
        let (dir, refd) = (root.join("snap"), root.join("ref"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&refd).unwrap();
        for (p, v) in [("a", 0u8), ("b", 0), ("c", 0), ("d", 0)] {
            std::fs::write(dir.join(format!("{p}.png")), encode_png(&img(32, 16, v))).unwrap();
        }
        std::fs::write(refd.join("a.png"), encode_png(&img(32, 16, 0))).unwrap(); // identical
        std::fs::write(refd.join("b.png"), encode_png(&img(32, 16, 0xff))).unwrap(); // very different
        std::fs::write(refd.join("d.png"), encode_png(&img(16, 16, 0))).unwrap(); // size
        let mut o = SnapOpts::defaults(&root, "native");
        o.poses = parse_poses("a,b,c,d,a");
        o.ref_dir = refd.clone();
        let mut out = json!({});
        compare(&o, &dir, &mut out);
        let p = out["poses"].as_array().unwrap();
        assert_eq!(p.len(), 4);
        assert_eq!(out["ok"], false);
        assert_eq!((p[0]["ok"].clone(), p[0]["identical"].clone(), p[0]["flip_mean"].clone()), (json!(true), json!(true), json!(0.0)));
        assert!(Path::new(p[0]["heatmap"].as_str().unwrap()).is_file());
        assert_eq!(p[1]["code"], "WE-0600");
        assert!(p[1]["flip_mean"].as_f64().unwrap() > 0.01);
        assert_eq!(p[2]["code"], "WE-0601");
        assert_eq!(p[3]["code"], "WE-0602");
        // bless: everything passes and refs now equal the captures
        o.update_ref = true;
        let mut out = json!({});
        compare(&o, &dir, &mut out);
        assert_eq!(out["ok"], true, "{out}");
        assert_eq!(std::fs::read(refd.join("c.png")).unwrap(), std::fs::read(dir.join("c.png")).unwrap());
        let _ = std::fs::remove_dir_all(&root);
    }
}
