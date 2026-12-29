# AGENTS.md — integrations/deveco-code

Upstream metadata and build output for the embedded `deveco-code` service.

## Contents

- `upstream.json`: upstream repository, branch, commit and sync date (metadata only; no TypeScript
  source is stored in this repository).
- `README.md`: runtime discovery order, layout and startup.
- `runtime/<os>-<arch>/`: **generated, not committed**. Created by `scripts/build-deveco-code.sh` with
  `bin/deveco` (or `deveco.exe`), `resources/{models.dev.json,prompts,skills,sdd,ui-verification}` and
  `BUILD-INFO.json`. Both `cargo run` and packaging read from here.

## Rules

- Never edit or commit anything under `runtime/` (it is gitignored).
- Runtime binaries only come from `packages/server`. After changing server code or
  `packages/server/resources`, re-run `scripts/build-deveco-code.sh` (with `--target` if needed).
- Discovery order is `DEVECO_CODE_BIN` (debug only) → app bundle `agent/bin/deveco` → workspace
  `runtime/`; do not add `PATH` or workspace `.tools/` back.
- When updating the upstream snapshot, update `upstream.json` and `README.md` and note resource sources.
