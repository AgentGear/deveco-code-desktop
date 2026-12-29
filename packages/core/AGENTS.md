# AGENTS.md — packages/core

`deveco-core` is the UI-agnostic core library: workspace model, source analysis, formatting, folding,
editing operations, Git, terminal, task discovery, build diagnostics and session / settings storage.

## Rules

- Do not add Rune, windowing, network or UI dependencies; this crate must pass tests headlessly.
- All file access goes through the `workspace` module: every read / write / rename / copy / delete
  validates a normalized relative path and rejects absolute paths, `..` traversal and workspace
  escapes. Copy uses `create_new` and removes partially created targets on failure.
- `analysis` symbol / diagnostic / completion / definition logic masks comments, strings and template
  strings per language. When adding a language, update `WorkspaceEntry` language tags and tests.
- Keep `editing` text operations pure: text + selections in, new text + selections out, no editor state.
- `git` only shells out to the local `git` binary and returns actionable Chinese errors. Tests use
  temporary repositories and never touch real user repositories.
- Background facilities (`terminal`, `watch`, `formatter`, ...) need bounded resources and clean
  cancellation / shutdown handling.

## Tests

```sh
env -u LC_ALL -u LC_CTYPE LANG=en_US.UTF-8 cargo test -p deveco-core --locked --offline --quiet
```

Tests live next to their modules (`#[cfg(test)]`); tests using temp directories, Git repositories or
child processes must clean up when done.
