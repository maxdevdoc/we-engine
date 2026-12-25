#!/bin/sh
# Assets of the mechanics stand into web/assets/ (nothing binary is committed): a two-storey house (glb written by
# gen_house.py -> .wecl to draw + .wecol to walk on) and two synthesized .wav files.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
engine=${WE_ENGINE:-$(cd "$here/../.." && pwd)}
out=$here/web/assets
bin=${WE_CLUSTER:-}
if [ -z "$bin" ]; then
  ${WE_CARGO:-cargo} build --release --locked -p we-cluster --bin we-cluster --manifest-path "$engine/Cargo.toml"
  bin=${CARGO_TARGET_DIR:-$engine/target}/release/we-cluster
fi
mkdir -p "$out"
python3 "$here/tools/gen_house.py" "$out"
"$bin" build "$out/house.glb" -o "$out/house.wecl" --no-foliage --collider
rm "$out/house.glb"
