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

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    let base = pbr_input.material.base_color.rgb;
    let n = pbr_input.N;
    let p = in.world_position.xyz;
    var acc = vec3(0.0);
    for (var i = 0; i < 4; i += 1) { acc += sin(p * (f32(i) + 1.3)) * cos(n * 2.1 + f32(i)); }
    out.color = vec4(out.color.rgb + acc * prm.misc.z, out.color.a);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
