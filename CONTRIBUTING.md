# Contributing

Thanks for helping. The project is early, so open an issue (or a draft pull request) before a large change.

## How to send a change
1. Fork the repository and create a branch from `main`.
2. Make the change. Keep it focused: one topic per pull request.
3. Run the checks below, then open a pull request against `main` and describe what you measured and on which
   device/browser/build. Numbers in docs must be measured; estimates must say so.

## Checks (the same ones CI runs, see `.github/workflows/ci.yml`)
```sh
cargo check --locked --workspace --all-targets
cargo test --locked -p we-cli -p we-mcp -p we-snapshot -p we-cluster
cargo test --locked -p we-quality --no-default-features
cargo test --locked -p we -p we-doc-examples -p we-quality -p we-physics -p we-light -p we-probes -p we-compat -p we-clusters-bevy
cargo run --locked -q -p we-cli --bin we -- docs --check
```
rustfmt is not enforced; do not reformat files you are not changing.

## Rules of the house
- **Licenses:** no GPL/AGPL/LGPL dependencies (`deny.toml`), and no code copied from Unreal Engine, Unity or other
  proprietary sources. Assets must be CC0 or procedural and listed in the relevant `ASSETS.md`.
- **Shaders:** WGSL must pass WebKit's rules (`AGENTS.md`, WE-0002/WE-0003) and run once in Safari.
- **Errors:** a new failure gets a `WE-xxxx` code in `crates/we-cli/src/errors.rs` and a row in `docs/errors.md`.
- **Docs for models:** after editing `llms.txt`, the agent guide, `docs/errors.md` or `docs/formats/`, run `we docs`
  and commit `llms-full.txt`.
- **Decisions:** a design change gets a record in `docs/decisions/NNNN-topic.md`.
- **Secrets:** never commit keys, certificates or personal device identifiers.

## License of contributions
By submitting a contribution you agree that it is licensed under `MIT OR Apache-2.0`, the license of this project,
without additional terms.
