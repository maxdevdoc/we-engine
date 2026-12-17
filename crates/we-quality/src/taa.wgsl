// Temporal upscaling (TAAU) for `upscale: taa`: the 3D camera renders at the internal resolution with a
// sub-pixel jittered projection; `resolve` (output resolution) accumulates those samples into a history
// image, `present` sharpens the history onto the window / snapshot target.
//
// Public sources: B. Karis, "High Quality Temporal Supersampling" (SIGGRAPH 2014 Advances): reprojection,
// neighbourhood clamp, luminance weighting, Blackman-Harris-like sample weights; M. Salvi, "An Excursion in
// Temporal Supersampling" (GDC 2016): variance clipping; AMD FidelityFX Super Resolution 2 documentation
// (jitter sequence/space, upsample weight by sample distance); T. Lottes, "FidelityFX CAS" (sharpening
// limited to the local min/max). No code copied: written for this engine (MIT OR Apache-2.0).
//
// WebGPU/WebKit rules (docs/errors.md WE-0002/0003): textures and samplers are only named as globals
// (never `let t = tex`), and only textureLoad / textureSampleLevel / textureGather are used (no implicit
// derivatives, so no uniform-control-flow requirement).

struct Taa {
    // current frame, unjittered: world <- clip
    world_from_clip: mat4x4<f32>,
    // previous frame, unjittered: clip <- world
    prev_clip_from_world: mat4x4<f32>,
    // xy: jitter of this frame in internal pixels (TemporalJitter.offset), zw: internal size (px)
    jitter_size: vec4<f32>,
    // xy: output size (px), z: base blend weight of the current frame, w: 1 = history invalid (reset)
    out_params: vec4<f32>,
    // x: sharpening 0..1, y: variance clip gamma, z: debug view (0 off), w: sample weight falloff k
    // (weight = exp(-k·d²), d = distance of the sample to the output pixel centre in output pixels)
    misc: vec4<f32>,
    // previous frame clip <- current frame clip (unjittered; = prev_clip_from_world · world_from_clip):
    // one matrix product per pixel in the lean resolve
    prev_clip_from_clip: mat4x4<f32>,
    // x: reactive strength (0 = off). The alpha of the camera's main texture is then a reactive mask in the
    // manner of FSR 2's: where a pass cleared it toward 0 (weather particles: things that move without motion
    // vectors and live a frame per pixel), the current frame replaces the history instead of blending at ~0.1.
    extra: vec4<f32>,
};

@group(0) @binding(0) var<uniform> taa: Taa;
@group(0) @binding(1) var color_tex: texture_2d<f32>;
@group(0) @binding(2) var depth_tex: texture_depth_2d;
@group(0) @binding(3) var history_tex: texture_2d<f32>;
@group(0) @binding(4) var lin_sampler: sampler;
// non-filtering: depth textures pair only with non-filtering/comparison samplers in WebGPU
@group(0) @binding(5) var point_sampler: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) i: u32) -> VsOut {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var o: VsOut;
    o.pos = vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    return o;
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.299, 0.587, 0.114));
}

// Catmull-Rom history fetch with 5 bilinear taps (corners dropped), after the optimized form described in
// public talks on TAA (e.g. Jimenez, "Filmic SMAA", SIGGRAPH 2016) — sharper than one bilinear tap.
fn history_catmull_rom(uv: vec2<f32>, size: vec2<f32>) -> vec3<f32> {
    let p = uv * size;
    let t1 = floor(p - 0.5) + 0.5;
    let f = p - t1;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let o12 = w2 / w12;
    let inv = 1.0 / size;
    let t0 = (t1 - 1.0) * inv;
    let t3 = (t1 + 2.0) * inv;
    let t12 = (t1 + o12) * inv;
    var c = textureSampleLevel(history_tex, lin_sampler, vec2<f32>(t12.x, t0.y), 0.0).rgb * (w12.x * w0.y);
    c += textureSampleLevel(history_tex, lin_sampler, vec2<f32>(t0.x, t12.y), 0.0).rgb * (w0.x * w12.y);
    c += textureSampleLevel(history_tex, lin_sampler, vec2<f32>(t12.x, t12.y), 0.0).rgb * (w12.x * w12.y);
    c += textureSampleLevel(history_tex, lin_sampler, vec2<f32>(t3.x, t12.y), 0.0).rgb * (w3.x * w12.y);
    c += textureSampleLevel(history_tex, lin_sampler, vec2<f32>(t12.x, t3.y), 0.0).rgb * (w12.x * w3.y);
    let wsum = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
    return max(c / wsum, vec3<f32>(0.0));
}

@fragment
fn resolve(in: VsOut) -> @location(0) vec4<f32> {
    let out_size = taa.out_params.xy;
    let isize = taa.jitter_size.zw;
    let j = taa.jitter_size.xy;
    let uv = in.pos.xy / out_size;
    // Output pixel centre in internal pixels (unjittered screen position). Internal texel coordinate t
    // shows the scene at t + j (Bevy's TemporalJitter moves the image by -offset pixels; j = offset), so
    // pixel k sampled the scene at k + 0.5 + j.
    let p = uv * isize;
    let imax = vec2<i32>(isize) - vec2<i32>(1);
    let k = clamp(vec2<i32>(floor(p - j)), vec2<i32>(0), imax);

    // 3x3 neighbourhood of the current frame: moments for the variance clip box (Salvi), the nearest
    // sample (Karis: weight by distance to the output pixel centre).
    var m1 = vec3<f32>(0.0);
    var m2 = vec3<f32>(0.0);
    var mn = vec3<f32>(1.0e9);
    var mx = vec3<f32>(-1.0e9);
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            let c = textureLoad(color_tex, clamp(k + vec2<i32>(dx, dy), vec2<i32>(0), imax), 0).rgb;
            m1 += c;
            m2 += c * c;
            mn = min(mn, c);
            mx = max(mx, c);
        }
    }
    let cur4 = textureLoad(color_tex, k, 0);
    let cur = cur4.rgb;
    let mu = m1 / 9.0;
    let sigma = sqrt(max(m2 / 9.0 - mu * mu, vec3<f32>(0.0)));
    let gamma = taa.misc.y;
    let lo = max(mn, mu - gamma * sigma);
    let hi = min(mx, mu + gamma * sigma);

    // Distance (output pixels) from this pixel's centre to the scene position of sample k.
    let d = (vec2<f32>(k) + 0.5 + j - p) * (out_size / isize);
    let w = exp(-taa.misc.w * dot(d, d));

    // Smooth current estimate (jitter cancelled, bilinear) — used when there is no history.
    let smooth_cur = textureSampleLevel(color_tex, lin_sampler, (p - j) / isize, 0.0).rgb;

    // Reprojection (static world: camera motion only). Closest depth of the 2x2 footprint (reverse Z:
    // larger = closer) keeps edges of near objects from smearing.
    let dg = textureGather(depth_tex, point_sampler, (p - j) / isize);
    let depth = max(max(dg.x, dg.y), max(dg.z, dg.w));
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let world = taa.world_from_clip * vec4<f32>(ndc, depth, 1.0);
    let prev = taa.prev_clip_from_world * world;
    let prev_ndc = prev.xy / prev.w;
    let prev_uv = vec2<f32>(prev_ndc.x * 0.5 + 0.5, 0.5 - prev_ndc.y * 0.5);
    let off = any(prev_uv < vec2<f32>(0.0)) || any(prev_uv > vec2<f32>(1.0)) || prev.w <= 0.0;

    if (taa.misc.z > 0.5) {
        // debug views: 1 = jitter-cancelled bilinear current frame, 2 = nearest current sample
        if (taa.misc.z < 1.5) {
            return vec4<f32>(smooth_cur, 1.0);
        }
        return vec4<f32>(cur, 1.0);
    }
    if (taa.out_params.w > 0.5 || off) {
        // No usable history: the current frame, nearest sample blended with the smooth estimate.
        return vec4<f32>(mix(smooth_cur, cur, w), 1.0);
    }
    var hist = history_catmull_rom(prev_uv, out_size);
    hist = clamp(hist, lo, hi);

    // Current weight: base blend × how close sample k is to this pixel; luminance weighting (Karis)
    // suppresses flicker of bright sub-pixel details.
    let a = taa.out_params.z * w;
    let wc = a / (1.0 + luma(cur));
    let wh = (1.0 - a) / (1.0 + luma(hist));
    let res = (cur * wc + hist * wh) / max(wc + wh, 1.0e-5);
    // reactive pixels: the jitter-cancelled bilinear current frame instead of the accumulated one
    let react = clamp((1.0 - cur4.a) * taa.extra.x, 0.0, 1.0);
    return vec4<f32>(mix(res, smooth_cur, react), 1.0);
}

// Present: history -> output target, sharpened within the local min/max (no halos), CAS-like. Uses only
// `taa` (binding 0) and `history_tex` (binding 3, here the freshly resolved history).

@fragment
fn present(in: VsOut) -> @location(0) vec4<f32> {
    let p = vec2<i32>(in.pos.xy);
    let lim = vec2<i32>(taa.out_params.xy) - vec2<i32>(1);
    let c = textureLoad(history_tex, clamp(p, vec2<i32>(0), lim), 0).rgb;
    let n = textureLoad(history_tex, clamp(p + vec2<i32>(0, -1), vec2<i32>(0), lim), 0).rgb;
    let s = textureLoad(history_tex, clamp(p + vec2<i32>(0, 1), vec2<i32>(0), lim), 0).rgb;
    let e = textureLoad(history_tex, clamp(p + vec2<i32>(1, 0), vec2<i32>(0), lim), 0).rgb;
    let w = textureLoad(history_tex, clamp(p + vec2<i32>(-1, 0), vec2<i32>(0), lim), 0).rgb;
    let mn = min(c, min(min(n, s), min(e, w)));
    let mx = max(c, max(max(n, s), max(e, w)));
    let sharp = c + taa.misc.x * (4.0 * c - (n + s + e + w)) * 0.25;
    return vec4<f32>(clamp(sharp, mn, mx), 1.0);
}

// ---------------------------------------------------------------- lean variants (`?taav=`, phones)
// The full resolve above reads 9 + 1 + 4 (gather) + 5 texels and runs two matrix products per output pixel.
// `resolve_lean`: 5-tap cross min/max clamp around the nearest sample (no variance box, no smooth estimate
// except on reset), depth = one textureLoad of that sample, one reprojection matrix, history = one bilinear
// tap (`resolve_lean`) or the 5-tap Catmull-Rom (`resolve_lean_cr`). `resolve_copy` = the nearest current
// sample only (cost floor of a full-resolution pass, for measurements).

struct Cross {
    c: vec4<f32>,
    mn: vec3<f32>,
    mx: vec3<f32>,
};

fn lean_current(k: vec2<i32>, imax: vec2<i32>) -> Cross {
    let c4 = textureLoad(color_tex, k, 0);
    let c = c4.rgb;
    let n = textureLoad(color_tex, max(k - vec2<i32>(0, 1), vec2<i32>(0)), 0).rgb;
    let s = textureLoad(color_tex, min(k + vec2<i32>(0, 1), imax), 0).rgb;
    let e = textureLoad(color_tex, min(k + vec2<i32>(1, 0), imax), 0).rgb;
    let w = textureLoad(color_tex, max(k - vec2<i32>(1, 0), vec2<i32>(0)), 0).rgb;
    let mn = min(c, min(min(n, s), min(e, w)));
    let mx = max(c, max(max(n, s), max(e, w)));
    return Cross(c4, mn, mx);
}

fn lean_resolve(pos: vec2<f32>, catmull: bool) -> vec4<f32> {
    let out_size = taa.out_params.xy;
    let isize = taa.jitter_size.zw;
    let j = taa.jitter_size.xy;
    let uv = pos / out_size;
    let p = uv * isize;
    let imax = vec2<i32>(isize) - vec2<i32>(1);
    let k = clamp(vec2<i32>(floor(p - j)), vec2<i32>(0), imax);
    let cs = lean_current(k, imax);
    let cur = cs.c.rgb;
    let d = (vec2<f32>(k) + 0.5 + j - p) * (out_size / isize);
    let w = exp(-taa.misc.w * dot(d, d));
    let depth = textureLoad(depth_tex, k, 0);
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let prev = taa.prev_clip_from_clip * vec4<f32>(ndc, depth, 1.0);
    let prev_ndc = prev.xy / prev.w;
    let prev_uv = vec2<f32>(prev_ndc.x * 0.5 + 0.5, 0.5 - prev_ndc.y * 0.5);
    let off = any(prev_uv < vec2<f32>(0.0)) || any(prev_uv > vec2<f32>(1.0)) || prev.w <= 0.0;
    if (taa.out_params.w > 0.5 || off) {
        let smooth_cur = textureSampleLevel(color_tex, lin_sampler, (p - j) / isize, 0.0).rgb;
        return vec4<f32>(mix(smooth_cur, cur, w), 1.0);
    }
    var hist: vec3<f32>;
    if (catmull) {
        hist = history_catmull_rom(prev_uv, out_size);
    } else {
        hist = textureSampleLevel(history_tex, lin_sampler, prev_uv, 0.0).rgb;
    }
    hist = clamp(hist, cs.mn, cs.mx);
    let a = taa.out_params.z * w;
    let wc = a / (1.0 + luma(cur));
    let wh = (1.0 - a) / (1.0 + luma(hist));
    var res = (cur * wc + hist * wh) / max(wc + wh, 1.0e-5);
    // reactive pixels (rare: only under weather particles): the jitter-cancelled bilinear current frame
    let react = clamp((1.0 - cs.c.a) * taa.extra.x, 0.0, 1.0);
    if (react > 0.004) {
        res = mix(res, textureSampleLevel(color_tex, lin_sampler, (p - j) / isize, 0.0).rgb, react);
    }
    return vec4<f32>(res, 1.0);
}

@fragment
fn resolve_lean(in: VsOut) -> @location(0) vec4<f32> {
    return lean_resolve(in.pos.xy, false);
}

@fragment
fn resolve_lean_cr(in: VsOut) -> @location(0) vec4<f32> {
    return lean_resolve(in.pos.xy, true);
}

@fragment
fn resolve_copy(in: VsOut) -> @location(0) vec4<f32> {
    let isize = taa.jitter_size.zw;
    let p = in.pos.xy / taa.out_params.xy * isize;
    let k = clamp(vec2<i32>(floor(p - taa.jitter_size.xy)), vec2<i32>(0), vec2<i32>(isize) - vec2<i32>(1));
    return vec4<f32>(textureLoad(color_tex, k, 0).rgb, 1.0);
}

// Present without sharpening: one load.
@fragment
fn present_copy(in: VsOut) -> @location(0) vec4<f32> {
    let lim = vec2<i32>(taa.out_params.xy) - vec2<i32>(1);
    return vec4<f32>(textureLoad(history_tex, clamp(vec2<i32>(in.pos.xy), vec2<i32>(0), lim), 0).rgb, 1.0);
}
