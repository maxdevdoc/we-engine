// we-clusters-bevy: indexed path, step 2 (after select_clusters + finalize, dispatched indirectly with
// (wg_x, wg_y) from the args). One workgroup per visible slot; thread k writes index k of the cluster:
//   index = slot << 8 | local     (local = the cluster's 8-bit local vertex index from the .wecl)
// so the vertex shader finds (cluster, instance) from `visible[slot]` and the vertex from
// cluster.vertex_offset + local. Indices repeat inside a cluster -> the GPU's post-transform vertex
// cache shades each stored vertex ~once instead of 3x per triangle (drawIndirect of 384 vertices).
// Slots ≤ 2^24 (we cap the visible list at 2^20). `args` is bound read-only here: it is the INDIRECT
// buffer of this very dispatch and WebGPU forbids writable storage + indirect in one usage scope.

struct ArgsRo {
    index_count: u32,
    index_instances: u32,
    first_index: u32,
    base_vertex: u32,
    first_instance: u32,
    wg_x: u32,
    wg_y: u32,
    wg_z: u32,
    vertex_count: u32,
    instance_count: u32, // visible slots (clamped)
    _other: array<u32, 23>,
    // slots to expand in this dispatch: all of them, or (late pass of occlusion culling) the ones added by `select_late`
    expand_base: u32,
    expand_end: u32,
}

@group(0) @binding(0) var<storage, read> clusters: array<u32>;
@group(0) @binding(1) var<storage, read> visible: array<u32>;
@group(0) @binding(2) var<storage, read> args: ArgsRo;
@group(0) @binding(3) var<storage, read> local_indices: array<u32>;
@group(0) @binding(4) var<storage, read_write> out_indices: array<u32>;

@compute @workgroup_size(64)
fn expand(
    @builtin(workgroup_id) wid: vec3<u32>,
    @builtin(num_workgroups) nwg: vec3<u32>,
    @builtin(local_invocation_index) lid: u32,
) {
    let slot = args.expand_base + wid.y * nwg.x + wid.x;
    if (slot >= args.expand_end) {
        return;
    }
    let base = visible[slot * 3u + 2u];
    if (base == 0xffffffffu) {
        return; // index buffer was full for this cluster (counted in overflow)
    }
    let b = visible[slot * 3u] * 20u;
    let n = (clusters[b + 2u] & 0xffu) * 3u;
    let first_byte = clusters[b];
    let tag = slot << 8u;
    for (var k = lid; k < n; k = k + 64u) {
        let byte = first_byte + k;
        let local = (local_indices[byte >> 2u] >> ((byte & 3u) * 8u)) & 0xffu;
        out_indices[base + k] = tag | local;
    }
}
