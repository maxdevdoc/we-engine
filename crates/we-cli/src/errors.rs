//! Error registry: every failure the agent sees carries a stable `WE-xxxx` code, a message and a fix hint.
//! `docs/errors.md` mirrors this table (a test checks that every code is documented).

use serde_json::{Value, json};
use std::fmt;

/// (code, title, hint). Codes are stable; never reuse a retired code: a retired one stays here, titled
/// "Retired: …", with the hint saying what replaced it.
pub const REGISTRY: &[(&str, &str, &str)] = &[
    // --- runtime (page / browser) ---
    (
        "WE-0001",
        "WebGPU unavailable or insecure context",
        "WebGPU needs a secure context: open via http://localhost on the Mac, or https:// with the dev CA on a phone (`we serve --https`, CA from ~/.we-devcert installed once on the device). Browser must be Safari 26+/Chrome 113+; on iOS check Settings > Safari > Advanced > Feature Flags > WebGPU.",
    ),
    (
        "WE-0002",
        "WGSL `let` of a texture/sampler handle rejected by WebKit",
        "naga emits `let t = <global texture>;` which WebKit (iOS 27) rejects ('cannot be used as the type of a let'). The page compat pass inlines such lets; if this still fires, a new pattern slipped through: extend weFixWgsl in index.html (later: the Rust WGSL pass) with the `ctx` lines from the report.",
    ),
    (
        "WE-0003",
        "Shader module failed to compile in the browser",
        "See `msgs`/`ctx` in the run errors for line:col and source context. Check WGSL features used against the adapter (`adapter.features`), and reproduce on the Mac with Safari (strictest WGSL front-end).",
    ),
    (
        "WE-0004",
        "GPU device lost",
        "Usually VRAM pressure (iOS kills tabs over budget) or a GPU hang from a too-heavy pass. Lower the profile budget (resolution, shadow maps, texture sizes) and re-run; check `reason` in the run errors.",
    ),
    (
        "WE-0005",
        "Uncaught error on the page (JS exception or wasm panic/trap)",
        "Read the error text in the run report. `RuntimeError: unreachable` is a Rust panic with panic=abort: look at the `console-error` stages just before it (Bevy logs the panic message there), or build without --release to keep symbol names.",
    ),
    (
        "WE-0006",
        "GPU validation error (uncapturederror)",
        "A WebGPU call was rejected by validation. The message names the object and limit; compare with `adapter.limits` from the run stages.",
    ),
    (
        "WE-0007",
        "Final report came without frame numbers",
        "The page posted a final report but no frame_ms_p50. Check the engine still calls window.__weReport after warm-up.",
    ),
    (
        "WE-0008",
        "GPU buffer mapping came back short (browser could not allocate it)",
        "GPUBuffer.getMappedRange returned an ArrayBuffer smaller than requested: WebKit does this when a mappedAtCreation buffer could not be allocated (memory pressure on the phone). wgpu then throws `RangeError: Length out of range of buffer`, the exception unwinds through Rust and the next frame panics with `cannot recursively acquire mutex`. Look at `live_mb`/`wasm_mb` in the error and at `gpu-big-alloc` stages; lower the profile (MSAA, resolution, shadow maps, reflection camera) or split the big buffer.",
    ),
    // --- build ---
    (
        "WE-0100",
        "cargo build failed",
        "Fix the first error in `errors[0].rendered` (file:line given). If the error is a network/registry one, build with WE_CARGO pointing at the mirror wrapper and --locked.",
    ),
    (
        "WE-0101",
        "wasm-bindgen CLI not found",
        "Install the exact version from Cargo.lock: `cargo install wasm-bindgen-cli --version <ver>` or set WE_WASM_BINDGEN=/path/to/wasm-bindgen.",
    ),
    (
        "WE-0102",
        "wasm-bindgen CLI version differs from the crate in Cargo.lock",
        "The CLI and the `wasm-bindgen` crate must match exactly. Install `cargo install wasm-bindgen-cli --version <lock version>` or set WE_WASM_BINDGEN.",
    ),
    (
        "WE-0103",
        "wasm-opt not found or failed",
        "Install binaryen (`brew install binaryen`) or set WE_WASM_OPT to a command (e.g. `npx --prefix <dir> wasm-opt`). Build without --opt to skip it.",
    ),
    (
        "WE-0104",
        "brotli not found: dist is served uncompressed",
        "Install brotli (`brew install brotli`) or set WE_BROTLI. Sizes in the summary then show raw bytes only; the 6 MB brotli budget can't be checked.",
    ),
    (
        "WE-0105",
        "wasm artifact not found after cargo build",
        "Check the package builds a binary (`[[bin]]` / src/main.rs) for wasm32-unknown-unknown and that -p names it.",
    ),
    (
        "WE-0106",
        "web shell (index.html) not found",
        "Pass --web <dir> containing index.html (default: spikes/bevy-web/web).",
    ),
    (
        "WE-0107",
        "workspace root not found",
        "Run inside the we repository (a Cargo.toml with [workspace]) or pass --root <dir>.",
    ),
    (
        "WE-0108",
        "wasm-bindgen failed",
        "Read `stderr`. Most often a version mismatch (see WE-0102) or a wasm built for the wrong target.",
    ),
    (
        "WE-0109",
        "wasm exceeds the brotli size budget",
        "Core budget is 6 MB brotli (goal C7). Trim features (bevy_log/tracing in release), run with --opt (wasm-opt), check the biggest crates with `twiggy top`.",
    ),
    (
        "WE-0110",
        "the page runs a wasm built from other engine sources than this dist claims",
        "`engine_rev` in the page report differs from dist/we-build.json (or is `mixed:` / `unstamped`): engine crates were reused from a target dir shared with another checkout, the wasm was built by plain cargo, or the browser served a cached page. Rebuild with `we build web` (it stamps WE_ENGINE_REV so cargo recompiles stale crates) and re-run; the numbers of this run are not from these sources.",
    ),
    (
        "WE-0111",
        "engine sources changed after this dist was built",
        "Warning: the engine crates' content stamp now differs from dist/we-build.json. The run measured the older build; run `we build web` again if the edit should be measured.",
    ),
    (
        "WE-0112",
        "llms-full.txt is stale or over the token budget",
        "llms-full.txt is generated from llms.txt, docs/agent-guide.md, the prelude sources, docs/errors.md and docs/formats/*.md. Run `we docs` at the engine root and commit llms-full.txt (CI runs `we docs --check`). Over 60k tokens (C9, chars/4): shorten the sources. A prelude name without a definition: the item moved out of the searched crates (see SRC_DIRS in crates/we-cli/src/docs.rs).",
    ),
    (
        "WE-0113",
        "Cargo.lock out of date (a dependency changed; `we build` uses --locked)",
        "Cargo.toml gained or changed a dependency (often a new `path = ..` crate) and `we build` never rewrites Cargo.lock on its own (--locked keeps builds reproducible). Run the command in `detail.fix` once in the game crate: `cargo update --workspace --offline` adds the new dependency without upgrading anything else (drop --offline if a crate is not in the local cache yet; on a machine with a crate mirror wrapper use it in place of cargo), then rebuild. Engine crates are reachable through `we` (`we::advanced`): a direct engine-crate dependency is rarely needed.",
    ),
    // --- serve ---
    (
        "WE-0200",
        "cannot bind the dev server port",
        "Another process holds the port. Pick another one in 4350-4359 with --port, or stop the old server (`lsof -i :<port>`).",
    ),
    (
        "WE-0201",
        "TLS certificate/key missing or invalid",
        "`we serve --https` needs a cert+key (default ~/.we-devcert/lan.crt + lan.key, signed by the dev CA installed on the phone). Pass --cert/--key or regenerate the LAN cert for the current IP.",
    ),
    (
        "WE-0202",
        "dist not found: nothing to serve",
        "Run `we build web` first (or pass --dist <dir>).",
    ),
    (
        "WE-0203",
        "LAN IP not covered by the TLS certificate",
        "The phone will reject https://<ip>. `we serve --https`/`we run` reissue the leaf automatically when ca.crt + ca.key sit next to it (see WE-0205 if that fails); for a custom --cert reissue it with subjectAltName=IP:<current ip> signed by the dev CA, or pass --host with a covered address.",
    ),
    (
        "WE-0204",
        "invalid snapshot upload",
        "POST /snapshot?pose=<name>&run=<id> with a PNG body (starts with the PNG signature).",
    ),
    (
        "WE-0205",
        "cannot reissue the dev TLS leaf for the current network",
        "`we serve --https` found that the leaf (~/.we-devcert/lan.crt) misses a current IP and tried to sign a new one with the dev CA (ca.crt + ca.key next to it) via openssl. Install openssl (`brew install openssl`, or set WE_OPENSSL=/path/to/openssl; /usr/bin/openssl also works), check the CA files are readable, or pass --host with an address the old cert covers.",
    ),
    // --- run / devices ---
    (
        "WE-0300",
        "unknown device name",
        "Use one of `we devices` names: mac-chrome, mac-safari, win-chrome (on Windows), iphone (or iphone:<name|udid>).",
    ),
    (
        "WE-0301",
        "device not found or not connected",
        "For iPhone: connect by cable or same Wi-Fi, unlock, Developer Mode on, trust this Mac; check `xcrun devicectl list devices`. A paired phone that only dropped off the network (locked, Wi-Fi asleep: `tunnel unavailable`) is waited for up to 45 s (`WE_DEVICE_WAIT_S`, 0 = no wait) while `we run` pokes its tunnel: unlock it and keep the screen on. For Mac browsers: install the app.",
    ),
    (
        "WE-0302",
        "timed out waiting for the final report",
        "The page never posted frame numbers. Look at `stages` (last stage reached) and `errors`. Common causes: WebGPU off (WE-0001), shader error (WE-0002/3), tab in background, device locked. Raise --timeout for cold iPhone starts (pipelines ~6 s).",
    ),
    (
        "WE-0303",
        "failed to open the page on the device",
        "Check the browser app exists (`we devices`) and the command in `cmd`. For iPhone the device must be unlocked and paired; run the printed devicectl command manually to see its error.",
    ),
    (
        "WE-0304",
        "LAN IP not detected",
        "iPhone runs need the Mac's LAN address. Connect to Wi-Fi/Ethernet or pass --host <ip-or-hostname>.",
    ),
    (
        "WE-0305",
        "run not found",
        "No reports for this run id in .we/runs/. List runs with `we report --list`; reports arrive only while `we serve`/`we run` is serving.",
    ),
    (
        "WE-0306",
        "devicectl unavailable",
        "Install Xcode (xcrun devicectl ships with Xcode 15+), then `sudo xcode-select -s /Applications/Xcode.app`.",
    ),
    (
        "WE-0307",
        "could not close the browser tab opened by the run",
        "Closing is best-effort and never fails the run. Chrome/Safari tabs are closed via AppleScript (osascript, 5 s timeout); Safari may need System Settings > Privacy & Security > Automation > (Terminal/your agent host) > Safari enabled. Close the tab by hand or pass --keep-open to skip closing.",
    ),
    (
        "WE-0308",
        "the browser never requested the page",
        "No `served` stage: the URL never reached the dev server. Mac: the browser did not open it (a modal dialog, a crashed or restoring Safari window, Safari not allowed to open URLs) - look at the browser, rerun with --keep-open; over https an untrusted dev CA shows an interstitial (Mac browsers only trust ~/.we-devcert/ca.crt if you add it to the keychain). iPhone: device locked or Safari not in front (unlock, rerun), wrong LAN IP/port (`we devices`), certificate not trusted (Settings > General > About > Certificate Trust Settings).",
    ),
    (
        "WE-0309",
        "the page was served but its JavaScript never reported",
        "index.html arrived but not even its inline `shell` beacon came back: scripts blocked or the page crashed before the first beacon. Open the URL with --keep-open and read the browser console (Safari: Develop menu; iPhone: Develop > <device>); check that dist/index.html is the `we new` shell (an old/custom shell may lack the beacons); try `?sw=0` and clear website data if a stale service worker controls the origin.",
    ),
    (
        "WE-0310",
        "the engine did not start after the page loaded",
        "The shell ran but Rust never reached `wasm-start` (stage `stall`, sent at 15 s and 45 s). `resources` lists what arrived (name, ms, bytes): a missing `*_bg.wasm`/`*.js` = wrong build or path in index.html; the wasm arrived = it is still compiling or the tab ran out of memory (iPhone: strip names with `we build web --release`, check the wasm size); `visible: hidden` = the tab/device is in the background.",
    ),
    (
        "WE-0311",
        "the device rejected the dev TLS certificate",
        "Safari aborted the TLS handshake (`.we/tls-errors.jsonl`: alert CertificateUnknown): the dev CA is not trusted on this device, so only origins (host:port) where someone tapped through the warning work. Fix once on the device: open https://<mac-ip>:<port>/__we/ca.crt, install the profile (Settings > General > VPN & Device Management), then Settings > General > About > Certificate Trust Settings > enable full trust for 'we dev farm local CA'. Meanwhile `we run` moves to a port that worked before on this device (`.we/device-origins.json`).",
    ),
    // --- agent interface ---
    (
        "WE-0400",
        "invalid arguments",
        "See `we help` or the MCP tool inputSchema for accepted arguments.",
    ),
    (
        "WE-0401",
        "unknown error code",
        "List all codes with `we errors` (or MCP we_errors without arguments).",
    ),
    // --- quality / budgets / governor (mirror of we_quality::codes::CODES) ---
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
    (
        "WE-0516",
        "Streaming page or full texture failed to load",
        "A page (`<mesh>.L<n>.weclp`) or full texture (`<tex>.full.wetex` and its KTX2) that `we build` wrote next to the asset is missing from dist or corrupt: rebuild with `we build web` (dist must come from one build), check the server serves every file in dist/assets; the asset keeps drawing at its coarser level. `we build web --no-stream` ships whole files instead.",
    ),
    // --- snapshots / visual regression (`we snapshot`) ---
    (
        "WE-0600",
        "Snapshot differs from the reference over the threshold",
        "Open `heatmap` (bright = different) next to `png` and `ref`. Same Mac + same browser engine is expected to be bit-identical (gate --max-mean 0.001); a real visual change you intended is blessed with `we snapshot --update-ref`; a cross-GPU comparison (Mac vs iPhone) needs a looser --max-mean/--max-p95 or per-device references (--ref <dir>).",
    ),
    (
        "WE-0601",
        "Reference image missing",
        "No `<ref>/<pose>.png` (default spikes/bevy-web/ref). Capture on the reference target and bless it: `we snapshot --device <d> --poses <p> --update-ref`, then commit the PNG.",
    ),
    (
        "WE-0602",
        "Snapshot size differs from the reference",
        "The capture size (page `?w=&h=` / native `--size`, default 640x360) differs from the reference. Capture at the reference size or re-bless with --update-ref.",
    ),
    (
        "WE-0603",
        "Timed out waiting for snapshots",
        "Not every pose POSTed its PNG to /snapshot. Look at `detail.run.stages`/`errors` (WebGPU off, shader error, unknown pose = page panic WE-0005), keep the tab in front, raise --timeout for cold starts (iPhone pipelines ~6 s per load).",
    ),
    (
        "WE-0604",
        "Native snapshot binary missing or failed",
        "Build it: `cargo build -p bevy-web-spike` (or --release), or pass --bin <path>. If it ran, read `stderr_tail` in the detail: an unknown pose or no GPU adapter are the usual causes.",
    ),
    (
        "WE-0605",
        "Snapshot PNG unreadable or not writable",
        "The captured or reference PNG could not be decoded (truncated upload, not a PNG) or the reference dir is not writable. Re-run the capture; check disk space and permissions of .we/snapshots and --ref.",
    ),
    // --- game runtime (`we` facade: crates/we) ---
    (
        "WE-0700",
        "Game asset failed to load",
        "The file is missing from web/assets/ (dist/assets/ after `we build web`) or is corrupt. Generate assets first (`sh tools/gen-assets.sh` in a `we new` project), then rebuild; paths are relative to web/assets/.",
    ),
    (
        "WE-0701",
        "Unknown pose",
        "Add the pose to PoseCatalog (`.pose(name, eye, target)` / `.ground_pose(..)`) or pass one of `known`; keep `[package.metadata.we] poses` in Cargo.toml in sync for `we snapshot`.",
    ),
    (
        "WE-0702",
        "Unknown device profile",
        "Use a built-in id: iphone-15, iphone-11, iphone-16e, mac-m1, desktop-mid, android-mid.",
    ),
    (
        "WE-0703",
        "Scene not ready (assets still loading)",
        "Assets did not finish loading: check the network tab / `we report --raw` for 404s, asset sizes (`we budget`), and that the asset server path matches web/assets.",
    ),
    (
        "WE-0704",
        "Snapshot capture failed in the page",
        "Screenshot readback failed; retry with a smaller ?w=&h=, check `we run` errors for GPU validation (WE-0006).",
    ),
    (
        "WE-0705",
        "reserved game crate name",
        "Pick another name: `we`, `bevy`, Rust's own crates and every package of the engine workspace are taken (`detail.reserved`). A game crate with the same name as an engine crate breaks the `we = { path = .. }` dependency graph. Try `<name>-game`; the folder and window title can still say anything.",
    ),
    (
        "WE-0706",
        "Pose eye inside a Collider (warning; moved out)",
        "Move the pose (or the tree/rock/wall) so the eye stands clear of every Collider: the tour and snapshots now shift the eye out by itself, but the view is not the one you wrote. Poses more than 3 m above the ground are not checked (colliders are vertical extrusions).",
    ),
    (
        "WE-0707",
        "Retired: PointLight shadows on cluster meshes (no longer emitted)",
        "Retired in ADR 0023: cluster meshes now cast into and receive PointLight (cube) shadows, so this warning is gone and the code is never reused. Shadowed point lights are budgeted per profile (governor knobs `point_shadows` = how many of the lamps nearest the camera keep shadows, `point_shadow_size` = cube face size); a static lamp with static casters is cached (no per-frame redraw).",
    ),
    (
        "WE-0708",
        "WePlugins::tune_quality made the device profile invalid",
        "Edit the profile with its helpers (`keep_last`, `min_fog`, `drop_knob`, `start_at`): they keep every rung degrading its knob. A hand-written `p.ladder` must lower one knob per rung, each rung below the previous value of that knob and inside `p.knobs` ranges; `detail` names the first bad rung.",
    ),
    (
        "WE-0709",
        "More fires than the effects budget draws (warning)",
        "Only the fires nearest the camera get flames, embers and smoke: 8 at effects quality high, 4 at medium, 2 at low (governor knob `effects`, `we run` -> `scene.weather {fires, fires_drawn, quality}`); the others keep their light. Spawn fewer `Fire`s at once (despawn or hide the far ones with `Visibility::Hidden`), or start the device higher with `tune_quality(|p, _| { p.start_effects(FogQuality::High); })` if its GPU budget allows.",
    ),
    (
        "WE-0710",
        "Character clip not found (warning)",
        "Use one of `known` (the animation names in the .glb), or add the clip when building the model: `we-cluster character body.gltf --clips library.glb --keep Idle_Loop,Walk_Loop,<clip> -o web/assets/hero.glb`. The character keeps its other clips; a missing locomotion clip leaves it in the rest pose for that state.",
    ),
    (
        "WE-0711",
        "Character model has no skeleton or no animation (warning; not drawn)",
        "`Character` needs a .glb with a skin and at least one animation whose joints sit under one root node. Build it with `we-cluster character <skinned body.gltf> --clips <animation library.glb> --keep Idle_Loop,Walk_Loop,Jog_Fwd_Loop,Jump_Loop -o web/assets/hero.glb` (a mesh without a skin or a library without the body's joint names fails there with \"skeleton mismatch\").",
    ),
    (
        "WE-0712",
        "Character used without the `character` feature (warning; not drawn)",
        "Turn the feature on in the game's Cargo.toml: `we = { path = \"..\", features = [\"character\"] }` (Bevy's glTF loader and animation graph: +0.32 MB brotli of wasm, docs/decisions/0033-character.md). Without it `ThirdPerson` still works and shows a capsule.",
    ),
    (
        "WE-0713",
        "BoneSocket bone not found (warning; not attached)",
        "Use one of `known` (the node names of the character's .glb: for the Quaternius rig `hand_r`, `hand_l`, `lowerarm_l`, `Head`, `spine_03`, ...). `BoneSocket::new(bone).offset(Transform)` places the entity in that bone's frame; the entity must be a child of the `Character` entity or name it with `.on(character)`.",
    ),
    (
        "WE-0714",
        "SoundFile does not play (warning)",
        "The file must be in web/assets/ (paths are relative to it, case matters) and in a format the browser decodes: mp3, m4a (aac) and wav play everywhere; ogg and opus do not play in every Safari. Convert: `ffmpeg -i in.ogg -b:a 128k out.mp3`. The game goes on without that sound.",
    ),
    (
        "WE-0715",
        "Saved game does not read (warning)",
        "The type changed since the save was written, or the data is damaged. Give new fields `#[serde(default)]` and do not rename or retype old ones (`#[serde(alias = \"old_name\")]`); for a new layout use a new slot name. `Saves::read` returned None and left the slot as it is; the next `write` replaces it.",
    ),
    (
        "WE-0716",
        "Saved game not written",
        "`detail` says why: QuotaExceededError = the site's storage is full (about 5 MB for all saves: save state, not meshes or images), SecurityError = the player switched site data off or uses a private window; slot names are letters, digits, - and _. The previous save is still there. Tell the player.",
    ),
    // --- physics (we-physics via the facade) ---
    (
        "WE-0900",
        "PhysMaterial field out of range",
        "Start from a preset and change one field: `PhysMaterial { stiffness: 0.5, ..PhysMaterial::JELLY }`. Ranges: density > 0 kg/m³, friction >= 0, restitution 0..=1, stiffness 0..=1 (1 = rigid), plasticity 0..=1, damping >= 0, drag >= 0.",
    ),
    (
        "WE-0901",
        "Body without a shape",
        "Body needs a shape: put it on an entity with `Mesh3d` (shape from the mesh) or add `Shape::Box(half)` / `Shape::Ball(r)` / `Shape::Capsule{..}` (ClusterMesh entities have no CPU mesh).",
    ),
    (
        "WE-0902",
        "Deformable or cloth without a CPU mesh",
        "Deformables and cloth deform a CPU mesh: spawn them with `Mesh3d(meshes.add(...))` (Cuboid, Sphere, Cylinder, Plane3d::default().mesh().subdivisions(16) for cloth). Use `Body::rigid()` for ClusterMesh/Shape-only bodies.",
    ),
    (
        "WE-0903",
        "Mesh too large for a deformable or cloth",
        "Cloth simulates every vertex: keep it <= 4096 vertices (Plane3d subdivisions <= 63). Deformable volumes embed any mesh but cap at 65536 vertices; use a lower-poly mesh or `Body::rigid()`.",
    ),
    (
        "WE-0904",
        "More deformables than the profile simulates (warning)",
        "The device profile allows fewer simultaneous deformables (`physics.max_deformables`, governor-lowered under load): the farthest ones keep their shape until a slot frees. Use `Body::rigid()` for bodies that need not bend, or raise the profile value.",
    ),
    (
        "WE-0905",
        "Physics step over its CPU budget at the deepest rung (warning)",
        "Physics exceeds its CPU budget even at the cheapest rung: fewer dynamic bodies, coarser deformables (`Body::soft().cells(2)`), smaller cloth, or freeze far bodies sooner (profile `physics.freeze_distance`).",
    ),
    (
        "WE-0906",
        "Body fell out of the world (warning)",
        "The body fell through the world: spawn it above the ground (`ground.height(x, z) + half height`), give the ground a collider (`Terrain` cluster mesh, a fixed `Body` or `Collider`), or raise its CCD (`Body::dynamic().fast()`).",
    ),
    (
        "WE-0907",
        "Deformable became unstable and was reset (warning)",
        "The deformable blew up (NaN or > 100 m/s) and was reset. Increase substeps (profile `physics.start.substeps`), lower stiffness slightly, avoid spawning it inside other colliders.",
    ),
    (
        "WE-0908",
        "Body mesh did not load",
        "The mesh asset of this Body never loaded: check the asset path (web/assets/) or create the mesh in code with `meshes.add(...)`.",
    ),
    // --- profile report (`we report --profile`) ---
    (
        "WE-1000",
        "Profile report: not ready for this device profile",
        "The verdict line says why: a failing budget (fix the first WE-05xx in `budget.failed_checks`: `we errors <code>`) and/or mean FLIP vs max quality over the C5 threshold (WE-1001). Re-run `we report --profile <id>` after the fix; on the real device drop --emulate.",
    ),
    (
        "WE-1001",
        "Mean FLIP vs max quality over the C5 threshold (0.15)",
        "The profile gives up too much picture. `substitutions[]` sorted by `flip.mean` names the most visible one: if `ms_saved` says it is cheap, raise that knob in the profile's start (or move it later in the ladder); otherwise make the scene cheaper (fewer instances/lights/shadow casters) so the governor need not go that deep. Open `flip.heatmaps` to see where it differs.",
    ),
    (
        "WE-1002",
        "Max-quality reference frame could not be captured",
        "The reference renders every knob at its best (resolution 1.0, 4096 shadows, 4 cascades, high fog and reflections, RGBA8 textures) on the Mac. `detail` holds the `we snapshot` error: a timeout usually means the scene is too heavy at max on this Mac (raise --timeout) or the page failed (fix that code first); --skip-flip gives the report without FLIP.",
    ),
    (
        "WE-1003",
        "A toggle measurement failed (partial report)",
        "One `we run`/`we snapshot` with a single knob toggled did not finish, so that substitution has `ms_saved` or `flip` null; the rest of the report stands. See `warnings[].detail` for the run's own WE code; re-run the report (often a covered/hidden browser window, WE-0302).",
    ),
    (
        "WE-1004",
        "Run has no governor state: cannot tell what the device substituted",
        "`--run`/device mode reads `governor.knobs` (and `physics.governor.knobs`) from the run's final report. The run must come from a `we` game (WePlugins) and must have finished (`ok: true`). Use the run id from `we run --device <dev> --query profile=<id>`, or --emulate for an estimate from the profile's start knobs.",
    ),
    (
        "WE-1005",
        "Nothing to measure: no build in dist",
        "`we report --profile` serves the current build: run `we build web` (inside the game crate) first, or pass --dist <dir> with index.html and the wasm.",
    ),
    (
        "WE-1006",
        "Profile report is an estimate (emulated, no device)",
        "Informational: --emulate ran desktop Chrome at the profile's panel resolution with its start knobs and no governor. Knob choice, bytes and FLIP are real; ms and p95 are the Mac's, not the phone's. For the real numbers run on the device: `we report --profile <id> --device iphone` (or `we run --device iphone --query profile=<id>` then `we report --profile <id> --run last`).",
    ),
    // --- release / shipping build (`we build web --release`) ---
    (
        "WE-0800",
        "Release build over the wasm size budget",
        "Release core (wasm + JS glue, brotli) is over the budget (6 MB, goal C7, or --profile's download.wasm_br_mb); `size` in the detail has raw/brotli/gzip. Fix in this order: (1) make sure wasm-opt ran (`size.wasm_opt` true; else WE-0801); (2) don't enable extra Bevy features in your game crate: depend on `we` only (its feature list is the measured one, docs/decisions/0010-release-build.md), check `cargo tree -e features -i bevy_internal --target wasm32-unknown-unknown`; (3) look for big generic code of your own (`twiggy top -n 30` on target/wasm32-unknown-unknown/release/<pkg>.wasm, names are kept there); (4) assets never count here: move data out of include_bytes! into web/assets.",
    ),
    (
        "WE-0801",
        "wasm-opt missing: release wasm not size-optimized",
        "binaryen's wasm-opt was not found, so the release wasm skipped `-Oz` and is ~15-25 % bigger than what ships; the size check runs on the unoptimized file. Install binaryen >= 116 (`brew install binaryen`, or `npm i binaryen` and set WE_WASM_OPT='npx --prefix <dir> wasm-opt'). `--no-opt` silences this on purpose.",
    ),
];

pub fn lookup(code: &str) -> Option<(&'static str, &'static str, &'static str)> {
    let c = code.trim().to_ascii_uppercase();
    REGISTRY.iter().copied().find(|(k, _, _)| *k == c)
}

pub fn hint(code: &str) -> &'static str {
    lookup(code).map(|e| e.2).unwrap_or("")
}

/// A failure with code, message and hint, plus optional structured detail.
#[derive(Debug, Clone)]
pub struct WeError {
    pub code: &'static str,
    pub message: String,
    pub hint: String,
    pub detail: Value,
}

impl WeError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        WeError {
            code,
            message: message.into(),
            hint: hint(code).to_string(),
            detail: Value::Null,
        }
    }
    pub fn detail(mut self, d: Value) -> Self {
        self.detail = d;
        self
    }
    pub fn to_json(&self) -> Value {
        let mut v = json!({ "code": self.code, "message": self.message, "hint": self.hint });
        if !self.detail.is_null() {
            v["detail"] = self.detail.clone();
        }
        v
    }
}

impl fmt::Display for WeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}\n  hint: {}", self.code, self.message, self.hint)
    }
}

impl std::error::Error for WeError {}

pub type WeResult<T> = Result<T, WeError>;

/// `we errors [code]` / MCP `we_errors`.
pub fn errors_json(code: Option<&str>) -> WeResult<Value> {
    match code {
        Some(c) => {
            let (k, t, h) =
                lookup(c).ok_or_else(|| WeError::new("WE-0401", format!("unknown code {c}")))?;
            Ok(json!({ "code": k, "title": t, "hint": h }))
        }
        None => Ok(Value::Array(
            REGISTRY
                .iter()
                .map(|(k, t, h)| json!({ "code": k, "title": t, "hint": h }))
                .collect(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_unique_and_documented() {
        let doc = include_str!("../../../docs/errors.md");
        let mut seen = std::collections::HashSet::new();
        for (k, _, h) in REGISTRY {
            assert!(seen.insert(*k), "duplicate {k}");
            assert!(!h.is_empty());
            assert!(doc.contains(k), "{k} missing in docs/errors.md");
        }
    }
}
