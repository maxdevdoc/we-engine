# boxes.txt -> one glTF binary per group (flat-shaded boxes: 24 vertices, 12 triangles each). Stdlib only.
import json, struct, sys, os
here = os.path.dirname(os.path.abspath(__file__))
out = sys.argv[1]
os.makedirs(out, exist_ok=True)
groups = {}
for line in open(os.path.join(here, '..', 'boxes.txt')):
    line = line.split('#')[0].split()
    if not line:
        continue
    groups.setdefault(line[0], []).append([float(x) for x in line[1:]])
FACES = [  # normal, 4 corners as (sx, sy, sz) in {0,1}, CCW seen from outside
    ((1, 0, 0), [(1, 0, 1), (1, 0, 0), (1, 1, 0), (1, 1, 1)]),
    ((-1, 0, 0), [(0, 0, 0), (0, 0, 1), (0, 1, 1), (0, 1, 0)]),
    ((0, 1, 0), [(0, 1, 1), (1, 1, 1), (1, 1, 0), (0, 1, 0)]),
    ((0, -1, 0), [(0, 0, 0), (1, 0, 0), (1, 0, 1), (0, 0, 1)]),
    ((0, 0, 1), [(0, 0, 1), (1, 0, 1), (1, 1, 1), (0, 1, 1)]),
    ((0, 0, -1), [(1, 0, 0), (0, 0, 0), (0, 1, 0), (1, 1, 0)]),
]
for name, boxes in groups.items():
    pos, nrm, uv, idx = [], [], [], []
    for b in boxes:
        lo, hi = b[:3], b[3:]
        for n, corners in FACES:
            base = len(pos)
            for c in corners:
                p = [lo[i] if c[i] == 0 else hi[i] for i in range(3)]
                pos.append(p)
                nrm.append(n)
                # world-scale planar uv (1 unit = 1 m)
                ax = [i for i in range(3) if n[i] == 0]
                uv.append([p[ax[0]], p[ax[1]]])
            idx += [base, base + 1, base + 2, base, base + 2, base + 3]
    bp = b''.join(struct.pack('<3f', *p) for p in pos)
    bn = b''.join(struct.pack('<3f', *n) for n in nrm)
    bu = b''.join(struct.pack('<2f', *u) for u in uv)
    bi = b''.join(struct.pack('<I', i) for i in idx)
    blob = bp + bn + bu + bi
    mn = [min(p[i] for p in pos) for i in range(3)]
    mx = [max(p[i] for p in pos) for i in range(3)]
    views = []
    off = 0
    for data, target in ((bp, 34962), (bn, 34962), (bu, 34962), (bi, 34963)):
        views.append({"buffer": 0, "byteOffset": off, "byteLength": len(data), "target": target})
        off += len(data)
    g = {
        "asset": {"version": "2.0"},
        "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2}, "indices": 3, "material": 0}]}],
        "materials": [{"pbrMetallicRoughness": {"baseColorFactor": [1, 1, 1, 1], "metallicFactor": 0, "roughnessFactor": 1}}],
        "buffers": [{"byteLength": len(blob)}],
        "bufferViews": views,
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": len(pos), "type": "VEC3", "min": mn, "max": mx},
            {"bufferView": 1, "componentType": 5126, "count": len(pos), "type": "VEC3"},
            {"bufferView": 2, "componentType": 5126, "count": len(pos), "type": "VEC2"},
            {"bufferView": 3, "componentType": 5125, "count": len(idx), "type": "SCALAR"},
        ],
    }
    js = json.dumps(g).encode()
    js += b' ' * (-len(js) % 4)
    blob += b'\0' * (-len(blob) % 4)
    data = struct.pack('<III', 0x46546C67, 2, 12 + 8 + len(js) + 8 + len(blob)) + struct.pack('<II', len(js), 0x4E4F534A) + js + struct.pack('<II', len(blob), 0x004E4942) + blob
    open(os.path.join(out, name + '.glb'), 'wb').write(data)
    print(name, len(boxes), 'boxes', len(idx) // 3, 'triangles')
