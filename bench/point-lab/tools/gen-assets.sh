#!/bin/sh
# boxes.txt -> web/assets/{shell,props,ground}.wecl (the same boxes the `?mesh=bevy` variant spawns as Mesh3d).
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
engine=${WE_ENGINE:-$(cd "$here/../.." && pwd)}
bin=${CARGO_TARGET_DIR:-$engine/target}/release/we-cluster
[ -x "$bin" ] || ${WE_CARGO:-cargo} build --release --locked -p we-cluster --manifest-path "$engine/Cargo.toml"
python3 "$here/tools/gen_glb.py" "$here/.glb"
for n in shell props ground; do "$bin" build "$here/.glb/$n.glb" -o "$here/web/assets/$n.wecl" --no-impostor --json >/dev/null; done
