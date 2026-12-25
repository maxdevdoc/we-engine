# Character spike: source assets

Source models, animations and textures of the character spike (a third-person
hero, his props, an enemy). Nothing here is committed as a binary: `tools/fetch-assets.sh` downloads everything into
`spikes/character/assets-src/` (git-ignored) and checks every file against `tools/assets.lock` (SHA-256 + size).

```sh
spikes/character/tools/fetch-assets.sh            # 583 MB of downloads, about twice that with the zips unpacked
spikes/character/tools/fetch-assets.sh --verify   # re-check what is on disk
python3 -I spikes/character/tools/inspect_gltf.py --clips spikes/character/assets-src/quaternius/universal-animation-library
```

**Every asset below is CC0 1.0** (public domain dedication, https://creativecommons.org/publicdomain/zero/1.0/):
no attribution is required and the files may be redistributed. Authors are credited anyway.

All numbers in this file (triangles, joints, clip lengths, texture sizes, bytes) were read from the downloaded
files with `tools/inspect_gltf.py` on 2026-12-17, not copied from the store pages. Triangle counts are the sum
over all primitives of the file. Where a store page claims something different, the file wins.

## Licenses and where they are stated

| Source | Author | License statement (quoted) | Stated at |
|---|---|---|---|
| Quaternius packs | Quaternius (Tomás Laulhé) | "Free to use in personal, educational and commercial projects. (CC0 License)" on each pack page; `License.txt` / `License_Standard.txt` inside each zip: "License: CC0 1.0 Universal (CC0 1.0) Public Domain Dedication" | https://quaternius.com/packs/universalanimationlibrary.html (same sentence on every pack page listed below), and the license file in each archive |
| Quaternius "Easy Enemy Pack" (January 2019), the `Spider` model as GLB from Poly Pizza | Quaternius (Tomás Laulhé) | Pack page: "License CC0" (linked to the CC0 deed) and "All in FBX, OBJ and Blend formats, free to use in personal and commercial projects."; the author's itch.io page: "FBX, OBJ and Blend formats and CC0 license."; the Poly Pizza model page (uploader account `Quaternius`): "Public Domain (CC0)" | https://quaternius.com/packs/easyenemy.html , https://quaternius.itch.io/animated-easy-enemies , https://poly.pizza/m/yRYJiAJyiM . No license file travels with the model: the author's itch.io zip has none and the GLB carries no license metadata |

The Quaternius archives are the free "Standard" tier of each pack (a subset of the paid "Source" tier); the
Standard tier itself is CC0 as quoted above. The downloads are anonymous: itch.io hands out a
short-lived signed URL per request, so the lock pins the itch.io upload id plus the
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
