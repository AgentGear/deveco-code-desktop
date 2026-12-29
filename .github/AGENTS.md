# AGENTS.md — .github

GitHub Actions packaging and release workflow.

## `workflows/multi-platform-build.yml`

- Triggers: `workflow_dispatch` (optional version label, default `0.0.1`) and `v*` tag pushes.
- Matrix: `macos-15` (arm64), `macos-15-intel` (x64), `windows-latest`, `ubuntu-24.04`.
- Per platform: `cargo fetch --locked` → `bash scripts/build-deveco-code.sh` → `cargo fmt --check` /
  `clippy -D warnings` / `cargo test` → platform packaging script → upload artifacts.
- The `release` job runs only for `refs/tags/v*`: downloads artifacts, assembles `SHA256SUMS.txt`, then
  `gh release create/upload --clobber`.

## Rules

- Keep the default version aligned across `Cargo.toml`, `scripts/package-*.sh|ps1` and this workflow
  (currently `0.0.1`).
- `build-deveco-code.sh` must work on a clean checkout and copy
  `resources/{prompts,skills,sdd,ui-verification}` into the runtime; missing resources break packaged apps.
- Release through tags: `git tag v0.0.1 && git push origin v0.0.1`. Do not upload assets that differ from
  CI output.
- Use GitHub-hosted runners and stable Rust only; no private runners or machine-specific paths.
