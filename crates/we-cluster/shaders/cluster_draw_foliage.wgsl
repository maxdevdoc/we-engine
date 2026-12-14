// Foliage-aware variant of `cluster_draw.wgsl` (.wecl v2): same vertex path, plus cluster flags
// (byte 3 of cluster word 2): FOLIAGE = 1, IMPOSTOR = 2.
// Impostor clusters (one quad, uv = corner in [0,1]²) are drawn as a hemi-octahedral billboard
// impostor (docs/formats/wecl.md, src/impostor.rs): the vertex shader turns the quad into a
// camera-facing square of half-size `radius` around the canopy centre and picks the frame nearest to
// the direction centre → eye; the fragment shader intersects the view ray with that frame's plane and
// samples the atlas (albedo.a = coverage, normal.rgb = mesh-space normal) with a *hashed* alpha test,
// so the expected coverage equals the baked coverage at every distance and mip level
// (Wyman & McGuire 2017).
// Extra bindings: 5 = albedo atlas (RGBA8, mipmapped, box-filtered alpha), 6 = normal atlas, 7 = sampler.
//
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
    eye: vec4<f32>,            // xyz: camera position in mesh space
    imp_sphere: vec4<f32>,     // impostor section: canopy centre xyz, radius
    imp_grid: vec4<f32>,       // impostor section: grid (frames per side), tile texels, atlas size, 0
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) cluster: u32,
    @location(3) @interpolate(flat) flags: u32,
    @location(4) world: vec3<f32>,
    @location(5) @interpolate(flat) frame: vec2<u32>,
}

const CLUSTER_WORDS: u32 = 20u;

@group(0) @binding(0) var<storage, read> clusters: array<u32>;
@group(0) @binding(1) var<storage, read> visible: array<u32>;
@group(0) @binding(2) var<storage, read> vertices: array<u32>;
@group(0) @binding(3) var<storage, read> indices: array<u32>;
@group(0) @binding(4) var<uniform> mesh: MeshParams;
@group(0) @binding(5) var atlas_albedo: texture_2d<f32>;
@group(0) @binding(6) var atlas_normal: texture_2d<f32>;
@group(0) @binding(7) var atlas_sampler: sampler;

// Same formulas as src/impostor.rs (hemi_oct_encode / hemi_oct_decode / frame_axes).
fn hemi_oct_encode(d_in: vec3<f32>) -> vec2<f32> {
    let d = vec3<f32>(d_in.x, max(d_in.y, 0.0), d_in.z);
    let s = max(abs(d.x) + abs(d.y) + abs(d.z), 1e-20);
    let p = vec2<f32>(d.x, d.z) / s;
    return vec2<f32>(p.x + p.y, p.x - p.y);
}

fn hemi_oct_decode(e: vec2<f32>) -> vec3<f32> {
    let px = (e.x + e.y) * 0.5;
    let pz = (e.x - e.y) * 0.5;
    return normalize(vec3<f32>(px, max(1.0 - abs(px) - abs(pz), 0.0), pz));
}

fn frame_right(d: vec3<f32>) -> vec3<f32> {
    if (abs(d.y) < 0.999) {
        return normalize(cross(vec3<f32>(0.0, 1.0, 0.0), d));
    }
    return vec3<f32>(1.0, 0.0, 0.0);
}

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
    out.flags = clusters[b + 2u] >> 24u;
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
    var pos = mesh.pos_origin.xyz + q * mesh.pos_step.xyz;
    out.normal = oct_decode((w1 >> 16u) & 0xffu, w1 >> 24u);
    out.uv = mesh.uv_origin_step.xy + vec2<f32>(f32(w2 & 0xffffu), f32(w2 >> 16u)) * mesh.uv_origin_step.zw;
    out.frame = vec2<u32>(0u, 0u);
    if ((out.flags & 2u) != 0u) {
        // Billboard: corner = round(uv) * 2 - 1, facing the eye; frame nearest to centre → eye.
        let c = mesh.imp_sphere.xyz;
        let d = normalize(mesh.eye.xyz - c);
        let right = frame_right(d);
        let up = cross(d, right);
        let corner = round(out.uv) * 2.0 - 1.0;
        pos = c + (corner.x * right + corner.y * up) * mesh.imp_sphere.w * 1.02;
        let n = mesh.imp_grid.x - 1.0;
        let e = clamp(round((hemi_oct_encode(d) + 1.0) * 0.5 * n), vec2<f32>(0.0), vec2<f32>(n));
        out.frame = vec2<u32>(e);
        out.normal = d;
    }
    out.world = pos;
    out.clip = mesh.clip_from_mesh * vec4<f32>(pos, 1.0);
    return out;
}

fn hash_color(c: u32) -> vec3<f32> {
    var h = c * 747796405u + 2891336453u;
    h = ((h >> ((h >> 28u) + 4u)) ^ h) * 277803737u;
    h = (h >> 22u) ^ h;
    return vec3<f32>(f32(h & 0xffu), f32((h >> 8u) & 0xffu), f32((h >> 16u) & 0xffu)) / 255.0;
}

// Uniform hash of a pixel → [0, 1).
fn pixel_hash(p: vec2<f32>) -> f32 {
    var h = u32(p.x) * 1597334677u ^ u32(p.y) * 3812015801u;
    h = (h ^ (h >> 16u)) * 2246822519u;
    h = (h ^ (h >> 13u)) * 3266489917u;
    h = h ^ (h >> 16u);
    return f32(h >> 8u) / 16777216.0;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let light = normalize(vec3<f32>(0.4, 0.8, 0.45));
    // Impostor frame lookup, computed and sampled unconditionally (uniform control flow for implicit
    // derivatives); used by impostor clusters only.
    let c = mesh.imp_sphere.xyz;
    let fd = hemi_oct_decode(vec2<f32>(in.frame) / max(mesh.imp_grid.x - 1.0, 1.0) * 2.0 - 1.0);
    let fr = frame_right(fd);
    let fu = cross(fd, fr);
    let ray = normalize(in.world - mesh.eye.xyz);
    let t = dot(c - mesh.eye.xyz, fd) / min(dot(ray, fd), -1e-6);
    let hit = mesh.eye.xyz + ray * t - c;
    let local = vec2<f32>(dot(hit, fr), dot(hit, fu)) / mesh.imp_sphere.w; // [-1, 1]² inside the frame
    let in_frame = all(abs(local) <= vec2<f32>(1.0));
    let texel = (vec2<f32>(in.frame) + clamp(vec2<f32>(local.x, -local.y) * 0.5 + 0.5, vec2<f32>(0.0), vec2<f32>(1.0))) * mesh.imp_grid.y;
    let auv = texel / mesh.imp_grid.z;
    let albedo = textureSample(atlas_albedo, atlas_sampler, auv);
    let baked = textureSample(atlas_normal, atlas_sampler, auv).xyz * 2.0 - 1.0;
    var n = normalize(in.normal);
    if ((in.flags & 2u) != 0u) {
        if (!in_frame || albedo.a <= pixel_hash(in.clip.xy)) {
            discard;
        }
        n = normalize(baked);
    }
    let ndl = max(dot(n, light), 0.0);
    let base = mix(vec3<f32>(0.7, 0.7, 0.7), hash_color(in.cluster), 0.5 * mesh.pos_origin.w);
    return vec4<f32>(base * (0.2 + 0.8 * ndl), 1.0);
}
