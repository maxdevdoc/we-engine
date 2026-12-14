// we-probes ProbeLit: StandardMaterial + diffuse bounce from ONE irradiance grid (picked per entity on the CPU).
// Lean on purpose: in Safari (WebKit WGSL→MSL) every extra ALU op of a full-screen material costs ~10× what it does in
// Chrome, and code that is compiled but not executed still slows it down (docs/decisions/0011-reflections.md). No
// loops, no uniform branches, 3 texture fetches. Rough dielectric reflections ≈ the same irradiance (cosine lobe).
// WE-0002/0003: no `let x = <texture>`, only textureSampleLevel.

import bevy_pbr::render::pbr_fragment::pbr_input_from_standard_material;
import bevy_pbr::render::forward_io::{VertexOutput, FragmentOutput};
import bevy_pbr::render::pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing};
import bevy_pbr::render::mesh_view_bindings::view;

struct LitParams {
    // xyz centre of the volume, w: strength (0 = cache not ready)
    center: vec4<f32>,
    // xyz half extents
    half: vec4<f32>,
    // xyz: grid dims, w: atlas slot
    grid: vec4<f32>,
    // x: atlas slots, yzw: unused
    misc: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> lit: LitParams;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var lit_irradiance: texture_3d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102) var lit_sampler: sampler;

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);

    let n = pbr_input.N;
    let g = lit.grid.xyz;
    // atlas cell: x = slot·16 + gx, y = gy, z = axis·16 + gz (GRID_MAX = 16×8×16)
    let local = clamp((in.world_position.xyz - lit.center.xyz) / (2.0 * lit.half.xyz) + 0.5, vec3(0.0), vec3(1.0));
    let gp = clamp(local * g, vec3(0.5), g - 0.5);
    let x = (lit.grid.w * 16.0 + gp.x) / (16.0 * lit.misc.x);
    let y = gp.y * 0.125;
    let z = gp.z * (1.0 / 96.0);
    let ax = textureSampleLevel(lit_irradiance, lit_sampler, vec3(x, y, z + select(1.0, 0.0, n.x >= 0.0) / 6.0), 0.0).rgb;
    let ay = textureSampleLevel(lit_irradiance, lit_sampler, vec3(x, y, z + select(3.0, 2.0, n.y >= 0.0) / 6.0), 0.0).rgb;
    let az = textureSampleLevel(lit_irradiance, lit_sampler, vec3(x, y, z + select(5.0, 4.0, n.z >= 0.0) / 6.0), 0.0).rgb;
    let n2 = n * n;
    let e = ax * n2.x + ay * n2.y + az * n2.z;
    let m = pbr_input.material;
    // diffuse + a 4 % rough specular from the same lobe
    let k = (m.base_color.rgb * (1.0 - m.metallic) + vec3(0.04)) * lit.center.w * view.exposure;
    out.color = vec4(out.color.rgb + e * k, out.color.a);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
