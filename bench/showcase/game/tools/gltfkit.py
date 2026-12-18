"""Tiny glTF 2.0 reader/merger/writer (pure Python, no dependencies) for tools/gen-assets.sh.

Reads static meshes from .gltf/.glb files, places them with a transform, adds generated boxes and
cylinders, and writes ONE .gltf + .bin with one primitive per material (images copied next to it).
Only what the camp needs: POSITION, NORMAL, TEXCOORD_0, COLOR_0, indices; node TRS/matrix hierarchy.
"""
import json
import math
import os
import shutil
import struct

FMT = {5120: "b", 5121: "B", 5122: "h", 5123: "H", 5125: "I", 5126: "f"}
NCOMP = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT4": 16}
NORM = {5121: 255.0, 5123: 65535.0, 5120: 127.0, 5122: 32767.0}


def load(path):
    """Return (doc, [buffer bytes], base dir)."""
    base = os.path.dirname(path)
    with open(path, "rb") as f:
        data = f.read()
    if data[:4] == b"glTF":
        pos, doc, blob = 12, None, None
        while pos < len(data):
            clen, ctype = struct.unpack_from("<II", data, pos)
            chunk = data[pos + 8:pos + 8 + clen]
            pos += 8 + clen
            if ctype == 0x4E4F534A:
                doc = json.loads(chunk.decode("utf-8"))
            elif blob is None:
                blob = chunk
        return doc, [blob], base
    doc = json.loads(data.decode("utf-8"))
    bufs = []
    for b in doc.get("buffers", []):
        with open(os.path.join(base, b["uri"]), "rb") as f:
            bufs.append(f.read())
    return doc, bufs, base


def accessor(doc, bufs, idx):
    """Accessor -> list of tuples (floats for normalized integer types)."""
    a = doc["accessors"][idx]
    bv = doc["bufferViews"][a["bufferView"]]
    n = NCOMP[a["type"]]
    fmt = FMT[a["componentType"]]
    size = struct.calcsize(fmt) * n
    stride = bv.get("byteStride") or size
    off = bv.get("byteOffset", 0) + a.get("byteOffset", 0)
    buf = bufs[bv["buffer"]]
    out = []
    st = struct.Struct("<" + fmt * n)
    for i in range(a["count"]):
        out.append(st.unpack_from(buf, off + i * stride))
    if a.get("normalized") and a["componentType"] in NORM:
        k = NORM[a["componentType"]]
        out = [tuple(c / k for c in v) for v in out]
    return out


# ---- 4x4 matrices, row-major lists of 16 -------------------------------------------------------
def ident():
    return [1.0, 0, 0, 0, 0, 1.0, 0, 0, 0, 0, 1.0, 0, 0, 0, 0, 1.0]


def mul(a, b):
    return [sum(a[r * 4 + k] * b[k * 4 + c] for k in range(4)) for r in range(4) for c in range(4)]


def trs(t=(0, 0, 0), yaw=0.0, s=1.0, pitch=0.0, roll=0.0):
    """Scale, then roll (Z), pitch (X), yaw (Y), then translate. Angles in degrees."""
    def rot(axis, deg):
        c, sn = math.cos(math.radians(deg)), math.sin(math.radians(deg))
        if axis == "y":
            return [c, 0, sn, 0, 0, 1, 0, 0, -sn, 0, c, 0, 0, 0, 0, 1]
        if axis == "x":
            return [1, 0, 0, 0, 0, c, -sn, 0, 0, sn, c, 0, 0, 0, 0, 1]
        return [c, -sn, 0, 0, sn, c, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]
    sx, sy, sz = (s, s, s) if isinstance(s, (int, float)) else s
    m = [sx, 0, 0, 0, 0, sy, 0, 0, 0, 0, sz, 0, 0, 0, 0, 1.0]
    m = mul(rot("z", roll), m)
    m = mul(rot("x", pitch), m)
    m = mul(rot("y", yaw), m)
    m[3], m[7], m[11] = t
    return m


def node_matrix(node):
    if "matrix" in node:
        c = node["matrix"]  # column-major
        return [c[r + 4 * col] for r in range(4) for col in range(4)]
    t = node.get("translation", [0, 0, 0])
    x, y, z, w = node.get("rotation", [0, 0, 0, 1])
    s = node.get("scale", [1, 1, 1])
    r = [1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w),
         2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w),
         2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y)]
    return [r[0] * s[0], r[1] * s[1], r[2] * s[2], t[0], r[3] * s[0], r[4] * s[1], r[5] * s[2], t[1],
            r[6] * s[0], r[7] * s[1], r[8] * s[2], t[2], 0, 0, 0, 1.0]


def xf_point(m, p):
    return (m[0] * p[0] + m[1] * p[1] + m[2] * p[2] + m[3], m[4] * p[0] + m[5] * p[1] + m[6] * p[2] + m[7],
            m[8] * p[0] + m[9] * p[1] + m[10] * p[2] + m[11])


def xf_dir(m, d):
    v = (m[0] * d[0] + m[1] * d[1] + m[2] * d[2], m[4] * d[0] + m[5] * d[1] + m[6] * d[2],
         m[8] * d[0] + m[9] * d[1] + m[10] * d[2])
    l = math.sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]) or 1.0
    return (v[0] / l, v[1] / l, v[2] / l)


class Scene:
    """Collects triangles per material and writes one glTF."""

    def __init__(self):
        self.buckets = {}   # material name -> dict(pos, nrm, uv, col, idx, has_col)
        self.materials = {}  # name -> glTF material dict with image paths in "_img" {slot: abs path}
        self._cache = {}

    def bucket(self, name):
        if name not in self.buckets:
            self.buckets[name] = {"pos": [], "nrm": [], "uv": [], "col": [], "idx": [], "has_col": False}
        return self.buckets[name]

    def material(self, name, base=None, normal=None, orm=None, color=(1, 1, 1, 1), roughness=1.0, metallic=0.0,
                 alpha_mask=None, double_sided=False):
        """Declare a material by image paths (for generated geometry)."""
        m = {"name": name, "pbrMetallicRoughness": {"baseColorFactor": list(color), "roughnessFactor": roughness,
                                                    "metallicFactor": metallic}, "doubleSided": double_sided}
        if alpha_mask is not None:
            m["alphaMode"], m["alphaCutoff"] = "MASK", alpha_mask
        self.materials[name] = (m, {"base": base, "normal": normal, "orm": orm})

    def add_file(self, path, m=None, rename=None, only=None):
        """Append every mesh of a glTF file, transformed by `m`. `rename`: {source material: bucket name}."""
        m = m or ident()
        if path not in self._cache:
            self._cache[path] = load(path)
        doc, bufs, base = self._cache[path]

        def img(tex_ref):
            if tex_ref is None:
                return None
            src = doc["textures"][tex_ref["index"]].get("source")
            uri = doc["images"][src].get("uri") if src is not None else None
            return os.path.join(base, uri) if uri and not uri.startswith("data:") else None

        def visit(ni, parent):
            node = doc["nodes"][ni]
            world = mul(parent, node_matrix(node))
            if "mesh" in node:
                for prim in doc["meshes"][node["mesh"]]["primitives"]:
                    mat = doc["materials"][prim["material"]] if "material" in prim else {"name": "default"}
                    name = mat.get("name", "mat")
                    if only and name not in only:
                        continue
                    name = (rename or {}).get(name, name)
                    if name not in self.materials:
                        pbr = mat.get("pbrMetallicRoughness", {})
                        g = {"name": name, "doubleSided": mat.get("doubleSided", False),
                             "pbrMetallicRoughness": {"baseColorFactor": pbr.get("baseColorFactor", [1, 1, 1, 1]),
                                                      "roughnessFactor": pbr.get("roughnessFactor", 1.0),
                                                      "metallicFactor": pbr.get("metallicFactor", 1.0)}}
                        if mat.get("alphaMode") == "MASK":
                            g["alphaMode"], g["alphaCutoff"] = "MASK", mat.get("alphaCutoff", 0.5)
                        self.materials[name] = (g, {"base": img(pbr.get("baseColorTexture")),
                                                    "normal": img(mat.get("normalTexture")),
                                                    "orm": img(pbr.get("metallicRoughnessTexture"))})
                    b = self.bucket(name)
                    at = prim["attributes"]
                    pos = accessor(doc, bufs, at["POSITION"])
                    nrm = accessor(doc, bufs, at["NORMAL"]) if "NORMAL" in at else [(0, 1, 0)] * len(pos)
                    uv = accessor(doc, bufs, at["TEXCOORD_0"]) if "TEXCOORD_0" in at else [(0, 0)] * len(pos)
                    col = accessor(doc, bufs, at["COLOR_0"]) if "COLOR_0" in at else None
                    idx = [i[0] for i in accessor(doc, bufs, prim["indices"])] if "indices" in prim else list(range(len(pos)))
                    first = len(b["pos"])
                    b["pos"] += [xf_point(world, p) for p in pos]
                    b["nrm"] += [xf_dir(world, n) for n in nrm]
                    b["uv"] += [(u[0], u[1]) for u in uv]
                    if col is not None:
                        b["has_col"] = True
                        b["col"] += [(c[0], c[1], c[2], c[3] if len(c) > 3 else 1.0) for c in col]
                    else:
                        b["col"] += [(1.0, 1.0, 1.0, 1.0)] * len(pos)
                    b["idx"] += [first + i for i in idx]
            for c in node.get("children", []):
                visit(c, world)

        scene = doc["scenes"][doc.get("scene", 0)]
        for ni in scene["nodes"]:
            visit(ni, m)

    def add_tris(self, name, pos, nrm, uv, idx, m=None):
        m = m or ident()
        b = self.bucket(name)
        first = len(b["pos"])
        b["pos"] += [xf_point(m, p) for p in pos]
        b["nrm"] += [xf_dir(m, n) for n in nrm]
        b["uv"] += uv
        b["col"] += [(1.0, 1.0, 1.0, 1.0)] * len(pos)
        b["idx"] += [first + i for i in idx]

    def box(self, name, size, m=None, uv_per_m=1.0):
        """Axis-aligned box centred on the origin, UVs in metres x `uv_per_m` (planks run along U)."""
        hx, hy, hz = size[0] / 2, size[1] / 2, size[2] / 2
        faces = [((1, 0, 0), (0, 0, -1), (0, 1, 0), hx, hz, hy), ((-1, 0, 0), (0, 0, 1), (0, 1, 0), hx, hz, hy),
                 ((0, 1, 0), (1, 0, 0), (0, 0, -1), hy, hx, hz), ((0, -1, 0), (1, 0, 0), (0, 0, 1), hy, hx, hz),
                 ((0, 0, 1), (1, 0, 0), (0, 1, 0), hz, hx, hy), ((0, 0, -1), (-1, 0, 0), (0, 1, 0), hz, hx, hy)]
        pos, nrm, uv, idx = [], [], [], []
        for n, u, v, d, hu, hv in faces:
            f = len(pos)
            for su, sv in ((-1, -1), (1, -1), (1, 1), (-1, 1)):
                pos.append(tuple(n[i] * d + u[i] * hu * su + v[i] * hv * sv for i in range(3)))
                nrm.append(n)
                uv.append(((su * hu + hu) * uv_per_m, (hv - sv * hv) * uv_per_m))
            idx += [f, f + 1, f + 2, f, f + 2, f + 3]
        self.add_tris(name, pos, nrm, uv, idx, m)

    def cylinder(self, name, radius, length, m=None, sides=14, uv_per_m=1.0, cap=None, taper=1.0, wobble=0.0):
        """Cylinder along local X, centred; `cap` = material of the end discs (default: same)."""
        pos, nrm, uv, idx = [], [], [], []
        rings = 5
        for r in range(rings + 1):
            x = (r / rings - 0.5) * length
            rad = radius * (1.0 + (taper - 1.0) * r / rings) * (1.0 + wobble * math.sin(r * 2.1))
            for s in range(sides + 1):
                a = s / sides * math.tau
                pos.append((x, math.cos(a) * rad, math.sin(a) * rad))
                nrm.append((0, math.cos(a), math.sin(a)))
                uv.append((x * uv_per_m, s / sides * max(1.0, round(radius * math.tau * uv_per_m))))
        for r in range(rings):
            for s in range(sides):
                a, b = r * (sides + 1) + s, (r + 1) * (sides + 1) + s
                idx += [a, a + 1, b, b, a + 1, b + 1]
        self.add_tris(name, pos, nrm, uv, idx, m)
        pos, nrm, uv, idx = [], [], [], []
        for sign, rad in ((-1, radius), (1, radius * taper * (1.0 + wobble * math.sin(rings * 2.1)))):
            c = len(pos)
            pos.append((sign * length / 2, 0, 0)); nrm.append((sign, 0, 0)); uv.append((0.5, 0.5))
            for s in range(sides + 1):
                a = s / sides * math.tau
                pos.append((sign * length / 2, math.cos(a) * rad, math.sin(a) * rad))
                nrm.append((sign, 0, 0))
                uv.append((0.5 + 0.5 * math.cos(a), 0.5 + 0.5 * math.sin(a)))
            for s in range(sides):
                idx += [c, c + 1 + s, c + 2 + s] if sign < 0 else [c, c + 2 + s, c + 1 + s]
        self.add_tris(cap or name, pos, nrm, uv, idx, m)

    def write(self, path):
        """Write `path` (.gltf) + .bin; images are copied next to it."""
        out_dir = os.path.dirname(path)
        os.makedirs(out_dir, exist_ok=True)
        blob = bytearray()
        views, accs, prims, mats, images, textures = [], [], [], [], [], []
        img_index = {}

        def view(data, target=None):
            while len(blob) % 4:
                blob.append(0)
            v = {"buffer": 0, "byteOffset": len(blob), "byteLength": len(data)}
            if target:
                v["target"] = target
            blob.extend(data)
            views.append(v)
            return len(views) - 1

        def tex(p):
            if p is None:
                return None
            if p not in img_index:
                name = os.path.basename(p)
                dst = os.path.join(out_dir, name)
                if os.path.abspath(p) != os.path.abspath(dst):
                    shutil.copyfile(p, dst)
                images.append({"uri": name})
                textures.append({"source": len(images) - 1})
                img_index[p] = len(textures) - 1
            return {"index": img_index[p]}

        tris = 0
        for name, b in self.buckets.items():
            if not b["idx"]:
                continue
            g, imgs = self.materials[name]
            g = json.loads(json.dumps(g))
            t = tex(imgs["base"])
            if t:
                g["pbrMetallicRoughness"]["baseColorTexture"] = t
            t = tex(imgs["normal"])
            if t:
                g["normalTexture"] = t
            t = tex(imgs["orm"])
            if t:
                g["pbrMetallicRoughness"]["metallicRoughnessTexture"] = t
                g["occlusionTexture"] = t
            mats.append(g)
            n = len(b["pos"])
            lo = [min(p[i] for p in b["pos"]) for i in range(3)]
            hi = [max(p[i] for p in b["pos"]) for i in range(3)]
            attrs = {}
            v = view(b"".join(struct.pack("<3f", *p) for p in b["pos"]), 34962)
            accs.append({"bufferView": v, "componentType": 5126, "count": n, "type": "VEC3", "min": lo, "max": hi})
            attrs["POSITION"] = len(accs) - 1
            v = view(b"".join(struct.pack("<3f", *p) for p in b["nrm"]), 34962)
            accs.append({"bufferView": v, "componentType": 5126, "count": n, "type": "VEC3"})
            attrs["NORMAL"] = len(accs) - 1
            v = view(b"".join(struct.pack("<2f", *p) for p in b["uv"]), 34962)
            accs.append({"bufferView": v, "componentType": 5126, "count": n, "type": "VEC2"})
            attrs["TEXCOORD_0"] = len(accs) - 1
            if b["has_col"]:
                v = view(b"".join(struct.pack("<4f", *p) for p in b["col"]), 34962)
                accs.append({"bufferView": v, "componentType": 5126, "count": n, "type": "VEC4"})
                attrs["COLOR_0"] = len(accs) - 1
            v = view(struct.pack("<%dI" % len(b["idx"]), *b["idx"]), 34963)
            accs.append({"bufferView": v, "componentType": 5125, "count": len(b["idx"]), "type": "SCALAR"})
            prims.append({"attributes": attrs, "indices": len(accs) - 1, "material": len(mats) - 1})
            tris += len(b["idx"]) // 3
        stem = os.path.splitext(os.path.basename(path))[0]
        doc = {"asset": {"version": "2.0", "generator": "night-camp gltfkit"}, "scene": 0, "scenes": [{"nodes": [0]}],
               "nodes": [{"mesh": 0, "name": stem}], "meshes": [{"name": stem, "primitives": prims}],
               "materials": mats, "accessors": accs, "bufferViews": views,
               "buffers": [{"uri": stem + ".bin", "byteLength": len(blob)}]}
        if images:
            doc["images"], doc["textures"] = images, textures
        with open(os.path.join(out_dir, stem + ".bin"), "wb") as f:
            f.write(blob)
        with open(path, "w") as f:
            json.dump(doc, f)
        return tris, [m["name"] for m in mats]
