# AGENTS.md: working on the engine itself

For *making a game* with `we` read `llms.txt` (or `llms-full.txt`, everything in one file). This note is for
agents changing the engine (crates/, spikes/, docs/, tools/).

**Read `docs/MAP.md` next** (5k tokens): which crate and file owns what, the big files, and every decision record's
conclusion in one line. Then open only what your task touches, by range: the repository is ~500k tokens of Rust and
~150k of docs, and reading "everything relevant" is what makes a task expensive. After adding, removing or renaming
a source file or a decision record, run `python3 tools/gen-map.py` and commit `docs/MAP.md` (CI checks it).

## Checkouts and builds
- **One worktree per task**: `git worktree add ../web-engine-wt/<task> -b <branch> main`. Several agents work at
  once; never edit another agent's worktree, and commit on your branch (the lead merges and pushes).
- **Private target dir**: `export CARGO_TARGET_DIR=<your worktree>/target`. A shared target dir lets cargo reuse
  another checkout's engine crates (same relative paths, mtime freshness): numbers measured from such a build are
  wrong (WE-0110/0111). `we build` stamps `WE_ENGINE_REV` and guards against it; plain cargo does not. A cold
  target compiles Bevy (tens of minutes; `[workspace.dependencies] bevy` is the one feature set, so one Bevy build
  serves every crate; do not add Bevy features per crate). Delete your target dir when the task is done.
- **Always `--locked`**: `cargo ... --locked` against crates.io. A slow registry can be replaced by a local
  mirror through your own cargo config (set `WE_CARGO` to a wrapper so `we build` uses it too); never commit a
  wrapper or a mirror config. Adding a dependency changes `Cargo.lock`: resolve it against the official index.
- `WE_WASM_OPT` (binaryen >= 116, CI uses version_132), `WE_WASM_BINDGEN` (= 0.2.130, the version pinned in
  Cargo.lock) and `WE_BROTLI` point `we build` at the tools when they are not on PATH.

## Browsers, ports, devices
- **Ports**: always pass an explicit `--port` to `we run` / `we snapshot` / `we report --profile` and pick one no
  other running agent uses (the default range 4350-4359 is shared and collides). On the iPhone the CLI may move to
  a port whose dev certificate the phone accepts (4360, docs/device-runs/2026-12-13-iphone-loop.md).
- **Close tabs**: `we run`/`we snapshot` close the browser tab they opened; with `--keep-open` (debugging) close
  it yourself when done. Leftover tabs keep rendering and skew everyone's GPU numbers on the shared Mac.
- One measurement at a time per device: two agents measuring on the same Mac browser or iPhone at once
  produce meaningless numbers.

## Shaders (WGSL)
- **WE-0002**: WebKit (Safari, iOS) rejects `let x = <global texture or sampler>;`, which naga emits for some
  Bevy shaders. `WeCompatPlugin` (first in `WePlugins`) rewrites them; in your own WGSL never bind a
  texture/sampler handle to a `let`: use the global directly. A new pattern that slips through needs a rule
  in `crates/we-compat` plus a fixture in `crates/we-compat/tests/wgsl.rs`.
- **WE-0003**: every new shader variant must validate with naga in a unit test (see `shaders_validate` in
  `crates/we-clusters-bevy/src/render.rs`: uniformity included, no extra capabilities), and run once in
  Safari (`we run --device mac-safari`), the strictest desktop WGSL front-end, before it counts as done.
  No 64-bit atomics, no features beyond what the iPhone adapter reports.

## Decisions, docs, errors
- **ADRs** live in `docs/decisions/NNNN-topic.md`. Take the next free number: `ls docs/decisions` on `main`
  **and** check open branches (`git branch -a`, other worktrees) for a number already taken; rename on merge
  if two branches collide (0016 -> 0020 happened). The next one is **0038**.
- **Error codes**: a new failure gets a `WE-xxxx` code in `crates/we-cli/src/errors.rs` (REGISTRY) **and** a row
  in `docs/errors.md` (a test checks they match). Never reuse a retired code.
- **Docs for models**: after editing `llms.txt`, `docs/agent-guide.md`, `docs/errors.md`, `docs/formats/*.md` or
  the prelude, run `we docs` and commit `llms-full.txt` (CI: `we docs --check`, WE-0112). Every ```rust block in
  llms.txt and the agent guide is a complete file compiled in CI (`crates/we-doc-examples`); fragments go in
  ```rust,ignore. The prelude stays <= 150 names (`crates/we/tests/prelude.rs`).
- Numbers in docs are measured, with the device and build named; estimates say so.

## CI (.github/workflows/ci.yml)
On every push/PR to `main`: non-GPU crate tests + `we docs --check` + `cargo deny` (Linux), release wasm of
`examples/walker-template` through `we build web --release --opt` with the 6 MB brotli budget (WE-0800, Linux),
`cargo check --workspace --all-targets` + Bevy crate tests + doc examples (macOS). Before pushing, run the
same commands locally. rustfmt is not enforced (the tree is not fmt-clean): do not
reformat files you are not changing.
A macOS job that GitHub cancels after ~15 min in the queue without running a step (no runner capacity) is re-run
automatically, at most twice (`.github/workflows/ci-retry.yml`); a run with a really failed step is not.
