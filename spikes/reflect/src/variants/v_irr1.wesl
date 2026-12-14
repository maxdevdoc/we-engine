import bevy_pbr::render::pbr_fragment::pbr_input_from_standard_material;
import bevy_pbr::render::forward_io::{VertexOutput, FragmentOutput};
import bevy_pbr::render::pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing};
import bevy_pbr::render::mesh_view_bindings::view;

struct P {
    center: vec4<f32>,
    half: vec4<f32>,
    grid: vec4<f32>,
    // x: slots, y: mips
    misc: vec4<f32>,
}
@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> prm: P;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var probe_reflection: texture_cube_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102) var probe_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(103) var probe_irradiance: texture_3d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(104) var irradiance_sampler: sampler;

fn irradiance(p: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let c = prm.center.xyz;
    let h = prm.half.xyz;
    let g = prm.grid.xyz;
    let gm = vec3(16.0, 8.0, 16.0);
    let slots = prm.misc.x;
    let local = clamp((p - c) / (2.0 * h) + 0.5, vec3(0.0), vec3(1.0));
    let gp = clamp(local * g, vec3(0.5), g - 0.5);
    let x = gp.x / (gm.x * slots);
    let y = gp.y / gm.y;
    let n2 = n * n;
    let zx = (select(1.0, 0.0, n.x >= 0.0) * gm.z + gp.z) / (gm.z * 6.0);
    let zy = (select(3.0, 2.0, n.y >= 0.0) * gm.z + gp.z) / (gm.z * 6.0);
    let zz = (select(5.0, 4.0, n.z >= 0.0) * gm.z + gp.z) / (gm.z * 6.0);
    let ax = textureSampleLevel(probe_irradiance, irradiance_sampler, vec3(x, y, zx), 0.0).rgb;
    let ay = textureSampleLevel(probe_irradiance, irradiance_sampler, vec3(x, y, zy), 0.0).rgb;
    let az = textureSampleLevel(probe_irradiance, irradiance_sampler, vec3(x, y, zz), 0.0).rgb;
    return ax * n2.x + ay * n2.y + az * n2.z;
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    let base = pbr_input.material.base_color.rgb;
    let n = pbr_input.N;
    let p = in.world_position.xyz;
    let s = textureSampleLevel(probe_irradiance, irradiance_sampler, clamp((p - prm.center.xyz) / (2.0 * prm.half.xyz) + 0.5, vec3(0.0), vec3(1.0)) * vec3(1.0, 1.0, 1.0 / 6.0), 0.0).rgb;
    out.color = vec4(out.color.rgb + s * base * view.exposure, out.color.a);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
