# AGENTS.md — scripts

Build, packaging and release scripts.

## Files

- `build-deveco-code.sh`: builds the release `packages/server` binary and installs it into
  `integrations/deveco-code/runtime/<platform>/` (`bin/deveco`, `resources/models.dev.json`,
  `resources/{prompts,skills,sdd,ui-verification}`, `BUILD-INFO.json`). `--target=` accepts
  `darwin-arm64`, `darwin-x64`, `linux-x64`, `win32-x64`.
- `package-macos.sh`: produces `dist/DevEco Code Desktop.app`, `.zip` and `.dmg` with ad-hoc `codesign`.
  Supports `SKIP_BUILD=1`, `DIST_DIR=`, `ARCH=arm64|x64`, `VERSION=`.
- `package-linux.sh`: produces `dist/DevEco-Code-Desktop-<version>-linux-<arch>/` and `.tar.gz`.
- `package-windows.ps1`: produces the Windows folder and `.zip` under Git Bash + PowerShell.

## Rules

- Use `#!/bin/sh` and `set -eu`; set `LC_ALL=C LANG=C` at the top to avoid locale-dependent output.
- Quote every path variable; support spaces (the app name `DevEco Code Desktop.app` contains spaces).
- Keep `TARGET` → Rust triple mapping and binary names (`deveco.exe` on Windows) in sync. Any new
  `resources/` subdirectory must be copied to `$DEST/resources/` here.
- The version comes from the workspace `Cargo.toml` (`deveco --version`); packaging defaults stay
  `0.0.1`. When changing defaults, update `.github/workflows/multi-platform-build.yml` and `README.md`.
- Packaging scripts must not depend on absolute build-machine paths; macOS `Info.plist` uses the
  `@bundle/example` marker.
- After changing a script, run `sh -n <script>` and one real execution on the host.
