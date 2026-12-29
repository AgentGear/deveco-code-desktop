# 内置 deveco-code 服务

DevEco Code Desktop 的 AI 后端是随 IDE 内置的 Rust 服务 `deveco-server`
（`packages/server`）。它按 [atomgit openharmony-sig/deveco-code](https://atomgit.com/openharmony-sig/deveco-code)
`develop` 分支的 HTTP/SSE 协议实现了会话、流式模型请求、内置工具、权限/问答交互、Goal 循环与
上下文压缩，不再需要 Bun 或 TypeScript 运行时。`packages/agent` 不运行本地模型循环，IDE 只负责
托管启动内置二进制并通过 HTTP/SSE 与之通信。用户不需要安装 DevEco Studio、`deveco` 命令或其他外部服务。

## 目录与构建

| 路径 | 内容 |
| --- | --- |
| `upstream.json` | 上游仓库、分支、提交号与核对日期（不随仓库分发 TypeScript 源码） |
| `runtime/<os>-<arch>/` | Rust `deveco-server` 构建出的 `bin/deveco`（Windows 为 `bin/deveco.exe`）、`resources/{models.dev.json,prompts,skills,sdd,ui-verification}` 与 `BUILD-INFO.json` |
| `scripts/build-deveco-code.sh` | 编译 `packages/server` 并覆盖 `runtime/<os>-<arch>/`；`--target=<platform>` 指定目标平台 |

服务端实现全部位于 `packages/server`（Rust），仓库内不再包含 TypeScript / JavaScript / Bun
源码、`package.json` 或 Node 构建脚本。

`runtime/` 布局保持与上游兼容：可执行文件位于 `bin/deveco`，模型目录位于
`resources/models.dev.json`，`deveco` 通过可执行文件旁的 `resources/` 定位模型目录（也可用
`DEVECO_MODELS_PATH` 覆盖）。`scripts/package-macos.sh` 把整个 `runtime/darwin-<arch>/` 复制到
`DevEco Code Desktop.app/Contents/Resources/agent/`，保持 `bin/` 与 `resources/` 的相对位置不变。

## 服务发现

`discover_runtime_for` 按以下顺序查找可执行文件：

1. `DEVECO_CODE_BIN`（仅开发调试用的显式覆盖）
2. 应用包 `Contents/Resources/agent/bin/deveco`，以及可执行文件旁的 `agent/`、`resources/agent/`
3. 工程内 `integrations/deveco-code/runtime/<os>-<arch>/bin/deveco`（`cargo run` 与调试构建）

不再搜索 `PATH` 或工作区 `.tools/deveco/`。未找到内置运行时时 `--agent-info` 与控制台会提示先执行
`scripts/build-deveco-code.sh`。

IDE 检查 `serve --help`，确认服务支持托管启动后使用：

```sh
deveco serve --hostname 127.0.0.1 --port <free-port> --print-logs
```

工作目录是当前 IDE 工作区。每次托管启动生成随机用户名与密码，并通过环境变量传递：

```text
DEVECO_SERVER_USERNAME
DEVECO_SERVER_PASSWORD
```

## 托管服务生命周期

内置 `deveco` 是 Rust 单文件二进制，仍会按需派生工具子进程（例如 `bash` 工具）。IDE 在 Unix 上
把托管子进程放入独立进程组，退出、重连或启动超时时先向整组发送 `SIGTERM`，短暂等待后再发送
`SIGKILL` 并回收子进程，避免留下孤儿服务。

托管启动前还会清理已退出会话留下的服务进程：只处理环境变量中包含
`DEVECO_SERVER_USERNAME=deveco_rune_<pid>` 且所属 IDE 进程已不存在的 `deveco serve` 进程；
仍存活 IDE 的服务、手动启动的服务和通过 `DEVECO_RUNE_AGENT_SERVICE_URL` 附着的服务不会被终止。

IDE 在启动或附着服务前会把 `--workspace`、`DEVECO_RUNE_WORKSPACE` 与当前目录规范化为绝对路径，
避免会话 API 的 `directory` 参数因相对路径被服务端拒绝（HTTP 409）。

## 开发调试覆盖

正常使用不需要任何环境变量。需要对比上游新版本或调试其它二进制时，可以显式覆盖：

```sh
cd /path/to/workspace
DEVECO_SERVER_USERNAME=rune \
DEVECO_SERVER_PASSWORD='<secret>' \
  deveco serve --hostname 127.0.0.1 --port 4096

DEVECO_RUNE_AGENT_SERVICE_URL=http://127.0.0.1:4096 \
DEVECO_SERVER_USERNAME=rune \
DEVECO_SERVER_PASSWORD='<secret>' \
  deveco-rune --workspace /path/to/workspace
```

URL 必须是 `http://127.0.0.1:<port>`。IDE 退出时不会终止附着服务。

## 使用的接口

所有请求使用 HTTP Basic 认证，会话请求带 URL 编码的 `directory` 查询参数。

| 操作 | 方法与路径 |
| --- | --- |
| 健康检查 | `GET /api/health` |
| 模型列表 | `GET /config/providers` |
| 技能目录 | `GET /skill?directory=...` |
| 子 Agent 目录 | `GET /agent?directory=...` |
| 历史会话目录 | `GET /session?directory=...` |
| 读取会话历史 | `GET /session/{id}/message?directory=...` |
| 读取协议 | `GET /global/product-agreement` |
| 接受协议 | `POST /global/product-agreement` |
| 创建会话 | `POST /session?directory=...` |
| 发送消息 | `POST /session/{id}/prompt_async?directory=...` |
| 删除会话 | `DELETE /session/{id}?directory=...` |
| 中止任务 | `POST /session/{id}/abort?directory=...` |
| 回复权限 | `POST /permission/{id}/reply?directory=...` |
| 回复问题 | `POST /question/{id}/reply?directory=...` |
| 事件流 | `GET /event?directory=...` |

协议确认必须提交服务返回的准确版本：

```json
{ "version": "<version>", "accepted": true }
```

IDE 不会自动接受协议。存在未确认协议时，消息发送会留在界面侧等待用户操作。

## `@` 引用协议

引用器打开时刷新 `/skill`、`/agent` 与 `/session`，解析时兼容裸数组和 `{ "data": [...] }`；
技能按名称去重，子 Agent 过滤 `hidden` 与 `mode == "primary"`，会话过滤子会话和归档项。
子 Agent 引用会作为额外 part 附加到同一条用户消息，`source.start` 与 `source.end` 使用 UTF-16
偏移，且文本 part 保留原始 `@名称`：

```json
{
  "parts": [
    { "type": "text", "text": "检查 @explore" },
    {
      "type": "agent",
      "name": "explore",
      "source": { "value": "@explore", "start": 3, "end": 11 }
    }
  ]
}
```

技能引用不会增加专用 part，而是把服务返回的完整技能说明注入文本消息的
`<mentioned_skills>` 块；历史会话引用在发送前改写为 `@session:<id>`；文件引用保留
`@相对路径` 并附加 `<ide_context>` 缓冲区快照。运行时只接受对应当前活动会话的
`session.status` 更新，避免共享 SSE 流中其它会话的忙碌状态影响当前输入区。

## 服务端会话回放

`GET /session` 返回的根会话会与本地记录按 `remote_session_id` 合并：已关联项不出现在服务端分组，
未关联项显示在“服务端会话”下。用户点击后，IDE 先建立本地活动上下文，再请求
`GET /session/{id}/message`，按消息顺序读取 `info.role` 与 `parts`：

- `text`：保留正式用户与助手文本，忽略 `synthetic: true`、reasoning 和 step 边界。
- `tool`：保留工具名、状态、标题、输出/错误和 bash `command`；成功且使用 `todowrite`
  的调用不显示为普通工具卡片，而是用其 `input.todos` 更新最新任务计划。
- `retry`：把错误链中的 `data.message` / `message` 投影为带模型名的错误卡片。

运行时同时接受裸数组和 `{ "data": [...] }` 包装，限制为最近 200 项；事务按当前活动远端 session
过滤，用户切换会话后迟到的响应不会污染新会话。空历史或请求失败不会生成可持久化的占位对话，
界面回到服务端入口并显示错误提示。

## 模型选择

`GET /config/providers` 的 Provider 按 `deveco`（官方 OAuth）优先于 `source == "config"`，再优先于
其他来源排序。未保存偏好时默认选择官方 `default` 模型（`preferred_initial`）。持久化偏好会先于连接
以 `PreferModel` 命令注入后台运行时；如果模型目录尚未加载或加载失败，发送消息前会再拉取一次，确保
首条消息也带有明确的 `providerID` / `modelID`，不会意外使用服务默认模型。模型列表请求超时为 15 秒。

## SSE 投影

`packages/agent/src/events.rs` 把服务事件投影为 `AgentUpdate`：

- 连接状态与模型更新。
- 会话创建、忙碌、空闲与错误。
- 文本增量与完整文本 part。
- 工具名称、状态、标题和输出。
- 权限请求及资源模式。
- 一个或多个问题及其选项。
- 权限、问题和请求的解决事件。

`EventFilter` 记录 `message.updated` 中的用户消息 ID，过滤对应的 `message.part.updated` 与
`message.part.delta` 回放，确保用户消息只由 IDE 本地气泡显示；`reasoning`、`step-start`、`step-finish`
等非文本 part 的 delta 会被丢弃，直到对应的正式 `text` part 出现。未知事件被忽略。SSE 读取线程设置
400ms 读取超时，流结束或读取失败后按 1s 起步、16s 上限指数退避重连；`Reconnect`/`Stop` 通过停止令牌
使其退出，不会把旧连接事件写回新会话。切换历史会话时通过 `use_session` 重新附着远端会话，
`NewSession` 不会删除远端历史。

## 修改审阅

IDE 不要求服务提供额外的差异或回滚端点。每轮发送前会在本地捕获工作区文本基线，收到当前会话的
`session.status: idle`（或会话错误、停止及切换对话）后，把基线与其后实际落盘的文件比较，生成
新增、修改、删除清单和行级差异。拒绝或回滚只在当前磁盘内容仍等于审阅时版本时执行，避免覆盖用户在
AI 运行后继续做的手工修改；因此该能力也可连接到只兼容会话、权限、问题与事件流接口的服务分支。

## 编辑器内快速修改

编辑器内 `⌘I` 快速修改只使用现有会话接口，不要求自定义模型端点或补丁协议：每次请求调用
`POST /session?directory=...` 创建标题为“编辑器快速修改”的独立临时会话，再经
`POST /session/{id}/prompt_async?directory=...` 发送包含目标文本、有限上下文与返回约束的提示词，
并复用共享 SSE 事件流读取该会话的流式文本；完成、取消、拒绝或出错后调用
`POST /session/{id}/abort` 与 `DELETE /session/{id}` 清理。临时会话与聊天活动会话互不替换，
事件按请求 ID 与临时会话 ID 过滤，因此不会进入聊天消息列表或变更审阅基线。

## 验证

```sh
cargo test -p deveco-agent
cargo run -p deveco-rune -- --agent-info
```

若本机没有服务，`--agent-info` 会返回 `executable: null` 和安装提示，不会启动替代 Provider。
