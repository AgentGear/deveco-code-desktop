# AGENTS.md — packaging

Static packaging assets used by `scripts/package-*.sh|ps1`.

## Files

- `AppIcon.png`, `AppIcon-512.png`, `AppIcon.icns`, `AppIcon.ico`: the current brand app icon
  (purple-blue-cyan gradient tiles). These are official assets; never overwrite them with temporary
  exports or the old Rune icon.
- `first-run.txt`: first-run notes, copied to `dist/首次打开说明.txt` / `FIRST-RUN.txt` during packaging.
- `voice-helper.swift`: source for the macOS embedded speech component `DevEcoVoice`, compiled by the
  macOS packaging script into `Contents/Resources/DevEcoVoice.app`.

## Rules

- Icon sizes: `.icns` includes 16–1024 variants, `.ico` 16–256, `AppIcon-512.png` is 512×512 for Linux
  hicolor.
- When editing `first-run.txt`, keep the macOS / Windows / Linux first-run guidance and Gatekeeper /
  SmartScreen notes accurate.
- `voice-helper.swift` only depends on system Speech / AVFoundation; verify with a real macOS package
  build after changing it.
- Do not place build artifacts or temporary screenshots in `packaging/`.
