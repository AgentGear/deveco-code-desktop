# AGENTS.md — packages/debug

`deveco-debug` is a DAP (Debug Adapter Protocol) client that talks to external debug adapters over
child-process stdio.

## Key files

- `config.rs`: JSONC launch configuration parsing (`.deveco/launch.json` → legacy `.rune/launch.json`
  → `.vscode/launch.json`) with comments, trailing commas and `${workspaceFolder}` / `${file}`
  placeholders. Without an explicit `adapter.command`, picks locally installed
  `python3 -m debugpy.adapter`, `lldb-dap` or `dlv dap` by type.
- `protocol.rs`: `Content-Length` framing, message size limits, request / response sequence matching.
- `session.rs`: background worker, breakpoint sync, threads / stack frames / scopes / variables,
  evaluation, stepping and events.

## Rules

- Never download or fake a debugger; return an actionable Chinese error when the local adapter is absent.
- Bound stack frames, scopes, variables and tree depth. Emit `terminated` exactly once on worker exit and
  clean up pipe threads.
- Evaluation responses must carry the caller request ID and stack frame ID so console results and
  multiple watch expressions never mix.
- This crate has no Rune / UI dependency; desktop state projection lives in
  `packages/app/src/app/debug.rs`.

## Tests

```sh
env -u LC_ALL -u LC_CTYPE LANG=en_US.UTF-8 cargo test -p deveco-debug --locked --offline --quiet
```

`tests/session.rs` uses a real Python protocol adapter to verify handshake, breakpoints, stack frames,
variables and exit; skip gracefully when the adapter is unavailable.
