"""house.glb, chime.wav and music.wav for the mechanics stand (standard library only)."""
import json, math, struct, sys, wave

out = sys.argv[1]
# boxes: x0,y0,z0, x1,y1,z1. Outside 8 x 6 m, floors at 0.1 and 2.8, door to the south (+Z), stairs along the west wall
T, TOP = 0.2, 5.4
boxes = [(-4, -0.2, -3, 4, 0.1, 3)]
boxes += [(-4, 0.1, 3 - T, -0.55, TOP, 3), (0.55, 0.1, 3 - T, 4, TOP, 3), (-0.55, 2.2, 3 - T, 0.55, TOP, 3)]  # south, door 1.1 x 2.1
boxes += [(-4, 0.1, -3, 4, TOP, -3 + T), (-4, 0.1, -3 + T, -4 + T, TOP, 3 - T)]  # north, west
boxes += [(4 - T, 0.1, -3 + T, 4, 2.8, 3 - T), (4 - T, 2.8, -3 + T, 4, TOP, -0.6), (4 - T, 2.8, 0.6, 4, TOP, 3 - T), (4 - T, 4.9, -0.6, 4, TOP, 0.6)]  # east, door upstairs
boxes += [(-2.6, 2.6, -3 + T, 4 - T, 2.8, 3 - T), (-4 + T, 2.6, -3 + T, -2.6, 2.8, -2.0)]  # upper floor round the stairwell
n, rise, run = 14, 2.7 / 14, 0.28
boxes += [(-4 + T, 0.1, -2.0 + run * (n - 1 - i), -2.7, 0.1 + rise * (i + 1), -2.0 + run * (n - i)) for i in range(n)]

pos, nor, idx = [], [], []
for x0, y0, z0, x1, y1, z1 in boxes:
    lo, hi = (x0, y0, z0), (x1, y1, z1)
    for axis in range(3):
        u, v = (axis + 1) % 3, (axis + 2) % 3
        for side in (0, 1):
            b = len(pos)
            for du, dv in ((0, 0), (1, 0), (1, 1), (0, 1)):
                p = [0.0] * 3
                p[axis] = (lo, hi)[side][axis]
                p[u] = (lo, hi)[du][u]
                p[v] = (lo, hi)[dv][v]
                pos.append(p)
                nor.append([(2 * side - 1) if k == axis else 0 for k in range(3)])
            idx += [b, b + 1, b + 2, b, b + 2, b + 3] if side else [b, b + 2, b + 1, b, b + 3, b + 2]
blob = b"".join(struct.pack("<3f", *p) for p in pos) + b"".join(struct.pack("<3f", *p) for p in nor) + struct.pack(f"<{len(idx)}I", *idx)
v = len(pos) * 12
doc = {
    "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"mesh": 0, "name": "house"}],
    "materials": [{"pbrMetallicRoughness": {"baseColorFactor": [0.62, 0.55, 0.46, 1], "metallicFactor": 0, "roughnessFactor": 0.9}}],
    "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1}, "indices": 2, "material": 0}]}],
    "buffers": [{"byteLength": len(blob)}],
    "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": v}, {"buffer": 0, "byteOffset": v, "byteLength": v}, {"buffer": 0, "byteOffset": 2 * v, "byteLength": len(idx) * 4}],
    "accessors": [
        {"bufferView": 0, "componentType": 5126, "count": len(pos), "type": "VEC3", "min": [min(p[k] for p in pos) for k in range(3)], "max": [max(p[k] for p in pos) for k in range(3)]},
        {"bufferView": 1, "componentType": 5126, "count": len(pos), "type": "VEC3"},
        {"bufferView": 2, "componentType": 5125, "count": len(idx), "type": "SCALAR"},
    ],
}
js = json.dumps(doc).encode()
js += b" " * (-len(js) % 4)
with open(f"{out}/house.glb", "wb") as f:
    f.write(struct.pack("<4sII", b"glTF", 2, 28 + len(js) + len(blob)) + struct.pack("<I4s", len(js), b"JSON") + js + struct.pack("<I4s", len(blob), b"BIN\0") + blob)


def sound(name, seconds, f, rate=22050):
    with wave.open(f"{out}/{name}.wav", "wb") as w:
        w.setparams((1, 2, rate, 0, "NONE", ""))
        w.writeframes(b"".join(struct.pack("<h", int(30000 * max(-1, min(1, f(i / rate))))) for i in range(int(seconds * rate))))


tau = 2 * math.pi
sound("chime", 0.5, lambda t: 0.5 * math.exp(-7 * t) * (math.sin(tau * 880 * t) + 0.5 * math.sin(tau * 1320 * t)))
notes = [220, 262, 330, 262, 196, 247, 294, 247]
sound("music", 8.0, lambda t: 0.25 * math.sin(math.pi * (t % 1)) * (math.sin(tau * notes[int(t) % 8] * t) + 0.4 * math.sin(tau * notes[int(t) % 8] / 2 * t)))
