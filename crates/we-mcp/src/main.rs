//! we-mcp: MCP server over stdio (newline-delimited JSON-RPC 2.0). Hand-written: initialize, ping,
//! tools/list, tools/call. Tools map 1:1 onto `we` subcommands via `we_cli::execute`, so CLI and MCP
//! can't drift. stdout carries protocol only; all logs go to stderr.

use serde_json::{Value, json};
use std::io::{BufRead, Write};

const PROTOCOL: &str = "2025-06-18";

fn tools() -> Value {
    json!([
        {
            "name": "we_build",
            "description": "Build the web target: cargo (wasm32) -> wasm-bindgen -> wasm-opt (release) -> brotli (+gzip in release) -> dist/. Returns sizes (raw/brotli/gzip; `size` = engine core wasm+JS vs the brotli budget), step timings, cargo errors with file:line, warnings. release=true is the shipping artifact (fat LTO, ~10 min cold); over the size budget it fails with WE-0800 (dist still written). Failure codes WE-01xx, WE-08xx.",
            "inputSchema": { "type": "object", "properties": {
                "release": { "type": "boolean", "description": "shipping build: fat LTO + wasm-opt -Oz + .br/.gz + size budget check (frame and size numbers are only meaningful in release)" },
                "opt": { "type": "boolean", "description": "require wasm-opt -Oz (also for debug; error WE-0103 if missing)" },
                "no_opt": { "type": "boolean", "description": "skip wasm-opt even in release (quick size estimate, not the shipping artifact)" },
                "profile": { "type": "string", "description": "device profile whose download.wasm_br_mb is the size budget (default 4 MB)" },
                "dist": { "type": "string", "description": "output dir (default dist/)" },
                "package": { "type": "string", "description": "cargo package (default bevy-web-spike)" },
                "web": { "type": "string", "description": "dir with index.html shell" }
            } }
        },
        {
            "name": "we_run",
            "description": "Open the built page on a real device, wait for its final report and return frame p50/p95/max ms, first/steady frame, load time, errors (WE codes with hints) and the stage timeline. Starts a dev server if none is running. iphone needs https (dev CA) and a paired, unlocked phone; use dry_run to only get the launch command.",
            "inputSchema": { "type": "object", "required": ["device"], "properties": {
                "device": { "type": "string", "description": "mac-chrome | mac-safari | win-chrome (on Windows) | iphone | iphone:<udid|name> (see we_devices)" },
                "query": { "type": "string", "description": "extra URL query for the page, e.g. 'scene=forest&q=low'" },
                "timeout": { "type": "integer", "description": "seconds to wait for the final report (default 60, iphone 120)" },
                "port": { "type": "integer", "description": "dev server port (default first free in 4350-4359)" },
                "host": { "type": "string", "description": "host/IP in the page URL (iphone default: IP of the Mac's physical interface)" },
                "dry_run": { "type": "boolean", "description": "do not launch; return url + command" },
                "keep_open": { "type": "boolean", "description": "leave the browser tab open (default: closed after the report)" }
            } }
        },
        {
            "name": "we_snapshot",
            "description": "Capture deterministic frames at named camera poses on a device (web page `?pose=&snapshot=1`, or the native binary) and diff each against reference PNGs with LDR-FLIP + PSNR. Returns per-pose flip_mean/p95/max, psnr_db, pixels_changed, heatmap path, ok, and WE-06xx codes with hints on failure. update_ref=true blesses the captures as new references.",
            "inputSchema": { "type": "object", "required": ["device"], "properties": {
                "device": { "type": "string", "description": "mac-chrome | mac-safari | win-chrome (on Windows) | iphone | native" },
                "poses": { "type": "string", "description": "comma-separated pose names (default start,cabin,forest)" },
                "ref": { "type": "string", "description": "reference dir (default spikes/bevy-web/ref)" },
                "max_mean": { "type": "number", "description": "fail when FLIP mean exceeds this (default 0.001 = same GPU/backend)" },
                "max_p95": { "type": "number", "description": "fail when FLIP p95 exceeds this (optional)" },
                "update_ref": { "type": "boolean", "description": "copy captures over the references (bless)" },
                "timeout": { "type": "integer", "description": "seconds to wait for all snapshots" },
                "port": { "type": "integer", "description": "dev server port" },
                "host": { "type": "string", "description": "host/IP in the page URL" },
                "query": { "type": "string", "description": "extra page query, e.g. 'w=1280&h=720'" },
                "bin": { "type": "string", "description": "native: path to the binary" },
                "keep_open": { "type": "boolean", "description": "leave the browser tab open" }
            } }
        },
        {
            "name": "we_budget",
            "description": "Check a run report (+ dist sizes) against a device profile: pass/fail per budget (GPU p95, frame p95, first frame, download, wasm, triangles, draw calls, shader compile, governor saturation/thermal) with WE-05xx codes and hints.",
            "inputSchema": { "type": "object", "required": ["profile"], "properties": {
                "profile": { "type": "string", "description": "iphone-15 | iphone-11 | iphone-16e | mac-m1 | desktop-mid | android-mid | path/to/profile.ron" },
                "report": { "type": "string", "description": "run id, 'last' (default), or a report/run-log file" },
                "dist": { "type": "string", "description": "dist dir for download/wasm size budgets" }
            } }
        },
        {
            "name": "we_devices",
            "description": "List run targets (Mac browsers, paired iPhones with availability reason), the Mac LAN IP and running dev servers.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "we_report",
            "description": "Summary of a past run from .we/runs (default: latest). list=true lists recent runs; raw=true adds every report line.",
            "inputSchema": { "type": "object", "properties": {
                "run": { "type": "string" }, "list": { "type": "boolean" }, "raw": { "type": "boolean" }
            } }
        },
        {
            "name": "we_report_profile",
            "description": "THE answer to 'is it done for <device>?': the quality compiler report for a device profile. Lists every substitution the engine makes on that profile vs maximum quality (resolution scale, MSAA, cluster LOD px, shadow map size/cascades, volumetric fog, reflections = water/mirrors/probes/ProbeLit, texture format ASTC/BC7/ETC2 vs RGBA8, physics step/substeps/deformables), each with download bytes, ms saved (a `we run` with that knob back at max) and FLIP vs the max-quality frame on the poses; the overall mean FLIP vs the C5 threshold 0.15; `we budget` pass/fail; and `verdict_ru`/`verdict_en` lines to paste ('Готово для iPhone 11: p95 31 мс (бюджет 33,3), бюджеты пройдены, заменено 6 вещей, средний FLIP 0,07; самое заметное — …'). source=device (governed run on the device, or knobs from run=<id>) or emulated (emulate=true: Mac Chrome at the profile's resolution with its start knobs, an estimate). Takes ~10 min for 5 poses on a Mac (poses=start: ~3 min; skip_flip: ~2 min). Not ready -> WE-1000 with the report in detail. Codes WE-10xx.",
            "inputSchema": { "type": "object", "required": ["profile"], "properties": {
                "profile": { "type": "string", "description": "iphone-15 | iphone-11 | iphone-16e | mac-m1 | desktop-mid | android-mid | path/to/profile.ron" },
                "emulate": { "type": "boolean", "description": "no device: desktop Chrome at the profile's panel resolution, start knobs, no governor (labelled estimate)" },
                "device": { "type": "string", "description": "device for the governed run and the ms toggles: iphone | iphone:<udid> | mac-chrome (default for mac-m1/desktop-mid)" },
                "run": { "type": "string", "description": "take the chosen knobs from this finished device run ('last' or id) instead of a new governed run" },
                "poses": { "type": "string", "description": "comma-separated subset of poses for FLIP (default: the crate's poses)" },
                "skip_flip": { "type": "boolean", "description": "no snapshots/FLIP (fastest)" },
                "skip_ms": { "type": "boolean", "description": "no per-substitution toggle runs (base run only)" },
                "frames": { "type": "integer", "description": "frames sampled per run (default 300)" },
                "port": { "type": "integer" }, "timeout": { "type": "integer" }, "dist": { "type": "string" }
            } }
        },
        {
            "name": "we_new",
            "description": "Scaffold a game crate on the `we` facade (same as `we new`): Cargo.toml, src/main.rs (night-forest walker), PWA shell in web/, tools/gen-assets.sh, README for agents; outside a workspace also Cargo.lock (engine versions) and .cargo/config.toml (shared target dir). Returns dir, files and the next commands. Codes WE-0400 (bad name / dir not empty), WE-0107 (engine checkout not found).",
            "inputSchema": { "type": "object", "required": ["name"], "properties": {
                "name": { "type": "string", "description": "crate name: lowercase letters, digits, '-' or '_', starting with a letter (also the dir name)" },
                "dir": { "type": "string", "description": "parent directory to create <name>/ in (default: the server's current directory)" },
                "force": { "type": "boolean", "description": "overwrite template files in a non-empty <dir>/<name>" },
                "template": { "type": "string", "description": "template (default and only: walker)" },
                "engine": { "type": "string", "description": "engine checkout to depend on (default: $WE_ENGINE or the checkout we-mcp was built from)" }
            } }
        },
        {
            "name": "we_errors",
            "description": "Look up a WE-xxxx error code -> title and fix hint; without code, list the whole registry.",
            "inputSchema": { "type": "object", "properties": { "code": { "type": "string", "description": "e.g. WE-0002" } } }
        }
    ])
}

/// MCP tool call -> `we` argv.
fn argv_for(name: &str, a: &Value) -> Result<Vec<String>, String> {
    let mut v: Vec<String> = vec![];
    let s = |k: &str| {
        a[k].as_str()
            .map(String::from)
            .or_else(|| a[k].as_i64().map(|n| n.to_string()))
    };
    let b = |k: &str| a[k].as_bool() == Some(true);
    let num = |k: &str| a[k].as_f64().map(|n| n.to_string()).or_else(|| a[k].as_str().map(String::from));
    let opt = |v: &mut Vec<String>, flag: &str, val: Option<String>| {
        if let Some(x) = val {
            v.push(format!("--{flag}"));
            v.push(x);
        }
    };
    match name {
        "we_build" => {
            v.extend(["build".into(), "web".into()]);
            if b("release") {
                v.push("--release".into());
            }
            if b("opt") {
                v.push("--opt".into());
            }
            if b("no_opt") {
                v.push("--no-opt".into());
            }
            for k in ["profile", "package", "web", "dist"] {
                opt(&mut v, k, s(k));
            }
        }
        "we_run" => {
            v.push("run".into());
            opt(
                &mut v,
                "device",
                Some(s("device").ok_or("device is required")?),
            );
            opt(&mut v, "query", s("query"));
            opt(&mut v, "timeout", s("timeout"));
            opt(&mut v, "port", s("port"));
            opt(&mut v, "host", s("host"));
            if b("dry_run") {
                v.push("--dry-run".into());
            }
            if b("keep_open") {
                v.push("--keep-open".into());
            }
        }
        "we_snapshot" => {
            v.push("snapshot".into());
            opt(&mut v, "device", Some(s("device").ok_or("device is required")?));
            for k in ["poses", "ref", "timeout", "port", "host", "query", "bin"] {
                opt(&mut v, k, s(k));
            }
            opt(&mut v, "max-mean", num("max_mean"));
            opt(&mut v, "max-p95", num("max_p95"));
            if b("update_ref") {
                v.push("--update-ref".into());
            }
            if b("keep_open") {
                v.push("--keep-open".into());
            }
        }
        "we_budget" => {
            v.push("budget".into());
            opt(&mut v, "profile", Some(s("profile").ok_or("profile is required")?));
            opt(&mut v, "report", s("report"));
            opt(&mut v, "dist", s("dist"));
        }
        "we_report_profile" => {
            v.push("report".into());
            opt(&mut v, "profile", Some(s("profile").ok_or("profile is required")?));
            for k in ["device", "run", "poses", "frames", "port", "timeout", "dist"] {
                opt(&mut v, k, s(k));
            }
            for (k, flag) in [("emulate", "--emulate"), ("skip_flip", "--skip-flip"), ("skip_ms", "--skip-ms")] {
                if b(k) {
                    v.push(flag.into());
                }
            }
        }
        "we_devices" => v.push("devices".into()),
        "we_report" => {
            v.push("report".into());
            opt(&mut v, "run", s("run"));
            if b("list") {
                v.push("--list".into());
            }
            if b("raw") {
                v.push("--raw".into());
            }
        }
        "we_new" => {
            v.push("new".into());
            v.push(s("name").ok_or("name is required")?);
            for k in ["dir", "template", "engine"] {
                opt(&mut v, k, s(k));
            }
            if b("force") {
                v.push("--force".into());
            }
        }
        "we_errors" => {
            v.push("errors".into());
            if let Some(c) = s("code") {
                v.push(c);
            }
        }
        _ => return Err(format!("unknown tool {name}")),
    }
    Ok(v)
}

fn call_tool(params: &Value) -> Value {
    let name = params["name"].as_str().unwrap_or("");
    let args = if params["arguments"].is_object() {
        params["arguments"].clone()
    } else {
        json!({})
    };
    let (text, is_err) = match argv_for(name, &args) {
        Err(m) => (
            json!({ "ok": false, "error": we_cli::errors::WeError::new("WE-0400", m).to_json() }),
            true,
        ),
        Ok(argv) => {
            eprintln!("we-mcp: we {}", argv.join(" "));
            match we_cli::execute(&argv) {
                Ok(v) => (v, false),
                Err(e) => (json!({ "ok": false, "error": e.to_json() }), true),
            }
        }
    };
    json!({ "content": [{ "type": "text", "text": text.to_string() }], "isError": is_err })
}

fn handle(msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg["method"].as_str().unwrap_or("");
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or(PROTOCOL),
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": { "name": "we", "version": env!("CARGO_PKG_VERSION") },
            "instructions": "we: 3D engine for agents. New game: we_new name=<crate> dir=<parent> (then sh tools/gen-assets.sh in it). Loop: we_build (release for real numbers) -> we_run device=mac-chrome|mac-safari|iphone -> read frame_ms/gpu_ms/errors -> we_snapshot (frames vs references, FLIP) -> we_budget profile=<device> -> fix -> repeat. Every error has a WE-xxxx code and a hint; we_errors explains codes. See llms.txt in the repo."
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools() })),
        "tools/call" => Ok(call_tool(&msg["params"])),
        m if m.starts_with("notifications/") => return None,
        _ => Err(json!({ "code": -32601, "message": format!("method not found: {method}") })),
    };
    let id = id?; // notifications get no response
    Some(match result {
        Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
        Err(e) => json!({ "jsonrpc": "2.0", "id": id, "error": e }),
    })
}

fn main() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<Value>(&line) {
            Err(e) => Some(
                json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": format!("parse error: {e}") } }),
            ),
            Ok(Value::Array(batch)) => {
                let r: Vec<Value> = batch.iter().filter_map(handle).collect();
                (!r.is_empty()).then_some(Value::Array(r))
            }
            Ok(m) => handle(&m),
        };
        if let Some(r) = resp {
            let _ = writeln!(out, "{r}");
            let _ = out.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_and_budget_argv() {
        let v = argv_for("we_snapshot", &json!({ "device": "mac-chrome", "poses": "start,cabin", "max_mean": 0.002, "update_ref": true, "port": 4400 })).unwrap();
        assert_eq!(v.join(" "), "snapshot --device mac-chrome --poses start,cabin --port 4400 --max-mean 0.002 --update-ref");
        let v = argv_for("we_budget", &json!({ "profile": "mac-m1" })).unwrap();
        assert_eq!(v.join(" "), "budget --profile mac-m1");
        assert!(argv_for("we_snapshot", &json!({})).is_err());
        let v = argv_for("we_report_profile", &json!({ "profile": "iphone-11", "emulate": true, "poses": "start,lake", "skip_flip": true, "port": 4510 })).unwrap();
        assert_eq!(v.join(" "), "report --profile iphone-11 --poses start,lake --port 4510 --emulate --skip-flip");
        assert!(argv_for("we_report_profile", &json!({})).is_err());
        // every listed tool maps to argv
        for t in tools().as_array().unwrap() {
            let name = t["name"].as_str().unwrap();
            let args = json!({ "device": "native", "profile": "mac-m1", "name": "demo" });
            assert!(argv_for(name, &args).is_ok(), "{name}");
        }
    }

    #[test]
    fn we_new_argv() {
        let v = argv_for("we_new", &json!({ "name": "night-walk", "dir": "/tmp/games", "force": true })).unwrap();
        assert_eq!(v.join(" "), "new night-walk --dir /tmp/games --force");
        assert_eq!(argv_for("we_new", &json!({ "name": "a" })).unwrap().join(" "), "new a");
        assert!(argv_for("we_new", &json!({ "dir": "/tmp" })).is_err());
    }

    /// End to end through the MCP handler: scaffolds into a temp dir that sits inside a (fake) workspace,
    /// so `we new` writes files only (no `cargo update`), then refuses a second run without `force`.
    #[test]
    fn we_new_scaffolds_over_mcp() {
        let ws = std::env::temp_dir().join(format!("we-mcp-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("Cargo.toml"), "[workspace]\nmembers = []\n").unwrap();
        let call = |args: Value| {
            let r = handle(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "we_new", "arguments": args } })).unwrap();
            let res = &r["result"];
            let body: Value = serde_json::from_str(res["content"][0]["text"].as_str().unwrap()).unwrap();
            (res["isError"] == true, body)
        };
        let (err, body) = call(json!({ "name": "mcp-demo", "dir": ws.display().to_string() }));
        assert!(!err, "{body}");
        assert_eq!(body["ok"], true);
        assert_eq!(body["standalone"], true); // games get their own [workspace] unless --member (0014-facade-fixes)
        let game = ws.join("mcp-demo");
        for f in ["Cargo.toml", "src/main.rs", "web/index.html", "tools/gen-assets.sh", "README.md"] {
            assert!(game.join(f).is_file(), "{f} missing");
        }
        assert!(std::fs::read_to_string(game.join("web/index.html")).unwrap().contains("mcp_demo_bg.wasm"));
        let (err, body) = call(json!({ "name": "mcp-demo", "dir": ws.display().to_string() }));
        assert!(err && body["error"]["code"] == "WE-0400", "{body}");
        let (err, body) = call(json!({ "name": "mcp-demo", "dir": ws.display().to_string(), "force": true }));
        assert!(!err, "{body}");
        let (err, body) = call(json!({ "name": "Bad Name", "dir": ws.display().to_string() }));
        assert!(err && body["error"]["code"] == "WE-0400", "{body}");
        let _ = std::fs::remove_dir_all(&ws);
    }
}
