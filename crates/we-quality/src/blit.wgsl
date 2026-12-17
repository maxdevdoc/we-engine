// Bilinear present of one image onto a 2D camera's target (blit.rs): the upscale pass of `upscale = off` and the
// snapshot preview. The pass sets the viewport to the destination rectangle, so `uv` spans exactly that rectangle.
//
// WebGPU/WebKit rules (docs/errors.md WE-0002/0003): the texture and the sampler are only named as globals, and
// only textureSampleLevel is used (no implicit derivatives).

struct Blit {
    // xy: the shown part of the image as a fraction of it (from the top-left corner)
    uv_scale: vec4<f32>,
};

@group(0) @binding(0) var<uniform> blit: Blit;
@group(0) @binding(1) var src: texture_2d<f32>;
@group(0) @binding(2) var src_sampler: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_blit(@builtin(vertex_index) i: u32) -> VsOut {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var o: VsOut;
    o.pos = vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    o.uv = uv;
    return o;
}

@fragment
fn fs_blit(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(textureSampleLevel(src, src_sampler, in.uv * blit.uv_scale.xy, 0.0).rgb, 1.0);
}
