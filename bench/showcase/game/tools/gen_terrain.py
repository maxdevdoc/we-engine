#!/usr/bin/env python3
"""Writes the terrain as glTF: a 1 m grid over the world, UVs tiling every 4 m. Usage: gen_terrain.py out.gltf"""
import sys
from gltfkit import Scene
from world import HALF, height

n = int(HALF * 2)
pos, nrm, uv, idx = [], [], [], []
for j in range(n + 1):
    z = -HALF + j
    for i in range(n + 1):
        x = -HALF + i
        pos.append((x, height(x, z), z))
        dx = height(x + 0.5, z) - height(x - 0.5, z)
        dz = height(x, z + 0.5) - height(x, z - 0.5)
        l = (dx * dx + 1.0 + dz * dz) ** 0.5
        nrm.append((-dx / l, 1.0 / l, -dz / l))
        uv.append((x / 4.0, z / 4.0))
for j in range(n):
    for i in range(n):
        a = j * (n + 1) + i
        idx += [a, a + n + 1, a + 1, a + 1, a + n + 1, a + n + 2]
s = Scene()
s.material("ground")
s.add_tris("ground", pos, nrm, uv, idx)
print(s.write(sys.argv[1]))
