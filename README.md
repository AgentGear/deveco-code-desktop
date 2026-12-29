# DevEco Code Desktop

**简体中文** | [English](#english)

DevEco Code Desktop 是一个用 Rust 从零构建的原生 AI IDE，面向 HarmonyOS / ArkTS 开发，
同时可作为通用的 TypeScript、Rust、C/C++、Markdown 等工作台使用。界面采用平直编辑器分栏与
对话工作台，并内置 Rust 实现的 `deveco-code` AI 服务（`deveco serve`），不依赖外部 IDE、Bun
或 DevEco Studio。

当前版本：`0.0.1`

## 特性

- **原生编辑器**：多标签编辑、双编辑组分屏、预览标签、跨工作区最近项目与会话恢复、命令面板、
  工作区搜索 / 替换、多光标与列选择、选区扩缩、括号匹配、代码折叠、Markdown 实时预览。
- **语言智能**：内置 TypeScript/JavaScript、Rust、C/C++、JSON/JSON5、CMake、TOML、Markdown 的
  符号与诊断；后台 LSP 提供补全、悬停、参数提示、跳转定义、引用、重命名与代码操作。
- **Git 与终端**：源代码管理（变更 / 分支 / 历史 / Stash / 暂存区 / AI 生成提交信息）、
  集成 PTY 多会话终端、任务发现与构建诊断。
- **DAP 调试**：`.vscode/launch.json` 启动配置、断点、调用栈、变量、监视与调试控制台。
- **AI 对话工作台**：多工作区会话（最近 / 项目）、会话分组、草稿、提示词历史、输入框队列与撤销、
  `@` 引用、`/` 命令、上下文附件（文件、选区、终端、网页、未提交变更、粘贴文本、图片）、
  变更审阅、会话分叉 / 回退 / 重新生成、导出与迁移。
- **Agent 模式**：默认 Build（不显示模式胶囊），输入 `/plan`、`/ask`、`/debug`、`/goal`
  切换模式；`/goal` 按 SDD 工作流推进并在完成后调用 `update_goal`，`/debug` 进入粘性调试模式，
  徽标上的 `×` 可随时退出回到 Build。`/` 菜单「模式」组只列 Goal / Plan / Ask / Debug。
- **模型与 Provider**：设置页「模型」按服务商分组管理，支持搜索、筛选、配置凭证、添加自定义
  服务商或向已有服务商追加模型；内置 DevEco Code 官方 OAuth 与模型目录（`models.dev.json`）。
  输入区模型选择器使用虚拟列表，仅构建可见行，数千个模型时打开、搜索与滚动也即时响应。
- **鸿蒙开发工具**：`spec_write`、`verify_ui`、`get_ui_verification_record`、`switch_cwd`、
  `plan_write` / `plan_enter` / `plan_exit`、`arkts_static_check`、`compare_images`、
  `recognize_ui_components`、`ux_truncation_check`、`task` 子代理（`explore` / `general` / `dfx`）、
  `skill`、`websearch`、`debug_exit`、`update_goal` 等；工具、Prompt、SDD 与 UI 校验资源
  全部随应用打包。
- **模拟器与设备**：内置服务启动时自动预热 SDK `hdc` 服务，`devecocli` / `hdc` 命令执行前再次
  确保服务在线；`bash` 工具剔除其他 DevEco 宿主遗留的 `DEVECO_*` 环境变量，并把 SDK `toolchains`
  放在 `~/.cache/deveco/bin` shim 之前，避免模拟器启动时 `hdc list targets` 长时间为空而超时；
  对 `devecocli emulator start` 做进程级监督，模拟器宿主进程启动后崩溃（`ErrorCode 00802003`）
  时自动重试最多 3 次并如实汇报每次尝试；macOS 应用包声明 `NSCameraUsageDescription`，
  避免模拟器经 IDE 启动时因摄像头授权请求缺少用途说明而被 TCC 终止。
- **扩展管理**：技能库、MCP 服务（stdio / Streamable HTTP）、项目规则、工作区记忆、本地自动化
  与通知中心均在应用内管理；Skills / MCP 只在设置页维护，不进入 `/` 与 `@`。

## 工程结构

| 目录 | 内容 |
| --- | --- |
| `packages/core` | 工作区、分析、格式化、折叠、编辑操作、Git、终端、会话与设置（与 UI 无关） |
| `packages/agent` | 内置 deveco-code 运行时发现、HTTP/SSE 客户端与托管服务生命周期 |
| `packages/server` | 内置 deveco-code 服务（HTTP/SSE、Agent 循环、工具、Prompt、MCP、Provider） |
| `packages/debug` | Debug Adapter Protocol 客户端、JSONC 启动配置与调试会话 |
| `packages/lsp` | Language Server Protocol 客户端、服务器发现与文档会话 |
| `packages/app` | Rune 原生桌面工作台（`deveco-rune` 二进制） |
| `integrations/deveco-code` | 上游元数据与编译后的内置运行时（`runtime/` 不入库） |
| `packaging` | 应用图标、首次打开说明、macOS 语音组件源码 |
| `scripts` | 内置运行时构建与 macOS / Linux / Windows 打包脚本 |
| `examples` | 随应用分发的示例工作区 |
| `docs` | 项目结构可视化与架构资料 |

每个主要目录都有自己的 `AGENTS.md`（英文），见下方「目录约定」。

## 快速开始

要求 Rust 1.88+（edition 2024）。首次运行前先构建内置 AI 服务运行时：

```sh
scripts/build-deveco-code.sh
cargo run -p deveco-rune -- --workspace /path/to/project
```

不传 `--workspace` 时依次使用 `DEVECO_RUNE_WORKSPACE` → 应用包内随附示例工作区 →
当前进程工作目录。`cargo run` 从 `integrations/deveco-code/runtime/<os>-<arch>/bin/deveco`
启动内置服务；应用启动时自动以随机回环端口与随机基本认证凭据托管运行 `deveco serve`。

```sh
cargo run -p deveco-rune -- --version
cargo run -p deveco-rune -- --workspace-info --workspace .
cargo run -p deveco-rune -- --agent-info
```

## 构建与验证

```sh
env -u LC_ALL -u LC_CTYPE LANG=en_US.UTF-8 cargo fmt --all -- --check
env -u LC_ALL -u LC_CTYPE LANG=en_US.UTF-8 cargo clippy --workspace --all-targets --locked --offline -- -D warnings
env -u LC_ALL -u LC_CTYPE LANG=en_US.UTF-8 cargo test --workspace --locked --offline --quiet

scripts/build-deveco-code.sh                    # 宿主机平台
scripts/build-deveco-code.sh --target=darwin-arm64
```

支持 `darwin-arm64`、`darwin-x64`、`win32-x64`、`linux-x64`。脚本编译 `packages/server`，把
`bin/deveco`、`resources/{models.dev.json,prompts,skills,sdd,ui-verification}` 与 `BUILD-INFO.json`
写入 `integrations/deveco-code/runtime/<platform>/`。

## 内置 AI 服务

`packages/server`（crate `deveco-server`）是
[deveco-code](https://atomgit.com/openharmony-sig/deveco-code) 协议服务的 Rust 原生实现，
覆盖会话、流式对话、工具调用、权限确认、提问、Goal 循环、上下文压缩、MCP 客户端、模型目录与
Provider 鉴权；协议基线记录在 `integrations/deveco-code/upstream.json`。

- **资源目录**（`packages/server/resources/`）：
  - `prompts/`：上游 Agent / Session / Command / Tool 提示词（`goal.txt`、`sdd-workflow.txt`、
    `spec_write.txt`、`verify_ui.txt` 等）。
  - `skills/`：内置鸿蒙技能（`deveco-cli`、`hmos-design-to-arkts`、`hmos-arkui-develop-skill`、
    `hmos-dfx-analyzer`、`ui-verification-with-deeplink`、`customize-deveco`）。
  - `sdd/`：SDD 五阶段命令、模板与 Goal 验证报告脚本（`goal-verify.cjs` 等）。
  - `ui-verification/`：`verify_ui` / `get_ui_verification_record` 使用的 Node MCP 运行时。
  - `models.dev.json`：内置模型目录。
- **模式与提示词**：`build_system_prompt` 按模式装配提示词；Goal 激活时使用 `goal.txt` 并追加
  `<sdd_workflow>`（`{SDD_DIR}` / `{CONFIG_ROOT}/specs` 自动解析为内置资源路径）；普通 Build
  保持 `build.txt` + ArkTS / ArkUI rules + codebase 路由段。
- **粘性调试**：`/debug <现象>` 切换隐藏的 `debug` agent 并写入 `metadata.deveco_debug`，
  后续消息沿用调试身份；`/debug clear` 或客户端徽标 `×` 恢复进入前的模式。
- **MCP**：设置页添加的本地 / 远程 MCP 服务以 `<server>_<tool>` 注入 Agent 工具列表，
  配置保存在 `$DEVECO_SERVER_DATA_DIR/mcp.json`。
- **UI 校验**：`verify_ui` 依赖多模态模型，可通过 DevEco OAuth 或 `UI_VERIFY_BASE_URL` /
  `UI_VERIFY_API_KEY` / `UI_VERIFY_MODEL_NAME` 配置；未配置时返回上游同款中文不可用提示。

## 配置

常用环境变量（正常使用不需要设置）：

| 变量 | 作用 |
| --- | --- |
| `DEVECO_RUNE_WORKSPACE` | 未传 `--workspace` 时的默认工作区 |
| `DEVECO_RUNE_AGENT_SERVICE_URL` | 附着到已运行的 `deveco serve`（跳过内置托管） |
| `DEVECO_CODE_BIN` | 覆盖内置 `deveco` 运行时路径 |
| `DEVECO_SERVER_RESOURCES_DIR` | 覆盖服务端资源目录（prompts / skills / sdd 等） |
| `DEVECO_SERVER_DATA_DIR` | 覆盖服务端数据目录（会话、MCP 配置、日志） |
| `DEVECO_RUNE_INSTANCE_LOCK` | 覆盖单实例锁文件路径 |
| `DEVECO_HOME` / `DEVECO_SDK_HOME` | DevEco CLI 与 SDK 环境（注入 bash 工具） |
| `UI_VERIFY_BASE_URL` / `UI_VERIFY_API_KEY` / `UI_VERIFY_MODEL_NAME` | UI 校验多模态模型配置 |
| `EXA_API_KEY` / `PARALLEL_API_KEY` / `DEVECO_WEBSEARCH_PROVIDER` | Web 搜索 Provider |

AI 会话记录、设置与草稿写入用户配置目录，不进入工作区；更多 `DEVECO_RUNE_*` 变量见
`packages/app/AGENTS.md` 与源码。

## 目录约定

仓库采用分层英文 `AGENTS.md`：

- `AGENTS.md`：全局构建 / 验证命令与仓库约定。
- `packages/AGENTS.md` 与 `packages/{core,agent,server,debug,lsp,app}/AGENTS.md`：各 crate 的职责、
  测试与界面约束；`packages/server/resources/AGENTS.md` 说明 Prompt / Skills / SDD / UI 校验资源。
- `scripts/AGENTS.md`、`integrations/deveco-code/AGENTS.md`、`packaging/AGENTS.md`、
  `examples/AGENTS.md`、`docs/AGENTS.md`、`.github/AGENTS.md`：资源、打包与发布约定。

更细的架构说明见 `ARCHITECTURE.md` 与 `integrations/deveco-code/README.md`。

## 打包与发布

```sh
scripts/package-macos.sh
scripts/package-linux.sh
scripts/package-windows.ps1   # Git Bash + PowerShell
```

- macOS 产出 `dist/DevEco Code Desktop.app`、`.zip` 与 `.dmg` 并执行 ad-hoc `codesign`；
  `SKIP_BUILD=1` 跳过内置 release 编译，`DIST_DIR=` 指定输出目录，`ARCH=arm64|x64` 指定架构。
- Linux 产出 `dist/DevEco-Code-Desktop-<version>-linux-<arch>/` 与 `.tar.gz`。
- Windows 产出 `dist/DevEco Code Desktop/` 与 `dist/DevEco-Code-Desktop-<version>-windows-<arch>.zip`。

GitHub Actions（`.github/workflows/multi-platform-build.yml`）提供四平台原生矩阵：
`macos-15`、`macos-15-intel`、`windows-latest`、`ubuntu-24.04`。`workflow_dispatch` 生成
artifacts；推送 `v*` 标签会构建并发布同名 GitHub Release 与 `SHA256SUMS.txt`。

平台差异：Linux 集成终端使用 Unix PTY，Windows 暂未实现 ConPTY；Windows 发行版为 GUI 子系统
可执行文件，内置 `deveco serve`、语言服务器、调试适配器与外部工具均以 `CREATE_NO_WINDOW`
启动，不会弹出控制台窗口；原生 `WKWebView` 浏览器、语音输入、防休眠与系统通知仅 macOS 可用，
其他平台降级为后台抓取的原生 Markdown 阅读模式。

## License

MIT（见 `Cargo.toml` 的 `license` 字段）。

---

## English

[简体中文](#deveco-code-desktop) | **English**

DevEco Code Desktop is a native AI IDE built from scratch in Rust for HarmonyOS / ArkTS development,
and a general workbench for TypeScript, Rust, C/C++, Markdown and more. It pairs a flat editor layout
with an agent chat workbench and embeds a Rust implementation of the `deveco-code` AI service
(`deveco serve`), with no external IDE, Bun or DevEco Studio required.

Current version: `0.0.1`

## Features

- **Native editor**: multi-tab editing, split editor groups, preview tabs, recent projects and
  session restore across workspaces, command palette, workspace search / replace, multi-cursor and
  column selection, smart selection expansion, bracket matching, code folding, live Markdown preview.
- **Language intelligence**: built-in symbols and diagnostics for TypeScript/JavaScript, Rust, C/C++,
  JSON/JSON5, CMake, TOML and Markdown; background LSP for completion, hover, signature help, go to
  definition, references, rename and code actions.
- **Git and terminal**: source control (changes / branches / history / stash / staging / AI commit
  messages), multi-session integrated PTY terminal, task discovery and build diagnostics.
- **DAP debugging**: `.vscode/launch.json` configurations, breakpoints, call stack, variables, watch
  and a debug console.
- **AI chat workbench**: multi-workspace sessions (Recent / Projects), session groups, drafts, prompt
  history, composer queue and undo, `@` references, `/` commands, context attachments (files,
  selections, terminal, web pages, git diff, pasted text, images), change review, fork / revert /
  regenerate, export and session bundle migration.
- **Agent modes**: Build by default (no mode capsule). Switch with `/plan`, `/ask`, `/debug` or
  `/goal`. `/goal` drives the SDD workflow and finishes with `update_goal`; `/debug` enters sticky
  debug mode and the badge `×` returns to Build at any time. The `/` "mode" group lists only
  Goal / Plan / Ask / Debug.
- **Models and providers**: Settings → Models groups providers with search, filters, credential
  configuration, custom providers and extra models. DevEco Code official OAuth and the bundled model
  catalog (`models.dev.json`) are included.
- **HarmonyOS tooling**: `spec_write`, `verify_ui`, `get_ui_verification_record`, `switch_cwd`,
  `plan_write` / `plan_enter` / `plan_exit`, `arkts_static_check`, `compare_images`,
  `recognize_ui_components`, `ux_truncation_check`, `task` subagents (`explore` / `general` / `dfx`),
  `skill`, `websearch`, `debug_exit`, `update_goal` and more. Tools, prompts, SDD resources and the
  UI-verification runtime are all bundled with the app.
- **Emulator and devices**: the embedded service warms up the SDK `hdc` server on startup and
  re-checks it before `devecocli` / `hdc` commands; the bash tool strips foreign `DEVECO_*` host
  variables and puts the SDK `toolchains` directory ahead of the `~/.cache/deveco/bin` shims so
  emulator startup never waits on an empty `hdc list targets`. `devecocli emulator start` is
  supervised: when the emulator host process crashes right after boot (`ErrorCode 00802003`), the
  tool retries up to 3 times and reports every attempt. The macOS bundle declares
  `NSCameraUsageDescription` so the emulator's camera authorization request is attributed to
  DevEco Code Desktop instead of being terminated by TCC for a missing purpose string.
- **Extensions**: skill library, MCP servers (stdio / Streamable HTTP), project rules, workspace
  memory, local automations and a notification center. Skills and MCP live in Settings only and never
  appear in `/` or `@`.

## Repository Layout

| Path | Contents |
| --- | --- |
| `packages/core` | Workspace, analysis, formatting, folding, editing, Git, terminal, sessions, settings (UI-agnostic) |
| `packages/agent` | Embedded deveco-code runtime discovery, HTTP/SSE client and managed lifecycle |
| `packages/server` | Embedded deveco-code service (HTTP/SSE, agent loop, tools, prompts, MCP, providers) |
| `packages/debug` | Debug Adapter Protocol client, JSONC launch configs, debug sessions |
| `packages/lsp` | Language Server Protocol client, server discovery, document sessions |
| `packages/app` | Rune native desktop workbench (`deveco-rune` binary) |
| `integrations/deveco-code` | Upstream metadata and built embedded runtime (`runtime/` is not committed) |
| `packaging` | App icons, first-run notes, macOS speech helper source |
| `scripts` | Runtime build and macOS / Linux / Windows packaging scripts |
| `examples` | Sample workspaces shipped with the app |
| `docs` | Project structure visualization and references |

Every major directory has its own English `AGENTS.md` (see "Directory Conventions" below).

## Quick Start

Requires Rust 1.88+ (edition 2024). Build the embedded AI service runtime once before the first run:

```sh
scripts/build-deveco-code.sh
cargo run -p deveco-rune -- --workspace /path/to/project
```

Without `--workspace`, resolution order is `DEVECO_RUNE_WORKSPACE` → bundled example workspace →
current process directory. `cargo run` starts the embedded service from
`integrations/deveco-code/runtime/<os>-<arch>/bin/deveco`; at runtime the app launches `deveco serve`
on a random loopback port with random Basic credentials.

```sh
cargo run -p deveco-rune -- --version
cargo run -p deveco-rune -- --workspace-info --workspace .
cargo run -p deveco-rune -- --agent-info
```

## Build and Verify

```sh
env -u LC_ALL -u LC_CTYPE LANG=en_US.UTF-8 cargo fmt --all -- --check
env -u LC_ALL -u LC_CTYPE LANG=en_US.UTF-8 cargo clippy --workspace --all-targets --locked --offline -- -D warnings
env -u LC_ALL -u LC_CTYPE LANG=en_US.UTF-8 cargo test --workspace --locked --offline --quiet

scripts/build-deveco-code.sh                    # host platform
scripts/build-deveco-code.sh --target=darwin-arm64
```

Supported targets: `darwin-arm64`, `darwin-x64`, `win32-x64`, `linux-x64`. The script builds
`packages/server` and installs `bin/deveco`, `resources/{models.dev.json,prompts,skills,sdd,ui-verification}`
and `BUILD-INFO.json` into `integrations/deveco-code/runtime/<platform>/`.

## Embedded AI Service

`packages/server` (crate `deveco-server`) is a native Rust implementation of the
[deveco-code](https://atomgit.com/openharmony-sig/deveco-code) protocol service: sessions, streaming
chat, tool calls, permissions, questions, the goal loop, context compaction, MCP client, model catalog
and provider auth. The protocol baseline is recorded in `integrations/deveco-code/upstream.json`.

- **Resources** (`packages/server/resources/`):
  - `prompts/`: upstream agent / session / command / tool prompts (`goal.txt`, `sdd-workflow.txt`,
    `spec_write.txt`, `verify_ui.txt`, ...).
  - `skills/`: bundled HarmonyOS skills (`deveco-cli`, `hmos-design-to-arkts`,
    `hmos-arkui-develop-skill`, `hmos-dfx-analyzer`, `ui-verification-with-deeplink`,
    `customize-deveco`).
  - `sdd/`: SDD phase commands, templates and goal report scripts (`goal-verify.cjs`, ...).
  - `ui-verification/`: Node MCP runtime used by `verify_ui` / `get_ui_verification_record`.
  - `models.dev.json`: bundled model catalog.
- **Modes and prompts**: `build_system_prompt` assembles prompts per mode. With an active goal it
  uses `goal.txt` and appends `<sdd_workflow>` (`{SDD_DIR}` / `{CONFIG_ROOT}/specs` resolve to the
  bundled resources); plain Build keeps `build.txt` + ArkTS / ArkUI rules + the codebase section.
- **Sticky debug**: `/debug <symptom>` switches to the hidden `debug` agent and records
  `metadata.deveco_debug`; later messages stay in debug mode. `/debug clear` or the client badge `×`
  restores the previous mode.
- **MCP**: local / remote MCP servers added in Settings are exposed to the agent as
  `<server>_<tool>` and stored in `$DEVECO_SERVER_DATA_DIR/mcp.json`.
- **UI verification**: `verify_ui` needs a multimodal model via DevEco OAuth or
  `UI_VERIFY_BASE_URL` / `UI_VERIFY_API_KEY` / `UI_VERIFY_MODEL_NAME`; otherwise it returns the
  upstream Chinese notice.

## Configuration

Common environment variables (not needed for normal use):

| Variable | Purpose |
| --- | --- |
| `DEVECO_RUNE_WORKSPACE` | Default workspace when `--workspace` is omitted |
| `DEVECO_RUNE_AGENT_SERVICE_URL` | Attach to an existing `deveco serve` instead of managing one |
| `DEVECO_CODE_BIN` | Override the embedded `deveco` runtime path |
| `DEVECO_SERVER_RESOURCES_DIR` | Override the server resource dir (prompts / skills / sdd, ...) |
| `DEVECO_SERVER_DATA_DIR` | Override the server data dir (sessions, MCP config, logs) |
| `DEVECO_RUNE_INSTANCE_LOCK` | Override the single-instance lock path |
| `DEVECO_HOME` / `DEVECO_SDK_HOME` | DevEco CLI and SDK environment (injected into the bash tool) |
| `UI_VERIFY_BASE_URL` / `UI_VERIFY_API_KEY` / `UI_VERIFY_MODEL_NAME` | UI-verification multimodal model |
| `EXA_API_KEY` / `PARALLEL_API_KEY` / `DEVECO_WEBSEARCH_PROVIDER` | Web search providers |

Sessions, settings and drafts live in the user config directory, never in the workspace. See
`packages/app/AGENTS.md` and the source for the full `DEVECO_RUNE_*` set.

## Directory Conventions

The repository uses layered English `AGENTS.md` files:

- `AGENTS.md`: global build / verification commands and repository rules.
- `packages/AGENTS.md` and `packages/{core,agent,server,debug,lsp,app}/AGENTS.md`: each crate's scope,
  testing and UI rules; `packages/server/resources/AGENTS.md` covers prompt / skills / SDD / UI-check
  resources.
- `scripts/AGENTS.md`, `integrations/deveco-code/AGENTS.md`, `packaging/AGENTS.md`,
  `examples/AGENTS.md`, `docs/AGENTS.md`, `.github/AGENTS.md`: assets, packaging and release rules.

See `ARCHITECTURE.md` and `integrations/deveco-code/README.md` for deeper design notes.

## Packaging and Release

```sh
scripts/package-macos.sh
scripts/package-linux.sh
scripts/package-windows.ps1   # Git Bash + PowerShell
```

- macOS produces `dist/DevEco Code Desktop.app`, `.zip` and `.dmg` and runs ad-hoc `codesign`;
  `SKIP_BUILD=1` skips the release build, `DIST_DIR=` sets the output directory, `ARCH=arm64|x64`
  selects the architecture.
- Linux produces `dist/DevEco-Code-Desktop-<version>-linux-<arch>/` and `.tar.gz`.
- Windows produces `dist/DevEco Code Desktop/` and
  `dist/DevEco-Code-Desktop-<version>-windows-<arch>.zip`.

GitHub Actions (`.github/workflows/multi-platform-build.yml`) runs a native four-platform matrix:
`macos-15`, `macos-15-intel`, `windows-latest`, `ubuntu-24.04`. `workflow_dispatch` uploads
artifacts; pushing a `v*` tag builds and publishes a GitHub Release with `SHA256SUMS.txt`.

Platform differences: the Linux terminal uses a Unix PTY; Windows ConPTY is not implemented yet.
The Windows release is a GUI-subsystem executable, and the embedded `deveco serve`, language
servers, debug adapters and external tools spawn with `CREATE_NO_WINDOW`, so no console window
appears. The native `WKWebView` browser, speech input, keep-awake and system notifications are
macOS-only; other platforms fall back to a background-fetch Markdown reader.

## License

MIT (see the `license` field in `Cargo.toml`).
