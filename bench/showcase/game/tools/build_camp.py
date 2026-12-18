#!/usr/bin/env python3
"""Merges the camp (props, fire ring, seats, plank hut, canoe) into one glTF, and writes the firewood bundle.

Usage: build_camp.py <assets-src> <out dir>   -> <out>/camp.gltf, <out>/firewood.gltf
One mesh, one primitive per material: the cluster builder turns it into a single LOD asset with one texture
array, instead of a dozen props each carrying its own copy of the kit's 2K trim sheets.
Positions used by the game (seat, lantern, colliders) are mirrored by hand in src/main.rs.
"""
import math
import os
import sys
from gltfkit import Scene, trs, mul
from world import height

src, out = sys.argv[1], sys.argv[2]
props = os.path.join(src, "quaternius/fantasy-props-megakit/Exports/glTF")
nature = os.path.join(src, "quaternius/stylized-nature-megakit/glTF")
planks = os.path.join(src, "polyhaven/textures/weathered_planks/weathered_planks_%s_2k.jpg")
kenney = os.path.join(src, "kenney/nature-kit/Models/GLTF format")

s = Scene()
s.material("bark", base=os.path.join(nature, "Bark_DeadTree.png"), normal=os.path.join(nature, "Bark_DeadTree_Normal.png"))
s.material("planks", base=planks % "diff", normal=planks % "nor_gl", orm=planks % "arm")
s.material("flat", color=(0.42, 0.27, 0.15, 1.0), roughness=0.85)


def prop(name, x, z, yaw=0.0, scale=1.0, y=0.0, parent=None, **kw):
    m = trs((x, y, z), yaw, scale, **kw)
    s.add_file(os.path.join(props, name + ".gltf"), mul(parent, m) if parent else m)


# fire ring: chunky stones around (0, 0); charred logs leaning together inside
for i in range(11):
    a = i / 11 * math.tau
    rock = os.path.join(nature, "Rock_Medium_%d.gltf" % (i % 3 + 1))
    s.add_file(rock, trs((math.cos(a) * 0.86, -0.02, math.sin(a) * 0.86), yaw=i * 77.0, s=0.13 + 0.03 * (i % 3)))
for i in range(6):
    a = i / 6 * math.tau + 0.3
    m = mul(trs((math.cos(a) * 0.2, 0.2, math.sin(a) * 0.2), yaw=-math.degrees(a)), trs(roll=140.0 if i % 2 else 152.0))
    s.cylinder("bark", 0.055, 0.8, m, sides=8, uv_per_m=1.5, cap="flat")

# seats: a bench south of the fire (the sit spot), a log to the west, a stool to the east
prop("Bench", 0.0, 2.2)
s.cylinder("bark", 0.27, 2.5, trs((-2.5, 0.25, 0.3), yaw=82.0), sides=16, uv_per_m=0.6, cap="flat", taper=0.9, wobble=0.03)
prop("Stool", 2.2, 1.0, yaw=20.0)
prop("Cauldron", 1.45, -0.8, scale=0.6)
prop("Bucket_Wooden_1", 2.7, -1.9, yaw=40.0)

# table with a mug and a pot
table = trs((-5.4, 0.0, 4.4), yaw=25.0)
s.add_file(os.path.join(props, "Table_Large.gltf"), table)
prop("Mug", 0.45, 0.1, y=0.81, yaw=50.0, parent=table)
prop("Mug", 0.1, -0.2, y=0.81, yaw=200.0, parent=table)
prop("Pot_1", -0.6, 0.05, y=0.83, parent=table)
prop("Stool", -4.6, 5.6, yaw=70.0)

# chopping block with an axe, a small wood pile
s.cylinder("bark", 0.33, 0.5, trs((-4.6, 0.25, -2.9), roll=90.0), sides=14, uv_per_m=0.6, cap="flat")
prop("Axe_Bronze", -4.55, -2.9, y=0.78, yaw=30.0, roll=-62.0, scale=1.1)
for i in range(7):
    row, col = (0, i) if i < 4 else (1, i - 4)
    s.cylinder("bark", 0.085, 0.62, trs((-6.0 + 0.02 * i, 0.085 + row * 0.15, -3.4 + (col + row * 0.5) * 0.18), yaw=8.0 * (i % 3)),
               sides=8, uv_per_m=1.5, cap="flat")

# plank lean-to (open front toward the fire), built in local space: front = -z
hut = trs((7.0, 0.0, 4.2), yaw=60.0)


def plank(size, at, **kw):
    s.box("planks", size, mul(hut, trs(at, **kw)), uv_per_m=0.55)


plank((3.5, 0.12, 2.7), (0.0, 0.2, 0.0))                 # deck
plank((3.5, 1.85, 0.08), (0.0, 1.18, 1.31))              # back wall
plank((0.08, 1.85, 2.7), (-1.71, 1.18, 0.0))             # side walls
plank((0.08, 1.85, 2.7), (1.71, 1.18, 0.0))
plank((4.0, 0.08, 3.5), (0.0, 2.46, -0.1), pitch=16.0)   # mono-pitch roof, high at the front
for x in (-1.68, 1.68):
    for z, h in ((-1.28, 2.75), (1.28, 2.05)):
        s.cylinder("bark", 0.075, h, mul(hut, trs((x, h / 2, z), roll=90.0)), sides=8, uv_per_m=0.8, cap="flat")
s.cylinder("bark", 0.07, 3.8, mul(hut, trs((0.0, 2.72, -1.28))), sides=8, uv_per_m=0.8, cap="flat")
prop("Bag", -0.9, 0.6, y=0.26, yaw=200.0, parent=hut)
prop("Crate_Wooden", 0.9, 0.55, y=0.26, yaw=12.0, scale=0.7, parent=hut)
prop("Lantern_Wall", -1.68, -1.36, y=1.35, yaw=180.0, scale=0.55, parent=hut)
prop("Barrel", 4.3, 7.4)
prop("Crate_Wooden", 5.1, 8.1, yaw=30.0, scale=0.8)

# canoe pulled up on the beach (the kit's is toy-sized: x4)
cx, cz = -4.5, -14.9
s.add_file(os.path.join(kenney, "canoe.glb"), trs((cx, height(cx, cz) + 0.12, cz), yaw=68.0, s=(3.0, 3.0, 3.6), roll=4.0),
           rename={"wood": "flat", "leafsFall": "planks"})

tris, mats = s.write(os.path.join(out, "camp.gltf"))
print("camp.gltf", tris, "triangles, materials:", ", ".join(mats))

w = Scene()
w.material("wood", color=(0.36, 0.24, 0.14, 1.0), roughness=0.9)
w.material("cut", color=(0.72, 0.56, 0.36, 1.0), roughness=0.8)
for i, (y, z, yaw) in enumerate(((0.06, -0.07, 4.0), (0.06, 0.07, -6.0), (0.165, 0.0, 12.0))):
    w.cylinder("wood", 0.06, 0.6, trs((0.0, y, z), yaw=yaw), sides=8, cap="cut")
tris, mats = w.write(os.path.join(out, "firewood.gltf"))
print("firewood.gltf", tris, "triangles")
