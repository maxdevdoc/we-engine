// Glow around bright light: the picture is halved many times and added back up (see glow.rs).
// After Bevy's `bloom.wesl` (MIT / Apache-2.0): 13-tap downsample and Karis' firefly weights
// (Jimenez, "Next Generation Post Processing in Call of Duty", 2014), tent upsample.

struct Glow {
    // where this frame's pixel was in the last frame, both in clip space
    prev_clip_from_clip: mat4x4<f32>,
    // threshold, threshold - knee, 2 knee, 1 / (4 knee)
    threshold: vec4<f32>,
    // the camera's part of the picture, 0..1: xy = corner, zw = size
    viewport: vec4<f32>,
    // xy: sideways stretch, z: weight of this frame, 1 = no memory
    scale: vec4<f32>,
};

@group(0) @binding(0) var input_tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var<uniform> glow: Glow;
@group(0) @binding(3) var depth_tex: texture_depth_2d;
@group(0) @binding(4) var history_tex: texture_2d<f32>;

fn read(uv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(input_tex, samp, uv, 0.0).rgb;
}

fn soft_threshold(color: vec3<f32>) -> vec3<f32> {
    let brightness = max(color.r, max(color.g, color.b));
    let knee = clamp(brightness - glow.threshold.y, 0.0, glow.threshold.z);
    let part = max(brightness - glow.threshold.x, knee * knee * glow.threshold.w);
    return color * (part / max(brightness, 0.00001));
}

// one bright pixel among dark ones must not count for all of them
fn calm(color: vec3<f32>) -> vec3<f32> {
    return color / (1.0 + dot(color, vec3<f32>(0.2126, 0.7152, 0.0722)) / 4.0);
}

fn first(uv: vec2<f32>) -> vec3<f32> {
    let s = glow.scale.xy / vec2<f32>(textureDimensions(input_tex));
    let a = read(uv + s * vec2<f32>(-2.0, 2.0));
    let b = read(uv + s * vec2<f32>(0.0, 2.0));
    let c = read(uv + s * vec2<f32>(2.0, 2.0));
    let d = read(uv + s * vec2<f32>(-2.0, 0.0));
    let e = read(uv);
    let f = read(uv + s * vec2<f32>(2.0, 0.0));
    let g = read(uv + s * vec2<f32>(-2.0, -2.0));
    let h = read(uv + s * vec2<f32>(0.0, -2.0));
    let i = read(uv + s * vec2<f32>(2.0, -2.0));
    let j = read(uv + s * vec2<f32>(-1.0, 1.0));
    let k = read(uv + s * vec2<f32>(1.0, 1.0));
    let l = read(uv + s * vec2<f32>(-1.0, -1.0));
    let m = read(uv + s * vec2<f32>(1.0, -1.0));
    let sum = calm((a + b + d + e) * 0.03125) + calm((b + c + e + f) * 0.03125) + calm((d + e + g + h) * 0.03125)
        + calm((e + f + h + i) * 0.03125) + calm((j + k + l + m) * 0.125);
    // never 0 (black boxes on the way up) and never infinite (the memory would keep it)
    return soft_threshold(clamp(sum, vec3<f32>(0.0001), vec3<f32>(16000.0)));
}

@fragment
fn downsample_first(@builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(first(glow.viewport.xy + uv * glow.viewport.zw), 1.0);
}

struct Kept {
    @location(0) glow: vec4<f32>,
    @location(1) history: vec4<f32>,
};

// The camera trembles by parts of a pixel (temporal smoothing), so a glint thinner than a pixel is in the picture only
// now and then. Its glow is the mean over the frames, taken from where the place was in the last frame.
@fragment
fn downsample_kept(@builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32>) -> Kept {
    let at = glow.viewport.xy + uv * glow.viewport.zw;
    let now = first(at);
    let size = vec2<f32>(textureDimensions(depth_tex));
    let depth = textureLoad(depth_tex, vec2<i32>(min(at * size, size - 1.0)), 0);
    let prev = glow.prev_clip_from_clip * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    let was = vec2<f32>(0.5, -0.5) * prev.xy / max(prev.w, 1e-6) + 0.5;
    let old = clamp(textureSampleLevel(history_tex, samp, was, 0.0).rgb, vec3<f32>(0.0), vec3<f32>(16000.0));
    let seen = prev.w > 0.0 && all(was > vec2<f32>(0.0)) && all(was < vec2<f32>(1.0));
    let mean = mix(old, now, select(1.0, glow.scale.z, seen));
    return Kept(vec4<f32>(max(mean, vec3<f32>(0.0001)), 1.0), vec4<f32>(mean, 1.0));
}

@fragment
fn downsample(@builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let s = glow.scale.xy / vec2<f32>(textureDimensions(input_tex));
    let l = 2.0 * s;
    var sum = (read(uv - l) + read(uv + l) + read(uv + vec2<f32>(l.x, -l.y)) + read(uv + vec2<f32>(-l.x, l.y))) * 0.03125;
    sum += (read(uv - vec2<f32>(l.x, 0.0)) + read(uv + vec2<f32>(l.x, 0.0)) + read(uv - vec2<f32>(0.0, l.y)) + read(uv + vec2<f32>(0.0, l.y))) * 0.0625;
    sum += (read(uv) + read(uv - s) + read(uv + s) + read(uv + vec2<f32>(s.x, -s.y)) + read(uv + vec2<f32>(-s.x, s.y))) * 0.125;
    return vec4<f32>(sum, 1.0);
}

@fragment
fn upsample(@builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let s = glow.scale.xy / vec2<f32>(textureDimensions(input_tex));
    var sum = read(uv) * 0.25;
    sum += (read(uv - vec2<f32>(s.x, 0.0)) + read(uv + vec2<f32>(s.x, 0.0)) + read(uv - vec2<f32>(0.0, s.y)) + read(uv + vec2<f32>(0.0, s.y))) * 0.125;
    sum += (read(uv - s) + read(uv + s) + read(uv + vec2<f32>(s.x, -s.y)) + read(uv + vec2<f32>(-s.x, s.y))) * 0.0625;
    return vec4<f32>(sum, 1.0);
}
