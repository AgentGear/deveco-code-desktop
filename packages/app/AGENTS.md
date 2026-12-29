# AGENTS.md — packages/app

`deveco-rune` is the Rune native desktop app (binary name `deveco-rune`). It only handles state
orchestration, input and view rendering; workspace / Git / terminal logic lives in `deveco-core`, AI
transport in `deveco-agent`, and LSP / DAP in their own crates.

## Code layout

- `src/main.rs`: entry point and CLI (`--workspace`, `--version`, `--workspace-info`, `--agent-info`).
- `src/app.rs`: `App` state, startup / lifecycle, workspace switching and event dispatch (large file —
  locate code with `rg` before editing).
- `src/app/`: feature modules, e.g.
  - AI: `ai_mode.rs`, `ai_commands.rs`, `ai_tools.rs`, `ai_context.rs`, `ai_queue.rs`,
    `ai_sidebar_view.rs`, `ai_inspector_tabs.rs`, `ai_summary.rs`, `agent_sessions.rs`,
    `agent_tasks.rs`, `model_settings.rs`;
  - editor / navigation: `find.rs`, `menus.rs`, `pages.rs`, `pane_layout.rs`, `quick_edit.rs`, `theme.rs`;
  - debug / LSP / terminal: `debug.rs`, `lsp_workspace.rs`, `terminal_history.rs`;
  - settings and management: `settings_panel.rs`, `settings_search.rs`, `local_skills.rs`,
    `mcp_servers.rs`, `project_rules.rs`, `automations.rs`, `browser.rs`, `voice.rs`.
- `tests/`: Rust integration tests and `fixtures/` (`mock_lsp.py`, ...).

## UI conventions (important)

- There are only two primary views, Editor and Chat (`⌘1` / `⌘2`); titlebar keys `title-ai` /
  `title-editor`.
- **No mode picker modal.** Default Build shows no mode capsule; `/plan`, `/ask`, `/debug`, `/goal`
  switch modes through slash commands. Goal has a green badge, Debug a purple flask badge, both with
  `×` to cancel back to Build. The `/` menu "mode" group lists only `goal` / `plan` / `ask` / `debug`
  (`build` is hidden by default but discoverable by typing).
- The composer only keeps `+`, permission, context, model, voice and send controls. Queue / failed
  outbox / quote comment docks must render in the `ai-composer-docks` stack above the input card,
  never inside it.
- Do not use blue / amber accent borders (including focus outlines) on ordinary buttons, tabs or list
  items. Colored borders are reserved for brand cards, approval / permission / question / plan-approval
  cards and critical state containers. Tabs use the focus-outline-free `tab_strip_kit`.
- Reasoning and tool calls share one continuous left rail, never wrapped in large cards. Failed sends
  show only a red dot; running state appears only for running / awaiting approval / awaiting answer.
- Skills and MCP are managed in Settings only and never appear in `/` or `@`. `@` aggregates subagents,
  sessions and workspace files only.
- Clicking a session from another workspace in "Recent" previews it without switching workspaces.
- New widgets need stable `ai-*` / `widget-*` node keys for tests and headless audits; interactive
  controls must support keyboard focus and `Esc` to close; overlays hand focus back via `Tx::focus`.
- Copy is Simplified Chinese. Reuse `theme.rs` constants and existing spacing rather than magic numbers.

## State and persistence

- Sessions / drafts / settings / prompt history / outbox live in the user config directory (overridable
  with `DEVECO_RUNE_*_PATH`), never in the workspace. New persisted fields must use
  `#[serde(default)]` for compatibility.
- Switching / creating / restoring conversations must reset or restore related state (queue, undo bar,
  context, sent images, branch state, Goal / Debug mode); see `restore_agent_conversation` and
  `reset_active_agent_conversation`.
- Avoid I/O in render paths; keep formatting consistent with existing patterns.

## Headless debug fixtures

`App` supports fixed UI states through environment variables for screenshots and interaction audits
(local scripts are not committed):

- `DEVECO_RUNE_DEBUG_AGENT_INTERACTION=<fixture>` (e.g. `agent-running`, `goal-active`,
  `plan-dock-expanded`, `queue-undo`, `permission-many`, `settings-page`; see
  `src/app.rs::install_debug_agent_interaction`).
- `DEVECO_RUNE_DEBUG_CHANGE_REVIEW`, `DEVECO_RUNE_DEBUG_STATE_PATH`.
- Local audits typically isolate `HOME`, `DEVECO_RUNE_INSTANCE_LOCK`, `DEVECO_RUNE_WORKSPACE` and set
  `DEVECO_RUNE_AGENT_SERVICE_URL=http://127.0.0.1:9` to stay offline.

## Tests

```sh
env -u LC_ALL -u LC_CTYPE LANG=en_US.UTF-8 cargo test -p deveco-rune --locked --offline --quiet
```

Put pure logic / state-machine tests in `#[cfg(test)] mod tests` next to the module or at the end of
`src/app/*.rs`; cross-module integration tests go in `packages/app/tests/`. UI changes should add
assertable state tests and, when needed, verify layout with fixtures.
