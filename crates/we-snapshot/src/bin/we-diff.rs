//! `we-diff a.png b.png [--heatmap out.png] [--json] [--max-mean X] [--max-p95 X]
//!          [--max-over-pct X] [--pixel-threshold T] [--ppd P]`
//!
//! Compares `b` (test) against `a` (reference) with LDR-FLIP and PSNR.
//! Exit codes: 0 = within thresholds, 1 = over a threshold, 2 = usage / IO / size error.

use std::process::ExitCode;
use we_snapshot::{DiffOptions, diff, heatmap, load_png, save_png};

const USAGE: &str = "usage: we-diff <reference.png> <test.png> [--heatmap out.png] [--json] \
[--max-mean X] [--max-p95 X] [--max-over-pct X] [--pixel-threshold T (0.1)] [--ppd P (67.02)]";

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("we-diff: {e}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mut files = Vec::new();
    let (mut heat, mut json) = (None, false);
    let (mut max_mean, mut max_p95, mut max_over) = (None::<f32>, None::<f32>, None::<f32>);
    let mut opt = DiffOptions::default();
    let num = |v: Option<String>, k: &str| -> Result<f32, Box<dyn std::error::Error>> {
        Ok(v.ok_or(format!("{k} needs a value"))?.parse::<f32>().map_err(|e| format!("{k}: {e}"))?)
    };
    while let Some(a) = args.next() {
        match a.as_str() {
            "--heatmap" => heat = Some(args.next().ok_or("--heatmap needs a path")?),
            "--json" => json = true,
            "--max-mean" => max_mean = Some(num(args.next(), &a)?),
            "--max-p95" => max_p95 = Some(num(args.next(), &a)?),
            "--max-over-pct" => max_over = Some(num(args.next(), &a)?),
            "--pixel-threshold" => opt.pixel_threshold = num(args.next(), &a)?,
            "--ppd" => opt.ppd = num(args.next(), &a)?,
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(ExitCode::SUCCESS);
            }
            s if s.starts_with("--") => return Err(format!("unknown flag {s}").into()),
            _ => files.push(a),
        }
    }
    let [ra, rb] = files.as_slice() else { return Err("need exactly two images".into()) };
    let a = load_png(ra).map_err(|e| format!("{ra}: {e}"))?;
    let b = load_png(rb).map_err(|e| format!("{rb}: {e}"))?;
    let (r, map) = diff(&a, &b, opt)?;
    if let Some(p) = &heat {
        save_png(p, &heatmap(&map))?;
    }
    let mut fails = Vec::new();
    if let Some(m) = max_mean { if r.flip_mean > m { fails.push(format!("flip_mean {:.4} > {m}", r.flip_mean)); } }
    if let Some(m) = max_p95 { if r.flip_p95 > m { fails.push(format!("flip_p95 {:.4} > {m}", r.flip_p95)); } }
    if let Some(m) = max_over { if r.pct_over > m { fails.push(format!("pct_over {:.3} > {m}", r.pct_over)); } }
    if json {
        let j = r.to_json();
        let fails_json: Vec<String> = fails.iter().map(|f| format!("\"{f}\"")).collect();
        println!("{},\"pass\":{},\"failures\":[{}]}}", &j[..j.len() - 1], fails.is_empty(), fails_json.join(","));
    } else {
        let psnr = if r.psnr_db.is_finite() { format!("{:.2} dB", r.psnr_db) } else { "inf".into() };
        println!(
            "FLIP mean {:.4}  median {:.4}  p95 {:.4}  max {:.4} | PSNR {psnr} | >{} : {:.3}% px | changed px {} / {}",
            r.flip_mean, r.flip_median, r.flip_p95, r.flip_max, r.pixel_threshold, r.pct_over, r.pixels_changed,
            r.width as u64 * r.height as u64
        );
        for f in &fails {
            println!("FAIL {f}");
        }
    }
    Ok(if fails.is_empty() { ExitCode::SUCCESS } else { ExitCode::from(1) })
}
