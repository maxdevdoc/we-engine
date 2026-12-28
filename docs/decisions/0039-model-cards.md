# 0039. Far models are pictures (model cards), by default

Date: 2026-12-28. Status: accepted. Replaces the crown impostor for newly built models; old files still draw.

## Question
Only tree crowns had a far picture (one average colour, a square billboard); trunks, rocks and props stayed cluster
meshes to the horizon. The owner asked for what big open-world games do: every model remembers how it looks from all
sides, far copies are a flat card with the nearest picture, cut to the outline. On by default, no settings.

## Decision
- `we-cluster build` and `gen` bake a card for every model: 8x8 directions of the upper half-sphere, whole model, its
  own colours (factor x texture x vertex colour, alpha mask), normals, height, ambient occlusion (or where it glows). A model without materials (painted
  by the game) stores where its slots 0-2 are instead, and takes the colours of the game's material.
- Each picture has an outline of 8 strips (48 vertices): 0.31-0.54 of the square's area on the valley's trees and rocks.
- **A whole instance switches, on the CPU.** Cards are not clusters: the DAG and its cut are untouched, a far instance
  costs no GPU selection. While its atlas loads the far instance waits; if the atlas failed, the mesh stays.
- Switch: solid models when the picture's error is under 1 px, leaves when it is under the mesh's own coarsest error.
  Seen from below the horizon of the model, the mesh stays.
- No card: terrain (`--heightfield`), grass, `--no-impostor`, flat models (height under 5% of the width), models a card
  would replace under 64 triangles of. The CLI prints `card: ...` or `card: none (why)`.
- Coverage is hashed for leaves and a clean 0.5 edge for solids. Leaf normals that disagree darken the picture.

## Tried and dropped
- `frag_depth` per pixel: exact intersections, but it turns off early depth rejection, and every hidden card of a forest
  was shaded: GPU 17.5-17.9 ms, no better than the old engine's 17.3. An upright plane per card, drawn near to far: 15.4.
- Cards without the texture's ambient occlusion: trunks in the shade were visibly lighter than their meshes.
- Drawing far meshes until the atlas arrives: buffers grew for a load no later frame has, peak memory 222-227 MB.

## Measured
`spikes/valley` (golden hour), iPhone 11 (iOS Safari, 555x1005, `web-fast` build). "Before" is main at 0768c97 with the
same scene and its own assets, crown impostors included.

| | GPU p50, ms | frame p50, ms | triangles p50 | peak GPU memory, MB |
|---|---|---|---|---|
| 1500 trees, 700 rocks, `gov=0`: before | 17.0-17.6 | 19 | 156 k | 154-187 |
| same: cards | 15.1-15.6 | 17 | 30 k | 96-109 |
| 5000 trees, 2000 rocks, `gov=0`: before | 18.4, 18.5 | 21 | 247 k | 172, 186 |
| same: cards | 16.7-17.4 | 20 | 30 k | 99-118 |
| 1500 / 700, default governor: before | 16.7, 16.9 | 18, 19 | 163 k | 165, 176 |
| same: cards | 15.3-15.4 | 17 | 30 k | 105-107 |
| rocks only, `gov=0`: before / cards (one run each) | 10.8 / 10.9 | 17 / 17 | 73 k / 30 k | 77 / 81 |

So the gain is in forests: about 10% of GPU time and a third of the memory. Rocks alone gain nothing on this phone: the
cluster LOD already made them cheap. Triangles were not the bottleneck, pixels are. Mac Chrome and Mac Safari draw the
same picture. Not measured: other phones, Android, CPU cost above 7000 instances.

## Limits
- Models built before this need `we-cluster build` (or `gen`) again to get a card.
- Not for skinned characters and plain Bevy meshes (`Mesh3d`): they are not `.wecl`.
- Up close to the switch a tree card is a little grainier than the mesh, and thin branches lose contrast.
- Two more textures per model (about 1.4 MB each on the GPU at 128 px tiles).
- No reflections of the surroundings in a card beyond roughness/metallic averages; slots above 2 of a model painted by
  the game share the average.
- `?cards=0` turns cards off for a comparison, for example in `spikes/valley`.
