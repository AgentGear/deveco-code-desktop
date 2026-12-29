# AGENTS.md — examples

Sample workspaces shipped with the app.

- `generic-workspace/`: generic TypeScript sample (`src/index.ts`, `src/greeter.ts`, `README.md`) used
  to verify editor, search, Git and AI connectivity. Packaging copies it as the bundled default
  (`@bundle/example`); on first launch it is copied to Application Support and fingerprinted in
  `.deveco-rune-example`.
- `browser-check/`: minimal HTML pages (`index.html`, `second.html`) for the built-in browser preview /
  reader mode.

## Rules

- Keep samples small and self-contained; no build output (`node_modules/`, `target/`), `.homegraph/` or
  user data.
- The `generic-workspace` README steps must match current shortcuts and behavior; update it together
  with any sample change.
- Do not turn samples into real project templates or put business code here; they are only for the
  first-run experience and smoke checks.
