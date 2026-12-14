use serde_json::{Value, json};

fn human(cmd: &str, v: &Value) -> Option<String> {
    match cmd {
        "run" if v["frame_ms"].is_object() => Some(format!(
            "{} run={} frame p50 {} / p95 {} ms (max {}), first frame {} ms, steady {} ms, load {} ms, errors {}\n  {}",
            v["device"].as_str().unwrap_or(""),
            v["run"].as_str().unwrap_or(""),
            v["frame_ms"]["p50"],
            v["frame_ms"]["p95"],
            v["frame_ms"]["max"],
            v["first_frame_ms"],
            v["steady_frame_ms"],
            v["load_ms"],
            v["errors"].as_array().map_or(0, |a| a.len()),
            v["ua"].as_str().unwrap_or("")
        ) + &if v["gpu_ms"].is_object() { format!("\n  gpu p50 {} / p95 {} ms (reason {})", v["gpu_ms"]["p50"], v["gpu_ms"]["p95"], v["gpu_ms"]["reason"]) } else { String::new() }
          + &if v["governor"].is_object() { format!("\n  governor {} level {}/{} decisions {} vs_start {}", v["governor"]["profile"], v["governor"]["level"], v["governor"]["max_level"], v["governor"]["decisions"], v["governor"]["vs_start"]) } else { String::new() }
          + &if v["wgsl_compat"].is_object() { format!("\n  wgsl_compat {}", v["wgsl_compat"]) } else { String::new() }
          + &if v["scene"].is_object() { format!("\n  scene {}", v["scene"]) } else { String::new() }
          + &if v["tabs_closed"].is_number() { format!("\n  tabs closed {}", v["tabs_closed"]) } else { String::new() }),
        "snapshot" if v["poses"].is_array() => Some(format!(
            "snapshot {} run={} {} -> {}\n{}",
            v["device"].as_str().unwrap_or(""),
            v["run"].as_str().unwrap_or(""),
            if v["ok"] == true { "PASS" } else { "FAIL" },
            v["dir"].as_str().unwrap_or(""),
            v["poses"].as_array().into_iter().flatten().map(|p| if p["flip_mean"].is_null() { format!(
                "  {:<8} {} {}{}",
                p["pose"].as_str().unwrap_or(""),
                if p["ok"] == true { "ok  " } else { "FAIL" },
                p["code"].as_str().map(|c| format!("{c} {}", p["message"].as_str().unwrap_or(""))).unwrap_or_else(|| "no previous reference".into()),
                if p["updated_ref"] == true { "  (reference updated)" } else { "" },
            ) } else { format!(
                "  {:<8} {} flip mean {} p95 {} max {} psnr {} dB changed px {}{}{}",
                p["pose"].as_str().unwrap_or(""),
                if p["ok"] == true { "ok  " } else { "FAIL" },
                p["flip_mean"], p["flip_p95"], p["flip_max"],
                if p["psnr_db"].is_null() { "inf".to_string() } else { p["psnr_db"].to_string() },
                p["pixels_changed"],
                p["code"].as_str().map(|c| format!("  {c} {}", p["message"].as_str().unwrap_or(""))).unwrap_or_default(),
                if p["updated_ref"] == true { "  (reference updated)" } else { "" },
            ) }).collect::<Vec<_>>().join("\n")
        )),
        "build" if v["ok"] == true => Some(format!(
            "built {} ({}{}) in {} ms -> {}\n  wasm {} B raw / {} B brotli; total {} / {}; cargo warnings {}; warnings {}{}{}",
            v["package"].as_str().unwrap_or(""),
            v["profile"].as_str().unwrap_or(""),
            if v["opt"] == true { "+wasm-opt" } else { "" },
            v["duration_ms"],
            v["dist"].as_str().unwrap_or(""),
            v["wasm"]["raw"],
            v["wasm"]["br"],
            v["total"]["raw"],
            v["total"]["br"],
            v["cargo_warnings"],
            v["warnings"].as_array().map_or(0, |a| a.len()),
            if v["profile"] == "release" && v["size"]["core_br"].is_u64() {
                format!(
                    "\n  core (wasm + JS) {} B brotli = {}% of {} B budget ({}){}",
                    v["size"]["core_br"], v["size"]["used_pct"], v["size"]["budget_br"],
                    v["size"]["budget_source"].as_str().unwrap_or(""),
                    if v["size"]["wasm_opt"] == true { "" } else { "  [wasm-opt skipped: not shipping size, WE-0801]" }
                )
            } else {
                String::new()
            },
            v["warnings"].as_array().into_iter().flatten()
                .filter_map(|w| w["code"].as_str().map(|c| format!("\n  warning {c}: {}", w["message"].as_str().unwrap_or(""))))
                .collect::<String>()
        )),
        "budget" => v["table"].as_str().map(|t| t.trim_end().to_string()),
        "report" if v["markdown"].is_string() => v["markdown"].as_str().map(|t| t.trim_end().to_string()),
        _ => None,
    }
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let json_out = argv.iter().any(|a| a == "--json");
    let cmd = argv
        .iter()
        .find(|a| !a.starts_with('-'))
        .cloned()
        .unwrap_or_default();
    match we_cli::execute(&argv) {
        Ok(Value::String(s)) => print!("{s}"),
        Ok(v) if json_out => println!("{v}"),
        Ok(v) => println!(
            "{}",
            human(&cmd, &v).unwrap_or_else(|| serde_json::to_string_pretty(&v).unwrap_or_default())
        ),
        Err(e) => {
            if json_out {
                println!("{}", json!({ "ok": false, "error": e.to_json() }));
            } else {
                eprintln!("{e}");
                // `we report --profile`: the human report (verdict line above)
                if let Some(md) = e.detail["markdown"].as_str() {
                    eprintln!("\n{}", md.trim_end());
                }
                // `we budget` already printed its table in the message
                if !e.detail.is_null() && e.code != "WE-0500" && e.code != "WE-1000" {
                    eprintln!(
                        "{}",
                        serde_json::to_string_pretty(&e.detail).unwrap_or_default()
                    );
                }
            }
            std::process::exit(1);
        }
    }
}
