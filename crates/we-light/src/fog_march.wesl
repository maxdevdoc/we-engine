// we-light: low-resolution volumetric fog ray-march (see fog.rs).
// Spot-shadow helper adapted from Bevy 0.20 volumetric_fog.wesl (MIT OR Apache-2.0).
// WebKit rule: never `let x = <texture|sampler>` — textures are only used directly.

import bevy_pbr::render::mesh_view_bindings::{lights, view, clustered_lights};
import bevy_pbr::render::mesh_view_types::{
    DIRECTIONAL_LIGHT_FLAGS_VOLUMETRIC_BIT,
    DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT,
    POINT_LIGHT_FLAGS_SHADOWS_ENABLED_BIT,
    POINT_LIGHT_FLAGS_VOLUMETRIC_BIT,
    POINT_LIGHT_FLAGS_SPOT_LIGHT_Y_NEGATIVE,
};
import bevy_pbr::render::shadow_sampling::sample_shadow_map_hardware;
import bevy_pbr::render::shadows::{get_cascade_index, world_to_directional_light_local};
import bevy_pbr::render::view_transformations::{frag_coord_to_ndc, position_ndc_to_view};
import bevy_pbr::render::clustered_forward as clustering;
import bevy_pbr::render::pbr_lighting::getDistanceAttenuation;
import bevy_render::maths::orthonormalize;

struct FogGpu {
    albedo_density: vec4<f32>,
    ambient_falloff: vec4<f32>,
    params: vec4<f32>,
    wind_jitter: vec4<f32>,
    scales: vec4<f32>,
    sizes: vec4<f32>,
    steps_div: vec4<u32>,
}

@group(1) @binding(0) var<uniform> fog: FogGpu;
@if(MULTISAMPLED)
@group(1) @binding(1) var depth_texture: texture_depth_multisampled_2d;
@else
@group(1) @binding(1) var depth_texture: texture_depth_2d;

const FRAC_4_PI: f32 = 0.07957747154594767;

fn hg(cos_theta: f32, g: f32) -> f32 {
    let d = 1.0 + g * g - 2.0 * g * cos_theta;
    return FRAC_4_PI * (1.0 - g * g) / (d * sqrt(d));
}

fn hash13(p3_in: vec3<f32>) -> f32 {
    var p3 = fract(p3_in * 0.1031);
    p3 += dot(p3, p3.zyx + 31.32);
    return fract((p3.x + p3.y) * p3.z);
}

fn value_noise(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = mix(hash13(i), hash13(i + vec3(1.0, 0.0, 0.0)), u.x);
    let b = mix(hash13(i + vec3(0.0, 1.0, 0.0)), hash13(i + vec3(1.0, 1.0, 0.0)), u.x);
    let c = mix(hash13(i + vec3(0.0, 0.0, 1.0)), hash13(i + vec3(1.0, 0.0, 1.0)), u.x);
    let d = mix(hash13(i + vec3(0.0, 1.0, 1.0)), hash13(i + vec3(1.0, 1.0, 1.0)), u.x);
    return mix(mix(a, b, u.y), mix(c, d, u.y), u.z);
}

fn fog_density(p: vec3<f32>) -> f32 {
    let h = max(p.y - fog.params.x, 0.0);
    var d = fog.albedo_density.w * exp(-h * fog.ambient_falloff.w);
    let q = p * vec3(0.11, 0.25, 0.11) + fog.wind_jitter.xyz * 0.11;
    let n = value_noise(q) * 0.65 + value_noise(q * 2.7 + 7.3) * 0.35;
    d *= mix(1.0, 2.0 * n, fog.params.w);
    return max(d, 0.0);
}

fn ign(pixel: vec2<f32>, frame: u32) -> f32 {
    let xy = pixel + 5.588238 * f32(frame % 64u);
    return fract(52.9829189 * fract(0.06711056 * xy.x + 0.00583715 * xy.y));
}

fn spot_shadow(light_id: u32, p_world: vec3<f32>) -> f32 {
    let light = &clustered_lights.data[light_id];
    let surface_to_light = (*light).position_radius.xyz - p_world;
    var spot_dir = vec3<f32>((*light).light_custom_data.x, 0.0, (*light).light_custom_data.y);
    spot_dir.y = sqrt(max(0.0, 1.0 - spot_dir.x * spot_dir.x - spot_dir.z * spot_dir.z));
    if (((*light).flags & POINT_LIGHT_FLAGS_SPOT_LIGHT_Y_NEGATIVE) != 0u) {
        spot_dir.y = -spot_dir.y;
    }
    let fwd = -spot_dir;
    let offset_position = -surface_to_light + ((*light).shadow_depth_bias * normalize(surface_to_light));
    let light_inv_rot = orthonormalize(fwd);
    let projected_position = offset_position * light_inv_rot;
    let f_div_minus_z = 1.0 / ((*light).spot_light_tan_angle * -projected_position.z);
    let shadow_xy_ndc = projected_position.xy * f_div_minus_z;
    let shadow_uv = shadow_xy_ndc * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5, 0.5);
    // 0.1 must match POINT_LIGHT_NEAR_Z
    let depth = 0.1 / -projected_position.z;
    return sample_shadow_map_hardware(shadow_uv, depth, i32(light_id) + lights.spot_light_shadowmap_offset);
}

@fragment
fn fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let div = f32(fog.steps_div.y);
    let full = fog.sizes.xy;
    // Full-res pixel this low-res texel represents (same rule in the composite pass).
    let fpx = min(floor(position.xy) * div + floor(div * 0.5), full - 1.0);
    let frag = vec4(fpx + 0.5, 0.0, 1.0);
    let depth = textureLoad(depth_texture, vec2<i32>(fpx), 0);

    let ndc_xy = frag_coord_to_ndc(frag).xy;
    let near_view = position_ndc_to_view(vec3(ndc_xy, 1.0));
    let dir_view = normalize(near_view);
    var surface_dist = 1.0e6;
    if (depth > 0.0) {
        surface_dist = length(position_ndc_to_view(vec3(ndc_xy, depth)));
    }
    let march_len = min(surface_dist, fog.params.z);
    let cam = view.world_position;
    let dir = normalize((view.world_from_view * vec4(dir_view, 0.0)).xyz);

    let steps = max(fog.steps_div.x, 1u);
    let inv_n = 1.0 / f32(steps);
    var frame = 0u;
    if (fog.scales.w > 0.5) {
        frame = fog.steps_div.z;
    }
    let jitter = (ign(floor(position.xy), frame) - 0.5) * fog.wind_jitter.w;

    let albedo = fog.albedo_density.rgb;
    let ambient = fog.ambient_falloff.rgb * view.exposure;
    let g = fog.params.y;
    let sun_scale = fog.scales.x * view.exposure;
    let local_scale = fog.scales.y * view.exposure;

    var transmittance = 1.0;
    var inscatter = vec3(0.0);

    // Moon (first directional light, if volumetric).
    var has_sun = false;
    var sun_dir = vec3(0.0, 1.0, 0.0);
    var sun_color = vec3(0.0);
    var sun_phase = 0.0;
    var sun_bias = 0.0;
    if (lights.n_directional_lights > 0u) {
        let sun = &lights.directional_lights[0];
        if (((*sun).flags & DIRECTIONAL_LIGHT_FLAGS_VOLUMETRIC_BIT) != 0u) {
            has_sun = true;
            sun_dir = (*sun).direction_to_light.xyz;
            sun_color = (*sun).color.rgb * sun_scale;
            sun_phase = hg(dot(sun_dir, dir), g);
            sun_bias = (*sun).shadow_depth_bias;
        }
    }

    for (var i = 0u; i < steps; i += 1u) {
        // Quadratic spacing: u in (0,1], t = L u^2.
        let u = clamp((f32(i) + 0.5 + jitter) * inv_n, 0.0, 1.0);
        let t = march_len * u * u;
        let ds = march_len * 2.0 * max(u, 0.5 * inv_n) * inv_n;
        let p = cam + dir * t;
        // Fade in over the first metres: no fog "wall" glued to the lens.
        let dens = fog_density(p) * smoothstep(0.2, 2.5, t);
        if (dens < 1.0e-5) {
            continue;
        }
        var light = ambient;
        let view_z = dir_view.z * t;

        if (has_sun) {
            var vis = 1.0;
            let sun = &lights.directional_lights[0];
            if (((*sun).flags & DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) != 0u) {
                let cascade = get_cascade_index(0u, view_z);
                let ll = world_to_directional_light_local(0u, cascade, vec4(p + sun_bias * sun_dir, 1.0));
                if (ll.w != 0.0) {
                    vis = sample_shadow_map_hardware(ll.xy, ll.z, i32((*sun).depth_texture_base_index + cascade));
                }
            }
            light += sun_color * sun_phase * vis;
        }

        // Local lights of the froxel cluster.
        let cluster_index = clustering::view_fragment_cluster_index(frag.xy, view_z, false);
        let ranges = clustering::unpack_clusterable_object_index_ranges(cluster_index);
        for (var k: u32 = ranges.first_point_light_index_offset; k < ranges.first_rect_light_index_offset; k = k + 1u) {
            let light_id = clustering::get_clusterable_object_id(k);
            let lt = &clustered_lights.data[light_id];
            // Bevy flags only lamps with shadow maps; steps_div.w: lamps without one light the fog too
            let bare = fog.steps_div.w == 1u && ((*lt).flags & POINT_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) == 0u;
            if (((*lt).flags & POINT_LIGHT_FLAGS_VOLUMETRIC_BIT) == 0u && !bare) {
                continue;
            }
            let to_light = (*lt).position_radius.xyz - p;
            let dist2 = dot(to_light, to_light);
            let l = to_light * inverseSqrt(max(dist2, 1.0e-6));
            var att = getDistanceAttenuation(dist2, (*lt).color_inverse_square_range.w);
            if (k >= ranges.first_spot_light_index_offset) {
                var spot_dir = vec3<f32>((*lt).light_custom_data.x, 0.0, (*lt).light_custom_data.y);
                spot_dir.y = sqrt(max(0.0, 1.0 - spot_dir.x * spot_dir.x - spot_dir.z * spot_dir.z));
                if (((*lt).flags & POINT_LIGHT_FLAGS_SPOT_LIGHT_Y_NEGATIVE) != 0u) {
                    spot_dir.y = -spot_dir.y;
                }
                let cd = dot(-spot_dir, l);
                let a = saturate(cd * (*lt).light_custom_data.z + (*lt).light_custom_data.w);
                att *= a * a;
                if (att > 0.0 && ((*lt).flags & POINT_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) != 0u) {
                    att *= spot_shadow(light_id, p);
                }
            }
            if (att > 0.0) {
                light += (*lt).color_inverse_square_range.rgb * local_scale * att * hg(dot(l, dir), g);
            }
        }

        let tau = exp(-dens * ds);
        inscatter += transmittance * light * albedo * (1.0 - tau);
        transmittance *= tau;
        if (transmittance < 0.01) {
            break;
        }
    }

    // Beyond the march range: ambient-only, density at the end point, capped length.
    let rest = min(surface_dist - march_len, 400.0);
    if (rest > 0.0) {
        let dens = fog_density(cam + dir * min(surface_dist, fog.params.z + 0.5 * rest));
        let tau = exp(-dens * rest);
        inscatter += transmittance * ambient * albedo * (1.0 - tau);
        transmittance *= tau;
    }
    return vec4(inscatter, transmittance);
}
