#!/bin/sh
# Builds everything in web/assets/ from the CC0 sources in ../assets-src (bench/showcase/tools/fetch-assets.sh
# downloads them; nothing downloaded or generated is committed). ~2 min once the builder exists.
#   meshes   -> .wecl cluster-LOD (we-cluster build), terrain also .wehf
#   textures -> .wetex (KTX2 in ASTC/BC7/ETC2/RGBA8)
#   ranger   -> hero.glb (we-cluster character: outfit + head + animation clips)
# Builder: <engine>/target/release/we-cluster (built with $WE_CARGO or cargo when missing).
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
engine=${WE_ENGINE:-$(cd "$here/../../.." && pwd)}
src=${ASSETS_SRC:-$here/../assets-src}
out=$here/web/assets
tmp=$here/.build
bin=$engine/target/release/we-cluster
if [ ! -x "$bin" ]; then
  ${WE_CARGO:-cargo} build --release --locked -p we-cluster --bin we-cluster --manifest-path "$engine/Cargo.toml"
fi
[ -d "$src/quaternius" ] || { echo "missing $src: run bench/showcase/tools/fetch-assets.sh" >&2; exit 1; }
mkdir -p "$out" "$tmp"
nature="$src/quaternius/stylized-nature-megakit/glTF"
ph="$src/polyhaven/textures"
say() { echo "$1 $(wc -c < "$out/$1" | tr -d ' ') bytes"; }
mesh() { # name input [we-cluster build options]
  name=$1; input=$2; shift 2
  "$bin" build "$input" -o "$out/$name.wecl" --no-impostor "$@" --json > "$tmp/$name.build.json"
  say "$name.wecl"
}

# terrain: clearing + lake basin + rolling forest floor (tools/world.py); ground = Poly Haven forest floor
python3 "$here/tools/gen_terrain.py" "$tmp/ground.gltf" > /dev/null
mesh terrain "$tmp/ground.gltf" --heightfield --no-textures
"$bin" tex "$ph/forest_ground_04/forest_ground_04_diff_2k.jpg" -o "$out/ground.base" --kind color --size 1024 > /dev/null
"$bin" tex "$ph/forest_ground_04/forest_ground_04_nor_gl_2k.jpg" -o "$out/ground.normal" --kind normal --size 1024 > /dev/null
"$bin" tex "$ph/forest_ground_04/forest_ground_04_arm_2k.jpg" -o "$out/ground.orm" --kind data --size 1024 > /dev/null

# forest: five stylized pines share one texture set (slot 0 bark, slot 1 needle cards), three rocks share another
mesh pine-1 "$nature/Pine_1.gltf" --max-texture 1024
for i in 2 3 4 5; do mesh pine-$i "$nature/Pine_$i.gltf" --no-textures; done
mesh rock-1 "$nature/Rock_Medium_1.gltf" --max-texture 512
for i in 2 3; do mesh rock-$i "$nature/Rock_Medium_$i.gltf" --no-textures; done
mesh fern "$nature/Fern_1.gltf" --max-texture 512
mesh plant "$nature/Plant_1_Big.gltf" --no-textures
mesh grass "$nature/Grass_Wispy_Tall.gltf" --max-texture 512

# the camp (one merged asset) and the firewood bundle
python3 "$here/tools/build_camp.py" "$src" "$tmp"
mesh camp "$tmp/camp.gltf" --max-texture 512
mesh firewood "$tmp/firewood.gltf" --no-textures

# the ranger: outfit + the head of the base body + clips from the Universal Animation Library
outfit="$src/quaternius/modular-character-outfits-fantasy/Modular Character Outfits - Fantasy[Standard]/Exports/glTF (Godot-Unreal)/Outfits/Male_Ranger.gltf"
body="$src/quaternius/universal-base-characters/Universal Base Characters[Standard]/Base Characters/Godot - UE/Superhero_Male_FullBody.gltf"
ual="$src/quaternius/universal-animation-library/Universal Animation Library[Standard]/Unreal-Godot/UAL1_Standard.glb"
ual2="$src/quaternius/universal-animation-library-2/Universal Animation Library 2[Standard]/Unreal-Godot/UAL2_Standard.glb"
"$bin" character "$outfit" --head-from "$body" --clips "$ual,$ual2" \
  --keep Idle_Loop,Walk_Loop,Jog_Fwd_Loop,Jump_Loop,Sitting_Enter,Sitting_Idle_Loop,Sitting_Exit,PickUp_Table,Sword_Regular_A,Idle_Shield_Loop,Hit_Chest,Death01 \
  --tint MI_Hair_1=4a3222 --max-texture 1024 -o "$out/hero.glb" --json > "$tmp/hero.build.json"
say hero.glb

# sword and shield for the ranger's hands, and the spider (its own rig and clips)
props="$src/quaternius/fantasy-props-megakit/Exports/glTF"
"$bin" prop "$props/Sword_Bronze.gltf" -o "$out/sword.glb" --json > "$tmp/sword.build.json"
"$bin" prop "$props/Shield_Wooden.gltf" -o "$out/shield.glb" --json > "$tmp/shield.build.json"
spider="$src/quaternius-easy-enemy/Spider.glb"
"$bin" character "$spider" --clips "$spider" -o "$out/spider.glb" --json > "$tmp/spider.build.json"
say sword.glb; say shield.glb; say spider.glb
du -sh "$out"
