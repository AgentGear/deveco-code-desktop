# AGENTS.md — packages/lsp

`deveco-lsp` is the LSP client: configuration discovery, JSON-RPC over stdio framing and one worker per
language server.

## Key files

- `config.rs`: `.deveco/lsp.json` (legacy `.rune/lsp.json`) or `PATH` discovery for installed
  `rust-analyzer`, `typescript-language-server`, `clangd`, `gopls`, Pyright / pylsp and JSON servers;
  explicit extension → `languageId` mapping; invalid / duplicate entries are rejected with warnings.
- `protocol.rs`: `Content-Length` framing and size limits.
- `uri.rs`: `file:` URI ↔ path conversion, rejecting non-`file:`, malformed and out-of-workspace paths;
  handles Windows verbatim prefixes.
- `session.rs`: worker thread and child process, `DidOpen/Change/Close`, completion, hover, signature
  help, definitions, references, rename, code actions, formatting and diagnostics.

## Rules

- Validate and normalize every server-returned path through `uri.rs` into the current workspace; drop
  anything outside it.
- Background workers need bounded queues and timeouts; kill the child process when closing or switching
  workspaces, leaving no orphans.
- No Rune / UI dependency; desktop projection lives in `packages/app/src/app/lsp_workspace.rs`.

## Tests

```sh
env -u LC_ALL -u LC_CTYPE LANG=en_US.UTF-8 cargo test -p deveco-lsp --locked --offline --quiet
```

`tests/session.rs` starts a local stub server to verify handshake and key requests; do not depend on real
language servers.
