// we-clusters-bevy: raster of the selected clusters (common.wgsl is prepended; the Rust side replaces
// `const TRIPLANAR: bool = false;` per pipeline variant).
// Entry points:
//   vs_indexed  — drawIndexedIndirect: vertex_index = slot << 8 | local (written by expand.wgsl), so the
//                 GPU vertex cache reuses each stored vertex inside a cluster;
//   vs_legacy   — drawIndirect(vertex_count = 3 * max_cluster_triangles, instances = slots): one
//                 instance per cluster, vertices past its triangle count collapse to a degenerate triangle;
//   vs_impostor — drawIndirect(48 | 6, impostors): the card of a far model (decision 0039) or the billboard
//                 of a .wecl v2 impostor root;
//   fs_main                      — PBR into Bevy's view target (linear radiance; tonemapped here for LDR views);
//   fs_shadow_masked             — alpha test only: depth pre-pass of alpha-masked batches in main views
//                                  (their colour pass is fs_main with depth Equal, so no `discard` in a
//                                  shading pipeline: tile GPUs keep early depth) and their shadow casting.
//                                  Opaque shadow pipelines have no fragment stage;
//   fs_impostor / fs_impostor_shadow — hashed alpha-tested billboards.
// Shading = Bevy 0.20 StandardMaterial (pbr_lighting.wesl / pbr_functions.wesl / pbr_ambient.wesl):
// Burley diffuse, GGX + height-correlated Smith + Schlick specular with the multiscatter term, ambient via
// EnvBRDFApprox, first directional light with Bevy's cascaded shadow map (hardware 2x2 or Castaño 13-tap
// Gaussian like `ShadowFilteringMethod`), up to 8 point/spot lights (Bevy units, falloff and spot cone)
// with spot shadow maps and point-light cube shadow maps (Bevy's cube array read as a 2D array: 6 layers
// per light; hardware 2x2 or Bevy's 8-tap Gaussian), emissive, DistanceFog. Material = glTF metallic-roughness: factor × texture ×
// vertex colour × instance tint; normal map in tangent space with a derivative (cotangent) frame, or
// triplanar (world-space, whiteout blend) for batches without good UVs (rocks).
// Bind groups: 0 cluster data (+ material slots), 1 lights + shadow map, 2 material textures, 3 impostor atlas.
// WebKit rules: textures/samplers are only ever named inside texture* calls (no `let` of a handle,
// WE-0002); every implicit-derivative sample happens before any branch that depends on per-pixel data
// (WE-0003): the only `if` around samples tests a module constant.

const TRIPLANAR: bool = false;

struct Cascade {
    clip_from_world: mat4x4<f32>,
    params: vec4<f32>,         // far_bound (view depth), texel_size, array layer, _
}

struct PointLight {
    pos: vec4<f32>,            // xyz, w = 1 / range^2
    color: vec4<f32>,          // rgb * intensity (lm/sr) * exposure, w = 1 for spot lights
    dir: vec4<f32>,            // spot forward xyz, w = shadow layer (< 0: no shadow; point: first of 6 cube faces)
    spot: vec4<f32>,           // spot scale (point: shadow near z), spot offset, depth bias, normal bias
    shadow_from_world: mat4x4<f32>,
}

struct Lights {
    dir_shadow: vec4<f32>,     // cascade count, depth bias, normal bias, filter (0 hardware 2x2, 1 Gaussian)
    counts: vec4<u32>,         // x: point/spot lights
    cascades: array<Cascade, 4>,
    points: array<PointLight, 8>,
    // Baked indirect light (baked.rs, decision 0037).
    gi_min: vec4<f32>,         // grid box min, w = strength × exposure (0: none, flat ambient)
    gi_size: vec4<f32>,        // grid box size, w = last mip of the cubemap
    gi_dims: vec4<f32>,        // probes per axis
    gi_eye: vec4<f32>,         // where the cubemap was taken, w = reflection strength / mean irradiance there
}

struct VsOut {
    // invariant: masked batches draw the same triangles twice (alpha-tested depth pre-pass, then shading
    // with depth Equal) and the two pipelines must produce bit-identical depth.
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,                       // vertex colour × instance tint
    @location(4) @interpolate(flat) mat: vec2<u32>,      // material slot record, layer | flags << 8
}

struct ImpOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) local: vec2<f32>,                      // on the frame plane, in units of the sphere radius
    @location(1) @interpolate(flat) viewer: vec4<f32>,  // mesh space: eye point (w = 1) or direction to viewer (w = 0)
    @location(2) @interpolate(flat) frame: vec2<u32>,
    @location(3) @interpolate(flat) color: vec4<f32>,
    @location(4) @interpolate(flat) m0: vec3<f32>,      // world_from_mesh columns (normals: uniform scale)
    @location(5) @interpolate(flat) m1: vec3<f32>,
    @location(6) @interpolate(flat) m2: vec3<f32>,
    @location(7) @interpolate(flat) m3: vec3<f32>,
    @location(8) @interpolate(flat) mat: vec2<u32>,
}


@group(0) @binding(0) var<storage, read> clusters: array<u32>;
@group(0) @binding(1) var<storage, read> instances: array<Instance>;
@group(0) @binding(2) var<uniform> view: View;
@group(0) @binding(3) var<uniform> batch: Batch;
@group(0) @binding(4) var<storage, read> visible: array<u32>;
@group(0) @binding(5) var<storage, read> vertices: array<u32>;
@group(0) @binding(6) var<storage, read> indices: array<u32>;
@group(0) @binding(7) var<storage, read> impostors: array<u32>;
@group(0) @binding(8) var<storage, read> materials: array<MaterialSlot>;

@group(1) @binding(0) var<uniform> lights: Lights;
@group(1) @binding(1) var shadow_map: texture_depth_2d_array;
@group(1) @binding(2) var shadow_sampler: sampler_comparison;
@group(1) @binding(3) var tonemap_lut: texture_3d<f32>;
@group(1) @binding(4) var tonemap_sampler: sampler;
// Bevy's point-light shadow cubes as a 2D array (no cube-array capability needed): layer = light × 6 + face.
@group(1) @binding(5) var point_shadow_map: texture_depth_2d_array;
@group(1) @binding(6) var gi_grid: texture_3d<f32>;      // axis blocks +x -x +y -y +z -z along z, irradiance / PI
@group(1) @binding(7) var gi_cube: texture_cube<f32>;
@group(1) @binding(8) var gi_sampler: sampler;

// Material textures of the batch: 2D arrays, layer = material slot (a 1-layer texture serves every slot).
@group(2) @binding(0) var base_tex: texture_2d_array<f32>;
@group(2) @binding(1) var normal_tex: texture_2d_array<f32>;
@group(2) @binding(2) var orm_tex: texture_2d_array<f32>;
@group(2) @binding(3) var emissive_tex: texture_2d_array<f32>;
@group(2) @binding(4) var mat_sampler: sampler;

@group(3) @binding(0) var atlas_albedo: texture_2d<f32>;
@group(3) @binding(1) var atlas_normal: texture_2d<f32>;
@group(3) @binding(2) var atlas_sampler: sampler;

fn to_clip(world: vec4<f32>) -> vec4<f32> {
    var c = view.clip_from_world * world;
    if (view.flags.w == 1u) {
        // Directional shadow cascades: casters between the light and the cascade's near plane must still
        // write depth (no depth-clip-control in core WebGPU) -> clamp to the near plane (reverse-Z: z <= w).
        c.z = min(c.z, c.w);
    }
    return c;
}

fn srgb_to_linear(c: f32) -> f32 {
    return select(pow((c + 0.055) / 1.055, 2.4), c / 12.92, c <= 0.04045);
}

// Material slot record index and texture layer of an instance's slot; flags (receives shadows) in bits 8+.
fn material_of(inst: Instance, slot: u32) -> vec2<u32> {
    let count = max(bitcast<u32>(inst.misc.z), 1u);
    return vec2<u32>(bitcast<u32>(inst.misc.y) + min(slot, count - 1u), slot | ((bitcast<u32>(inst.misc.w) & 0xffu) << 8u));
}

// Texture layer of a slot, clamped to each array's layer count (a 1-layer texture serves every slot).
fn layer_in(n: u32, slot: u32) -> i32 {
    return i32(min(slot, max(n, 1u) - 1u));
}

fn cluster_vertex(ci: u32, ii: u32, local: u32) -> VsOut {
    var out: VsOut;
    let vi = clusters[ci * CLUSTER_WORDS + 1u] + local;
    let v = vi * 3u;
    let w0 = vertices[v];
    let w1 = vertices[v + 1u];
    let w2 = vertices[v + 2u];
    let q = vec3<f32>(f32(w0 & 0xffffu), f32(w0 >> 16u), f32(w1 & 0xffffu));
    let pos = batch.pos_origin.xyz + q * batch.pos_step.xyz;
    let inst = instances[ii];
    let m = inst.world_from_mesh;
    let world = m * vec4<f32>(pos, 1.0);
    out.clip = to_clip(world);
    out.world_pos = world.xyz;
    // Normal: exact for uniform scale (the demo case); non-uniform scale TODO (needs the inverse transpose).
    out.normal = (m * vec4<f32>(oct_decode((w1 >> 16u) & 0xffu, w1 >> 24u), 0.0)).xyz;
    var vcol = vec4<f32>(1.0);
    // Material slot: per cluster (bits 2..7 of the flags byte; 0 in v1/v2 files) or per vertex (attributes).
    var slot = (clusters[ci * CLUSTER_WORDS + 2u] >> 26u) & 63u;
    if (batch.attr.x != 0xffffffffu) {
        let a = vertices[batch.attr.x + vi];
        vcol = vec4<f32>(srgb_to_linear(f32(a & 0xffu) / 255.0), srgb_to_linear(f32((a >> 8u) & 0xffu) / 255.0),
                         srgb_to_linear(f32((a >> 16u) & 0xffu) / 255.0), 1.0);
        slot = a >> 24u;
    }
    out.mat = material_of(inst, slot);
    let uv = batch.uv.xy + vec2<f32>(f32(w2 & 0xffffu), f32(w2 >> 16u)) * batch.uv.zw;
    out.uv = uv * materials[out.mat.x].misc.y;
    out.color = vcol * inst.color;
    if (view.flags.y != 0u) {
        out.color = vec4<f32>(hash_color(ci * 9781u + ii), 1.0);
    }
    return out;
}

@vertex
fn vs_indexed(@builtin(vertex_index) vi: u32) -> VsOut {
    let slot = vi >> 8u;
    return cluster_vertex(visible[slot * 3u], visible[slot * 3u + 1u], vi & 0xffu);
}

@vertex
fn vs_legacy(@builtin(vertex_index) vi: u32, @builtin(instance_index) slot: u32) -> VsOut {
    let ci = visible[slot * 3u];
    let b = ci * CLUSTER_WORDS;
    if (vi >= (clusters[b + 2u] & 0xffu) * 3u) {
        var out: VsOut;
        out.clip = vec4<f32>(0.0, 0.0, 0.0, 0.0); // identical corners -> degenerate, culled
        out.world_pos = vec3<f32>(0.0);
        out.normal = vec3<f32>(0.0, 1.0, 0.0);
        out.uv = vec2<f32>(0.0);
        out.color = vec4<f32>(0.0);
        out.mat = vec2<u32>(0u);
        return out;
    }
    let byte = clusters[b] + vi;
    let local = (indices[byte >> 2u] >> ((byte & 3u) * 8u)) & 0xffu;
    return cluster_vertex(ci, visible[slot * 3u + 1u], local);
}

// ---------------------------------------------------------------- shadows

fn shadow_tap(uv: vec2<f32>, layer: i32, depth: f32) -> f32 {
    return textureSampleCompareLevel(shadow_map, shadow_sampler, uv, layer, depth);
}

// Bevy's sample_shadow_map_castano_thirteen (9 bilinear compare taps = 13-tap Gaussian) or one 2x2 tap.
fn shadow_filtered(uv: vec2<f32>, layer: i32, depth: f32) -> f32 {
    if (lights.dir_shadow.w < 0.5) {
        return shadow_tap(uv, layer, depth);
    }
    let size = vec2<f32>(textureDimensions(shadow_map));
    let inv = 1.0 / size;
    let p = uv * size;
    var base = floor(p + 0.5);
    let s = p.x + 0.5 - base.x;
    let t = p.y + 0.5 - base.y;
    base = (base - 0.5) * inv;
    let uw = vec3<f32>(4.0 - 3.0 * s, 7.0, 1.0 + 3.0 * s);
    let u = vec3<f32>((3.0 - 2.0 * s) / uw.x - 2.0, (3.0 + s) / uw.y, s / uw.z + 2.0);
    let vw = vec3<f32>(4.0 - 3.0 * t, 7.0, 1.0 + 3.0 * t);
    let v = vec3<f32>((3.0 - 2.0 * t) / vw.x - 2.0, (3.0 + t) / vw.y, t / vw.z + 2.0);
    // Unrolled (WebKit's MSL output is much slower with dynamically indexed vectors in loops).
    var sum = uw.x * vw.x * shadow_tap(base + vec2<f32>(u.x, v.x) * inv, layer, depth);
    sum += uw.y * vw.x * shadow_tap(base + vec2<f32>(u.y, v.x) * inv, layer, depth);
    sum += uw.z * vw.x * shadow_tap(base + vec2<f32>(u.z, v.x) * inv, layer, depth);
    sum += uw.x * vw.y * shadow_tap(base + vec2<f32>(u.x, v.y) * inv, layer, depth);
    sum += uw.y * vw.y * shadow_tap(base + vec2<f32>(u.y, v.y) * inv, layer, depth);
    sum += uw.z * vw.y * shadow_tap(base + vec2<f32>(u.z, v.y) * inv, layer, depth);
    sum += uw.x * vw.z * shadow_tap(base + vec2<f32>(u.x, v.z) * inv, layer, depth);
    sum += uw.y * vw.z * shadow_tap(base + vec2<f32>(u.y, v.z) * inv, layer, depth);
    sum += uw.z * vw.z * shadow_tap(base + vec2<f32>(u.z, v.z) * inv, layer, depth);
    return sum * (1.0 / 144.0);
}

fn directional_shadow(pos: vec3<f32>, n: vec3<f32>) -> f32 {
    let count = u32(lights.dir_shadow.x);
    let depth = dot(pos - view.eye.xyz, view.forward.xyz);
    var ci = count;
    for (var i = 0u; i < count; i = i + 1u) {
        if (depth < lights.cascades[i].params.x) {
            ci = i;
            break;
        }
    }
    if (ci >= count) {
        return 1.0;
    }
    let cascade = lights.cascades[ci];
    let p = pos + n * (lights.dir_shadow.z * cascade.params.y) + view.light_dir.xyz * lights.dir_shadow.y;
    let clip = cascade.clip_from_world * vec4<f32>(p, 1.0);
    let ndc = clip.xyz / clip.w;
    if (any(ndc.xy < vec2<f32>(-1.0)) || any(ndc.xy > vec2<f32>(1.0)) || ndc.z < 0.0 || ndc.z > 1.0) {
        return 1.0;
    }
    let uv = ndc.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    return shadow_filtered(uv, i32(cascade.params.z), ndc.z);
}

fn spot_shadow(i: u32, pos: vec3<f32>, n: vec3<f32>) -> f32 {
    let l = lights.points[i];
    let to_light = l.pos.xyz - pos;
    let dist = dot(-l.dir.xyz, to_light); // distance along the spot axis (Bevy: fwd · surface_to_light)
    let p = pos + normalize(to_light) * l.spot.z + n * (l.spot.w * dist);
    let clip = l.shadow_from_world * vec4<f32>(p, 1.0);
    if (clip.w <= 0.0) {
        return 1.0;
    }
    let ndc = clip.xyz / clip.w;
    if (any(abs(ndc.xy) > vec2<f32>(1.0))) {
        return 1.0;
    }
    let uv = ndc.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    return shadow_filtered(uv, i32(l.dir.w), ndc.z);
}

// Point lights (Bevy `fetch_point_shadow`): six 90° faces with Bevy's `CUBE_MAP_FACES` orientation
// (+X, -X, +Y, -Y, -Z, +Z targets), reverse-Z infinite projection: depth = near / major axis.
// Face (z) and uv (xy) of a light-to-fragment vector, as the face views of `create_point_shadow_maps`
// project it (`cube_face_uv` in render.rs mirrors this and is tested against Bevy's face matrices).
fn cube_face_uv(d: vec3<f32>) -> vec3<f32> {
    // branchless (8 taps per lit pixel per light): x major -> faces 0/1, y -> 2/3, z -> 4 (-Z) / 5 (+Z)
    let a = abs(d);
    let is_x = a.x >= a.y && a.x >= a.z;
    let is_y = !is_x && a.y >= a.z;
    let m = select(select(a.z, a.y, is_y), a.x, is_x);
    let face = select(select(select(4.0, 5.0, d.z > 0.0), select(3.0, 2.0, d.y > 0.0), is_y), select(1.0, 0.0, d.x > 0.0), is_x);
    let u = select(select(select(d.x, -d.x, d.z > 0.0), d.x, is_y), select(-d.z, d.z, d.x > 0.0), is_x);
    let v = select(d.y, select(-d.z, d.z, d.y > 0.0), is_y);
    return vec3<f32>(vec2<f32>(u, v) / max(m, 1e-8) * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5), face);
}

fn point_tap(d: vec3<f32>, base: i32, depth: f32) -> f32 {
    let f = cube_face_uv(d);
    return textureSampleCompareLevel(point_shadow_map, shadow_sampler, f.xy, base + i32(f.z), depth);
}

// Bevy's 3D Gaussian over the D3D 8x MSAA pattern (`sample_shadow_cubemap_gaussian`): each tap picks its own face.
const POINT_SHADOW_SCALE: f32 = 0.003;

fn point_shadow(i: u32, pos: vec3<f32>, n: vec3<f32>) -> f32 {
    let l = lights.points[i];
    let to_light = l.pos.xyz - pos;
    let ta = abs(to_light);
    let dist = max(ta.x, max(ta.y, ta.z));
    // normal bias: texel size at 1 m (scaled on the CPU like Bevy) × distance; depth bias towards the light
    let d = pos + n * (l.spot.w * dist) + normalize(to_light) * l.spot.z - l.pos.xyz;
    let da = abs(d);
    let depth = l.spot.x / max(max(da.x, max(da.y, da.z)), 1e-6);
    let base = i32(l.dir.w);
    if (lights.dir_shadow.w < 0.5) {
        return point_tap(d, base, depth);
    }
    // orthonormal basis around the light direction (bevy_render maths `orthonormalize`)
    let z = normalize(d);
    let sgn = select(-1.0, 1.0, z.z >= 0.0);
    let a = -1.0 / (sgn + z.z);
    let b = z.x * z.y * a;
    let s = POINT_SHADOW_SCALE * dist;
    let bx = vec3<f32>(1.0 + sgn * z.x * z.x * a, sgn * b, -sgn * z.x) * s;
    let by = vec3<f32>(b, sgn + z.y * z.y * a, -z.y) * s;
    var sum = 0.157112 * point_tap(d + 0.125 * bx - 0.375 * by, base, depth);
    sum += 0.157112 * point_tap(d - 0.125 * bx + 0.375 * by, base, depth);
    sum += 0.138651 * point_tap(d + 0.625 * bx + 0.125 * by, base, depth);
    sum += 0.130251 * point_tap(d - 0.375 * bx - 0.625 * by, base, depth);
    sum += 0.114946 * point_tap(d - 0.625 * bx + 0.625 * by, base, depth);
    sum += 0.114946 * point_tap(d - 0.875 * bx - 0.125 * by, base, depth);
    sum += 0.107982 * point_tap(d + 0.375 * bx + 0.875 * by, base, depth);
    sum += 0.079001 * point_tap(d + 0.875 * bx - 0.875 * by, base, depth);
    return sum;
}

// ---------------------------------------------------------------- Bevy PBR (pbr_lighting.wesl)

fn getRangeFalloff(d2: f32, inv_range2: f32) -> f32 {
    let f = d2 * inv_range2;
    let s = clamp(1.0 - f * f, 0.0, 1.0);
    return s * s;
}

fn D_GGX(roughness: f32, NdotH: f32) -> f32 {
    let one_minus = 1.0 - NdotH * NdotH;
    let a = NdotH * roughness;
    let k = roughness / (one_minus + a * a);
    return k * k * (1.0 / PI);
}

fn V_SmithGGXCorrelated(roughness: f32, NdotV: f32, NdotL: f32) -> f32 {
    let a2 = roughness * roughness;
    let lv = NdotL * sqrt((NdotV - a2 * NdotV) * NdotV + a2);
    let ll = NdotV * sqrt((NdotL - a2 * NdotL) * NdotL + a2);
    return 0.5 / (lv + ll);
}

fn F_Schlick_vec(f0: vec3<f32>, f90: f32, VdotH: f32) -> vec3<f32> {
    return f0 + (f90 - f0) * pow(1.0 - VdotH, 5.0);
}

fn F_Schlick(f0: f32, f90: f32, VdotH: f32) -> f32 {
    return f0 + (f90 - f0) * pow(1.0 - VdotH, 5.0);
}

fn F_AB(perceptual_roughness: f32, NdotV: f32) -> vec2<f32> {
    let c0 = vec4<f32>(-1.0, -0.0275, -0.572, 0.022);
    let c1 = vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let r = perceptual_roughness * c0 + c1;
    let a004 = min(r.x * r.x, exp2(-9.28 * NdotV)) * r.x + r.y;
    return max(vec2<f32>(-1.04, 1.04) * a004 + r.zw, vec2<f32>(0.00005));
}

fn EnvBRDFApprox(F0: vec3<f32>, F_ab: vec2<f32>) -> vec3<f32> {
    return F0 * F_ab.x + F_ab.y;
}

struct Surface {
    P: vec3<f32>,
    N: vec3<f32>,              // shading normal (normal-mapped), world
    Ng: vec3<f32>,             // geometric normal, world (shadow normal bias)
    V: vec3<f32>,
    NdotV: f32,
    diffuse: vec3<f32>,        // base * (1 - metallic)
    F0: vec3<f32>,
    F_ab: vec2<f32>,
    perceptual_roughness: f32,
    roughness: f32,
    occlusion: f32,
    emissive: vec3<f32>,
    alpha: f32,
    receives_shadows: bool,
}

// The fragment's surface lives in private memory: passing the ~120-byte struct by value per light made
// WebKit's generated Metal copy it in every call (Safari GPU time ×2).
var<private> S: Surface;

// Burley diffuse + GGX specular of one light, times NdotL (Bevy `directional_light` / `point_light`
// with light radius 0).
fn brdf(L: vec3<f32>) -> vec3<f32> {
    let H = normalize(L + S.V);
    let NdotL = clamp(dot(S.N, L), 0.0, 1.0);
    let NdotH = clamp(dot(S.N, H), 0.0, 1.0);
    let LdotH = clamp(dot(L, H), 0.0, 1.0);
    let f90 = 0.5 + 2.0 * S.roughness * LdotH * LdotH;
    let fd = F_Schlick(1.0, f90, NdotL) * F_Schlick(1.0, f90, S.NdotV) * (1.0 / PI);
    let D = D_GGX(S.roughness, NdotH);
    let Vis = V_SmithGGXCorrelated(S.roughness, S.NdotV, NdotL);
    let F = F_Schlick_vec(S.F0, clamp(dot(S.F0, vec3<f32>(50.0 * 0.33)), 0.0, 1.0), LdotH);
    var Fr = (D * Vis) * F;
    Fr = Fr * (1.0 + S.F0 * (1.0 / (S.F_ab.x + S.F_ab.y) - 1.0));
    return (S.diffuse * fd + Fr) * NdotL;
}

fn apply_fog(c: vec3<f32>, P: vec3<f32>) -> vec3<f32> {
    if (view.fog_color.a <= 0.0) {
        return c;
    }
    let d = distance(P, view.eye.xyz);
    let mode = view.fog_params.x;
    var keep = 1.0;
    if (mode < 1.5) {
        keep = 1.0 - clamp((d - view.fog_params.y) / max(view.fog_params.z - view.fog_params.y, 1e-4), 0.0, 1.0);
    } else if (mode < 2.5) {
        keep = exp(-d * view.fog_params.y);
    } else {
        let k = d * view.fog_params.y;
        keep = exp(-k * k);
    }
    return mix(view.fog_color.rgb, c, keep);
}

// Baked irradiance / PI at P for a surface facing n (ambient cube, 3 fetches).
fn baked_irradiance(P: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let d = lights.gi_dims.xyz;
    let g = clamp((P - lights.gi_min.xyz) / lights.gi_size.xyz * d, vec3<f32>(0.5), d - 0.5) / d;
    let z = g.z / 6.0;
    let ax = textureSampleLevel(gi_grid, gi_sampler, vec3<f32>(g.xy, z + select(1.0, 0.0, n.x >= 0.0) / 6.0), 0.0).rgb;
    let ay = textureSampleLevel(gi_grid, gi_sampler, vec3<f32>(g.xy, z + select(3.0, 2.0, n.y >= 0.0) / 6.0), 0.0).rgb;
    let az = textureSampleLevel(gi_grid, gi_sampler, vec3<f32>(g.xy, z + select(5.0, 4.0, n.z >= 0.0) / 6.0), 0.0).rgb;
    let n2 = n * n;
    return ax * n2.x + ay * n2.y + az * n2.z;
}

// Diffuse and specular indirect light of S from the bake. The probe is read half a cell off the surface, where it
// is less likely to sit inside the wall. The cubemap is seen from one point: its brightness follows the local
// irradiance, so that the floor under a table does not mirror the lamps above it.
fn baked_light() -> vec3<f32> {
    let half_cell = 0.5 * lights.gi_size.xyz / lights.gi_dims.xyz;
    let e = baked_irradiance(S.P + S.Ng * half_cell, S.N);
    let r = reflect(-S.V, S.N);
    // parallax correction against the box
    let inv = 1.0 / (r + select(vec3<f32>(-1e-5), vec3<f32>(1e-5), r >= vec3<f32>(0.0)));
    let t = max((lights.gi_min.xyz - S.P) * inv, (lights.gi_min.xyz + lights.gi_size.xyz - S.P) * inv);
    let hit = S.P + r * max(min(t.x, min(t.y, t.z)), 0.0);
    let seen = textureSampleLevel(gi_cube, gi_sampler, hit - lights.gi_eye.xyz, S.perceptual_roughness * lights.gi_size.w).rgb;
    let local = min(dot(e, vec3<f32>(0.2126, 0.7152, 0.0722)) * lights.gi_eye.w, 2.0);
    return (S.diffuse * e + EnvBRDFApprox(S.F0, S.F_ab) * seen * local) * lights.gi_min.w;
}

fn shade() -> vec3<f32> {
    if ((view.post.z & 16u) != 0u) {
        // A/B: Lambert from the directional light + ambient only.
        return S.diffuse * (max(dot(S.N, view.light_dir.xyz), 0.0) * view.light_color.rgb / PI + view.ambient.rgb);
    }
    var direct = vec3<f32>(0.0);
    let L = view.light_dir.xyz;
    if (dot(S.N, L) > 0.0 && any(view.light_color.rgb > vec3<f32>(0.0))) {
        var vis = 1.0;
        if (lights.dir_shadow.x > 0.0 && S.receives_shadows) {
            vis = directional_shadow(S.P, S.Ng);
        }
        direct = direct + brdf(L) * view.light_color.rgb * vis;
    }
    for (var i = 0u; i < lights.counts.x; i = i + 1u) {
        let l = lights.points[i];
        let to_light = l.pos.xyz - S.P;
        let d2 = max(dot(to_light, to_light), 1e-8);
        let ld = to_light * inverseSqrt(d2);
        var atten = getRangeFalloff(d2, l.pos.w) / max(d2, 1e-4);
        if (l.color.w > 0.5) {
            let c = clamp(dot(-ld, l.dir.xyz) * l.spot.x + l.spot.y, 0.0, 1.0);
            atten = atten * c * c;
        }
        if (atten <= 0.0 || dot(S.N, ld) <= 0.0) {
            continue;
        }
        var vis = 1.0;
        if (l.dir.w >= 0.0 && S.receives_shadows) {
            if (l.color.w > 0.5) {
                vis = spot_shadow(i, S.P, S.Ng);
            } else {
                vis = point_shadow(i, S.P, S.Ng);
            }
        }
        direct = direct + brdf(ld) * l.color.rgb * (atten * vis);
    }
    // pbr_ambient.wesl: diffuse + specular ambient (EnvBRDFApprox) × GlobalAmbientLight × occlusion.
    var indirect = vec3<f32>(0.0);
    if (lights.gi_min.w > 0.0) {
        indirect = baked_light();
    } else {
        let diffuse_ambient = EnvBRDFApprox(S.diffuse, F_AB(1.0, S.NdotV));
        let specular_ambient = EnvBRDFApprox(S.F0, S.F_ab) * clamp(dot(S.F0, vec3<f32>(50.0 * 0.33)), 0.0, 1.0);
        indirect = (diffuse_ambient + specular_ambient) * view.ambient.rgb;
    }
    let c = direct + indirect * S.occlusion + S.emissive;
    return apply_fog(c, S.P);
}

// Fills the view/BRDF-dependent part of a surface from its material inputs.
fn finish_surface(color: vec3<f32>, metallic_in: f32, perceptual_roughness: f32, reflectance: f32) {
    let metallic = clamp(metallic_in, 0.0, 1.0);
    S.V = normalize(view.eye.xyz - S.P);
    S.perceptual_roughness = clamp(perceptual_roughness, 0.089, 1.0);
    S.roughness = S.perceptual_roughness * S.perceptual_roughness;
    S.NdotV = max(dot(S.N, S.V), 0.0001);
    S.diffuse = color * (1.0 - metallic);
    S.F0 = mix(vec3<f32>(0.16 * reflectance * reflectance), color, metallic);
    S.F_ab = F_AB(S.perceptual_roughness, S.NdotV);
}

// ---------------------------------------------------------------- tonemapping (LDR views)
// Bevy tonemaps in the mesh shader when the camera is not HDR (TONEMAP_IN_SHADER); clusters draw into
// the same target, so they do the same (bevy_core_pipeline tonemapping.wesl). AgX / Blender filmic /
// SBDT fall back to TonyMcMapface (the default); colour grading is assumed neutral.

fn tonemap_luminance(v: vec3<f32>) -> f32 {
    return dot(v, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn aces_fitted(color: vec3<f32>) -> vec3<f32> {
    let rgb_to_rrt = mat3x3<f32>(vec3<f32>(0.59719, 0.35458, 0.04823), vec3<f32>(0.07600, 0.90834, 0.01566), vec3<f32>(0.02840, 0.13383, 0.83777));
    let odt_to_rgb = mat3x3<f32>(vec3<f32>(1.60475, -0.53108, -0.07367), vec3<f32>(-0.10208, 1.10813, -0.00605), vec3<f32>(-0.00327, -0.07276, 1.07602));
    let v = color * rgb_to_rrt;
    let a = v * (v + 0.0245786) - 0.000090537;
    let b = v * (0.983729 * v + 0.4329510) + 0.238081;
    return clamp((a / b) * odt_to_rgb, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn post(c_in: vec3<f32>, frag: vec2<f32>) -> vec3<f32> {
    let method = view.post.x;
    if (method == 0u) {
        return c_in;
    }
    var c = max(c_in, vec3<f32>(0.0));
    if (method == 1u) {
        let uv = (c / (c + 1.0)) * (47.0 / 48.0) + 0.5 / 48.0;
        c = textureSampleLevel(tonemap_lut, tonemap_sampler, clamp(uv, vec3<f32>(0.0), vec3<f32>(1.0)), 0.0).rgb;
    } else if (method == 2u) {
        c = c / (1.0 + c);
    } else if (method == 3u) {
        let l = tonemap_luminance(c);
        c = c * ((l / (1.0 + l)) / max(l, 1e-6));
    } else {
        c = aces_fitted(c);
    }
    if (view.post.y != 0u) {
        var d = fract(vec3<f32>(dot(vec2<f32>(171.0, 231.0), frag)) / vec3<f32>(103.0, 71.0, 97.0));
        c = pow(pow(c, vec3<f32>(1.0 / 2.2)) + (d - 0.5) / 255.0, vec3<f32>(2.2));
    }
    return c;
}

// ---------------------------------------------------------------- material

// Tangent-space normal from a glTF normal map texel (+Y up in the image), scaled.
fn unpack_normal(t: vec4<f32>, scale: f32) -> vec3<f32> {
    let xy = (t.xy * 2.0 - 1.0) * scale;
    return vec3<f32>(xy, sqrt(max(1.0 - dot(xy, xy), 0.0)));
}

// Everything that needs implicit derivatives runs here, unconditionally (the `if` tests a constant),
// at the top of the fragment entry points.
fn surface(in: VsOut, front: bool) {
    let m = materials[in.mat.x];
    let slot = in.mat.y & 0xffu;
    let lb = layer_in(textureNumLayers(base_tex), slot);
    let ln = layer_in(textureNumLayers(normal_tex), slot);
    let lo = layer_in(textureNumLayers(orm_tex), slot);
    let le = layer_in(textureNumLayers(emissive_tex), slot);
    // camera MipBias (temporal upscaling renders below the output resolution: sharper mips, TAA resolves)
    let mb = bitcast<f32>(view.post.w);
    var Ng = normalize(in.normal);
    if (!front) {
        Ng = -Ng; // double-sided batches (leaf cards); single-sided ones are back-face culled anyway
    }
    var base: vec4<f32>;
    var orm: vec4<f32>;
    var emissive_t: vec4<f32>;
    var N: vec3<f32>;
    if (TRIPLANAR) {
        // World-space triplanar, whiteout-blended normals (Golus); uv scale = tiles per metre.
        let p = in.world_pos * m.misc.y;
        var w = pow(abs(Ng), vec3<f32>(4.0));
        w = w / (w.x + w.y + w.z);
        let bx = textureSampleBias(base_tex, mat_sampler, p.zy, lb, mb);
        let by = textureSampleBias(base_tex, mat_sampler, p.xz, lb, mb);
        let bz = textureSampleBias(base_tex, mat_sampler, p.xy, lb, mb);
        let nx = textureSampleBias(normal_tex, mat_sampler, p.zy, ln, mb);
        let ny = textureSampleBias(normal_tex, mat_sampler, p.xz, ln, mb);
        let nz = textureSampleBias(normal_tex, mat_sampler, p.xy, ln, mb);
        let ox = textureSampleBias(orm_tex, mat_sampler, p.zy, lo, mb);
        let oy = textureSampleBias(orm_tex, mat_sampler, p.xz, lo, mb);
        let oz = textureSampleBias(orm_tex, mat_sampler, p.xy, lo, mb);
        base = bx * w.x + by * w.y + bz * w.z;
        orm = ox * w.x + oy * w.y + oz * w.z;
        emissive_t = vec4<f32>(1.0);
        // glTF +Y is "up" in the image = -v: flip y so each projection's frame is (+u, +v).
        var tx = unpack_normal(nx, m.pbr.w);
        var ty = unpack_normal(ny, m.pbr.w);
        var tz = unpack_normal(nz, m.pbr.w);
        tx.y = -tx.y;
        ty.y = -ty.y;
        tz.y = -tz.y;
        // Whiteout: tangent xy + the surface normal's projection; z scaled by the normal component.
        let a = vec3<f32>(tx.xy + Ng.zy, abs(tx.z) * Ng.x);
        let b = vec3<f32>(ty.xy + Ng.xz, abs(ty.z) * Ng.y);
        let c = vec3<f32>(tz.xy + Ng.xy, abs(tz.z) * Ng.z);
        N = normalize(a.zyx * w.x + b.xzy * w.y + c.xyz * w.z);
    } else {
        let dp_dx = dpdx(in.world_pos);
        let dp_dy = dpdy(in.world_pos);
        let duv_dx = dpdx(in.uv);
        let duv_dy = dpdy(in.uv);
        base = textureSampleBias(base_tex, mat_sampler, in.uv, lb, mb);
        let nt = textureSampleBias(normal_tex, mat_sampler, in.uv, ln, mb);
        orm = textureSampleBias(orm_tex, mat_sampler, in.uv, lo, mb);
        emissive_t = textureSampleBias(emissive_tex, mat_sampler, in.uv, le, mb);
        // Cotangent frame from screen-space derivatives (Schüler 2013): no stored tangents.
        let dp2perp = cross(dp_dy, Ng);
        let dp1perp = cross(Ng, dp_dx);
        let T = dp2perp * duv_dx.x + dp1perp * duv_dy.x;
        let B = dp2perp * duv_dx.y + dp1perp * duv_dy.y;
        let tn = unpack_normal(nt, m.pbr.w);
        let len2 = max(dot(T, T), dot(B, B));
        N = Ng;
        if (len2 > 1e-24) {
            let inv = inverseSqrt(len2);
            // B points along +v (down the image); glTF +Y is up the image.
            N = normalize(T * (inv * tn.x) - B * (inv * tn.y) + Ng * tn.z);
        }
    }
    S.P = in.world_pos;
    S.Ng = Ng;
    S.N = N;
    let color = m.base * base * in.color;
    finish_surface(color.rgb, m.pbr.y * orm.b, m.pbr.x * orm.g, m.pbr.z);
    S.occlusion = 1.0 + m.misc.x * (orm.r - 1.0);
    S.emissive = m.emissive.rgb * emissive_t.rgb;
    S.alpha = color.a;
    S.receives_shadows = ((in.mat.y >> 8u) & 1u) != 0u;
}

@fragment
fn fs_main(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    surface(in, front);
    return vec4<f32>(post(shade(), in.clip.xy), 1.0);
}

// Alpha test of masked batches: their depth pre-pass in main views (then shaded by fs_main with depth
// Equal) and their shadow casting. Sharpened alpha (alpha / fwidth, Golus): leaf cards keep their
// coverage at every mip.
@fragment
fn fs_shadow_masked(in: VsOut) {
    let m = materials[in.mat.x];
    var alpha = 1.0;
    if (!TRIPLANAR) {
        alpha = textureSample(base_tex, mat_sampler, in.uv, layer_in(textureNumLayers(base_tex), in.mat.y & 0xffu)).a * m.base.a * in.color.a;
    }
    let fw = max(fwidth(alpha), 0.0001);
    if (m.emissive.a > 0.0 && (alpha - m.emissive.a) / fw + 0.5 < 0.5) {
        discard;
    }
}

// ---------------------------------------------------------------- impostor billboards, model cards

fn frame_dir(frame: vec2<u32>) -> vec3<f32> {
    return hemi_oct_decode(vec2<f32>(frame) / max(batch.imp_grid.x - 1.0, 1.0) * 2.0 - 1.0);
}

// Byte `i` of a frame's outline: top, bottom, left[9], right[9].
fn outline_byte(first: u32, i: u32) -> f32 {
    return f32((vertices[first + (i >> 2u)] >> ((i & 3u) * 8u)) & 0xffu) / 255.0;
}

// The picture lies on the plane of its own frame (not turned to the viewer: at most half a frame step off), so the
// outline fits it exactly. Old impostors draw 6 vertices (a square), model cards 48 (8 strips of the outline).
@vertex
fn vs_impostor(@builtin(vertex_index) vi: u32, @builtin(instance_index) k: u32) -> ImpOut {
    var out: ImpOut;
    let inst = instances[impostors[k]];
    let c = batch.imp_sphere.xyz;
    var d: vec3<f32>;
    if (view.bill.w > 0.5) {
        let e = (inst.mesh_from_world * vec4<f32>(view.bill.xyz, 1.0)).xyz;
        d = normalize(e - c);
        out.viewer = vec4<f32>(e, 1.0);
    } else {
        d = normalize((inst.mesh_from_world * vec4<f32>(view.bill.xyz, 0.0)).xyz);
        out.viewer = vec4<f32>(d, 0.0);
    }
    let g = batch.imp_grid.x - 1.0;
    out.frame = vec2<u32>(clamp(round((hemi_oct_encode(d) + 1.0) * 0.5 * g), vec2<f32>(0.0), vec2<f32>(g)));
    let fd = frame_dir(out.frame);
    let fr = frame_right(fd);
    let fu = cross(fd, fr);
    // Two triangles per strip, corners (left, k) (right, k) (right, k + 1) / (left, k) (right, k + 1) (left, k + 1).
    let corner = vi % 6u;
    let right = corner == 1u || corner == 2u || corner == 4u;
    let low = corner == 2u || corner == 4u || corner == 5u;
    var p = vec2<f32>(select(-1.0, 1.0, right), select(1.0, -1.0, low));
    if (batch.card.y != 0u) {
        let first = batch.card.x + (out.frame.y * u32(batch.imp_grid.x) + out.frame.x) * 5u;
        let line = vi / 6u + select(0u, 1u, low);
        let top = outline_byte(first, 0u);
        let x = outline_byte(first, select(2u, 11u, right) + line);
        let y = top + (outline_byte(first, 1u) - top) * f32(line) / 8.0;
        // room for the parallax shift, which grows with the angle to the frame
        let tilt = 0.5 * length(d - fd * dot(d, fd));
        p = vec2<f32>(x * 2.0 - 1.0 + select(-tilt, tilt, right), 1.0 - 2.0 * y);
        p.y += select(0.0, tilt, line == 0u) - select(0.0, tilt, line == 8u);
    }
    out.local = p;
    let m = inst.world_from_mesh;
    let corner_pos = c + (p.x * fr + p.y * fu) * batch.imp_sphere.w;
    out.clip = to_clip(m * vec4<f32>(corner_pos, 1.0));
    if (batch.card.y != 0u && view.flags.w == 0u) {
        // Depth of an upright plane instead of the leaning picture, so the foot of the model does not sink into the
        // ground. Not a depth per pixel (`frag_depth`): that would shade every hidden card behind the first one.
        let n = normalize(vec3<f32>(d.x, max(d.y - 0.6, 0.0) * 2.5, d.z));
        let eye = out.viewer.xyz;
        let ray = corner_pos - eye;
        let toward = dot(ray, n);
        if (toward < -0.05 * length(ray)) {
            let q = to_clip(m * vec4<f32>(eye + ray * (dot(c + n * batch.card_pbr.w - eye, n) / toward), 1.0));
            out.clip.z = q.z / q.w * out.clip.w;
        }
    }
    out.mat = material_of(inst, batch.attr.y);
    out.mat.y |= max(bitcast<u32>(inst.misc.z), 1u) << 16u;
    out.color = inst.color;
    if (view.flags.y != 0u) {
        out.color = vec4<f32>(1.0, 0.2, 0.9, 1.0);
    }
    out.m0 = m[0].xyz;
    out.m1 = m[1].xyz;
    out.m2 = m[2].xyz;
    out.m3 = m[3].xyz;
    return out;
}

// Atlas uv of a point of the frame; stays half a texel of this mip inside its tile.
fn atlas_uv(frame: vec2<u32>, local: vec2<f32>, lod: f32) -> vec2<f32> {
    let half_texel = min(0.5 * exp2(ceil(lod)) / batch.imp_grid.y, 0.5);
    let q = clamp(vec2<f32>(local.x, -local.y) * 0.5 + 0.5, vec2<f32>(half_texel), vec2<f32>(1.0 - half_texel));
    return (vec2<f32>(frame) + q) / batch.imp_grid.x;
}

// Factor × average texel (smallest mip) of a slot's base colour.
fn slot_average(mat: vec2<u32>, slot: u32) -> vec3<f32> {
    let count = mat.y >> 16u;
    let base = mat.x - min(mat.y & 0xffu, count - 1u);
    let texel = textureSampleLevel(base_tex, mat_sampler, vec2<f32>(0.5), layer_in(textureNumLayers(base_tex), slot), 16.0).rgb;
    return texel * materials[base + min(slot, count - 1u)].base.rgb;
}

fn slot_occlusion(mat: vec2<u32>, slot: u32) -> f32 {
    let count = mat.y >> 16u;
    let base = mat.x - min(mat.y & 0xffu, count - 1u);
    let r = textureSampleLevel(orm_tex, mat_sampler, vec2<f32>(0.5), layer_in(textureNumLayers(orm_tex), slot), 16.0).r;
    return 1.0 + materials[base + min(slot, count - 1u)].misc.x * (r - 1.0);
}

// Solid models have a clean edge; leaves a hashed one (Wyman & McGuire): expected coverage = baked coverage at any
// distance.
fn card_hole(coverage: f32, pixel: vec2<f32>) -> bool {
    return coverage <= select(pixel_hash(pixel), 0.5, batch.card_glow.w > 0.0);
}

struct CardPoint {
    uv: vec2<f32>,
    lod: f32,
    inside: bool,
    world: vec3<f32>,
}

// Where the view ray of this pixel meets the pictured surface. Model cards: the stored height moves the lookup along
// the ray (one parallax step) and gives the pixel its real place, so a card casts and takes shadows like the mesh. Old impostors stay on their plane.
fn card_point(in: ImpOut) -> CardPoint {
    var out: CardPoint;
    let texels = in.local * batch.imp_grid.y * 0.5;
    let dx = dpdx(texels);
    let dy = dpdy(texels);
    out.lod = clamp(0.5 * log2(max(max(dot(dx, dx), dot(dy, dy)), 1e-12)), 0.0, log2(batch.imp_grid.y));
    let fd = frame_dir(in.frame);
    let fr = frame_right(fd);
    let fu = cross(fd, fr);
    let c = batch.imp_sphere.xyz;
    let r = batch.imp_sphere.w;
    let on_plane = c + (in.local.x * fr + in.local.y * fu) * r;
    let ray = select(-in.viewer.xyz, on_plane - in.viewer.xyz, in.viewer.w > 0.5);
    let slope = vec2<f32>(dot(ray, fr), dot(ray, fu)) / min(dot(ray, fd), -1e-6);
    let stored = textureSampleLevel(atlas_normal, atlas_sampler, atlas_uv(in.frame, in.local, out.lod), out.lod).b * 2.0 - 1.0;
    let h = select(0.0, stored, batch.card.y != 0u);
    let p = in.local + slope * h;
    out.uv = atlas_uv(in.frame, p, out.lod);
    out.inside = all(abs(p) <= vec2<f32>(1.0));
    let m = c + (p.x * fr + p.y * fu + h * fd) * r;
    out.world = in.m0 * m.x + in.m1 * m.y + in.m2 * m.z + in.m3;
    return out;
}

@fragment
fn fs_impostor(in: ImpOut) -> @location(0) vec4<f32> {
    let at = card_point(in);
    let albedo = textureSampleLevel(atlas_albedo, atlas_sampler, at.uv, at.lod);
    let baked = textureSampleLevel(atlas_normal, atlas_sampler, at.uv, at.lod);
    if (!at.inside || card_hole(albedo.a, in.clip.xy)) {
        discard;
    }
    let m = materials[in.mat.x];
    let flags = (in.mat.y >> 8u) & 0xffu;
    let whole = batch.card.y != 0u;
    let own = whole && (flags & 2u) == 0u;
    var rgb = albedo.rgb * albedo.rgb;
    let glows = max(batch.card_glow.r, max(batch.card_glow.g, batch.card_glow.b)) > 0.0;
    var occlusion = select(1.0, baked.a, own && !glows);
    if (!own) {
        // Painted by the game: average colours of its textures. The picture of a model without materials says which
        // of the first three slots is where; otherwise (and for old impostors) one slot colours all of it.
        let slot = in.mat.y & 0xffu;
        if (whole && (flags & 4u) == 0u) {
            occlusion = dot(rgb, vec3<f32>(slot_occlusion(in.mat, 0u), slot_occlusion(in.mat, 1u), slot_occlusion(in.mat, 2u))) / max(rgb.r + rgb.g + rgb.b, 1e-4);
            rgb = rgb.r * slot_average(in.mat, 0u) + rgb.g * slot_average(in.mat, 1u) + rgb.b * slot_average(in.mat, 2u);
        } else {
            rgb = slot_average(in.mat, slot);
            occlusion = select(1.0, slot_occlusion(in.mat, slot), whole);
        }
    }
    let pbr = select(m.pbr.xyz, batch.card_pbr.xyz, own);
    var nm = baked.xyz * 2.0 - 1.0;
    if (whole) {
        let fd = frame_dir(in.frame);
        let fr = frame_right(fd);
        nm = nm.x * fr + nm.y * cross(fd, fr) + sqrt(max(1.0 - dot(nm.xy, nm.xy), 0.0)) * fd;
    }
    S.P = at.world;
    S.N = normalize(in.m0 * nm.x + in.m1 * nm.y + in.m2 * nm.z);
    S.Ng = S.N;
    finish_surface(rgb * in.color.rgb, pbr.y, pbr.x, pbr.z);
    S.occlusion = occlusion;
    S.emissive = select(m.emissive.rgb, batch.card_glow.rgb * baked.a, own);
    S.alpha = 1.0;
    S.receives_shadows = (flags & 1u) != 0u;
    return vec4<f32>(post(shade(), in.clip.xy), 1.0);
}

@fragment
fn fs_impostor_shadow(in: ImpOut) -> @builtin(frag_depth) f32 {
    let at = card_point(in);
    if (!at.inside || card_hole(textureSampleLevel(atlas_albedo, atlas_sampler, at.uv, at.lod).a, in.clip.xy)) {
        discard;
    }
    let clip = to_clip(vec4<f32>(at.world, 1.0));
    return clamp(clip.z / clip.w, 0.0, 1.0);
}
