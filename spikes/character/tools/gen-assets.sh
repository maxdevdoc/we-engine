#!/bin/sh
# Assets of the character spike into web/assets/ (nothing binary is committed):
# - terrain, trees, rocks and their textures: procedural, the same as examples/walker-template;
# - hero.glb + hero.<material>.<map>.wetex: `we-cluster character` over the CC0 Quaternius files that
#   spikes/character/tools/fetch-assets.sh downloads (spikes/character/ASSETS.md): the base body as the mesh and
#   skeleton, ten clips of the Universal Animation Library retargeted onto it.
# Builder: <target dir>/release/we-cluster, rebuilt by cargo when its sources changed (`WE_CLUSTER=<binary>` skips that).
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
engine=${WE_ENGINE:-$(cd "$here" && cd "../.." && pwd)}
# Git Bash passes `/c/...` to a Windows program as it is when the path has brackets or a comma: give it `C:/...`
if command -v cygpath >/dev/null 2>&1; then
  here=$(cygpath -m "$here"); engine=$(cygpath -m "$engine")
  [ -z "${WE_CHARACTER_ASSETS:-}" ] || WE_CHARACTER_ASSETS=$(cygpath -m "$WE_CHARACTER_ASSETS")
fi
sources=${WE_CHARACTER_ASSETS:-$here/assets-src}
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

src=$sources/quaternius
body="$src/universal-base-characters/Universal Base Characters[Standard]/Base Characters/Godot - UE/Superhero_Male_FullBody.gltf"
clips="$src/universal-animation-library/Universal Animation Library[Standard]/Unreal-Godot/UAL1_Standard.glb"
clips2="$src/universal-animation-library-2/Universal Animation Library 2[Standard]/Unreal-Godot/UAL2_Standard.glb"
# locomotion, sitting, and what a small sword-and-shield fight needs (library 1: Sword_Attack, Hit_Chest, Death01,
# Roll; library 2: Sword_Regular_A, Sword_Block, Idle_Shield_Loop, Hit_Knockback)
keep=Idle_Loop,Walk_Loop,Jog_Fwd_Loop,Sprint_Loop,Jump_Start,Jump_Loop,Jump_Land,Sitting_Enter,Sitting_Idle_Loop,Sitting_Exit,Sword_Attack,Hit_Chest,Death01,Roll,Sword_Regular_A,Sword_Block,Idle_Shield_Loop,Hit_Knockback
if [ ! -f "$body" ] || [ ! -f "$clips" ] || [ ! -f "$clips2" ]; then
  echo "character sources missing: run spikes/character/tools/fetch-assets.sh first (see spikes/character/ASSETS.md)" >&2
  exit 1
fi
"$bin" character "$body" --clips "$clips,$clips2" \
  --keep "$keep" \
  --tint MI_Hair_1=2b1d14 --max-texture "${HERO_TEXTURE:-512}" -o "$out/hero.glb" --json > "$here/hero.build.json"
echo "$out/hero.glb $(wc -c < "$out/hero.glb" | tr -d ' ') bytes"

# Stretch: the Ranger outfit (no head of its own) + the head cut from the base body, on the outfit's skeleton
# (`?hero=ranger`). The head vertices are re-bound to the outfit's bind pose by the tool.
outfit="$src/modular-character-outfits-fantasy/Modular Character Outfits - Fantasy[Standard]/Exports/glTF (Godot-Unreal)/Outfits/Male_Ranger.gltf"
if [ -f "$outfit" ]; then
  "$bin" character "$outfit" --head-from "$body" --clips "$clips,$clips2" \
    --keep "$keep" \
    --tint MI_Hair_1=2b1d14 --max-texture "${HERO_TEXTURE:-512}" -o "$out/ranger.glb" --json > "$here/ranger.build.json"
  echo "$out/ranger.glb $(wc -c < "$out/ranger.glb" | tr -d ' ') bytes"
fi

# Props for bone sockets (`Prop`): grip at the origin, blade along +Y; the shield's back at the origin, face +Z.
props="$src/fantasy-props-megakit/Exports/glTF"
if [ -f "$props/Sword_Bronze.gltf" ]; then
  "$bin" prop "$props/Sword_Bronze.gltf" --origin 0,-0.09,0 --scale 0.8 --max-texture 256 -o "$out/sword.glb" --json > "$here/sword.build.json"
  "$bin" prop "$props/Shield_Wooden.gltf" --scale 0.85 --max-texture 256 -o "$out/shield.glb" --json > "$here/shield.build.json"
  echo "$out/sword.glb $(wc -c < "$out/sword.glb" | tr -d ' ') bytes, $out/shield.glb $(wc -c < "$out/shield.glb" | tr -d ' ') bytes"
fi

# An enemy with its own rig and clips (Quaternius Easy Enemy Pack spider, CC0; spikes/character/ASSETS.md "Enemies"):
# the same command, the file is both the mesh and the clip library. --double-sided: like the hero's materials, so
# the spiders draw with the hero's pipelines.
spider="$sources/quaternius-easy-enemy/Spider.glb"
if [ -f "$spider" ]; then
  "$bin" character "$spider" --clips "$spider" --double-sided -o "$out/spider.glb" --json > "$here/spider.build.json"
  echo "$out/spider.glb $(wc -c < "$out/spider.glb" | tr -d ' ') bytes"
fi
