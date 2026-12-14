#!/bin/sh
# Generates the .wecl assets of spikes/cluster-forest (deterministic, ~17 MB, ~2 s after the builder is built).
# Usage: tools/gen-forest-assets.sh [out_dir]   (default: spikes/cluster-forest/web/assets)
# Builder: target/release/we-cluster (built with $WE_CARGO or cargo if missing).
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-$root/spikes/cluster-forest/web/assets}
bin=$root/target/release/we-cluster
if [ ! -x "$bin" ]; then
  ${WE_CARGO:-cargo} build --release --locked -p we-cluster --bin we-cluster --manifest-path "$root/Cargo.toml"
fi
mkdir -p "$out"
gen() { # kind tris seed
  "$bin" gen --kind "$1" --tris "$2" --seed "$3" --wecl "$out/$1-$3.wecl" --json >/dev/null
  echo "$out/$1-$3.wecl $(wc -c < "$out/$1-$3.wecl" | tr -d ' ') bytes"
}
gen terrain 400000 1
gen rock 100000 1
gen rock 100000 7
gen tree 60000 1
