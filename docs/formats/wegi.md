# `.wegi` (version 1): baked indirect light of one room

Read by `crates/we-clusters-bevy/src/baked.rs`; decision [0037](../decisions/0037-baked-light.md). Written by an offline
path tracer; a working Blender (Cycles) script is `tools/light.py` of the game https://github.com/maxdevdoc/holodets.
Little-endian, no padding, nothing after the last block.

| field | type | meaning |
|---|---|---|
| magic, version | `"WEGI"`, u32 = 1 | |
| min, max | 2 × 3 f32 | the box the grid covers, world space |
| eye | 3 f32 | where the cubemap was taken |
| mean | f32 | mean luminance of the six irradiance values at `eye` |
| grid | 3 u32 | probes per axis, 2..=256; probe `i` sits at `min + (i + 0.5) / grid · (max − min)` |
| face, mips, small | 3 u32 | cubemap face (power of two, ≤ 1024), its mip count, diffuse cubemap face (≤ 64) |
| irradiance | 6 · x·y·z texels | blocks for surfaces facing +x −x +y −y +z −z; inside a block x runs fastest, then y, then z |
| specular | per face, all its mips | faces +x −x +y −y +z −z, GGX-prefiltered: mip `m` = perceptual roughness `m / (mips − 1)` |
| diffuse | 6 · small² texels | irradiance at `eye` as a cubemap, for Bevy's `EnvironmentMapLight` |

Texels are `Rgb9e5Ufloat` (u32). Irradiance is stored divided by π (what a white diffuse surface would show); all
values are in the scene's light units before exposure (cd/m² when lights are in lumens). Cubemap faces follow Bevy:
left-handed, sampled with a flipped z.
