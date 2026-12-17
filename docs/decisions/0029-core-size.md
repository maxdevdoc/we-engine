# 0029. Release core 4.44 → 4.10 MB brotli: one tonemapping LUT, no sprites, one ocean material

Date: 2026-12-17. Status: accepted. Goal C7 (core = wasm + JS glue, brotli; working budget 6 MB since ADR 0015,
the roadmap's original figure is 4 MB).

## Measured
`examples/walker-template`, `we build web --release --opt` (wasm-opt 132, brotli q11), Mac M1 Pro, bytes:

| step | wasm after wasm-opt | **core brotli** | Δ |
|---|---|---|---|
| main `c774907` | 20 777 840 | **4 442 785** | |
| Bevy `tonemapping_luts` off, the Tony McMapface LUT from `we-compat` | 20 454 902 | 4 267 569 | −175 KB |
| `bevy_sprite` + `bevy_sprite_render` off, upscale by `we_quality::blit` | 19 436 348 | 4 135 185 | −132 KB |
| one `OceanMaterial` for sea, sky and spray; `wasm-opt --low-memory-unused` | 19 089 251 | **4 101 092** | −34 KB |

Total −341 693 bytes (−7.7 %); the core is 68.4 % of the 6 MB budget and 101 KB over the old 4 MB figure.

## What changed
1. **One LUT.** Bevy's `tonemapping_luts` feature embeds three zstd KTX2 LUTs (Tony McMapface 354 KB, Blender
   Filmic 309 KB, AgX 18 KB). The engine tonemaps with Tony only. The feature is off in the workspace Bevy;
   `we_compat::lut::TonyLutPlugin` (added by `WeCompatPlugin`, which every app already adds before
   `DefaultPlugins`) inserts `TonemappingLuts` first, and Bevy's `TonemappingPlugin` keeps an existing one. The
   LUT file is Bevy's, copied unchanged (`crates/we-compat/assets/`). `Tonemapping::AgX` and `BlenderFilmic` now
   sample a 1x1 placeholder: use Tony (default) or a LUT-free method. With the feature off Bevy logs a false
   "requires the `tonemapping_luts` feature" error per tonemapping pipeline; `WePlugins` turns that one log
   target off (`bevy_core_pipeline::tonemapping=off`).
2. **No sprites.** The only use of `bevy_sprite(_render)` was one `Sprite` stretching the scaled image over the
   window (and the snapshot preview). `we_quality::blit::BlitPresent` on the 2D camera does it with one
   fullscreen triangle in `Core2d`, like `taa_present` (`blit.wgsl`, naga-validated in a test). `Camera2d` itself
   is in `bevy_core_pipeline` and stays.
3. **One ocean material.** `OceanMaterial`, `SkyMaterial` and `SprayMaterial` had the same fields and shader and
   differed in entry points and alpha mode: now one type with `OceanKind` as its bind-group data key. Each
   `MaterialPlugin<M>` is ~200 KB of wasm before wasm-opt (twiggy: every name mentioning the type).
4. `wasm-opt --low-memory-unused` (−20 KB measured alone): valid because Rust's wasm32 layout never addresses the
   first 1024 bytes. `--converge` and an extra `--gufa -Oz` gave −19 and −18 KB each for 2x the wasm-opt time: not
   taken.

## Checks
- Mac Chrome, walker-template release, pose `start`: the direct snapshot and the one through the blit pass
  (`?scale=1&upscale=off`) against the snapshot taken after step 1 (LUT change only): FLIP mean
  0.0003 / 0.0004. The LUT bytes and sampler are Bevy's own, so step 1 was checked by eye, not by FLIP against main.
- `spikes/ocean` (sea, sky, spray on the merged material), Mac Chrome, 3 poses against the committed references:
  FLIP mean 0.04-0.10; by eye the frames match and differ in wave phase. Main was not rebuilt to tell whether the
  references already differed by that much.
- Mac Safari 26 and Chrome with `?upscale=off&scale=0.7` (blit path) on `spikes/ocean`: `errors: []`, frame
  17.0 / 18.0 ms and 8.4 / 9.2 ms. Not run on the iPhone yet.

## What is left in the core (twiggy on the pre-opt wasm, share of code)
`bevy_reflect` impls ~22 %, `bevy_ecs` monomorphised systems ~26 %, physics (rapier, parry) 4.5 % (optional:
`default-features = false`), `wgsl_parse` 4 %, `erased_serde` 4.6 %, `ron` 2.5 %, gamepad code 1.1 % (pulled in by
`bevy_input_focus` defaults through `bevy_winit`). The remaining custom materials (`WaterExt`, `LitExt`,
`SurfaceExt`) are ~150-240 KB pre-opt each; merging them means one bind-group layout for different shaders and was
not tried. The Tony LUT itself is 354 KB that brotli cannot shrink.
