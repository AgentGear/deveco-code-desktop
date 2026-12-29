# AGENTS.md — packages/server

`deveco-server` is a native Rust implementation of the
[deveco-code](https://atomgit.com/openharmony-sig/deveco-code) protocol service (HTTP/SSE). It ships
as the `deveco` binary inside the app bundle.

## Key modules

- `server.rs`: axum routes, session / message / command / permission / question / MCP / provider
  endpoints and SSE event publishing.
- `agent.rs`: agent loop (`run_session`), mode normalization (build / plan / ask / debug / dfx /
  explore / general), per-mode `tool_definitions`, `evaluate_permission`, `build_system_prompt`
  assembly, `task` subagents, the goal loop and `update_goal`, and sticky `/debug`.
- `tools/`: built-in tool registry and execution (`mod.rs` tool table / schema / `permission_request` /
  `title_for`; `arkts.rs`, `design.rs`, `websearch.rs`, `ui_verification.rs`).
- `prompts.rs` / `skills.rs` / `dev_env.rs`: embedded prompt constants, skill discovery and DevEco
  environment detection.
- `providers.rs` / `llm.rs`: model catalog, provider credentials and OpenAI-compatible / Anthropic
  streaming clients.
- `mcp.rs`: stdio and Streamable HTTP MCP clients (including the bundled UI-verification MCP).
- `store.rs` / `state.rs`: JSON session persistence and in-memory state.
- `resources/`: bundled resources (see `resources/AGENTS.md`).

## Checklist for adding / changing a tool

1. Register the schema in `tools/mod.rs::definitions()`; prefer `prompts::TOOL_*` constants for
   descriptions.
2. Update `tools/mod.rs::title_for`, `permission_request` and `execute` / `execute_with_context`.
3. Expose it per mode in `agent.rs::tool_definitions`; encode allow / deny rules in
   `evaluate_permission`.
4. Add Chinese activity text and grouping in `packages/app/src/app/ai_tools.rs` (`ToolGroupAction`).
5. Add unit tests: schema, permission, execution result, build-only exposure; add an end-to-end script
   against a real `serve` when needed.

## Prompt rules

- Prompt constants use `include_str!("../resources/prompts/...")` and are embedded at compile time;
  deleting a resource breaks the build.
- `prompts::sdd_workflow(directory)` adapts `{CONFIG_ROOT}/specs` and `{SDD_DIR}`; `tools::read` also
  resolves placeholders when reading `resources/sdd/**`. Never hardcode absolute paths in resources.
- With an active goal, `build_system_prompt` uses `prompts::GOAL` and appends `<sdd_workflow>`; plain
  build keeps `prompts::BUILD` + ArkTS rules + codebase section. Keep both paths independent.

## Rules

- `evaluate_permission` is the source of truth: `ask` is read-only (no `edit` / `write`, `bash` only
  allows `devecocli docs ...`), `plan` has no `edit` / `write`, and `spec_write` / `verify_ui` /
  `get_ui_verification_record` are build / goal only.
- `external_directory` reads of bundled read-only resources (`resources/{sdd,skills,prompts}`) are
  allowed directly; other external paths still ask for approval.
- Keep new session / message fields backward compatible (`serde(default)` or optional `Value` fields).
- Do not reintroduce legacy TypeScript code or a Bun runtime here.

## Tests

```sh
env -u LC_ALL -u LC_CTYPE LANG=en_US.UTF-8 cargo test -p deveco-server --locked --offline --quiet
```

`server.rs`, `agent.rs`, `tools/mod.rs` and `prompts.rs` carry many inline unit tests; add tests there
when touching protocol paths. Rebuild the runtime with `scripts/build-deveco-code.sh` when needed.
