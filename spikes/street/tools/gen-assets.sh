#!/bin/sh
# Procedural textures of the street (nothing downloaded): spikes/street/web/assets/
cd "$(dirname "$0")/../../.." && cargo run --locked --release -p we-cluster -- texgen --preset rock -o spikes/street/web/assets --name street --size 512
