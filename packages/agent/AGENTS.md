# AGENTS.md — packages/agent

`deveco-agent` discovers and manages the embedded `deveco serve` process and exposes it as an
HTTP/SSE client and event stream. Models, the tool loop and server logic live in `packages/server`;
do not implement a second agent here.

## Key modules

- `service.rs`: runtime discovery order `DEVECO_CODE_BIN` → bundled `agent/bin/deveco` → workspace
  `integrations/deveco-code/runtime/<os>-<arch>/bin/deveco`. Starts in its own process group on a random
  loopback port with random Basic credentials, runs a watchdog, and cleans up orphaned services.
- `client.rs` / `http.rs`: HTTP and SSE client, request construction and stream parsing.
- `runtime.rs` / `events.rs` / `history.rs`: session run state machine, event projection and history
  filtering (always filter `synthetic` / `ignored` parts).
- `error.rs`: retryable vs. non-retryable error classification.

## Rules

- Confirm routes and payloads in `packages/server/src/server.rs` before adding client calls; keep request
  and response fields in sync.
- When `DEVECO_RUNE_AGENT_SERVICE_URL` is set, attach to the existing service instead of spawning a
  managed process. `DEVECO_CODE_BIN` is a development override only.
- Managed processes must start in their own process group and be fully reaped on exit, reconnect or
  startup timeout; never leave orphan processes.
- Reconnect SSE with backoff; do not re-send a user message that already succeeded.
- When changing protocol logic, update the consumer in `packages/app` and add tests.

## Tests

```sh
env -u LC_ALL -u LC_CTYPE LANG=en_US.UTF-8 cargo test -p deveco-agent --locked --offline --quiet
```

Integration tests under `tests/` start local mock HTTP servers or the real embedded runtime; they must
not depend on the public network.
