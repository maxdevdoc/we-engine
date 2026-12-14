#!/bin/sh
# Generates this game's cluster-LOD meshes and PBR textures into web/assets/ (deterministic; ~1 min once the
# builder exists). Textures are procedural (CC0 by construction): `we-cluster texgen` writes base colour / normal /
# ORM as `.wetex` (KTX2 in ASTC, BC7, ETC2 and RGBA8; the page loads the one its GPU supports).
# Your own meshes: `we-cluster build my.glb -o web/assets/my.wecl --json` (glTF in, .wecl out, the glTF materials'
# textures carried through as my.base|normal|orm|emissive.wetex; foliage: --foliage 'leaf*').
# Your own images: `we-cluster tex bark.png -o web/assets/bark.base --kind color` (normal maps: --kind normal).
# Builder: <engine>/target/release/we-cluster (built with $WE_CARGO or cargo when missing).
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
engine=${WE_ENGINE:-$(cd "$here" && cd "../../.." && pwd)}
out=$here/web/assets
bin=$engine/target/release/we-cluster
if [ ! -x "$bin" ]; then
  ${WE_CARGO:-cargo} build --release --locked -p we-cluster --bin we-cluster --manifest-path "$engine/Cargo.toml"
fi
mkdir -p "$out"
gen() { # kind triangles seed
  "$bin" gen --kind "$1" --tris "$2" --seed "$3" --wecl "$out/$1-$3.wecl" --json >/dev/null
  echo "$out/$1-$3.wecl $(wc -c < "$out/$1-$3.wecl" | tr -d ' ') bytes"
}
gen terrain 400000 1
gen rock 100000 1
gen rock 100000 7
gen tree 60000 1
gen tree 60000 2
gen tree 60000 3
tex() { # name presets (one array layer per preset = per material slot)
  "$bin" texgen --preset "$2" --name "$1" --size 512 -o "$out" --json >/dev/null
  echo "$out/$1.{base,normal,orm}.wetex"
}
tex ground ground
tex rock rock
tex tree bark,leaf
tex planks planks
tex cabin bark,planks,rock,ground,rock,planks,planks   # cabin slots: logs, planks, stone, fabric, iron, glow, shingles
tex log bark,planks                                    # fallen logs / stumps: bark, end grain
# our own procedural meshes (tools/gen_meshes.py, Python stdlib only) -> glTF -> cluster LOD
python3 "$here/tools/gen_meshes.py" "$here/.glb" >/dev/null
for n in cabin log-1 log-2 stump-1 grass-1 grass-2 fern-1; do
  "$bin" build "$here/.glb/$n.glb" -o "$out/$n.wecl" --no-impostor --json >/dev/null
  echo "$out/$n.wecl $(wc -c < "$out/$n.wecl" | tr -d ' ') bytes"
done
