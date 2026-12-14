// we-clusters-bevy: per-view cluster selection for one batch (= one .wecl asset, many instances).
// (common.wgsl is prepended.)
// Thread (x = cluster, y = instance). LOD rule is the one of we-cluster (cut.rs / cluster_select.wgsl):
//   draw <=> proj(lod) <= threshold < proj(parent), tested in MESH space with the eye moved into the
//   instance's mesh space (so every cluster of a group sees the same inputs -> crack-free cut per instance),
// then frustum culling of the cluster's cull sphere in WORLD space. 32-bit atomics only.
//
// Output per selected cluster: a slot in `visible` = (cluster, instance, index base). Indexed path
// (view.flags.z = 1): the thread also reserves 3 * triangles u32 in the batch's index buffer with one
// atomicAdd on a monotonic counter; `expand` (expand.wgsl) then fills them. A reservation that does
// not fit is not undone (no holes, no overlaps): the first failing base goes to `fail_base` (atomicMin)
// and `finalize` draws only the prefix below it. Impostor roots (.wecl v2) go to the `impostors` list
// (instance indices) when the batch has its atlas (batch.imp_grid.x > 0), else they are skipped.

struct Args {
    // drawIndexedIndirect (byte 0)
    index_count: u32,
    index_instances: u32,
    first_index: u32,
    base_vertex: u32,
    first_instance: u32,
    // dispatchWorkgroupsIndirect for `expand` (byte 20)
    wg_x: u32,
    wg_y: u32,
    wg_z: u32,
    // drawIndirect, non-indexed path (byte 32)
    vertex_count: u32,
    instance_count: u32,
    first_vertex: u32,
    first_instance_2: u32,
    // drawIndirect, impostor billboards (byte 48)
    imp_vertex_count: u32,
    imp_instance_count: u32,
    imp_first_vertex: u32,
    imp_first_instance: u32,
    // counters (byte 64)
    slots: atomic<u32>,
    index_alloc: atomic<u32>,
    fail_base: atomic<u32>,
    triangles: atomic<u32>,    // stats: triangles in the drawn clusters
    overflow: atomic<u32>,     // stats: clusters dropped (visible list or index buffer full)
    vertices: atomic<u32>,     // stats: stored vertices of the drawn clusters (= VS invocations with perfect reuse)
    impostors: atomic<u32>,
    _pad: u32,
    // streaming feedback (byte 96, ADR 0025), read back per asset:
    want: atomic<u32>,         // clusters of the finest resident level that need a finer one (request it)
    keep: atomic<u32>,         // clusters one level coarser that refine into the finest resident level (in use)
    _pad2: u32,
    _pad3: u32,
}

@group(0) @binding(0) var<storage, read> clusters: array<u32>;
@group(0) @binding(1) var<storage, read> instances: array<Instance>;
@group(0) @binding(2) var<uniform> view: View;
@group(0) @binding(3) var<uniform> batch: Batch;
@group(0) @binding(4) var<storage, read_write> visible: array<u32>; // triples (cluster, instance, index base)
@group(0) @binding(5) var<storage, read_write> args: Args;
@group(0) @binding(6) var<storage, read_write> impostors: array<u32>; // instance indices

fn word_f32(i: u32) -> f32 {
    return bitcast<f32>(clusters[i]);
}

fn projected_px(center: vec3<f32>, radius: f32, err: f32, eye: vec3<f32>) -> f32 {
    let dv = center - eye;
    let d = max(sqrt(dv.x * dv.x + dv.y * dv.y + dv.z * dv.z) - radius, view.lod.z);
    return err / d * view.lod.x * 0.5 * view.lod.y;
}

@compute @workgroup_size(64)
fn select_clusters(@builtin(global_invocation_id) gid: vec3<u32>) {
    let ci = gid.x;
    let ii = gid.y;
    if (ci >= batch.counts.x || ii >= batch.counts.y) {
        return;
    }
    let inst = instances[ii];
    let eye = (inst.mesh_from_world * vec4<f32>(view.eye.xyz, 1.0)).xyz;
    let threshold = view.lod.w;
    let b = ci * CLUSTER_WORDS;
    let packed = clusters[b + 2u];
    let impostor = ((packed >> 24u) & 2u) != 0u;
    if (impostor && batch.imp_grid.x <= 0.0) {
        return; // no atlas (yet): far foliage shows only its non-card geometry
    }
    // Coarser replacement good enough? Then the parent level draws this region.
    let parent_err = word_f32(b + 13u);
    if (parent_err < ERROR_INFINITE) {
        let pc = vec3<f32>(word_f32(b + 14u), word_f32(b + 15u), word_f32(b + 16u));
        if (projected_px(pc, word_f32(b + 17u), parent_err, eye) <= threshold) {
            return;
        }
    }
    // Own error too big? Then finer clusters draw this region. Streaming: the finest resident level
    // (batch.attr.z) has no finer clusters yet, so it draws anyway and asks for the next level (`want`);
    // a cluster one level coarser that refines counts the finest level as in use (`keep`).
    let lc = vec3<f32>(word_f32(b + 8u), word_f32(b + 9u), word_f32(b + 10u));
    if (projected_px(lc, word_f32(b + 11u), word_f32(b + 12u), eye) > threshold) {
        let level = (packed >> 16u) & 0xffu;
        if (level != batch.attr.z) {
            if (level == batch.attr.z + 1u && batch.attr.w != 0u) {
                atomicAdd(&args.keep, 1u);
            }
            return;
        }
        atomicAdd(&args.want, 1u);
    }
    if (view.flags.x != 0u) {
        var c = (inst.world_from_mesh * vec4<f32>(word_f32(b + 4u), word_f32(b + 5u), word_f32(b + 6u), 1.0)).xyz;
        var r = word_f32(b + 7u) * inst.misc.x;
        if (impostor) {
            // The billboard turns around the canopy sphere, not around the stored quad.
            c = (inst.world_from_mesh * vec4<f32>(batch.imp_sphere.xyz, 1.0)).xyz;
            r = batch.imp_sphere.w * 1.5 * inst.misc.x;
        }
        for (var i = 0u; i < 6u; i = i + 1u) {
            let p = view.frustum[i];
            if (dot(p.xyz, c) + p.w < -r) {
                return;
            }
        }
    }
    if (impostor) {
        let k = atomicAdd(&args.impostors, 1u);
        if (k < batch.counts.y) {
            impostors[k] = ii;
        }
        return;
    }
    let slot = atomicAdd(&args.slots, 1u);
    if (slot >= batch.counts.z) {
        atomicAdd(&args.overflow, 1u); // `finalize` clamps the count to the capacity
        return;
    }
    let tris = packed & 0xffu;
    var base = 0u;
    if (view.flags.z != 0u) {
        let n = tris * 3u;
        base = atomicAdd(&args.index_alloc, n);
        if (base + n > batch.counts.w) {
            atomicMin(&args.fail_base, base);
            atomicAdd(&args.overflow, 1u);
            base = NO_BASE;
        }
    }
    visible[slot * 3u] = ci;
    visible[slot * 3u + 1u] = ii;
    visible[slot * 3u + 2u] = base;
    if (base != NO_BASE) {
        atomicAdd(&args.triangles, tris);
        atomicAdd(&args.vertices, (packed >> 8u) & 0xffu);
    }
}

// One thread after `select_clusters`: turns the counters into indirect arguments.
@compute @workgroup_size(1)
fn finalize() {
    let slots = min(atomicLoad(&args.slots), batch.counts.z);
    args.instance_count = slots;
    if (view.flags.z != 0u) {
        args.index_count = min(atomicLoad(&args.index_alloc), atomicLoad(&args.fail_base));
    } else {
        args.index_count = 0u;
    }
    args.wg_x = min(slots, 65535u);
    args.wg_y = (slots + 65534u) / 65535u;
    args.wg_z = 1u;
    args.imp_instance_count = min(atomicLoad(&args.impostors), batch.counts.y);
}
