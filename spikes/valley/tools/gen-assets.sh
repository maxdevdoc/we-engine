#!/bin/sh
# Procedural models of the valley with their materials (nothing downloaded): spikes/valley/web/assets/
set -eu
cd "$(dirname "$0")/../../.."
out=spikes/valley/web/assets
mkdir -p $out
gen() { cargo run --locked --release -q -p we-cluster -- gen "$@" | grep -E '^(wrote|card)'; }
gen --kind terrain --tris 200000 --seed 1 --texgen ground --uv-scale 0.5 --triplanar --wecl $out/terrain.wecl
gen --kind tree --tris 60000 --seed 1 --texgen bark,leaf --uv-scale 2 --wecl $out/tree-a.wecl
gen --kind tree --tris 60000 --seed 2 --texgen bark,leaf --uv-scale 2 --wecl $out/tree-b.wecl
gen --kind rock --tris 100000 --seed 1 --texgen rock --uv-scale 0.5 --triplanar --wecl $out/rock-a.wecl
gen --kind rock --tris 100000 --seed 7 --texgen rock --uv-scale 0.5 --triplanar --wecl $out/rock-b.wecl
