#!/usr/bin/env python3
"""Procedural glTF (.glb) sources for this game: log cabin with interior, fallen logs, stumps, grass clumps,
ferns. Standard library only; deterministic. Output goes to <out_dir>/*.glb, then tools/gen-assets.sh turns
each into a cluster-LOD .wecl with `we-cluster build`. Everything here is generated in code (CC0).

Units: metres, Y up. Each mesh is a list of primitives (one per material slot, slot = material index).
"""
import json, math, os, random, struct, sys

# ---------------------------------------------------------------------------------------------- mesh builder

class Mesh:
    def __init__(self, slots):
        # slots: list of (name, rgba, extras or None)
        self.slots = slots
        self.parts = [dict(p=[], n=[], uv=[], c=[], i=[]) for _ in slots]

    def tri_count(self):
        return sum(len(p["i"]) // 3 for p in self.parts)

    def add(self, slot, pos, nrm, uv, col, idx):
        part = self.parts[slot]
        base = len(part["p"])
        part["p"] += pos
        part["n"] += nrm
        part["uv"] += uv
        part["c"] += col
        part["i"] += [base + k for k in idx]

    # ---- primitives -------------------------------------------------------------------------------------
    def box(self, slot, center, size, rot=None, col=(1, 1, 1, 1), uvs=1.0):
        """Axis box (optionally rotated by a 3x3 row-major matrix), box-mapped UVs in metres * uvs."""
        cx, cy, cz = center
        hx, hy, hz = size[0] / 2, size[1] / 2, size[2] / 2
        faces = [  # normal, u axis, v axis
            ((1, 0, 0), (0, 0, -1), (0, 1, 0)), ((-1, 0, 0), (0, 0, 1), (0, 1, 0)),
            ((0, 1, 0), (1, 0, 0), (0, 0, -1)), ((0, -1, 0), (1, 0, 0), (0, 0, 1)),
            ((0, 0, 1), (1, 0, 0), (0, 1, 0)), ((0, 0, -1), (-1, 0, 0), (0, 1, 0)),
        ]
        h = (hx, hy, hz)
        for n, u, v in faces:
            pos, nrm, uv, cl = [], [], [], []
            for su, sv in ((-1, -1), (1, -1), (1, 1), (-1, 1)):
                lp = [n[k] * h[k] + su * u[k] * h[k] + sv * v[k] * h[k] for k in range(3)]
                wn = n
                if rot:
                    lp = mat_mul(rot, lp)
                    wn = mat_mul(rot, n)
                pos.append((cx + lp[0], cy + lp[1], cz + lp[2]))
                nrm.append(tuple(wn))
                du = sum(abs(u[k]) * h[k] for k in range(3))
                dv = sum(abs(v[k]) * h[k] for k in range(3))
                ou = sum(u[k] * center[k] for k in range(3))
                ov = sum(v[k] * center[k] for k in range(3))
                uv.append(((ou + su * du) * uvs, (ov + sv * dv) * uvs))
                cl.append(col)
            self.add(slot, pos, nrm, uv, cl, [0, 1, 2, 0, 2, 3])

    def tube(self, slot, a, b, radius_fn, seg_r, seg_l, col_fn=None, uv_scale=(1.0, 1.0), cap_slot=None, caps=True, cap_col=None):
        """Generalised cylinder from a to b; radius_fn(t, angle) -> r. Caps (flat discs) at both ends."""
        ax = [b[k] - a[k] for k in range(3)]
        length = math.sqrt(sum(x * x for x in ax))
        d = [x / length for x in ax]
        up = (0, 1, 0) if abs(d[1]) < 0.9 else (1, 0, 0)
        e1 = norm(cross(d, up))
        e2 = cross(d, e1)
        pos, nrm, uv, cl, idx = [], [], [], [], []
        circ = 2 * math.pi * radius_fn(0.5, 0.0)
        for j in range(seg_l + 1):
            t = j / seg_l
            c = [a[k] + ax[k] * t for k in range(3)]
            for i in range(seg_r + 1):
                ang = 2 * math.pi * i / seg_r
                r = radius_fn(t, ang)
                # normal from finite differences of the radius around and along
                dr_a = (radius_fn(t, ang + 0.01) - radius_fn(t, ang - 0.01)) / 0.02
                dr_t = (radius_fn(min(1, t + 0.01), ang) - radius_fn(max(0, t - 0.01), ang)) / (0.02 * length)
                ca, sa = math.cos(ang), math.sin(ang)
                radial = [e1[k] * ca + e2[k] * sa for k in range(3)]
                tang = [-e1[k] * sa + e2[k] * ca for k in range(3)]
                p = [c[k] + radial[k] * r for k in range(3)]
                n = [radial[k] - tang[k] * dr_a / max(r, 1e-4) - d[k] * dr_t for k in range(3)]
                pos.append(tuple(p))
                nrm.append(tuple(norm(n)))
                uv.append((i / seg_r * circ * uv_scale[0], t * length * uv_scale[1]))
                cl.append(col_fn(t, ang) if col_fn else (1, 1, 1, 1))
        w = seg_r + 1
        for j in range(seg_l):
            for i in range(seg_r):
                q0, q1 = j * w + i, j * w + i + 1
                q2, q3 = q1 + w, q0 + w
                idx += [q0, q1, q2, q0, q2, q3]
        self.add(slot, pos, nrm, uv, cl, idx)
        if caps:
            for t, sgn in ((0.0, -1), (1.0, 1)):
                c = [a[k] + ax[k] * t for k in range(3)]
                n = [d[k] * sgn for k in range(3)]
                pos, nrm, uv, cl, idx = [tuple(c)], [tuple(n)], [(0.5, 0.5)], [cap_col or (1, 1, 1, 1)], []
                rings = 3
                for rr in range(1, rings + 1):
                    for i in range(seg_r):
                        ang = 2 * math.pi * i / seg_r
                        r = radius_fn(t, ang) * rr / rings
                        ca, sa = math.cos(ang), math.sin(ang)
                        p = [c[k] + (e1[k] * ca + e2[k] * sa) * r for k in range(3)]
                        pos.append(tuple(p))
                        nrm.append(tuple(n))
                        uv.append((0.5 + ca * r * 2, 0.5 + sa * r * 2))
                        shade = 0.75 + 0.25 * math.cos(rr * 3.1 + (ang * 0.3))
                        cc = cap_col or (1, 1, 1, 1)
                        cl.append((cc[0] * shade, cc[1] * shade, cc[2] * shade, 1))
                for i in range(seg_r):
                    i1 = (i + 1) % seg_r
                    tri = [0, 1 + i, 1 + i1]
                    idx += tri if sgn > 0 else [tri[0], tri[2], tri[1]]
                for rr in range(1, rings):
                    o0, o1 = 1 + (rr - 1) * seg_r, 1 + rr * seg_r
                    for i in range(seg_r):
                        i1 = (i + 1) % seg_r
                        quad = [o0 + i, o1 + i, o1 + i1, o0 + i, o1 + i1, o0 + i1]
                        if sgn < 0:
                            quad = [quad[0], quad[2], quad[1], quad[3], quad[5], quad[4]]
                        idx += quad
                # orientation check: tube winding is CCW seen from outside with radial normals
                self.add(cap_slot if cap_slot is not None else slot, pos, nrm, uv, cl, idx)

    def blade(self, slot, base, direction, height, width, bend, segs, col_root, col_tip):
        """A curved grass blade (two-sided by material), tapered strip."""
        pos, nrm, uv, cl, idx = [], [], [], [], []
        dx, dz = direction
        side = (-dz, dx)
        for s in range(segs + 1):
            t = s / segs
            y = height * t
            off = bend * t * t
            cx = base[0] + dx * off
            cz = base[2] + dz * off
            w = width * (1 - t) ** 0.8 * 0.5 + 0.002
            for k, sg in enumerate((-1, 1)):
                pos.append((cx + side[0] * w * sg, base[1] + y, cz + side[1] * w * sg))
                # normal: perpendicular to the strip, tilted toward the bend
                slope = 2 * bend * t / max(height, 1e-3)
                n = norm((dx * -1 + 0.0, slope + 0.6, dz * -1))
                nrm.append(n)
                uv.append((0.5 + 0.5 * sg, t))
                c = [col_root[q] + (col_tip[q] - col_root[q]) * t for q in range(3)]
                cl.append((c[0], c[1], c[2], 1))
        for s in range(segs):
            a = s * 2
            idx += [a, a + 1, a + 3, a, a + 3, a + 2]
        self.add(slot, pos, nrm, uv, cl, idx)

# ---------------------------------------------------------------------------------------------- math

def cross(a, b):
    return (a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0])

def norm(v):
    l = math.sqrt(sum(x * x for x in v)) or 1.0
    return tuple(x / l for x in v)

def mat_mul(m, v):
    return [m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
            m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
            m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2]]

def rot_x(a):
    c, s = math.cos(a), math.sin(a)
    return [[1, 0, 0], [0, c, -s], [0, s, c]]

def rot_y(a):
    c, s = math.cos(a), math.sin(a)
    return [[c, 0, s], [0, 1, 0], [-s, 0, c]]

def rot_z(a):
    c, s = math.cos(a), math.sin(a)
    return [[c, -s, 0], [s, c, 0], [0, 0, 1]]

def hash_noise(seed):
    rnd = random.Random(seed)
    ph = [rnd.uniform(0, 6.28) for _ in range(12)]
    def f(x, y):
        v = 0.0
        amp = 1.0
        fr = 1.0
        for o in range(4):
            v += amp * math.sin(x * fr * 1.7 + ph[o * 3]) * math.sin(y * fr * 1.3 + ph[o * 3 + 1] + x * 0.5 * fr)
            amp *= 0.5
            fr *= 2.13
        return v
    return f

# ---------------------------------------------------------------------------------------------- glb writer

def write_glb(mesh, path):
    bin_parts = []
    accessors, views, prims = [], [], []
    offset = 0

    def push(data, fmt, count, comp, typ, target, minmax=None):
        nonlocal offset
        raw = struct.pack("<" + fmt * (len(data)), *data)
        pad = (-len(raw)) % 4
        views.append({"buffer": 0, "byteOffset": offset, "byteLength": len(raw), "target": target})
        bin_parts.append(raw + b"\0" * pad)
        offset += len(raw) + pad
        acc = {"bufferView": len(views) - 1, "componentType": comp, "count": count, "type": typ}
        if minmax:
            acc["min"], acc["max"] = minmax
        accessors.append(acc)
        return len(accessors) - 1

    materials = []
    for k, (name, rgba, extras) in enumerate(mesh.slots):
        m = {"name": name, "pbrMetallicRoughness": {"baseColorFactor": list(rgba), "metallicFactor": 0.0, "roughnessFactor": 0.9}}
        if extras:
            m["extras"] = extras
        materials.append(m)
        part = mesh.parts[k]
        if not part["i"]:
            continue
        n = len(part["p"])
        flat = [c for p in part["p"] for c in p]
        mn = [min(flat[i::3]) for i in range(3)]
        mx = [max(flat[i::3]) for i in range(3)]
        a_p = push(flat, "f", n, 5126, "VEC3", 34962, (mn, mx))
        a_n = push([c for p in part["n"] for c in p], "f", n, 5126, "VEC3", 34962)
        a_t = push([c for p in part["uv"] for c in p], "f", n, 5126, "VEC2", 34962)
        a_c = push([c for p in part["c"] for c in p], "f", n, 5126, "VEC4", 34962)
        a_i = push(part["i"], "I", len(part["i"]), 5125, "SCALAR", 34963)
        prim = {"attributes": {"POSITION": a_p, "NORMAL": a_n, "TEXCOORD_0": a_t, "COLOR_0": a_c}, "indices": a_i, "material": k}
        if extras:
            prim["extras"] = extras
        prims.append(prim)
    blob = b"".join(bin_parts)
    doc = {"asset": {"version": "2.0", "generator": "we2 gen_meshes.py"}, "scene": 0, "scenes": [{"nodes": [0]}],
           "nodes": [{"mesh": 0, "name": os.path.basename(path)}], "meshes": [{"primitives": prims}],
           "materials": materials, "accessors": accessors, "bufferViews": views, "buffers": [{"byteLength": len(blob)}]}
    js = json.dumps(doc, separators=(",", ":")).encode()
    js += b" " * ((-len(js)) % 4)
    out = struct.pack("<III", 0x46546C67, 2, 12 + 8 + len(js) + 8 + len(blob))
    out += struct.pack("<II", len(js), 0x4E4F534A) + js
    out += struct.pack("<II", len(blob), 0x004E4942) + blob
    with open(path, "wb") as f:
        f.write(out)
    return mesh.tri_count()

SOLID = {"we_foliage": False}
FOLIAGE = {"we_foliage": True}

# ---------------------------------------------------------------------------------------------- assets

def log_radius(seed, r0, length, taper=0.12, knots=6):
    nz = hash_noise(seed)
    rnd = random.Random(seed)
    kn = [(rnd.uniform(0.1, 0.9), rnd.uniform(0, 6.28), rnd.uniform(0.02, 0.05)) for _ in range(knots)]
    def f(t, ang):
        r = r0 * (1 - taper * t)
        r += r0 * 0.05 * nz(ang * 3.0, t * length * 2.0)          # bark ridges
        r += r0 * 0.025 * math.sin(ang * 23 + t * length * 4.0)   # fine furrows
        for kt, ka, ks in kn:
            dt = (t - kt) * length
            da = math.atan2(math.sin(ang - ka), math.cos(ang - ka)) * r0
            r += ks * math.exp(-(dt * dt + da * da) / 0.006)
        return r
    return f

def fallen_log(seed, length=4.5, r0=0.28):
    m = Mesh([("bark", (0.42, 0.36, 0.30, 1), SOLID), ("endgrain", (0.85, 0.72, 0.52, 1), SOLID)])
    rf = log_radius(seed, r0, length)
    moss = hash_noise(seed + 9)
    def col(t, ang):
        g = max(0.0, math.sin(ang) * 0.8 + 0.3 * moss(t * 8, ang * 2))   # moss on top
        return (1 - 0.55 * g, 1 - 0.1 * g, 1 - 0.6 * g, 1)
    m.tube(0, (-length / 2, r0 * 0.85, 0), (length / 2, r0 * 0.8, 0), rf, 96, 220, col, (1.5, 1.0), cap_slot=1, cap_col=(0.9, 0.8, 0.65, 1))
    # two broken branch stubs
    rnd = random.Random(seed)
    for _ in range(3):
        x = rnd.uniform(-length * 0.35, length * 0.35)
        a = rnd.uniform(0.3, 2.8)
        base = (x, r0 * 0.85 + math.sin(a) * r0 * 0.8, math.cos(a) * r0 * 0.8)
        tip = (x + rnd.uniform(-0.3, 0.3), base[1] + math.sin(a) * 0.45, base[2] + math.cos(a) * 0.45)
        m.tube(0, base, tip, lambda t, an: 0.05 * (1 - 0.6 * t), 16, 12, None, (2, 2), cap_slot=1, cap_col=(0.9, 0.8, 0.65, 1))
    return m

def stump(seed):
    m = Mesh([("bark", (0.40, 0.34, 0.28, 1), SOLID), ("endgrain", (0.80, 0.66, 0.48, 1), SOLID)])
    nz = hash_noise(seed)
    def rf(t, ang):
        flare = 0.22 * math.exp(-t * 5) * (1 + 0.6 * max(0, math.sin(ang * 5 + seed)))  # roots
        return 0.32 + flare + 0.018 * nz(ang * 4, t * 3) + 0.01 * math.sin(ang * 31)
    m.tube(0, (0, -0.15, 0), (0, 0.55, 0), rf, 96, 60, None, (1.5, 1.5), cap_slot=1, cap_col=(0.85, 0.7, 0.5, 1))
    return m

def grass_patch(seed, blades=900, half=1.6):
    """A ~3 x 3 m patch of grass blades, denser in tufts (few instances, many triangles: cluster LOD thins it)."""
    m = Mesh([("grass_blade", (1, 1, 1, 1), SOLID)])
    rnd = random.Random(seed)
    tufts = [(rnd.uniform(-half, half), rnd.uniform(-half, half), rnd.uniform(0.15, 0.4)) for _ in range(34)]
    for _ in range(blades):
        tx, tz, tr = rnd.choice(tufts)
        r = rnd.random() ** 0.7 * tr
        a = rnd.uniform(0, 6.28)
        base = (tx + math.cos(a) * r, -0.04, tz + math.sin(a) * r)
        d = rnd.uniform(0, 6.28)
        h = rnd.uniform(0.25, 0.7)
        dry = rnd.random()
        root = (0.018, 0.026, 0.010)
        if dry > 0.78:
            tip = (0.13 + 0.05 * dry, 0.12 + 0.03 * dry, 0.05)
        else:
            tip = (0.045 + 0.03 * dry, 0.085 + 0.04 * dry, 0.025)
        m.blade(0, base, (math.cos(d), math.sin(d)), h, rnd.uniform(0.035, 0.07), rnd.uniform(0.1, 0.4) * h, 4, root, tip)
    return m

def fern(seed, fronds=11):
    m = Mesh([("fern_leaf", (1, 1, 1, 1), SOLID)])
    rnd = random.Random(seed)
    for f in range(fronds):
        a = f / fronds * 6.28 + rnd.uniform(-0.2, 0.2)
        ln = rnd.uniform(0.55, 0.9)
        lift = rnd.uniform(0.5, 0.9)
        d = (math.cos(a), math.sin(a))
        prev = None
        segs = 14
        for s in range(segs):
            t = s / segs
            # frond spine: rises then droops
            x = d[0] * ln * t
            z = d[1] * ln * t
            y = lift * ln * t - (ln * 1.2) * t * t * 0.9
            side = (-d[1], d[0])
            lw = 0.12 * math.sin(math.pi * min(1, t * 1.1 + 0.05))
            for sg in (-1, 1):
                # leaflet: small tapered quad pair pointing sideways and forward
                bx, by, bz = x, y + 0.02, z
                tx = bx + (side[0] * sg * lw + d[0] * 0.03)
                tz = bz + (side[1] * sg * lw + d[1] * 0.03)
                ty = by - lw * 0.25
                mx_ = (bx + tx) / 2 + d[0] * 0.015
                mz_ = (bz + tz) / 2 + d[1] * 0.015
                pos = [(bx, by, bz), (mx_ + d[0] * 0.012, (by + ty) / 2 + 0.01, mz_ + d[1] * 0.012), (tx, ty, tz), (mx_ - d[0] * 0.02, (by + ty) / 2, mz_ - d[1] * 0.02)]
                n = norm((0.0, 1.0, 0.0))
                c = (0.10 + 0.05 * t, 0.26 + 0.06 * t, 0.06, 1)
                m.add(0, pos, [n] * 4, [(0, 0), (0.5, 0.2), (1, 1), (0.5, 0.8)], [c] * 4, [0, 1, 2, 0, 2, 3])
            if s > 0:
                pass
        # spine
        m.tube(0, (0, 0, 0), (d[0] * ln * 0.6, lift * ln * 0.6 - ln * 0.32 * 0.9, d[1] * ln * 0.6), lambda t, an: 0.006, 4, 6, lambda t, an: (0.12, 0.2, 0.05, 1), caps=False)
    return m

# ---------------------------------------------------------------------------------------------- the cabin

CABIN_SLOTS = [
    ("logs", (0.58, 0.47, 0.38, 1), SOLID),      # 0 wall logs (bark texture)
    ("planks", (0.62, 0.50, 0.38, 1), SOLID),    # 1 floor, door, furniture, frames (planks texture)
    ("stone", (0.55, 0.53, 0.50, 1), SOLID),     # 2 chimney, hearth (rock texture)
    ("fabric", (0.55, 0.12, 0.10, 1), SOLID),    # 3 blanket, rug, books (ground texture, tinted)
    ("metal", (0.10, 0.10, 0.11, 1), SOLID),     # 4 stove, pipe, lamp base (rock texture, metallic)
    ("glow", (1.0, 0.75, 0.42, 1), SOLID),       # 5 lamp shade / window glow (emissive)
    ("shingles", (0.33, 0.30, 0.28, 1), SOLID),  # 6 roof (planks texture, dark)
]
WALL_X, WALL_Z = 3.0, 2.5      # wall centre lines
LOG_R = 0.16
COURSES = 8                    # wall height = 2 * LOG_R * COURSES = 2.56 m
EAVE_Y = 2 * LOG_R * COURSES
RIDGE_Y = EAVE_Y + 1.7
# openings in wall-local coordinates: (wall, u0, u1, y0, y1); wall = 'front' (z=+), 'back', 'left' (x=-), 'right'
OPENINGS = [
    ("front", -0.55, 0.55, 0.0, 2.05),   # door
    ("front", 1.2, 2.3, 0.85, 1.85),     # window
    ("front", -2.3, -1.2, 0.85, 1.85),   # window
    ("right", -0.7, 0.7, 0.85, 1.85),    # window
    ("back", 0.6, 1.6, 0.95, 1.75),      # window
]

def cabin():
    m = Mesh(CABIN_SLOTS)
    rnd = random.Random(42)

    def wall_log(axis, fixed, y, u0, u1, seed):
        r = LOG_R * rnd.uniform(0.94, 1.04)
        rf = log_radius(seed, r, u1 - u0, taper=0.04, knots=2)
        col = lambda t, a: (1, 1, 1, 1)
        if axis == "x":
            a, b = (u0, y, fixed), (u1, y, fixed)
        else:
            a, b = (fixed, y, u0), (fixed, y, u1)
        m.tube(0, a, b, rf, 28, max(4, int((u1 - u0) * 9)), col, (2.0, 1.0), cap_slot=1, cap_col=(0.85, 0.7, 0.5, 1))

    def segments(wall, lo, hi, y):
        """Split [lo, hi] by the openings of this wall that this course crosses."""
        cuts = sorted((o[1], o[2]) for o in OPENINGS if o[0] == wall and o[3] < y + LOG_R * 0.6 and o[4] > y - LOG_R * 0.6)
        segs, cur = [], lo
        for c0, c1 in cuts:
            if c0 > cur:
                segs.append((cur, c0))
            cur = max(cur, c1)
        if cur < hi:
            segs.append((cur, hi))
        return segs

    over = 0.35
    seed = 100
    for c in range(COURSES):
        yf = LOG_R + 2 * LOG_R * c          # front/back courses
        ys = yf + LOG_R                     # side courses sit half a log higher (notched corners)
        for wall, z in (("front", WALL_Z), ("back", -WALL_Z)):
            for u0, u1 in segments(wall, -WALL_X - over, WALL_X + over, yf):
                seed += 1
                wall_log("x", z, yf, u0, u1, seed)
        if ys < EAVE_Y:
            for wall, x in (("right", WALL_X), ("left", -WALL_X)):
                for u0, u1 in segments(wall, -WALL_Z - over, WALL_Z + over, ys):
                    seed += 1
                    wall_log("z", x, ys, u0, u1, seed)
    # gable ends (front/back) above the eaves: shortening logs
    y = EAVE_Y + LOG_R
    while y < RIDGE_Y - 0.15:
        half = (WALL_X + 0.3) * (RIDGE_Y - y) / (RIDGE_Y - EAVE_Y)
        for z in (WALL_Z, -WALL_Z):
            seed += 1
            wall_log("x", z, y, -half, half, seed)
        y += 2 * LOG_R
    # ridge beam and purlins (along Z)
    for x, yy in ((0.0, RIDGE_Y - 0.05), (1.6, RIDGE_Y - 0.05 - 1.7 * 1.6 / (WALL_X + 0.6)), (-1.6, RIDGE_Y - 0.05 - 1.7 * 1.6 / (WALL_X + 0.6))):
        seed += 1
        rf = log_radius(seed, 0.12, 6.4, taper=0.05, knots=2)
        m.tube(0, (x, yy, -WALL_Z - 0.7), (x, yy, WALL_Z + 0.7), rf, 20, 40, None, (2, 1), cap_slot=1, cap_col=(0.85, 0.7, 0.5, 1))
    # tie beams inside
    for z in (-1.2, 1.2):
        seed += 1
        m.tube(0, (-WALL_X, EAVE_Y - 0.1, z), (WALL_X, EAVE_Y - 0.1, z), log_radius(seed, 0.1, 6, 0.02, 1), 16, 30, None, (2, 1), cap_slot=1, cap_col=(0.85, 0.7, 0.5, 1))

    # roof: boards + overlapping shingles on both slopes
    run = WALL_X + 0.75
    rise = RIDGE_Y - (EAVE_Y - 0.15)
    slope_len = math.hypot(run, rise)
    ang = math.atan2(rise, run)
    for side in (1, -1):
        # underside boards (visible from inside)
        rot = rot_z(-ang * side)
        mid = (side * run / 2, (RIDGE_Y + EAVE_Y - 0.15) / 2 + 0.12, 0.0)
        m.box(1, mid, (slope_len, 0.04, 2 * WALL_Z + 1.4), rot, (0.7, 0.62, 0.55, 1), 0.8)
        rows = int(slope_len / 0.22)
        for r in range(rows):
            t = (r + 0.5) / rows
            cx = side * run * (1 - t)
            cy = (EAVE_Y - 0.15) + rise * t + 0.17
            zz = -WALL_Z - 0.7
            k = 0
            while zz < WALL_Z + 0.7:
                w = rnd.uniform(0.18, 0.32)
                w = min(w, WALL_Z + 0.7 - zz)
                tilt = rot_z(-(ang + 0.05) * side)
                sh = rnd.uniform(0.75, 1.1)
                m.box(6, (cx, cy, zz + w / 2), (0.30, 0.025, w - 0.012), tilt, (sh, sh * 0.97, sh * 0.95, 1), 1.5)
                zz += w
                k += 1
    # ridge cap
    m.box(6, (0, RIDGE_Y + 0.2, 0), (0.25, 0.08, 2 * WALL_Z + 1.4), None, (0.8, 0.8, 0.8, 1))

    # floor planks (interior)
    x = -WALL_X + LOG_R
    while x < WALL_X - LOG_R:
        w = rnd.uniform(0.16, 0.24)
        w = min(w, WALL_X - LOG_R - x)
        sh = rnd.uniform(0.8, 1.05)
        m.box(1, (x + w / 2, 0.04, 0), (w - 0.008, 0.06, 2 * WALL_Z - 2 * LOG_R), None, (sh, sh, sh, 1), 1.0)
        x += w
    # porch deck + posts + rail + steps
    z0, z1 = WALL_Z + LOG_R, WALL_Z + 1.8
    x = -WALL_X - 0.3
    while x < WALL_X + 0.3:
        w = 0.14
        sh = rnd.uniform(0.75, 1.0)
        m.box(1, (x + w / 2, 0.02, (z0 + z1) / 2), (w - 0.012, 0.05, z1 - z0), None, (sh, sh, sh, 1))
        x += w
    for px in (-WALL_X - 0.2, WALL_X + 0.2, -1.0, 1.0):
        m.tube(0, (px, -0.2, z1 - 0.1), (px, EAVE_Y + 0.05, z1 - 0.1), lambda t, a: 0.09, 16, 16, None, (2, 1), cap_slot=1, cap_col=(0.85, 0.7, 0.5, 1))
    for x0, x1 in ((-WALL_X - 0.2, -1.0), (1.0, WALL_X + 0.2)):
        m.box(1, ((x0 + x1) / 2, 0.95, z1 - 0.1), (x1 - x0, 0.08, 0.08), None)
        n = int((x1 - x0) / 0.25)
        for i in range(1, n):
            m.box(1, (x0 + i * (x1 - x0) / n, 0.5, z1 - 0.1), (0.04, 0.9, 0.04), None)
    for s in range(3):
        m.box(1, (0, -0.06 - s * 0.14, z1 + 0.18 + s * 0.28), (2.0, 0.06, 0.3), None)
    # porch roof (shed) over the deck
    pr = rot_x(0.25)
    m.box(6, (0, EAVE_Y + 0.12, (z0 + z1) / 2 + 0.2), (2 * WALL_X + 1.0, 0.05, z1 - z0 + 0.6), pr, (0.9, 0.9, 0.9, 1), 1.5)

    # door (ajar) and window frames + panes (glow slot = warm lit glass)
    door = rot_y(-1.2)
    hinge = (0.55, 1.02, WALL_Z)
    dc = mat_mul(door, [-0.55, 0, 0])
    for i in range(5):
        off = mat_mul(door, [-0.55 + -0.44 + i * 0.22, 0, 0])
        m.box(1, (hinge[0] + off[0], hinge[1], hinge[2] + off[2]), (0.21, 2.02, 0.05), door, (0.8, 0.75, 0.7, 1))
    for wall, u0, u1, y0, y1 in OPENINGS[1:]:
        th = 0.08
        if wall in ("front", "back"):
            z = WALL_Z if wall == "front" else -WALL_Z
            for (cx, cy, sx, sy) in (((u0 + u1) / 2, y0, u1 - u0 + 0.16, th), ((u0 + u1) / 2, y1, u1 - u0 + 0.16, th), (u0, (y0 + y1) / 2, th, y1 - y0), (u1, (y0 + y1) / 2, th, y1 - y0), ((u0 + u1) / 2, (y0 + y1) / 2, 0.04, y1 - y0), ((u0 + u1) / 2, (y0 + y1) / 2, u1 - u0, 0.04)):
                m.box(1, (cx, cy, z), (sx, sy, 0.36), None, (0.9, 0.85, 0.8, 1))
            m.box(5, ((u0 + u1) / 2, (y0 + y1) / 2, z - 0.02 * (1 if wall == "front" else -1)), (u1 - u0, y1 - y0, 0.01), None)
            m.box(1, ((u0 + u1) / 2, y0 - 0.06, z + (0.22 if wall == "front" else -0.22)), (u1 - u0 + 0.3, 0.05, 0.18), None)  # sill
        else:
            x = WALL_X if wall == "right" else -WALL_X
            for (cz, cy, sz, sy) in (((u0 + u1) / 2, y0, u1 - u0 + 0.16, th), ((u0 + u1) / 2, y1, u1 - u0 + 0.16, th), (u0, (y0 + y1) / 2, th, y1 - y0), (u1, (y0 + y1) / 2, th, y1 - y0), ((u0 + u1) / 2, (y0 + y1) / 2, 0.04, y1 - y0), ((u0 + u1) / 2, (y0 + y1) / 2, u1 - u0, 0.04)):
                m.box(1, (x, cy, cz), (0.36, sy, sz), None, (0.9, 0.85, 0.8, 1))
            m.box(5, (x - 0.02, (y0 + y1) / 2, (u0 + u1) / 2), (0.01, y1 - y0, u1 - u0), None)
            m.box(1, (x + 0.22, y0 - 0.06, (u0 + u1) / 2), (0.18, 0.05, u1 - u0 + 0.3), None)

    # chimney (stone, outside the left wall) with hearth inside
    cx = -WALL_X - 0.55
    y = -0.3
    while y < RIDGE_Y + 0.9:
        zz = -0.6
        while zz < 0.6:
            w = min(rnd.uniform(0.22, 0.4), 0.6 - zz)
            h = rnd.uniform(0.16, 0.24)
            sh = rnd.uniform(0.7, 1.1)
            for xx in (cx - 0.33, cx + 0.33):
                m.box(2, (xx + rnd.uniform(-0.02, 0.02), y + h / 2, zz + w / 2), (0.14, h - 0.015, w - 0.015), rot_y(rnd.uniform(-0.05, 0.05)), (sh, sh, sh, 1), 1.2)
            zz += w
        xx = cx - 0.33
        while xx < cx + 0.33:
            w = min(rnd.uniform(0.2, 0.35), cx + 0.33 - xx)
            sh = rnd.uniform(0.7, 1.1)
            for zz in (-0.6, 0.6):
                m.box(2, (xx + w / 2, y + 0.1, zz), (w - 0.015, 0.19, 0.14), None, (sh, sh, sh, 1), 1.2)
            xx += w
        y += 0.2
    # stone foundation under the walls (hides sloping ground)
    for (x0, z0, x1, z1) in ((-WALL_X - 0.3, WALL_Z, WALL_X + 0.3, WALL_Z), (-WALL_X - 0.3, -WALL_Z, WALL_X + 0.3, -WALL_Z),
                             (-WALL_X, -WALL_Z, -WALL_X, WALL_Z), (WALL_X, -WALL_Z, WALL_X, WALL_Z)):
        ln = math.hypot(x1 - x0, z1 - z0)
        dx, dz = (x1 - x0) / ln, (z1 - z0) / ln
        for yy in (-0.75, -0.5, -0.25):
            s = 0.0
            while s < ln:
                w = min(rnd.uniform(0.25, 0.45), ln - s)
                sh = rnd.uniform(0.6, 1.0)
                c = (x0 + dx * (s + w / 2), yy + 0.1, z0 + dz * (s + w / 2))
                size = (w - 0.02, 0.24, 0.34) if dz == 0 else (0.34, 0.24, w - 0.02)
                m.box(2, c, size, rot_y(rnd.uniform(-0.06, 0.06)), (sh, sh, sh, 1), 1.2)
                s += w
    # interior hearth stones
    for i in range(14):
        m.box(2, (-WALL_X + 0.35 + rnd.uniform(-0.1, 0.1), 0.1 + rnd.uniform(0, 0.6), rnd.uniform(-0.5, 0.5)), (0.25, 0.18, 0.28), rot_y(rnd.uniform(0, 1)), (0.6, 0.6, 0.6, 1))

    # ---- interior furniture ----
    def table(x, z):
        m.box(1, (x, 0.76, z), (1.4, 0.05, 0.8), None)
        for dx in (-0.62, 0.62):
            for dz in (-0.33, 0.33):
                m.box(1, (x + dx, 0.38, z + dz), (0.07, 0.76, 0.07), None, (0.8, 0.8, 0.8, 1))
    def chair(x, z, yaw):
        r = rot_y(yaw)
        def at(lx, ly, lz):
            p = mat_mul(r, [lx, ly, lz])
            return (x + p[0], ly, z + p[2])
        m.box(1, at(0, 0.46, 0), (0.45, 0.04, 0.45), r)
        for dx in (-0.19, 0.19):
            for dz in (-0.19, 0.19):
                m.box(1, at(dx, 0.23, dz), (0.04, 0.46, 0.04), r, (0.8, 0.8, 0.8, 1))
            m.box(1, at(dx, 0.75, -0.2), (0.04, 0.6, 0.04), r)
        for k in range(3):
            m.box(1, at(0, 0.62 + k * 0.15, -0.2), (0.42, 0.06, 0.025), r)
    table(1.3, -1.2)
    chair(1.3, -0.45, math.pi)
    chair(0.2, -1.2, -math.pi / 2)
    # typewriter + paper stack + lamp on the table
    m.box(4, (1.2, 0.85, -1.15), (0.42, 0.13, 0.32), rot_y(0.15), (1, 1, 1, 1))
    for k in range(4):
        m.box(4, (1.2, 0.93 + k * 0.0, -1.2 - 0.05 * k), (0.36, 0.02, 0.03), rot_y(0.15), (0.5, 0.5, 0.5, 1))
    m.box(3, (1.21, 0.99, -1.25), (0.2, 0.2, 0.005), rot_y(0.15) if False else rot_x(-0.3), (6, 6, 5.5, 1))  # paper sheet (fabric slot, bright)
    for k in range(12):
        m.box(3, (1.75, 0.79 + k * 0.004, -1.0), (0.21, 0.004, 0.29), rot_y(rnd.uniform(-0.1, 0.1)), (6, 6, 5.5, 1))
    m.tube(4, (0.75, 0.785, -1.35), (0.75, 1.15, -1.35), lambda t, a: 0.07 * (1 - t) + 0.015, 18, 6, None, (1, 1), cap_slot=4)
    m.tube(5, (0.75, 1.12, -1.35), (0.75, 1.3, -1.35), lambda t, a: 0.17 - 0.08 * t, 24, 4, None, (1, 1), cap_slot=5)
    # bed with blanket and pillow
    bx, bz = -1.8, -1.45
    m.box(1, (bx, 0.25, bz), (1.0, 0.1, 2.0), None)
    for dx in (-0.47, 0.47):
        for dz in (-0.97, 0.97):
            m.box(1, (bx + dx, 0.3, bz + dz), (0.08, 0.6 if dz < 0 else 0.45, 0.08), None)
    m.box(1, (bx, 0.55, bz - 0.97), (1.0, 0.4, 0.05), None)
    m.box(3, (bx, 0.38, bz + 0.12), (0.98, 0.18, 1.7), None, (1, 1, 1, 1), 2.0)
    m.box(3, (bx, 0.52, bz - 0.7), (0.6, 0.12, 0.35), None, (4, 4, 3.6, 1), 2.0)
    # shelf with books on the back wall
    for k in range(3):
        m.box(1, (-0.3, 1.0 + k * 0.42, -WALL_Z + LOG_R + 0.17), (1.6, 0.04, 0.3), None)
        x = -1.05
        while x < 0.45:
            w = rnd.uniform(0.03, 0.07)
            h = rnd.uniform(0.2, 0.32)
            tone = rnd.choice([(0.6, 0.15, 0.1, 1), (0.15, 0.25, 0.4, 1), (0.25, 0.35, 0.15, 1), (0.5, 0.4, 0.25, 1), (0.3, 0.1, 0.25, 1)])
            tone = tuple(c * 1.6 for c in tone[:3]) + (1,)
            lean = rot_z(rnd.uniform(-0.08, 0.08))
            m.box(3, (x + w / 2, 1.02 + k * 0.42 + h / 2, -WALL_Z + LOG_R + 0.2), (w - 0.004, h, 0.2), lean, tone)
            x += w + 0.003
    # wood stove with pipe through the roof, firewood pile
    sx, sz = -2.25, 1.35
    m.box(4, (sx, 0.45, sz), (0.6, 0.7, 0.5), None)
    for dx in (-0.25, 0.25):
        for dz in (-0.2, 0.2):
            m.box(4, (sx + dx, 0.05, sz + dz), (0.05, 0.1, 0.05), None)
    m.box(5, (sx + 0.301, 0.45, sz), (0.01, 0.2, 0.3), None, (1.0, 0.45, 0.15, 1))  # fire glow behind the grate
    m.tube(4, (sx, 0.8, sz), (sx, RIDGE_Y - 0.5, sz), lambda t, a: 0.08, 16, 10, None, (1, 1), cap_slot=4)
    for i in range(9):
        r = 0.06
        lx = sx + 0.55 + (i % 3) * 0.13
        ly = 0.08 + (i // 3) * 0.12
        m.tube(0, (lx, ly, sz - 0.4), (lx, ly, sz + 0.1), log_radius(500 + i, r, 0.5, 0.02, 0), 10, 3, None, (2, 1), cap_slot=1, cap_col=(0.9, 0.75, 0.55, 1))
    # rug
    m.box(3, (0.3, 0.075, 0.6), (2.2, 0.01, 1.5), None, (0.8, 0.5, 0.35, 1), 1.0)
    # coat hooks + a hanging lantern by the door outside
    m.tube(4, (-1.0, 2.0, WALL_Z + LOG_R + 0.25), (-1.0, 2.3, WALL_Z + LOG_R + 0.25), lambda t, a: 0.01, 6, 2, None, caps=False)
    m.tube(5, (-1.0, 1.72, WALL_Z + LOG_R + 0.25), (-1.0, 2.0, WALL_Z + LOG_R + 0.25), lambda t, a: 0.07, 16, 3, None, cap_slot=4)
    return m

# ---------------------------------------------------------------------------------------------- main

def main():
    out = sys.argv[1] if len(sys.argv) > 1 else "."
    os.makedirs(out, exist_ok=True)
    jobs = {
        "cabin": cabin,
        "log-1": lambda: fallen_log(11, 4.8, 0.30),
        "log-2": lambda: fallen_log(23, 3.2, 0.22),
        "stump-1": lambda: stump(5),
        "grass-1": lambda: grass_patch(3, 600),
        "grass-2": lambda: grass_patch(8, 450),
        "fern-1": lambda: fern(4),
    }
    only = sys.argv[2:] or list(jobs)
    for name in only:
        tris = write_glb(jobs[name](), os.path.join(out, name + ".glb"))
        print(f"{name}.glb {tris} tris")

if __name__ == "__main__":
    main()
