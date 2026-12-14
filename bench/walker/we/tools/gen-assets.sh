#!/bin/sh
# Generates every mesh of Nightwalk into web/assets/ (deterministic, procedural = CC0 by construction).
#  1. tools/assetgen (Rust, no dependencies) writes .glb files: terrain with a deep lake basin, spruces
#     (wood + needle cards), snag, logs, stump, grass, fern, dock, the cabin in 6 material parts.
#  2. `we-cluster build` turns each .glb into a cluster-LOD .wecl (foliage: needle/grass/fern cards;
#     spruces also get octahedral impostors). Rocks come from `we-cluster gen --kind rock`.
# Builders: <engine>/target/release/we-cluster and tools/assetgen (built with $WE_CARGO or cargo when missing).
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
engine=${WE_ENGINE:-$(cd "$here" && cd "../../.." && pwd)}
cargo=${WE_CARGO:-cargo}
out=$here/web/assets
glb=$here/target-tools/glb
bin=$engine/target/release/we-cluster
if [ ! -x "$bin" ]; then
  $cargo build --release --locked -p we-cluster --bin we-cluster --manifest-path "$engine/Cargo.toml"
fi
$cargo build --locked --quiet --manifest-path "$here/tools/assetgen/Cargo.toml" --target-dir "$here/target-tools"
mkdir -p "$out" "$glb"
"$here/target-tools/debug/assetgen" "$glb" ${QUICK:+quick} >/dev/null
build() { # name [extra args]
  n=$1; shift
  "$bin" build "$glb/$n.glb" -o "$out/$n.wecl" --json "$@" >/dev/null
  echo "$n.wecl $(wc -c < "$out/$n.wecl" | tr -d ' ') bytes"
}
build terrain --no-foliage
build terrain-lake --no-foliage
for k in 1 2 3; do
  build spruce-wood-$k --no-foliage
  build spruce-leaf-$k --foliage 'leaf*'
done
for n in snag-1 log-1 log-2 stump-1 dock cabin-logs cabin-roof cabin-trim cabin-dark cabin-cloth cabin-stone; do
  build $n --no-foliage
done
build grass-1 --foliage 'leaf*' --no-impostor
build fern-1 --foliage 'leaf*' --no-impostor
gen() { # kind triangles seed
  "$bin" gen --kind "$1" --tris "$2" --seed "$3" --wecl "$out/$1-$3.wecl" --json >/dev/null
  echo "$1-$3.wecl $(wc -c < "$out/$1-$3.wecl" | tr -d ' ') bytes"
}
gen rock 100000 1
gen rock 100000 7
gen rock 60000 3
