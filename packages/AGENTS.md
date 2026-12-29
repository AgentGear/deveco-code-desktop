# AGENTS.md — packages

Shared Rust conventions for all workspace crates. Each crate has its own `AGENTS.md`.

## Layout

- `core` (`deveco-core`): pure logic, no Rune / UI dependency.
- `agent` (`deveco-agent`): process discovery, managed lifecycle, HTTP/SSE client and history
  projection for the embedded `deveco serve`.
- `server` (`deveco-server`): deveco-code HTTP/SSE service implementation including the agent loop,
  tools, prompts, MCP and provider handling.
- `debug` / `lsp`: DAP / LSP clients, both UI-independent.
- `app` (`deveco-rune`): Rune native desktop app; state orchestration, input handling and views only.

## Rules

- No reverse dependencies: `core` depends on no other workspace crate; `app` depends on
  `core` / `agent` / `debug` / `lsp`; `server` is independent of the other workspace crates.
- Put unit tests in the same file under `#[cfg(test)] mod tests`; cross-module integration tests go in
  `packages/<crate>/tests/`.
- Use `std::env::temp_dir()` plus process id and a unique suffix for test directories and clean them up;
  tests must not depend on the network or the user's home directory.
- Keep the existing style for user-facing errors: actionable Chinese messages for UI / tool errors and
  English protocol text. Never `unwrap()` on external input.
- Avoid `unsafe` unless there is no safe alternative for a platform API (macOS voice / window helpers);
  isolate it in a small module.
- After changes run `cargo test -p <crate> --locked --offline --quiet`, then the full fmt / clippy / test
  suite from the repository root.
