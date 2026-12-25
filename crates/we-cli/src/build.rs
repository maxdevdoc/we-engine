//! `we build web`: cargo (wasm32) -> wasm-bindgen -> [wasm-opt] -> copy web shell -> brotli (+gzip) -> dist/.
//!
//! Default: the `web-fast` cargo profile (optimized, no LTO, incremental; minutes instead of the fat-LTO tens of
//! minutes), `--debug` unoptimized. `--release` is the shipping artifact: opt-level z, 1 codegen unit, no LTO (LTO slowed the render world 3-4x), `wasm-opt -Oz --strip-debug --strip-producers`
//! (skipped with warning WE-0801 when binaryen is missing), `.br` (q11) and `.gz` (-9) next to every text/wasm
//! file, and the engine core (wasm + JS glue, brotli) checked against the size budget (C7: 6 MB, or
//! `--profile <id>`'s `download.wasm_br_mb`); over it the build fails with WE-0800 (dist is still written).

use crate::errors::{WeError, WeResult};
use crate::util::{env_cmd, file_len, which};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

/// Brotli budget of the engine core, wasm + JS glue (goal C7: 6 MB, decimal like the device profiles).
pub const WASM_BR_BUDGET: u64 = 6_000_000;

/// wasm-opt settings from docs/decisions/0002-wasm-size.md (binaryen >= 116): `-Oz`, names/DWARF/producers
/// stripped after wasm-bindgen (cargo keeps symbols so wasm-bindgen sees the target features), the post-MVP
/// features rustc emits for wasm32 enabled. `--converge` was −0.2 % for several times the time: off.
pub const WASM_OPT_ARGS: &[&str] = &[
    "-Oz",
    // the first 1024 bytes of memory are never addressed (Rust puts the stack below the data, growing down from
    // 1 MB): lets wasm-opt fold small constant offsets into loads/stores, -20 KB brotli (ADR 0029)
    "--low-memory-unused",
    "--strip-debug",
    "--strip-producers",
    "--enable-bulk-memory",
    "--enable-nontrapping-float-to-int",
    "--enable-sign-ext",
    "--enable-mutable-globals",
    "--enable-reference-types",
    "--enable-multivalue",
];

#[derive(Debug, Clone)]
pub struct BuildOpts {
    pub root: PathBuf,
    pub package: String,
    pub web_dir: PathBuf,
    pub dist: PathBuf,
    pub release: bool,
    /// Iteration build (the default): cargo profile `web-fast` (release optimizations at opt-level "s", no LTO,
    /// 16 codegen units, incremental) without wasm-opt — numbers close to release in a fraction of the build
    /// time. `--debug` turns it off (unoptimized), `--release` is the shipping build.
    pub fast: bool,
    /// `--opt`: wasm-opt required (error WE-0103 when missing), also for debug builds.
    pub opt: bool,
    /// `--no-opt`: skip wasm-opt even in release (fast size check; not the shipping artifact).
    pub no_opt: bool,
    /// `--profile <id|file.ron>`: take the brotli budget from this device profile.
    pub budget_profile: Option<String>,
    /// Streaming pass over dist (ADR 0025); `--no-stream` = None (assets stay whole).
    pub stream: Option<crate::stream::StreamOpts>,
}

impl BuildOpts {
    pub fn defaults(root: &Path) -> Self {
        BuildOpts {
            root: root.to_path_buf(),
            package: "bevy-web-spike".into(),
            web_dir: root.join("spikes/bevy-web/web"),
            dist: root.join("dist"),
            release: false,
            fast: true,
            opt: false,
            no_opt: false,
            budget_profile: None,
            stream: Some(crate::stream::StreamOpts::default()),
        }
    }
}

fn log(msg: &str) {
    eprintln!("we build: {msg}");
}

struct Steps(Vec<Value>, Instant);
impl Steps {
    fn mark(&mut self, name: &str) {
        let ms = self.1.elapsed().as_millis() as u64;
        self.0.push(json!({ "step": name, "ms": ms }));
        self.1 = Instant::now();
    }
}

fn tail(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// Version of a package in Cargo.lock (first match).
pub fn lock_version(root: &Path, name: &str) -> Option<String> {
    let lock = std::fs::read_to_string(root.join("Cargo.lock")).ok()?;
    let needle = format!("name = \"{name}\"\nversion = \"");
    let i = lock.find(&needle)? + needle.len();
    Some(lock[i..].split('"').next()?.to_string())
}

pub fn build_web(o: &BuildOpts) -> WeResult<Value> {
    let t0 = Instant::now();
    let mut steps = Steps(vec![], Instant::now());
    let mut warnings: Vec<Value> = vec![];
    let fast = o.fast && !o.release;
    let profile = if o.release { "release" } else if fast { "web-fast" } else { "debug" };
    // Budget first: a bad --profile should fail before a 10-minute fat-LTO build.
    let (budget_br, budget_src) = match &o.budget_profile {
        Some(id) => {
            let p = we_quality::profile::DeviceProfile::load(id).map_err(|e| WeError::new("WE-0512", e))?;
            ((p.download.wasm_br_mb as f64 * 1e6).round() as u64, format!("profile {}", p.id))
        }
        None => (WASM_BR_BUDGET, "C7 default (6 MB)".to_string()),
    };
    let run_opt = !o.no_opt && (o.opt || o.release);

    if !o.web_dir.join("index.html").is_file() {
        return Err(WeError::new(
            "WE-0106",
            format!("{}/index.html not found", o.web_dir.display()),
        ));
    }

    // wasm-bindgen: missing or of another version should fail before the compile, not after it
    let wb = std::env::var("WE_WASM_BINDGEN")
        .ok()
        .map(PathBuf::from)
        .or_else(|| which("wasm-bindgen"))
        .ok_or_else(|| WeError::new("WE-0101", "wasm-bindgen not in PATH or ~/.cargo/bin"))?;
    let wb_ver = Command::new(&wb)
        .arg("--version")
        .output()
        .ok()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .rsplit(' ')
                .next()
                .unwrap_or("")
                .to_string()
        })
        .unwrap_or_default();
    if let Some(lv) = lock_version(&o.root, "wasm-bindgen")
        && !wb_ver.is_empty()
        && wb_ver != lv
    {
        return Err(WeError::new(
            "WE-0102",
            format!("wasm-bindgen CLI {wb_ver} != crate {lv} in Cargo.lock"),
        )
        .detail(json!({ "cli": wb_ver, "lock": lv, "path": wb })));
    }

    // 1. cargo
    let mut cmd = env_cmd("WE_CARGO", "cargo");
    if cmd[0] == "cargo" && which("cargo").is_some() {
        cmd[0] = which("cargo").unwrap().display().to_string();
    }
    // Engine stamp + shared-target guard (crate::stamp): engine crates recompile when WE_ENGINE_REV changes;
    // the game package is cleaned when another checkout built it last into this target dir.
    let engine = crate::stamp::engine_dir(&o.root, &o.web_dir);
    let engine_rev = engine.as_deref().map(crate::stamp::engine_info).unwrap_or(Value::Null);
    let stamp = engine_rev["stamp"].as_str().map(String::from);
    let pkg_dir = o.web_dir.parent().map(Path::to_path_buf).unwrap_or_else(|| o.root.clone());
    let target = crate::stamp::target_dir(&o.root, Some(&pkg_dir));
    let mut cleaned = Value::Null;
    if let Some(prev) = crate::stamp::claim_target(&target, &o.package, profile, &pkg_dir) {
        log(&format!("{} was last built into {} from {prev}: cargo clean -p {}", o.package, target.display(), o.package));
        let mut ca: Vec<String> = vec!["clean".into(), "-p".into(), o.package.clone(), "--target".into(), "wasm32-unknown-unknown".into()];
        if o.release {
            ca.push("--release".into());
        } else if fast {
            ca.extend(["--profile".into(), "web-fast".into()]);
        }
        let ok = Command::new(&cmd[0]).args(&cmd[1..]).args(&ca).current_dir(&o.root).stdin(Stdio::null()).output().is_ok_and(|r| r.status.success());
        cleaned = json!({ "previous_owner": prev, "cleaned": ok });
    }
    let mut args: Vec<String> = vec![
        "build".into(),
        "--locked".into(),
        "--target".into(),
        "wasm32-unknown-unknown".into(),
        "-p".into(),
        o.package.clone(),
        "--message-format=json".into(),
    ];
    if o.release {
        args.push("--release".into());
    } else if fast {
        args.extend(["--profile".into(), "web-fast".into()]);
    }
    log(&format!("{} {}", cmd.join(" "), args.join(" ")));
    let mut cargo = Command::new(&cmd[0]);
    if let Some(st) = &stamp {
        cargo.env("WE_ENGINE_REV", st);
    }
    let out = cargo
        .args(&cmd[1..])
        .args(&args)
        .current_dir(&o.root)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| WeError::new("WE-0100", format!("cannot start `{}`: {e}", cmd[0])))?;
    steps.mark("cargo");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let root_url = format!("path+file://{}", o.root.display());
    let (mut errors, mut wasm, mut cargo_warn) = (vec![], None::<PathBuf>, 0u32);
    let mut warn_samples = vec![];
    for line in stdout.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match v["reason"].as_str() {
            Some("compiler-message") => {
                let m = &v["message"];
                let text = m["message"].as_str().unwrap_or("");
                let ours = v["package_id"]
                    .as_str()
                    .is_some_and(|p| p.starts_with(&root_url));
                let span = m["spans"]
                    .as_array()
                    .and_then(|s| s.iter().find(|x| x["is_primary"] == true));
                let at = span.map(|s| {
                    format!(
                        "{}:{}:{}",
                        s["file_name"].as_str().unwrap_or(""),
                        s["line_start"],
                        s["column_start"]
                    )
                });
                let rendered: String = m["rendered"]
                    .as_str()
                    .unwrap_or(text)
                    .chars()
                    .take(3000)
                    .collect();
                match m["level"].as_str() {
                    Some("error") if !text.starts_with("aborting due to") => {
                        errors.push(json!({ "message": text, "at": at, "code": m["code"]["code"], "rendered": rendered }))
                    }
                    Some("warning") if ours => {
                        cargo_warn += 1;
                        if warn_samples.len() < 10 && !text.contains("warning emitted") && !text.contains("warnings emitted") {
                            warn_samples.push(json!({ "message": text, "at": at }));
                        }
                    }
                    _ => {}
                }
            }
            Some("compiler-artifact") => {
                if v["target"]["name"].as_str() == Some(o.package.as_str())
                    && let Some(f) = v["filenames"].as_array().and_then(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str())
                            .find(|f| f.ends_with(".wasm"))
                    })
                {
                    wasm = Some(PathBuf::from(f));
                }
            }
            _ => {}
        }
    }
    let partial = |steps: &Steps, errors: &Vec<Value>| json!({ "steps": steps.0, "errors": errors, "cargo_warnings": cargo_warn });
    if !out.status.success() {
        let msg = errors
            .first()
            .and_then(|e| e["message"].as_str())
            .map(String::from)
            .unwrap_or_else(|| tail(&stderr, 1));
        let mut d = partial(&steps, &errors);
        if errors.is_empty() {
            d["stderr"] = json!(tail(&stderr, 25));
        }
        if let Some(lock) = stale_lock(&stderr) {
            d["lockfile"] = json!(lock);
            d["fix"] = json!(format!("cd {} && {} update --workspace --offline && we build web", pkg_dir.display(), cmd.join(" ")));
            return Err(WeError::new("WE-0113", format!("Cargo.lock out of date for the game's dependencies ({lock}): `we build` runs cargo with --locked")).detail(d));
        }
        return Err(WeError::new("WE-0100", format!("cargo build failed: {msg}")).detail(d));
    }
    let wasm = wasm
        .or_else(|| {
            let p = o
                .root
                .join("target/wasm32-unknown-unknown")
                .join(profile)
                .join(format!("{}.wasm", o.package));
            p.is_file().then_some(p)
        })
        .ok_or_else(|| {
            WeError::new("WE-0105", format!("no .wasm for package {}", o.package))
                .detail(partial(&steps, &errors))
        })?;

    if let Some(st) = &stamp
        && crate::stamp::wasm_has_stamp(&wasm, st) == Some(false)
    {
        warnings.push(json!({ "note": format!("engine stamp {st} not found in the wasm (engine crates without ENGINE_REV, or the report does not use it)") }));
    }

    // 2. wasm-bindgen
    if o.dist.exists() {
        if !o.dist.starts_with(&o.root) {
            return Err(WeError::new(
                "WE-0400",
                format!(
                    "refusing to clean dist outside the repo: {}",
                    o.dist.display()
                ),
            ));
        }
        let _ = std::fs::remove_dir_all(&o.dist);
    }
    std::fs::create_dir_all(&o.dist)
        .map_err(|e| WeError::new("WE-0108", format!("create {}: {e}", o.dist.display())))?;
    let out_name = o.package.replace('-', "_");
    // wasm-opt to run (None = skipped). Resolved before bindgen: without it a release build drops the name and
    // producers sections in wasm-bindgen instead.
    let wasm_opt: Option<Vec<String>> = if run_opt {
        let cmd = env_cmd("WE_WASM_OPT", "wasm-opt");
        let found = if cmd.len() > 1 || cmd[0].contains('/') {
            which(&cmd[0]).or_else(|| (cmd.len() > 1).then(|| PathBuf::from(&cmd[0])))
        } else {
            which(&cmd[0])
        };
        match found {
            Some(p) => Some(std::iter::once(p.display().to_string()).chain(cmd[1..].iter().cloned()).collect()),
            None if o.opt => {
                return Err(WeError::new("WE-0103", "wasm-opt not found (set WE_WASM_OPT or drop --opt)"));
            }
            None => {
                warnings.push(
                    WeError::new(
                        "WE-0801",
                        "wasm-opt not found: release wasm is NOT size-optimized (expect ~+15-25 % brotli); sizes below are not the shipping numbers",
                    )
                    .to_json(),
                );
                log("WARNING WE-0801: wasm-opt not found, skipping it (set WE_WASM_OPT or install binaryen)");
                None
            }
        }
    } else {
        None
    };
    log("wasm-bindgen");
    let strip_in_bindgen: &[&str] = if (o.release || fast) && wasm_opt.is_none() {
        &["--remove-name-section", "--remove-producers-section"]
    } else {
        &[]
    };
    let r = Command::new(&wb)
        .args(["--target", "web", "--no-typescript", "--out-dir"])
        .arg(&o.dist)
        .args(["--out-name", &out_name])
        // release without wasm-opt: drop the function-name section here (~29 MB of a 51 MB Bevy wasm; phones
        // hold the whole module in memory while compiling). With wasm-opt, its --strip-debug does it.
        .args(strip_in_bindgen)
        .arg(&wasm)
        .output()
        .map_err(|e| WeError::new("WE-0101", format!("cannot start wasm-bindgen: {e}")))?;
    if !r.status.success() {
        return Err(WeError::new("WE-0108", "wasm-bindgen failed")
            .detail(json!({ "stderr": tail(&String::from_utf8_lossy(&r.stderr), 20) })));
    }
    steps.mark("wasm-bindgen");
    let bg = o.dist.join(format!("{out_name}_bg.wasm"));

    // 3. wasm-opt
    let pre_opt_raw = file_len(&bg);
    if let Some(cmd) = &wasm_opt {
        log(&format!("{} {} (slow: minutes for a release build)", cmd.join(" "), WASM_OPT_ARGS.join(" ")));
        let tmp = o.dist.join(format!("{out_name}_bg.opt.wasm"));
        let r = Command::new(&cmd[0])
            .args(&cmd[1..])
            .args(WASM_OPT_ARGS)
            .arg(&bg)
            .arg("-o")
            .arg(&tmp)
            .output()
            .map_err(|e| WeError::new("WE-0103", format!("cannot start {}: {e}", cmd[0])))?;
        if !r.status.success() || !tmp.is_file() {
            return Err(WeError::new("WE-0103", "wasm-opt failed")
                .detail(json!({ "stderr": tail(&String::from_utf8_lossy(&r.stderr), 20) })));
        }
        std::fs::rename(&tmp, &bg).map_err(|e| WeError::new("WE-0103", e.to_string()))?;
        steps.mark("wasm-opt");
    }

    // 4. web shell
    copy_dir(&o.web_dir, &o.dist)
        .map_err(|e| WeError::new("WE-0106", format!("copy web shell: {e}")))?;
    steps.mark("copy-web");

    // 4b. streaming: cluster meshes -> base + pages, textures -> low variant + full manifest (ADR 0025)
    let stream_summary = match &o.stream {
        Some(so) => {
            let v = crate::stream::prepare_dist(&o.dist, so)?;
            steps.mark("stream");
            v
        }
        None => json!({ "off": true }),
    };

    // 5. precompress every file except already-compressed formats: code, shell, and binary assets (`.wecl`
    //    cluster meshes, `.welm` lightmaps, raw buffers: often 2-4x smaller); served with Content-Encoding.
    //    A sibling that saves < 5 % is deleted again (see `prune_useless`), so the server sends the raw file.
    let compressible = |p: &Path| is_compressible(p);
    let files = list_files(&o.dist);
    let brotli = std::env::var("WE_BROTLI")
        .ok()
        .map(PathBuf::from)
        .or_else(|| which("brotli"));
    match &brotli {
        Some(b) => {
            // q11 for release (what ships, and what the size budget is about); q5 keeps debug iterations fast.
            let q = if o.release { "11" } else { "5" };
            log(&format!("brotli -q {q}"));
            let children: Vec<_> = files
                .iter()
                .filter(|p| compressible(p))
                .filter_map(|p| {
                    Command::new(b)
                        .args(["-q", q, "-f", "-k"])
                        .arg(p)
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                        .ok()
                })
                .collect();
            for mut c in children {
                let _ = c.wait();
            }
            steps.mark("brotli");
        }
        None => warnings
            .push(WeError::new("WE-0104", "brotli not found; dist not precompressed").to_json()),
    }
    // gzip -9 for release: fallback for servers/CDNs that can't serve .br (`we serve` prefers .br).
    if o.release {
        match which("gzip") {
            Some(g) => {
                log("gzip -9");
                let children: Vec<_> = files
                    .iter()
                    .filter(|p| compressible(p))
                    .filter_map(|p| {
                        Command::new(&g)
                            .args(["-9", "-n", "-f", "-k"])
                            .arg(p)
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .spawn()
                            .ok()
                    })
                    .collect();
                for mut c in children {
                    let _ = c.wait();
                }
                steps.mark("gzip");
            }
            None => warnings.push(json!({ "note": "gzip not found: no .gz fallback in dist" })),
        }
    }

    prune_useless(&files);

    // summary
    let mut flist = vec![];
    let (mut traw, mut tbr) = (0u64, 0u64);
    for p in &files {
        let raw = file_len(p);
        let brp = PathBuf::from(format!("{}.br", p.display()));
        let br = if brp.is_file() { file_len(&brp) } else { raw };
        traw += raw;
        tbr += br;
        flist.push(json!({ "file": p.strip_prefix(&o.dist).unwrap_or(p), "raw": raw, "br": br }));
    }
    let comp = |p: &Path, ext: &str| {
        let c = PathBuf::from(format!("{}.{ext}", p.display()));
        c.is_file().then(|| file_len(&c))
    };
    let js = o.dist.join(format!("{out_name}.js"));
    let wasm_raw = file_len(&bg);
    let (wasm_br, wasm_gz) = (comp(&bg, "br"), comp(&bg, "gz"));
    let (js_raw, js_br) = (file_len(&js), comp(&js, "br"));
    // Engine core = what must arrive before the first frame besides the page: wasm + JS glue.
    let core_br = wasm_br.map(|w| w + js_br.unwrap_or(js_raw));
    let over = core_br.is_some_and(|b| b > budget_br);
    let mb = |b: u64| (b as f64 / 1e4).round() / 100.0;
    let size = json!({
        "wasm_raw": wasm_raw,
        "wasm_pre_opt_raw": pre_opt_raw,
        "wasm_br": wasm_br,
        "wasm_gz": wasm_gz,
        "js_raw": js_raw,
        "js_br": js_br,
        "core_br": core_br,
        "budget_br": budget_br,
        "budget_source": budget_src,
        "used_pct": core_br.map(|b| (b as f64 * 1000.0 / budget_br as f64).round() / 10.0),
        "within_budget": core_br.map(|_| !over),
        "wasm_opt": wasm_opt.is_some(),
    });
    if o.release {
        match core_br {
            Some(b) => log(&format!(
                "size: wasm {} MB raw ({} MB before wasm-opt) / {} MB brotli{}; JS glue {} KB brotli; core {} MB of {} MB budget ({}) -> {}",
                mb(wasm_raw),
                mb(pre_opt_raw),
                mb(wasm_br.unwrap_or(0)),
                wasm_gz.map(|g| format!(" / {} MB gzip", mb(g))).unwrap_or_default(),
                js_br.unwrap_or(js_raw) / 1000,
                mb(b),
                mb(budget_br),
                budget_src,
                if over { "OVER BUDGET (WE-0800)" } else { "ok" },
            )),
            None => log(&format!("size: wasm {} MB raw; no brotli -> budget not checked (WE-0104)", mb(wasm_raw))),
        }
    }
    for w in &warn_samples {
        warnings.push(json!({ "cargo": w }));
    }
    let summary = json!({
        "ok": !(o.release && over),
        "package": o.package,
        "profile": profile,
        "engine_rev": engine_rev,
        "target_dir": target,
        "target_guard": cleaned,
        "opt": wasm_opt.is_some(),
        "dist": o.dist,
        "duration_ms": t0.elapsed().as_millis() as u64,
        "steps": steps.0,
        "wasm": { "raw": wasm_raw, "br": wasm_br, "gz": wasm_gz, "budget_br": budget_br },
        "size": size,
        "stream": stream_summary,
        "total": { "raw": traw, "br": tbr },
        "files": flist,
        "cargo_warnings": cargo_warn,
        "warnings": warnings,
        "errors": [],
    });
    let _ = std::fs::write(
        o.dist.join("we-build.json"),
        serde_json::to_string_pretty(&json!({ "package": o.package, "profile": profile, "engine_rev": summary["engine_rev"], "package_dir": pkg_dir }))
            .unwrap_or_default(),
    );
    if o.release && over {
        return Err(WeError::new(
            "WE-0800",
            format!(
                "release core {} bytes brotli (wasm {} + JS {}) > budget {} ({budget_src}); dist/ was written anyway",
                core_br.unwrap_or(0),
                wasm_br.unwrap_or(0),
                js_br.unwrap_or(js_raw),
                budget_br
            ),
        )
        .detail(summary));
    }
    Ok(summary)
}

/// Formats that are already entropy-coded: precompressing them wastes build time for < 1 %.
const PRECOMPRESSED_EXT: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "avif", "ico", "mp3", "mp4", "m4a", "ogg", "opus", "webm", "woff",
    "woff2", "zip", "gz", "br", "zst", "basis",
];

pub fn is_compressible(p: &Path) -> bool {
    let ext = p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase());
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
    !name.starts_with('.') && !ext.is_some_and(|e| PRECOMPRESSED_EXT.contains(&e.as_str()))
}

/// Removes `.br`/`.gz` siblings that are not at least 5 % smaller than the file (e.g. KTX2 with zstd inside).
fn prune_useless(files: &[PathBuf]) {
    for p in files {
        let raw = file_len(p);
        for ext in ["br", "gz"] {
            let c = PathBuf::from(format!("{}.{ext}", p.display()));
            if c.is_file() && file_len(&c) * 100 >= raw * 95 {
                let _ = std::fs::remove_file(&c);
            }
        }
    }
}

fn copy_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let to = dst.join(e.file_name());
        if e.file_type()?.is_dir() {
            std::fs::create_dir_all(&to)?;
            copy_dir(&e.path(), &to)?;
        } else {
            std::fs::copy(e.path(), to)?;
        }
    }
    Ok(())
}

pub fn list_files(d: &Path) -> Vec<PathBuf> {
    let mut v = vec![];
    if let Ok(rd) = std::fs::read_dir(d) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                v.extend(list_files(&p));
            } else if !matches!(p.extension().and_then(|x| x.to_str()), Some("br" | "gz")) {
                v.push(p);
            }
        }
    }
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_assets_are_precompressed_media_is_not() {
        for f in ["a_bg.wasm", "x.js", "assets/bake/cabin.welm", "assets/tree-1.wecl", "data.bin", "m.ktx2", "index.html"] {
            assert!(is_compressible(Path::new(f)), "{f}");
        }
        for f in ["icon-192.png", "t.JPG", "a.wasm.br", "a.wasm.gz", "font.woff2", "assets/.gitkeep"] {
            assert!(!is_compressible(Path::new(f)), "{f}");
        }
    }

    #[test]
    fn useless_siblings_are_pruned() {
        let d = std::env::temp_dir().join(format!("we-build-prune-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (a, b) = (d.join("a.welm"), d.join("b.ktx2"));
        std::fs::write(&a, vec![0u8; 1000]).unwrap();
        std::fs::write(d.join("a.welm.br"), vec![0u8; 100]).unwrap();
        std::fs::write(&b, vec![0u8; 1000]).unwrap();
        std::fs::write(d.join("b.ktx2.br"), vec![0u8; 990]).unwrap();
        prune_useless(&[a, b]);
        assert!(d.join("a.welm.br").is_file() && !d.join("b.ktx2.br").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// `cargo --locked` refused to touch an outdated lock file (a dependency was added or changed in Cargo.toml):
/// the lock file path, from cargo's stderr.
pub fn stale_lock(stderr: &str) -> Option<String> {
    // cargo 1.8x: "the lock file X needs to be updated but --locked was passed";
    // newer: "cannot update the lock file X because --locked was passed"
    let line = stderr.lines().find(|l| l.contains("--locked was passed") && l.contains("lock file"))?;
    let rest = line.split("lock file ").nth(1).unwrap_or("Cargo.lock");
    let path = rest.split(" needs to be updated").next().unwrap_or(rest).split(" because").next().unwrap_or(rest);
    Some(path.trim().to_string())
}

#[cfg(test)]
mod lock_tests {
    #[test]
    fn stale_lock_detected() {
        let e = "    Updating crates.io index\nerror: the lock file /g/we2/Cargo.lock needs to be updated but --locked was passed to prevent this\nIf you want to try to generate the lock file without accessing the network, remove the --locked flag and use --offline instead.\n";
        assert_eq!(super::stale_lock(e).as_deref(), Some("/g/we2/Cargo.lock"));
        let e = "error: cannot update the lock file /g/b2g/Cargo.lock because --locked was passed to prevent this\nhelp: to generate";
        assert_eq!(super::stale_lock(e).as_deref(), Some("/g/b2g/Cargo.lock"));
        assert_eq!(super::stale_lock("error[E0425]: cannot find value"), None);
    }
}
