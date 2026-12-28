// we-clusters-bevy: declarations shared by select.wgsl and draw.wgsl (prepended on the Rust side,
// plain WGSL, no imports/WESL). WebKit-safe: no 64-bit atomics, no subgroups, no f16, and textures and
// samplers are never bound to a `let` (they are passed straight into the texture* builtins).

struct View {
    clip_from_world: mat4x4<f32>,
    eye: vec4<f32>,            // world eye xyz for LOD (shadow views: the main camera's eye)
    lod: vec4<f32>,            // proj_scale (= clip_from_view[1][1]), viewport height px, znear, threshold px
    frustum: array<vec4<f32>, 6>, // world planes (n.xyz, d): inside where dot(n, p) + d >= 0
    light_dir: vec4<f32>,      // to-light, world
    light_color: vec4<f32>,    // rgb * illuminance * exposure
    ambient: vec4<f32>,        // rgb * brightness * exposure
    fog_color: vec4<f32>,      // rgb, a = 1 if fog enabled
    fog_params: vec4<f32>,     // mode (0 none, 1 linear, 2 exp, 3 exp2), a, b, _
    flags: vec4<u32>,          // x: frustum culling, y: debug colors, z: indexed path, w: kind (0 main, 1 directional shadow, 2 spot shadow)
    forward: vec4<f32>,        // camera forward (world), for the cascade choice
    bill: vec4<f32>,           // billboard viewer: xyz point (w = 1) or direction towards the viewer (w = 0)
    post: vec4<u32>,           // tonemapping in the shader (LDR views, like Bevy's TONEMAP_IN_SHADER): x = method
                               // (0 off, 1 TonyMcMapface LUT, 2 Reinhard, 3 Reinhard luminance, 4 ACES fitted), y = deband dither,
                               // z = ClusterSettings::debug_flags, w = mip bias (f32 bits; camera MipBias)
    // Occlusion culling (hiz.wgsl, select.wgsl; ADR 0028). The pyramid holds the depth of one frame of this
    // view; `prev` = the camera of the frame it holds when `select_clusters` runs (last frame), `cur` = this
    // frame's camera (`select_late`, after the pyramid was rebuilt from this frame's depth).
    hiz_prev_view: mat4x4<f32>,   // view_from_world
    hiz_cur_view: mat4x4<f32>,
    hiz_prev_proj: vec4<f32>,     // P00, P11, A, B: ndc depth = A + B / view depth (reverse-Z)
    hiz_cur_proj: vec4<f32>,
    hiz: vec4<u32>,               // x: 1 = occlusion culling in this view, y: 1 = last frame's pyramid is usable, z: mip count
    hiz_size: vec4<f32>,          // pyramid level 0 size in texels (xy), uv margin (zw: one viewport pixel)
}

struct Batch {
    pos_origin: vec4<f32>,
    pos_step: vec4<f32>,
    counts: vec4<u32>,         // cluster_count, instance_count, visible capacity, index capacity (u32 indices)
    imp_sphere: vec4<f32>,     // impostor: canopy centre xyz (mesh space), radius
    imp_grid: vec4<f32>,       // impostor: grid (0 = impostor drawing off), tile, atlas width, atlas height
    attr: vec4<u32>,           // x: first attribute word in `vertices` (0xffffffff: none), y: impostor material slot,
                               // z: finest resident level (streaming, 0 = complete), w: 1 = count `keep` (eviction feedback)
    uv: vec4<f32>,             // uv = uv.xy + q * uv.zw (q = u16 from the vertex)
    // Card of the whole model (decision 0039)
    card: vec4<u32>,           // x: first outline word in `vertices`, y: 1 = the atlas shows the whole model
    card_pbr: vec4<f32>,       // perceptual roughness, metallic, reflectance, how far in front of the centre the card stands
    card_glow: vec4<f32>,      // emissive colour at mask 1, w = most pixels the error may take (0 = the LOD threshold)
}

struct Instance {
    world_from_mesh: mat4x4<f32>,
    mesh_from_world: mat4x4<f32>,
    color: vec4<f32>,          // linear tint (per-instance variation) multiplying every slot's base colour
    misc: vec4<f32>,           // x: max axis scale (cull sphere radius scale), y: first material slot record
                               // (bitcast u32), z: slot count (bitcast u32), w: flags (bitcast u32): 1 receives shadows, others `CARD_*` in render.rs
}

// One material slot (glTF metallic-roughness factors), 64 bytes; `materials[inst.misc.y + slot]`.
struct MaterialSlot {
    base: vec4<f32>,           // linear base colour factor, a = alpha factor
    emissive: vec4<f32>,       // rgb linear (× mix(1, exposure, w is NOT used: Bevy weight 0)), a = alpha cutoff (0 = opaque)
    pbr: vec4<f32>,            // perceptual roughness, metallic, reflectance, normal scale
    misc: vec4<f32>,           // occlusion strength, uv scale, flags (bitcast), _
}

const CLUSTER_WORDS: u32 = 20u;
const ERROR_INFINITE: f32 = 3.0e38; // stored as f32::MAX; never rely on inf in WGSL
const NO_BASE: u32 = 0xffffffffu;
const PI: f32 = 3.14159265;

fn oct_decode(nx: u32, ny: u32) -> vec3<f32> {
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

fn hash_color(c: u32) -> vec3<f32> {
    var h = c * 747796405u + 2891336453u;
    h = ((h >> ((h >> 28u) + 4u)) ^ h) * 277803737u;
    h = (h >> 22u) ^ h;
    return vec3<f32>(f32(h & 0xffu), f32((h >> 8u) & 0xffu), f32((h >> 16u) & 0xffu)) / 255.0;
}

// Impostor frames, same formulas as we-cluster src/impostor.rs and shaders/cluster_draw_foliage.wgsl.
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

// Uniform hash of a pixel -> [0, 1) (hashed alpha test).
fn pixel_hash(p: vec2<f32>) -> f32 {
    var h = (u32(p.x) * 1597334677u) ^ (u32(p.y) * 3812015801u);
    h = (h ^ (h >> 16u)) * 2246822519u;
    h = (h ^ (h >> 13u)) * 3266489917u;
    h = h ^ (h >> 16u);
    return f32(h >> 8u) / 16777216.0;
}
