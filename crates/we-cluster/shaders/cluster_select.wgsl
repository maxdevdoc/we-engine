// Cluster LOD cut + frustum culling on the GPU, writing indirect draw args.
// Must match the CPU reference `we_cluster::cut::lod_selected_streaming` + `in_frustum` exactly
// (tested in crates/we-cluster/tests/gpu.rs). WebGPU-only features: 32-bit atomics, storage buffers.
//
// Data = the `.wecl` cluster section uploaded as-is (20 u32 words per cluster, see docs/formats/wecl.md).
// Draw: one `drawIndirect` with vertex_count = 3 * max_cluster_triangles and instance_count = number
// of selected clusters; `cluster_vertex` below turns (instance, vertex) into a cluster vertex.

struct ViewParams {
    eye: vec3<f32>,
    proj_scale: f32,          // projection[1][1] = cot(fovy / 2)
    viewport_height: f32,     // pixels
    znear: f32,
    threshold_px: f32,
    cluster_count: u32,
    frustum: array<vec4<f32>, 6>, // (n.xyz, d): inside where dot(n, p) + d >= 0, mesh space
    finest_loaded: u32,       // finest resident LOD level (0 when fully loaded)
    use_frustum: u32,
    max_cluster_triangles: u32,
    _pad: u32,
}

struct DrawIndirectArgs {
    vertex_count: u32,
    instance_count: atomic<u32>,
    first_vertex: u32,
    first_instance: u32,
}

const CLUSTER_WORDS: u32 = 20u;
const ERROR_INFINITE: f32 = 3.0e38; // stored as f32::MAX; never rely on inf in WGSL

@group(0) @binding(0) var<storage, read> clusters: array<u32>;
@group(0) @binding(1) var<uniform> view: ViewParams;
@group(0) @binding(2) var<storage, read_write> visible: array<u32>;
@group(0) @binding(3) var<storage, read_write> draw_args: DrawIndirectArgs;

fn word_f32(i: u32) -> f32 {
    return bitcast<f32>(clusters[i]);
}

// Projected error in pixels (same operation order as the CPU reference).
fn projected_px(center: vec3<f32>, radius: f32, err: f32) -> f32 {
    let dv = center - view.eye;
    let d = max(sqrt(dv.x * dv.x + dv.y * dv.y + dv.z * dv.z) - radius, view.znear);
    return err / d * view.proj_scale * 0.5 * view.viewport_height;
}

@compute @workgroup_size(64)
fn reset_args() {
    draw_args.vertex_count = view.max_cluster_triangles * 3u;
    atomicStore(&draw_args.instance_count, 0u);
    draw_args.first_vertex = 0u;
    draw_args.first_instance = 0u;
}

@compute @workgroup_size(64)
fn select_clusters(@builtin(global_invocation_id) gid: vec3<u32>) {
    let ci = gid.x;
    if (ci >= view.cluster_count) {
        return;
    }
    let b = ci * CLUSTER_WORDS;
    let level = (clusters[b + 2u] >> 16u) & 0xffu;
    if (level < view.finest_loaded) {
        return;
    }
    // Coarser replacement good enough? Then the parent level draws this region.
    let parent_err = word_f32(b + 13u);
    if (parent_err < ERROR_INFINITE) {
        let pc = vec3<f32>(word_f32(b + 14u), word_f32(b + 15u), word_f32(b + 16u));
        if (projected_px(pc, word_f32(b + 17u), parent_err) <= view.threshold_px) {
            return;
        }
    }
    // Own error too big? Then finer clusters draw this region (unless they are not streamed in yet).
    if (level != view.finest_loaded) {
        let lc = vec3<f32>(word_f32(b + 8u), word_f32(b + 9u), word_f32(b + 10u));
        if (projected_px(lc, word_f32(b + 11u), word_f32(b + 12u)) > view.threshold_px) {
            return;
        }
    }
    if (view.use_frustum != 0u) {
        let s = vec4<f32>(word_f32(b + 4u), word_f32(b + 5u), word_f32(b + 6u), word_f32(b + 7u));
        for (var i = 0u; i < 6u; i = i + 1u) {
            let p = view.frustum[i];
            if (p.x * s.x + p.y * s.y + p.z * s.z + p.w < -s.w) {
                return;
            }
        }
    }
    let slot = atomicAdd(&draw_args.instance_count, 1u);
    visible[slot] = ci;
}
