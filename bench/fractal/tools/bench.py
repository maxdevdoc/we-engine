#!/usr/bin/env python3
"""Polygon benchmark: `we run` at every depth of the fractal, one table row each.

  python3 tools/bench.py --device mac-chrome [--port 4420] [--depths 1,2,3,4,5] [--query 'profile=iphone-11'] [--out r.json]

Build first: sh tools/gen-assets.sh && we build web --release. `--we` names the CLI (default: `we` on PATH).
"frames with drops" should be 0 (a few while buffers grow are harmless): otherwise part of the picture is missing and the row says nothing.
"""
import argparse
import json
import subprocess
import sys


def num(v, digits=1):
    return "-" if v is None else f"{v:.{digits}f}"


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--device", default="mac-chrome")
    a.add_argument("--port", default="4420")
    a.add_argument("--depths", default="1,2,3,4,5")
    a.add_argument("--query", default="")
    a.add_argument("--we", default="we")
    a.add_argument("--out")
    a = a.parse_args()
    runs, failed = [], False
    print("| depth | copies | source, M tris | drawn, M tris | shadows, M tris (mean) | frames with drops | fps | frame p50 / p95, ms | GPU p50 / p95, ms | CPU p50, ms |")
    print("|---|---|---|---|---|---|---|---|---|---|", flush=True)
    for depth in a.depths.split(","):
        q = f"depth={depth}&tour=lap&frames=1200" + (f"&{a.query}" if a.query else "")
        p = subprocess.run([a.we, "run", "--device", a.device, "--port", a.port, "--query", q, "--timeout", "120", "--json"],
                           capture_output=True, text=True)
        try:
            r = json.loads(p.stdout)
        except ValueError:
            r = {"ok": False, "stderr": p.stderr[-500:]}
        runs.append({"depth": int(depth), "result": r})
        if not r.get("ok"):
            failed = True
            e = r.get("error") or r
            print(f"| {depth} | failed: {e.get('code', '')} {str(e.get('message', e))[:120]} |", flush=True)
            continue
        s, f, g, c = r.get("scene") or {}, r["frame_ms"], r.get("gpu_ms") or {}, r.get("cpu_ms") or {}
        m = lambda k: num(s[k] / 1e6, 2) if s.get(k) is not None else "-"
        print(f"| {depth} | {s.get('copies')} | {m('source_triangles')} | {m('triangles_drawn_p50')} | {m('shadow_triangles_mean')} | {s.get('overflow_frames')} "
              f"| {num(1000 / f['p50'], 0)} | {num(f['p50'])} / {num(f['p95'])} | {num(g.get('p50'))} / {num(g.get('p95'))} | {num(c.get('p50'))} |", flush=True)
        failed |= (s.get("overflow_frames") or 0) > 24
    if a.out:
        with open(a.out, "w") as h:
            json.dump(runs, h, indent=1)
    sys.exit(failed)


if __name__ == "__main__":
    main()
