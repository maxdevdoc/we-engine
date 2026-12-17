//! Which texture types does each pipeline of a page load really use?
//!
//! On WebKit (iPhone 11, ADR 0027) a cold pipeline costs ~0.42 s per *texture type used* by a stage (depth
//! ~0.22 s, multisampled ~0.15 s); unused bindings are free. This prints, for a run made with `?shaderdump=1`,
//! every built pipeline with the texture types its entry points reach and the cost that predicts, next to the
//! measured `gpu_ms`: the list of what to cut for a faster cold load.
//!
//!   we run --device mac-safari --query 'shaderdump=1&shadersalt=7'
//!   WE_PIPE_RUN=.we/runs/<id>.jsonl cargo test -p we-compat --test pipeline_cost -- --ignored --nocapture
use std::collections::{BTreeMap, BTreeSet, HashMap};

use naga::valid::{Capabilities, GlobalUse, ValidationFlags, Validator};
use naga::{ImageClass, ImageDimension, ScalarKind, TypeInner};
use serde_json::Value;

/// The name of a texture type as the cost model counts it, and its cold cost in ms on the A13.
fn texture_type(inner: &TypeInner) -> Option<(String, f64)> {
    let TypeInner::Image { dim, arrayed, class } = inner else { return None };
    let d = match dim {
        ImageDimension::D1 => "1d",
        ImageDimension::D2 => "2d",
        ImageDimension::D3 => "3d",
        ImageDimension::Cube => "cube",
    };
    let a = if *arrayed { "_array" } else { "" };
    Some(match class {
        ImageClass::Depth { multi } => (format!("depth{}_{d}{a}", if *multi { "_ms" } else { "" }), 225.0),
        ImageClass::Sampled { multi: true, .. } => (format!("ms_{d}{a}"), 146.0),
        ImageClass::Sampled { kind, .. } => {
            let k = match kind {
                ScalarKind::Uint => "u32",
                ScalarKind::Sint => "i32",
                _ => "f32",
            };
            (format!("{d}{a}<{k}>"), 420.0)
        }
        ImageClass::Storage { .. } => (format!("storage_{d}{a}"), 420.0),
        _ => (format!("other_{d}{a}"), 420.0),
    })
}

/// Texture types reached by entry point `ep` of `code` (None: the module does not parse/validate here). An empty
/// `ep` (the descriptor named none) is the module's only entry point of `stage`.
fn used_types(code: &str, ep: &str, stage: naga::ShaderStage) -> Option<BTreeMap<String, f64>> {
    let debug = std::env::var_os("WE_PIPE_DEBUG").is_some();
    let module = naga::front::wgsl::parse_str(code).map_err(|e| if debug { eprintln!("parse: {}", e.emit_to_string(code)) }).ok()?;
    let info = Validator::new(ValidationFlags::empty(), Capabilities::all())
        .validate(&module)
        .map_err(|e| if debug { eprintln!("validate: {e:?}") })
        .ok()?;
    let i = module.entry_points.iter().position(|e| if ep.is_empty() { e.stage == stage } else { e.name == ep })?;
    let fi = info.get_entry_point(i);
    let mut out = BTreeMap::new();
    for (h, g) in module.global_variables.iter() {
        if fi[h] == GlobalUse::empty() {
            continue;
        }
        let mut inner = &module.types[g.ty].inner;
        if let TypeInner::BindingArray { base, .. } = inner {
            inner = &module.types[*base].inner;
        }
        if let Some((name, ms)) = texture_type(inner) {
            out.insert(name, ms);
        }
    }
    Some(out)
}

#[test]
fn cost_model_counts_only_used_textures() {
    let code = "
        @group(0) @binding(0) var a: texture_2d<f32>;
        @group(0) @binding(1) var b: texture_2d<f32>;
        @group(0) @binding(2) var unused: texture_3d<f32>;
        @group(0) @binding(3) var d: texture_depth_2d;
        @group(0) @binding(4) var s: sampler;
        @fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
            let x = textureLoad(d, vec2<i32>(p.xy), 0);
            return textureSampleLevel(a, s, p.xy, 0.0) + textureSampleLevel(b, s, p.xy, 0.0) + vec4<f32>(x);
        }
        @vertex fn vs() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }";
    let fs = used_types(code, "fs", naga::ShaderStage::Fragment).unwrap();
    assert_eq!(fs.keys().cloned().collect::<Vec<_>>(), ["2d<f32>", "depth_2d"]); // two 2D textures are one type
    assert!(used_types(code, "", naga::ShaderStage::Vertex).unwrap().is_empty());
}

#[test]
#[ignore = "needs a run log made with ?shaderdump=1 (WE_PIPE_RUN)"]
fn pipeline_texture_cost() {
    let path = std::env::var("WE_PIPE_RUN").expect("WE_PIPE_RUN=<.we/runs/<id>.jsonl>");
    let text = std::fs::read_to_string(&path).expect("run log");
    let mut code: HashMap<u64, String> = HashMap::new();
    let mut trace: Option<Value> = None;
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v["stage"] == "shader-dump" {
            code.insert(v["id"].as_u64().unwrap_or(u64::MAX), v["code"].as_str().unwrap_or("").to_string());
        }
        if v["pipeline_trace"]["list"].is_array() {
            trace = Some(v["pipeline_trace"].clone()); // the last one (the final report) wins
        }
    }
    let trace = trace.expect("no pipeline_trace in the run log");
    assert!(!code.is_empty(), "no shader-dump events: run with ?shaderdump=1");
    let mut rows = Vec::new();
    let mut all: BTreeMap<String, u32> = BTreeMap::new();
    // the same shader text and entry points built before: ~5 ms on WebKit once each pipeline has its own module
    // (ADR 0027), whatever the other pipeline state is
    let mut seen: BTreeSet<(Vec<String>, Vec<String>)> = BTreeSet::new();
    for p in trace["list"].as_array().unwrap() {
        let ids: Vec<u64> = p["sh"].as_array().map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
        let eps: Vec<&str> = p["ep"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        let mut ms = 0.0;
        let mut types: BTreeSet<String> = BTreeSet::new();
        let mut unparsed = false;
        let compute = p["k"] == "c";
        for (n, (id, ep)) in ids.iter().zip(&eps).enumerate() {
            let stage = match (compute, n) {
                (true, _) => naga::ShaderStage::Compute,
                (false, 0) => naga::ShaderStage::Vertex,
                _ => naga::ShaderStage::Fragment,
            };
            match code.get(id).and_then(|c| used_types(c, ep, stage)) {
                // each stage pays for its own types (ADR 0027: vertex and fragment both using a 2D texture = 2x)
                Some(t) => {
                    ms += t.values().sum::<f64>();
                    types.extend(t.into_keys());
                }
                None => unparsed = true,
            }
        }
        let key = (ids.iter().map(|i| code.get(i).cloned().unwrap_or_default()).collect(), eps.iter().map(|e| e.to_string()).collect());
        let copy = !seen.insert(key);
        if copy {
            ms = 5.0;
        } else {
            for t in &types {
                *all.entry(t.clone()).or_default() += 1;
            }
        }
        rows.push((ms, format!("{}{}", p["label"].as_str().unwrap_or(""), if copy { " (same shader)" } else { "" }), p["gpu_ms"].as_f64(), p["probe_ms"].as_f64(), types, unparsed));
    }
    rows.sort_by(|a, b| b.0.total_cmp(&a.0));
    println!("{:>9} {:>8} {:>8}  {:<48} texture types used", "predicted", "gpu_ms", "probe_ms", "pipeline");
    let f = |v: Option<f64>| v.map_or("-".to_string(), |x| format!("{x:.0}"));
    for (ms, label, gpu, probe, types, unparsed) in &rows {
        let t: Vec<&str> = types.iter().map(String::as_str).collect();
        println!("{ms:>9.0} {:>8} {:>8}  {label:<48} {}{}", f(*gpu), f(*probe), t.join(" "), if *unparsed { "  [a module did not parse]" } else { "" });
    }
    println!("total predicted (A13, cold): {:.1} s over {} pipelines", rows.iter().map(|r| r.0).sum::<f64>() / 1000.0, rows.len());
    println!("pipelines per texture type: {all:?}");
}
