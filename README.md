# we: a 3D engine for the browser, built for AI agents

`we` is an open 3D engine for the web and installable PWAs (Rust + [Bevy](https://bevyengine.org) + wgpu → WASM/WebGPU,
native builds too). It is designed so that a coding agent can make a game, run it on a real device and get back
numbers instead of guesses.

- **Machine-readable workflow:** a CLI (`we`) and an MCP server (`we-mcp`) with JSON output; every failure has a
  `WE-xxxx` code with a fix hint (`docs/errors.md`).
- **Docs for models:** [`llms.txt`](llms.txt) (short) and [`llms-full.txt`](llms-full.txt) (everything in one file).
- **Heavy scenes:** cluster meshes with GPU LOD selection ("nanite-lite", meshoptimizer), KTX2/Basis textures,
  streaming of geometry and textures by visibility.
- **Per-device quality:** device profiles and a governor that trades quality for frame time, with a report of what
  was replaced and how much the picture differs.
- **Lighting and physics:** volumetric fog, cached shadows, water and mirror reflections, Rapier physics.

Status: early (stage 0). APIs change without notice.

## Quick start

Requirements: Rust 1.100+, the `wasm32-unknown-unknown` target, `wasm-bindgen-cli` 0.2.130, a WebGPU browser.
For release builds also `wasm-opt` (binaryen ≥ 116) and `brotli`.

```sh
cargo build --locked -p we-cli --bin we      # the CLI (target/debug/we)
we new mygame && cd mygame                   # scaffold a small night-forest walker
we build web --json                          # iteration build -> dist/
we run --device mac-chrome --port 4410 --json   # runs it in the browser, returns frame times
```

**Windows:** Rust with the MSVC toolchain (Visual Studio Build Tools) and [Git for Windows](https://gitforwindows.org);
run the `.sh` scripts in Git Bash and use `--device win-chrome` (it opens its own Chrome window with a separate
profile and closes it after the run). A Python script needs a real Python: the `python3` that Windows ships only opens
the Microsoft Store.

Everything else is in [`llms.txt`](llms.txt) and [`docs/agent-guide.md`](docs/agent-guide.md).

## Repository layout

- `crates/we`: the engine facade games depend on; `crates/we-cli`: the `we` tool; `crates/we-mcp`: MCP server.
- `crates/we-cluster`, `crates/we-clusters-bevy`: cluster mesh builder and runtime.
- `crates/we-quality`, `we-light`, `we-physics`, `we-probes`, `we-compat`, `we-snapshot`: subsystems.
- `examples/walker-template`: the game `we new` scaffolds. `bench/fractal`: the polygon benchmark. `docs/decisions`: design records.

## Contributing

See [`CONTRIBUTING.md`](CONTRIBUTING.md). Agents working on the engine itself: [`AGENTS.md`](AGENTS.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this project by you,
as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
