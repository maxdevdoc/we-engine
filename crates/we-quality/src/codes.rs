//! `WE-05xx`: quality, budgets and governor. Mirrored in `crates/we-cli/src/errors.rs` (REGISTRY) and
//! `docs/errors.md`; tests in both crates keep them in sync.

/// (code, title, hint)
pub const CODES: &[(&str, &str, &str)] = &[
    (
        "WE-0500",
        "Budget check failed",
        "One or more budgets of the device profile are exceeded; see `checks[]` (each failing check has its own WE-05xx code and hint). Fix the biggest overrun first and re-run `we run` + `we budget`.",
    ),
    (
        "WE-0501",
        "p95 GPU frame time over the profile GPU budget",
        "The scene is GPU-bound on this profile. Let the governor go deeper (add rungs to the profile ladder: resolution_scale, cluster_lod_px, shadows, fog, msaa) or cut cost at the source: fewer lit/shadow-casting instances, smaller shadow maps, cheaper materials, coarser cluster LOD. Check `governor.decisions` for what was already given up.",
    ),
    (
        "WE-0502",
        "p95 frame interval over the frame budget",
        "Frames arrive too slowly. If `gpu_ms.p95` is under budget the bottleneck is CPU (systems, uploads, JS/GC): profile the CPU side; if `gpu_ms` is null the GPU may be the cause: see WE-0503.",
    ),
    (
        "WE-0503",
        "GPU time unavailable (no timestamp queries)",
        "`gpu_ms` is null with `reason`: `no-timestamp-query` = the adapter/device lacks the timestamp-query feature (WebGL2, old browser, or the feature not requested); `pending` = no readback finished yet (run longer); `invalid-timestamps` = the browser returned zeros. Budgets then fall back to the frame interval, which hides GPU headroom under vsync.",
    ),
    (
        "WE-0504",
        "First frame later than the profile budget",
        "Time to first frame exceeds the budget (goal C3: 5 s). Look at `stages` in `we run`: large gaps before `wasm-init-returned` = download/instantiate (shrink wasm, see WE-0109); after it = scene setup and pipeline compilation (fewer pipeline variants, precompile, smaller initial scene). Streaming (ADR 0025) is on by default: `scene.stream` shows bytes and time at first frame, scene-ready and fully detailed; pinned assets (the terrain) load whole before scene-ready.",
    ),
    (
        "WE-0505",
        "Download before first frame over budget",
        "Measured: `scene.stream.scene_ready.mb` (bytes the page received by scene-ready), else the size of dist. `we build web` streams by default (ADR 0025): only the coarse base of every `.wecl` and the low mips of every `.wetex` load before scene-ready, the rest by visibility. Still over: PNG impostor atlases of older `.wecl` files (`we-cluster atlas file.wecl` makes them `.wetex`), a terrain without a `.wehf` height grid (`we-cluster heightfield terrain.wecl`; else it loads whole) and Bevy glTF/images load whole (make them cluster meshes / `.wetex`), lower `--stream-base`, check the run was not `?stream=0` and dist not `--no-stream`; the budget is 30 MB (goal C3).",
    ),
    (
        "WE-0506",
        "Triangles drawn over the profile budget",
        "Raise the cluster LOD threshold (`ClusterLodThreshold`, px), simplify meshes in the quality compiler, or cull more (distance/frustum/occlusion). The profile's `max_triangles` says where this device holds its target fps.",
    ),
    (
        "WE-0507",
        "Draw calls over the profile budget",
        "Batch/instance meshes that share a material, merge static geometry, reduce material variants. Mobile WebGPU pays per draw on the CPU and in the driver.",
    ),
    (
        "WE-0508",
        "Texture memory over the profile budget",
        "Use KTX2 (ASTC/ETC2 on phones, BC on desktop) and drop top mips per profile; iOS kills tabs over the GPU memory limit (device lost, WE-0004).",
    ),
    (
        "WE-0509",
        "Shader/pipeline compilation over budget (estimated)",
        "Estimated as first_frame_ms - load_ms (init + pipeline creation). Reduce pipeline variants (material/shader defs, MSAA/HDR permutations), warm pipelines behind a loading screen, avoid toggling MSAA at runtime (recompiles).",
    ),
    (
        "WE-0510",
        "Governor saturated: over budget at the deepest rung",
        "The governor has nothing left to give up on this profile. The scene is too heavy for the device: reduce content (instances, lights, shadow casters, overdraw) or extend the profile ladder with cheaper rungs.",
    ),
    (
        "WE-0511",
        "Thermal/power throttling suspected",
        "Frame time rose at fixed settings (see the `thermal` decision). Budget for the throttled state: the device sustains less than its cold-start numbers; measure a 10-minute run and lower the profile start knobs or gpu_budget_ms.",
    ),
    (
        "WE-0512",
        "Unknown or invalid device profile",
        "Use a built-in id (iphone-11, iphone-15, iphone-16e, mac-m1, desktop-mid, android-mid) or a path to a .ron profile; the message names the field that failed validation.",
    ),
    (
        "WE-0513",
        "Run report unreadable or missing frame numbers",
        "Pass a `we run` result, the final report JSON, or a run log (.we/runs/<id>.jsonl) or run id. The report must have frame_ms_p50/p95 (or frame_ms.p50/p95); re-run `we run --device ...` if it timed out.",
    ),
    (
        "WE-0514",
        "Governor lowered quality below the profile start",
        "Informational: the run held its budget only after giving up quality; `governor.vs_start.changes` lists what was replaced (knob old -> new) and `pixel_ratio` how many pixels remain. If this is too much loss, make the scene cheaper.",
    ),
    (
        "WE-0515",
        "Frame CPU-bound: GPU knobs will not help",
        "frame_ms is over the profile's frame budget while gpu_ms is well under it (report `bound: cpu`, `cpu_ms` > `gpu_ms`). Resolution/MSAA/shadow-map knobs only cut GPU time. Cut CPU work per frame: fewer instances and batches (merge props into one .wecl), fewer shadow views (cascades, shadowed spot lights), fewer entities/systems in Update; `cpu_phases_ms` shows main world vs extract vs render world and the cluster runtime's share. On wasm all of it is one thread.",
    ),
];

pub fn lookup(code: &str) -> Option<(&'static str, &'static str, &'static str)> {
    CODES.iter().find(|(c, _, _)| *c == code).copied()
}

pub fn hint(code: &str) -> &'static str {
    lookup(code).map(|c| c.2).unwrap_or("")
}

#[cfg(test)]
mod tests {
    #[test]
    fn codes_documented() {
        let doc = include_str!("../../../docs/errors.md");
        for (c, t, h) in super::CODES {
            assert!(c.starts_with("WE-05"));
            assert!(!t.is_empty() && !h.is_empty());
            assert!(doc.contains(c), "{c} missing in docs/errors.md");
        }
    }
}
