#!/usr/bin/env python3
"""Writes docs/MAP.md: one page that tells an agent where things are, so it does not read whole crates to find out.

  python3 tools/gen-map.py          # rewrite docs/MAP.md
  python3 tools/gen-map.py --check  # exit 1 when the committed file is stale (CI)

Everything below the hand-written head (tools/map-head.md) comes from the sources: the first `//!` line of each
file, line counts, and the title line of each decision record.
"""
import pathlib, re, subprocess, sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
BIG = 150  # files shorter than this are listed only as a count


def tracked(*globs):
    out = subprocess.run(["git", "ls-files", *globs], cwd=ROOT, capture_output=True, text=True, check=True).stdout
    return [p for p in out.splitlines() if p]


def first_doc(path):
    """First `//!` (Rust) or `//` (WGSL) comment line of a file, trimmed."""
    try:
        for line in (ROOT / path).read_text(errors="replace").splitlines()[:40]:
            s = line.strip()
            if s.startswith("//!"):
                s = s[3:].strip()
                if s:
                    return s
            elif path.endswith((".wgsl", ".wesl")) and s.startswith("//") and len(s) > 4:
                return s[2:].strip()
    except OSError:
        pass
    return ""


def cut(s, n):
    s = s.replace("|", "/")
    return s if len(s) <= n else s[: n - 1].rstrip() + "…"


def lines(path):
    try:
        return sum(1 for _ in (ROOT / path).open(errors="replace"))
    except OSError:
        return 0


def build():
    out = [(ROOT / "tools/map-head.md").read_text().rstrip(), ""]
    crates = sorted({p.split("/")[1] for p in tracked("crates/*/Cargo.toml")})
    out += ["## Crates", "", "| crate | what it is | lines of Rust |", "|---|---|---|"]
    per = {}
    for c in crates:
        files = tracked(f"crates/{c}/*.rs", f"crates/{c}/*.wgsl", f"crates/{c}/*.wesl")
        per[c] = sorted(((lines(f), f) for f in files), reverse=True)
        desc = first_doc(f"crates/{c}/src/lib.rs") or first_doc(f"crates/{c}/src/main.rs")
        rust = sum(n for n, f in per[c] if f.endswith(".rs"))
        out.append(f"| `{c}` | {cut(desc, 150)} | {rust} |")
    out += ["", f"## Files of {BIG} lines and more", "",
            "Open a file from this list at the part you need (`grep -n 'fn name'`, then read that range), not whole.", ""]
    for c in crates:
        big = [(n, f) for n, f in per[c] if n >= BIG]
        if not big:
            continue
        small = len(per[c]) - len(big)
        out += [f"### {c}" + (f" (+{small} smaller files)" if small else ""), "", "| file | lines | what |", "|---|---|---|"]
        for n, f in big:
            out.append(f"| `{f[len('crates/' + c) + 1:]}` | {n} | {cut(first_doc(f), 130)} |")
        out.append("")
    out += ["## Games, spikes, examples", "", "| path | what |", "|---|---|"]
    for p in sorted(tracked("spikes/*/src/main.rs", "examples/*/src/main.rs", "bench/*/src/main.rs", "bench/*/*/src/main.rs", "bench/*/*/*/src/main.rs")):
        out.append(f"| `{p[: -len('/src/main.rs')]}` | {cut(first_doc(p), 140)} |")
    out += ["", "## Decisions (docs/decisions)", "",
            "The title is the conclusion. Read a record only when you change what it decided.", ""]
    for p in sorted(tracked("docs/decisions/*.md")):
        text = (ROOT / p).read_text(errors="replace")
        title = next((l[1:].strip() for l in text.splitlines() if l.startswith("# ")), p)
        title = re.sub(r"^\d{4}\.\s*", "", title)
        out.append(f"- `{pathlib.Path(p).stem[:4]}` {cut(title, 170)} ({len(text) // 4000 + 1}k tokens)")
    return "\n".join(out) + "\n"


if __name__ == "__main__":
    text, dst = build(), ROOT / "docs/MAP.md"
    if "--check" in sys.argv:
        if not dst.exists() or dst.read_text() != text:
            sys.exit("docs/MAP.md is stale: run `python3 tools/gen-map.py` and commit it")
        print("docs/MAP.md is fresh")
    else:
        dst.write_text(text)
        print(f"wrote docs/MAP.md: {len(text)} bytes, ~{len(text) // 4} tokens")
