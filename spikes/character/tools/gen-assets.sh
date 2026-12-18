#!/bin/sh
# Assets of the character spike into web/assets/ (nothing binary is committed):
# - terrain, trees, rocks and their textures: procedural, the same as examples/walker-template;
# - hero.glb + hero.<material>.<map>.wetex: `we-cluster character` over the CC0 Quaternius files that
#   bench/showcase/tools/fetch-assets.sh downloads (bench/showcase/ASSETS.md): the base body as the mesh and
#   skeleton, ten clips of the Universal Animation Library retargeted onto it.
# Builder: <target dir>/release/we-cluster, rebuilt by cargo when its sources changed (`WE_CLUSTER=<binary>` skips that).
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
engine=${WE_ENGINE:-$(cd "$here" && cd "../.." && pwd)}
out=$here/web/assets
bin=${WE_CLUSTER:-}
if [ -z "$bin" ]; then
  ${WE_CARGO:-cargo} build --release --locked -p we-cluster --bin we-cluster --manifest-path "$engine/Cargo.toml"
  bin=${CARGO_TARGET_DIR:-$engine/target}/release/we-cluster
fi
mkdir -p "$out"
gen() { # kind triangles seed
  "$bin" gen --kind "$1" --tris "$2" --seed "$3" --wecl "$out/$1-$3.wecl" --json >/dev/null
  echo "$out/$1-$3.wecl $(wc -c < "$out/$1-$3.wecl" | tr -d ' ') bytes"
}
gen terrain 400000 1
gen rock 100000 1
gen tree 60000 1
gen tree 60000 2
tex() { "$bin" texgen --preset "$2" --name "$1" --size 512 -o "$out" --json >/dev/null; echo "$out/$1.{base,normal,orm}.wetex"; }
tex ground ground
tex rock rock
tex tree bark,leaf
tex planks planks

src=${WE_SHOWCASE_ASSETS:-$engine/bench/showcase/assets-src}/quaternius
body="$src/universal-base-characters/Universal Base Characters[Standard]/Base Characters/Godot - UE/Superhero_Male_FullBody.gltf"
clips="$src/universal-animation-library/Universal Animation Library[Standard]/Unreal-Godot/UAL1_Standard.glb"
if [ ! -f "$body" ] || [ ! -f "$clips" ]; then
  echo "character sources missing: run bench/showcase/tools/fetch-assets.sh first (see bench/showcase/ASSETS.md)" >&2
  exit 1
fi
"$bin" character "$body" --clips "$clips" \
  --keep Idle_Loop,Walk_Loop,Jog_Fwd_Loop,Sprint_Loop,Jump_Start,Jump_Loop,Jump_Land,Sitting_Enter,Sitting_Idle_Loop,Sitting_Exit \
  --tint MI_Hair_1=2b1d14 --max-texture "${HERO_TEXTURE:-512}" -o "$out/hero.glb" --json > "$here/hero.build.json"
echo "$out/hero.glb $(wc -c < "$out/hero.glb" | tr -d ' ') bytes"

# Stretch: the Ranger outfit (no head of its own) + the head cut from the base body, on the outfit's skeleton
# (`?hero=ranger`). The head vertices are re-bound to the outfit's bind pose by the tool.
outfit="$src/modular-character-outfits-fantasy/Modular Character Outfits - Fantasy[Standard]/Exports/glTF (Godot-Unreal)/Outfits/Male_Ranger.gltf"
if [ -f "$outfit" ]; then
  "$bin" character "$outfit" --head-from "$body" --clips "$clips" \
    --keep Idle_Loop,Walk_Loop,Jog_Fwd_Loop,Sprint_Loop,Jump_Start,Jump_Loop,Jump_Land,Sitting_Enter,Sitting_Idle_Loop,Sitting_Exit \
    --tint MI_Hair_1=2b1d14 --max-texture "${HERO_TEXTURE:-512}" -o "$out/ranger.glb" --json > "$here/ranger.build.json"
  echo "$out/ranger.glb $(wc -c < "$out/ranger.glb" | tr -d ' ') bytes"
fi
