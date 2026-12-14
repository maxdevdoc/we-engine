#!/bin/sh
# Сборка спайка под веб: cargo → wasm-bindgen → wasm-opt -Oz → brotli. Печатает размеры.
#
#   tools/build-web.sh                 # обычная сборка
#   CARGO=path/to/cargo-wrapper.sh tools/build-web.sh
#   WASM_OPT="npx --prefix /path/to/tools wasm-opt" tools/build-web.sh
#   SKIP_OPT=1 tools/build-web.sh      # без wasm-opt (быстро, для отладки)
#   CONVERGE=1 tools/build-web.sh      # wasm-opt --converge: −0,2 % brotli, но в разы дольше
#
# Нужны: wasm32-unknown-unknown, wasm-bindgen 0.2.130, wasm-opt (binaryen ≥ 116), brotli.
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
CARGO=${CARGO:-cargo}
WASM_BINDGEN=${WASM_BINDGEN:-wasm-bindgen}
WASM_OPT=${WASM_OPT:-wasm-opt}
BROTLI=${BROTLI:-brotli}
PKG=bevy-web-spike
NAME=bevy_web_spike
DIST="$ROOT/spikes/bevy-web/dist"
WASM="$ROOT/target/wasm32-unknown-unknown/release/$PKG.wasm"

cd "$ROOT"
$CARGO build --release --locked --target wasm32-unknown-unknown -p "$PKG"

rm -rf "$DIST" && mkdir -p "$DIST"
$WASM_BINDGEN --target web --no-typescript --out-dir "$DIST" --out-name "$NAME" "$WASM"
BG="$DIST/${NAME}_bg.wasm"

if [ -z "${SKIP_OPT:-}" ]; then
  # --strip-debug/--strip-producers: имена функций нужны только до этого шага
  # (cargo собирает со strip=false, чтобы wasm-bindgen видел target features).
  $WASM_OPT -Oz ${CONVERGE:+--converge} --strip-debug --strip-producers \
    --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext \
    --enable-mutable-globals --enable-reference-types --enable-multivalue \
    "$BG" -o "$BG.opt"
  mv "$BG.opt" "$BG"
fi

cp spikes/bevy-web/web/index.html "$DIST/"
$BROTLI -f -q 11 -o "$BG.br" "$BG"
$BROTLI -f -q 11 -o "$DIST/$NAME.js.br" "$DIST/$NAME.js"
raw=$(wc -c < "$BG" | tr -d ' ')
br=$(wc -c < "$BG.br" | tr -d ' ')
echo "wasm: $raw bytes, brotli: $br bytes ($(echo "scale=3; $br/1048576" | bc) MiB)"
