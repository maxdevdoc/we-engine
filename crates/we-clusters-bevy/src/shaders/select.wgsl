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
//
// Occlusion culling (view.hiz.x = 1, main views on the indexed path; ADR 0028), two passes, exact:
//   select_clusters — a cluster of the cut whose sphere was not hidden in LAST frame's depth pyramid
//     (tested with last frame's camera) is drawn now; every other one goes to `cands` (cluster, instance);
//   (the early draw + Bevy's opaque pass run, hiz.wgsl rebuilds the pyramid from THIS frame's depth)
//   select_late — each candidate is tested against the new pyramid with this frame's camera: hidden ->
//     culled (it cannot change a pixel), else it gets a slot and indices after the early ones and
//     `finalize_late` makes the second drawIndexedIndirect (first_index = the early index count).
// Impostor billboards are not tested (2 triangles each, no late list for them).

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
    cands: atomic<u32>,        // occlusion: clusters deferred to `select_late`
    // streaming feedback (byte 96, ADR 0025), read back per asset:
    want: atomic<u32>,         // clusters of the finest resident level that need a finer one (request it)
    keep: atomic<u32>,         // clusters one level coarser that refine into the finest resident level (in use)
    late: atomic<u32>,         // occlusion stats: candidates drawn by the late pass
    occ_tris: atomic<u32>,     // occlusion stats: triangles of the culled candidates
    // drawIndexedIndirect of the late pass (byte 112)
    late_index_count: u32,
    late_index_instances: u32,
    late_first_index: u32,
    late_base_vertex: u32,
    late_first_instance: u32,
    // slot range `expand` fills (byte 132): all early slots, then the late ones
    expand_base: u32,
    expand_end: u32,
    early_slots: u32,          // stats: slots drawn by the early pass
    // dispatchWorkgroupsIndirect for `select_late` (byte 144; copied to its own buffer: a buffer cannot be
    // writable storage and the indirect source of the same dispatch)
    late_wg_x: u32,
    late_wg_y: u32,
    late_wg_z: u32,
    _pad: u32,
}

@group(0) @binding(0) var<storage, read> clusters: array<u32>;
@group(0) @binding(1) var<storage, read> instances: array<Instance>;
@group(0) @binding(2) var<uniform> view: View;
@group(0) @binding(3) var<uniform> batch: Batch;
@group(0) @binding(4) var<storage, read_write> visible: array<u32>; // triples (cluster, instance, index base)
@group(0) @binding(5) var<storage, read_write> args: Args;
@group(0) @binding(6) var<storage, read_write> impostors: array<u32>; // instance indices
@group(0) @binding(7) var hiz_tex: texture_2d<f32>;                   // r32float, farthest depth per texel (reverse-Z: min)
@group(0) @binding(8) var<storage, read_write> cands: array<u32>;     // pairs (cluster | wants-finer-level << 31, instance)

fn word_f32(i: u32) -> f32 {
    return bitcast<f32>(clusters[i]);
}

fn projected_px(center: vec3<f32>, radius: f32, err: f32, eye: vec3<f32>) -> f32 {
    let dv = center - eye;
    let d = max(sqrt(dv.x * dv.x + dv.y * dv.y + dv.z * dv.z) - radius, view.lod.z);
    return err / d * view.lod.x * 0.5 * view.lod.y;
}

fn hiz_load(x: u32, y: u32, level: u32) -> f32 {
    return textureLoad(hiz_tex, vec2<u32>(x, y), level).x;
}

// Is the world sphere hidden behind the pyramid's depth, seen from the camera (view_from_world, proj) the
// pyramid was rendered with? 0 = no, 1 = yes, 2 = no answer: the sphere reaches the near plane (the nearest
// geometry, the best occluder: it must be drawn early or it never gets into the pyramid), 3 = no answer: it
// lies off that camera's screen. Screen bounds of the sphere: the tangent lines from the eye (Mara & McGuire,
// "2D Polyhedral Bounds of a Clipped, Perspective-Projected 3D Sphere", JCGT 2013); CPU mirror + test:
// `hiz_rect` in render.rs.
fn hiz_test(cw: vec3<f32>, r: f32, view_from_world: mat4x4<f32>, proj: vec4<f32>) -> u32 {
    let cv = (view_from_world * vec4<f32>(cw, 1.0)).xyz;
    let c = vec3<f32>(cv.x, cv.y, -cv.z); // z = view depth
    let near_depth = c.z - r;
    if (near_depth <= view.lod.z) {
        return 2u;
    }
    let czr2 = c.z * c.z - r * r;
    let vx = sqrt(c.x * c.x + czr2);
    let vy = sqrt(c.y * c.y + czr2);
    let min_x = (vx * c.x - r * c.z) / (vx * c.z + r * c.x);
    let max_x = (vx * c.x + r * c.z) / (vx * c.z - r * c.x);
    let min_y = (vy * c.y - r * c.z) / (vy * c.z + r * c.y);
    let max_y = (vy * c.y + r * c.z) / (vy * c.z - r * c.y);
    var uv0 = vec2<f32>(min_x * proj.x, -max_y * proj.y) * 0.5 + 0.5 - view.hiz_size.zw;
    var uv1 = vec2<f32>(max_x * proj.x, -min_y * proj.y) * 0.5 + 0.5 + view.hiz_size.zw;
    if (uv1.x <= 0.0 || uv1.y <= 0.0 || uv0.x >= 1.0 || uv0.y >= 1.0) {
        return 3u;
    }
    let size = view.hiz_size.xy;
    let t0 = clamp(uv0, vec2<f32>(0.0), vec2<f32>(1.0)) * size;
    let t1 = clamp(uv1, vec2<f32>(0.0), vec2<f32>(1.0)) * size;
    // the level where the rectangle is at most one texel wide: it touches at most 2 × 2 texels there
    let extent = max(max(t1.x - t0.x, t1.y - t0.y), 1.0);
    let level = min(u32(ceil(log2(extent)) + 0.5), view.hiz.z - 1u);
    let dims = max(vec2<u32>(size) >> vec2<u32>(level), vec2<u32>(1u)) - vec2<u32>(1u);
    let a = min(vec2<u32>(t0) >> vec2<u32>(level), dims);
    let b = min(vec2<u32>(t1) >> vec2<u32>(level), dims);
    if (b.x - a.x > 1u || b.y - a.y > 1u) {
        return 0u; // larger than the coarsest level resolves: drawn
    }
    let far = min(min(hiz_load(a.x, a.y, level), hiz_load(b.x, a.y, level)), min(hiz_load(a.x, b.y, level), hiz_load(b.x, b.y, level)));
    // nearest depth the sphere can have (reverse-Z: larger = nearer) against the farthest depth drawn there
    return select(0u, 1u, proj.z + proj.w / near_depth < far);
}

// World-space cull sphere of a cluster of an instance.
fn cull_sphere(b: u32, inst: Instance, impostor: bool) -> vec4<f32> {
    if (impostor) {
        // The billboard turns around the canopy sphere, not around the stored quad.
        return vec4<f32>((inst.world_from_mesh * vec4<f32>(batch.imp_sphere.xyz, 1.0)).xyz, batch.imp_sphere.w * 1.5 * inst.misc.x);
    }
    return vec4<f32>((inst.world_from_mesh * vec4<f32>(word_f32(b + 4u), word_f32(b + 5u), word_f32(b + 6u), 1.0)).xyz, word_f32(b + 7u) * inst.misc.x);
}

// A selected cluster: its slot in `visible` and (indexed path) its index range.
fn emit(ci: u32, ii: u32, packed: u32) {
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
    let occlusion = view.hiz.x != 0u && !impostor;
    var wants = 0u;
    let lc = vec3<f32>(word_f32(b + 8u), word_f32(b + 9u), word_f32(b + 10u));
    if (projected_px(lc, word_f32(b + 11u), word_f32(b + 12u), eye) > threshold) {
        let level = (packed >> 16u) & 0xffu;
        if (level != batch.attr.z) {
            if (level == batch.attr.z + 1u && batch.attr.w != 0u) {
                atomicAdd(&args.keep, 1u);
            }
            return;
        }
        // with occlusion culling a cluster asks only once it is known to be on screen or off the frustum
        // (hidden clusters must not pull finer pages in), else right away
        if (occlusion && view.hiz.y != 0u) {
            wants = 1u;
        } else {
            atomicAdd(&args.want, 1u);
        }
    }
    let sphere = cull_sphere(b, inst, impostor);
    if (view.flags.x != 0u) {
        for (var i = 0u; i < 6u; i = i + 1u) {
            let p = view.frustum[i];
            if (dot(p.xyz, sphere.xyz) + p.w < -sphere.w) {
                if (wants != 0u) {
                    atomicAdd(&args.want, 1u);
                }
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
    var hidden = 0u;
    if (occlusion && view.hiz.y != 0u) {
        hidden = hiz_test(sphere.xyz, sphere.w, view.hiz_prev_view, view.hiz_prev_proj);
    }
    // hidden last frame, or not on last frame's screen (the camera turned): the late pass decides
    if (hidden == 1u || hidden == 3u) {
        let k = atomicAdd(&args.cands, 1u);
        if (k < arrayLength(&cands) / 2u) {
            cands[k * 2u] = ci | (wants << 31u);
            cands[k * 2u + 1u] = ii;
            return;
        }
        // candidate list full: drawn now (always safe)
    }
    if (wants != 0u) {
        atomicAdd(&args.want, 1u);
    }
    emit(ci, ii, packed);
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
    args.expand_base = 0u;
    args.expand_end = slots;
    args.early_slots = slots;
    args.late_index_count = 0u;
    args.late_first_index = args.index_count;
    let n = min(atomicLoad(&args.cands), arrayLength(&cands) / 2u);
    args.late_wg_x = (n + 63u) / 64u;
    args.late_wg_y = 1u;
    args.late_wg_z = 1u;
}

// Occlusion culling, late pass: one thread per candidate of `select_clusters`, after the pyramid was
// rebuilt from this frame's depth (the early cluster draw + Bevy's opaque pass).
@compute @workgroup_size(64)
fn select_late(@builtin(global_invocation_id) gid: vec3<u32>) {
    let k = gid.x;
    if (k >= min(atomicLoad(&args.cands), arrayLength(&cands) / 2u)) {
        return;
    }
    let w = cands[k * 2u];
    let ci = w & 0x7fffffffu;
    let ii = cands[k * 2u + 1u];
    let b = ci * CLUSTER_WORDS;
    let packed = clusters[b + 2u];
    let sphere = cull_sphere(b, instances[ii], false);
    if (hiz_test(sphere.xyz, sphere.w, view.hiz_cur_view, view.hiz_cur_proj) == 1u) {
        atomicAdd(&args.occ_tris, packed & 0xffu);
        return;
    }
    if ((w >> 31u) != 0u) {
        atomicAdd(&args.want, 1u);
    }
    atomicAdd(&args.late, 1u);
    emit(ci, ii, packed);
}

// One thread after `select_late`: the late draw's arguments and the slot range `expand` fills for it.
@compute @workgroup_size(1)
fn finalize_late() {
    let slots = min(atomicLoad(&args.slots), batch.counts.z);
    let first = args.early_slots;
    let n = slots - first;
    args.late_first_index = args.index_count;
    args.late_index_count = min(atomicLoad(&args.index_alloc), atomicLoad(&args.fail_base)) - args.index_count;
    args.instance_count = slots; // stats: clusters drawn
    args.expand_base = first;
    args.expand_end = slots;
    args.wg_x = min(n, 65535u);
    args.wg_y = (n + 65534u) / 65535u;
    args.wg_z = 1u;
}
