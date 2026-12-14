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
