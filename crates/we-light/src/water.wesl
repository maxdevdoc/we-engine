// we-light water: StandardMaterial + procedural ripples + Fresnel reflection (flat / sky / planar).
// WebKit rule: never `let x = <texture|sampler>`.

import bevy_pbr::render::pbr_fragment::pbr_input_from_standard_material;
import bevy_pbr::render::forward_io::{VertexOutput, FragmentOutput};
import bevy_pbr::render::pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing};
import bevy_pbr::render::mesh_view_bindings::{view, globals};

struct WaterParams {
    ripple: vec4<f32>,
    sky_zenith: vec4<f32>,
    sky_horizon: vec4<f32>,
    moon: vec4<f32>,
    moon_color: vec4<f32>,
    mode: vec4<u32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> water: WaterParams;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var reflection_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102) var reflection_sampler: sampler;

// Height field gradient of a few drifting directional waves + small chop.
fn ripple_grad(p: vec2<f32>, t: f32) -> vec2<f32> {
    var g = vec2(0.0);
    let dirs = array<vec2<f32>, 4>(
        vec2(0.80, 0.60), vec2(-0.55, 0.83), vec2(0.20, -0.98), vec2(-0.93, -0.36)
    );
    let freqs = array<f32, 4>(1.0, 1.7, 2.9, 4.3);
    let speeds = array<f32, 4>(0.9, 1.3, 1.7, 2.3);
    for (var i = 0; i < 4; i += 1) {
        let k = dirs[i] * freqs[i] * water.ripple.x;
        let ph = dot(k, p) + t * speeds[i] * water.ripple.z;
        g += k * cos(ph) / freqs[i];
    }
    return g * 0.25;
}

fn night_sky(d: vec3<f32>) -> vec3<f32> {
    let up = saturate(d.y);
    var c = mix(water.sky_horizon.rgb, water.sky_zenith.rgb, pow(up, 0.6)) * water.sky_zenith.w;
    let m = dot(d, normalize(water.moon.xyz));
    // disc + glow
    let disc = smoothstep(water.moon.w - 0.00015, water.moon.w + 0.00005, m);
    let glow = pow(saturate(m), 64.0) * 0.08 + pow(saturate(m), 8.0) * 0.01;
    c += water.moon_color.rgb * water.moon_color.w * (disc + glow);
    return c;
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);

    let p = in.world_position.xz;
    let g = ripple_grad(p, globals.time);
    let n = normalize(vec3(-g.x * water.ripple.y, 1.0, -g.y * water.ripple.y));
    pbr_input.N = n;
    pbr_input.world_normal = n;

    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);

    let V = normalize(view.world_position - in.world_position.xyz);
    let ndv = saturate(dot(n, V));
    let fresnel = 0.02 + 0.98 * pow(1.0 - ndv, 5.0);
    let mode = water.mode.x;
    var refl = vec3(0.0);
    if (mode == 1u) {
        refl = night_sky(reflect(-V, n));
    } else if (mode == 2u) {
        let uv = (in.position.xy - view.viewport.xy) / view.viewport.zw + n.xz * water.ripple.w;
        refl = textureSampleLevel(reflection_texture, reflection_sampler, clamp(uv, vec2(0.001), vec2(0.999)), 0.0).rgb;
    }
    out.color = vec4(out.color.rgb + refl * fresnel * water.sky_horizon.w, out.color.a);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
