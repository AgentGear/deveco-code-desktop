# AGENTS.md — DevEco Code Desktop

This repository is a Rust workspace (edition 2024, Rust 1.88+) containing a native AI IDE
(`deveco-rune`) and the embedded deveco-code protocol service (`deveco-server`).
See `ARCHITECTURE.md` for design boundaries and `README.md` for usage and release instructions.

## Commands

If your shell locale is not UTF-8, prefix Cargo commands with
`env -u LC_ALL -u LC_CTYPE LANG=en_US.UTF-8`.

```sh
scripts/build-deveco-code.sh                                  # build the embedded AI service runtime
env -u LC_ALL -u LC_CTYPE LANG=en_US.UTF-8 cargo fmt --all -- --check
env -u LC_ALL -u LC_CTYPE LANG=en_US.UTF-8 cargo clippy --workspace --all-targets --locked --offline -- -D warnings
env -u LC_ALL -u LC_CTYPE LANG=en_US.UTF-8 cargo test --workspace --locked --offline --quiet
scripts/package-macos.sh                                      # optional: SKIP_BUILD=1 / DIST_DIR= / ARCH=
```

Run tests for any crate you touch, then the full fmt / clippy / test trio before finishing.

## Rules

- Prefer patch-based edits and keep changes minimal and focused; do not refactor unrelated code.
- Add dependencies only with a clear reason and update `Cargo.lock` (`--locked` builds and CI check it).
- User-facing UI copy is Simplified Chinese; identifiers, logs and protocol fields stay English.
  Do not add meaningless comments.
- Protocol and session data use `serde_json::Value` heavily; keep backward compatibility for stored
  data with `#[serde(default)]` or optional fields.
- Server resources under `packages/server/resources/` are embedded via `include_str!` or shipped in the
  runtime. Adding or removing resources requires updating `packages/server/src/prompts.rs` /
  `skills.rs` and `scripts/build-deveco-code.sh`.
- Never commit build output: `target/`, `dist/`, `integrations/deveco-code/runtime/`, `.homegraph/`.
- `packaging/AppIcon.*` and `packaging/AppIcon-512.png` are the current brand icons; do not overwrite
  them with temporary exports.
- A local working copy may have no `.git`; do not assume Git history. Commits and releases are done
  explicitly by the maintainer in a clone.
- This is a fresh 0.0.1 product line. Do not reintroduce removed legacy features or version numbers
  (never go back to `0.2.0`).

## Directories

Each subdirectory has its own `AGENTS.md` covering that subtree; deeper files take precedence:

- `packages/AGENTS.md` — shared Rust conventions for all crates
- `packages/core/AGENTS.md` — UI-agnostic workspace / analysis / editing / Git / terminal core
- `packages/agent/AGENTS.md` — embedded runtime discovery, HTTP/SSE client and managed lifecycle
- `packages/server/AGENTS.md` — embedded deveco-code service, agent loop, tools and prompts
- `packages/server/resources/AGENTS.md` — prompt / skills / SDD / UI-verification resources
- `packages/debug/AGENTS.md`, `packages/lsp/AGENTS.md` — DAP / LSP clients
- `packages/app/AGENTS.md` — Rune desktop workbench, UI conventions and debug fixtures
- `scripts/AGENTS.md`, `integrations/deveco-code/AGENTS.md`, `packaging/AGENTS.md`,
  `examples/AGENTS.md`, `docs/AGENTS.md`, `.github/AGENTS.md` — build, packaging and release
