// we-light contact shading (contact.rs): darkens corners, gaps and the ground under things, from the depth buffer.
// shade: half size, `samples` taps in a disk around the pixel (the estimator of "Scalable Ambient Obscurance", McGuire,
//   Mara, Luebke 2012, with a distance-free scale), 16 rotations in a 4x4 tile
// soften: half size, 4x4 box over exactly one tile of rotations, not across depth edges
// lay: full size, depth-aware upsample, multiplied into the picture before the transparent things are drawn

struct Contact {
    // x: strength, y: radius (m), z: near plane, w: samples
    look: vec4<f32>,
    // xy: view-space x, y per unit of depth at ndc = 1; z: end of the effect (m); w: brightness that counts as lit
    lens: vec4<f32>,
    // full size (xy), half size (zw)
    sizes: vec4<f32>,
}

@group(0) @binding(0) var<uniform> contact: Contact;
@if(MULTISAMPLED)
@group(0) @binding(1) var depth_texture: texture_depth_multisampled_2d;
@else
@group(0) @binding(1) var depth_texture: texture_depth_2d;
// shade: the picture so far; soften: the shade; lay: the softened shade
@group(0) @binding(2) var input: texture_2d<f32>;
@group(0) @binding(3) var smooth_sampler: sampler;

const FAR: f32 = 20000.0;

// Infinite reverse-Z: view distance along -z = near / depth.
fn distance_at(p: vec2<i32>) -> f32 {
    let q = clamp(p, vec2<i32>(0), vec2<i32>(contact.sizes.xy) - 1);
    return min(contact.look.z / max(textureLoad(depth_texture, q, 0), 1.0e-9), FAR);
}

fn place(p: vec2<i32>, z: f32) -> vec3<f32> {
    let ndc = (vec2<f32>(p) + 0.5) / contact.sizes.xy * 2.0 - 1.0;
    return vec3<f32>(ndc.x * contact.lens.x, -ndc.y * contact.lens.y, -1.0) * z;
}

fn at(p: vec2<i32>) -> vec3<f32> {
    return place(p, distance_at(p));
}

// the smaller step of the two sides: the slope of the surface the pixel is on, not of the edge beside it
fn step_of(a: vec3<f32>, m: vec3<f32>, b: vec3<f32>) -> vec3<f32> {
    if (abs(a.z - m.z) < abs(b.z - m.z)) {
        return m - a;
    }
    return b - m;
}

@fragment
fn shade(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let half_px = vec2<i32>(position.xy);
    let px = min(half_px * 2, vec2<i32>(contact.sizes.xy) - 1);
    let z = distance_at(px);
    let radius = contact.look.y;
    // radius on the screen, pixels; never more than a sixth of the picture (a wall at the nose)
    let reach = min(radius / (contact.lens.y * z) * 0.5 * contact.sizes.y, contact.sizes.y / 6.0);
    let fade = smoothstep(2.0, 6.0, reach) * (1.0 - smoothstep(contact.lens.z * 0.6, contact.lens.z, z));
    if (fade <= 0.0) {
        return vec4<f32>(1.0, z, 0.0, 1.0);
    }
    let p = place(px, z);
    let right = step_of(at(px - vec2<i32>(1, 0)), p, at(px + vec2<i32>(1, 0)));
    let down = step_of(at(px - vec2<i32>(0, 1)), p, at(px + vec2<i32>(0, 1)));
    let n = normalize(cross(down, right));

    // 16 rotations, each once in a 4x4 tile, neighbours far apart (Bayer order)
    let b = vec2<u32>(half_px) & vec2<u32>(3u);
    let c = b.x ^ b.y;
    let turn = f32(((c & 1u) << 3u) | ((b.y & 1u) << 2u) | (c & 2u) | (b.y >> 1u)) / 16.0;
    let count = i32(contact.look.w);
    var sum = 0.0;
    for (var i = 0; i < count; i += 1) {
        let t = (f32(i) + 0.25 + 0.5 * turn) / contact.look.w;
        let angle = (f32(i) * 0.381966 + turn) * 6.2831853;
        // sqrt would spread the taps evenly; a little more of them near the pixel draws the thin gaps
        let away = pow(t, 0.75) * reach;
        let q = px + vec2<i32>(round(vec2<f32>(cos(angle), sin(angle)) * max(away, 1.5)));
        let v = at(q) - p;
        let vv = dot(v, v);
        let near = max(1.0 - vv / (radius * radius), 0.0);
        // the bias grows with distance: depth steps and the slope's error do
        sum += near * near * max(dot(v, n) - 0.002 * z - 0.01 * radius, 0.0) / sqrt(vv + 1.0e-6);
    }
    let gap = min(sum / contact.look.w * 2.6, 1.0);
    // only light from the sky is missing in a gap: what the sun or a lamp hits keeps most of its light
    let seen = textureLoad(input, px, 0).rgb;
    let lit = smoothstep(0.35, 1.5, dot(seen, vec3<f32>(0.2126, 0.7152, 0.0722)) / contact.lens.w);
    let keep = pow(1.0 - gap, 3.0 * contact.look.x * (1.0 - 0.7 * lit));
    return vec4<f32>(mix(1.0, keep, fade), z, 0.0, 1.0);
}

@fragment
fn soften(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let mid = textureLoad(input, vec2<i32>(position.xy), 0).rg;
    var sum = mid.x * 0.001;
    var weight = 0.001;
    // 4 reads between texels = the 4x4 box of texels -2..1
    for (var i = 0; i < 4; i += 1) {
        let o = vec2<f32>(f32(i & 1), f32(i >> 1u)) * 2.0 - 1.5;
        let s = textureSampleLevel(input, smooth_sampler, (position.xy + o) / contact.sizes.zw, 0.0).rg;
        let w = max(1.0 - abs(s.y - mid.y) / (0.04 * mid.y + 0.02), 0.0);
        sum += s.x * w;
        weight += w;
    }
    return vec4<f32>(sum / weight, mid.y, 0.0, 1.0);
}

@fragment
fn lay(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let z = distance_at(vec2<i32>(position.xy));
    if (z >= contact.lens.z) {
        return vec4<f32>(1.0);
    }
    // half-size texel i was taken at pixel 2i; the box of `soften` is centred half a texel before it
    let at_half = (position.xy - 0.5) * 0.5 + 0.5;
    let quick = textureSampleLevel(input, smooth_sampler, (at_half + 0.5) / contact.sizes.zw, 0.0).rg;
    if (abs(quick.y - z) < 0.015 * z) {
        return vec4<f32>(vec3<f32>(quick.x), 1.0);
    }
    // an edge: only the texels of the same thing
    let base = floor(at_half);
    let f = at_half - base;
    let last = vec2<i32>(contact.sizes.zw) - 1;
    var sum = 0.0;
    var weight = 0.0;
    for (var j = 0; j < 4; j += 1) {
        let o = vec2<i32>(j & 1, j >> 1u);
        let s = textureLoad(input, clamp(vec2<i32>(base) + o, vec2<i32>(0), last), 0).rg;
        let side = mix(1.0 - f, f, vec2<f32>(o));
        let w = side.x * side.y * exp(-abs(s.y - z) / (0.02 * z + 0.01)) + 1.0e-5;
        sum += s.x * w;
        weight += w;
    }
    return vec4<f32>(vec3<f32>(sum / weight), 1.0);
}
