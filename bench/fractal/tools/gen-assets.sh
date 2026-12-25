#!/bin/sh
# The benchmark's one asset: a Mandelbulb of 0.5 M triangles as a cluster mesh (generated, nothing is downloaded).
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
engine=$(cd "$here/../.." && pwd)
${WE_CARGO:-cargo} build --release --locked -p we-cluster --bin we-cluster --manifest-path "$engine/Cargo.toml"
"${CARGO_TARGET_DIR:-$engine/target}/release/we-cluster" gen --kind bulb --tris 500000 --wecl "$here/web/assets/bulb.wecl" --json >/dev/null
ls -l "$here/web/assets/bulb.wecl"
