// Hardware raster of the selected clusters: one drawIndirect(vertex_count = 3 * max_cluster_triangles,
// instance_count = selected clusters). Instance i draws cluster visible[i]; vertices past the cluster's
// triangle count collapse to a degenerate triangle (clipped, no fragments). Reference shading only;
// the engine will plug the decoded attributes into its PBR path.
// Buffers are the `.wecl` sections uploaded as-is (docs/formats/wecl.md). No textures/samplers here.

struct MeshParams {
    clip_from_mesh: mat4x4<f32>,
    pos_origin: vec4<f32>, // xyz; w = 1: tint by cluster id (debug), 0: plain shading
    pos_step: vec4<f32>,   // xyz
    uv_origin_step: vec4<f32>, // uv_origin.xy, uv_step.xy
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) cluster: u32,
}

const CLUSTER_WORDS: u32 = 20u;

@group(0) @binding(0) var<storage, read> clusters: array<u32>;
@group(0) @binding(1) var<storage, read> visible: array<u32>;
@group(0) @binding(2) var<storage, read> vertices: array<u32>;
@group(0) @binding(3) var<storage, read> indices: array<u32>;
@group(0) @binding(4) var<uniform> mesh: MeshParams;

fn oct_decode(nx: u32, ny: u32) -> vec3<f32> {
    // snorm8 → [-1, 1]
    let sx = f32(i32(nx << 24u) >> 24u) / 127.0;
    let sy = f32(i32(ny << 24u) >> 24u) / 127.0;
    var x = max(sx, -1.0);
    var y = max(sy, -1.0);
    let z = 1.0 - abs(x) - abs(y);
    let t = max(-z, 0.0);
    x = x + select(t, -t, x >= 0.0);
    y = y + select(t, -t, y >= 0.0);
    return normalize(vec3<f32>(x, y, z));
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VsOut {
    var out: VsOut;
    let ci = visible[ii];
    let b = ci * CLUSTER_WORDS;
    let index_byte_offset = clusters[b];
    let vertex_offset = clusters[b + 1u];
    let tri_count = clusters[b + 2u] & 0xffu;
    out.cluster = ci;
    if (vi >= tri_count * 3u) {
        out.clip = vec4<f32>(0.0, 0.0, 0.0, 0.0); // all three corners identical → degenerate, culled
        out.normal = vec3<f32>(0.0, 0.0, 1.0);
        out.uv = vec2<f32>(0.0, 0.0);
        return out;
    }
    let byte = index_byte_offset + vi;
    let local = (indices[byte >> 2u] >> ((byte & 3u) * 8u)) & 0xffu;
    let v = (vertex_offset + local) * 3u;
    let w0 = vertices[v];
    let w1 = vertices[v + 1u];
    let w2 = vertices[v + 2u];
    let q = vec3<f32>(f32(w0 & 0xffffu), f32(w0 >> 16u), f32(w1 & 0xffffu));
    let pos = mesh.pos_origin.xyz + q * mesh.pos_step.xyz;
    out.clip = mesh.clip_from_mesh * vec4<f32>(pos, 1.0);
    out.normal = oct_decode((w1 >> 16u) & 0xffu, w1 >> 24u);
    out.uv = mesh.uv_origin_step.xy + vec2<f32>(f32(w2 & 0xffffu), f32(w2 >> 16u)) * mesh.uv_origin_step.zw;
    return out;
}

fn hash_color(c: u32) -> vec3<f32> {
    var h = c * 747796405u + 2891336453u;
    h = ((h >> ((h >> 28u) + 4u)) ^ h) * 277803737u;
    h = (h >> 22u) ^ h;
    return vec3<f32>(f32(h & 0xffu), f32((h >> 8u) & 0xffu), f32((h >> 16u) & 0xffu)) / 255.0;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let light = normalize(vec3<f32>(0.4, 0.8, 0.45));
    let ndl = max(dot(normalize(in.normal), light), 0.0);
    let base = mix(vec3<f32>(0.7, 0.7, 0.7), hash_color(in.cluster), 0.5 * mesh.pos_origin.w);
    return vec4<f32>(base * (0.2 + 0.8 * ndl), 1.0);
}
