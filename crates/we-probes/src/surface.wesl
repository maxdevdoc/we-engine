// we-probes surfaces: StandardMaterial + reflections from the probe cache (parallax-corrected cubemaps,
// Lagarde & Zanuttini 2012), irradiance grid (ambient cubes), planar mirror texture, analytic env BRDF
// (Karis 2014 "Physically Based Shading on Mobile", after Lazarov 2013).
// WebKit/Chrome rules: never `let x = <texture|sampler>` (WE-0002); only textureSampleLevel (no implicit
// derivatives, so no uniformity constraints — WE-0003).

import bevy_pbr::render::pbr_fragment::pbr_input_from_standard_material;
import bevy_pbr::render::forward_io::{VertexOutput, FragmentOutput};
import bevy_pbr::render::pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing};
import bevy_pbr::render::mesh_view_bindings::view;

struct SurfaceParams {
    // x: kind (1 chrome, 2 glass, 3 mirror), y: planar texture valid, z: volume count, w: reflection mips
    kind: vec4<u32>,
    // rgb: reflection tint, w: reflection strength
    tint: vec4<f32>,
    // x: irradiance strength, y: glass is alpha-blended (1), z: probes valid (1), w: unused
    misc: vec4<f32>,
    sky_zenith: vec4<f32>,
    sky_horizon: vec4<f32>,
    sky_ground: vec4<f32>,
    // xyz centre, w intensity
    vol_center: array<vec4<f32>, 4>,
    // xyz half extents
    vol_half: array<vec4<f32>, 4>,
    // xyz grid dims, w: unused
    vol_grid: array<vec4<u32>, 4>,
    // xyz: atlas grid max, w: slots
    grid_max: vec4<u32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> surf: SurfaceParams;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var probe_reflection: texture_cube_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102) var probe_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(103) var probe_irradiance: texture_3d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(104) var irradiance_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(105) var planar_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(106) var planar_sampler: sampler;

fn sky(d: vec3<f32>) -> vec3<f32> {
    if (d.y < 0.0) {
        return surf.sky_ground.rgb;
    }
    return mix(surf.sky_horizon.rgb, surf.sky_zenith.rgb, sqrt(d.y));
}

// 1 inside the box, fading to 0 over the outer 10 % (blends neighbouring rooms).
fn box_weight(p: vec3<f32>, c: vec3<f32>, h: vec3<f32>) -> f32 {
    let q = abs(p - c) / max(h, vec3(1.0e-3));
    let m = max(q.x, max(q.y, q.z));
    return saturate((1.05 - m) / 0.1);
}

// Box-projected reflection direction (parallax-corrected cubemap).
fn parallax_dir(p: vec3<f32>, r: vec3<f32>, c: vec3<f32>, h: vec3<f32>) -> vec3<f32> {
    let rr = select(r, vec3(1.0e-6), abs(r) < vec3(1.0e-6));
    let t1 = (c + h - p) / rr;
    let t2 = (c - h - p) / rr;
    let tf = max(t1, t2);
    let t = max(min(tf.x, min(tf.y, tf.z)), 0.0);
    return normalize(p + r * t - c);
}

fn irradiance(slot: f32, c: vec3<f32>, h: vec3<f32>, gu: vec3<u32>, p: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let g = vec3<f32>(gu);
    let gm = vec3<f32>(surf.grid_max.xyz);
    let slots = f32(surf.grid_max.w);
    let local = clamp((p - c) / (2.0 * h) + 0.5, vec3(0.0), vec3(1.0));
    let gp = clamp(local * g, vec3(0.5), g - 0.5);
    let x = (slot * gm.x + gp.x) / (gm.x * slots);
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

struct Contrib {
    spec: vec3<f32>,
    diff: vec3<f32>,
    w: f32,
}

// One volume's contribution. Called with constant slot indices (no dynamic indexing of uniform arrays:
// WebKit's WGSL→MSL made the looped version ~10 ms/4 Mpx slower on an M1 Pro).
fn contrib(slot: i32, c4: vec4<f32>, h4: vec4<f32>, g: vec4<u32>, p: vec3<f32>, n: vec3<f32>, r: vec3<f32>, lod: f32, want_spec: bool) -> Contrib {
    var o: Contrib;
    o.spec = vec3(0.0);
    o.diff = vec3(0.0);
    o.w = box_weight(p, c4.xyz, h4.xyz);
    if (o.w <= 0.0) {
        return o;
    }
    o.diff = o.w * c4.w * irradiance(f32(slot), c4.xyz, h4.xyz, g.xyz, p, n);
    if (want_spec) {
        let d = parallax_dir(p, r, c4.xyz, h4.xyz);
        o.spec = o.w * c4.w * textureSampleLevel(probe_reflection, probe_sampler, d, slot, lod).rgb;
    } else {
        o.spec = o.diff; // roughest lobe ≈ cosine lobe
    }
    return o;
}

// Analytic split-sum env BRDF (Karis 2014, mobile), returns F0·A + B.
fn env_brdf(f0: vec3<f32>, rough: f32, nov: f32) -> vec3<f32> {
    let c0 = vec4(-1.0, -0.0275, -0.572, 0.022);
    let c1 = vec4(1.0, 0.0425, 1.04, -0.04);
    let r = rough * c0 + c1;
    let a004 = min(r.x * r.x, exp2(-9.28 * nov)) * r.x + r.y;
    let ab = vec2(-1.04, 1.04) * a004 + r.zw;
    return f0 * ab.x + ab.y;
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);

    let kind = surf.kind.x;
    let n = pbr_input.N;
    let v = pbr_input.V;
    let p = in.world_position.xyz;
    let rough = pbr_input.material.perceptual_roughness;
    let base = pbr_input.material.base_color.rgb;
    let metallic = pbr_input.material.metallic;
    let nov = max(dot(n, v), 1.0e-4);
    let r = reflect(-v, n);
    let lod = rough * f32(max(surf.kind.w, 1u) - 1u);

    var spec = vec3(0.0);
    var diff = vec3(0.0);
    var w = 0.0;
    let dbg = u32(surf.misc.w);
    if (dbg == 1u) {
        out.color = main_pass_post_lighting_processing(pbr_input, out.color);
        return out;
    }
    if (surf.misc.z > 0.5 && dbg != 2u) {
        // Very rough dielectrics (walls): the blurriest mip is ~ the irradiance; skip the cube fetch.
        let want_spec = kind != 0u || rough < 0.75;
        let count = surf.kind.z;
        if (count > 0u) {
            let a = contrib(0, surf.vol_center[0], surf.vol_half[0], surf.vol_grid[0], p, n, r, lod, want_spec);
            spec += a.spec; diff += a.diff; w += a.w;
        }
        if (count > 1u) {
            let a = contrib(1, surf.vol_center[1], surf.vol_half[1], surf.vol_grid[1], p, n, r, lod, want_spec);
            spec += a.spec; diff += a.diff; w += a.w;
        }
        if (count > 2u) {
            let a = contrib(2, surf.vol_center[2], surf.vol_half[2], surf.vol_grid[2], p, n, r, lod, want_spec);
            spec += a.spec; diff += a.diff; w += a.w;
        }
        if (count > 3u) {
            let a = contrib(3, surf.vol_center[3], surf.vol_half[3], surf.vol_grid[3], p, n, r, lod, want_spec);
            spec += a.spec; diff += a.diff; w += a.w;
        }
    }
    if (w > 1.0) {
        spec /= w;
        diff /= w;
        w = 1.0;
    }
    spec += (1.0 - w) * sky(r);

    var f0 = mix(vec3(0.04), base, metallic);
    if (kind == 2u) {
        f0 = vec3(0.04);
    }
    let brdf = env_brdf(f0, rough, nov) * surf.tint.rgb * surf.tint.w;
    var add = spec * brdf * view.exposure;
    if (kind == 3u && surf.kind.y == 1u) {
        // Planar mirror: the reflection camera's image, already exposed.
        let uv = (in.position.xy - view.viewport.xy) / view.viewport.zw;
        add = textureSampleLevel(planar_texture, planar_sampler, clamp(uv, vec2(0.001), vec2(0.999)), 0.0).rgb * brdf;
    }
    // Diffuse bounce from the grid (metals and glass have ~none).
    add += diff * base * (1.0 - metallic) * (1.0 - pbr_input.material.specular_transmission) * surf.misc.x * view.exposure * w;
    if (surf.misc.y > 0.5) {
        // Alpha-blended glass: the blend multiplies rgb by alpha, the reflection must not be.
        add /= max(out.color.a, 0.05);
    }
    out.color = vec4(out.color.rgb + add, out.color.a);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
