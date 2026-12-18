#!/usr/bin/env python3
"""Print what is really inside glTF/GLB files: triangles, skins, clips, textures.

Usage: python3 -I inspect_gltf.py [--clips] FILE_OR_DIR...

Reads only the JSON chunk (plus image headers for sizes); nothing from the
inspected files is executed. Run it with `-I` and keep it outside the directory
that holds downloaded assets.
"""
import json
import os
import struct
import sys


def load(path):
    """Return (gltf_json, glb_bin_or_None)."""
    with open(path, "rb") as f:
        head = f.read(12)
        if head[:4] == b"glTF":
            _, _, total = struct.unpack("<4sII", head)
            doc, blob = None, None
            pos = 12
            while pos < total:
                clen, ctype = struct.unpack("<II", f.read(8))
                data = f.read(clen)
                pos += 8 + clen
                if ctype == 0x4E4F534A:
                    doc = json.loads(data.decode("utf-8"))
                elif ctype == 0x004E4942 and blob is None:
                    blob = data
            return doc, blob
    with open(path, "r", encoding="utf-8") as f:
        return json.load(f), None


def image_size(data):
    """(format, width, height) from PNG/JPEG/KTX2/WebP header bytes."""
    if data[:8] == b"\x89PNG\r\n\x1a\n":
        w, h = struct.unpack(">II", data[16:24])
        return "png", w, h
    if data[:2] == b"\xff\xd8":
        i = 2
        while i + 9 < len(data):
            if data[i] != 0xFF:
                i += 1
                continue
            marker = data[i + 1]
            if marker in (0xC0, 0xC1, 0xC2):
                h, w = struct.unpack(">HH", data[i + 5:i + 9])
                return "jpeg", w, h
            if marker in (0xD8, 0x01) or 0xD0 <= marker <= 0xD7:
                i += 2
                continue
            i += 2 + struct.unpack(">H", data[i + 2:i + 4])[0]
        return "jpeg", 0, 0
    if data[:12] == b"\xabKTX 20\xbb\r\n\x1a\n":
        w, h = struct.unpack("<II", data[20:28])
        return "ktx2", w, h
    if data[:4] == b"RIFF" and data[8:12] == b"WEBP":
        return "webp", 0, 0
    return "unknown", 0, 0


def read_head(path, n=1 << 18):
    try:
        with open(path, "rb") as f:
            return f.read(n)
    except OSError:
        return b""


def inspect(path, show_clips):
    doc, blob = load(path)
    base = os.path.dirname(path)
    acc = doc.get("accessors", [])
    tris = 0
    verts = 0
    prims = 0
    morph = 0
    for mesh in doc.get("meshes", []):
        for p in mesh.get("primitives", []):
            prims += 1
            mode = p.get("mode", 4)
            if "indices" in p:
                n = acc[p["indices"]]["count"]
            else:
                n = acc[p["attributes"]["POSITION"]]["count"]
            if mode == 4:
                tris += n // 3
            elif mode in (5, 6):
                tris += max(0, n - 2)
            verts += acc[p["attributes"]["POSITION"]]["count"]
            morph = max(morph, len(p.get("targets", [])))
    # Triangles as instanced in the default scene (a mesh used by N nodes counts N times).
    mesh_tris = []
    for mesh in doc.get("meshes", []):
        t = 0
        for p in mesh.get("primitives", []):
            n = acc[p["indices"]]["count"] if "indices" in p else acc[p["attributes"]["POSITION"]]["count"]
            if p.get("mode", 4) == 4:
                t += n // 3
        mesh_tris.append(t)
    placed = sum(mesh_tris[n["mesh"]] for n in doc.get("nodes", []) if "mesh" in n)

    skins = [len(s.get("joints", [])) for s in doc.get("skins", [])]
    clips = []
    for a in doc.get("animations", []):
        dur = 0.0
        for s in a.get("samplers", []):
            mx = acc[s["input"]].get("max")
            if mx:
                dur = max(dur, mx[0])
        clips.append((a.get("name", "?"), dur, len(a.get("channels", []))))

    images = []
    for im in doc.get("images", []):
        if "uri" in im and not im["uri"].startswith("data:"):
            from urllib.parse import unquote
            name = unquote(im["uri"])
            fmt, w, h = image_size(read_head(os.path.join(base, name)))
            images.append((os.path.basename(name), fmt, w, h))
        elif "bufferView" in im and blob is not None:
            bv = doc["bufferViews"][im["bufferView"]]
            off = bv.get("byteOffset", 0)
            fmt, w, h = image_size(blob[off:off + min(bv["byteLength"], 1 << 18)])
            images.append((im.get("name", "embedded"), fmt, w, h))
        else:
            images.append((im.get("name", "data-uri"), im.get("mimeType", "?"), 0, 0))

    print(f"== {path}")
    print(f"   generator: {doc.get('asset', {}).get('generator', '?')}")
    print(f"   meshes {len(doc.get('meshes', []))}  primitives {prims}  materials {len(doc.get('materials', []))}"
          f"  triangles {tris} (as placed in nodes: {placed})  vertices {verts}  morph targets {morph}")
    if skins:
        print(f"   skins {len(skins)}  joints {skins}")
    if clips:
        total = sum(c[1] for c in clips)
        print(f"   animations {len(clips)}  total {total:.1f} s")
        if show_clips:
            for name, dur, ch in clips:
                print(f"     {name:40s} {dur:6.2f} s  {ch} channels")
    for name, fmt, w, h in images:
        print(f"   image {name}: {fmt} {w}x{h}")
    ext = doc.get("extensionsUsed", [])
    if ext:
        print(f"   extensionsUsed: {', '.join(ext)}  required: {', '.join(doc.get('extensionsRequired', [])) or '-'}")


def main(argv):
    show_clips = "--clips" in argv
    paths = [a for a in argv if not a.startswith("--")]
    files = []
    for p in paths:
        if os.path.isdir(p):
            for root, _, names in os.walk(p):
                for n in sorted(names):
                    if n.lower().endswith((".gltf", ".glb")):
                        files.append(os.path.join(root, n))
        else:
            files.append(p)
    for f in sorted(files):
        try:
            inspect(f, show_clips)
        except Exception as e:  # a broken file must not hide the rest
            print(f"== {f}\n   ERROR: {e!r}")


if __name__ == "__main__":
    main(sys.argv[1:])
