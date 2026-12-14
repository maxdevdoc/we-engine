#!/bin/sh
# Native headless snapshots of the spike scene: tools/snap-native.sh <outdir> [size] [poses...]
# Needs a built binary: cargo build --release -p bevy-web-spike
set -e
OUT=${1:-snapshots/native}; SIZE=${2:-640x360}; shift 2 2>/dev/null || true
POSES=${*:-"start cabin forest"}
BIN=$(dirname "$0")/../target/release/bevy-web-spike
mkdir -p "$OUT"
for p in $POSES; do "$BIN" --pose "$p" --size "$SIZE" --out "$OUT/$p.png" | grep '^SNAPSHOT'; done
