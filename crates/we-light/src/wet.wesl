// we-light wet ground (wet.rs): StandardMaterial + a film of water + puddles. The mirror image of the scene
// (mirror.rs) is smeared by the roughness, mostly up and down: the streaks of lamps on a wet road.
// WebKit rule: never `let x = <texture|sampler>`; only textureSampleLevel (WE-0002, WE-0003).

import bevy_pbr::render::pbr_fragment::pbr_input_from_standard_material;
import bevy_pbr::render::forward_io::{VertexOutput, FragmentOutput};
import bevy_pbr::render::pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing};
import bevy_pbr::render::mesh_view_bindings::{view, globals};

struct WetParams {
    // x: water film 0..1, y: share of the ground under puddles, z: 1 / puddle size, w: rain rings 0..1
    wet: vec4<f32>,
    // rgb: what is reflected without a mirror image (exposed, like the clear colour), w: 1 = mirror image bound
    sky: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> ground: WetParams;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var mirror_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102) var mirror_sampler: sampler;

const TAPS: i32 = 8;

fn hash2(p: vec2<f32>) -> f32 {
    var q = fract(vec3(p.x, p.y, p.x) * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}

fn noise2(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    return mix(mix(hash2(i), hash2(i + vec2(1.0, 0.0)), u.x), mix(hash2(i + vec2(0.0, 1.0)), hash2(i + vec2(1.0, 1.0)), u.x), u.y);
}

// Slope of the rings of rain drops: one drop per cell and period.
fn rings(p: vec2<f32>, t: f32) -> vec2<f32> {
    let cell = floor(p);
    let phase = t * 1.3 + hash2(cell) * 7.0;
    let born = floor(phase);
    let age = fract(phase);
    let centre = cell + 0.3 + 0.4 * vec2(hash2(cell + born * 1.7), hash2(cell + 9.1 + born * 2.3));
    let d = p - centre;
    let r = max(length(d), 1.0e-3);
    let front = r - age * 0.32;
    return d / r * sin(front * 60.0) * exp(-front * front * 500.0) * (1.0 - age);
}

// Analytic split-sum env BRDF (Karis 2014, mobile), returns F0·A + B.
fn env_brdf(f0: f32, rough: f32, nov: f32) -> f32 {
    let r = rough * vec4(-1.0, -0.0275, -0.572, 0.022) + vec4(1.0, 0.0425, 1.04, -0.04);
    let a004 = min(r.x * r.x, exp2(-9.28 * nov)) * r.x + r.y;
    let ab = vec2(-1.04, 1.04) * a004 + r.zw;
    return max(f0 * ab.x + ab.y, 0.0);
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    let p = in.world_position.xz;
    let up = normalize(pbr_input.world_normal);

    // puddles lie where a slow noise is low; their rim follows a finer one
    let q = p * ground.wet.z;
    let h = noise2(q) * 0.75 + noise2(q * 3.1 + 5.0) * 0.25;
    let level = mix(-0.1, 1.0, ground.wet.y);
    let puddle = 1.0 - smoothstep(level - 0.05, level + 0.03, h);
    let film = max(ground.wet.x * (0.75 + 0.25 * noise2(q * 5.0)), puddle);

    let dry = pbr_input.material.perceptual_roughness;
    let rough = mix(mix(dry, dry * 0.4 + 0.02, film), 0.03, puddle);
    pbr_input.material.perceptual_roughness = rough;
    // water in the pores: darker and more saturated
    let base = pbr_input.material.base_color.rgb;
    pbr_input.material.base_color = vec4(base * mix(vec3(1.0), 0.35 + 0.35 * base, film), pbr_input.material.base_color.a);
    // the film fills the grain of the asphalt; a puddle is flat
    var n = normalize(mix(pbr_input.N, up, max(puddle, film * 0.75)));
    if (ground.wet.w > 0.0) {
        let g = rings(p * 4.0, globals.time) + rings(p * 5.3 + 3.7, globals.time + 0.6);
        n = normalize(n + vec3(g.x, 0.0, g.y) * 0.25 * ground.wet.w * film);
    }
    pbr_input.N = n;

    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);

    let nov = saturate(dot(n, pbr_input.V));
    let shine = env_brdf(0.03, rough, nov) * film;
    var seen = ground.sky.rgb;
    if (ground.sky.w > 0.5) {
        let size = view.viewport.zw;
        let uv = (in.position.xy - view.viewport.xy) / size + (n.xz - up.xz) * vec2(0.06, 0.14);
        let jitter = fract(52.9829189 * fract(dot(floor(in.position.xy), vec2(0.06711056, 0.00583715))));
        let reach = vec2(0.035 * size.y / size.x, 0.5) * rough;
        var sum = vec3(0.0);
        for (var i = 0; i < TAPS; i += 1) {
            let a = (f32(i) + jitter) / f32(TAPS) * 2.0 - 1.0;
            let side = fract(f32(i) * 0.618034 + jitter) * 2.0 - 1.0;
            // squared: most taps stay close to the sharp image
            let at = uv + vec2(side, a * abs(a)) * reach;
            // one lamp between two taps must not become a dot
            let c = min(textureSampleLevel(mirror_texture, mirror_sampler, clamp(at, vec2(0.001), vec2(0.999)), 0.0).rgb, vec3(24.0));
            sum += c;
        }
        seen = sum / f32(TAPS);
    }
    out.color = vec4(out.color.rgb + seen * shine, out.color.a);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
