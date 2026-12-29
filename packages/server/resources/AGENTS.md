# AGENTS.md — packages/server/resources

Bundled resources shipped with the embedded service. Many files come from upstream deveco-code /
deveco-harness; confirm provenance before editing.

## Contents

- `prompts/agent/`: base agent prompts (`build.txt`, `plan.txt`, `ask.txt`, `debug.txt`, `dfx.txt`,
  `explore.txt`, `goal.txt`, `sdd-workflow.txt`, ...).
- `prompts/session/`: model-family session prompts and mode-switch notes.
- `prompts/command/`: slash-command templates (`debug.txt`, `analyze.txt`, `profile.txt`).
- `prompts/tools/`: tool descriptions (`spec_write.txt`, `verify_ui.txt`,
  `get_ui_verification_record.txt`, `switch_cwd.txt`, `plan_*.txt`, ...).
- `prompts/sections/`: ArkTS / ArkUI codegen rules and the codebase routing section.
- `skills/`: bundled HarmonyOS skills (`deveco-cli`, `hmos-design-to-arkts`,
  `hmos-arkui-develop-skill`, `hmos-dfx-analyzer`, `ui-verification-with-deeplink`,
  `customize-deveco`).
- `sdd/`: SDD phase commands (`commands/spec-*.md`), templates (`templates/*.md`) and goal report
  scripts (`report/goal-verify.cjs`, `qv-env.cjs`, `qv-report.cjs`).
- `ui-verification/`: `uiVerification.mjs` and `package.json` (Node MCP runtime used by `verify_ui`).
- `models.dev.json`: bundled model and provider catalog.

## Rules

- Prompts and SDD commands are synced upstream text; do not rewrite wording for style. When syncing
  upstream, keep placeholders such as `{SDD_DIR}`, `{CONFIG_ROOT}/specs` and `{PROJECT_ROOT}` intact;
  they are resolved at runtime by `prompts::adapt_sdd_resource` / `tools::read`.
- Files referenced by `include_str!` cannot be deleted or renamed without updating `prompts.rs`.
- `sdd/report/*.cjs` are executed by Node (`node "{REPORT_SCRIPT}"`); do not translate them to Rust syntax.
- `ui-verification/uiVerification.mjs` relies on modules declared in `package.json`. New dependencies
  must work offline on the packaged machine or be vendored; never commit `node_modules/`.
- `skills/hmos-design-to-arkts` is large (~5 MB of reference corpus). Keep the trimmed scope; do not
  import the full 44 MB upstream `hmos-one-sdk-skill`.
- When adding a resource directory, also copy it into the runtime `resources/` in
  `scripts/build-deveco-code.sh`.
