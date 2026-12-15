use we_compat::{check_wgsl_webkit, fix_wgsl_webkit, WE_0002};

const HEADER: &str = "\
@group(2) @binding(1) var _1bevy_pbr_render__1pbr_bindings__2base_color_texture: texture_2d<f32>;
@group(2) @binding(2) var _1bevy_pbr_render__1pbr_bindings__2base_color_sampler: sampler;
@group(0) @binding(3) var shadow_map: texture_depth_2d_array;
@group(0) @binding(4) var shadow_sampler: sampler_comparison;
";

fn fixed(src: &str) -> (String, usize) {
    let f = fix_wgsl_webkit(src).expect("expected a rewrite");
    (f.code, f.lets_inlined)
}

#[test]
fn bevy_pbr_fragment_pattern_is_inlined() {
    let src = format!(
        "{HEADER}
fn pbr_input(uv: vec2<f32>, flags: u32) -> vec4<f32> {{
    var color = vec4(1.0);
    if ((flags & 1u) != 0u) {{
        let texture = _1bevy_pbr_render__1pbr_bindings__2base_color_texture;
        let sampler_ = _1bevy_pbr_render__1pbr_bindings__2base_color_sampler;
        let coords = uv;
        color = color * textureSampleBias(texture, sampler_, coords, 0.0);
    }}
    return color;
}}
"
    );
    let issues = check_wgsl_webkit(&src);
    assert_eq!(issues.len(), 2);
    assert!(issues.iter().all(|i| i.code == WE_0002 && i.auto_fixable));
    assert_eq!(issues[0].line, 9);
    assert_eq!(issues[0].column, 9);
    assert!(issues[0].hint.contains("_1bevy_pbr_render__1pbr_bindings__2base_color_texture"));

    let (out, n) = fixed(&src);
    assert_eq!(n, 2);
    assert!(out.contains(
        "textureSampleBias(_1bevy_pbr_render__1pbr_bindings__2base_color_texture, _1bevy_pbr_render__1pbr_bindings__2base_color_sampler, coords, 0.0)"
    ));
    assert!(!out.contains("let texture"));
    assert!(!out.contains("let sampler_"));
    assert!(out.contains("let coords = uv;"), "non-handle let must stay");
    assert_eq!(out.lines().count(), src.lines().count(), "line numbers preserved");
    assert!(check_wgsl_webkit(&out).is_empty());
}

#[test]
fn sibling_blocks_shadowing() {
    let src = format!(
        "{HEADER}
fn f(uv: vec2<f32>, a: bool) -> f32 {{
    var r = 0.0;
    if a {{
        let texture = _1bevy_pbr_render__1pbr_bindings__2base_color_texture;
        r = textureSample(texture, shadow_sampler_dummy(), uv).r;
    }} else {{
        let texture = shadow_map;
        r = textureSampleCompare(texture, shadow_sampler, uv, 0, 0.5);
    }}
    {{
        let texture = 3.0;
        r = r + texture;
    }}
    return r;
}}
"
    );
    let (out, n) = fixed(&src);
    assert_eq!(n, 2);
    assert!(out.contains("textureSample(_1bevy_pbr_render__1pbr_bindings__2base_color_texture, shadow_sampler_dummy(), uv)"));
    assert!(out.contains("textureSampleCompare(shadow_map, shadow_sampler, uv, 0, 0.5)"));
    assert!(out.contains("let texture = 3.0;"));
    assert!(out.contains("r = r + texture;"), "a non-handle `texture` in a sibling block is untouched");
    assert!(check_wgsl_webkit(&out).is_empty());
}

#[test]
fn inner_shadow_does_not_break_outer_alias() {
    let src = format!(
        "{HEADER}
fn f(uv: vec2<f32>) -> vec4<f32> {{
    let texture = _1bevy_pbr_render__1pbr_bindings__2base_color_texture;
    var x = 0.0;
    {{
        let texture = 2.0;
        x = texture;
    }}
    let s = in.texture;
    return textureSample(texture, _1bevy_pbr_render__1pbr_bindings__2base_color_sampler, uv) * x;
}}
"
    );
    let (out, n) = fixed(&src);
    assert_eq!(n, 1);
    assert!(out.contains("x = texture;"));
    assert!(out.contains("let s = in.texture;"), "member access is not a use");
    assert!(out.contains("return textureSample(_1bevy_pbr_render__1pbr_bindings__2base_color_texture,"));
}

#[test]
fn scope_ends_at_closing_brace() {
    let src = format!(
        "{HEADER}
fn f(uv: vec2<f32>) -> f32 {{
    {{
        let t = shadow_map;
    }}
    let t = 1.0;
    return t;
}}
fn g(t: f32) -> f32 {{ return t; }}
"
    );
    let (out, _) = fixed(&src);
    assert!(out.contains("let t = 1.0;\n    return t;"));
    assert!(out.contains("fn g(t: f32) -> f32 { return t; }"));
}

#[test]
fn non_handle_lets_are_left_alone() {
    let src = "\
@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var<storage, read> lights: array<Light>;
var<private> counter: u32;
fn f() -> f32 {
    let v = view;
    let l = lights;
    let c = counter;
    let texture = 1.0;
    return texture;
}
";
    assert!(check_wgsl_webkit(src).is_empty());
    assert!(fix_wgsl_webkit(src).is_none());
}

#[test]
fn typed_let_chained_alias_and_comments() {
    let src = format!(
        "{HEADER}
/* block /* nested */ comment: let texture = shadow_map; */
fn f(uv: vec2<f32>) -> f32 {{
    // let x = shadow_map;
    let a: texture_depth_2d_array = shadow_map;
    let b = a;
    return textureSampleCompare(b, shadow_sampler, uv, 0, 0.5);
}}
"
    );
    let (out, n) = fixed(&src);
    assert_eq!(n, 2);
    assert!(out.contains("textureSampleCompare(shadow_map, shadow_sampler, uv, 0, 0.5)"));
    assert!(out.contains("// let x = shadow_map;"), "comments untouched");
}

#[test]
fn handle_param_alias_is_inlined() {
    let src = "\
fn sample_it(t: texture_2d<f32>, s: sampler, uv: vec2<f32>) -> vec4<f32> {
    let tex = t;
    return textureSample(tex, s, uv);
}
@group(0) @binding(0) var g: texture_2d<f32>;
";
    let (out, n) = fixed(src);
    assert_eq!(n, 1);
    assert!(out.contains("return textureSample(t, s, uv);"));
}

#[test]
fn type_alias_of_handle() {
    let src = "\
alias Tex = texture_2d<f32>;
@group(0) @binding(0) var g: Tex;
fn f() -> vec2<u32> { let t = g; return textureDimensions(t); }
";
    let (out, n) = fixed(src);
    assert_eq!(n, 1);
    assert!(out.contains("return textureDimensions(g);"));
}

#[test]
fn binding_array_element_is_reported_not_fixed() {
    let src = "\
@group(1) @binding(0) var bindless_textures_2d: binding_array<texture_2d<f32>>;
@group(1) @binding(1) var<storage> material_indices: array<u32>;
fn f(slot: u32) -> vec2<u32> {
    let texture = bindless_textures_2d[material_indices[slot]];
    return textureDimensions(texture);
}
";
    let issues = check_wgsl_webkit(src);
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].line, 4);
    assert!(!issues[0].auto_fixable);
    assert!(fix_wgsl_webkit(src).is_none());
}

#[test]
fn process_wgsl_counts() {
    let src = format!("{HEADER}\nfn f() -> u32 {{ let t = shadow_map; return textureNumLayers(t); }}\n");
    let before = we_compat::stats();
    assert!(we_compat::process_wgsl(&src).is_some());
    assert!(we_compat::process_wgsl("fn f() {}").is_none());
    let after = we_compat::stats();
    assert_eq!(after.shaders_seen - before.shaders_seen, 2);
    assert_eq!(after.shaders_fixed - before.shaders_fixed, 1);
    assert_eq!(after.lets_inlined - before.lets_inlined, 1);
    // (the only test that reads the counters: they are process-wide)
    // declarations are put in the canonical order after the WebKit fix, and that is counted
    let out = we_compat::process_wgsl(&order_module(&[4, 3, 0, 1, 2, 5, 6])).expect("reordered");
    assert_eq!(Some(out.clone()), we_compat::process_wgsl(&order_module(&[3, 0, 4, 1, 2, 5, 6])));
    assert!(we_compat::process_wgsl(&out).is_none());
    let last = we_compat::stats();
    assert_eq!(last.shaders_reordered - after.shaders_reordered, 2);
    assert_eq!(last.shaders_fixed, after.shaders_fixed);
}

/// Every rewritten sample must still be valid WGSL for naga (the validator wgpu uses natively).
fn naga_validate(src: &str) {
    let module = naga::front::wgsl::parse_str(src).unwrap_or_else(|e| panic!("parse: {}\n{src}", e.emit_to_string(src)));
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|e| panic!("validate: {e:?}\n{src}"));
}

#[test]
fn fixed_output_is_valid_wgsl() {
    let src = format!(
        "{HEADER}
@fragment
fn fs(@location(0) uv: vec2<f32>, @location(1) @interpolate(flat) flags: u32) -> @location(0) vec4<f32> {{
    var color = vec4(1.0);
    if ((flags & 1u) != 0u) {{
        let texture = _1bevy_pbr_render__1pbr_bindings__2base_color_texture;
        let sampler_ = _1bevy_pbr_render__1pbr_bindings__2base_color_sampler;
        let coords = uv;
        color = color * textureSampleBias(texture, sampler_, coords, 0.0);
    }} else {{
        let texture = shadow_map;
        let s: sampler_comparison = shadow_sampler;
        color.x = textureSampleCompare(texture, s, uv, 0, 0.5);
    }}
    {{
        let texture = 3.0;
        color.y = color.y + texture;
    }}
    return color;
}}
"
    );
    naga_validate(&src); // naga itself accepts handle lets; WebKit does not
    let (out, n) = fixed(&src);
    assert_eq!(n, 4);
    naga_validate(&out);
    assert!(check_wgsl_webkit(&out).is_empty());
}

/// Real Bevy 0.20.1 output: the StandardMaterial fragment shader as the spike scene sends it to
/// `GPUDevice.createShaderModule` on WebGPU (captured in Chrome, 2026-12-12). iOS 27 Safari rejects it.
#[test]
fn real_bevy_pbr_fragment() {
    let src = include_str!("fixtures/bevy020_pbr_fragment_webgpu.wgsl");
    let issues = check_wgsl_webkit(src);
    assert_eq!(issues.len(), 8, "{issues:#?}");
    assert!(issues.iter().all(|i| i.auto_fixable));
    let (out, n) = fixed(src);
    assert_eq!(n, 8);
    assert_eq!(out.lines().count(), src.lines().count());
    assert!(check_wgsl_webkit(&out).is_empty());
    naga_validate(src);
    naga_validate(&out);
}

// ---------------------------------------------------------------- canonical declaration order (ADR 0027)

const ORDER_DECLS: [&str; 7] = [
    "struct Light {\n    color: vec4<f32>,\n    range: f32\n}",
    "struct Lights {\n    data: array<Light, 4>\n}",
    "@group(0) @binding(0) \nvar<uniform> lights: Lights;",
    "@group(0) @binding(1) \nvar shadow_map: texture_depth_2d;",
    "const SCALE: f32 = 2f;",
    "fn shade(i: u32) -> vec4<f32> {\n    return (lights.data[i].color * SCALE);\n}",
    "@fragment \nfn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {\n    let d = textureLoad(shadow_map, vec2<i32>(p.xy), 0);\n    return (shade(0u) * d);\n}",
];

fn order_module(order: &[usize]) -> String {
    order.iter().map(|&i| ORDER_DECLS[i]).collect::<Vec<_>>().join("\n\n") + "\n"
}

/// The same declarations in the orders a composer may emit them (each valid: declared before use) give one text,
/// still valid WGSL with everything declared before its use, and the pass leaves its own output alone.
#[test]
fn canonical_order_is_the_same_for_every_shuffle() {
    let shuffles: [&[usize]; 4] = [&[0, 1, 2, 3, 4, 5, 6], &[4, 3, 0, 1, 2, 5, 6], &[3, 0, 4, 1, 2, 5, 6], &[0, 4, 1, 3, 2, 5, 6]];
    let outs: Vec<String> = shuffles
        .iter()
        .map(|o| {
            let src = order_module(o);
            naga_validate(&src);
            we_compat::canonical_order(&src).unwrap_or(src)
        })
        .collect();
    assert!(outs.iter().all(|o| o == &outs[0]), "{outs:#?}");
    naga_validate(&outs[0]);
    assert!(we_compat::canonical_order(&outs[0]).is_none(), "not idempotent");
    let at = |needle: &str| outs[0].find(needle).unwrap_or_else(|| panic!("{needle} missing"));
    assert!(at("struct Light {") < at("struct Lights {") && at("struct Lights {") < at("var<uniform> lights"));
    assert!(at("const SCALE") < at("fn shade") && at("var<uniform> lights") < at("fn shade") && at("fn shade") < at("fn fs"));
    for d in ORDER_DECLS {
        assert_eq!(outs[0].matches(d).count(), 1, "{d}");
    }
}

#[test]
fn canonical_order_keeps_directives_first_and_hand_written_sources() {
    let a = "enable f16;\n\nfn b() -> f32 {\n    return a();\n}\n\nfn a() -> f32 {\n    return 1f;\n}\n";
    let out = we_compat::canonical_order(a).expect("reordered");
    assert!(out.starts_with("enable f16;\n\nfn a()"), "{out}");
    // comments between declarations: a hand-written file, its text is the same on every load
    assert!(we_compat::canonical_order("// lights\nfn b() -> f32 { return a(); }\nfn a() -> f32 { return 1f; }\n").is_none());
    // comments inside a declaration are part of it
    let c = "fn b() -> f32 {\n    // calls a\n    return a();\n}\n\nfn a() -> f32 {\n    return 1f;\n}\n";
    assert!(we_compat::canonical_order(c).expect("reordered").contains("// calls a"));
    // not understood, or nothing to order: left alone
    for src in ["fn f() {", "fn f() {}", "something new;\nfn f() {}\n", "fn a(b: f32) -> f32 { return b; }\nfn b() -> f32 { return a(1f); }\n"] {
        assert!(we_compat::canonical_order(src).is_none(), "{src}");
    }
}

/// Real shaders: `WE_COMPAT_DUMPS=<dir>` with pairs `<name>_a.wgsl` / `<name>_b.wgsl`, the same module dumped
/// from two page loads. Each pair must come out as one text that naga accepts.
#[test]
#[ignore = "needs shader dumps from two page loads (WE_COMPAT_DUMPS)"]
fn canonical_order_of_dumped_shaders() {
    let dir = std::env::var("WE_COMPAT_DUMPS").expect("WE_COMPAT_DUMPS");
    let mut pairs = 0;
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        let a = e.path();
        let Some(stem) = a.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix("_a.wgsl")) else { continue };
        let (sa, sb) = (std::fs::read_to_string(&a).unwrap(), std::fs::read_to_string(a.with_file_name(format!("{stem}_b.wgsl"))).unwrap());
        assert_ne!(sa, sb, "{stem}: the dumps do not differ");
        let fix = |s: &str| we_compat::process_wgsl(s).unwrap_or_else(|| s.to_string());
        let (oa, ob) = (fix(&sa), fix(&sb));
        assert_eq!(oa, ob, "{stem}: still two texts");
        assert_eq!(oa.len(), ob.len());
        naga_validate(&oa);
        assert!(we_compat::process_wgsl(&oa).is_none(), "{stem}: not idempotent");
        pairs += 1;
    }
    assert!(pairs > 0, "no <name>_a.wgsl / <name>_b.wgsl pairs in {dir}");
}
