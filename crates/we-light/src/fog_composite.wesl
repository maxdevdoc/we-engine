// we-light: joint-bilateral upsample of the low-res fog + blend (dst = inscatter + dst * T).
// Pipeline blend: color = src.rgb * 1 + dst.rgb * src.a.

struct FogGpu {
    albedo_density: vec4<f32>,
    ambient_falloff: vec4<f32>,
    params: vec4<f32>,
    wind_jitter: vec4<f32>,
    scales: vec4<f32>,
    sizes: vec4<f32>,
    steps_div: vec4<u32>,
}

@group(0) @binding(0) var<uniform> fog: FogGpu;
@if(MULTISAMPLED)
@group(0) @binding(1) var depth_texture: texture_depth_multisampled_2d;
@else
@group(0) @binding(1) var depth_texture: texture_depth_2d;
@group(0) @binding(2) var fog_texture: texture_2d<f32>;

// Infinite reverse-Z: view distance along -z = near / depth.
fn lin(d: f32) -> f32 {
    return fog.scales.z / max(d, 1.0e-7);
}

@fragment
fn fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let div = f32(fog.steps_div.y);
    let full = fog.sizes.xy;
    let low = fog.sizes.zw;
    let z0 = lin(textureLoad(depth_texture, vec2<i32>(position.xy), 0));

    let lp = position.xy / div - 0.5;
    let base = floor(lp);
    let f = lp - base;
    var acc = vec4(0.0);
    var wsum = 0.0;
    var best = vec4(0.0, 0.0, 0.0, 1.0);
    var best_err = 1.0e30;
    for (var j = 0; j < 4; j += 1) {
        let o = vec2(f32(j & 1), f32(j >> 1));
        let c = clamp(base + o, vec2(0.0), low - 1.0);
        let fpx = min(c * div + floor(div * 0.5), full - 1.0);
        let zi = lin(textureLoad(depth_texture, vec2<i32>(fpx), 0));
        let s = textureLoad(fog_texture, vec2<i32>(c), 0);
        let wb = mix(1.0 - f.x, f.x, o.x) * mix(1.0 - f.y, f.y, o.y);
        let rel = abs(zi - z0) / max(min(zi, z0), 1.0e-3);
        let w = wb * exp(-rel * 8.0) + 1.0e-5 * wb;
        acc += s * w;
        wsum += w;
        if (rel < best_err) {
            best_err = rel;
            best = s;
        }
    }
    var r = best;
    if (wsum > 1.0e-4) {
        r = acc / wsum;
    }
    return vec4(r.rgb, clamp(r.a, 0.0, 1.0));
}
