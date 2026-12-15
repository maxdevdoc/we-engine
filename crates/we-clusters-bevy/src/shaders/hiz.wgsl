// we-clusters-bevy: depth pyramid for occlusion culling (ADR 0028). Reverse-Z: every texel holds the
// FARTHEST depth (the minimum) of the screen area it covers, so "nearest point of a cluster's sphere is
// farther than the texels it touches" proves the cluster hidden.
//   fs_reduce — level 0 (power-of-two size) from the view's depth buffer: the minimum over every depth
//               pixel (and every MSAA sample) the texel overlaps; the viewport rectangle of the depth
//               texture maps onto the whole level (resolution scaling changes only the rectangle);
//   fs_down   — level n + 1 from level n: minimum of 2 × 2 (sizes halve exactly).
// Plain fullscreen-triangle render passes into r32float mips, textureLoad only (no filtering, no
// storage textures). The Rust side swaps the marked function for multisampled depth.
// WebKit (WE-0002): textures are named only inside texture* calls.

struct Params {
    src: vec4<f32>, // viewport of the depth buffer: origin xy, size zw (pixels)
    dst: vec4<f32>, // level 0 size xy
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
@group(0) @binding(2) var src_tex: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

//#DEPTH_PIXEL
fn depth_pixel(p: vec2<i32>) -> f32 {
    return textureLoad(depth_tex, p, 0);
}
//#END

@fragment
fn fs_reduce(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let t = floor(p.xy);
    let scale = params.src.zw / params.dst.xy;
    // every pixel the texel overlaps (0.01: float rounding must only ever add a pixel)
    let lo = max(vec2<i32>(floor(t * scale - 0.01)), vec2<i32>(0));
    let hi = min(vec2<i32>(ceil((t + 1.0) * scale + 0.01)), vec2<i32>(params.src.zw));
    let origin = vec2<i32>(params.src.xy);
    var d = 1.0;
    for (var y = lo.y; y < hi.y; y = y + 1) {
        for (var x = lo.x; x < hi.x; x = x + 1) {
            d = min(d, depth_pixel(origin + vec2<i32>(x, y)));
        }
    }
    return vec4<f32>(d, 0.0, 0.0, 1.0);
}

@fragment
fn fs_down(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let t = vec2<i32>(p.xy) * 2;
    let m = vec2<i32>(textureDimensions(src_tex)) - vec2<i32>(1);
    let a = textureLoad(src_tex, min(t, m), 0).x;
    let b = textureLoad(src_tex, min(t + vec2<i32>(1, 0), m), 0).x;
    let c = textureLoad(src_tex, min(t + vec2<i32>(0, 1), m), 0).x;
    let d = textureLoad(src_tex, min(t + vec2<i32>(1, 1), m), 0).x;
    return vec4<f32>(min(min(a, b), min(c, d)), 0.0, 0.0, 1.0);
}
