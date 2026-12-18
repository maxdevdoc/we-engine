# Showcase scene: source assets

Source models, animations and textures for the showcase scene (night lakeside forest camp, third-person
character, weather). Nothing here is committed as a binary: `tools/fetch-assets.sh` downloads everything into
`bench/showcase/assets-src/` (git-ignored) and checks every file against `tools/assets.lock` (SHA-256 + size).

```sh
bench/showcase/tools/fetch-assets.sh            # 899 MB of downloads, 1.7 GB on disk with the zips unpacked
bench/showcase/tools/fetch-assets.sh --verify   # re-check what is on disk
python3 -I bench/showcase/tools/inspect_gltf.py --clips bench/showcase/assets-src/quaternius/universal-animation-library
```

**Every asset below is CC0 1.0** (public domain dedication, https://creativecommons.org/publicdomain/zero/1.0/):
no attribution is required and the files may be redistributed. Authors are credited anyway.

All numbers in this file (triangles, joints, clip lengths, texture sizes, bytes) were read from the downloaded
files with `tools/inspect_gltf.py` on 2026-12-17, not copied from the store pages. Triangle counts are the sum
over all primitives of the file. Where a store page claims something different, the file wins (Poly Haven's API
lists `boulder_01` at 123,976 triangles; the glTF it serves has 66,122).

## Licenses and where they are stated

| Source | Author | License statement (quoted) | Stated at |
|---|---|---|---|
| Quaternius packs | Quaternius (Tomás Laulhé) | "Free to use in personal, educational and commercial projects. (CC0 License)" on each pack page; `License.txt` / `License_Standard.txt` inside each zip: "License: CC0 1.0 Universal (CC0 1.0) Public Domain Dedication" | https://quaternius.com/packs/universalanimationlibrary.html (same sentence on every pack page listed below), and the license file in each archive |
| Poly Haven | Poly Haven and the artists named per asset | "Our assets are all licensed as CC0, which is effectively Public Domain even in jurisdictions that do not support the Public Domain." ... "You can redistribute them, share them around, include them when sharing your own work, or even in a product you sell." | https://polyhaven.com/license |
| Kenney kits | Kenney (kenney.nl) | Pack page: "CC0 License" (linked to the CC0 deed); `License.txt` inside each zip: "License: (Creative Commons Zero, CC0) ... You can use this content for personal, educational, and commercial purposes." | https://kenney.nl/assets/survival-kit , https://kenney.nl/assets/nature-kit , and `License.txt` in each archive |
| Quaternius "Easy Enemy Pack" (January 2019), the `Spider` model as GLB from Poly Pizza | Quaternius (Tomás Laulhé) | Pack page: "License CC0" (linked to the CC0 deed) and "All in FBX, OBJ and Blend formats, free to use in personal and commercial projects."; the author's itch.io page: "FBX, OBJ and Blend formats and CC0 license."; the Poly Pizza model page (uploader account `Quaternius`): "Public Domain (CC0)" | https://quaternius.com/packs/easyenemy.html , https://quaternius.itch.io/animated-easy-enemies , https://poly.pizza/m/yRYJiAJyiM . No license file travels with the model: the author's itch.io zip has none and the GLB carries no license metadata |

The Quaternius archives are the free "Standard" tier of each pack (a subset of the paid "Source" tier); the
Standard tier itself is CC0 as quoted above. The downloads are anonymous: itch.io and kenney.nl hand out a
short-lived signed URL per request, so the lock pins the itch.io upload id / the Kenney asset slug plus the
SHA-256 of the archive.

## Character

One rig, 65 joints, shared by every file in this section: joint names and hierarchy are identical
(`Armature/root/pelvis/spine_01..03/neck_01/Head`, UE-style `upperarm_l`, `calf_r`, ...; checked by comparing
the skins of all files), so a clip from the animation library targets the outfit and the base body by name.

| Asset | Source URL | Format | Triangles | Textures | Rig / clips | Download |
|---|---|---|---|---|---|---|
| Universal Animation Library (Standard): `UAL1_Standard.glb` (in place) and `UAL1_Standard_RM.glb` (root motion) | https://quaternius.com/packs/universalanimationlibrary.html (itch upload 17958403) | GLB | 13,744 (mannequin mesh, 2 materials) | none (flat materials) | 65 joints, 43 clips, 66.2 s, 30 fps, linear, T/R/S on every joint (195 channels per clip) | 15.9 MB zip |
| Universal Animation Library 2 (Standard): `UAL2_Standard.glb`, `UAL2_Standard_RM.glb`, `Mannequin_F.glb` | https://quaternius.com/packs/universalanimationlibrary2.html (itch upload 17958478) | GLB | 13,744 (male mannequin), 14,612 (female mannequin, no clips) | none | same rig, 43 more clips, 73.2 s | 18.7 MB zip |
| Modular Character Outfits - Fantasy (Standard): `Outfits/Male_Ranger.gltf` (chosen), also `Male_Peasant`, `Female_Ranger`, `Female_Peasant` and 27 separate parts | https://quaternius.com/packs/modularcharacteroutfitsfantasy.html (itch upload 21360543) | glTF + .bin + PNG | Male_Ranger 26,082 (9 meshes: hood, body, belts, pauldron, arms with hands, bracers, legs, boots, kneepads); Male_Peasant 8,520; Female_Ranger 22,712; Female_Peasant 13,072 | per outfit 3 x PNG 4096x4096: base colour, normal, ORM | skinned to the 65-joint rig, no clips; one morph target `Size` | 268.9 MB zip |
| Universal Base Characters (Standard): `Superhero_Male_FullBody.gltf`, `Superhero_Female_FullBody.gltf`, 8 hair/beard/eyebrow meshes | https://quaternius.com/packs/universalbasecharacters.html (itch upload 15861669) | glTF + .bin + PNG | male 14,318 (body 3 primitives: skin, eyes, hair); female 15,060; hair pieces 830-3,284 | skin base colour / normal / roughness PNG 2048x2048, hair base colour / normal PNG 2048x2048, eye PNG 256x256 | skinned to the 65-joint rig, no clips | 129.0 MB zip |

### Clips (name, seconds), read from the GLB files

`UAL1_Standard.glb`: A_TPose 2.50, Crouch_Fwd_Loop 2.00, Crouch_Idle_Loop 2.93, Dance_Loop 1.00, Death01 2.40,
Driving_Loop 1.67, Fixing_Kneeling 5.20, Hit_Chest 0.33, Hit_Head 0.43, **Idle_Loop 2.50**, Idle_Talking_Loop 2.93,
Idle_Torch_Loop 1.27, Interact 2.00, **Jog_Fwd_Loop 0.93**, **Jump_Land 1.27**, **Jump_Loop 2.50**,
**Jump_Start 1.33**, PickUp_Table 0.83, Pistol_Aim_Down 0.17, Pistol_Aim_Neutral 0.17, Pistol_Aim_Up 0.17,
Pistol_Idle_Loop 1.67, Pistol_Reload 1.67, Pistol_Shoot 0.63, Punch_Cross 1.00, Punch_Jab 0.87, Push_Loop 2.67,
Roll 1.47, **Sitting_Enter 1.30**, **Sitting_Exit 1.03**, **Sitting_Idle_Loop 1.67**, Sitting_Talking_Loop 2.93,
Spell_Simple_Enter 0.53, Spell_Simple_Exit 0.43, Spell_Simple_Idle_Loop 2.10, Spell_Simple_Shoot 0.50,
**Sprint_Loop 0.67**, Swim_Fwd_Loop 1.33, Swim_Idle_Loop 3.33, Sword_Attack 1.53, Sword_Idle 1.67,
Walk_Formal_Loop 1.33, **Walk_Loop 1.33**.

`UAL2_Standard.glb`: A_TPose 2.50, Chest_Open 1.37, ClimbUp_1m 0.67, Consume 1.33, Farm_Harvest 2.50,
Farm_PlantSeed 2.77, Farm_Watering 3.80, Hit_Knockback 0.83, Idle_FoldArms_Loop 2.50, **Idle_Lantern_Loop 2.50**,
Idle_No_Loop 2.50, Idle_Rail_Call 2.50, Idle_Rail_Loop 2.50, Idle_Shield_Break 1.07, Idle_Shield_Loop 2.50,
Idle_TalkingPhone_Loop 2.93, LayToIdle 1.53, Melee_Hook 0.47, Melee_Hook_Rec 0.60, NinjaJump_Idle_Loop 2.00,
NinjaJump_Land 1.27, NinjaJump_Start 0.97, OverhandThrow 1.33, Shield_Dash 1.10, Shield_OneShot 0.83,
Slide_Exit 0.50, Slide_Loop 2.00, Slide_Start 0.83, Sword_Block 1.23, Sword_Dash 1.57, Sword_Heavy_Combo 4.33,
Sword_Regular_A 0.43, Sword_Regular_A_Rec 0.97, Sword_Regular_B 0.53, Sword_Regular_B_Rec 1.03,
Sword_Regular_C 2.00, Sword_Regular_Combo 3.00, **TreeChopping_Loop 0.97**, **Walk_Carry_Loop 2.00**, Yes 2.50,
Zombie_Idle_Loop 1.33, Zombie_Scratch 1.80, Zombie_Walk_Fwd_Loop 1.33.

The `_RM` files hold the same clips with the travel on the `root` joint (Walk_Loop 1.3 m, Jog_Fwd_Loop 5.0 m,
Sprint_Loop 5.5 m per loop); in the plain files `root` does not move.

### What it takes to put the character together

Read from the files; none of this has been run in the engine yet.

- **The outfits have no head.** `Male_Ranger.gltf` carries clothes, boots, hood and hands; the head comes from
  `Superhero_Male_FullBody.gltf` (the pack's own README: "When using the clothing, only the head of the model is
  required. Using the full body will result in clipping."). The free tier ships only the full body, so the body
  primitive has to be cut down to the triangles weighted to `Head`/`neck_01` (a few lines over JOINTS_0/WEIGHTS_0,
  or Blender) and drawn on the same skeleton as the outfit.
- **Rest poses differ slightly** between the mannequin (the clips' reference), the outfit and the base body: up to
  7.1 cm in joint translation (outfit vs mannequin), 4.6 cm (base body vs mannequin). The clips animate translation
  on every joint, so playing them unchanged pulls the outfit to mannequin proportions; keeping translation only for
  `root`/`pelvis` and rotation for the rest avoids it.
- **Two image URIs in the base-character glTF point at files that are not in the archive**:
  `T_Hair_1_Normal_png.png` and `T_Eye_Normal_png.png` (the files present are `T_Hair_1_Normal.png` and
  `T_Eye_Normal.png`). Fix the URIs (or copy the files) before loading, otherwise the loader reports missing images.
- Outfit textures are 4096x4096 PNG (base colour 6.8-9.9 MB, normal 12.7-14.2 MB each): downscale to 1024 or 2048
  when converting to KTX2.
- All character materials are opaque and double-sided; no extensions are required.
- Ignore the `Legacy/` folder of the outfits archive: those glTF files reference textures that are not next to
  them (and one part carries a stray `Jog_Fwd_Loop` clip). Use `Exports/glTF (Godot-Unreal)/Outfits/`.

## Weapons (from the Fantasy Props MegaKit already listed under the Quaternius kits)

| Asset | File | Triangles | Materials / textures | Geometry |
|---|---|---|---|---|
| Bronze sword | `fantasy-props-megakit/Exports/glTF/Sword_Bronze.gltf` | 1,540 | 1 (`MI_Trim_Props_Vertex`), base colour / normal / ORM PNG 2048x2048 (shared trim sheet) | 1.13 m long, blade along +Y to y = 0.92, grip y = -0.14..0.00, pommel to y = -0.21, identity node transform |
| Wooden round shield | `fantasy-props-megakit/Exports/glTF/Shield_Wooden.gltf` | 1,404 | 3 (wood, metal rim and boss, handle), 9 PNG 2048x2048 | 0.62 m across in the XY plane, front (boss) toward +Z, handle bar along Y at the origin |

Both carry `COLOR_0` vertex colours that tint the trim sheets in the author's engines; `we-cluster prop` drops them
(position, normal, UV 0 only), so the metal parts come out in the sheet's untinted colour.

## Enemies

| Asset | Source URL | Format | Triangles | Textures | Rig / clips | Download |
|---|---|---|---|---|---|---|
| Spider, from the Quaternius "Easy Enemy Pack" (January 2019): `quaternius-easy-enemy/Spider.glb` | https://poly.pizza/m/yRYJiAJyiM (file `https://static.poly.pizza/4259fbdb-afb5-4d40-9108-363625dd6b6e.glb`); pack page https://quaternius.com/packs/easyenemy.html | GLB (written by FBX2glTF v0.9.7) | 2,712 (one mesh, 2 primitives: body 1,944, eyes 768) | none: 2 flat-colour materials (near-black body, dark red eyes; metallic 0.4, roughness 0.42), no UVs, no vertex colours | one skin, 39 joints; 5 clips, 7.5 s, 24 fps, linear, rotation on most joints, translation only on `Body` and the 8 foot joints, no scale channels | 0.4 MB |

Clips (name, seconds), read from the GLB: `SpiderArmature|Spider_Walk` 0.83, `SpiderArmature|Spider_Attack` 0.75,
`SpiderArmature|Spider_Death` 1.04, `SpiderArmature|Spider_Idle` 4.17, `SpiderArmature|Spider_Jump` 0.71. All are in
place: the `Root` joint has no channel (`Body` moves only vertically and a little along Z in the attack; in
`Spider_Death` it ends 0.2 units below the ground plane). There is no run clip.

Runs in the engine (`spikes/character`, `we-cluster character Spider.glb --clips Spider.glb`: the tool drops the
`SpiderArmature|` prefix, so the clips are `Spider_Walk`, ...; drawn at scale 0.22 = 1.3 m across). The rest is
read from the file.

- **Why this file and not the author's archive**: the pack as Quaternius distributes it (itch.io upload 1254673,
  3.1 MB, and the Google Drive folder linked from the pack page) holds only FBX, OBJ and Blend. The GLB on Poly
  Pizza is an FBX conversion published under the `Quaternius` account there; its triangle count (2,712) and the two
  material colours match `Spider.obj` / `Spider.mtl` of the itch.io zip, and `Spider.fbx` there names the same
  five takes (as `HumanArmature|Spider_Walk`, ...; the GLB says `SpiderArmature|...`). The lock pins the GLB by a
  plain URL on `static.poly.pizza` (no signed link).
- **Scale 100 and a -90 degree X rotation sit on the nodes**: `SpiderArmature` and the mesh node `Cube` both carry
  `scale [100, 100, 100]` and rotation `[-0.7071, 0, 0, 0.7071]`; the vertex data is Z-up and about 0.06 units
  wide. With the node transforms applied the spider is 5.9 wide (X), 1.9 high (Y), 5.3 long (Z) in glTF units,
  feet at Y = 0: it has to be scaled down for a scene in metres (x 0.1 gives a 0.6 m spider).
- **It faces +Z**: the vertices weighted to `Head` and the eye primitive are on the +Z side, `Abdomen` on -Z.
- Joints: `Root`, `Body`, `Thorax`, `Head`, `Abdomen`, 8 legs of 3 joints (`FrontLeg.L`, `FrontLeg2.L`,
  `FrontLeg3.L`, `MidFrontLeg*`, `MidBackLeg*`, `BackLeg*`, `.L`/`.R`), 8 foot joints (`FrontFoot.L`, ...; the
  right front one is named `FrontFoot2.R`) and `PoleTarget.L`/`.R`. The foot joints are children of `Root`, not of
  the legs, and the mesh is weighted to them; the pole targets carry no weights. The clips are baked (no IK needed).
- Materials are opaque and single-sided; no extensions are used.

## Environment: Poly Haven models (photoscanned / PBR, 1k texture variant)

Layout: `assets-src/polyhaven/models/<id>/<id>_1k.gltf` + `<id>.bin` + `textures/*.jpg`. Textures are JPEG
1024x1024: base colour, normal (OpenGL), ARM (AO/roughness/metallic) per material. Asset page:
`https://polyhaven.com/a/<id>`; file URLs come from `https://api.polyhaven.com/files/<id>` (`gltf` / `1k`). None is
rigged or animated.

| id | Author(s) | Triangles | Materials / textures | Download |
|---|---|---|---|---|
| fir_sapling | Rob Tuytel, Rico Cilliers | 433,021 | 2 / 6 x 1024 | 25.4 MB |
| pine_sapling_small | Rob Tuytel, Rico Cilliers | 398,144 | 2 / 6 x 1024 | 21.9 MB |
| boulder_01 | Rico Cilliers | 66,122 | 1 / 3 x 1024 | 5.8 MB |
| rock_moss_set_01 | Kless Gyzen | 63,127 | 1 / 3 x 1024 | 1.9 MB |
| rock_moss_set_02 | Kless Gyzen | 57,647 | 1 / 3 x 1024 | 1.9 MB |
| rock_07 | Jenelle van Heerden | 14,844 | 1 / 3 x 1024 | 2.2 MB |
| stone_01 | Dario Barresi, Rico Cilliers | 53,520 | 1 / 3 x 1024 | 3.7 MB |
| tree_stump_01 | Rob Tuytel | 41,046 | 1 / 3 x 1024 | 3.9 MB |
| tree_stump_02 | Rob Tuytel | 62,345 | 1 / 3 x 1024 | 4.5 MB |
| dead_tree_trunk (fallen log) | Rob Tuytel | 101,802 | 1 / 3 x 1024 | 4.8 MB |
| dead_tree_trunk_02 | Jenelle van Heerden, Rico Cilliers | 83,128 | 1 / 3 x 1024 | 4.9 MB |
| dry_branches_medium_01 (firewood, deadfall) | Rico Cilliers | 16,803 | 1 / 3 x 1024 | 3.3 MB |
| pine_roots | Rob Tuytel | 162,693 | 2 / 6 x 1024 | 9.7 MB |
| fern_02 | Rob Tuytel, Rico Cilliers | 6,232 | 1 / 3 x 1024 | 1.1 MB |
| moss_01 | Rob Tuytel | 204 | 1 / 3 x 1024 | 0.9 MB |
| stone_fire_pit (campfire ring) | Sebastian Platen | 3,887 | 1 / 3 x 1024 | 2.5 MB |
| wooden_lantern_01 | James Ray Cock | 8,321 | 2 / 6 x 1024 | 3.8 MB |
| Lantern_01 | Rajil Jose Macatangay | 33,902 | 2 / 4 x 1024 | 1.4 MB |
| wooden_crate_01 | James Ray Cock | 6,576 | 1 / 3 x 1024 | 2.3 MB |
| hatchet | James Ray Cock, Ulan Cabanilla | 5,250 | 1 / 3 x 1024 | 2.0 MB |
| wooden_axe | Ulan Cabanilla | 3,348 | 1 / 3 x 1024 | 2.0 MB |
| wooden_picnic_table (table with benches) | Ulan Cabanilla | 10,210 | 2 / 6 x 1024 | 4.3 MB |
| folding_wooden_stool | Ulan Cabanilla | 6,324 | 1 / 3 x 1024 | 2.3 MB |
| pot_enamel_01 | Kuutti Siitonen | 11,416 | 1 / 3 x 1024 | 1.7 MB |
| modified_thermos | Alex Weber | 11,576 | 1 / 3 x 1024 | 2.3 MB |
| vintage_flashlight | Omar M. El-Safy | 10,562 | 2 / 4 x 1024 | 1.8 MB |

Optional glTF extensions used (none required): `KHR_materials_specular` + `KHR_materials_ior` (fir_sapling,
pine_sapling_small, moss_01), `KHR_materials_transmission` (Lantern_01 glass), `KHR_materials_clearcoat` +
`KHR_materials_specular` (vintage_flashlight). Non-opaque materials: `fern_02` and the
twigs of `pine_sapling_small` are alpha-masked (cutoff 0.5); `moss_01` and the glass of `Lantern_01`,
`wooden_lantern_01`, `vintage_flashlight` are alpha-blended; everything else is opaque (the needles of `fir_sapling`
are geometry). The two saplings are the heavy ones (about 0.4 M triangles each): near-camera hero trees for the
cluster-LOD path, not the forest mass.

## Environment: Poly Haven tiling PBR textures (2k)

Layout: `assets-src/polyhaven/textures/<id>/<id>_{diff,nor_gl,arm}_2k.jpg`, JPEG 2048x2048 each (base colour,
OpenGL normal, AO/roughness/metallic packed). Asset page: `https://polyhaven.com/a/<id>`.

| id | Use | Author(s) | Download (3 maps) |
|---|---|---|---|
| forest_ground_04 | pine-forest floor | Rob Tuytel, Rico Cilliers | 13.2 MB |
| brown_mud_leaves_01 | wet ground, paths, rain | Rob Tuytel | 13.9 MB |
| snow_02 | snow cover | Rob Tuytel | 6.5 MB |
| pine_bark | trunks, logs | Dimitrios Savva | 10.9 MB |
| mossy_rock | cliffs, large rocks | Rob Tuytel | 12.4 MB |
| river_small_rocks | lake shore | Rob Tuytel, Rico Cilliers | 12.3 MB |
| weathered_planks | dock, cabin walls | Dario Barresi, Dimitrios Savva | 7.9 MB |

## Environment: Quaternius kits (stylized, hand-painted PBR; same style as the character)

| Asset | Source URL | Format | Triangles | Textures | Download |
|---|---|---|---|---|---|
| Stylized Nature MegaKit (Standard), 68 models: `Pine_1..5` (conifers), `CommonTree_1..5`, `DeadTree_1..5`, `TwistedTree_1..5`, `Rock_Medium_1..3`, pebbles, rock paths, bushes, fern, grass, mushrooms, flowers | https://quaternius.com/packs/stylizednaturemegakit.html (itch upload 11055123) | glTF + .bin + PNG (also FBX, OBJ) | Pine_1 3,947; Pine_2 3,648; Pine_3 4,964; Pine_4 3,370; Pine_5 1,646; Rock_Medium 244-522; whole kit 148,947 over 68 files, largest 10,104 | shared atlases, PNG 512-2048 (bark base colour + normal 2048x2048, leaf cards with alpha) | 104.1 MB zip |
| Fantasy Props MegaKit (Standard), 94 models, among them `Bag` (858), `Pouch_Large` (730), `Bench` (404), `Stool` (152), `Crate_Wooden` (1,576), `Chest_Wood` (2,546), `Barrel` (824), `Bucket_Wooden_1` (976), `Cauldron` (2,020), `Mug` (268), `Lantern_Wall` (2,822), `Torch_Metal` (970), `Axe_Bronze` (826), `Rope_1` (1,748), `Table_Large` (986) | https://quaternius.com/packs/fantasypropsmegakit.html (itch upload 13887750) | glTF + .bin + PNG (also FBX, OBJ) | whole kit 121,603 over 94 files, largest 5,738 | per material base colour / normal / ORM, PNG 2048x2048 (two files reference one 4096x4096 map) | 150.2 MB zip |

Not rigged or animated, except `Chest_Wood.gltf` (3 joints; clips Chest_Open 0.63 s, Chest_Close 0.50 s, Chest_Opened 0.33 s,
Chest_Closed 0.33 s). Tree leaves, grass and flowers in the nature kit are alpha-masked cards.

## Environment: Kenney kits (low-poly, flat colour; stand-ins for what nobody else offers under CC0)

| Asset | Source URL | Format | Triangles | Textures | Download |
|---|---|---|---|---|---|
| Survival Kit 2.0, 80 models: `tent`, `tent-canvas`, `tent-canvas-half`, `bedroll`, `bedroll-packed`, `campfire-pit` (305), `campfire-stand`, `campfire-fishing-stand`, `structure*` (plank hut pieces), `tree-log`, `signpost`, tools, boxes, barrels | https://kenney.nl/assets/survival-kit | GLB (also FBX, OBJ) | tent 124; tent-canvas 148; bedroll 144; whole kit 12,665 over 80 files, largest 758 | one shared colour-palette PNG 512x512, embedded; uses `KHR_texture_transform` (optional) | 1.9 MB zip |
| Nature Kit, 329 models: `canoe` (200), `canoe_paddle` (32), `tent_detailedOpen` (232), `tent_detailedClosed` (228), `tent_smallOpen` (224), `campfire_stones` (264), `campfire_logs` (112), `log_stack` (184), `bridge_wood*` (dock pieces), `bed_floor`, stumps, logs | https://kenney.nl/assets/nature-kit | GLB (also OBJ, STL) | whole kit 36,311 over 329 files, largest 720 | none: vertex/material colours only, materials flagged `KHR_materials_unlit` (give them a lit material on import) | 10.5 MB zip |

Neither kit is rigged. The only animation is in the Survival Kit's `chest.glb` (node clips `open` 0.3 s, `close` 1.0 s,
`open-close` 2.0 s). Nature Kit materials are single-sided.

## Gaps

- **Log cabin**: no CC0/CC-BY cabin with a verifiable license statement on the author's own page and an anonymous
  download was found. Stand-ins in this set: Kenney tents and `structure*` plank-hut pieces; the Poly Haven
  `weathered_planks` and `pine_bark` textures are here so a simple cabin can be modelled from boxes and cylinders.
  Quaternius "Medieval Village MegaKit" (CC0, 153 MB, modular timber/plaster walls and roofs) is the next thing to
  try; it is not in the lock.
- **Realistic full-grown conifer**: Poly Haven `fir_tree_01` (7.85 M triangles, 487 MB as glTF) and `pine_tree_01`
  (17.4 M triangles) per its API were left out as too heavy to fetch by default; the set has two photoscanned
  saplings (about 0.4 M triangles) and five stylized pines (1.6-5.0 k triangles).
- **Backpack / boat / dock**: only stylized or low-poly versions (Quaternius `Bag`, Kenney `canoe`,
  `bridge_wood*`). Nothing photoreal.
- **Sitting on the ground by a fire**: `Sitting_Idle_Loop` is a seated pose with enter/exit clips (it wants a log,
  bench or stool under the character); `Crouch_Idle_Loop` and `Fixing_Kneeling` are the ground-level alternatives.
- **Styles are mixed**: Poly Haven is photoscanned, Quaternius is stylized hand-painted, Kenney is flat low-poly.
  At night the first two sit together acceptably on paper; nothing has been rendered in the engine yet.

Not usable (license): Mixamo characters and clips, Sketchfab downloads (account required, per-model licenses),
Unity/Unreal marketplace content.
