# Architecture

## 边界

DevEco Code Desktop 分为五个 Rust crate：

- `deveco-core`：与 UI 无关的工作区、分析、格式化、Git、终端、会话和设置服务。
- `deveco-agent`：内置 `deveco-code` 服务的 HTTP/SSE 客户端；模型 Provider、工具循环与 HTTP/SSE 服务端实现位于 `packages/server`（`deveco-server`）。
- `deveco-debug`：Debug Adapter Protocol 客户端、JSONC 启动配置解析和调试会话事件流。
- `deveco-lsp`：Language Server Protocol 客户端、工作区服务器发现和后台 stdio 会话。
- `deveco-rune`：Rune 原生桌面工作台，只负责状态编排、交互和视图绘制。

仓库不链接平台 IDE、专有 SDK 或外部项目模型。项目文件通过通用 `Workspace` 接口访问。

## Core

`workspace` 在根目录创建有界快照：最多 4000 项、深度 12，并忽略版本控制、依赖和构建目录。
所有读写、创建、重命名、复制和删除入口都校验规范化相对路径，拒绝绝对路径和父目录穿越。
`copy_entry` 使用 `create_new` 从不覆盖目标，拒绝符号链接源和目录树中的符号链接成员，递归复制
限制为 10000 项和 64 层，目录不能复制到自身子树；任一步失败会清理已创建的目标。

`analysis` 提供通用符号提取、分隔符诊断、补全和定义跳转。分隔符诊断按语言进行词法屏蔽：
TypeScript/JavaScript/JSON 跳过注释、字符串和模板字符串，Rust 额外识别生命周期、字符与字节字面量、原始/多行字符串
和可嵌套块注释，C/C++ 识别原始字符串与数字分隔符，避免把合法字面量中的括号误报为语法错误。
TypeScript 定义跳转先解析当前文件的相对导入，
建立本地名到导入名的绑定，再按当前源码语言选择 `.ts`/`.tsx`/`.js`/`.jsx` 候选并定位目标文件中导出的声明；
支持多行导入、`as` 别名、`import type`、默认导出、命名空间导入和目录 `index` 文件。每个 TypeScript/JavaScript
`FileAnalysis` 同时保存无 UI 的转导出边，覆盖 `export * from`、`export { A as B } from`、`export * as ns from`
和本地 `export { Local as Public }`；导出解析按源码顺序遍历命名导出与星号导出，并用 `(path, exported name)`
访问集终止循环重导出。所有模块说明符仍由 `resolve_module_path` 限定为相对路径并拒绝工作区越界。
当前内置实现覆盖 TypeScript、JavaScript、Rust、C、C++、JSON 与 CMake 的常用结构；
外部语言服务器由独立的 `deveco-lsp` 与桌面接入层提供，不进入 `deveco-core`。
大纲提取还为 Markdown 生成带标题层级且忽略代码围栏的符号，为 JSON/JSON5 生成跳过字符串、注释和
转义的对象属性，为 TOML 生成节与键；`SourceSymbol.depth` 统一表示零基嵌套层级，所有条目都带可直接
跳转的字节范围与行列位置。

`formatter` 只重写 TypeScript/JavaScript 的空白与缩进，不增删换行。
`folding` 为支持的语言生成有界折叠区域。`cmake` 提供离线的命令、变量、目标和路径补全。
`editing` 提供与 UI 无关的文本编辑操作：行注释与块注释切换、复制行、移动行、插入行、删除行、
行缩进与反缩进、合并行、智能扩展与缩小选区、选中文本大小写与命名风格转换、行排序与尾随空白修剪。它接收当前文本与选择区并返回
新的文本、规范化的主选区、附加选区与是否发生变化；UTF-8 扩展字符的大小写变化、反向选择与 CRLF 都由同一套
字节边界映射处理，桌面层再作为一个 `TextEdit` 撤销组提交。命名转换按非字母数字分隔符、数字到字母、
小写到大写以及缩写词末尾到普通首字母大写的位置切词，再把单词组合为 camelCase、PascalCase、snake_case、
kebab-case 或 CONSTANT_CASE；`transform_case_selections` 一次处理全部不重叠选区，保留主光标与每个附加选区的
方向，并按替换长度修正其余选区与空光标位置，重叠输入会安全拒绝；纯分隔符与已经符合目标风格的选区保持原样，
不产生空替换或多余撤销步骤。
缩进按空格或制表符设置插入一个单位并
跳过纯空白行；反缩进移除一个制表位宽度的前导空白，混合缩进按列宽计算。合并行遵循 VS Code 的
行为：当前行与下一行或所选多行合并，移除后续行前导缩进并跳过空行，非空内容之间保留一个分隔空格，
上一行已有尾随空白时折成单空格，末行行尾和未合并的后续文本保持不变。块注释在选区包含成对标记或
其位于已有注释内部时移除标记，否则包裹选区；单光标位于已有注释内时解除注释，否则插入成对标记并把光标置于中间。
`/* */` 扫描会跳过字符串与单行注释中的伪标记，Rust 使用嵌套深度匹配，CMake 与 Markdown 分别
使用 `#[[ ]]` 与 `<!-- -->`，JSON、TOML 和普通文本不提供块注释。
智能扩选只返回新的 `anchor/focus`，不修改文档内容：候选范围由光标下单词、字符串内容与完整引号、
括号内容与完整括号、当前行内容、整行行尾以及整篇文档组成，按严格包含当前选区的最小范围逐级提升；
括号扫描跳过字符串、单行注释与可嵌套块注释中的伪括号，反向选择保持方向，越界与多字节内部偏移先钳制到
UTF-8 字符边界。缩小选区先检查当前焦点附近且严格包含于当前选区的最大语义子范围，再退到反向焦点；
桌面层的 `SmartSelectionHistory` 以选区向量记录多光标的一次扩展链，在 `⇧⌥←` 时整组原路弹出，手动移动选区会按当前位置重置，
内容编辑、撤销重做、重载与切换标签后不会复用过期字节偏移。逐光标扩展中无法继续的光标保持原状；
`set_carets` 合并重叠范围后，历史当前项同步为编辑器归一后的选区，避免下一次收缩或扩展误判为外部修改。
`occurrences` 从主选区或光标下单词产生精确、区分大小写且不重叠的匹配，返回种子范围、
按字节排序的结果和截断标志；越界与多字节内部偏移会钳制到 UTF-8 字符边界，反向选区按规范范围
查询。光标下单词或恰好等于 `word_range_at` 结果的完整单词选区会标记为单词种子，并用
`is_word_bounded` 要求匹配两侧都不是字母数字、`_` 或 `$`，从而跳过 `foobar`、`foo_bar` 与
`$foo` 中的 `foo`；显式部分选区和包含标点的短语仍按字面匹配。主编辑器聚焦且查找栏关闭时，
桌面层只为 1 MiB 内的文档绘制最多 512 个低对比度装饰，并跳过与任一非空选区重叠的范围。
`⇧⌘L`、命令面板和编辑器右键菜单复用同一扫描器，把主选区与追加选区一次装回 `TextEdit`，
保留原主选区方向；超限时会明确提示。`⌘D` 的 `add_next_occurrence_in` 在首次由 Rune 选中
光标单词后，继续用同一 `find_text_occurrences` 结果查找未覆盖的下一匹配，按现有选区最右端
向前环绕并保持原选区方向，因此完整单词不会追加到更长标识符内部，部分选区仍与原生行为一致。
设置中的 `highlight_occurrences` 只控制自动装饰，不阻止显式批量选择。

`git` 调用本机 `git`，解析 porcelain v2、日志、分支、工作树、Stash 和远程结果，并公开暂存、
提交、差异与合并/变基操作。所有路径操作都拒绝不安全输入。`git_worktrees` 通过固定参数
`git worktree list --porcelain -z` 解析主工作树、linked worktree、分支、HEAD、detached 与 bare
状态；`git_worktree_destination` 先把分支名映射为安全目录名，拒绝仓库内父目录，并在目标已存在时
选择带递增后缀的新目录；`git_worktree_add` 要求仓库已有 `HEAD` 且本地分支尚不存在，再以固定
argv 执行 `git worktree add -b <branch> <destination> HEAD`，不拼接 shell 命令，也不自动提交、
删除或重置内容。

`terminal` 在 Unix 上通过 PTY 运行 shell，包含 ANSI 屏幕模型、光标、滚动历史和进程组清理。
`watch` 以签名轮询检测工作区变化，并通过唤醒回调通知 UI。

`session` 和 `settings` 将窗口状态与编辑器配置原子写入用户配置目录，不写入工作区。

## Agent

`deveco-agent` 不执行本地 Agent 循环。AI 后端是随 IDE 内置的 Rust 服务 `deveco-server`
（`packages/server`，实现 deveco-code `develop` 分支的 HTTP/SSE 协议与 Agent 工具循环，模型目录
来自 `packages/server/resources/models.dev.json`；上游基线仅以
`integrations/deveco-code/upstream.json` 记录仓库、分支与提交号，仓库内不包含 TypeScript 源码）。
`scripts/build-deveco-code.sh` 编译 Rust 服务并写入
`integrations/deveco-code/runtime/<os>-<arch>/`（`bin/deveco` + `resources/models.dev.json` +
`resources/prompts/` + `resources/skills/`），
打包时复制到 `DevEco Code Desktop.app/Contents/Resources/agent/`。`service` 按以下顺序发现可执行文件：

1. `DEVECO_CODE_BIN`（仅开发调试用的显式覆盖）
2. 应用包 `Contents/Resources/agent/bin/deveco`、可执行文件旁的 `agent/`、`resources/agent/`
3. 工程内 `integrations/deveco-code/runtime/<os>-<arch>/bin/deveco`（`cargo run` 与调试构建）

不再搜索 `PATH` 或工作区 `.tools/deveco/`，正常使用不依赖任何外部 deveco 服务或命令。

服务端模块：`server.rs` 负责 HTTP/SSE 路由，`agent.rs` 实现 Agent 循环、工具编排与权限判定，
`tools/` 是内置工具注册表（`mod.rs` 定义工具清单、`execute_with_context` 与 `ToolContext`；
`arkts.rs` 提供 `arkts_static_check`，`design.rs` 提供 `compare_images` / `recognize_ui_components` /
`ux_truncation_check`，`websearch.rs` 提供 Exa / Parallel MCP 搜索），`prompts.rs` 读取
`resources/prompts/`（deveco-studio profile 的 `agent/{ask,debug,explore,compaction,summary,title}.txt`，
deveco-harness `0.4.0-test.rc2` 的 `agent/{build,plan,dfx}.txt`、`sections/rules/{common,glm-5-3}.txt`、
`sections/codebase/codebase-understanding.txt`、`tools/plan_{enter,exit,write}.txt`，
`session/*.txt` 模型家族与切换提示、`tools/*.txt` 工具说明与 `HDC_GUARD_NOTE`），`skills.rs`
收集 `resources/skills/` 内置技能（`hmos-design-to-arkts`、`customize-deveco`、`deveco-cli`、
`hmos-arkui-develop-skill`、`hmos-dfx-analyzer`、`ui-verification-with-deeplink`，支持多行 YAML
`description: >-`）并解析既有用户技能，`dev_env.rs` 探测 DevEco 环境并把 `~/.cache/deveco/bin` 的
`devecocli` / `hdc` shim 写入 `bash` 工具的 `PATH`（SDK `toolchains` 排在 shim 之前，`bash` 与
`arkts_static_check` 会剔除其他 DevEco 宿主遗留的 `DEVECO_CLIENT` / `DEVECO_CODE_HDC_*` 等变量）；
`deveco serve` 启动时及 `devecocli` / `hdc` 命令执行前调用 `dev_env::ensure_hdc_server` 预热
SDK `hdc` 服务，避免模拟器启动早于 hdc 服务而一直报告 `hdc list targets` 超时。`bash` 对
`devecocli emulator start` / `deveco-cli emulator start` 启用监督模式：单次尝试超时 90 秒，
检测到模拟器宿主进程启动后崩溃（输出 `did not appear in hdc list targets within the timeout` /
`Emulator Crash 00802003`）时自动重试，最多 3 次。macOS 打包生成的 `Info.plist` 包含
`NSCameraUsageDescription`：模拟器经 IDE 启动会继承 `__CFBundleIdentifier=com.deveco.code.desktop`，
缺少该用途说明时摄像头授权请求会被 TCC 以 `__TCC_CRASHING_DUE_TO_PRIVACY_VIOLATION__` 终止。
`build_system_prompt` 按模式选择上游 agent prompt
（build / plan / dfx 为 Harness 原文），对 build / debug / ask 注入 ArkTS codegen rules（按模型选择
`glm-5.3` 专用规则）与 codebase 路由段，再注入 `<env>`、项目指令（`AGENTS.md` / `CLAUDE.md` /
`CONTEXT.md`）、HDC guard、模式切换提示以及非 Ask 模式的 `<available_skills>`。`tool_definitions(agent, with_goal)` 按模式过滤
工具（ask 去掉 `edit` / `write` 并仅保留 `arkts_static_check` 等只读工具，debug 独享 `debug_exit`，
`plan_write` / `plan_exit` 仅 plan、`plan_enter` 仅 build，plan 移除 `edit` / `write`），
`evaluate_permission` 对 ask 收紧 `bash`（仅 `devecocli docs ...`）与 `webfetch`，并限定
`plan_write` / `plan_exit`（仅 plan）与 `plan_enter`（仅 build 询问）。`plan_write` 把计划写到
`<workspace>/.deveco/plans/<created>-<slug>.md`；`plan_enter` 切到 plan agent 并追加 synthetic 规划消息；
`plan_exit` 保持 plan 并返回 `awaitingApproval`，由客户端「计划已就绪」审批卡批准后再切 build。
`run_session` 每轮重新读取 `session.agent`，因此工具中途切换模式立即生效。`/debug <条件>` 把
会话切到隐藏的 `debug` agent 并记录 `metadata.deveco_debug`，`debug_exit` 工具或 `/debug clear`
退出并恢复进入前的模式；`/debug status` 直接回复当前调试状态。

`switch_cwd` 把会话工作目录写入 `metadata.deveco_cwd`（`session.directory` 仍是项目归属，不被改写）：
目标按当前工作目录解析相对路径，`canonicalize` 后必须是目录，并按 `AppScope/app.json5` 或
`build-profile.json5` + `oh-package.json5|json` 判定是否鸿蒙工程根目录；成功时发布 `session.updated`，
失败（目录不存在/非目录）保持原目标。`run_session` 在每轮模型调用和每次工具执行前通过
`session_work_directory` 读取有效目录，因此 `<env>` 工作目录、项目指令、`<available_skills>`、MCP
与 `bash` / 读写工具都会跟随；权限上 build / debug 直接放行，plan / ask / dfx 拒绝，且 plan / ask 的
工具清单不暴露该工具。客户端 `ai_tools` 增加 `switch_cwd` 活动文案（`已切换项目目录到 <path>`）与
`ToolGroupAction::SwitchCwd` 分组。

`dfx` 是 `/analyze`（FaultLog 故障分析）与 `/profile`（冷启动性能分析）共用的隐藏 agent：
`prompts::analyze_command` / `profile_command` 渲染 `prompts/command/analyze.txt`、`profile.txt`
模板（保留 `<DFX_USER_ANALYZE_ARGUMENTS>` / `<DFX_USER_PROFILE_ARGUMENTS>` 区块），
`GET /command` 暴露两个 `subtask` 命令，`POST /session/{id}/command` 以 `agent: dfx` 入队；
`enqueue_prompt` 记录 `metadata.deveco_dfx.returnTo`，`spawn_agent` 在 `run_session` 结束后调用
`restore_dfx_mode` 恢复进入前的模式并清除该标记（单次执行，不保留 DFX 模式）。
`dfx` 工具清单只有 `read` / `bash` / `glob` / `grep` / `question` / `webfetch` / `skill` / `websearch`，
权限上拒绝 `edit` / `write`，`skill` 仅放行 `hmos-dfx-analyzer`，系统提示词的 `<available_skills>`
也只列这一套。

`task` 子代理委派（对齐上游 `TaskTool`，`codebase-understanding` 段的 “Task with subagent_type=explore”
即指向它）：可见性为 build / debug / plan，`subagent_type` 限定 `explore` / `general` / `dfx`。
`agent::run_task` 为每次委派新建独立子会话（`parentID` = 父会话、`metadata.deveco_subtask{parent,agent,
description}`、沿用父会话模型），由 `run_session` 以子代理模式跑完整循环；`Store::list` 过滤带
`deveco_subtask` 的会话，使其不出现在侧栏但 `GET /session/{id}`、`GET /session/{id}/message` 仍可读，
客户端“打开任务”据此加载子会话历史。工具标题为 `<description> (@<agent> subagent)`（与客户端
`split_task_agent_suffix` 一致），输出 `<task id="…" state="completed"><task_result>…</task_result></task>`，
`metadata.sessionId` 让 `packages/agent` 的 `tool_subtask` 生成 `AgentSubtask`；传入 `task_id` 则复用
同一子会话追加消息继续（`append_task_message`），`background: true` 返回“不支持后台子代理”的错误。
子代理无法弹出审批，因此 `evaluate_permission` 在子会话（`metadata.deveco_subtask` 存在）把 `Ask`
降级为 `Allow`；子代理工具集：`explore` 仅 `read` / `bash` / `glob` / `grep` / `webfetch` / `websearch`
（`bash` / `webfetch` 直接放行，编辑一律拒绝），`general` 为 build 去掉 `todowrite` / `question` / plan
工具 / `switch_cwd` / 设计工具，`dfx` 同 DFX 模式；权限上 build / debug 放行 `task`，plan 只能委派
`explore`，ask 拒绝。

`packages/server/src/mcp.rs` 为内置服务提供 MCP 客户端：本地服务通过 stdio 启动子进程并完成
`initialize` → `notifications/initialized` → `tools/list` 握手，远程服务走 Streamable HTTP
（JSON 或 SSE 响应、`Mcp-Session-Id` 会话头、自定义请求头）。已连接服务的工具按
`<server>_<tool>` 命名注入 Agent 工具列表，`tools/call` 结果转换为工具卡片输出；调用前按
`mcp` 权限走现有审批流程。`GET /mcp` 返回状态表，`POST /mcp` 持久化并连接，`connect` /
`disconnect` / `auth/authenticate` 控制生命周期，配置保存在 `$DEVECO_SERVER_DATA_DIR/mcp.json` 并
与工作区/全局 `deveco.json` 的 `mcp` 配置合并。

`runtime` 在后台线程管理 `deveco serve --hostname 127.0.0.1 --port <free>` 进程或附着服务。
托管服务在 Unix 上使用独立进程组启动，退出、重连或就绪超时时向整个进程组先发 `SIGTERM` 再发
`SIGKILL`，确保服务及其派生的工具子进程一起回收；托管启动前会扫描并清理所属 IDE 进程已退出、
用户名仍带 `deveco_rune_<pid>` 标记的遗留服务，不会触碰存活实例、手动启动或附着的服务。托管服务启动后
还会派生一个独立进程组的 `/bin/sh` 看门狗，轮询 IDE 父进程与服务进程组：IDE 正常退出时由 `Drop`
回收服务并等待看门狗退出；IDE 崩溃或被强制终止时，看门狗在 1 秒级检测到父进程消失后向服务进程组发送
`SIGTERM`/`SIGKILL`，避免 `deveco serve` 作为孤儿长期驻留并累积资源。
客户端使用随机基本认证凭据调用会话、消息、权限、问题、模型和事件流 API，并把 SSE 事件投影为
`AgentUpdate`。工作区在使用前规范化为绝对路径，避免相对路径触发服务端 409。`NewSession` 只切换
本地新上下文，不删除远端历史；切换历史会话通过 `UseSession` 恢复远端上下文，`Reconnect` 重建连接
后重新附着当前会话；删除或清空本地会话通过 `DeleteSession` 请求服务端删除对应远端 session，
与 `UseSession(None)` 按命令队列顺序执行，断线或删除失败只记录日志而不阻断本地管理操作。
官方 `deveco` 模型调用经 `deveco::resolve_model` 显式绑定当前会话：`Session-Id` 原样传入当前 session
ID，`Chat-Id` 由 session ID 派生为稳定的 32 位十六进制串，避免官方网关因缺少会话亲和头进入限流错误分支；
Agent 工具循环与手动/自动摘要压缩共用这组请求头。OpenAI 兼容 SSE 解析同时识别 `event: error`
（Http 200 包裹的错误事件）与 JSON `error` 字段，返回可重试的流错误并交由既有错误卡展示，不再作为
空回复静默收尾。

编辑器内 AI 快速修改通过独立的 `AgentCommand::StartQuickEdit { request_id, prompt }` 与
`AgentCommand::FinishQuickEdit { session_id }` 执行，不复用也不替换聊天 `agent_session`。`StartQuickEdit`
在确认服务可用后调用 `create_session("编辑器快速修改")` 创建一次性远端会话，依次发出
`QuickEditStarted`（携带由桌面层生成并回传的 `request_id` 与服务端会话 ID）、`QuickEditAccepted` 或
`QuickEditFailed`，并把同一个选中模型传给 `prompt_async`。快速会话产生的事件在桌面层按 `request_id`
与临时会话 ID 双重匹配，只写入快速修改状态，不会进入聊天消息列表、计划或变更审阅基线；服务端请求
权限、提问或返回其它交互时快速修改会安全取消。`FinishQuickEdit` 对临时会话执行 `abort` 与
`delete_session`，覆盖取消、拒绝、接受、超时回到输入状态、关闭目标文件、关闭标签与切换工作区等生命周期。

`LoadSessionHistory` 通过 `GET /session/{id}/message` 回放尚未导入本地的服务端会话。`history`
模块把消息数组（并兼容 `{ "data": [...] }` 包装）投影为有界的用户文本、助手文本、思考过程、工具卡片、重试错误
和最新成功 `todowrite` 计划；`is_hidden_part` 统一识别 `synthetic: true` 与 `ignored: true`，保留未隐藏的
`reasoning` part 与其 part ID，跳过 step start/finish 以及隐藏的文本/推理，工具详情最多保留
40000 字符，最终只保留最近 200 条历史项；用户历史项保留 `info.id`，供后续分叉定位。桌面层仅在响应仍对应当前活动远端会话时应用结果，载入页
使用 Rune `Sequence` 脉冲与进入动效；失败时退出载入态并保留原服务端入口供再次点击，避免把失败占位
写成本地会话。

`ForkSession` 通过 `POST /session/{id}/fork` 提交所选用户消息的 `messageID`，响应只携带新远端
会话摘要；后台线程不直接切换活动上下文，仍由 UI 在验证原会话、活动会话和待处理请求都匹配后调用
`UseSession`，避免迟到响应污染用户已切换的对话。发送路径会为 `AgentPrompt` 预分配与服务端兼容的
升序 `msg_` ID 并写入 `messageID`，重试时重新分配且同步最后一条本地用户消息；服务端历史导入则从
`info.id` 恢复同一标识。远端分叉语义不包括目标消息，桌面层复制同一下标之前的本地记录，将所选用户
文本回填 `TextArea`，新建并持久化活动会话，再通过 `AgentInteractionFocus::Prompt` 把焦点交给输入框。
创建态只允许一个请求，按钮带脉冲圆点、禁用态与帮助文案；失败通过 `SessionForkFailed` 清掉待处理
状态并把焦点还给原按钮。`AgentConversationBranch` 随会话原子保存父会话、父远端 ID、目标消息 ID 与
`inherited_items`；归一化裁剪旧记录时会同步扣减继承数，消息流在准确分叉位置绘制带 `Sequence`
透明度/位移入场标记。首条提问的分叉可继承 0 条本地记录，归一化与存储层显式保留这种带远端 ID 的
分支会话，避免被旧的“空会话即丢弃”规则删除。

`SetSessionArchive` 通过 `PATCH /session/{id}` 提交 `{"time":{"archived": <unix 秒>}}` 归档，恢复时
显式提交 `0`（服务端不以 `null` 清除旧值，且列表会返回已归档会话）。客户端把响应中缺省或为 `0` 的
`time.archived` 归一化为未归档，并把该值随 `SessionArchiveChanged` 回传；请求未连接时先尝试重连，
仍失败则回传 `SessionArchiveFailed`。桌面层用 `AgentArchivePending` 只允许一个并发归档，并在回执到达时
校验会话 ID、远端 ID 与当前会话的远端标识；不匹配的迟到回执不会清掉正在进行的 pending，远端标识已
变化时丢弃结果并提示用户。成功后才调用 `AgentSessions::set_archived`，不改变 `updated_at`、会话顺序
或 `active`，归档成功后自动展开“已归档”分组；本地未关联远端会话的会话直接走同一状态路径。失败时保留
原状态并把焦点还给触发按钮。侧栏中活动会话与已归档会话保持原有相对顺序，键盘搜索索引按“活动会话在前、
已归档会话在后、服务端会话随后”与服务端结果拼接，与视图渲染顺序一致。

侧栏视图（`packages/app/src/app/ai_sidebar_view.rs` 中的 `AiSidebarView`）随 `AgentSessions` 持久化：`ordering`
保存 `manual` / `updated` / `created` / `attention`，`statuses` 只保存已知状态键，载入时按
`running`、`input`、`unread`、`failed`、`idle` 的固定顺序去重并丢弃未知值。每个本地会话的状态由
`sidebar_status_for` 按优先级计算：当前会话有待处理授权或提问为 `input`，有发送失败记录为 `failed`，
当前会话正在运行为 `running`，未静音且会话或通知未读为 `unread`，其余为 `idle`；“需要关注”排序按
`input`、`failed`、`unread`、`running`、`idle` 排名后按更新时间排序，其余排序只重排已分组到
置顶、普通、已归档段内的会话，`manual` 保持原有 `compare_conversations` 顺序。状态筛选多选时任一匹配，
筛选结果直接作用于 `workspace_session_groups`，因此侧栏渲染与键盘会话导航使用同一顺序；筛选期间不显示
没有本地状态的服务端会话，分组全部被筛空时侧栏显示可清除筛选的空状态，`Esc`、遮罩或再次点击视图按钮
关闭浮层。每组非置顶会话默认只渲染前 5 条，`App::ai_sidebar_limits` 记录本次运行内为各工作区
额外展开的额度（每次 +5），`sidebar_session_limit` 同时用于渲染与键盘导航计数，超过时追加“显示更多”
行；该额度是运行期状态，不写入 `agent-sessions.json`。

`SetSessionRevert` 对应外部服务的回退协议：提交 `messageID` 时调用 `POST /session/{id}/revert`，
服务端恢复该消息之前的文件快照并以该消息作为回退边界返回会话；提交 `None` 时调用
`POST /session/{id}/unrevert` 恢复快照并清除全部边界。响应把 `revert.messageID` 投影为
`SessionRevertChanged`，SSE 的 `session.updated` 则投影为同时携带回退边界与 `agent` 的
`SessionUpdated`。桌面层仅允许一个
并发回退请求，并在回执到达时校验会话 ID、远端 ID 与期望边界，迟到或已切换会话的回执会被丢弃；
失败发出 `SessionRevertFailed`，保持原消息、原计划与原边界，并把焦点还给触发的“回退至此”或恢复按钮。
回退边界作为 `revert_message_id` 随会话持久化。历史投影按边界截断消息并忽略已回退消息里的
`todowrite`，因此回退后计划和消息保持一致；活动会话观察到边界被其它客户端改变或清除时自动重新读取
`/session/{id}/message`。下一次发送前先截断本地回退尾部并清除本地边界，随后服务端在
`SessionPrompt.prompt` 中自动执行 `SessionRevert.cleanup`：删除从边界开始的旧消息并清除边界，
但不恢复快照，因此新提问替换被回退的尾段而不会把文件回滚掉。

`runtime` 同时维护模型目录、持久化偏好和当前选择：连接建立后立即读取 `/config/providers`，按
`deveco` 官方 OAuth > `source == "config"` > 其他 Provider 排序，并通过 `preferred_initial` 选中官方首选
模型；UI 把当前会话的有效偏好（会话自己的模型覆盖优先于全局回退）在 `Start` 之前以 `PreferModel` 注入，
避免重启或切换工作区后丢失。若模型列表加载失败或尚未
完成，`SendPrompt` 会补拉一次并在发送前确定模型，因此 UI 尚未回写选择时也不会退回服务默认模型。

Provider 凭证配置由 `RefreshProviderAuth`、`StartProviderOAuth`、`CompleteProviderOAuth` 与
`SaveProviderApiKey` 驱动：客户端读取 `GET /provider/auth` 与 `GET /auth`，把 OAuth / API Key 方式、
条件 prompt 和已配置类型投影为 `ProviderAuthLoaded`；授权启动、回调确认与密钥保存在独立线程执行，
成功结果经内部 `ProviderAuthSettled` 命令回到 runtime 主循环，再刷新凭证目录、模型列表和当前选择，
因此浏览器授权等待不会阻塞其他会话或 IDE 操作。凭证目录读取超时 20s，OAuth 启动与授权码交换 30s，
浏览器自动回调等待 5 分钟；敏感字段使用安全输入并在错误消息中脱敏，凭证不写入会话记录、摘要或日志。

自定义模型由设置页的 `model_settings` 模块管理，协议入口为 `PUT /provider-config/{id}` 与
`DELETE /provider-config/{id}/model/{model_id}`（`packages/server/src/providers.rs`）。服务端把新增服务商与
模型持久化到数据目录的 `custom-providers.json`，读取 `/config/providers` 时与内置目录及用户配置合并：
目录 Provider 追加的模型保留内置模型并标记 `custom: true`，自定义服务商标记 `source: "custom"`；Provider ID
限制为小写字母、数字、`-_.` 且禁止占用 `deveco`，模型 ID 允许 OpenRouter 等带 `/`、`:` 的命名空间并通过
路径段百分号编码删除，API 地址仅接受 `http://` / `https://`，重复模型会被拒绝。API Key 交给既有
`AuthStore` 保存而不是写入 `custom-providers.json`；移除最后一个自定义模型时，非目录 Provider 连同凭证一起清理。
桌面端 `AgentRuntime` 的 `AddCustomModel` / `RemoveCustomModel` 在工作线程调用 HTTP，经内部
`CustomModelSettled` 回到主循环后刷新凭证与模型目录再发出 `AgentUpdate::CustomModelSettled`，期间保留当前
模型偏好与有效推理档位，错误文本沿用 `redact_auth_secrets` 脱敏。设置页“模型”分类采用 `responsive_columns`
双栏：左列 `ai-model-provider-list` 滚动列出服务商（品牌、名称、ID、模型数、已配置绿点），点击
`ai-model-provider-choice-{provider_id}` 由 `ModelSettingsState.selected_provider` 记忆选择；右列
`ai-model-detail` 展示所选服务商的凭证状态、“配置凭证”按钮与 `ai-model-detail-models` 滚动模型列表。
官方服务商始终可见：`deveco::augment_providers_response` 在未登录或没有模型缓存时也会写入
`deveco` 占位条目（`source: "oauth"`、空 `models`、不写入 `default`），设置页的
`ensure_official_provider_group` 再把「DevEco Code」固定在服务商列表首位，凭证标签显示「未登录」，
右列 `ai-model-official-hint` 给出 HUAWEI ID 登录说明与 `ai-model-deveco-sign-in` 按钮（调用既有的
`open_provider_auth("deveco")`）；登录成功后清空模型缓存并重新拉取官方目录。内置服务的数据目录在
macOS 上是 `~/Library/Application Support/deveco-code`，与外部 `deveco` CLI 的 `~/.local/share/deveco`
相互独立，后者的登录凭证（缺少 JWT）不会被复用。
当前查看项由纯函数 `resolve_selected_provider` 解析：手动选择仍可见时优先，其次回退到当前选中模型所属
服务商，最后取首个可见服务商，所以搜索与“全部 / 已配置 / 自定义”筛选后不会指向被隐藏的服务商，添加
模型成功后右列自动切到新服务商。搜索、筛选、刷新、配置凭证、移除自定义模型与带可见标签的添加表单保持
原有行为；模型选择器底部“管理模型”按钮可直接打开该分类。调试夹具 `settings-models` /
`settings-models-add` / `settings-models-many`（4 + 80 个服务商 × 3 个模型）/ `settings-models-signed-out`
（无官方模型的未登录态）覆盖服务商选择、预填表单、左列滚动列表与官方登录提示。

`GET /agent` 目录同时服务主模式与子 Agent：`parse_agents` 跳过 hidden 项，把 `mode == "primary"` 的条目
投影为 `AgentMode`（例如 build / plan / goal），其余条目继续作为 `@` 引用的 `AgentSubagent`；首次连接、
重连与会话空闲后的刷新都会投影为 `ModesLoaded` 与 `SubagentsLoaded`。runtime 维护
`selected_mode`（默认 `build`），`AgentCommand::SelectMode` 在下一次发送前切换模式，`prompt_body`
仅在非空时把模式写入请求的 `agent` 字段；编辑器快速修改使用独立临时会话，不继承用户的计划模式。
`GET /session/{id}` 返回的 `agent` 与消息历史一起投影到 `SessionHistoryLoaded`；SSE 的
`session.updated` 投影为 `SessionUpdated`，同时携带回退边界与 `info.agent`。`EventFilter` 按会话
记住上次观察到的服务端模式，只有模式真正变化（或首次观察）时才把 `agent` 交给桌面层，避免标题等无关
会话更新在用户刚切换模式后把选择改回旧值；桌面层仅对当前主会话调用 `sync_agent_mode_from_service`，
同步模式按钮、`AgentConversation.mode` 与 runtime 的 `SelectMode`，从而实时跟随 `plan_enter` /
`plan_exit` 等服务端模式切换。桌面层把模式保存在 `AgentConversation.mode`，在会话切换、工作区恢复、
远端导入、历史回放与分叉时恢复并同步给 runtime；旧版 `agent-sessions.json` 缺少该字段时按 `build`
处理。输入区默认不显示 Build 模式胶囊，模式统一通过 `/plan`、`/ask`、`/goal`（以及手动 `/build`）
斜杠命令切换；`goal` 是客户端一等模式，存在目标时优先显示绿色准星 +「Goal」+ ×，点击 × 清除目标并
回到 Build，显式 Plan / Ask 优先于目标态。底栏模式胶囊只作为不可点击的状态标识，不再提供弹层选择器
与 `Shift+Tab` / `⌘.` 循环切换；切换模式不会清除草稿、上下文附件或模型选择。

`debug` 同样是客户端一等模式：`/` 菜单“模式”组固定为 `goal` / `plan` / `ask` / `debug`（`build`
默认隐藏），输入裸 `/debug` 只设置 `agent_debug_pending_enter` 并显示品牌紫烧瓶胶囊 + × 与调试占位文案，
随后第一条普通消息由 `start_debug_session` 改写成 `/debug <现象>` 命令提交（用户气泡仍显示现象正文），
之后由服务端粘性路由到隐藏的 `debug` agent；再次裸 `/debug` 等价 `/debug status`，`/debug clear` 或点胶囊
× 走 `exit_debug_mode`，经 `send_agent_command_preserving_draft` 发送 `/debug clear`（保留草稿、上下文与
撤销栈、不插入用户气泡），服务端在 `clear` 时取消仍在运行的回合并连同 `debug_reply` 一起补发
`session.status:idle` / `session.idle`。`observed_agent_mode` 识别服务端 `debug` 模式，
`restored_agent_mode` 在导入/回放时保留 `goal` 与 `debug`，未知模式回退 `build`。

上下文用量与模式共用同一套对话投影：`parse_models` 读取模型 `limit.context`（0 或缺省视为未知）到
`AgentModel.context_limit`，模型选择器在模型元信息行显示窗口大小。SSE `message.updated` 的 assistant
`info.tokens` 经 `message_token_usage` 解析为 `AgentTokenUsage`（input / output / reasoning /
cache.read / cache.write），非空时投影为 `AgentUpdate::UsageUpdated`；`EventFilter` 仅放行 assistant
消息，user 回放仍被拦截。`history` 回放时取最后一条未处于回退边界之后的 assistant 用量并随
`SessionHistoryLoaded` 返回，回退后的旧用量不会污染计数。桌面层把用量保存在 `App.agent_usage` 与
`AgentConversation.usage`（旧 JSON 缺省为 `None`），切换会话、重启、清空或服务停止时重置/恢复；
`context_tokens()` 与 deveco-code 的自动压缩口径一致，等于 input + output + cache read + cache write。
输入区底栏的 `ai-composer-usage` 显示百分比、已用/窗口与细进度条，75% 与 90% 分别切换琥珀/红色并在
无障碍帮助中给出五项明细；未知窗口时只显示已用 token。

模型推理档位由 `parse_models` 解析 `variants` 对象键并写入 `AgentModel.variants`：排除 `default`，按
minimal < low < medium < high < xhigh < max < 自定义 排序并去重，`AgentModel::supports_variant` 供桌面层与
runtime 共同校验。runtime 维护 `selected_variant`（`AgentCommand::SelectVariant`），切换模型会清空当前档位，
目录刷新或鉴权完成后重新校验档位是否仍受支持；普通 prompt 与斜杠命令只在当前模型支持该档位时把 `variant`
写入请求体，编辑器快捷修改不携带档位。桌面层把每个本地会话的模型与档位保存在 `AgentConversation.model`
（复用 `SelectedAgentModel`，加载时规范化 Provider / 模型 ID 并去掉 `default` 与空档位），同时把
`AgentSessions.selected_model` 作为旧会话、空白草稿和未记录模型会话的全局回退；`App.selected_model` 与
`selected_model_variant` 只是当前输入区的渲染缓存。切换会话或恢复工作区时先清空当前缓存，再按“会话偏好 →
当前有效选择 → 全局回退 → 模型目录首选”的顺序解析；目录暂未加载或模型暂时不在目录中时保留会话的原始偏好，
待 `ModelsLoaded` 后重试，不把临时回退写回已存在偏好。新建对话继承当前输入区的有效选择，分叉复制父会话
`model`，切换工作区时在启动新 runtime 前注入恢复会话的偏好。用户选择模型或档位会同时更新活动会话与全局回退
并原子写入 `agent-sessions.json`。模型选择器内的 `ai-model-picker-variant-row` 为当前模型提供默认与各档位快捷
选择，调用 `App::select_model_variant_in_picker` 只更新档位而不关闭选择器；底栏仅在选中非默认档位时渲染
`ai-composer-variant` 胶囊（宽屏显示“推理 · 高”，输入区窄于 760px 时收起为图标），“ai-model-variant-popover”
浮层继续提供默认与各档位选项，模型选择器与上下文检查页的模型行显示档位数量。

模型选择器（`model_picker_overlay`）不克隆模型目录，而是由 `App::refresh_model_picker_filter` 在查询、
收藏筛选或目录变化时计算一次 `ModelPicker.filtered: Vec<usize>`（按 Provider 首次出现顺序分组，收藏匹配走
`HashSet`，收藏计数同批缓存）。列表用 `col().growth(GrowthSpec).virtual_rows(...)` 只构建滚动视口附近的条目，
行键为 `ai-model-picker-{position}-{hash(provider_id, model_id)}`，并以 `ModelPicker.filter_revision` 作为
`virtual_rows_version`，因此打开、滚动与上下键移动的提交成本只与可见行数相关，不随模型目录规模增长；
`App::model_picker_scroll_to` 用同一行键调用 `Tx::scroll_into_view_in` 定位当前模型。输入框的 `on_change`
在编辑发生的同一轮刷新过滤结果并回到列表顶部，行内点击按 `provider_id` / `model_id` 选择模型
（`App::choose_model_by_id`），不依赖虚拟行下标。

上下文检查页的“Agent 资源”区由 `agent_resources_section` 构建，直接读取 `App.agent_skills`、
`agent_subagents` 与 `agent_commands` 目录：按“技能 / 子 Agent / 斜杠命令”分组显示数量徽标与胶囊，每组最多渲染
`MAX_INSPECTOR_AGENT_RESOURCES` 项并提示在输入框输入 `@` / `/` 搜索更多，目录全为空时显示连接服务后的空态。
`App::insert_ai_prompt_reference` 经 `insert_reference_at` 在光标或选区处插入 `@名称`，按前后字符与中文标点自动
补空格；`App::insert_ai_slash_command_reference` 经 `apply_slash_command_reference` 填入或替换首个 `/命令`
token，已有普通草稿时把命令放到输入框开头、保留草稿作为参数并把光标停在参数起始处。两者都会关闭输入区浮层与
选择器、重置提示词历史、写入提示并聚焦 `ai-prompt`，不自动发送。

斜杠命令目录通过 `GET /command` 读取，`parse_commands` 兼容数组与 `{ "data": [...] }` 响应，对名称做
去重并限制描述、来源、Agent、模型与参数 hints 的大小；首次连接、重连、手动刷新和一轮会话空闲后都会
更新目录，结果投影为 `AgentUpdate::CommandsLoaded`。`AgentRuntime::send_command` 在独立后台线程执行
`POST /session/{id}/command`，请求体包含 `command`、`arguments`、预分配且可排序的 `messageID` 和当前
`provider/model`；首次发送会按与普通 prompt 相同的流程连接服务、加载模型与 provider 并通过
`prepare_session` 创建远端会话。命令调用使用 30 分钟 HTTP 超时且不占用 Agent 工作线程，成功响应把
消息标识与最终文本投影为 `CommandAccepted`，传输或协议失败投影为 `CommandFailed`。

`ensure_builtin_agent_commands` 在服务端目录之前注入 40 个固定顺序的本地快捷命令（会话、工作区、模型/模式、
检查器及管理页），服务端同名项保留自身 `source`、说明和元数据并占据对应槽位；停止服务时重新生成纯本地目录。
服务端同名命令的上游英文说明由 `localized_server_command_description` 映射为中文（含 `/debug` 的模式说明），
内置槽位上的服务端项同样应用该映射。
`AiLocalCommand::from_command` 只有在 `source == "builtin"` 时才解析为本地动作，因此同名服务端命令不会被
本地实现劫持；只有 `goal` 与 `debug` 两个模式名无视 `source` 直接映射为本地 `Goal` / `Debug`，保证服务端
声明的同名命令仍以模式语义进入输入区；`/summarize` 仅在存在内置 `/compact` 且没有同名服务端命令时作为
本地压缩别名，否则归一为 `/compact` 走服务端命令。

`/fork`（可附带关键词）打开居中分叉选择器。`ai_fork_candidates` 只收集带非空 `message_id` 的用户消息，
先按时间顺序编号、再倒序显示，因此默认选中最新一条且标注“第 N 条提问”；查询已折叠空白、最多 180 字符的
单行预览、完整提问正文与序号，保留上下文与图片数量用于行内徽标，输入时即时筛选并保持最新提问优先。
`ai_fork_picker` 是带 `TextEdit` 与 `FilterSelection` 的模态状态，支持 `↑`/`↓`/`PgUp`/`PgDn`/`Home`/`End`/
`Tab` 选择、`Enter` 确认、`Esc` 关闭；确认后走与消息气泡按钮相同的 `fork_agent_message`，复用服务端
`POST /session/{id}/fork`、忙碌与并发锁校验、`AgentForkPending` 反馈和成功后回填输入框的流程。

桌面层在 `ai_commands` 中维护独立状态机。触发器只接受输入框首 token 的 `/`，要求光标仍在命令名内，
避免把正文、路径或参数中的斜线误判成命令；查询变化后重新筛选，空查询直接保留服务端顺序，非空查询按
精确名称、名称前缀、名称子串、说明/来源/hints 相关度排序。Esc 以文本、光标与目录签名记录 dismissed，
同一编辑状态不会在下一帧重新打开。内置本地命令优先由 `AiLocalCommand` 处理；服务端同名项因 `source`
不是 `builtin` 而保持远端发送，选择时只替换命令 token 并补一个分隔空格，不自动发送。提交时仅在解析为
服务端命令才走命令 API，未知 `/name` 继续走 `prompt_async`；
成功路径沿用回退尾段裁剪、变更基线、计划收起、标题更新与乐观用户消息，并把 `AiCommandPending` 绑定到
`request_id + message_id`。pending 同时记录是否见过 busy、idle 与 accepted，以处理 `busy → accepted →
idle`、`accepted → busy → idle` 以及无状态事件的即时响应：收到成功回执时若仍在运行则等待 idle，否则
立即结束；失败只撤销仍匹配该请求的乐观消息，并在输入框为空时恢复完整 `/name args`、保持命令面板
关闭、返回 `CommandPrompt` 焦点且保留错误提示。Rune 的 `ai-slash-popover` 使用
`COMMAND_POPOVER_ENTRY` 透明度/位移动效，`ai-slash-marker-*` 在选中切换时播放缩放与透明度动效，
命令条目提供 `Tab` 聚焦、辅助说明、悬停填充和按压缩放，列表导航会滚动到当前项。

`EventFilter` 跟踪 `message.updated` 中的用户消息 ID，忽略其 `message.part.*` 回放，避免用户输入重复
出现在助手消息里；同时把 part 元数据分为 `text`、`reasoning` 与忽略类型，分别投影为
`TextDelta` / `TextPart`、`ReasoningDelta` / `ReasoningPart`，`step-start`、`step-finish` 等类型仍被忽略。
`is_hidden_part` 将 `synthetic: true` 或 `ignored: true` 的文本/推理 part 归入忽略类型并清空其暂存 delta，
使后续不带类型的 `message.part.delta` 不会误入正文；命令结果投影 `parse_command_outcome` 同样过滤这两类内容。
由于 `message.part.delta` 不含 part 类型且可能早于 `message.part.updated` 到达，未知增量先进入有界暂存区，
在元数据确认后与最新快照做后缀去重合并；若类型为 reasoning 则整体改走思考通道，既避免误入正文，也不会丢失开头几个 token。SSE 监听线程设置 400ms 读取超时，断线或订阅
失败后以 1s 起步、16s 上限指数退避重连，`Reconnect`/`Stop` 通过停止令牌使其及时退出。显式传回 UI 的
决定只有权限允许、拒绝、模型选择和对话中止。

完成的 `todowrite` 工具事件会读取 `state.input.todos`，校验并限制为最多 200 项、每项 500 字符，
再投影为 `AgentUpdate::TodoUpdated`；未完成或失败的调用不会覆盖当前计划。桌面层把最新成功计划作为
当前任务列表，显示在发送区与检查面板，并随会话原子持久化，恢复历史会话时一并恢复。

## Debug

`deveco-debug` 通过子进程的标准输入/输出运行外部 DAP 适配器。协议层按 `Content-Length` 分帧并限制
单个消息大小；启动配置优先读取 `.deveco/launch.json`，兼容旧版 `.rune/launch.json`，再读取 `.vscode/launch.json`，并支持 JSONC 注释、
尾随逗号以及工作区、活动文件和环境变量占位符。配置未显式提供 `adapter.command` 时，会按类型选择本机
已安装的 `python3 -m debugpy.adapter`、`lldb-dap` 或 `dlv dap`，不会下载运行时或伪造调试器。

后台 worker 负责 initialize、launch/attach、configurationDone、断点同步、线程与调用栈、作用域和嵌套变量、
表达式求值、继续、暂停与单步，以及 stdout/stderr、terminated/exited 等事件。每条 DAP 请求使用递增序列号关联
响应；求值响应另外携带调用方的请求 ID 与栈帧 ID，使控制台结果和同一时刻的多个监视项不会混淆。未完成请求和
单帧、作用域、变量数量均有上限；适配器进程退出时只发送一次终止事件，并清理管道线程。该 crate 不依赖 UI，
集成测试会启动真实 Python 协议适配器验证握手、断点、栈帧、嵌套变量、成功/失败求值和退出。

桌面层只保存调试 UI 状态并把 DAP 事件投影为编辑器底部“调试”页签状态。断点、所选配置和监视表达式按工作区写入
`debug-state.json`；暂停后“调试”页右侧检查器显示调用栈、监视列表、变量树、启动配置与断点列表。监视项最多保存 64 个、单条表达式最多
512 字节，重复表达式不会重复添加；切换栈帧时为新请求分配 ID，只接受仍匹配当前请求和栈帧的响应，点击栈帧
会把源文件和行列同步到编辑器。调试控制台把表达式与当前选中栈帧提交给适配器，进程结束后清理暂停态但保留
控制台输出。编辑器底部面板的“终端”与“调试”是独立页签，切换不会终止目标；`debug_start_or_continue` 启动调试时切到编辑器视图并打开“调试”页签。

## LSP

`deveco-lsp` 不依赖 Rune。配置层优先读取 `.deveco/lsp.json`，兼容旧版 `.rune/lsp.json`，否则按 `PATH` 发现本机已安装的
`rust-analyzer`、`typescript-language-server`、`clangd`、`gopls`、Pyright/pylsp 和 JSON 语言服务器。
配置按扩展名显式映射 `languageId`，拒绝无效、缺失或重复的扩展名项，并记录可操作的警告。

协议层按 `Content-Length` 分帧，限制单个消息和头部大小；URI 转换拒绝非 `file:`、格式错误和越界路径。
每个服务器有独立 worker 线程和子进程，通过队列接收 `DidOpen`、`DidChange`、`DidClose`、补全、参数提示、悬停、定义、引用、重命名、代码操作、格式化和
关闭命令。初始化完成前的命令进入队列，避免丢失启动阶段打开的文档。worker 处理服务器的
`workspace/configuration` 与 `workspace/workspaceFolders` 反向请求，拒绝 `workspace/applyEdit`，
并为不影响文档的常见刷新通知返回空结果。请求 ID 与文档版本共同关联响应，服务器退出会带回 stderr 尾部和
状态事件；关闭和异常退出均有等待上限并回收子进程。

应用侧 `lsp_workspace` 维护配置、服务器相位、打开文档版本与文本指纹、诊断和请求上下文。只有当文本
指纹变化时才发送 `didChange`，关闭标签会发送 `didClose` 并清除该文件诊断。LSP 的 UTF-16 行列在边界
处转换为 UTF-8 字节偏移，再转换为应用的字符行列诊断；补全 snippet 展开为纯文本并保留服务器 `textEdit`
替换范围，带 `additionalTextEdits` 的条目不进入补全列表，避免不完整地应用导入修改。定义、完成和失败
事件只接受当前请求、当前活动路径和当前版本；服务器返回的定义位置和引用位置必须规范化后仍位于工作区且为
有界文本文件。引用结果按路径和字节位置去重排序并限制数量。

`textDocument/rename` 的响应优先解析 `documentChanges`，回退到 `changes`；带 `kind` 的创建、rename 或删除
文件操作会被拒绝。桌面层先按路径限制、文件数上限、打开文档版本、UTF-16 范围、字符边界和编辑重叠完成全部
预检，再从未打开文件写入磁盘；任一写入失败会用旧文本回滚已写文件。已打开缓冲随后以整文件撤销组更新，
最后重算工作区分析、Git 状态和文档同步。服务器错误、返回空编辑、范围无效或写入失败时，应用会检测文档与
光标是否仍匹配原请求，再回退到本地符号重命名。

`textDocument/codeAction` 以当前选区为范围；没有选区时扩展到当前行并排除 CRLF 的 `\r`。请求上下文携带与
该范围重叠的原始 LSP 诊断，最多 100 条。协议层只保留禁用项为空、没有附带 `command` 且带有效
WorkspaceEdit 的 CodeAction，最多 200 条；桌面层再把每个 WorkspaceEdit 转换为工作区相对路径的字节编辑，
丢弃空操作、越界、重叠或涉及不可写文件的候选。每个转换结果同时保存源文本指纹，代码操作面板应用前会再次
核对当前路径、光标与完整缓冲文本，防止停留面板期间文档变化后使用过期范围。只有用户选中操作后才写入磁盘
或缓冲区。

`textDocument/formatting` 携带当前文档 URI、服务器版本与 `tabSize`/`insertSpaces` 选项，协议层把 `null`
视为空编辑列表，并拒绝非数组、缺少范围或 `newText` 的结果，最多接受 20,000 条编辑。工作区层按文档版本
匹配响应，再用与 WorkspaceEdit 相同的 UTF-16 到 UTF-8 字节转换过滤空操作，并拒绝越界、拆分代理对与
重叠范围。桌面层把请求绑定到请求 ID、工作区相对路径和 `Arc<String>` 完整缓冲指纹；响应回来时再次核对
活动文档与文本，任一变化都丢弃为过期结果。有效编辑以单个撤销组替换缓冲，并按编辑重映射主选区的两个
端点；空编辑列表报告文档已符合格式要求。请求失败、服务器不可用或响应无效时，TypeScript、JavaScript
文档回退到内置格式化器，其他语言显示语言服务器错误。

`textDocument/hover` 在指针停留约 350ms 后发送，请求绑定编辑组、文档 ID、路径、光标字节位置与标识符范围。
响应回来时会再次核对文档版本、活动标签与编辑器视图，并把 UTF-16 range 转换为 UTF-8 字节范围后做越界与
字符边界校验；Markdown 代码围栏、控制字符和超长内容会被清理，最多保留 4000 字符。桌面层通过
`CodeLayoutHandle` 的 `CodeLayoutSnapshot` 把指针位置反查为源码标识符，用 `TextHighlight` 高亮该标识符，
浮层锚定到对应字符位置并限制宽高与行数、自动避让窗口边缘。移动指针、切换标签/文档/视图或按 Esc 都会取消
待处理请求并清除浮层；语言服务器失败、返回空内容或过期响应时不显示浮层。

`textDocument/signatureHelp` 由输入 `(`、`,`、`⌃⇧Space` 或已有提示时的后续编辑触发，请求携带服务器版本与
`SignatureHelpContext` 的调用、触发字符或内容变更原因。协议层解析字符串形式或 UTF-16 offset 形式的参数
label、参数文档、重载文档、`activeSignature` 与 `activeParameter`，过滤空项并限制重载、参数和文本规模。
桌面层以字符串、模板字符串、行/块注释感知的扫描器找到最内层未闭合调用，并统计其中顶层逗号作为本地
活动参数；服务器值优先，越界值钳制到有效范围。`CodeLayoutHandle` 快照为弹出位置提供字符锚点，浮层标出
当前参数、重载序号与文档并避让窗口边缘；编辑继续时刷新，出现内层调用会替换外层请求，`)`、离开调用、
失焦、切换文档/标签/视图或 `Esc` 会取消请求并清除浮层。`↑`/`↓` 与 `PageUp`/`PageDown` 在多个重载间循环。

诊断在 `App::all_diagnostics` 中与内置源码诊断和任务输出诊断按路径、行列、消息去重合并，问题计数、
问题面板和编辑器行标记读取同一结果。补全、`F12`、`⇧F12`、`F2` 和 `⌘.` 在服务器可用时异步执行；前四项遇到
失联、请求错误、不受支持的 WorkspaceEdit 或空结果时会回退到本仓库的本地补全、引用与分析结果，代码操作则
明确报告没有可安全应用的候选。服务器失败时只失败归属于该服务器的待处理请求并清除其诊断；后续文本修改或
显式补全/定义操作会重新启动进程并重新发送 `didOpen`。状态栏展示未配置、待启动、启动中、就绪、
部分可用和不可用状态，悬停详情列出配置来源、每个服务器的命令与错误。

## Desktop

桌面状态由 `App` 统一持有：

- `Workspace` 快照和文件监听器。
- 打开的 `Document`、活动标签和未保存缓冲。
- 当前 `WorkspaceAnalysis`。
- Git 状态、提交输入、分支/历史/Stash 辅助数据、Diff 视图和破坏性操作确认状态。
- 工作区搜索结果。
- 终端 PTY 与 ANSI 快照。
- 调试配置、断点、DAP 会话、调用栈、变量树与调试控制台。
- LSP 配置、服务器运行时、文档版本、转换与实际诊断，以及补全/参数提示/悬停/定义/引用/重命名/格式化/代码操作请求和待回退目标。
- 悬停候选、悬停请求、参数提示请求/浮层与 LSP 悬停浮层状态，以及两个编辑组共享的 `CodeLayoutHandle` 快照。
- 外部 AI 会话、流式文本、工具状态、任务计划、人工审批，斜杠命令目录、菜单与在途回执，以及技能、子 Agent、历史会话和文件的多来源 `@` 引用状态。
- 编辑器设置、符号筛选、自动保存时钟和待确认的 Git 操作。
- 编辑器与 AI 两个一级工作区，右侧检查区标签页，以及按工作区隔离的 AI 会话历史。

编辑器模式采用接近 VS Code 的平直工具型布局：40px 标题栏右侧以“编辑器 / 对话”文字按钮显式切换两个
一级视图，48px 活动栏只保留图标和细窄选中指示条，项目或搜索/Git 侧栏与中央编辑区贴合，底部为 28px 状态栏。
主面板使用 0 圆角并由 1px 分隔条或背景明度区分，弹层才使用 6px 圆角；`theme.rs` 采用中性深灰背景、低饱和
工具蓝与语义状态色，不使用星光图标、渐变或大面积强调色。
主侧栏、编辑区、底部面板、终端双栏、调试检查器以及 AI 的左栏、检查区使用 Rune `SplitPane`
组织，支持拖拽、键盘步进和双击恢复默认比例。分栏比例由 `pane_layout::PaneLayout` 维护并原子写入
`layout.json`，缺失字段回退默认值。`instance.rs` 在 GUI 启动前以 `flock(LOCK_EX | LOCK_NB)` 获取
`instance.lock`，阻止同一用户同时启动多个 IDE 实例与各自的托管 `deveco serve`；命令行 `--version`、
`--workspace-info` 与 `--agent-info` 查询不占用实例锁。编辑器岛在标签栏下方提供路径面包屑，状态栏的 Git 分支和问题
计数是可点击入口。状态栏在行列号旁实时汇总当前编辑器的选区：先合并重叠范围，再按 Unicode 字符统计已选数量，
并以选区实际覆盖的文本行计算跨行数，多个光标无论是否带有选区都会显示光标数；结果以带淡入和轻微上移动效的
只读徽标呈现，单光标且无选区时不占空间。

标题栏由 `workbench::titlebar_uses_compact_layout` 在窗口宽度低于 820pt 时启用紧凑布局：隐藏
`navigation-controls`（`⌘[` / `⌘]` 历史导航仍保留）并把 `workspace-activity-button` 收成图标 + 状态徽标，
不渲染“活动”文字；项目控件、右侧快速操作和“编辑器 / 对话”视图切换保持完整，避免跨工作区徽标变宽时把
最右侧视图按钮挤到窗口外。全屏遮罩式弹层（模型选择、Provider 凭证、模式选择、历史分叉、会话确认、命令
面板、工作区替换确认与行内批注）统一使用 `.w_full().max_w(preferred).min_w(0)` 加左右安全边距；
`dialog_vertical_bounds(window_height, preferred_top, preferred_max_height)` 同时把顶部位置限制在窗口高度的
12% 内并计算可用最大高度，内部列表用 `.shrink().min_h(0.0)` 在短窗口中收缩滚动，不再以固定 620–680pt
宽度或固定 `pt` 偏移溢出窗口。

对话视图由 `⌘2`、`⇧⌘A`、标题栏“对话”按钮或会话操作切换，使用独立的三栏工作台：可调宽的左栏显示导航、
新对话、当前项目与历史会话；中间为可滚动对话流和固定 `TextArea` 输入区，助手内容用 Rune
Markdown 渲染；窗口宽度不小于 1280px 时右侧以可调宽分栏显示检查区，提供复用 `CodeEditor` 的文件编辑、
项目文件树和上下文/模型/服务面板。窄窗口改为右侧 360px 覆盖抽屉，通过“检查”按钮或命令面板打开，
点击遮罩、头部关闭按钮或再次点击按钮关闭，避免挤压对话区。检查区标签正文按检查器类型使用独立动态键，切换时旧页
退出、新页以透明度与轻微上移入场；覆盖抽屉从右侧滑入，关闭时滑出并淡出。面板显隐与一级工作区切换
复用同一套 `Transition`，不会以瞬时替换打断对话上下文。空会话顶部显示 AI 服务状态与一句任务引导，
下方以工作区/选区上下文条保留当前范围，并按“当前选区、当前文件、无活动文件”生成四种场景卡片。选区
场景提供解释、检查修复、重构与补测，没有选区但有当前文件时提供解释文件、审查、补测与实现，无文件时
回到工作区结构、检查、实现与重构规划。卡片采用 `WELCOME_CARD_ENTRY` 的透明度与 8pt 上移动效并按序号
错位入场，支持 `Tab` 聚焦、辅助说明、悬停描边/填充和按压缩放；点击调用 `use_suggestion`，只通过
`TextEdit::replace_text` 填入提示词并聚焦 `ai-prompt`，不触发发送，真正投递仍由输入区的明确“发送”
动作或 Enter 完成。场景入口在 `ai-welcome-scenes-<模式>` 的单行 `.scroll_x()` 视口中横向排列，
该滚动容器使用自身作用域并测量 viewport 宽度，内部 `ai-welcome-scene-list` 测量内容总宽度，边缘以
`ScrollFade` 渐隐，避免窄窗口折行挤压输入卡；仅内容宽度超过 viewport 时，在 `ai-welcome-scenes-row`
尾部渲染 `ai-welcome-scenes-next` 圆形按钮。按钮读取当前滚动偏移，未到末尾时滚动到最后一个场景，已到
末尾时回到首个场景；场景滚动容器通过 `.on_scroll_offset` 把 `welcome_scene_scroll_at_end` 结果写入
`ai_welcome_scene_arrow: Live<f32>`，驱动箭头在 0 与 π 之间平滑翻转，切换模式或会话时复位。
场景条按当前模式重建并在挂载时把活动胶囊滚入视野，方向键与 Home/End 移动焦点后，
通过 `tx.scroll_into_view_in` 同时把目标滚入纵向欢迎视口和横向场景条。对话与检查区分别使用编辑器
底色和侧栏底色，场景卡片只在内容区承载可执行入口。活动场景胶囊叠加低透明度语义色投影，当前或
批量勾选的会话行使用克制品牌投影，运行中的输入卡在品牌边框、顶部呼吸进度条之外增加柔和投影；
三者均只表达活动状态，不扩大到普通行或静态卡片，避免窄窗口出现溢光与内容裁切。

输入区底栏 `ai-composer-footer` 通过输入卡片 `ai-composer` 的 `.on_layout_tx` 把实际宽度记录到
`App.ai_composer_width`，减去内边距后交给 `composer_footer_fit` 选择折叠级别。`ComposerFooterContent`
汇总工作区、权限、上下文、非默认模式、状态、推理档位与模型名称，`composer_footer_width` 用
`rune::text::measure` 按各控件真实字号测量并加上图标、内边距与 4px 间距，得到任意折叠状态的整行宽度。
适配器按“隐藏推理档位胶囊 → 收起选择器箭头 → 状态点 → 上下文文字 → 工作区文字 → 非默认模式文字 →
权限内边距 → 模型箭头 → 隐藏工作区 → 隐藏上下文 → 隐藏模式图标”的顺序逐级折叠，每一步都把剩余宽度
在 72–240pt 之间分配给模型名称（`model_label_w`），再通过 `truncate()` 省略超出部分，因此 `+`、语音、
排队/停止与发送按钮始终留在卡片内。默认 Build 模式不生成模式胶囊，`mode_chip_label` 以大小写不敏感
方式识别服务端的 `build` 变体；工作区选择器打开时强制保留 `ai-composer-workspace` 锚点。输入卡片上的
`.preserve_focus_on_press(true)`、`.press_on_down()` 与 `on_press` 让点击留白、内边距或底栏空隙时把光标
移到草稿末尾并聚焦 `ai-prompt`，子按钮各自消费按压事件，不会触发该回退。

AI 侧栏与对话主区的顶栏由 `ai_summary::sidebar_header` 与 `ai_mode::conversation` 共同构成：两者高度固定
44px、水平内边距与底部分隔线一致，使侧栏“对话”标识与对话标题基线对齐。侧栏顶栏右侧只保留
`ai-session-export`（导出当前会话为 Markdown，无消息时禁用）、`ai-session-summary`（摘要切换按钮，
`expanded` 反映面板状态）与 `ai-sidebar-more-button`（“更多”浮层入口，有未读通知时图标变蓝并可带未读徽标）
三个 26px 圆形图标按钮；对话标题栏右侧仅显示阶段状态、检查器开关和 `ai-session-menu`（`⋯` 会话操作），
导出/复制等低频动作从主标题栏移除。`App::ai_summary_open` 控制侧栏在会话列表与摘要面板之间切换：
`ai_mode::sidebar` 在摘要开启且存在活动会话时返回 `ai_summary::summary_sidebar`，包含共享顶栏、
`ai-summary-panel` 与 `sidebar_footer`；摘要内容由 `summary_panel` 生成，依次提供概览
`ai-summary-overview`（标题、工作区/模式徽标、阶段与模型、上下文用量）、输出内容 `ai-summary-outputs`
（`collect_summary_outputs` 对 `active_change_reviews()` 按路径去重并保留最新审阅，行点击调用
`select_change_review_file`）、计划 `ai-summary-plan`（`todo_counts`/`todo_current_text` 或
`latest_plan_written_file`）、后台进程 `ai-summary-tasks`（`background_task_rows`）、来源计数
`ai-summary-sources`，以及存在时展示的最近一次压缩摘要 `ai-summary-compaction`（点击展开并滚动到对应
`ai-item-*`），底部 `ai-summary-actions` 提供导出与复制 Markdown；两个按钮均 `.grow(1.0).shrink().min_w(0.0)`
并让图标与可见短标签“导出 / 复制”居中，完整动作名分别保留在 `.label(...)` 与 `.help(...)` 中，因此在 216px
最小侧栏宽度和 286px 抽屉中都能完整显示而不依赖省略号。
`App::ai_sidebar_more_open` 控制锚定在
`ai-sidebar-more-button` 下方的 `ai-sidebar-more-popover`（`push_overlay` 先放置关闭用的无头遮罩），复用原有
稳定键 `ai-skills-button`/`ai-automations-button`/`ai-memory-button`/`ai-mcp-button`/`ai-notifications-bell`/`ai-back-editor`
并带启用或未读徽标；点击条目、遮罩或 `Esc` 关闭浮层，`Esc` 同时支持收起摘要面板并恢复焦点。摘要与“更多”
状态不持久化：`leave_ai_mode`、`enter_editor_mode`、`switch_workspace_with_session_tabs`、`new_chat`、
`reset_active_agent_conversation` 以及打开 `ai-sidebar-view-popover` 时复位，`toggle_ai_summary` 打开摘要时会
关闭侧栏视图浮层；`modal_blocks_file_drop` 在“更多”浮层打开时阻止文件拖放。

`ai_prompt_history::PromptHistoryStore` 把已发送提示词作为全局历史原子写入用户配置目录的
`prompt-history.json`，也可由 `DEVECO_RUNE_PROMPT_HISTORY_PATH` 指向隔离文件。文件带版本号，加载与每次
记录都按“最新在前”归一化：最多 200 条、总文本 2 MiB、单条 1 MiB，超长单条按 UTF-8 字符边界截断，
仅对当前头部做去重；捕获发送失败时通过 `remove` 删除匹配项。`agent-sessions.json` 中原有用户消息仍由
`combined_ai_prompt_history_entries` 与全局列表合并，因此升级前保存的会话也可直接召回，但不重复写入消息存储。
`App::send_prompt` 在普通消息真正清空输入或队列入队成功后记录，已知斜杠命令按 `invocation.display()` 记录，
`apply_agent_command_failed` 在恢复命令草稿时移除对应记录；草稿与鼠标点击不会写入历史。

`AiPromptHistoryState` 同时维护线性召回与 `Shift+↑` 搜索。普通浏览只从空输入框开始：`↑` 初次进入最新项并
保存原草稿，之后 `↑` 增加索引、`↓` 减小索引，最新项之前的 `↓` 或 `Esc` 恢复草稿；导航文本变化时
`reconcile_text` 结束浏览，让后续按键重新交给 `TextEdit`。搜索打开时复制同一有界列表与候选项下标快照，
搜索框由独立的 `ai_prompt_history_search` `TextEdit` 承载并接管焦点；查询用去除首尾空白后的小写包含匹配，
结果从 0 开始且上下移动会钳制在两端，不循环。当前结果通过 `shown_text` 实时预览到输入框，空结果预览恢复
搜索前草稿；`Enter` / `Tab` 取出选中项并重置状态，`Esc`、空搜索退格或点击“+”等会先取消搜索并恢复草稿，
避免把预览误当用户输入。发送、斜杠命令失败恢复、会话恢复/切换/清空、工作区切换与快捷插入仍调用
`reset_ai_prompt_history`。线性浏览显示 `ai-prompt-history-hint`，搜索显示
`ai-prompt-history-popover`，两者沿用当前输入卡片配色与 `COMMAND_POPOVER_ENTRY` 入场。
对话流视口使用 `ScrollSpec { stick_bottom: true }` 保持流式跟随。`on_scroll_tail_gap_if(120)` 只在跨越阈值时更新
`ai_far_from_bottom`，负责焦点与无障碍状态；`on_scroll_offset` 同时计算尾部距离并写入 `Live<f32>` 与
`Live<[f32; 2]>`，驱动浮钮的透明度和 12pt 位移。观察器触发的视图重建会被 Rune 作为瞬时提交，因此动效不依赖
节点挂载/卸载，而由常驻绑定的弹簧曲线完成：越过阈值后上移淡入，回到末尾后下沉淡出。隐藏态浮钮仍保留稳定
键，但设置 `inert`、`a11y_hidden` 并禁止聚焦，因而不接收 Tab、点击或悬停；激活后调用
`scroll_to_bottom("ai-messages")`、恢复输入框焦点、播报状态并重新启用贴底跟随。响应/空闲状态只替换按钮文案与
脉冲圆点，不重建浮钮，保证动画不中断。
对话消息导航 `ai-message-nav` 对齐 OpenCode 的 `MessageNav`：`agent_message_nav_items` 仅收集用户消息，
最多保留最近 18 条，更早消息以 `+N` 汇总；至少两条时在 `ai-messages-frame` 右侧居中覆盖
`ai-message-nav-layer` 轨道，当前项以加宽蓝色刻度高亮，`ai_message_nav_active` 保存手动选择，切换会话或
回到底部时清空。点击刻度更新活动项、调用 `tx.scroll_into_view_in("ai-messages", "ai-item-{index}")` 并播报；
导航显示时消息列增加 52pt 右内边距，“回到底部”浮钮的右偏移从 18pt 调整为 48pt，使代码块表头按钮与浮钮
都不会与轨道重叠。
检查器“编辑”页复用 `TabStrip`（键 `ai-editor-tabs`）与主编辑器同一套标签能力：文件图标、预览眼睛图标、
未保存色点、双击固定、右键菜单、关闭、拖拽重排和 `TabOverflow::Scroll` 溢出滚动都由标签条统一处理，
回调复用 `activate_tab_in_editor_group`、`pin_tab_by_id`、`open_tab_context_menu`、`request_close_tab`
与 `reorder_tabs`。活动文档包在 `ai-editor-document-{id}` 中，以透明度加 4pt 位移的 `Transition` 入场；
标签栏与元信息栏合计占用 58px，编辑区高度按检查器高度预留 96px。AI 模式下 `editor_focus_key` 始终返回
`code-editor-{index}`，即使从编辑器模式遗留 `editor_split`，检查器文档切换后也能正确聚焦；
检查器标签头是键为 `ai-inspector-tabs` 的 Rune `tablist` + `focus_group`，但只渲染
`ai_inspector_tabs::AiInspectorTabs` 中按需创建的页签：`open` 只保存已经显式打开的页签，`active`
指向其中之一；`+` 按钮（`ai-inspector-new-tab`）与空页签条显示键为
`ai-inspector-new-tab-page` 的新建页，列出编辑、文件、上下文、计划、变更、任务、终端、浏览器
八种检查器供用户创建，已创建项带“已打开”徽标。页签切换、关闭与焦点恢复由
`focus_ai_inspector_tab` / `close_ai_inspector_tab` 统一处理，关闭最后一个页签后回到新建页并聚焦
`+`；每个页签带独立关闭按钮，`checked`/`focus_selected` 同步当前页，`←`/`→`/`Home`/`End`
漫游与横向 `ai-inspector-tabs-scroll` 溢出滚动沿用原有语义。应用级 `⌥⌘1`–`⌥⌘8`、命令面板与
程序化入口（打开文件、上下文附件、终端、浏览器、任务、变更、计划）通过 `show_ai_inspector_tab`
按需创建对应页签并展开检查器，只有“编辑”页签激活时才显示保存按钮；`show_ai_inspector_panel` /
`hide_ai_inspector_panel` 统一维护宽屏内联、窄屏抽屉与新建页状态，重新显示时恢复已创建页签的最后
激活项，没有任何页签时显示新建页。`ai-workspace` 的布局回调持续记录 `ai_layout_narrow`，因此
显隐判断在宽屏内联与窄屏抽屉之间不会混淆。检查器“文件”页另提供键为 `ai-project-filter` 的筛选框，
点击文件会复用项目树打开回调并切到编辑页。
对话标题栏左侧新增 `ai-toggle-sidebar` 侧栏开关，`⌘B` 在 AI 视图复用同一 `App::toggle_ai_sidebar`。
`ai_sidebar_visible` 保存宽屏折叠状态，`ai_sidebar_narrow` 由 `ai-workspace` 布局回调按 880pt 断点维护；
窄屏下 `ai_sidebar_overlay` 控制 286pt 左侧抽屉与遮罩，打开抽屉会先关闭 `ai_inspector_overlay`，
打开检查器或显示 `/summary` 也会反向揭示对应面板。点击遮罩、按 `Esc`、切换/新建会话、
在抽屉中点击当前会话（`select_conversation_with_tab_mode` 的已激活快捷返回分支）与离开 AI 视图都会关闭抽屉
及锚定在侧栏按钮上的浮层，宽屏隐藏侧栏时清掉
侧栏浮层避免失去锚点，主区则占满剩余宽度。
输入区底栏的 `+` 打开独立浮层 `ai-context-popover`：`push_context_menu_overlay` 把它挂到全局 overlay 层，
通过 `anchored("ai-context-menu-toggle", Side::Top, Align::Start, 8.0)` 锚定在按钮上方并限制在
`ai-conversation` 内，因此不会作为输入卡片子元素改变卡片高度。浮层宽 404pt，`context_menu_max_height`
按窗口高度计算卡片上限（570pt 与可用高度取小），主体 `ai-context-popover-scroll` 上限 480pt，根列与滚动列
均 `.shrink().min_h(0.0)`，并带 12pt 滚动渐隐与 10pt 滚动边距，保证底部键盘提示固定可见；
外层透明遮罩负责点击外部关闭，`handle_ai_context_menu_key` 处理 `Esc` 与键盘导航，
`context_menu_focusable_keys` 按当前文档、选区、终端、浏览器与计划状态过滤可用条目，
`context_menu_focus_index` 实现 `↑` / `↓`、`Home` / `End`、`Tab` / `Shift+Tab` 边界与循环；
打开后默认聚焦 `+` 按钮或键盘首项，`Enter` 走条目自身的可访问按压动作。顶部先提供“命令”和“引用上下文”，
再以分隔线区分明确附件，底部的“工作区与计划”分区提供项目规则、工作区记忆，并在存在任务时提供当前计划入口。
斜杠命令、`@` 引用、命令搜索与提示词历史同样不再进入输入卡片内容流：`push_composer_suggestion_overlay` 在
`view()` 中把当前唯一的建议浮层挂到全局 overlay 层（位于 `+` 菜单、权限、档位等菜单浮层之下），按
`composer_suggestion_kind` 的 `History → CommandMenu → Slash → Mention` 优先级选择，
`composer_suggestion_width` 用 `ai_composer_width` 减去 `COMPOSER_HORIZONTAL_INSET` 并夹在 280–854pt 之间，
以 `anchored_fit("ai-composer", Side::Top, Align::Start, 8.0)` 浮在输入卡片上方，并限制在 `ai-conversation` 内。
这些浮层不带遮罩、根节点启用 `preserve_focus_on_press(true)`，因此点击空白不夺走输入框焦点，浮层内的搜索框与行仍可正常聚焦；
滚动容器加 `.shrink().min_h(0.0)` 让 `anchored_fit` 在矮窗口里压缩列表而不是溢出；`ai-prompt-history-scroll`、
`ai-command-menu-scroll`、`ai-slash-scroll` 与 `ai-mention-scroll` 统一附加 12pt 滚动渐隐和 8pt 滚动边距，
键盘移动选中项时同步滚动，短窗口下最后一行也不会被硬切。失焦收起由 `poll` 调用
`dismiss_ai_suggestions_when_unfocused` 完成：只有焦点离开 `ai-prompt` 且不在对应浮层内时才收起，
斜杠命令与 `@` 引用通过 `dismiss_ai_command_suggestions` / `dismiss_ai_mention_suggestions` 记录当前签名避免立即重开，
命令搜索清空查询，提示词历史搜索调用 `dismiss_ai_prompt_history_search` 还原草稿；非 AI 模式下同一函数负责清理残留状态。
`handle_ai_mention_key` 的方向键移动还会调用 `reveal_selected_mention` 滚动到 `ai-mention-scroll` 里的选中行。
这两项与直接键入 `/`、`@` 共用状态机：`open_ai_mention_menu` 在光标处插入 `@`（前一个字符非空白时补空格）
并调用 `sync_ai_mentions`；`open_ai_command_menu` 在空输入时补 `/` 并走内联 `AiCommandState`，已有草稿时
打开带独立 `ai_command_menu_query` 搜索框的 `AiCommandMenuState`，不改动正文。菜单搜索按名称、说明、来源
和提示过滤并循环选中，`↑`/`↓` 用 `scroll_into_view_in` 跟随时滚动；`Enter`/`Tab` 复用
`insert_ai_slash_command_reference`，把 `/命令 ` 放到开头并把原草稿保留为参数，`Esc` 关闭并回到输入框。
输入框聚焦时另有键盘入口：`⌘U` 打开原生文件选择器并把选中文件交给
`add_workspace_file_to_ai_context`，`⌘'` 打开模型选择器。`+` 菜单的
“选择文件…”与 `⌘U` 复用同一附件校验路径；这些快捷键只在 AI 输入框聚焦且没有冲突修饰键时接管，
避免抢占编辑器原有的代码操作快捷键。
工作区切换浮层按“当前工作区、已固定、工作区、已归档”分组，行内固定、归档/恢复、分组内排序和移除按钮
复用同一 `recent_projects` 状态；活动项目即使没有历史会话也出现在侧栏和浮层，归档项目不进入普通侧栏分组，
但会保留在归档区并继续参与跨工作区搜索。当前工作区只能固定，不能归档或从工作区库移除。底部“打开文件夹…”入口
保持工作区切换语义，同一浮层显示每个工作区的会话数。
缺失工作区恢复参考 OpenCode Rust 客户端 `session/composer/location_missing`：`workspace_root_available`
把空路径视为“尚未记录位置”，非空且不是现有目录的位置视为不可用；`App::missing_ai_workspace_root`
优先检查当前会话记录，并在没有活动会话时检查当前工作区。`select_conversation_with_tab_mode` 只有目标目录
可用时才切换工作区；目录缺失时保留当前编辑工作区、恢复会话本地消息并把焦点放到恢复卡片，
`conversation` 的标题使用会话自身的工作区而不是当前编辑器工作区。侧栏分组与会话行、工作区切换条目都显示
“位置不可用”，分组“新建对话”按钮对缺失目录禁用；工作区切换浮层锚定恢复卡片动作行，键盘关闭后返回
恢复主按钮。恢复卡片替代欢迎页或对话输入区，提供文件夹选择、打开工作区浮层和当前可用工作区新建对话。
文件夹回调重新 canonicalize 并确认目标仍是目录，切换其它工作区前检查脏缓冲；`AgentSessions::relocate_workspace`
清除该会话旧的 `active_by_workspace` 指针，活动会话再登记到新根目录并清空旧分组的手动排序，随后持久化并
打开目标工作区，失败则把记录回滚到旧位置。`send_prompt`、队列/中断续发、未送达重试与 Markdown 导出都在
入口检查缺失位置，确保用户未选择目录前不会把请求或文件写到当前无关工作区。
标题栏项目菜单、AI 工作区浮层与命令面板都提供 `Command::NewWorktree` -> `FilePromptKind::NewWorktree`。
`worktree_parent_directory` 优先读取 `DEVECO_RUNE_WORKTREES_DIR`，否则使用会话配置或最近项目配置文件
所在目录下的 `worktrees`；`open_new_worktree_prompt` 在打开弹窗前重新检查 Git 仓库、首次提交和脏缓冲。
`submit_new_worktree_prompt` 只调用核心 `git_worktree_add`，成功后记录最近项目并立即
`switch_workspace`，失败则保留输入供用户修正。`refresh_git` 同时刷新 `App.git_worktrees` 清单，
`git_worktree_for_root` 兼容原始路径与 canonicalize 后的路径，用于最近工作区行、AI 工作区浮层和标题栏
显示“工作树”徽标与分支名。工作区切换器的键盘索引固定为 0 打开文件、1 打开文件夹、2 新建工作树，
最近项目从索引 3 开始映射到 `workspace-menu-project-*`。
输入区在轮询中从当前光标推导 `@` 查询，状态机缓存有界的候选、选中项、目录签名和已关闭签名，避免按 Esc 或
选择失败后在下一帧立即重新弹出。打开引用器时会通过 `GET /skill`、`GET /agent` 与 `GET /session`
按需刷新服务目录，同时从工作区快照和最近文件生成文件候选。各来源先应用独立数量上限，再统一按匹配分排序；
同分时按技能、子 Agent、会话、文件的稳定顺序排列，最终截断为 12 项，因此精确的 `@explore` 不会被描述中
模糊命中的技能抢到前面。

斜杠命令器与 `@` 引用器共用输入框按键入口，但优先处理 `/`，并在 AI 模式外或首 token 条件消失时关闭。
`command_popover` 把来源转换为本地中文徽标、独立图标与语义色（本地内置为“立即执行”，命令/MCP/技能/自定义
分别显示服务端、MCP、技能、自定义）；缺少描述时回退到服务端 `hints`，让用户在选择前看到参数线索。
鼠标选择与键盘确认调用同一 `accept_ai_command`：本地命令以 `AiLocalCommandSource::InlinePopover` 直接交给
`execute_local_ai_command`，不生成用户消息，也不进入服务端发送路径；模式命令的剩余文本保留在输入框，其他可带参数命令
把剩余文本作为筛选词或相对路径。服务端命令仍替换当前 token 并回焦 `ai-prompt` 补充参数。没有匹配项时
仍显示面板和“未知命令会作为普通消息发送”的说明，用户按 Esc 后才消失。`+` 菜单调用
`accept_ai_command_menu`，本地命令以 `CommandMenu` 来源立即执行且不覆盖当前草稿；服务端命令仍插入
`/name `。`execute_local_ai_command` 区分 Prompt / InlinePopover / CommandMenu 三种来源，并集中处理模式
切换、参数校验、忙碌保护、浮层关闭、提示词历史与焦点恢复；独立打开的文件选择器只接受当前工作区路径并
打开到检查器编辑器。候选列表使用 `ai-slash-scroll` 独立滚动，上下键循环选择并调用
`scroll_into_view_in` 保证当前项可见。服务端命令发送期间输入区与发送按钮显示等待提示并保留草稿；可在
当前轮立即执行的本地导航命令不会进入服务端发送路径，直到运行时提交的 accepted/failed 结果与 SSE 的
idle 状态完成结算。

选择候选会替换当前查询并保留分隔符：文件候选立即附加当前缓冲区或磁盘快照，其它候选等待发送时编译。
发送编译器把子 Agent 转成带 UTF-16 源范围的 `agent` part，把技能说明注入 `<mentioned_skills>`，
把历史会话标题改写为 `@session:<id>`，并继续解析精确匹配或基名唯一的工作区 `@相对路径`。
服务目录请求与投递都在后台运行时中执行，失败只影响对应来源，不阻塞本地文件引用。
输入区 `context_chip` 与检查面板里的上下文附件都复用 `context_attachment_open_action`，是可操作的视图锚点：
胶囊内的名称区域是带 `ai-context-open-{index}` 键的独立按钮，移除按钮保持为同级控件；胶囊父容器带
`on_secondary_press`，可打开包含对应打开动作、前后移动与移除的附加上下文菜单；Tab 聚焦名称或移除按钮时
通过 `scroll_into_view_in` 把横向附件条中的目标滚入视口。文件附件打开到检查器 `CodeEditor` 并把光标放到文件开头，
选区附件重新规范化原始字节范围并恢复选区，切换标签、显示状态与编辑器焦点由同一个 `on_press` 提交完成，
图片附件在胶囊和检查页中通过 `ImageCache::file` 显示缩略图，点击后把规范化的 `file://` 地址交给右侧浏览器
页预览原图，文件缺失时保留附件并提示重新添加；终端附件仍切到检查器终端页签。变更检查页的差异标题栏使用
同样的显式跳转，把当前审阅文件打开到编辑器；
回滚删除的文件保持“变更”页并展示失败原因，不留下空白编辑页。
选区提问复用同一个附件模型，但把编辑器的“选中代码”直接接到 AI 输入闭环。`active_selection_source` 统一
规范化当前文档的锚点、焦点与 UTF-8 边界；`AiSelectionAction` 描述解释、检查并修复、重构、补充测试与补充
文档五种动作及其固定提示词和中文标签，空会话新会话界面的推荐提示词胶囊、编辑器右键子菜单与命令面板共用这组提示词。
`prepare_selection_question` 附加选区并仅在输入框为空时填入所选动作的提示词，全部空白才会被替换，已有
草稿原样保留，函数本身不调用发送。`ask_ai_about_selection_with` 成功后打开上下文页签、进入 AI 工作区并
聚焦 `ai-prompt`；无选区时按当前工作区把焦点还给编辑器或输入框，并给出明确提示。编辑器右键“询问 AI”
子菜单的 `ide:ask-ai-selection`、`ide:ai-review-selection`、`ide:ai-refactor-selection`、
`ide:ai-test-selection`、`ide:ai-document-selection` 与命令面板对应命令共用该方法；菜单回调在进入对话后
直接返回，避免末尾统一的编辑器回焦再次抢走输入框焦点。输入区在 `ai_context` 含选区附件时显示
`ai-selection-quick-actions` 快捷按钮行，点击通过 `prefill_ai_selection_action` 填入对应动作提示词：
仅在输入为空或当前全文恰为某个已知选区动作提示时替换，自定义草稿保持原样并提示用户；快捷操作同样
不会触发发送，填入后重置输入历史并聚焦 `ai-prompt`。
助手回复中的工作区路径由 `workspace_file_references` 逐词切分并按工作区快照校验（拒绝歧义基名、目录和
逃逸路径），完成态回复最多展示 4 个去重“相关文件”按钮，点击与工具卡片共用
`open_ai_file_in_inspector`，保留对话视图并聚焦检查器编辑器。
`ai_code_blocks` 保留围栏代码块解析与准备函数供编辑器快速修改等路径复用（最多 8 块、单块 64 KiB，未闭合与
空白块跳过）。主对话代码操作不再另建卡片：完成态主回复通过 `main_ai_code_frame_extra` 构造
`MarkdownCodeFrameExtra` 传给 `agent_markdown` 与 `markdown_code_frames`，由 Rune 渲染每个普通代码围栏时
调用 `markdown_code_frame`，把“存为文件”“插入编辑器 / 替换选区”内联进表头并位于复制按钮之前；回调直接使用
`CodeFrame::index` 作为稳定键后缀，不重新解析回复，避免重复卡片与索引错位。`can_save`、`can_apply` 与
`apply_label` 在构建视图时读取工作区和活动文档状态，执行入口仍会再次校验。`apply_ai_code_block` 仅接受活动文档的单光标状态：主选区非空时替换选区，
否则在光标处插入；`prepare_ai_code_block` 复用 `auto_indent_pasted_text` 调整相对缩进，并把换行恢复为
目标文档的 LF / CRLF。编辑经 `replace_selection` 生成完整替换操作，由 `apply_editor_operation` 放入单个
`TextEdit` 撤销组，成功后自动展开检查器的编辑页并聚焦该编辑器；复制按钮只写系统剪贴板，不修改文档。
“存为文件”复用文件提示框，`suggest_ai_code_filename` 按语言扩展名与工作区快照生成不冲突的默认名称，
`normalize_ai_code_file_path` 去除 `./`、统一斜杠并拒绝绝对路径、父目录逃逸与符号链接路径；确认后由
`Workspace::create_file` 以不覆盖模式创建，内容统一为 LF，保持父目录必须已存在的约束。失败时保留用户输入和
焦点并区分已存在、目录缺失与越界路径；成功后刷新工作区和文件树，并在检查器的编辑页打开并聚焦新文件。
编辑器内 AI 快速修改由 `quick_edit.rs` 实现。`open_quick_edit` 在活动编辑器为单光标或单个选区时按
`quick_edit_target_range` 确定目标：主选区非空时取规范化选区，否则取光标所在整行但不含行尾换行；目标
上限 24 KB，并收集目标前后各至多 12 行、1.6 KB 的上下文、相对路径、语言与行号。`build_quick_edit_prompt`
组装带明确返回约束的提示词并拒绝空白描述与超限输入；`submit_quick_edit` 生成 `quick-` 前缀的请求 ID，
进入等待态并调用 `AgentRuntime::start_quick_edit`。`route_quick_edit_update` 在聊天事件处理之前消费
`QuickEditStarted`、`QuickEditAccepted`、`QuickEditFailed` 和对应临时会话的流式事件，通过请求 ID 与
会话 ID 忽略迟到或无关回包。收到完成态后 `prepare_ai_code_block` 去除围栏与外层说明、校验 64 KB 上限，
按目标文档行尾规范化并由 `deveco_core::diff_text` 生成行级差异预览；空结果或改写后无变化时禁止接受。
`accept_quick_edit` 在接受前再次读取目标文档，核对 `document_id` 与目标字节区间仍等于发起时的原文，
随后通过 `replace_selection` 生成替换、经 `apply_editor_operation` 放入单个撤销组提交，并结束临时会话；
`reject_quick_edit`、`edit_quick_edit_prompt`、`cancel_quick_edit` 以及文档关闭/工作区切换都会丢弃状态并
释放临时会话。`QuickEditProposal` 额外记录 `expanded` 折叠状态，`quick_edit_preview_line_count` 统计
不计 Hunk 头的可见差异行；`quick_edit_diff_height` 在折叠态固定 72pt 显示前 4 行，展开态按最多 12 行
计算高度，超过 12 行时由 `ScrollSpec { stick_bottom: false }` 的 `quick-edit-diff` 垂直滚动，单次最多
渲染 240 行并在超出时显示截断提示，没有预览内容时禁用接受。`toggle_quick_edit_proposal` 与
`App::toggle_quick_edit_diff` 切换状态，差异超过 4 行时在修改条头部显示带
`quick-edit-toggle-diff` 键的“展开差异（N 行）/收起差异”按钮，新响应默认折叠。`bar_height` 把修改条
高度计入编辑器 chrome，保证编辑器高度与可滚动区域随提示、等待、错误和差异预览阶段同步变化；
`workbench.rs` 在编辑器顶部渲染 `quick-edit-bar`，并用
`quick-edit-input`、`quick-edit-submit`、`quick-edit-accept`、`quick-edit-reject`、`quick-edit-diff` 暴露
焦点与无障碍节点。`⌘I`、编辑器右键“使用 AI 修改…”与命令面板 `Command::QuickEditWithAi` 共用
`open_quick_edit`，`⌘Enter` 在输入阶段提交、在预览阶段接受，`Esc` 在任意阶段取消。
变更审阅的列表定位复用同一思路：`select_change_review_file` 把 `ChangeFileFocus`
（审阅 ID、文件序号与单调递增序号）写入应用状态，并调用
`scroll_into_view_in("ai-change-file-scroll", ...)`；`inspector_changes` 给对应文件行套上
`change_file_focus_key` 生成的槽位并播放 `CHANGE_FILE_FOCUS_ENTRY`（透明度与 5pt 位移），
序号变化会重建槽位以重新触发动画。对话流里的变更卡片、检查器文件列表与“查看全部”都走同一个
入口。文件列表聚焦时，捕获阶段把无修饰键的 `↑`/`↓` 交给 `move_change_review_file_selection`；
该函数通过 `adjacent_review_file_index` 环绕选择，更新所选路径和差异面板，再以新序号滚动到并聚焦
对应文件行，因此键盘与点击得到相同的入场反馈。上述显式跳转同时置位 `ai_inspector_visible` 与
`ai_inspector_overlay`。命令面板在 `selected_change_review` 含文件时提供
`Command::AcceptAiReviewFile` 与 `Command::RollbackAiReviewFile`，分别复用 `file_has_pending` 与
`file_can_rollback` 检查当前文件能否接受或回滚，再调用文件级审阅入口；成功或失败都会保留操作提示，
通过 `open_ai_inspector(AiInspectorTab::Changes)` 切到变更检查页。
`ai_inspector_overlay`，因此窄窗口
（宽于 1280pt 时检查器内联，否则使用覆盖抽屉）也会展开抽屉并保持到编辑器跳转完成。

编辑器底部面板由“问题 / 输出 / 终端 / 调试”四个页签组成，其中终端页显示真实 PTY 终端并支持
重启、停止与清空；终端面板布局变化时按实测等宽字宽重新计算列数和行数，同时调整 ANSI 屏幕模型与
PTY 窗口尺寸（`TIOCSWINSZ`），使 `stty size`、换行和全屏 TUI 与实际可见区域一致。粘贴会把换行规范为
回车，并在终端开启 bracketed paste 时包裹粘贴标记，避免多行命令被逐行提前执行。
`tasks` 模块从根目录 manifest 发现 npm scripts、Cargo、Make、CMake 与 Python 任务，命令面板把它们
列成“运行任务：<名称>”条目，选择后通过 `run_task` 把命令送入当前终端并在状态栏显示运行中任务，
PTY 尚未就绪时在进入 Running 状态后补发；调试配置同样以“调试：<配置名>”出现在命令面板，选择后切换
配置并启动。终端状态、实时诊断与工作区摘要显示在底部“问题”页与状态栏。
编辑器与 AI 之间切换不会隐式杀死终端，便于在对话、改代码和执行命令之间来回切换。
终端由 `TerminalSessions` 管理：`sessions` 按稳定 ID 保存 PTY 进程、ANSI 屏幕、快照、状态、选区、
查找状态与待发送任务命令，`panes` 只保存主/副两栏各自的标签 ID 顺序和活动 ID，`focused` 记录当前栏。
这样标签在分栏与合并之间移动时不会复制或重启 PTY。主栏始终保留会话；拆分调用 `begin_split` 分配
独立会话到副栏并聚焦，`create_in` 只把新终端加入指定栏，`cycle_in` 只在当前栏标签内环绕。
`close_in` 优先选择同栏相邻标签；关闭副栏最后一个标签会折叠分栏并回到主栏，关闭主栏最后标签会把
副栏标签提升为主栏；只有全局只剩最后一个终端时才复位为空闲占位会话。`merge_split` 把副栏标签
追加到主栏并保留副栏活动会话，不终止任何未关闭进程。
编辑器底部面板与 AI 检查器“终端”页共用同一组分栏与标签。AI 模式下新建、拆分/合并、
标签重命名、查找、`` ⌃` `` 开关与工具卡命令执行都只更新检查器可见性和页签，不会改变 `workspace_mode`；
编辑器模式打开底部面板，并在“调试”页签中嵌入调试控制台与右侧调试检查器。每栏的 scroll、surface、find 和输出行都使用带栏名的稳定
Rune key（如 `terminal-surface-primary`、`terminal-line-secondary-12`），`poll` 和捕获层从
`focus_within` 同步当前栏；右键菜单在打开时捕获目标栏，因此粘贴、复制、新建、重启、停止和清空不会
因随后焦点变化作用到另一栏。`App.terminal_surfaces` 为两栏分别保存最近布局尺寸，
`fit_terminal_pane` 只重算该栏活动会话的网格，拆分、合并、标签切换和分隔条拖动后都同步 PTY 行列数。
`PaneLayout.terminal_split` 限制在 0.28–0.72 并写入 `layout.json`，双击恢复 0.5。
每栏终端标签条使用 Rune `TabStrip`（键 `terminal-tab-strip-{pane}`），以稳定会话 ID 作为标签 ID，
由 `TerminalStatus` 映射前导状态圆点与悬停状态说明；`TabOverflow::Scroll` 在窄分栏中提供横向滚动、
边缘渐隐和溢出翻页按钮。`App.terminal_tab_drags` 为两栏分别保存拖拽状态，
`App.terminal_tab_widths` 由标签容器 `on_layout` 测量并回填 `viewport_width`。标签元素通过
`.drag_out(true)` 禁用 `TabStrip` 自有拖拽，并挂上 `.drag_payload(TerminalTabDrag { pane, id })`：
拖拽源在 `on_payload_drag_start` 写入 `App.terminal_tab_drag` 并以 0.38 透明度标示，
`on_payload_drag_end` 调用 `finish_terminal_tab_drag` 清空来源标记与两栏 `incoming` 预览。
目标栏标签条用 `on_payload_hover` 调用 `hover_terminal_tab_drag`，把指针位置交给
`TabDragState::set_incoming` 以打开插入间隙；`on_payload_drop_as::<TerminalTabDrag>` 在松手时读取
`incoming_slot()` 并交给 `drop_terminal_tab` → `TerminalSessions::move_tab(from, id, to, slot)`。
同栏拖拽按插入槽位语义重排：槽位位于原索引之后时先减去自身占位，落回原位的无变化操作被忽略，
活动会话保持不变。跨栏拖拽把同一会话 ID 从源栏搬到目标栏槽位并激活，不复制或重启 PTY，
源栏活动项回退到相邻标签，目标栏获得焦点；源栏被搬空时自动折叠分栏，主栏被搬空时把副栏提升为主栏。
在非目标区松手或拖拽被取消时只清理预览，不改变任何标签顺序。`reorder_in` 保留给 `TabStrip` 的
就地重排回调。`open_new_terminal`、拆分、`cycle_terminal` 与批量关闭后调用 `reveal_terminal_tab`，
通过 `scroll_into_view_in` 把活动标签滚入视野。
`TerminalState::set_title` 规范化用户标题（去首尾空白、限制 64 字符、留空回退为“终端 {id}”），
双击标签、标签右键菜单与命令面板共用 `FilePromptKind::RenameTerminal` 确认框；标签右键菜单捕获
目标栏与会话 ID，关闭其他/右侧/当前分栏全部终端都经 `close_terminal_ids` 逐个调用 `close_in`，
复用任务诊断清理、活动标签选择与分栏折叠逻辑，避免直接改列表留下失效 PTY 或活动会话。
终端文本模型位于 `deveco-core::terminal_text`：选区以 Unicode 字符列记录 anchor/focus，负责端点
排序、按行高亮范围和跨行复制文本；查找使用字面量匹配并为每行生成字节范围，避免把 UTF-8 字节偏移
误当成字符列。桌面层在终端内容区用指针坐标换算行列，支持拖选、双击选词和三击选行，`⌘A`/`⌘C`
或菜单通过同一选区模型复制；查找栏复用 `FindBar`，在现有 ANSI 快照上叠加普通与当前匹配背景，
查询变化或输出到达时重算，并在导航时对匹配行调用 `scroll_into_view_in`。
每个终端的 `TerminalCommandDraft` 只镜像可确定的普通行编辑输入：文本、退格、左右与 Home/End
会保持同步，Tab 补全、上下历史和 shell 控制键会立即停止本轮追踪，下一条 Enter 后再恢复，避免把
shell 改写过的命令误记为原始输入。成功提交的命令进入按工作区隔离的 `TerminalHistory`，去重、
保留最近 300 条且总量不超过 128 KiB；`terminal-history.json` 原子写入并限制命令数与工作区数。
命令历史通过既有命令面板复用现有过滤、键盘导航和执行路径，选中后在运行中的终端发送，终端未启动时
进入 `pending_command` 等待 PTY Ready。任务命令也进入同一历史，但不会改变手工输入追踪状态。
`TerminalState` 另维护 `input_queue`、`input_ready` 与 `input_ready_at`：键盘、粘贴、历史命令和任务命令
统一经 `write_input` 排队，进程已创建但 shell 尚未输出首屏内容时不会直接写 PTY；`poll` 在收到首轮
`TerminalEvent::Data` 或等待 2 秒超时后标记就绪并按原顺序写入，待发送输入上限 128 KiB。
退出、失败、停止和重启都会清空队列与就绪状态，从而消除登录 shell 初始化期间快速键入导致的截断和污染。
任务诊断由 `output_diagnostics::parse_output_diagnostics` 从任务终端的 ANSI 快照文本增量解析：
识别 tsc 括号与冒号格式、GCC/Clang 单行格式，以及 Cargo
的 `error[Ecode]`/`warning` 头部与随后 `--> path:line:col` 的组合。所有路径调用
`normalize_output_path` 规范化为工作区相对路径，拒绝工作区外绝对路径和 `..`；重复条目去重并限制
为 200 条。`App.task_terminal_id` 记录发起任务的终端，`poll` 在该终端有新输出时刷新
`output_diagnostics`；`all_diagnostics` 把构建诊断、源码分析诊断与 LSP 诊断合并，供状态栏计数、底部
问题面板与状态栏共用，`open_problem` 按合并后的索引定位文件与行列，编辑器行标记同时读取三者。
新任务开始或任务终端被关闭、停止、清空以及切换工作区时清空构建诊断；在另一终端分栏中新建或停止
终端不会清除仍在运行的任务标记，避免旧结果残留或多栏互相干扰。

编辑器使用 Rune `CodeEditor` 与 `TextEdit`，标签栏使用 `TabStrip`，项目文件树使用
`Tree`/`TreeModel` 并启用虚拟化。查找替换基于 `FindBar` 与 `Document` 的匹配范围；
跳转行接受单一行号或 `行:列` 组合，列号按 Unicode 字符而非 UTF-8 字节解释，
重用 AI 上下文共用的行列到字节映射以跳过 CRLF，并按逻辑行数钳制边界，因此尾随换行后的空行也能定位；
它和快速打开、命令面板共用覆盖层交互。`Document.preview` 标记快速打开、工作区搜索与引用跳转产生的
预览标签；替换前由 `can_replace_preview_tab` 同时检查当前标签是否干净、是否已是预览标签以及是否被另一
编辑组共享，替换时保留原索引以免破坏分屏引用。双击标签或标签菜单的固定操作只清除 `preview`，编辑与
保存也会自动结束预览状态。折叠状态保存在 `Document.folds`，由 `FoldState` 按零基逻辑行号执行切换、
最内层折叠/展开与全部折叠/展开；`on_key_capture` 用 `pending_fold_chord` 处理 `⌘K` 序列，避免把
组合快捷键误交给编辑器输入。诊断同时绘制行背景和行首标记。命令面板执行文本编辑命令后会重新聚焦活动
编辑器，保证连续执行转换、排序或折叠命令时不需要再次点击编辑区。
选区查找由 `FindState` 的 `selection_seed`、`scope`、`scope_document` 与 `in_selection` 维护。
打开查找栏时记录原选区作为种子；`resolve_find_selection_scope` 优先采用尚未变成查找命中的新选区，
若当前选区正是上一次定位到的匹配项，则回退到种子，因此反复开关“选区”不会把范围缩成一个匹配词。
`find_ranges_in` 与 `replace_all_in` 只在 UTF-8 字符边界内构造范围并接受完整落在边界内的匹配；
切换活动文档会清除旧文件范围，替换后按文本长度差值调整范围终点，再重新计算高亮与计数。
`terminal_command_from_selection` 对非空选区取原文、对折叠选区取当前整行，统一 CRLF 并拒绝纯空白；
`run_selection_in_terminal` 复用 `run_task` 的启动、历史与终端分栏流程，只把来源标为“编辑器”。

Markdown 实时预览由 `App.markdown_preview` 控制，仅在活动文档语言为 Markdown 时参与渲染，因此切换文件
不会清掉开关，但非 Markdown 文件不会占用额外分栏。`center_workbench` 在编辑区与底部面板之间把当前
编辑区与 `markdown_preview_island` 组成 `markdown-preview-split`：左侧直接复用完整编辑区（包括双编辑组），
右侧按 `PaneLayout.markdown_preview`（0.26–0.74）宽度渲染当前缓冲区的 Rune `Markdown`，视图每帧读取
`document.edit.text` 所以未保存编辑也会实时刷新。分隔条支持拖拽、键盘微调与双击恢复 0.52，比例随
`layout.json` 持久化。面包屑右侧的“预览”按钮、`⇧⌘V` 与命令面板 `ToggleMarkdownPreview` 共用
`toggle_markdown_preview`；预览标题栏的关闭按钮只关闭面板，链接仍经 `open_markdown_link` 分流到
HTTP(S) 浏览器、工作区文件或系统邮件客户端。预览统一经 `markdown_code_frames` 安装代码与差异表头：
`code_frame` 显示规范化语言标签和复制按钮，`diff_frame` 显示“差异”与“复制差异”，流式未闭合或空白块不显示
操作以保持节点稳定，复制会写入剪贴板并在状态栏提示；`rune-kit` 启用 `mermaid` 功能后 Mermaid 围栏由 Rune
渲染为原生图形，语法未完成时回退源码。Markdown 预览安装 `.images(markdown_image_resolver(...))`、
`.missing_image(AltText)` 与 `.image_frame(...)`：相对图片以当前 Markdown 文件所在目录为基目录，
`markdown_image_path` 去掉查询串与锚点、规范化路径并校验图片扩展名后交给 `ImageCache::file` 异步解码；
缺失、远程或非图片目标只显示 alt 文本。`App.markdown_images` 以路径、文件长度与修改时间为键保留最多
256 个 `Image` 句柄，避免 Markdown 渲染回调返回的临时句柄被释放后取消后台解码；文件变化时会换用新句柄。
每个条目同时记录 `settled`，`poll` 发现句柄首次完成或失败后返回一次界面变更，使 Rune 在后台解码完成时
自动重绘预览。点击已渲染图片或本地图片链接经 `open_markdown_link_at` 调用 `browser_navigate_link`；
该入口先让主工作区切到 AI 视图，再打开右侧浏览器的图片或 HTTP(S) 页面，工作区文件链接仍走检查器编辑器。
预览里的 Rune `Markdown` 安装了 `on_task_tx` 处理器：Rune 解析器在 task 项上记录的 `range.start` 即
源码中 `[` 的字节偏移（`[ ]` / `[x]` / `[X]` / `[~]` 均为 3 字节，数学掩码保持等长所以偏移仍对原缓冲有效），
回调给出该偏移与切换后的目标勾选状态。`App::toggle_markdown_task` 通过纯函数 `toggle_markdown_task_marker`
校验边界与合法标记后，用 `deveco_core::replace_selection` 只替换这三个字节，再交给
`apply_editor_operation` 记录撤销分组、刷新诊断/折叠并标脏，因此预览点击与编辑器手改走同一条编辑管线；
校验失败或状态已一致时不产生修改。
问题面板为每条诊断分别提供定位主体与“AI 修复”焦点节点，避免嵌套按钮抢占键盘焦点；
`ask_ai_to_fix_problem` 通过 `diagnostic_line_range` 精确选中诊断行（空行保留行尾），把该范围加入
`ai_context`，使用 `problem_repair_prompt` 生成带路径、行列、级别与验证要求的提示，并沿用选区提问的规则：
只在输入框为空时预填，已有草稿保持不变，切换到对话视图后由用户确认发送。
每次输入只重算当前缓冲的分析结果，并把该文件结果替换进工作区汇总。外部文件变化到达时，干净缓冲自动
重载；脏缓冲保留本地内容，并在保存前比较磁盘版本，避免无提示覆盖。文件树、标签、问题和搜索结果只
操作工作区内的规范化相对路径。命令面板共享快速打开、当前文件符号和工作区符号三种扩展模式；当前文件
模式过滤 `active_outline_symbols`，工作区模式按名称、类型和路径过滤 `WorkspaceAnalysis.symbols`，
点击后都打开文件并把光标定位到符号起始字节。`⇧⌘O` 打开当前文件符号，`⌘T` 打开工作区符号。
`SourceSymbol.depth` 记录零基嵌套层级，资源管理器大纲据此缩进 Markdown 标题、JSON/JSON5 属性、
TOML 节/键和 TypeScript 成员；Markdown 面包屑使用 `markdown_symbol_chain` 按当前行前的标题栈显示
完整层级。Markdown 提取跳过代码围栏并去除闭合 `#`，JSON/JSON5 扫描器忽略字符串、注释与转义，
TOML 提取跳过三引号多行字符串，三者都保留可直接定位的字节范围。

引用与重命名建立在同一套导入与转导出解析之上。`references_for_path` 会识别声明、同文件引用、直接命名导入、
默认导入、命名空间成员访问、显式别名以及多层 barrel 转导出，并把“显示为引用”和“重命名时必须替换”分开记录。
重命名底层 `Foo` 时，`export { Foo as Public } from` 只改写被转出的 `Foo`，公开名 `Public` 与下游消费者的
别名保持不变；`export * from` 没有可改写的名称，而无别名的逐层 `export { Foo }` 链会同步改写每一层及消费者
的本地名。`references_for_path` 从命名空间导入出发时，会穿过 `export *`、`export * as ns from` 和命名空间
转导出定位成员声明。`apply_reference_renames` 对字节区间做边界和原文校验后从后向前替换；桌面层先写未打开
文件并支持失败回滚，再为已打开缓冲区生成可撤销编辑。被注释、字符串或非相对模块覆盖的位置不会进入结果，
工作区外路径和穿越路径仍由导入解析层拒绝。
`module_references_for_path` 复用 `import_specifier_context` 与 `resolve_module_path` 处理模块路径上的引用查询：
先以目标文件首行生成定义项，再扫描工作区 TypeScript/JavaScript 缓冲（当前缓冲覆盖磁盘快照）中的
`parse_import_references` 与 `parse_export_references`，收集解析到同一目标文件的导入和转导出路径。结果按路径与字节
区间去重排序，通过 `is_module_path` 与 `replace_on_rename = false` 标明它们不参与标识符重命名替换。
桌面层在 `⇧F12` 命中模块路径时直接走这条本地查询；普通标识符仍保持 LSP 优先。
光标位于可识别的符号上时，`⇧F12` 和 `F2` 会先向匹配该文件的语言服务器发起请求；LSP 失败、返回空结果或
返回无法安全应用的 WorkspaceEdit 时，才使用上述本地引用与重命名管线。LSP 路径使用 UTF-16 位置转换为
UTF-8 字节区间，并复用与 LSP 诊断相同的边界转换；所有编辑在改写文件或缓冲前完成预检。
代码操作没有本地替代实现，但复用同一套 WorkspaceEdit 预检、文本指纹和回滚机制；仅包含
`workspace/executeCommand` 操作或附带后置命令的候选项不会被执行，以避免只应用编辑却漏掉命令副作用。

TypeScript/JavaScript 文件沿用统一的编辑、折叠、格式化和诊断管线，因此接入 Rune `CodeEditor`
时使用成熟的 `ts` 高亮器。符号分析先收集顶层声明，
再对 TypeScript/JavaScript 的类、接口、枚举和函数做一次忽略字符串与注释的块范围扫描，
只把类型体第一层的成员方法加入大纲；局部变量、嵌套调用以及模板字符串里的花括号不会产生伪符号。
本地 `definition_for_path` 先解析 TypeScript/JavaScript 的命名空间成员、导出绑定和相对导入/转导出；
光标落在 `import`/副作用导入/`export ... from` 的模块字符串词法范围内时，`module_specifier_definition`
先按 `resolve_module_path` 解析为工作区内目标源文件并返回首行定义，普通字符串字面量不受影响；
未命中时只接受当前文件内的同名符号，不再回退到工作区中无关的同名声明，例如函数参数 `name`
不会跳到其它模块的 `name` 方法。其它语言没有语言服务器时仍保留工作区同名符号的尽力回退。
本地补全入口 `complete_for_path` 根据语言、符号和光标前缀返回通用语言补全。桌面层的补全状态是
覆盖在编辑器岛上的浮层列表：编辑器文本变化时按当前前缀
重新计算并保持焦点在编辑器内；配置语言服务器时优先发送带版本与 UTF-16 位置的异步请求，只有无服务器或
请求失败才回退本地结果。`on_key_preview` 在 CodeEditor 处理按键前拦截方向键、Enter/Tab 与 Esc；
代码文件或由语言服务器处理的文件插入 `.` 且前一个字符是标识符或右括号时自动打开成员补全。
模块路径补全由 `complete_import_specifiers` 与 `in_import_specifier` 提供：`import_specifier_context`
只在 TypeScript/JavaScript 中扫描当前行，用 `mask_ts_code` 校验引号前的 `from`/`import`/`import(`/`require(`
关键字确实位于代码区（注释与普通字符串内的同类文本不会触发），并按 `./`、`../` 与目录片段解析到工作区目录，
列出子目录与 TS/JS 源文件（跳过 `index` 与当前文件，`ModulePath` 徽标显示“模块”）。输入 `.` 或 `/` 时自动触发，
接受目录候选后继续为子目录弹出补全；替换范围覆盖整个字符串内容（包括自动闭合引号内尚未输入完的部分）。
列表只渲染选中项附近的 8 行，键盘选择循环并随选中项滚动窗口，不改变编辑器布局高度；取消弹窗、切换
标签、修改光标或编辑文本都会使旧请求 ID 失效，迟到响应不会重新打开补全。
项目识别集中在 `workspace`，根据通用工程清单区分 Rust、Web 与普通目录，并按常见入口推荐首次打开的文件。

资源管理器把“打开的编辑器”和“大纲”作为独立折叠区渲染在文件树下方：前者直接读取 `documents`
与活动标签，后者使用当前文档的分析符号并按起始字节排序。状态栏的语言、行尾和缩进使用窗口内浮层，
语言切换会重建折叠、分析和补全；行尾转换通过单个可撤销替换完成，先用字符行列换算光标再映射到
新缓冲，避免 CRLF 长度变化或中文文本导致光标落在错误位置。

焦点所有权只来自实际模型状态：编辑器视图不会每帧把快照标记为 `focused`，而是要求文档模型已聚焦、
所在编辑组处于活动状态且没有查找栏或模态浮层占用焦点。快速打开、命令面板、跳转行、文件确认、
设置与项目菜单打开后，活动编辑器会清除非活动焦点，避免 Rune 的焦点同步把文本输入重新抢回编辑器。
关闭浮层后通过稳定的编辑组作用域重新聚焦内部 `input`，分屏时仍由当前组决定唯一焦点。
编辑器聚焦时，`⇧⌘\` 复用 Rune 的 `match_bracket` 查找光标处或紧邻光标的 `()`、`[]`、`{}`
配对：位于开括号一侧时落到闭括号，位于闭括号一侧时回到开括号，并将命中的选区折叠到目标位置。
由于括号高亮和跳转使用同一匹配函数，字符串与 Rust 字符字面量中的伪括号不会截断配对，
目标也始终与当前高亮一致。`go_to_matching_bracket_carets` 逐光标计算目标：所有命中的光标一起跳转，
未命中的光标与选区保持原状，`set_carets` 负责合并落到同一位置的重复光标；状态栏分别报告命中与保留数量。
命令面板与编辑器右键菜单通过同一个 `go_to_matching_bracket` 入口执行，右键项仅在实际存在配对时可启用。

`⌘\` 通过 `EditorSplit` 在标签栏右侧打开第二个编辑组，默认复制当前标签（与 VS Code 一致）。每个编辑组分别渲染标签栏、面包屑和
`CodeEditor`，但共享同一个 `documents` 缓冲集合与 `TextEdit`，因此同一文件的未保存修改在两个组中
即时一致。两个组渲染同一文件时只有焦点组显示光标、活动行高亮和括号匹配：`CodeEditor` 使用带
`focused` 覆盖的视图快照，非焦点组关闭上述高亮。`EditorSplit.tabs` 分别保存两组的文档稳定 ID 顺序，
标签条只渲染当前组集合；新文档加入焦点组，组内重排只改该组顺序，关闭只移除当前组成员。`EditorSplit.other_tab`
保存未聚焦组正在显示的活动标签索引，与全局 `active_tab` 一起表示两个组唯一的活动位置；共享文档仍只有
一个缓冲，所以关闭一组副本后会保留另一组标签和未保存内容。切换当前组标签与预览替换都按成员 ID 查找，
不会把仅存在于另一组的文档误当成当前组文件。两个 `CodeEditor` 使用带组名的稳定 key，并由
`on_focus_change` 同步组焦点；
`⌘\` 与 `⌥⌘→/←` 在 `on_key_capture` 中截获，避免被编辑器自带的词语导航快捷键吞掉。分隔比保存在
`PaneLayout.editor_split`，范围限制为 0.28–0.72。文档重命名会同步改写两组稳定 ID；关闭共享副本只移除
组员，只有最后一个组员也关闭时才移除全局文档并重映射两个组的活动索引。标签条方向键与上下文菜单的
“关闭其他/右侧/全部”也只针对当前组的顺序，避免批量关闭影响另一组。

“在另一编辑组打开”通过 `EditorSplit::open_in_other_group` 确保目标 ID 存在于目的组，再切换焦点并把
原焦点组活动标签写入未聚焦槽位。尚未拆分时以当前组标签初始化主组、以目标初始化副组，因此项目树可把
新文件直接送到副组而不污染主组；已有拆分时只把目标加入另一组，不移动或关闭源组。项目文件入口在打开
前捕获源组标签集合与活动文档 ID，打开后恢复源组集合并把新目标交给目的组；标签右键与命令面板针对已有
标签，复用 `place_document_in_other_editor_group`。“移动到另一编辑组”从源组成员中移除目标、把相邻
标签留给源组，再在目的组追加并聚焦目标；源组因此可以保持原有的标签顺序，也允许暂时为空并在下次打开
文件时继续使用。三个入口复用共享文档模型、导航记录与统一焦点恢复。

编辑器标签的拖拽使用独立的 `EditorTabDrag` 载荷与每组各自的 `TabDragState`，仅在拆分状态下启用：
拖动时来源标签半透明，目标组 `TabStrip` 通过 `on_payload_hover` 计算插入槽位，`on_payload_drop_as`
调用 `EditorSplit::move_tab`。同组拖拽按槽位重排且忽略原位松手；跨组拖拽只改写两组成员关系而不复制
文档，若目的组已打开同一文档则合并为单个标签并重排到落点槽位，拖走原组当前活动项时原组改选相邻标签。
落点处理更新全局活动索引、组焦点与未聚焦组活动项并聚焦目标编辑器；若原组被搬空，则先用
`reorder_by_ids` 把剩余组标签顺序同步为全局 `documents` 顺序再折叠拆分，使未拆分标签条保持原顺序且
共享缓冲不变。非目标区松手由拖拽结束处理清空载荷与所有插入间隙，不改变标签顺序。

手动关闭拆分编辑器（再次按 `⌘\`、执行命令或点击分屏按钮）复用同一套顺序归一化：`EditorSplit::close_to_primary`
以主组标签顺序开头并追加仅在副组出现的稳定 ID，主组为空时提升副组；同时返回折叠后的活动文档 ID。
`toggle_editor_split` 先调用 `reorder_by_ids` 同步全局 `documents` 顺序，再按活动 ID 重新定位 `active_tab`，
因此组内重排、副组独有标签和空主组场景下的活动项都不会在折叠后丢失。

双编辑组状态写入 `WorkspaceSession.editor_split`（`EditorSplitSession`）：保存主/副组的相对路径顺序、
各自活动路径与焦点组。`WorkspaceSession::normalized` 过滤无效路径、去重、要求成员属于 `open_files`，
并修正空主组或空副组时的焦点与活动文件；旧会话没有该字段时保持普通单组状态。启动与切换工作区时
`restore_session_documents` 只加载仍存在的文档，`restore_editor_split` 把相对路径映射回文档稳定 ID，
恢复两组标签顺序、各自活动项与 `EditorSplit.other_tab`；已删除文件会从组中移除，两组都为空时退化为单组。

`WorkspaceSession.editor_views`（`EditorDocumentSession`）保存每个打开文件的 `anchor` 与 `focus`
UTF-8 字节偏移，包括反向选区；规范化时只保留仍属于 `open_files` 的唯一条目。启动、切换工作区与恢复
文档时先加载磁盘内容，再用字符边界回退后的偏移恢复 `TextEdit` 选区，避免文件被外部缩短或多字节字符
被截断时落到非法边界。活动文档继续由编辑组焦点与 `active_file` 共同决定，重新聚焦时编辑器会把恢复的
光标滚入视野。

多项目会话由 `WorkspaceSessionStore` 管理，默认原子写入用户配置目录的 `workspace-sessions.json`，
可用 `DEVECO_RUNE_SESSION_STORE_PATH` 覆写。加载、保存和 `upsert` 都会规范化每个项目会话、按
`workspace_root` 去重并最多保留 24 项，最近保存的工作区排在首位。切换工作区前先把当前项目写入集合，
再从集合恢复目标项目的标签、分屏、活动文件、光标与选区；目标尚无集合记录时回退读取旧版
`session.json`，因此已有用户状态无需迁移。当前会话仍同步写入 `session.json` 以保持单会话接口和旧版本兼容。

工作区搜索由 `workspace_search` 模块执行，与文件内查找共用 `FindOptions` 和模式编译语义。搜索时
优先取已打开文件的脏缓冲，其余文件读取有界工作区快照；一次表达式编译后按文件扫描全部命中，记录
UTF-8 字节范围、行号、字符列号以及带高亮范围的截断预览，最多保留 500 项并区分真实截断。输入变化
和文档变化通过短延迟合并，结果过期时会在打开前刷新并重新匹配最近的命中。桌面层按文件分组渲染
摘要与匹配行；搜索框按方向键进入结果列表，列表支持上下选择、Enter 打开并选中完整匹配、Esc 返回
输入框。搜索范围把包含与排除字段编译成各自有界的 glob 规则集，支持逗号列表、`*`、`**`、`?`、
字符类、花括号备选和 `!` 否定；没有路径分隔符的模式匹配任意目录中的文件名，目录前缀、转义和
非法模式在编译期校验。路径规则先于读取应用到未保存缓冲和磁盘文件，最多接受 64 个模式、单模式
256 字符并限制输入字节数，错误直接归属到包含或排除字段。

工作区替换复用 `find::ReplaceRule` 的 RegexBuilder，保证查找高亮、文件内替换和跨文件替换的
大小写、全词与正则语义一致；非正则模式使用 `NoExpand` 按字面量替换，正则模式展开捕获组。
`workspace_replacement_plan` 先按工作区快照和同一 `SearchScope` 收集可替换文件，打开文件取当前
`TextEdit` 缓冲，其余文件经过有界读取；确认弹层只保存查询、替换文本、选项、编译后的范围与统计，
真正应用前重新生成计划，避免预览后范围、文件或缓冲变化导致错位。已打开文件通过单个撤销组提交并调用 `document_changed`，未打开文件
通过 `Workspace::write_text` 原子替换；若某个磁盘写入失败则中止后续写入并刷新 Git 与搜索状态。
确认弹层支持按钮及 Enter/Esc，并说明缓冲与磁盘的不同保存路径。

`ai_context` 管理 AI 消息附件。文件与选区不在输入时复制内容，而是在发送前从当前打开的 `Document`
缓冲或工作区磁盘读取，因此未保存修改会随消息发送；二者按路径和字节范围去重，限制数量及单文件、
选区、总字节上限，投影使用 `<ide_context>` 快照并标记路径、语言、保存状态和 Unicode 字符行列范围。
终端输出没有可重读的后备缓冲，因此在加入时捕获快照：规范化 CRLF/CR 换行、去除尾部空行、按清理后的
标题与正文去重，超过 24 KB 时从头部截取到最近一条完整行并标记 `truncated`。终端右键菜单的
“加入 AI 上下文（选区）/ 全部输出加入 AI 上下文”、输入区“终端”快捷按钮（有选区取选区，否则取全部
输出）与上下文检查页的“终端选区 / 终端输出”共用 `App::add_active_terminal_to_ai_context`，成功后
切到上下文页签、进入 AI 视图并聚焦输入框。`resolve_ai_context` 对终端附件直接使用自身快照生成
`ResolvedContextSource`，不依赖工作区或打开文件；`render_context_block` 将其投影为带 `title`、
`source`、`lines` 与可选 `truncated` 的 `<terminal>` 节点，并同样计入 128 KB 总上限。检查面板点击
终端附件会切到检查器终端页签，文件或选区附件则继续打开编辑器并恢复位置。浏览器页面同样没有可重读的
后备缓冲，因此在加入时捕获快照 `AiBrowserContext`（规范化 `url`、`title`、正文 `text` 与 `truncated`）：
`AiContextList::add_browser` 仅接受长度不超过 2048 的 `http`/`https`/`file` URL，按规范化 URL 去重
（标题变化不会产生重复项），正文经 `normalize_snapshot_text` 取最近 24 KB 并在截断时标记。输入区
“页面”按钮（`ai-context-add-browser`）、上下文检查页“浏览器页面”按钮与右侧浏览器工具栏的
`ai-browser-add-context` 均复用 `App::add_active_browser_to_ai_context`：读取 `BrowserState` 当前
`external_target()`、标题与 `markdown` 阅读正文后加入附件，成功时切到上下文页签、进入 AI 视图并展开
检查器。`resolve_ai_context` 对浏览器附件直接使用自身快照而不依赖工作区；`render_context_block` 将其投影
为 `<browser url="…" title="…" content="reference|snapshot" lines="1-N"[ truncated="true"]>`：
`text` 为空的原生 `WKWebView` 页面输出 `content="reference"` 与抓取提示，阅读模式正文输出
`content="snapshot"` 并内嵌正文，浏览器快照同样计入 128 KB 文本上下文总上限。检查面板点击浏览器附件会
切到上下文页签并在右侧浏览器重新打开其 URL。图片使用独立附件模型
`AiImageContext`（规范化绝对路径、文件名、MIME 与字节数）：`AiContextList::add_image` 校验普通文件、
非空、PNG/JPEG/WebP/GIF/BMP 扩展名、单张 5 MB 与图片合计 8 MB，并在计算合计上限前先去重；图片仍占用
8 项上下文总上限。输入区与上下文检查页的“图片 / 添加图片”调用原生多文件选择器，Finder 直接拖入输入区
的图片与工作区文本文件也会分别附加。AI 输入框的 `on_key_preview` 先拦截 `⌘V`
（`App::handle_ai_prompt_paste_key`），通过 `Tx::read_clipboard` 读取系统剪贴板后交给
`attach_clipboard_to_ai_composer`：含文件时复用 `attach_dropped_files_to_ai_context`；含图片时由
`store_clipboard_png` 把 PNG 按内容哈希写入会话配置目录旁的 `clipboard-images/clipboard-<hash>.png`
（无会话路径时退回系统临时目录），复用前比较完整文件字节，再按常规图片附件去重并附加；纯文本则调用
`AgentPromptEditor::paste` 并同步刷新斜杠命令与 mention 选择器。工作区根 `Cargo.toml` 为 `rune` 启用 `native-file-dialog` 特性，
使 Rune 的文件选择入口链接原生对话框实现而非在运行时返回缺失特性错误。`resolve_ai_image_parts` 在发送时重新读取文件并生成 `AgentPromptFile`，
`prompt_body` 把图片追加为位于 text 与 agent part 之后的 `{type:"file", url:"data:<mime>;base64,...",
mime, filename}`；图片不会进入 `<ide_context>` 文本快照。`send_prompt` 允许只有图片而没有文字的请求，
并补充“请查看附加的图片。”作为显示与协议文本；发送失败保留附件与图片草稿。输入区在 `ai_context` 含
终端附件时显示 `ai-terminal-quick-actions`（解释输出 / 分析错误），与选区快捷共用
`prefill_ai_quick_action` 的“仅替换空输入或已知快捷提示”规则。发送成功后清空本次附件，但把附件
标签保存在用户消息记录中，旧版没有标签字段的会话仍可反序列化。诊断跳转与选区块共用行列到 UTF-8
字节偏移的换算，多字节字符和 CRLF 不会把光标落到错误列或无效字符边界。

网页链接是独立的只读来源类型：`AiContextKind::Link` 搭配 `AiLinkContext { url }`，`AiContextAttachment.link`
使用 serde 默认值以兼容旧草稿。`AiContextList::add_link` 经 `normalize_link_url` 规范化：只接受 `http` /
`https`，裸域名（主机含点号）自动补 `https://`，`localhost` / `127.0.0.1` / `[::1]` 自动补 `http://`，拒绝
`javascript:`、`file:`、含空白字符、邮箱误判与超过 2048 字符的输入；去重由 `same_context` 按规范化 URL 比较，
重复时返回 `ContextAdd::Duplicate`。输入框粘贴的内容若整体是单个链接（`standalone_link_url`）会直接收为上下文
胶囊而不是写进草稿。`+` 菜单的 `ai-context-add-link`（“网页链接…”）与上下文检查页“发送上下文”快捷行的
`ai-ctx-add-link` 都调用 `App::open_ai_link_dialog`，经 `push_ai_link_dialog_overlay` 渲染 560pt 弹窗：品牌渐变
顶线、渐变图标徽记、`ai-link-url-input`（`TextInput`，带清除按钮与聚焦全选，回车提交）与错误行
`ai-link-dialog-error`；输入框的 `on_change` 经纯函数 `clear_ai_link_error` 在用户改动文本时清掉上一次错误，
再次提交无效地址仍会重新提示。Esc、关闭、取消、遮罩统一走 `App::close_ai_link_dialog` 并把焦点交还
`ai-prompt`；提交成功后切到上下文检查页签、同步草稿并提示“已将网页链接「…」加入上下文，发送时由 Agent
按需读取”。发送阶段 `render_context_block` 把它投影为 `<web_link url="…" host="…">这是用户附加的网页链接
来源，不是已读取的页面内容；需要时再使用可用的网页抓取或浏览器工具读取此地址。</web_link>`，不抓取页面正文，
也不计入 128 KB 快照文本上限。输入区胶囊点击在右侧浏览器打开该 URL，右键菜单动作文案为“在浏览器中打开”。
输入区胶囊与检查器附件的右键菜单由 `context_attachment_menu` 生成，额外接收 `copyable` 参数：仅当 `context_attachment_copy_url` 能从 `Link` 或 `Browser` 附件读出 URL 时插入「复制链接」（`ai-context-copy-url`），选中后 `tx.copy(url)` 并提示「已复制链接 <url>」；单测 `context_attachment_copy_url_only_covers_link_and_browser_sources` 锁定该范围。
调试夹具 `link-context` / `link-dialog` / `link-dialog-error` 分别覆盖胶囊与检查器、弹窗与错误态，单测
`link_context_accepts_http_links_and_renders_as_a_source` 与 `link_dialog_edit_clears_stale_error_only_once`
锁定规范化、去重、XML 投影与错误清除行为。

已发送图片由 `AiPromptImage` 保存 `path`、`filename` 与 `mime`，`AgentItem::User.images` 使用
`serde(default)` 保持旧会话兼容；`AgentConversation` 持久化这些元数据但不复制图片字节，会话包导出会
剥离本地图片元数据，远端历史回放暂不恢复图片。`send_prompt` 在清空输入区前快照附件，立即发送、中断后
立即发送、提示词队列与发送发件箱都会携带同一份元数据，失败重试和排队恢复因此不会丢失气泡缩略图。
`sent_prompt_images` 使用 Rune `ImageCache` 生成 132×88 缩略图；`App.ai_image_loads` 以路径、逻辑尺寸
与缩放为键暂存未完成的 `Image` 句柄，保留缓存引用直到后台解码完成，并由 `poll` 中的
`mark_ai_image_loads_settled` 触发一次视图重建以移除占位或错误提示。全屏查看器由
`AiImageViewer { message_index, image_index }` 与 Rune `ImageZoom` 组成，`Preview` 负责遮罩、缩放、
拖动、适应窗口与关闭动作；左右裸方向键只在未放大时切换图库，切换图片后重置缩放。缩略图、查看器或
其它视图请求共用同一待完成句柄表，条目完成后立即移除，避免长期占用解码句柄。切换工作区、重置/恢复会话、
清空会话、删除消息、历史替换、回退截断与命令失败回滚都会调用 `reset_ai_image_viewer`，避免消息索引漂移
后仍保留查看器状态。

`ai_comments` 独立管理代码行批注，避免把捕获的预览混入普通上下文总字节限制。编辑器菜单、命令面板和
调试夹具共用 `App::open_ai_line_comment_prompt`：按 anchor/focus 的字节偏移换算为覆盖的完整 1-based
行范围，无选区时取当前行，再从当前缓冲抓取预览并拒绝空白或超过 12 KB 的选择。弹层使用 Rune
`TextArea::return_inserts_newline(true)`，普通 `Enter` 换行，`⌘Enter` 或按钮提交，`Esc` 取消；编辑已有
批注复用同一状态和输入框。`AiLineComments` 只接受规范化工作区相对路径，限制 8 条、每条正文 4000
字符，并在加载时修复零 ID/重复 ID、丢弃非法路径与空正文。输入区卡片以实时打开的 `Document` 重新提取
所选行判断“代码已变化”，不在每次渲染时读取未打开文件；发送前 `resolve_ai_line_comments` 则优先使用
最新未保存缓冲，否则从工作区读取磁盘内容并重新校验行范围。`render_line_comments_block` 将当前代码与
批注投影为转义后的 `<line_comments><line_comment id path lines changed><code/><note/></line_comment>`
块，并执行单条与合计 64 KB 上限；它追加在普通文本上下文之后，只有批注时仍可发送并附带默认提示。发送
成功清空批注，失败保留；捕获预览随会话草稿持久化，但发送请求始终使用发送时读取的代码。调试构建的
`DEVECO_RUNE_DEBUG_AGENT_INTERACTION=line-comment|line-comment-open` 可在离线快照中打开新增弹层或
生成示例批注，正式构建不创建伪造状态。

AI 工具调用通过 `ai_tools` 模块管理单次界面会话内的展开状态：索引为键的覆盖表让错误默认展开、
其余默认折叠，同时保留用户手动切换结果，切换或恢复会话时清空。`events` 在投影 `message.part.updated`
时保留工具输出并从 `state.input.command`（或 `cmd`）提取 shell 命令，随工具项一起持久化；
非 `todowrite` 工具仍以 `AgentItem::Tool` 渲染。展示前统一移除 CSI/OSC 转义、把回车规范为换行并
丢弃其它控制字符，长输出按字符边界截断到展示上限，复制仍使用完整净化文本。展开卡片在固定的
220px 独立滚动区内渲染，折叠时只显示首行摘要。对话渲染把相邻 `AgentItem::Tool` 收入同一个
`ai-tool-timeline-*` 容器（`gap(0)`），每张卡片以左侧 1px 竖线串成连续时间线；卡片外层启用
`hover_group()`，内层 surface 使用 `group_fill` / `group_border` 与 `hover_motion`，因此鼠标悬停或
header 通过 Tab 获得键盘焦点时，整行统一过渡到 2px 圆角蓝色描边（失败项用红色描边），展开状态继续保留
描边和浅色底面，chevron 也随悬停/聚焦显现。`bash` 调用的“终端运行”按钮在 AI 模式下保持对话视图，
展开检查器“终端”页并把命令写入当前 PTY；编辑器模式下复用 `run_task` 打开底部终端页。
两条路径共用同一套 PTY、待启动命令与终端历史，不另起命令执行通路。精简模式下同一时间线改由
`tool_run_timeline` 分行：连续的已完成工具按 `compact_tool_chunks` 合并，`tool_group_card` 复用相同的
左侧竖线、`hover_group()` 与蓝色悬停/展开描边样式渲染“已使用 N 个工具”，点击或键盘激活后展开原卡片；
组状态由 `AiToolPresentation::group_overrides` 持有，详见 `conversation_flow` 模块说明。
`ai_tools::workspace_file_reference` 从工具标题、命令或输出首行提取路径片段，依次匹配工作区相对路径、
根目录前缀剥离后的绝对路径和唯一基名，剥离 `:行:列` 后缀并拒绝歧义基名、目录项、`..` 与外置绝对路径；
匹配成功的工具卡片渲染 `ai-tool-open-{index}` 按钮，由 `App::open_ai_file_in_inspector` 打开到检查器
编辑页并在窄窗口展开抽屉。`plan_write` 的输出行 `Plan written to <path>` 会被单独识别为计划路径：解析
工作区相对或根目录内的绝对路径，经 `is_safe_workspace_relative_path` 与 canonicalize 校验防止 `..`
和符号链接逃逸后，以 `ai-tool-plan-{index}`“打开计划”按钮打开隐藏目录中的计划文件（工作区快照默认
不扫描 `.deveco` 等隐藏目录，因此 `open_ai_file_in_inspector` 在常规快照路径失败时回退到允许隐藏路径的
安全打开）。右侧“计划”页通过 `latest_plan_written_file` 从 `agent_items` 逆序查找最新仍存在的计划文件，
以 `ai-plan-file` 卡片显示相对路径与“打开计划”按钮；即使尚未收到 `todowrite` 任务列表也会保留该入口并
解释 plan_write 与任务列表的关系。展开详情追加在键为 `ai-tool-body-{index}` 的容器中，以透明度与 3pt 位移入场；
工具操作按钮共用悬停填充、缩放缓动和 `press_motion` 回弹，避免瞬时状态切换。
`ai_tools::tool_web_url` 把工具名规范化为字母后仅识别 `webfetch`，先从标题提取首个 HTTP(S) URL（兼容
`<url> (<content-type>)` 标题与含括号的 Wikipedia 等路径），标题没有时再扫描输出文本；候选地址会去掉
尾部标点与不配对的 `)`/`]`/`}` 后交给 `url::Url` 校验。匹配到的卡片渲染 `ai-tool-browser-{index}`
“打开浏览器”按钮，`App::open_tool_web_url` 调用 `browser_navigate_link` 切到 AI 右侧浏览器页并在窄窗口
展开抽屉，同时在底部提示目标地址；历史恢复的 `AgentItem::Tool` 同样保留标题与输出，因此按钮不会丢失。
子任务不是第二套 Agent 协议：`deveco_agent::events::tool_subtask` 从真实 `task` / `subtask` 工具输入与
metadata 提取 `AgentSubtask`，包括 Agent、描述、提示词、子会话 ID 与后台标记，并由持久化层原样保留。
`open_agent_task` 切到“任务”页并把当前工具下标写入 `selected_agent_task`，随后只通过现有
`load_session_history` 拉取子会话；`agent_task_views: HashMap<session_id, AgentTaskView>` 为每个子会话
独立保存加载、错误、消息、工具 part 索引、计划、运行状态以及权限/提问卡片。`poll` 在进入主会话分支前
按事件 session ID 路由，只有已由父任务 metadata 或现存任务视图确认的子会话才接收实时事件；子会话的
文本与思考增量、完整文本与思考快照、工具状态、计划、busy/idle、重试、错误和人工请求都不会写入 `agent_items`。
子会话历史投影保留 `AgentHistoryItem` 的 part ID，`AgentTaskView::apply_history` 用它重建索引并把迟到
历史与当前实时项按 part 合并：文本与思考内容取更完整的实时内容，工具按 pending/running/finished 状态合并且不
重复创建卡片。任务页显示实时同步状态、重试提示和待确认总数；加载失败时保留重试入口，未取得会话 ID
时只展示真实委派字段与工具输出。`normalize_agent_subtasks` 在恢复本地会话、应用服务端历史与切换会话时
从旧工具输出 `<task id="…">` 回填缺失的子会话 ID 与描述，保证历史 task 卡片仍可点击查看；`task_result_text`
去掉 `<task>`/`<task_result>`/`<task_error>` 包装供主工具卡片和任务页展示，且 task 工具不再把 slash
command 误当成 shell 命令暴露“终端运行”。`tool_card_has_body` 将 `subtask` 本身视为可展开内容，因此 task
处于 pending/running 且尚无输出时仍显示展开按钮与“查看任务”入口。任务页把委派提示词放入 112px 独立滚动区，并在首条子会话 user
消息与其内容一致时去重，避免数千字提示词把真实子会话记录挤出视野。

浏览器页由 `browser::BrowserState` 独立持有地址、URL、标题、阅读文本、历史、请求序号、待确认地址、
同步地址与后台接收器。地址栏与页面链接走不同解析路径：`resolve_address` 处理 HTTP(S)、裸域名（默认
`https://`）、`localhost`/IP/带端口开发主机（默认 `http://`）、工作区文件与 `file://`，拒绝 `mailto:`
等不支持协议；`resolve_link` 基于当前页面 URL 解析相对链接，本地 `file://` 的 `/path` 按工作区根解析，
仅锚点链接不重载。`file_url`/`local_path_from_file_url` 通过 `url::Url` 编解码空格、中文与百分号转义，
避免朴素字符串拼接。
macOS 上 `browser::native::NativeWebView` 通过 Rune `NativeView`（`El::native_view`）把应用自建的
`WKWebView` 嵌入检查面板，由 Rune 同步位置、尺寸、裁剪、焦点与隐藏，不会覆盖其它页面。它动态加载 WebKit
框架，使用桌面 Safari UA、启用后退/前进手势与链接预览，并注入点击捕获脚本把 `a[target]` 与
`window.open()` 改为当前面板内导航。本地文件通过 `loadFileURL:allowingReadAccessToURL:` 授予工作区（或
文件所在目录）读取权限；远程页面通过 `loadRequest:` 直接加载，完整执行 HTML/CSS/JavaScript。原生模式启用
时 `poll` 读取 `isLoading`、`canGoBack`、`canGoForward`、`title` 与 `URL` 快照以驱动工具栏、页头和地址栏；
`synced_address` 区分程序同步与用户手动编辑，页面重定向或页内链接不会误判为手动输入，待确认地址只在加载
结束后清除，超时未到达目标地址时提示失败。`native_started` 门控原生快照、导航与历史状态，避免创建失败或
回退模式误入 WebKit 分支；非 macOS 或原生宿主不可用时自动落到下面的抓取阅读模式。本地 Markdown、
纯文本、源码与配置类文件（`prefer_reader_local_file` 覆盖 md/txt/json/jsonc/json5/js/ts/tsx/jsx/css/
xml/yml/yaml/toml/rs/py/go/java/c/cpp/sh/log/csv/lock 等扩展名）在 macOS 上也会优先进入阅读模式，
避免 WebKit 把纯文本当作不可读页面；此时 `go` 先重置原生导航状态并清空原生计数，再走本地读取路径，
HTML、图片与 PDF 仍交给 `WKWebView`。

回退阅读模式在 macOS 原生宿主之外仍保留完整支持：本地 HTML/Markdown 同步读取，远程页面由线程和 `ureq`
拉取并发送浏览器 UA、`Accept` 与 `Accept-Language`；连接 6 秒、读取 15 秒、写入 10 秒超时。响应最多读取
2 MiB，超过时截断并在正文标记；最终阅读文本最多 40 万字符。每次导航递增 `request_sequence`，`poll` 丢弃
旧请求结果并区分通道空与断开，后台线程异常时结束加载并提示重试；`pending_address` 检测加载期间的用户
输入，迟到结果不会覆盖地址栏。`fail` 立即结束加载、令旧请求失效并清空旧页面标题与正文。历史最多 80 项，
新导航会截断前进分支，后退/前进只移动历史下标而不重复记录。`html_to_reader` 先保留 `<title>` 作为页头，
再从正文彻底移除 `head`、`title`、脚本、样式、模板、SVG 与注释，并将标题、段落、列表、强调、链接、代码块
和表格转为 Markdown；`html_table_to_markdown` 按 `tr`/`th`/`td` 生成带表头分隔行与列补齐的 Markdown
表格，单元格保留行内强调、链接、代码并转义竖线。该回退模式不执行页面脚本，界面以“阅读模式”徽标与
“内嵌网页”区分。

主回复、子 Agent 会话和回退阅读模式的浏览器正文经 Rune `Markdown` 渲染。AI 文本通过 `agent_markdown` 共用
`selectable`、`copy_source`、`scroll_wide`、`wrap_anywhere` 与流式 `reveal` 参数，并通过
可选的 `MarkdownCodeFrameExtra` 区分场景：完成态主回复传入内联代码操作，子 Agent、流式回复和浏览器阅读模式
传 `None`。`markdown_code_frames` 对普通代码块与差异块统一安装表头工具条，普通块始终显示语言标签与复制按钮，
主回复另有“存为文件”“插入编辑器 / 替换选区”；Mermaid 围栏由 Rune 原生渲染，语法未完成时回退源码。正文共同通过
`markdown_image_resolver` 与 `.missing_image(AltText)` 渲染工作区本地图片；`.image_frame` 让已渲染图片可聚焦、
可点击并进入右侧浏览器预览，链接与子 Agent 会话使用同一处理器。`open_markdown_link_at` 接受 Markdown 基目录，
对本地图片及 HTTP(S) 调用右侧 `browser_navigate_link`，工作区相对文件路径打开到检查器编辑器，
`mailto:` 交给系统默认处理器。回退阅读模式不启用流式揭示，重复使用同样的宽内容与链接策略；原生
`WKWebView` 正文由 WebKit 自行渲染与排版。与编辑器 Markdown 预览相同，`App.markdown_images` 的完成状态由
`poll` 桥接回 Rune 重绘，图片解码结束后正文自动刷新；`browser_navigate_link` 会确保主视图处于 AI 模式，
因此从全部 Markdown 入口点击本地图片都会显示右侧浏览器。浏览器阅读模式构建正文时以当前页面
`file://` 路径的父目录（远程或未知时回退工作区根）作为图片与链接基目录，安装与编辑器预览共用的
`markdown_image_resolver`、`.missing_image(AltText)` 与 `.image_frame`，所以本地 README 中的相对图片
会真实渲染并可点击预览，而不是只显示 alt 文本。

人工交互由 `AgentUpdate::PermissionAsked` / `QuestionAsked` 投影到主会话的 `permissions` / `questions`
或对应子会话的 `AgentTaskView`，请求对象保留 `session_id`，并记录主会话的 `AgentInteractionFocus`。
`AgentRuntime::reply_permission_in_session` / `reply_question_in_session` 把原始 session ID 随命令送入
worker；回复成功后发出的 `RequestResolved` 使用目标会话而不是当前聊天会话，SSE 的 replied/resolved
事件也按同一 session ID 路由，因此子任务回复不会误清主会话或其它任务卡片。
`poll` 在模态框不阻挡时调用 `focus_agent_interaction`：它进入 AI 视图、
取消菜单与悬停状态；权限请求与提问卡改用 `scroll_key_to(card_key, 12.0)` 把卡片顶部对齐到消息视口内
固定偏移处（其余交互仍使用 `scroll_into_view_in("ai-messages", ...)`），避免长卡比视口更高时被自动
对齐到底部而裁掉标题和第一问；权限请求聚焦卡片区域，提问聚焦第一个回答输入框。`RequestResolved`、
成功回复、清空或切换会话都会清除对应的待处理焦点，
避免旧事件把焦点拉回已失效的卡片。权限与提问卡片使用透明度加 6pt 位移的入场 `Transition`，并提供
`role=region`、动态 label/help；权限按钮与提问提交按钮启用 `press_on_return(true)`，因此 `Tab` 聚焦后
按 `Enter` 与点击走同一回调，提交后返回 `ai-prompt`。多题输入通过下一题键名依次转移焦点，最后一题
提交全部回答；按钮在回复等待期间禁用，防止重复发送。工具与计划展开按钮同步暴露 `expanded` 状态。

输入区权限浮层 `permission_popover` 以 440px 为基准宽度并交给 `anchored_fit("ai-composer-permissions",
Side::Top, Align::Start, 8.0)` 约束到 `ai-conversation` 边界；浮层根列与内部 `ai-permission-popover-list`
滚动列同时设置 `.shrink().min_h(0.0)`，使待处理请求较多且窗口高度不足时先压缩列表视口（上限 280px），
而策略区、标题行与底部键盘提示保持固定可见。`pending_permissions` 先列出主会话 `permissions`，再按
排序后的 `agent_task_views` key 追加子 Agent 请求；每张条目卡显示来源徽标、权限/模式摘要、最多三行预览
及“拒绝 / 始终允许 / 仅一次”动作。标题栏“了解更多”为可聚焦的 `ai-permission-learn-more` 按钮，触发
`App::open_permission_policy_settings`：关闭浮层、把 `settings_category` 切到 `SettingsCategory::Ai`、
调用 `open_settings` 并通过 `scroll_key_to("settings-row-default-permission", 128.0)` 定位到
“新对话默认权限”行。调试构建的 `permission-many` 会在主会话与三个子会话视图中注入 6 条请求，用于
无头验证窄宽/窄高窗口的布局约束与滚动。

AI 文件变更审阅由 `deveco-core::change_review` 与桌面层 `agent_changes` 共同实现。发送请求前，
桌面层刷新工作区快照并捕获有界文本基线（单文件 2 MiB、总量 32 MiB，忽略二进制文件）；会话空闲、
出错或切换对话/项目时，再用当前快照比较出新增、修改和删除文件。核心层用 Myers 行差异算法生成带
上下文与 Hunk 头的 Unified Diff，同时为每个完整 Hunk 保存显示行、增删计数以及在 `before`/`after`
文本中的字节范围；超大编辑距离回退为有界整体替换并明确标记截断，同时保留完整基线供回滚。
`HunkDecision` 区分待审阅、已接受与已回滚，`compose_review_text` 校验 Hunk 数量、截断标记、
单调不重叠字节范围与 UTF-8 边界后，按决定从未修改的基线拼出最终内容：待审阅和已接受采用新文本，
已回滚保留旧文本。桌面层 `ReviewedFile` 为每个文件保存 `hunk_decisions`，并通过
`review_content_for` 处理文件级新增/删除映射（例如新增文件全部回滚得到 `None` 并删除文件）。
文件整体状态由各块决定派生为待审阅、已接受、已回滚或部分审阅。

桌面操作统一通过 `ReviewMutationPlan` 计算“当前预期内容”和“目标内容”，由 `apply_review_mutations`
先确认磁盘仍等于当前预期内容，再执行必要写入；无需落盘的状态确认同样校验磁盘，防止把已被手工修改的
文件标记成已接受。写入失败时逆序恢复已完成文件到操作前内容，并只对恢复失败的项更新状态。逐块操作
修改单个 Hunk 决定并即时重写混合内容；逐文件接受/回滚会把该文件所有块设为同一决定；批量接受/拒绝
只处理仍待审阅的 Hunk，保留用户已明确接受或回滚的决定。差异截断或没有可用 Hunk 时禁用按块按钮并
回退到文件级操作。每份审阅在收尾时记录所属会话 `conversation_id` 与当时 `agent_items` 的条目数
`anchor_item_count`；对话流通过 `ordered_change_reviews` 把卡片插回产生它的那一轮末尾，后续新消息、
回退裁剪、切换或新建对话都不会把旧审阅带到别的轮次或会话，条目减少时锚点钳制到可见末尾。
对话流渲染变更卡片，检查区“变更”页在 Unified Diff 中按 Hunk 绘制状态徽标、
增删计数和接受/回滚按钮；按钮启用悬停、按压缩放与 `press_on_return`，状态徽标以唯一键触发入场
`Sequence`，在决定变化时播放透明度、缩放和位移过渡。审阅只追踪落盘文本变化，二进制、超大文件或
未完整捕获的工作区会在界面标记为不完整。

修改块级的键盘审阅复用同一套 Hunk 决定与写盘校验。应用状态保存 `ChangeHunkFocus`（审阅 ID、文件序号与
Hunk 序号），没有显式焦点时当前块解析为该文件的第一块。`review_hunk_block` 使用稳定的
`change_hunk_key(review_id, file_index, hunk_index)` 作为块容器键，并在块容器上注册
`on_focus_within_change`：鼠标点击、Tab 聚焦任何块内按钮或由导航代码聚焦块头时，都会更新
`ChangeHunkFocus`，让当前块描边、`修改块 n/N` 指示与后续快捷键作用对象保持一致，同时不重建块节点以避免
丢失焦点。互逆的 `adjacent_review_hunk_index` 负责环绕导航；`move_change_review_hunk_selection` 供
`ai-review-diff-scroll` 内的无修饰 `↑`/`↓`（在捕获阶段处理）与 `⌥F5`/`⇧⌥F5` 共用，更新状态后以
`tx.scroll_into_view_in` 定位块容器，并通过 `tx.focus_when_shown` 聚焦固定的块头键
`ai-hunk-header-…`，因此检查器由隐藏变为可见时也能完成跳转。`open_change_review_hunk_in_editor` 计算
“当前混合决定下的预期内容”中该块的字节区间：`composed_hunk_range` 按 `compose_review_text` 的同一套
不重叠、UTF-8 边界与选择长度规则累加未变间隔与各块采用的旧/新文本长度；若活动文档等于预期内容则精确
建立选区，否则只把光标放到按字符边界钳制的近似偏移并提示内容已变化。

接受与回滚当前块由 `decide_current_change_review_hunk` 统一处理：先通过 `selected_change_review_hunk_target`
解析审阅、文件与当前块，重复决定只给出提示，实际变更仍调用 `set_change_review_hunk_decision`，所以沿用
磁盘前置校验、失败回滚与结果提示；随后重新展开“变更”检查页并把焦点还给块头。命令面板在
`selected_change_review_hunk_target` 有值时加入“AI 审阅：接受当前修改块”“AI 审阅：回滚当前修改块”
“AI 审阅：下一处修改块”“AI 审阅：上一处修改块”四个命令；快捷键 `⌥Enter`/`⌥⌫` 仅在 AI 模式、当前为
“变更”检查页且焦点位于 `ai-inspector-pane-changes` 内时生效，避免抢占编辑器与输入框的 Option 组合键。

行编辑快捷键由窗口级 `on_key_capture` 在文本输入默认处理之前接管，并且只在当前编辑器持有焦点时生效，
避免 `Alt+方向键`、`⌘Enter` 等组合被编辑器自带的导航或编辑行为吞掉。桌面层主动聚焦编辑器时使用
作用域内的 `input` 节点，而不是选择编辑器容器内首个可聚焦控件，防止焦点落到折叠按钮。
`⇧⌥F` 与 `⇧⌥A` 同时检查事件字符和 `Tx::key_base()`，因此 macOS 上 Option 组合产生变形的文本
字符时仍能按物理基础键触发格式化与块注释切换。
`⇧⌥→/←` 同样由窗口级捕获优先于 Rune 的词语选择，调用同一 `deveco_core::expand_selection` 与
`shrink_selection`；只有活动编辑器持有焦点时生效，命令面板和右键菜单复用 `update_active_selection`，
多光标时不静默改写额外 caret，而是保留原选区并给出提示。
整行选区与行末光标共用 `deveco_core::expand_line_selection` 与
`selected_line_end_positions` 两个纯函数，语义对齐 VS Code 的 Expand Line Selection 与
Add Cursors to Line Ends：`⌘L` 按当前选区触及的首行行首与末行后一行行首计算目标范围，
越过末行时停在该行内容末尾，因此重复按下会逐行向下扩展且不越过文档，CRLF 的行尾一并包含，
反向选区归一为正向选区。`⇧⌥I` 只处理非空选区：为选区覆盖的每个完整行生成行内容末尾光标，
末行仅在选区终点不在行首时生成选区终点光标，随后通过 `TextEdit::set_carets` 一次性替换
全部 caret，由 Rune 负责去重、重叠合并与主光标保留；两者都通过 `active_caret_snapshot`
读取主光标与附加光标的原始方向，从而支持多光标，空文档、空选区或已到文档末尾时给出状态提示。
`⇧⌥I` 与其它 Option 组合一样同时检查事件字符和 `Tx::key_base()`，保证 macOS 产生变形字符时仍能识别。
多光标同样由 `TextEdit` 的原生 caret 集合驱动：`⌘D` 调用 `add_next_occurrence`，`⌥⌘↑/↓`
分别调用 `add_caret_above/below`，`⌥` 单击与拖动通过 Rune 的 `MultiCaretClick::Alt` 添加或切换光标，
不复制一份编辑器状态；后续输入由 Rune 同时作用到全部选区。
`CursorHistory` 独立保存最多 64 组 `TextSelectionRange` 快照，供 `⌘U` / `⇧⌘U` 恢复整组选区及其
anchor/focus 方向，不写入 `TextEdit` 的文本撤销历史。结构化的选区命令以操作前后的快照即时记录，
鼠标按下时由 `on_input_press` 捕获起点，拖动或 `Option` 多光标修改只通过 `on_input_selection`
更新待提交终点，并在下一次操作、撤销或文本变化前合并为一步；内容变化会清空该独立历史。
列选择由 `deveco_core::step_column_selection` 生成完整的矩形 caret 集合，桌面层只把结果交给
`TextEdit::set_carets` 并保存 `ColumnSelectionState` 中请求的起止字符列。该状态用于跨短行恢复列宽：
每行按自身字符数钳制端点，但后续长行仍使用原请求列，而不是把短行行尾误当成新的矩形边界。
算法从主光标或单个选区活动端点起步，识别连续行上可由同一组起止列钳制得到的矩形 caret，
同步用户用 `⇧←/→` 调整后的列区间，并在向上或向下移动时重建主光标位于活动边缘的有序选区，
同时保留反向选区的 anchor/focus 方向。非连续行、不同列宽或跨行普通选区等多光标组合返回拒绝，
不会覆盖手工构造的零散光标；`document_changed` 会在文本变化、撤销重做和格式化后清空列选择状态。
`⌥⇧⌘↑/↓` 在窗口级 `on_key_capture` 中优先于 Rune 的方向键处理，命令面板和编辑器右键菜单调用同一个
`step_active_column_selection` 入口，并在无法继续扩展或需要重置时给出明确状态栏提示。
文本大小写与命名风格转换通过 `active_caret_snapshot` 收集全部选区，生成包含附加选区的编辑操作，
并在同一个撤销组中恢复全部 caret。
编辑器在窗口级 `on_key_capture` 中接管单光标的空选区复制与剪切，因为 Rune 原生复制路径在无选区
时不会调用 `CodeEditor::on_input_copy`：`deveco_core::line_clipboard` 返回整行加行尾的剪贴板文本
及独立删除操作，文本通过 `Tx::copy` 写入系统剪贴板，末行与 CRLF 文档不会留下悬空换行，剪切操作
继续经 `apply_editor_operation` 进入同一撤销历史。已有选区或额外光标时不拦截，交回 Rune 原生实现。
`CodeEditor::on_input_paste` 在开启自动缩进且只有单光标时调用
`deveco_core::auto_indent_pasted_text`：规范化 CRLF 剪贴板文本，以非空行的公共缩进为基准移除源缩进，
再把当前目标行的空白或制表符缩进加到后续非空行，保留相对层级并跳过纯空白行；选择起点位于行首缩进中时
会补足首行缺失的行级缩进，并在剪贴板以换行结尾时恢复被拆分后续文本的行级缩进。目标文档使用 CRLF 时，
行尾的 `\r` 不会被误认为行内内容，避免在已有独立缩进时重复追加目标缩进。多光标则交给
`deveco_core::auto_indent_multi_paste`：对每个非重叠选区调用同一规则，按选区在文档中的升序累计长度变化，
从后向前应用替换并返回更新后的全部光标位置；结果由 `apply_editor_operation` 放入一个 `TextEdit` 撤销组，
避免逐次插入把撤销历史拆开。若剪贴板按行数恰好匹配光标数、不是多行文本或选区异常重叠，则返回失败并交回
Rune 原生粘贴，保留其逐光标分配语义。关闭自动缩进时直接使用原生粘贴。单光标自定义粘贴继续调用
`editor_content_changed`，多光标路径复用 `apply_editor_operation` 的 `document_changed`，两条路径都同步
未保存状态、分析、诊断与查找结果。
已关闭标签按工作区维护有界恢复栈，记录相对路径与主选区字节范围；`⇧⌘T` 先确认文件仍在工作区快照中，
再重新打开并校验字符边界恢复选区，切换工作区时清空，避免跨项目恢复失效路径。

编辑器内 `⌘+单击`（Windows/Linux 为 `Ctrl+单击`）复用 `go_to_definition` 的同一链路：
`definition_click_offset_on` 只接受单次主修饰键点击且落在渲染字形上（`InputPress::glyph_offset`），
排除 `Shift`/`Alt` 与 Apple 平台上的 `Control` 组合，点击空白处或 `Option` 多光标点击继续走 Rune 原生
放置与多光标逻辑。`App::prepare_definition_click` 在分屏中先通过 `activate_tab_in_editor_group` 激活并
聚焦被点击编辑组（AI 检查器编辑器使用 `code-editor-{index}` 焦点键），把字节偏移夹到字符边界后用
`set_selection` 折叠为单光标，并记入指针光标历史与 `⌘U`/`⇧⌘U` 的独立历史；随后由
`tx.focus_in(..., "input", true)` 恢复输入焦点并调用 `go_to_definition`。语言服务器响应仍以
`document.edit.focus == focus_byte` 校验当前文档与位置，本地回退、跨文件 `reveal_active_editor` 与
导航历史行为与 `F12` 完全一致。

导航历史由 `navigation_back` 与 `navigation_forward` 两个有界栈维护，元素记录相对路径以及主选区的
anchor/focus 字节偏移。`open_relative_path` 在确认目标存在并成功读取后、切换活动文件前记录当前位置，
因此搜索结果、转到定义、快速打开和项目树双击共享同一历史；栈会去除连续重复项，新导航清空前进栈，
容量限制为 50 条。返回/前进通过抑制标记调用同一打开流程，再按字符边界夹紧并恢复选区，缺失文件跳过，
标题栏按钮在栈为空时禁用。恢复位置会保留 AI 工作区并展开检查器编辑页；`reveal_active_editor` 统一
处理快速打开、工作区符号、转到定义和引用跳转的落点，在 AI 模式展开并聚焦检查器编辑器。项目内重命名会
同步重写两个栈中的直接与嵌套路径，避免历史指向旧文件名。
这三类导航入口（标题栏、`⌘[`/`⌘]` 与命令面板）复用同一对方法，保证行为一致。

编辑器标签循环与问题导航共享 `adjacent_index` 的环形语义：没有当前项时正向落到首项、反向落到末项，
已有当前项时在边界回绕。`cycle_editor_tab` 只在编辑器作用域内响应 `⌃PageUp/PageDown`，
`⇧⌘[/]` 与命令面板使用同一入口；切换沿用 `activate_tab_by_id` 的导航历史、拆分组交换和编辑器焦点
同步。`problem_selected` 保存路径、行列、代码和消息组成的 `ProblemKey`，而不是易受排序影响的索引；
源码或任务输出刷新后只在同一诊断仍存在时保留选中状态，下一次 `F8` 会从当前位置继续。
`move_problem` 对 `all_diagnostics()` 的合并列表执行环形选择并复用 `open_problem` 打开文件与定位；
成功后才更新提示，问题面板按同一键绘制选中底色，避免文件打不开时出现虚假选中。

右键菜单统一走 Rune 的 `in_window_popup_menus` 通道：应用注册 `on_popup_menu` 与 `on_field_menu`，
把 `PopupMenuRequest` 和 `FieldMenuRequest` 保存在 `App` 中，再由 `menus::overlays` 用 `rune_kit::Menu`
挂到视图覆层。编辑器字段菜单保留 Rune 的剪切/复制/粘贴与拼写项，并追加 IDE 行注释、块注释、行缩进与反缩进、合并行、
扩展与缩小选区、扩展为整行选区、在所选各行行尾添加光标、格式化、自动换行、大小写转换、行排序、尾随空白修剪、
代码折叠、AI 上下文和转到定义；
扩展选区要求文档非空且只有主光标，缩小选区要求只有主光标且存在非空选区或可回退的扩选历史，
整行选区只要求文档非空，行末光标要求存在非空的单光标或附加选区；文本转换按菜单打开时的选区决定可用状态，
排序、缩进、反缩进和合并行按文档是否包含可处理内容决定可用状态。
标签与终端菜单使用同一套窗口内 Menu，因此跨平台渲染与交互
一致，也便于无窗口回放验证。批量关闭标签通过 `pending_close_tabs` 队列从后向前执行；遇到脏缓冲会弹出
保存确认，取消会清空队列且不继续关闭。终端菜单复用同一组 `TerminalSessions` 操作，不维护第二套进程状态。

`pending_close_tabs` 存储稳定的降序索引，并由 `take_next_close_index` 从队首取出，确保先关闭高索引标签，
避免关闭后索引前移造成漏关；关闭右侧、关闭其他与全部关闭共用该队列。标签菜单的“从磁盘重新加载”只通过
`Workspace::read_text` 读取当前工作区文件；脏缓冲先进入 `FilePromptKind::Revert` 确认，读取成功后才替换
`TextEdit` 并更新 `saved_text`、折叠、分析、查找与搜索失效状态，读取失败时保留原缓冲。面包屑路径由
`relative_path` 逐段构造，每一段调用 `reveal_in_project_tree` 展开侧栏并定位项目树节点，不改变活动文档。
文件段之后按当前缓冲的光标字节、大纲符号和词法屏蔽后的大括号范围确定包含光标的符号链；点击符号段会记录
导航历史并跳回声明起点。字符串、模板字符串和注释中的花括号不会参与范围判断。

文件变更包含完整的新建、重命名、删除、复制、剪切、粘贴和未保存确认流程；退出时通过
`App::on_close_request` 拦截未保存缓冲。资源管理器维护独立于系统剪贴板的应用内项目剪贴板，
记录源路径和复制/剪切模式。复制粘贴按 `name copy.ext`、`name copy 2.ext` 递增且不覆盖现有项目，
剪切复用不覆盖目标的重命名并同步重映射已打开文档、双编辑组和导航历史路径；切换工作区会清空该剪贴板，
避免相对路径引用到另一个项目。右键菜单与文件树聚焦时的 `⌘C` / `⌘X` / `⌘V` 共用这一状态。
资源管理器的拖拽移动由 `project-tree-drop-zone` 的纵向 `on_drag` 状态机驱动，在不干扰行点击、
打开和折叠的前提下接管文件树按压。拖拽期间通过滚动条包装层内的
`project-tree/viewport-scroll-area/viewport` 读取真实滚动位置，用可见行号计算文件夹目标，
空白区域映射为工作区根目录；目标行与根目录落点线分别以蓝色表示可移动、红色表示拒绝。
指针停留在上下边缘时由 `poll_project_tree_drag` 按真实经过时间与靠近边缘的深度连续推进滚动，
并在到达边界或离开边缘后停止。提交阶段复用 `move_project_entry_to` 的原子重命名和路径同步流程，
因此磁盘移动、已打开文档、双编辑组、导航历史与资源管理器定位保持一致；同目录、目录自身或子树、
同名冲突均在开始移动前由纯规则函数拒绝。相关落点、移动规则和滚动曲线均有不依赖窗口的单元测试。
文件或目录的重命名与移动由 `commit_project_entry_move` 统一提交：在磁盘变更前，
`module_path_edits_for_move` 使用旧分析与当前缓冲解析每条 TS/JavaScript 相对导入/转导出，筛出目标落在
移动范围内的模块，并按“导入方也随目录移动”后的路径重新计算相对说明符；`moved_module_specifier`
保留显式扩展名（含 `.js` → `.ts`/`.tsx` 源映射）、无扩展名风格、目录 `index` 简写和原始引号，
只生成覆盖引号内内容的 `ModulePathEdit`。提交时先原子重命名，再通过 `apply_module_path_edits`
校验边界与区间不重叠，未打开文件成功写入后继续写盘，失败时逆序回滚已写文件并恢复目录名；
已打开缓冲通过撤销组应用全部说明符修改，并统一刷新分析、Git 与搜索状态。
资源管理器的 Git 状态来自最近一次 `refresh_git`，构建文件树时把仓库相对路径映射为工作区相对路径，
过滤仓库外或非规范路径，再为文件保存直接状态、为所有祖先目录聚合唯一变更数和优先级最高的状态。
文件夹节点显示彩色圆点与变更数量，文件节点显示 `M`/`A`/`U`/`R`/`D`/`!` 徽标和状态色；
Git 暂存、提交、分支切换、工作区刷新及项目切换都会重建装饰，同时保留当前文件树选择和过滤条件。
切换项目会先保存旧会话，再重建文件监听、外部 Agent、终端和搜索状态。编辑器字号与自动换行设置
写入用户配置目录。

`recent_projects` 模块以版本 2 格式把工作区库原子写入用户配置目录的 `recent-projects.json`：每个条目保存
规范化路径、可选的固定时间与归档时间，加载和保存时按“已固定活动项、普通活动项、已归档项”稳定分组，
去重、剔除不存在的目录并截断为 48 项，因此容量清理优先淘汰已归档项。版本 1 的路径数组会在读取时迁移为
无固定/归档状态的活动条目，未知版本安全回退为空库，损坏或类型错误的 JSON 返回明确错误；
`DEVECO_RUNE_RECENT_PROJECTS_PATH` 可覆写路径。切换、固定、归档、恢复、分组内移动和移除都通过纯数据函数
修改后立即持久化；打开已存在的活动项目不会移动手动顺序，打开已归档项目会清除归档状态并回到活动区。
标题栏项目控件与 AI 工作区浮层都展示当前、固定、活动与归档状态，行内操作共享同一套验证与持久化逻辑；
切换复用 `switch_workspace` 的脏缓冲保护与会话重建流程。
项目树右键的“加入 AI 上下文”先打开目标文件，再复用 `add_active_file_to_ai_context`，不复制另一套
附件状态。“在另一编辑组打开”走独立的跨组打开流程：先记录源组标签集合与活动 ID，再加载或复用目标文档，
恢复源组集合后把目标 ID 加入另一组；因此目标尚未打开、已经存在或源组为预览标签时都不会改变源组内容，
未保存缓冲仍由两个编辑组共享。

`open_in` 模块实现文件、文件夹与外部应用的桥接。启动时 `installed_apps` 按当前平台探测已安装的
Finder/文件管理器、终端以及 Visual Studio Code、Cursor、Zed、iTerm2、Ghostty、Warp、Xcode、
Android Studio 与 Sublime Text，把结果缓存在 `App.external_apps`，项目树菜单、编辑器标签菜单、
工作区切换器底部和命令面板只展示可用项。`target_layout` 统一计算文件父目录、工作区根与项目上下文；
VS Code/Cursor/Zed 打开工作区内文件时同时传入根目录，终端始终定位到目录，Finder 以 `-R` 精确选中，
默认应用直接打开文件。`launch_spec` 只生成参数数组并由 `std::process::Command` 直接执行，
不经过 shell 拼接；macOS 使用 `/usr/bin/open -b <bundle>`，Linux 与 Windows 分别使用平台命令。
调用前校验目标存在并拒绝相对路径，启动失败或应用缺失会把截断后的错误显示在状态栏；无头测试模式只完成
路径与命令规划，不启动系统应用。

窗口级文件拖放由 `file_drop` 先做纯规划再做状态变更：所有路径先规范化、去重并限制为 32 项，
再区分普通文件与项目文件夹。项目内文件编译成相对路径并逐个复用 `open_relative_path`；单个文件夹
通过 `switch_workspace` 切换；项目外文件只有在来自同一目录且当前没有脏缓冲时才切换到该目录并打开。
混合项目内外文件、跨目录外部文件、文件夹与文件混拖、无效路径和不存在的路径都会拒绝整个拖放并保留
当前工作区。设置、退出确认、文件确认、命令面板等模态浮层打开时同样拒绝拖放，避免跨状态修改。
拖放悬停由窗口根节点的 `on_drop_hover_within` 读取当前路径并绘制平直目标提示，离开后清除；
`on_drop_files` 与菜单浮层共用根节点，切换工作区时会清理残留的悬停状态。

对话输入区同时是文件拖放目标：`ai_mode::composer` 的 `on_drop_hover` 更新 `ai_composer_drop_hover`（模态浮层
打开时保持为假），`on_drop_files` 调用 `App::attach_dropped_files_to_ai_context`。`file_drop::plan_ai_context_drop`
对每个拖入路径先 canonicalize，再与规范化工作区根比较，只保留工作区内的普通文件并按相对路径去重，外置
路径、目录、失效路径与重复项计入 `skipped`；随后逐个复用 `add_workspace_file_to_ai_context`（优先读取未保存
缓冲区）并统计加入、重复与服务端/大小校验失败。`attach_dropped_files_to_ai_context` 会先把可识别的本地图片
分流给 `add_image`（允许工作区外图片），其余路径才交给 `plan_ai_context_drop`；成功时把检查页切到“上下文”
并聚焦 `ai-prompt`。悬停输入区
时根节点的 `on_drop_hover_within` 仍会置位 `file_drop_hover`，`view()` 用 `ai_composer_drop_hover` 抑制全屏
“打开拖入内容”蒙层，改由输入区自身的蓝色描边与 `ai-composer-drop-hint` 提示；离开输入区、完成放置或切换
工作区时两种悬停状态都会复位，拖到输入区外仍走原有的项目/文件打开流程。

`git_workspace` 模块把源代码管理组织为变更、分支、历史与 Stash 四页，并在中央工作区显示统一 Diff。
暂存区和工作区分别提供文件级与 Hunk 级操作，丢弃和删除前必须确认；分支页显示合并/变基状态并支持
创建、切换、合并、继续变基及放弃操作。Diff 解析限制为 2400 行并显式提示截断，避免超大提交阻塞
工作台。

`settings_panel` 复用同一组 `EditorSettings` 模型，修改后立即更新打开的编辑器并通过 core 原子写入
用户配置；自动保存由 `poll` 中的延迟计时触发，保留手动保存提示且不污染用户反馈。设置以整页
`page-settings` 呈现：左侧 `settings-nav` 为分类导航（AI 对话 / 模型 / 技能 / MCP 服务 / 快捷键 /
文本编辑器 / 编辑 / 保存）与
“返回应用”以及顶部搜索框，右侧 `settings-main` 为可滚动的设置卡片和吸底操作栏；可由 `⌘,`、标题栏齿轮或命令面板
打开，`Esc`、返回按钮或再次点击齿轮回到之前的编辑器/AI 视图，功能页与设置同时只保留一个并使状态栏
隐藏。启用 `format_on_save` 后，所有保存入口在通过磁盘冲突检查后，对
未保存的 TypeScript 和 JavaScript 缓冲运行内置格式化器，再写入磁盘；格式化作为单独撤销步骤，
按原行列和行首缩进偏移重映射选区两端，避免整文件替换后光标跳到文件末尾。自动保存、全部保存、
关闭标签前保存和退出前保存共用同一管线；手动 `⌥⇧F` 的语言服务器优先策略不受此设置影响。

`settings_search` 为整页设置提供可搜索导航（对齐 OpenCode Rust 客户端的设置搜索）。模块内的
`SettingsSearchEntry` 静态索引收录 8 个分类入口与 31 个设置项，每项包含分类、标题、说明、同义
关键词和可选的稳定目标行 key（分类入口的 `target` 为 `None`）；`rank` 是纯函数，先把查询与字
段规范化为小写 ASCII 和原样 CJK，再按“标题完全匹配 6 > 标题前缀 5 > 标题包含全部关键词 4 >
关键词命中 3 > 说明命中 2”打分，不使用分类上下文做模糊扩散，避免搜索“编辑”时把同分类所有
设置项都拉进来；同分时分类入口优先，其余保持索引声明顺序。`grouped` 按结果首次出现的分类
分组，并保留扁平排名索引供键盘选择；`highlight_ranges` 复用 `find::find_ranges` 计算标题内
每个查询词的字节区间。`App.settings_find` 保存 `query: TextEdit`、`selected` 与
`reveal: Option<SettingsReveal>`；`reveal` 记录目标行 key、递增序列号与基于 `tx.clock()` 的
1.6 秒到期时间，`poll_settings_reveal` 在 `poll` 中按事务时钟清除过期高亮并用 `tx.wake_after`
把下一次唤醒安排在到期点，使无头虚拟时钟与真实运行时行为一致。设置打开/关闭以及 `Esc`
清空查询时都会重置搜索状态；`open_settings` 打开设置页时直接聚焦搜索框，`on_key_capture` 在
`settings_open` 时接管 `⌘F`（重新聚焦
`settings-search-input`，已有查询则全选）与 `Esc`（首次清空并保持焦点，再次关闭设置），
`handle_settings_search_key` 通过 TextInput 的 `on_key_preview` 处理 `↑` / `↓` 循环与 `Enter`
激活。侧栏在查询非空时用分组结果替换分类列表，选中结果行点击或回车调用
`activate_settings_search_result`：分类入口执行 `scroll_to_y("settings-scroll", 0.0)`，普通设置项
切换 `settings_category` 后调用 `tx.scroll_center_in("settings-scroll", target)` 并以递增序列号
驱动行高亮。为让滚动解析在切换分类的同一帧就能找到目标，`setting_row` 保留内层稳定 key
`settings-row-{id}` 作为滚动目标，把高亮底色与 `Sequence::new(SETTINGS_REVEAL_ENTRY)` 入场动效
放在按序列号重新挂载的外层包裹上；`settings_search` 的 13 个单测覆盖分类标签一致、精确/前缀
/关键词/说明/多词/大小写匹配、分类入口优先、无结果、上下文不扩散、分组索引一致、命中区间
、AI 权限与通知条目可检索性以及 id/target 唯一性，并用无头脚本验证了搜索、无匹配、↑/↓ 循环、滚动定位、回车/点击跳转、
高亮消退以及 `⌘F` 重选与 `Esc` 两级退出。

`conversation_flow` 模块为对话流提供两项跨会话偏好：`ToolDisplayMode`（`Detailed` / `Compact`）与
`BusySendBehavior`（`Queue` / `Immediate`）。两者都用 `#[serde(from = "String", into = "String")]`
做宽容解析，未知取值与旧版本缺失字段回退默认值（详细显示、排队发送），并随 `AgentSessions` 写入
`agent-sessions.json`；设置页“AI 对话”分区的 `segmented_control` 直接调用 `set_tool_display_mode` /
`set_busy_send_behavior` 立即持久化并给出状态提示。同一分区按“对话 / 审批权限 / 通知”分组：新对话默认权限
直接写入 `AgentSessions.permission_policy`，只影响之后创建的会话，现有会话继续使用各自的权限覆盖；
新建对话、自动化任务、会话包导入与远端会话导入都经 `AgentSessions::create_conversation` 从该默认值
快照出独立策略，后续修改默认值不会改写已有会话；分叉则继承父会话策略；
通知开关复用 `AgentNotificationCenter` 的 `notifications.json` 偏好并同步回通知中心。“恢复默认”同时重置
`EditorSettings`、两项对话流偏好、新对话默认权限以及 `AgentNotificationCenter::reset_prefs` 的五类通知偏好。
`compact_tool_chunks` 是纯函数：只有连续的 `completed` 工具且数量不少于 2 时才合并为一个
`CompactToolChunk::Group { start, count }`，运行中、失败、等待中以及孤立的已完成工具都返回
`Single { start }`。`tool_run_timeline` 在精简模式按分块生成对话内容：组摘要使用稳定键
`ai-tool-group-{绝对起始索引}`（切换按钮为 `ai-tool-group-{index}-toggle`），展开状态存入
`AiToolPresentation::group_overrides` 并在切换/恢复会话时随其它工具展开状态清空；展开后按原顺序渲染
组内逐条 `tool_card`，失败仍默认展开。如果当前会话搜索跳转命中组内任意条目，该组会被强制展开并在摘要
行外层播放 `SEARCH_JUMP_HIGHLIGHT_ENTRY` 高亮；`AiToolPresentation` 的单测覆盖组状态默认折叠、切换与清空。

`background_tasks` 模块把 `AgentItem::Tool { subtask: Some(AgentSubtask { background: true, .. }) }`
投影为纯展示行 `BackgroundTaskRow` 与计数 `BackgroundTaskSummary`。`background_task_rows` 只收集真正的
后台子任务，并把 `App::agent_task_views` 中的实时子会话状态叠加到父工具状态之上：取消请求优先，其次是
待处理权限/提问与 `attention`、`SessionBusy`、已取消、运行时错误，最后才回退到父工具状态。因此父 `task`
工具可能已经写成 `completed`，但异步子会话仍在运行、等待确认或已取消时，输入区胶囊、展开面板和右侧任务
检查器显示同一个准确状态。`BackgroundTaskSummary::status_text` 分开统计运行中、等待中、待处理、正在取消、
已完成、失败与已取消，`compact_status_text` 让收起胶囊优先显示“待处理 / 运行中”，完整计数留在展开标题；
只有存在活动任务或用户保持展开时才显示胶囊，历史中早已结束的后台任务不常驻输入区。
`App::cancel_background_task` 先给对应 `AgentTaskView` 写入幂等的 `cancel_pending`，再调用
`AgentRuntime::abort_session`；运行时的 `AgentCommand::AbortSession(session_id)` 直接向 deveco-code 发送
该子会话的中止请求，不切换当前顶层 `session_id`。成功返回后的 `SessionIdle` 在 `AgentTaskView::apply_idle`
中把待取消项转为 `cancelled`，`SessionError` 则清除待取消标记并记录失败，重复点击不会重复发送。UI 位于
`composer_region` 的 `revert_dock` 之后、输入卡片之前：收起时是圆角胶囊（`ai-background-tasks-toggle`），
展开后是最大 210pt 滚动列表，每行有“查看”（`open_agent_task`）与仅活动项可见的“取消”。
`clear_agent_task_selection` 只清理当前选中索引，切换会话、导入/恢复历史或创建新顶层会话不会删除子会话视图；
只有运行时重建、停止等全量生命周期重置才调用 `clear_agent_task_view` 释放。调试构建的
`DEVECO_RUNE_DEBUG_AGENT_INTERACTION=background|background-open` 可在离线快照中生成运行中、待确认和已取消
三种真实结构；正式构建只由 deveco-code 事件驱动，不创建伪造任务。

`agent_sessions` 模块把每个工作区的会话历史原子写入用户配置目录的 `agent-sessions.json`，
最多保留 60 个会话，每个会话最多 200 条记录，加载时清除流式状态。会话切换会同时恢复本地消息与远端
`session` 标识；尚未与本地记录关联的服务端会话按工作区单独显示，显式导入并回放后才写入本地。新对话
只创建新的本地上下文。模型选择与偏好同样写入该文件。持久化路径可通过
`DEVECO_RUNE_AGENT_SESSIONS_PATH` 覆盖，便于隔离 UI 测试。AI 对话中的请求失败以可操作错误卡片
渲染：鉴权错误会固化出错时的模型名，并提供“配置凭证”入口直接打开对应 Provider 的凭证弹层
（支持 API Key 与 OAuth），同时仍可在当前不是官方模型时提供一键切换入口。
`last_agent_request` 保存发送时已投影上下文和附件的完整请求文本，错误卡片和工具栏可重试该请求；
助手回复完成后提供复制到剪贴板的操作。

`agent_session_tabs::SessionTabState` 在 `AgentSessions` 中持久化当前打开的会话标签、活动标签与
唯一预览标签，最多保留 12 项。`open` 用预览模式原位替换旧预览、使用永久模式固定并从展示序列中移除
旧预览；`close` 在关闭活动标签时优先选择左侧邻居，`reorder` 校验源索引后重排，加载时的 `normalize`
丢弃已删除会话、重复项与超出容量的非活动标签。`App::select_conversation_with_tab_mode` 把标签状态与
既有跨工作区恢复合并：普通侧栏/搜索选择走预览模式，标签点击按 `select_existing` 保留其固定或预览
属性，新建对话、创建分支和显式“在新标签页中打开”使用永久模式；工作区切换器正常切换工作区时把恢复
的会话作为预览加入，而切换工作区以打开某个已有标签时使用不自动记录标签的内部路径。关闭最后的活动
标签不删除会话，只清空活动视图与当前工作区恢复指针；删除会话同时关闭其标签，并优先选择同工作区的
标签邻居。标签栏复用 `rune_kit::shell::TabStrip`，使用独立的 `TabDragState` 处理拖动排序，提供中键
与关闭按钮、双击固定、溢出滚动及生成/等待/未读状态点；右键菜单继续覆盖重命名、固定、关闭、
关闭其他/右侧标签页与删除会话，AI 模式的 `Ctrl+R` 直接打开当前标签的重命名对话框。
`AgentSessionTabHover` 只在指针进入标签时安排 750ms 唤醒，到期且标签仍有效才显示 296px 预览卡片；
离开标签立即清空悬停并在 500ms 窗口内记住隐藏时间，在此期间进入相邻标签会直接显示预览，否则重新计时。
预览位置锚定 `t-{session_id}` 并在 `ai-conversation` 内约束边距，`poll_agent_session_tab_preview`
通过 `Tx::wake_at` 驱动计时且不依赖持续帧刷新；`on_key_capture` 在 AI 模式且编辑器未聚焦时接管
`⌘W` 与 `⇧⌘[` / `⇧⌘]`。跨工作区激活或关闭标签沿用脏缓冲保护，避免视图切换覆盖未保存编辑。

会话删除参考 OpenCode Rust 客户端的 `session-menu/src/delete.rs` 做成 8 秒可撤销。
`App::delete_agent_conversation` 确认后不会立即通知服务端，而是把会话本体、原标签槽位
（`SessionTabRestore`）、是否曾为活动会话、当时的工作区模式、对应的未送达消息、通知与变更审阅快照
放入 `agent_delete_undo::PendingAgentDelete`，再从界面和 `agent-sessions.json` 中移除，并广播带倒计时
与“撤销删除”按钮的 `ai-agent-delete-undo` Toast。`App::undo_pending_agent_delete` 按原 ID、原排序、
原标签索引与预览角色恢复上述状态，还原删除前的工作区模式与焦点，且不发送任何删除请求。
`App::finalize_pending_agent_delete` 在 8 秒到期（`poll` 通过 `tx.wake_after` 定时唤醒）、用户关闭 Toast、
再次删除其他会话或 `App::shutdown` 时结算，只有此时才发送 `AgentCommand::DeleteSession`；退出路径按
命令通道 FIFO 顺序先处理 `DeleteSession` 再处理 `Shutdown`，`AgentRuntime::shutdown` 会等待工作线程
结束，保证 HTTP `DELETE` 在进程退出前发出。`PendingAgentDelete` 同时保存 `Instant` 截止时间（到期判定
与 `wake_after`）和系统时钟截止时间（驱动 Toast 倒计时）；`send_outbox`、`agent_notifications` 与
`agent_changes` 分别提供 `take_conversation` / `take_agent_change_reviews_for` 与 `restore_removed` /
`restore_agent_change_reviews`，在待删除期间暂存并按原索引与 ID 恢复附属状态。

每个 `AgentConversation` 还持久化三个向后兼容的会话偏好字段：`unread`、`muted` 与可选的
`manual_order`。`AgentSessions::conversations_for` 先按置顶状态排序（置顶在前），再按工作区内显式排序
（未手动排序的会话在前并按 `updated_at`/`created_at` 倒序），最后按更新时间兜底；`set_pinned` 在置顶
状态切换时清除旧的显式排序。`move_conversation` / `can_move` 只对同一工作区、相同置顶与归档状态的会话
分组生效：把目标与相邻项交换后为该分组全部会话写入从 0 开始的 `manual_order`，从而在重启后保持顺序。
`mark_notified(id, viewing)` 在正在查看、已静音或已未读时返回 `false`，否则把会话标为未读；桌面层在
`record_agent_notification` 中把静音或正在查看的通知直接记为已读并跳过桌面通知，其他非查看通知调用
`mark_notified` 后持久化。打开会话（`select_conversation` / 工作区恢复）同时清除会话 `unread` 与通知
未读；静音会立即清除当前未读并保留后续通知条目为已读。侧栏由 `workspace_session_groups_in` 把每个
工作区的活动会话拆成 `pinned` 与普通 `sessions`，置顶分组带独立小标题渲染；会话右键菜单与当前对话
标题栏操作条都提供标为已读/未读和静音/取消静音，右键还提供置顶/取消置顶与同组上移/下移。
侧栏 `workspace_group_header` 的标题行点击调用 `expand_workspace_group`，只在分组已收起时展开会话列表，
不会收起已展开的分组，也不会切换当前工作区；左侧展开箭头单独调用 `toggle_workspace_collapsed` 负责
展开/收起。需要真正切换工作区时仍由输入区工作区浮层或分组内的新建对话入口显式触发。

会话包迁移由 `AgentSessions::export_pack` / `import_pack` 负责，格式标识为
`deveco-rune-agent-sessions`、版本为 1，读写上限均为 32 MiB。导出时先通过 `AgentConversationTransfer`
建立白名单投影：只保留标题、模式、时间、归档/置顶/未读/静音偏好、`items`、`todos` 与 `usage`，
刻意排除 `workspace_root`、本地与远端会话 ID、草稿、回退边界、分支和显式排序，并通过
`portable_agent_item` 清除消息项中的用户消息 ID、压缩 ID 与子 Agent 会话 ID、结束流式状态，避免把本机
身份或未发送内容带进迁移文件。导入时按条目检查内容，空会话与超过当前 60 条容量余量的条目计入 `skipped`；每条有效
会话重新生成 ID，绑定到当前工作区，清除流式状态并设为当前导入时间，目标工作区重名时在 36 字符标题上限
内追加递增中文序号。导入不会覆盖既有记录、不会恢复远端关联，完成后由 `App` 原子持久化并回到 AI 视图；
侧栏工作区标题行的导入/导出按钮和命令面板入口共用同一对文件对话框流程。

AI 输入区的工作区胶囊打开 `ai-workspace-popover`：`workspace_choices` 按当前工作区、最近项目、历史会话
工作区去重，渲染名称、规范路径与会话数。`ai_workspace_switcher_search` 按名称和路径做不区分大小写的包含
筛选；搜索框的 `↓` / `Enter` 选择首个匹配项，`Enter` 直接调用 `switch_workspace_in_ai`，有未保存文件时
沿用原有阻止切换提示。根列与 `ai-workspace-popover-list` 设置 `.shrink().min_h(0.0)`，列表上限 360pt，
带 12pt 滚动渐隐与 8pt 滚动边距；标题、搜索框和“新建 Git 工作树 / 打开文件夹”动作区保持固定，不复用
`anchored_fit` 的整卡压缩，项目很多时只在列表内部滚动而不会越过卡片底边。列表项与“打开文件夹…”通过
`on_key_preview` 在搜索框、结果项和打开文件夹入口间移动焦点；焦点进入列表项时同步调用
`scroll_into_view_in("ai-workspace-popover-list", ...)`，键盘下移或从底部动作返回末项都会把当前行滚入视野。
关闭、切换或 Esc 都由
`close_ai_workspace_switcher` 清除筛选，再次打开不会带入旧查询。

同类的 `ai-session-group-popover`、`ai-branch-popover`、`ai-model-variant-popover` 与
`ai-sidebar-view-popover` 也采用固定头尾加可滚动主体：分组、分支与推理档位列表设置
`.shrink().min_h(0.0)`、上限分别为 328 / 336 / 330pt，并附加滚动渐隐和边距；侧栏视图把排序、筛选提示与
状态 chips 放入 `ai-sidebar-view-scroll`（上限 420pt），标题与底部“共 N 个本地会话 / 清除筛选”保持固定。
滚动容器自身的 `scroll_margin` 只在键盘 `scroll_into_view` 时留出边距，不改变滚动内容总高度；
因此提示词历史、命令搜索、斜杠命令、`@` 引用、模型/模式/分叉选择结果、分支/分组/档位/权限列表、
侧栏视图正文、工作区列表、provider auth 正文与回退、排队、未送达、行评论、变更文件等列表
都在滚动内容尾部保留 8–12pt padding，使滚到底时末项完整停在渐隐区上方而不是贴着底边被淡出。
同一套 10–12pt 滚动渐隐与边距也覆盖 AI 会话列表、后台任务、任务计划 dock、对话引用、检查器页签页、
检查器上下文/计划/任务/浏览器正文、工具输出、思考过程、压缩摘要、摘要侧栏、设置页和所有整页功能页，
在长内容滚动时提供一致的上下边缘过渡。

`ai_queue::AiPromptQueue` 维护当前运行期的提示词队列，只保存活动会话的已归一化请求快照：显示文本、
含 skill/agent mention 与图片 file part 的 `AgentPrompt`、上下文标签和所属会话 ID，并累计文本、mention
与附件负载。`enqueue` 强制最多 8 条与 32 MB 总负载，超限时返回原因且不修改原队列；`pop_next` 只取出
当前会话的队首并丢弃其它会话的陈旧项，`remove`/`clear` 供面板单条移除与清空。`send_prompt` 在空闲时
沿用原有直发路径，在 `AgentPhase::Busy` 或 `agent_command_pending` 期间则把完整快照入队并清空输入框、
输入历史浏览、选择器与上下文胶囊，随后 `sync_active_conversation` 持久化已清空的草稿；已知斜杠命令在
忙碌期间不入队，保留草稿并提示等待本轮结束。`SessionIdle` 处理完成以及 `finish_agent_command_turn` 后
调用 `dispatch_next_queued_prompt`，仅当 phase 为 Ready、无待确认命令、无待处理回退且队列对应当前会话时
取出队首，重新分配 `messageID` 并执行与直发相同的回退裁剪、变更审阅收尾、基线捕获、用户消息追加、
标题更新与 `last_agent_request` 记录。`SessionError` 与断线不触发自动续发，队列保留并由输入区
`ai-prompt-queue` 面板显示“继续发送”（`resume_agent_prompt_queue`）、“清空”及 `ai-queue-remove-*`；
`abort_agent` 清空队列，会话切换/清空/删除、工作区切换与 `Stopped` 丢弃队列并写入输出日志，队列不进入
`agent-sessions.json`。队列项支持 `move_by` 上下调整顺序、`take`/`restore` 单条移除与恢复：
`ai-prompt-queue` 每行前的拖拽手柄在按下时记录原始位置，拖动时按 `dy / 28px`（行高 26 + 间距 2）
四舍五入计算目标槽位并调用 `move_by`，取消拖拽会回到原始位置；手柄也支持 `↑` / `↓` 键盘移动，
铅笔按钮在输入区为空时把消息正文取回输入框继续编辑（上下文与图片需重新添加）。`remove_queued_prompt`
通过 `take` 取出被移除项与原索引并写入统一的 `ComposerUndo`。

`App::composer_undo: Option<ComposerUndo>` 只保存最近一次可在输入区上方撤销条中恢复的移除操作，
`ComposerUndoItem` 区分 `QueuedPrompt`、`ContextAttachment` 与 `LineComment`，并记录所属会话 ID、
原索引与基于 `Instant` 的 10 秒过期时间；`composer_undo_row` 渲染 `已移除…` 标题、撤销按钮与关闭按钮，
同时供“排队中”面板与独立撤销提示复用。`undo_removed_composer_item` 先校验会话仍活动，再调用对应的
`restore`：队列调用 `AiPromptQueue::restore` 恢复原槽位并保留 `Box<(String, QueuedAgentPrompt)>` 错误；
上下文调用 `AiContextList::restore`，等价附件已存在时视为成功，超过 8 项上限时失败；代码批注调用
`AiLineComments::restore`，若批注 ID 已被新批注复用则重新分配 ID，超过 8 条上限时失败。恢复失败会把该项
和原过期时间放回撤销条并显示原因；成功则持久化会话草稿。`apply_agent_draft`、`clear_agent_composer_after_send`、
清空上下文的斜杠命令发送、`reset_active_agent_conversation` 与清空会话会清除全部撤销项；队列重排、取回编辑、清空或切换会话的队列
丢弃只调用 `clear_queued_prompt_undo`，因此仅使排队消息撤销失效而不影响上下文或代码批注撤销。
`poll` 在到达 `expires_at` 时清除项并用 `wake_after` 驱动精确过期。`ai_queue`、`ai_context` 与
`ai_comments` 的纯状态单测覆盖原索引恢复、等价项与容量上限、重复批注 ID 修复及失败时保留数据。

检查器「发送上下文」的非空标题行右侧提供无描边的「清空」按钮（`ai-ctx-clear`），调用
`App::clear_ai_context_with_undo`：`AiContextList::take_all` 按原索引取出全部附件，写入
`ComposerUndoItem::ClearedContext(Vec<(usize, AiContextAttachment)>)` 与统一的 10 秒过期时间，
`sync_active_conversation(true)` 同步清空会话草稿和输入区附件胶囊。撤销时 `restore_cleared_context_items`
逐条调用 `AiContextList::restore` 还原原索引与顺序，返回 `(成功数, 失败项, 失败原因)`；容量超限时
只把失败项和原过期时间放回撤销条，成功项保留在上下文中，提示条继续显示失败原因。输入区 `+` 菜单的
「添加上下文」分区在 `ai_context` 非空时追加 `ai-context-clear-all`「清空上下文」菜单项，复用同一动作并
在点击后关闭菜单、把焦点交回 `ai-prompt`；上下文为空时不渲染该项。

当 `agent_sessions.busy_send` 为 `BusySendBehavior::Immediate` 且当前确实由运行中的提示词占用
（`AgentPhase::Busy`、无待确认斜杠命令、无手动压缩）时，`send_prompt` 改走立即发送：先通过
`clear_agent_composer_after_send` 清空输入区、上下文与弹层并记录历史，中断活动自动化，调用
`agent.abort()`，再把完整请求快照（会话 ID、显示文本、`AgentPrompt` 与上下文标签）放入
`App::agent_interrupt_send: Option<PendingInterruptSend>`，此时不把新消息写入对话或修改 `agent_phase`。
服务端确认旧任务结束后 `SessionIdle` 处理会优先调用 `dispatch_interrupted_agent_prompt`：仅当 phase 回到
Ready、无命令/回退在途且活动会话匹配时用 `send_agent_prompt_now` 发送并更新提示；若 `SessionError`
提前把 phase 置为 Ready 也会尝试续发。等待确认期间再次发送不会覆盖 `agent_interrupt_send`，而是照常进入
`AiPromptQueue`。`abort_agent`、切换/清空/删除会话以及 `Stopped` 都经 `discard_agent_prompt_queue` 一并
取消待发送项并写入输出日志；会话已切换时不发送陈旧请求。排队发送保持默认行为，既有队列与恢复逻辑不变。
忙碌时输入区底栏的排队按钮根据偏好显示“排队发送”或“中止并立即发送”，并给出对应提示。

`agent_notifications::AgentNotificationCenter` 是通知中心的纯状态层：通知按 `Completed`、`Failed`、
`Permission`、`Question` 四类保存，请求类通知带 `request_id`、`resolved`，`record` 按
`kind + request_id` 去重并刷新文案，`mark_read`/`mark_all_read`/`mark_conversation_read`/`remove`/`clear`/
`resolve_request` 与 `retain_conversations` 返回实际变更的 id 供系统通知同步移除；正文由
`summarize_notification_text` 折叠空白并在 140 字符处按 UTF-8 字符边界截断，最多保留 60 条，最新在前。
`AgentNotificationPrefs` 保存四类开关与 `desktop` 总开关，随通知一起原子写入用户配置目录的
`notifications.json`（版本字段 `version`，未来版本或损坏文件按默认值回退，可用
`DEVECO_RUNE_NOTIFICATIONS_PATH` 覆盖；Unix 下文件权限 `0600`）。`App::record_agent_notification`
在写入前补齐会话标题、工作区与时间戳，若当前处于 AI 模式、窗口聚焦且正在查看该会话则直接标记已读；
系统桌面通知只在 `prefs().desktop` 开启且窗口失焦时通过 `rune-notify` 投递，`setup` 中调用
`rune_notify::prepare()` 并注册 `rune_notify::on_click`：点击回调只把 `conversation` 放入
`notification_clicks` 队列并唤醒 UI，`poll` 在 UI 线程消费并调用 `open_agent_notification` 切到对应会话、
标记已读并在授权/提问仍待处理时设置 `pending_agent_focus`。`apply_agent_update`/`apply_agent_child_update`
在 `SessionIdle`（仅当此前为 Busy 且最后一项不是错误）、`SessionError`、`AgentUpdate::Error`、
非自动批准的 `PermissionAsked` 与 `QuestionAsked` 处记录通知，在 `RequestResolved` 处解析请求类通知；
`delete_agent_conversation` 与启动加载分别清理对应通知。UI 层在 AI 侧栏标题栏的“更多”浮层渲染
`ai-notifications-bell` 与未读徽标（对应会话行也显示未读圆点），点击后由 `AppPage::Notifications` 路由到
整页 `page-notifications`（`notifications_page` 以 `pages::page_frame` 提供返回栏与滚动内容区，左侧
提醒列表、右侧提醒设置，两栏使用 `pages::responsive_columns`，窗口变窄时按 `flex-basis` 自动换行并
由左右并排切换为上下堆叠）；`on_key_capture` 在焦点不在 `page-notifications` 内时处理
`↑` / `↓` / `Enter`，焦点位于页面控件时把按键留给内部按钮，`Esc` 始终可关闭并回到输入框。

`workspace_activity` 模块在纯状态层聚合跨工作区活动：`snapshot(&App)` 读取会话、通知、活动会话与提示词
队列，把未解决且未归档的授权/提问通知列为 `Attention`（同一会话只保留待处理项，不重复计入运行中），
把当前忙碌运行（含命令、压缩、回退与自动化状态）列为 `Working` 并携带排队数量，随后补充 `Unread`
（排除静音、归档、已在待处理或运行中列出的会话）以及最多 5 条 `Recent`。每个工作区维护
`attention`/`working`/`unread`/`queued`/`sessions`/`last_activity_at` 汇总，缺失会话的孤儿通知被忽略。
标题栏的 `workspace-activity-button` 显示总体优先级徽标，点击后由 `AppPage::Activity` 路由到整页
`page-activity`（`workspace_activity_page` 复用 `activity_section_header` 与 `workspace_activity_row`），
`on_key_capture` 在页面打开时先交给 `handle_workspace_activity_key`
处理导航、`Enter` 与 `Esc`；`open_workspace_activity_item` 复用 `select_conversation` 的跨工作区切换与
脏缓冲保护，并对仍存在的待处理请求设置 `pending_agent_focus`。桌面工作区切换器与 AI 工作区浮层用同一
`snapshot` 为每行补充紧凑徽标；切换工作区、会话、模式或打开其他弹层时关闭活动面板。

`workspace_memory::WorkspaceMemoryStore` 存储参考 WorkBuddy/Qoder 的本地工作区长期记忆：每条
`WorkspaceMemory` 记录 `id`、`workspace_root`、`title`、`content`、`enabled`、`created_at` 与
`updated_at`，按工作区根路径隔离；`normalized` 在加载时丢弃空工作区或空正文、把标题折叠空白并按
UTF-8 字符边界截断（标题 80、正文 2000 字符）、修复重复或零 id、按更新时间和 id 倒序排序，并把每个
工作区限制在 50 条。`add`/`update` 校验工作区、非空正文与字符上限，`set_enabled`、`remove`、
`clear_workspace` 返回实际变更结果；`prompt_block` 只收集当前工作区启用的条目，按最近更新顺序渲染为
`<workspace_memory hint="…">` 块，标题属性与正文分别做 XML 转义，累计正文超过 8000 字符时停止追加，
没有启用项时返回 `None`。存储以包含 `version`、`next_id`、`items` 的 JSON 原子写入用户配置目录的
`workspace-memory.json`（Unix 权限 `0600`，`DEVECO_RUNE_MEMORY_PATH` 可覆盖路径；损坏或未来版本文件
回退为空存储）。`App::send_prompt` 在完成上下文与技能拼装后调用 `workspace_memory_prompt_block`，把
块追加到 `AgentPrompt.text` 并把“工作区记忆 ×N”推入气泡上下文标签，因此直接发送与队列入队共享同一
快照路径；没有启用记忆时不产生任何附加内容。UI 在 AI 侧栏标题栏的“更多”浮层渲染 `ai-memory-button`（带启用数量
徽标），输入区 `+` 菜单的“工作区记忆”条目也打开同一功能页；输入区底栏与上方都不再渲染常驻记忆胶囊。
两者都通过 `AppPage::Memory` 打开整页 `page-memory`（`memory_page`）：
两栏由 `pages::responsive_columns(420, 340)` 承载，宽屏并排、窄屏自动保持为上下两张满宽卡片。左侧列表显示每条记忆的标题、正文摘要、启用 `Switch`、编辑与删除按钮，并提供清空当前工作区；右侧为
标题 `TextInput` 与多行 `TextArea` 表单（`return_inserts_newline(true)`，`⌘Enter` 提交）。
检查器“上下文”页的 `ai-ctx-memory` 摘要区块复用同一存储。`switch_workspace`、`Esc`、返回按钮与
其它功能页打开时都会调用 `close_ai_memory_popover_state` 清理编辑器草稿。

`project_rules::ProjectRulesState` 与 `ProjectRulesStore` 实现参考 OpenCode、WorkBuddy、Qoder 的
`AGENTS.md` 项目上下文。初始化、切换工作区、保存根目录 `AGENTS.md`、打开规则面板、发送普通消息和
自动化任务派发前都会调用 `refresh_project_rules`；发现顺序固定为全局配置目录规则在前、当前工作区根目录
规则在后，只读取这两个来源并按 canonical path 去重。`read_rule_file` 只接受普通文件，以 64 KiB 字节和
16000 UTF-8 字符双重上限读取并标记截断；`render_prompt_block` 为每份规则写入转义后的 `source`、
`scope` 与 `truncated` 属性，替换正文中的结束标签，并把总块限制在 24000 字符内，避免来源属性破坏边界。
`App::send_prompt`、中断后立即发送/队列入队共用同一 `AgentPrompt` 快照，自动化派发也调用
`project_rules_prompt_block`，把块追加到正文并把“项目规则 ×N”写入上下文标签。`ProjectRulesStore`
以版本 1 原子写入用户配置目录下的 `project-rules.json`（Unix 权限 `0600`，
`DEVECO_RUNE_PROJECT_RULES_PATH` 可覆盖；损坏或未知版本回退为启用），全局规则文件可用
`DEVECO_RUNE_GLOBAL_AGENTS_PATH` 覆盖。UI 不在 AI 侧栏标题栏占用固定按钮位（“更多”浮层也不列项目规则），
也不在输入区上方或底栏渲染常驻规则胶囊；输入区 `+` 菜单“工作区与计划”分区的“项目规则”条目（显示当前份数）
与 `/rules` 命令通过 `AppPage::ProjectRules` 打开整页 `page-project-rules`（`project_rules_page`），包含
自动加载开关、重新扫描、错误提示、来源摘要和工作区规则的“打开”动作。检查器“上下文”页的
`ai-ctx-project-rules` 复用同一状态。`Esc`、返回按钮、切换工作区、打开其他功能页、返回编辑器和退出 AI 模式都会关闭该页面；
发送前是否实际注入只取决于持久化开关与当前文件，停用后不会产生任何规则块。

`local_skills::LocalSkillStore` 是参考 WorkBuddy/Qoder 的本地技能状态层。每条 `LocalSkill` 保存
`id`、`workspace_root`、`name`、`description`、`instructions`、`enabled`、`created_at` 与
`updated_at`，按工作区根路径隔离；`normalized` 在加载时规范化工作区、丢弃非法名称或空说明、按
UTF-8 字符边界截断说明（12000 字符）与简介（160 字符）、跳过同工作区不区分大小写的重名项、修复零或
重复 id，并限制单工作区 30 个、全局 120 个。`add`/`update` 校验名称（40 字符内，仅字母、数字、汉字、
`-`、`_`）、非空说明与字符上限，`set_enabled`/`set_enabled_many`/`remove`/`clear_workspace`
返回实际变更结果；`matches_query` 把输入按空白拆词并转小写，要求每个词至少命中名称、简介或完整说明之一，
供弹层即时搜索使用；
`agent_skills_for` 把当前工作区启用的条目转换为 `AgentSkill`，`location` 使用
`local-skill://<id>`，`content` 为完整技能说明。存储以 `version`、`next_id`、`items` 原子写入用户配置
目录的 `local-skills.json`（Unix 权限 `0600`，`DEVECO_RUNE_SKILLS_PATH` 可覆盖；损坏或未来版本文件
回退为空存储）。`export_pack` 只收集当前工作区条目，输出带固定 `format` 与版本号的 JSON 技能包，仅
序列化名称、简介、说明和启用状态，不包含工作区路径、时间戳或内部 ID，并在序列化后再次检查 8 MiB
上限。`import_pack` 校验包格式、版本、条目数与 8 MiB 上限，逐项复用同一字段校验；导入不是覆盖操作，
现有名称集合与本次已导入名称共同参与不区分大小写去重，冲突时按 40 字符上限截断基名并追加递增数字
后缀，成功导入的启用状态原样保留，非法字段、重复名称或容量不足的条目计入跳过数并返回
`LocalSkillImportSummary { added, renamed, skipped }`；`read_local_skill_pack` 在读取任意用户选择的
文件前检查普通文件与字节上限，避免把超大文件整体载入内存。`App::effective_agent_skills` 把当前工作区的本地启用技能排在前方，再合并服务端
`GET /skill` 目录并跳过不区分大小写的同名项；`sync_ai_mentions`、`ai_mention_candidates`、
`resolve_prompt_mentions` 与检查器 Agent 资源区全部读取这份合并目录，因此本地技能与远端技能共享同一
`@` 搜索、排序、编译和 `<mentioned_skills>` 注入路径。UI 在 AI 侧栏标题栏的“更多”浮层渲染 `ai-skills-button`
（带启用数量徽标），点击后通过 `AppPage::Skills` 打开整页 `page-skills`（`skills_page`）：
左侧列表与右侧表单使用 `pages::responsive_columns(420, 340)`，窗口不足时由双栏切换为上下堆叠；筛选行
右侧计数位于独立可收缩容器并截断，不再覆盖右栏。`ai-skill-search-input` 负责多关键词筛选，`ai-skill-filter-all/enabled/disabled` 切换状态范围，搜索词或
状态变化会清空选择以避免批量操作命中不可见条目；`ai-skills-import` 与 `ai-skills-export` 调用 Rune
原生文件对话框，导入成功后回到搜索框并把新技能纳入同一当前工作区列表。列表工具栏显示筛选计数、清空
入口和全选当前结果的三态 `Checkbox`，批量“启用 / 停用”按钮把已选 ID 交给 `set_enabled_many` 并立即
持久化；搜索无结果时保留筛选栏并显示独立空态。表单包含名称与简介 `TextInput`、说明 `TextArea`
（`return_inserts_newline(true)`，`⌘Enter` 提交），下方列表显示选择框、`@名称`、本地/停用徽标、简介
与说明摘要、启用 `Switch`、编辑和删除按钮，并提供清空当前工作区。
`close_ai_prompt_reference_popovers`、`Esc`、返回按钮、切换工作区以及其它功能页打开时都会清理技能
搜索状态、批量选择与编辑草稿；`modal_blocks_file_drop` 在任意功能页打开时拒绝文件拖放。

`mcp_servers` 模块把参考 OpenCode 与 WorkBuddy/Qoder 的 MCP 管理接到外部 `deveco-code` 服务，而不是
在客户端保存第二份 MCP 配置。`deveco_agent::AgentMcpStatus` 规范化连接状态，`AgentMcpServer` 保存服务名与状态，
`AgentMcpTransport` 只生成 `deveco.json` 所需的本地 `command` / `environment` 或远程 `url` / `headers` JSON。
`DevEcoClient::list_mcp_servers` 调用 `GET /mcp` 并解析 `{name: {status, error?}}` 映射为按名称排序的列表，
错误文本折叠空白并限制长度；`set_mcp_connected`、`authenticate_mcp_server` 与 `add_mcp_server` 分别调用
`POST /mcp/{name}/connect`、`/disconnect`、`/auth/authenticate` 与 `POST /mcp`，连接、断开与认证在请求后
重新读取状态，添加响应若不是 MCP 状态映射也会回退到 `GET /mcp`。运行时命令 `RefreshMcp`、
`SetMcpConnected`、`AuthenticateMcp` 与 `AddMcpServer` 在后台线程执行，分别回传 `McpLoaded`、
`McpLoadFailed`、`McpActionSettled { name, action, result }`；`events::parse_event_value` 把
`mcp.tools.changed` 投影为 `McpChanged`，桌面层收到后调用 `refresh_mcp` 以同步其他入口或后台进程造成的变化。

`McpState` 保存服务列表、首次加载标记、错误、逐服务 pending 状态、最近一次动作错误与筛选条件；
`apply_loaded` 清除已消失服务的 pending 与过期动作错误，加载失败保留上次成功列表以便重试。
筛选项为“全部 / 已连接 / 已停用 / 需处理”，搜索按空白拆词并忽略大小写匹配名称、中文状态与错误文本。
添加表单的验证均为纯函数：`validate_mcp_name` 限制 60 个 ASCII 字母、数字、`-`、`_`、`.` 并做不区分大小写
去重；`parse_mcp_command` 处理单/双引号、反斜杠转义与空参数并拒绝未闭合引号；`parse_mcp_key_values`
逐行解析 `KEY=VALUE`、跳过空行与注释、支持去重的引号值与最多 32 项；`validate_mcp_url` 只接受带主机名的
`http://` 或 `https://` 地址。切换本地/远程传输方式会清空共享文本区域，避免环境变量被误作请求头提交。
UI 通过 `AppPage::Mcp` 打开整页 `page-mcp`（`mcp_servers::page`），稳定键包括 `ai-mcp-refresh`、
`ai-mcp-add`、`ai-mcp-add-form`、`ai-mcp-search-input`、`ai-mcp-filter-{all|connected|disabled|attention}`、
`ai-mcp-list` 与逐行 `ai-mcp-row-{index}` / `ai-mcp-toggle-{index}`；“更多”浮层入口为 `ai-mcp-button`。
页面可按连接状态颜色、加载/空/筛选无结果/错误横幅、逐行 pending 与失败提示展示，刷新、添加与动作回执
更新同一状态；停止服务、切换工作区、`Esc` 或返回按钮会关闭页面并清理草稿和临时筛选。

`automations::AutomationStore` 是参考 WorkBuddy 本地定时任务的状态层。每条 `Automation` 保存
`id`、`workspace_root`、`name`、`prompt`、`enabled`、`schedule`、`created_at`、`updated_at`、
`next_run_at`、`last_run_at`、`last_finished_at`、`last_status`、`last_error` 与 `run_count`；
`AutomationSchedule` 支持 `Interval { every_minutes }`、`Daily { hour, minute }` 与
`Weekly { weekday, hour, minute }`（`weekday` 以周一为 0）。间隔限制为 1 到 525600 分钟；每天/每周
由 `next_wall_clock_run` 在本机 Unix 平台通过 `localtime_r`/`mktime` 按本地时区与夏令时求下一次时间，
非 Unix 平台回退 UTC；`next_run_after` 始终返回严格晚于基准时间的 `u64` 秒级时间戳。`AutomationStore`
按工作区隔离，`add`/`update` 校验工作区、名称（80 字符）、提示词（6000 字符）、周期与单工作区 20 条、
总计 50 条上限，`set_enabled` 重新启用时按当前时间重算下一次触发，`due(now)` 只返回启用、未在运行且
`next_run_at <= now` 的任务。`AutomationRunStatus` 状态机为 `Never`/`Waiting`/`Running`/`Succeeded`/
`Failed`：`begin_run` 记录 `last_run_at`、递增 `run_count` 并切入 `Running`，计划触发会把
`next_run_at` 推进到当前时间之后（手动立即运行只在原计划已到期时推进），`mark_waiting` 同步等待原因，
`mark_succeeded` 与 `mark_failed` 只在活动状态上收口并把错误折叠空白后截断到 300 字符。存储以
`version`、`next_id`、`items` 的 JSON 原子写入用户配置目录的 `automations.json`（临时文件 `sync_all`
后重命名，Unix 权限 `0600`，`DEVECO_RUNE_AUTOMATIONS_PATH` 可覆盖），加载时丢弃空工作区/名称/提示词、
非法周期与超限条目，修复零或重复 id，补齐启用任务缺失的下一次时间，并把遗留 `Running` 恢复成带中断
说明的 `Failed`，损坏或未来版本文件回退为空存储。

会话压缩直接沿用内置服务的真实 compaction 流程，而不是在客户端伪造摘要。`deveco-agent` 的
`DevEcoClient::summarize_session` 向 `/session/{id}/summarize` 提交当前 `providerID`、`modelID` 与
`auto` 标记并在后台线程等待完成，`AgentCommand::CompactSession` 不阻塞事件循环。旧版服务通过
`session.updated.time.compacting` 表示开始、以 `summary: true` 的助手消息流输出摘要并以
`session.compacted` 表示成功；`EventFilter` 单独追踪这些 summary message，把文本与增量投影为
`CompactionUpdated` 而不混入普通助手消息，并在完成后关闭该消息的迟到事件，避免 HTTP 回执早于 SSE
消费时重复生成卡片。同时解析新版 `session.compaction.started/delta/ended/failed` 事件并在失败时
携带错误文本。

`App` 用 `AgentItem::Compaction { id, status, summary, error, manual, expanded }` 持久化压缩节点，
历史投影把 `info.summary == true` 的助手消息转换为 `AgentHistoryItem::Compaction`，且不把摘要请求
自身的高额 token 误写为当前上下文用量。手动 `/compact`（或 `/summarize`）创建
`AgentCompactionPending` 并以忙碌态阻塞新发送；摘要卡在运行中实时更新，完成后可展开 Markdown
摘要，失败后保留错误信息。`SessionError` 与 `Stopped` 会把运行态收口为失败，恢复本地会话时遗留的
`running` 节点也会规范成“压缩未完成”；普通 `SessionIdle` 只完成自动压缩节点，不提前结束仍在等待
HTTP 回执的手动压缩。压缩状态随 `agent-sessions.json` 保存，并进入 Markdown 导出与会话搜索。
客户端把 `agent_compaction_pending` 与运行中的 `AgentItem::Compaction` 统一收口到
`context_compaction_in_progress`：对话页顶部的运行胶囊、输入区占位、底栏状态和忙碌计时器共享这一判定，
顶栏显示「正在压缩上下文」并按需附带摘要预览与计时，摘要卡运行态保持浅蓝脉冲光点，点击顶栏状态可滚动
定位到该压缩节点；连接短暂离线时压缩状态优先于连接错误提示，避免把进行中的摘要误报为失败。

`App` 持有 `automations`、自动化编辑器草稿与 `active_automation: ActiveAutomationRun`；活动运行记录
`automation_id`、`conversation_id`、`message_id` 与 `accepted`。`poll_automations` 在存在启用任务时以
5 秒节拍唤醒，`dispatch_automation` 在当前无活动自动化、代理未忙碌、无回退/斜杠命令且无阻塞对话框时
触发：目标工作区不同会先检查未保存缓冲，再调用 `switch_workspace`；随后 `new_chat` 新建对话，使用
`begin_run` 持久化 `Running`，调用 `send_agent_prompt_now` 并取得分配后的 `messageID`，在用户消息末尾
追加不含用户输入的 `<automation_task>` 标记，同时附带已启用的 `<workspace_memory>` 块与“自动化 · 名称 ·
周期”上下文标签。条件不满足时自动运行调用 `mark_waiting` 并保持到期状态，空闲后重试；手动“立即运行”
则只提示原因、不改变计划。`PromptAccepted` 把 `accepted` 置真，`SessionIdle` 只在已接受的同一会话上
调用 `mark_succeeded`；`PromptSendFailed` 按 `messageID` 匹配失败，`SessionError`/`Error`/`Stopped` 与
手动中止、切换会话、切换工作区、清空或删除会话、删除任务都会调用 `fail_active_automation` 或
`interrupt_active_automation` 收口，避免旧会话的空闲事件误报成功。删除或清空正在运行的自动化会同步
`agent.abort()`。`send_agent_prompt_now` 现在返回新 `messageID`，供自动化关联、Outbox 与现有重试路径
共用。

UI 在 AI 侧栏标题栏的“更多”浮层渲染 `ai-automations-button`（带启用数量徽标），点击后通过 `AppPage::Automations`
打开整页 `page-automations`（`automations_page`）：左右两栏由公共 `pages::responsive_columns(420, 340)`
承载，宽屏并排，640px 等窄窗口按 `flex-basis` 自动换行，先显示满宽任务列表再显示满宽表单。左侧为当前工作区任务列表（无任务时展示空状态与
“每日构建巡检 / 每周代码审查 / 每小时进度同步 / 每日 AI 工程资讯 / 每日依赖与安全巡检 / 每周工作周报 / 每日待办梳理 / 每周依赖升级 / 每周回归概览”九个可一键填入表单的模板卡片；模板容器启用 `flex-wrap`，
每张卡片以 150pt 为 `flex-basis` 并允许增长，窄列中会自然分流到下一行而不是压成竖条），右侧为新建/编辑表单。
表单包含名称 `TextInput`、提示词 `TextArea`
（`return_inserts_newline(true)`，`⌘Enter` 提交）、按间隔/每天/每周三种调度方式、分钟输入、本地
`HH:MM` 输入与周一至周日选择胶囊；`automation_draft_schedule` 复用
`parse_interval_minutes`/`parse_clock_time` 校验并驱动保存按钮禁用与红色错误提示。列表行显示状态图标与
语义色、名称、调度周期徽标、提示词摘要、`automation_run_detail` 生成的等待/运行/完成/失败说明、启用
`Switch`、立即运行、编辑与删除按钮，底部说明提示客户端退出后不会执行；“更多”浮层按钮徽标与列表行复用同一
`AutomationStore`。`close_ai_prompt_reference_popovers`、`Esc`、返回按钮与切换工作区都会
清理自动化编辑草稿；`modal_blocks_file_drop` 在功能页打开时拒绝文件拖放，避免表单输入期间意外切换
工作区。

`send_outbox::SendOutbox` 是参考 OpenCode `features/inbox/src/send_failed` 的持久化发送状态层：
`SendOutboxEntry` 保存 `id`、`conversation_id`、`workspace_root`、`message_id`、`display_prompt`、请求
快照 `request`（`AgentPrompt` 及 mention/file part 增加了 `Deserialize`）、上下文标签 `context`、状态
`Pending`/`Failed`、`attempts`、`last_error` 与创建/更新时间。`record_pending` 在会话为空或请求为空时
返回 `None`，否则按 `conversation_id + message_id` 去重并写入 `Pending`；`mark_delivered_by_message_id`
与 `mark_failed_by_message_id` 只处理带对应 `message_id` 的 `Pending` 记录，`PromptAccepted`/
`PromptSendFailed` 未携带 ID 时分别回退到 `mark_latest_pending_delivered`/
`mark_latest_pending_failed`；晚到的 `PromptAccepted` 不会误删已经失败或重试中的其他记录。
`mark_retrying` 把失败项切回 `Pending`、`attempts + 1` 并清空错误，`sync_request` 同步请求快照；
`fail_all_pending` 在服务停止或切换工作区时把所有发送中记录转为失败。存储以 `version`、`next_id`、
`items` 的 JSON 原子写入（临时文件 `sync_all` 后重命名，Unix 权限 `0600`，`DEVECO_RUNE_OUTBOX_PATH`
可覆盖路径），加载时把遗留 `Pending` 改为“上次发送未收到服务确认（应用已退出或中断）”，丢弃空会话或
空请求、修复重复/零 id、按更新时间与 id 倒序排序，并限制为 12 条与 40 MiB 负载；错误摘要折叠空白并在
300 字符处按 UTF-8 字符边界截断，损坏或未来版本文件回退为空存储。

运行时在 `AgentUpdate` 中新增带 `message_id` 的 `PromptAccepted` 与 `PromptSendFailed`：
`SessionPreparation::prepare` 改为返回 `Result<String, String>`，`connect_with_error` 保留连接错误文案，
`SendPrompt` 分支在连接失败、创建会话失败或 `prompt_async` 失败时都会发出 `PromptSendFailed`；
`prompt_async` 失败仍先发 `SessionError` 以保留错误卡片与通知，再发 `PromptSendFailed` 供 Outbox 归档。
`App::send_agent_prompt_now` 在追加用户气泡并保存会话后调用 `begin_pending_send`，确认后
`mark_pending_send_delivered` 落盘删除记录；`retry_last_prompt` 发现最后一条用户消息有失败记录时改走
`retry_failed_outbox_entry_inner`，没有记录时回退为分配新 `messageID` 的重试，两条路径都会经过
`begin_pending_send`。重试统一复用原 `messageID` 以便服务端幂等接收，并重新执行回退尾段裁剪、变更审阅
收尾与基线捕获；取回编辑要求输入区为空，随后移除匹配的本地用户气泡及紧随其后的错误卡片，
`remove_agent_item_at` 同步重排 `agent_parts`、`selected_agent_task`、待处理的分叉/回退索引与
`ai_message_nav_active`，并清理 `ai_tools` 展开缓存。清空或删除会话时调用 `clear_conversation`，启动时用
有效会话 ID 集合调用 `retain_conversations` 清理孤立记录。

UI 在 `render_item` 渲染用户气泡时按 `message_id` 查找当前会话的失败记录：命中的气泡使用琥珀色描边并在
下方显示 `failed_send_footer`（“未送达 · 已尝试 N 次”、错误摘要、“重试 / 编辑 / 移除”按钮，等待确认、
忙碌或回退进行中时禁用重试），同时隐藏不再适用的“回退 / 分叉”操作；未命中任何用户气泡的遗留失败记录由
输入区上方的 `ai-failed-outbox` 面板呈现，可逐条操作或清空。`composer_phase_status` 在就绪或忙碌状态中
并入“未送达 N”计数。`send_outbox` 的纯状态单测覆盖发送/确认/失败关联、按 `message_id` 的乱序保护、
回退与批量失败、错误截断、条目与负载上限、重复 ID 替换、持久化往返与损坏数据修复。

每个 `AgentConversation` 还包含可向后兼容默认空值的 `AgentConversationDraft`，保存未发送提示词、
`AiLineComment` 与 `AiContextAttachment`：代码行批注保存规范化路径、行范围、捕获预览和用户正文；
文件与选区只存类型、相对路径和选区字节范围，不保存正文；图片只存绝对路径、文件名、MIME 与字节数，
不保存图片本身；终端附件则保存截断后的最近输出快照与截断标记，因此切换会话或重启后仍可直接发送。
批注与普通附件分别限制为 8 条和 8 项，正文分别限制 4000 与 50000 字符。上下文检查页显示附件时优先使用已打开缓冲；文件附件在未打开时通过
`Workspace::text_file_bytes` 只读磁盘元数据展示字节数，已关闭文件的选区才按需读取磁盘内容解析行列，
不再误报“当前缓冲区不可用”。`AiContextList::from_attachments`
与草稿归一化共用同一套校验：拒绝绝对路径和 `..`、折叠 `.`、清理终端标题并裁剪快照、去重、限制
8 项附件、合法选区范围、图片绝对路径/MIME/大小与终端快照大小，并把提示词限制为 50000 字符；空白提示词
归一化为空。只有
提示词、上下文非空或存在代码行批注的草稿会让尚未发送消息的会话通过
`has_retained_content` 保留下来。`App::sync_active_conversation` 在切换会话、新建对话、切换工作区、
关闭窗口和退出时把当前输入框、批注与上下文写入草稿；若此时尚无活动会话但存在草稿，会为当前工作区创建
一条本地会话承载它。`restore_agent_conversation`、启动加载与工作区切换再把草稿恢复为 `TextEdit`
内容、批注卡片和上下文胶囊。清空消息会同步清空草稿、批注与上下文；发送成功或本地校验通过后清除草稿，斜杠命令被
服务端拒绝时把提示词恢复到输入框并重新同步为草稿；会话分叉不复制父会话草稿，只把所选历史提问
作为新会话草稿。会话列表对活动会话读取实时输入状态、对其它会话读取持久化草稿来显示“草稿”标记。

会话管理在存储层提供纯状态操作，UI 只负责确认与焦点：`rename` 规范化并限制标题长度而不改写
`updated_at`，因此不会意外改变最近会话顺序；`clear_messages` 清空记录、草稿与远端标识、写入
`cleared_at` 并保留会话名称、活动项和排序位置，旧 `session` 标识在后台退出当前上下文后交给
`DeleteSession` 清理；首次发送新消息时归一化会清除 `cleared_at`，重新把该会话当作正常历史记录。
`set_archived` 只写入 `archived_at`（`0` 与 `None` 归一化为未归档，加载与保存都会过滤），归档不触碰
消息、计划、`updated_at` 或活动会话，也不触发重排与裁剪；归档/恢复由当前对话标题栏的会话操作条与
会话行右键菜单共用同一个入口，已归档分组支持展开/收起、搜索结果自动展开，并在列表行与按钮上显示
归档中/恢复中的脉冲状态。
`remove` 删除指定项并安全更新活动标识，桌面层在当前会话被删除后只从同一工作区选择下一项，
不会偷偷跨项目恢复会话。会话行右键与标题栏操作条共用同一个 `AgentSessionPrompt` 模态状态；
删除和清空在模态期间会阻断拖放与编辑器焦点，确认时先完成待审阅变更并中止流式请求，再切换
本地 UI 与远端 worker，避免旧会话的迟到事件写入新会话。

会话导出由纯渲染模块 `ai_transcript` 承担：`conversation_markdown` 接收标题、模式、工作区根、
导出时间（UTC）、`AgentItem` 列表与 `AgentTodo` 列表，输出带标题、工作区/模式/时间元信息、
`---` 分隔的消息段落、工具小节、子 Agent 委派详情、错误引用块与 `- [x]` 任务清单的 Markdown。
用户消息的上下文标签以行内代码列出；工具命令与输出使用围栏代码块，围栏长度取内容中最长反引号串
加一（至少三个），避免包含 Markdown 围栏的工具输出破坏文档结构；输出在渲染前复用
`sanitize_terminal_output` 去除 ANSI 控制序列，并在 24,000 字符处截断后追加说明。
`export_file_name` 把标题规范为最多 32 字符的小写 slug（保留字母数字、下划线与中日韩字符，其余折叠为
`-`），并拼接 UTC 的 `YYYYMMDD-HHMMSS`；`write_transcript` 先通过 `Workspace::create_directory`
逐级创建父目录（拒绝符号链接与 `..`），再用 `Workspace::write_text` 原子写入。
`App::copy_active_conversation_markdown` 只把结果交给 `tx.copy` 并提示条数；
`App::export_active_conversation_markdown` 写入 `.deveco/exports/` 后经
`open_agent_file_relative_path` 打开隐藏导出文件（工作区快照不扫描隐藏目录），置 `markdown_preview = true`
并调用 `enter_editor_mode` 直接展示实时预览；无工作区或无可导出内容时只更新提示，不创建文件。

会话搜索保持纯函数与 UI 分离：查询按空白拆为小写关键词，要求所有关键词在目标会话的字段集合中
分别命中，字段覆盖标题、未发送草稿提示词、上下文路径与终端附件标题、消息及上下文、工具调用、错误
与模型、任务计划；远端会话只索引标题与 ID。`conversation_search_match` 与
`remote_session_search_snippet` 返回命中字段标签、压缩到 72 字符内的摘要和按字节范围生成的
高亮区间，并给出 `AgentConversationSearchLocation`（`Title` / `Draft` / `Item(index)` /
`Plan(index)`），因此展示与定位共用同一次匹配结果。
界面直接由 `TextEdit` 派生过滤结果，无需额外索引或异步状态；匹配计数使用随结果键切换的
`Sequence` 入场，列表行使用透明度与垂直偏移 `Transition`，空结果和清除入口使用紧凑空态与
按压反馈。点击侧栏搜索框聚焦；键盘选择状态按“本地结果在前、服务端结果在后”的同一
结果序列保存，`↑`/`↓` 循环移动并调用工作区内的滚动定位，`Enter` 在尚无选择时默认打开首项，
`Esc` 在查询非空时清空、否则把焦点还给消息输入框；鼠标点击本地或服务端结果行复用同一套
打开与定位流程。`App::apply_agent_search_jump` 把会话、位置和递增序号记录到 `AgentSearchJump`：
消息与计划条目分别包在带 `search-{sequence}` 后缀的槽位中，标题栏包在
`ai-conversation-header-search-{sequence}` 中，并由 `SEARCH_JUMP_HIGHLIGHT_ENTRY` 播放
短时透明度与缩放入场；序号变化会强制重建槽位以重新触发动画。消息命中调用
`scroll_center_in("ai-messages", ...)`，草稿命中把焦点交还 `ai-prompt`，计划命中先切到“计划”标签
（窄窗口同时打开检查抽屉）再调用 `scroll_center_in("ai-plan-scroll", ...)`；计划页把滚动容器嵌套在
`ai-inspector-pane-plan` 外层之下，避免检查器为根节点改写键名后丢失 `ai-plan-scroll`；
输入区不再渲染计划面板，底栏也不显示计划胶囊；存在未完成任务时，`+` 菜单“工作区与计划”分区中的
“当前计划”条目（显示 `todo_counts` 与 `todo_current_text`）调用 `open_ai_inspector(AiInspectorTab::Plan)`
按需创建并打开计划页签，因此不会与检查器滚动容器重名。
选中行以蓝色边框、填充、左侧指示条和独立索引标签同时表达状态，移动选择通过
`Tx::animated` 保留颜色过渡、指示条入场和列表重排动画。切换工作区时清空查询与选择，
切换会话或离开 AI 模式时保留查询，方便返回后继续筛选。

会话内查找由 `app::ai_find` 独立实现：`AiFindState` 保存打开状态、`TextEdit` 查询、当前命中、
会话 ID 与 `RefCell<AiFindCache>`；缓存键由会话 ID、去除首尾空白后的查询、可见消息数
`active_visible_count` 和 `App::ai_transcript_revision` 组成，过期时调用纯函数 `collect_matches`
重算并复用同一份 `Rc<[AiFindMatch]>`。命中目标分为 `Item(index)` 与 `Todo(index)`，字段覆盖用户文本、
助手 Markdown、思考 Markdown、压缩摘要与错误、工具显示活动/原始命令/净化并截断后的输出、错误消息和
计划项；纯文本通过 `find_ranges` 生成 UTF-8 字节区间，Markdown 通过
`rune_kit::markdown::find(..., Case::Insensitive)` 将命中映射到实际渲染文本的可见范围。
`ai_transcript_revision` 在流式文本与思考增量和快照、工具更新、计划更新、历史加载、错误与压缩事件，
以及直接发送/斜杠命令、重试发件箱、回退截断、清空或切换会话、删除消息、恢复回退清理计划等所有
会话内容变更路径递增，确保查找缓存与时间线一致。
渲染侧由 `AiFindView` 一次性派生当前命中、Markdown 高亮和纯文本 `Span`：当前命中使用更强蓝色背景、
描边与 `ai-find-hit-{id}` 锚点，其余命中保留弱高亮；助手与思考 Markdown、压缩摘要使用
`Markdown::highlights`，用户气泡、工具活动与输出、命令、错误与计划项使用 `Text::spans`。
当前命中位于折叠的思考卡片、压缩摘要或工具详情中时，渲染分支会自动展开对应内容；位于计划项时
`reveal_ai_find_match` 打开检查器“计划”页签并调用 `scroll_center_in("ai-plan-scroll", ...)`，
其余命中调用 `scroll_center_in("ai-messages", ...)` 居中定位。对话视图未打开整页功能时，
`⌘F` 在当前会话存在时调用 `open_ai_find` 打开置顶的 Inline `FindBar`（首次聚焦输入框；已打开时聚焦并全选已有查询，
新对话没有时间线时则聚焦侧栏 `ai-session-search`），
`Enter` / `Shift+Enter` 与 `⌘G` / `⇧⌘G` 循环切换，`Esc` 优先关闭查找、清空查询并把焦点还给输入框。
切换会话时 `switch_conversation` 保持查找打开并把当前命中重置到新会话首项，关闭查找会清空查询，
再次打开从空查询开始；查找打开时离开 AI 模式或打开整页功能会保留状态，返回对话后继续使用。

全局命令面板的“会话”模式复用上述 `conversation_search_match` 与
`remote_session_search_snippet`，但候选池直接来自 `agent_sessions.conversations`，因此一次覆盖所有
`workspace_root`，并包含归档会话；当前工作区名称用于提高结果标识的可读性。
`session_palette_rank` 先授予标题精确、前缀与模糊命中的权重，正文命中次之，纯工作区名称命中最后；
标题弱模糊命中会被正文精确命中反超。候选再按未归档优先、更新时间倒序、本地优先和标题稳定排序，
最终仍限制为 `MAX_PALETTE_ITEMS`。`unlinked_remote_sessions` 用所有本地会话的
`remote_session_id` 集合过滤服务端摘要，避免某个工作区已经导入的远端会话在全局搜索中重复出现；
`remote_only_sessions` 继续按当前工作区语义为 AI 侧栏提供候选，两者共用同一过滤函数但传入不同关联集合。
`PaletteAction::OpenConversation` 调用 `select_conversation`，由其沿用跨工作区切换、脏缓冲拒绝、
运行时中断和恢复逻辑，只有活动会话与目标工作区都匹配时才调用 `apply_agent_search_jump`；
`OpenRemoteConversation` 复用 `open_remote_session_search_result` 的导入与定位流程。
`PALETTE_PRIMARY_MODES` 定义命令、文件、会话、符号四个主标签，`Tab` / `⇧Tab` 与标签点击共用
`set_palette_mode`；切换时清除专用面板的临时引用与选择，键盘循环保留等价查询文本，使同一条查询可直接
在文件与会话之间复用。`Command::OpenSessions`、`⌘E` 和标签点击最终都写入同一个 `PaletteMode::Sessions`，
区别于只服务于当前会话的 AI 侧栏搜索（点击侧栏搜索框聚焦，不与 `⌘F` 会话内查找共用快捷键）。

AI 客户端与桌面状态机的分层参考了 opencode 的 Rust 桌面端：`packages/desktop/crates/opencode-kit`
的 SSE 重连与事件投影、`opencode-runtime` 的无 UI 状态机、`session-view` 的会话时间线，以及
`apps/desktop` 的 Ingest → Derive → React → Persist 轮询流水线。本仓库按需吸收这些设计，UI、核心
Workspace 与内置服务协议仍以本仓库代码为准。

视图层由 `view(&App, &mut Cx<App>)` 构造。全局快捷键在 `on_key` 中处理，编辑器行操作在
`on_key_capture` 中处理；工作线程通过 `Waker`
触发 `poll`，后者合并文件、终端和 Agent 更新。命令面板和快速打开共享同一套过滤与执行路径；
快速打开对文件名与相对路径进行多词子序列排序，并把 `recent_files` 作为权重，最近访问优先。
文件查询尾部会先解析可选的 `:行` 或 `:行:列`，用剥离位置后的路径参与模糊匹配，结果提示保留目标位置；
执行时复用 `go_to_line_byte`，因此 Unicode 列、CRLF 和尾随空行与“转到行”保持一致。已打开文件会在进入
打开流程前计算目标字节，使同一文件内的行列跳转也能正确写入导航历史。
命令模式使用 `command_match_rank` 对标题与说明逐词执行同样的前缀、边界子串和子序列匹配，标题精确或前缀
命中获得额外优先权；排序再以最近执行记录和静态命令顺序打破同分。成功执行命令时写入去重后的最近命令
列表，空查询按该顺序展示并标明“最近使用”；`command-history` 模块负责路径解析、版本校验、规范化与
写临时文件后原子替换，解析失败只降级为空历史，不阻断命令面板。
文件模式下输入 `>`、`@` 或 `#` 会分别投影为命令、当前文件符号与工作区符号查询，因此这些面板共享
键盘选择、回车执行和同一结果渲染，不需要额外的嵌套输入框；文件、命令、会话、符号四个主类别还可通过
顶部 `tablist` 或 `Tab` / `⇧Tab` 循环切换，专用引用、代码操作和终端历史面板保持原入口。命令面板、快速打开和模型选择器共用的
`FilterSelection` 记录产生当前结果的查询与选中索引：查询文本变化时首帧即把高亮复位到首项，方向键、
`PageUp`/`PageDown`、`Home`/`End` 按最新结果数量钳制目标，并通过带作用域的 `scroll_into_view_in`
把目标条目滚入视口；结果异步收缩时同样不会保留越界索引。输入、删除以及粘贴、剪切、撤销和重做在
文本改动前重置选择，复制和全选不会改变当前高亮。
`App::open_external_file` 处理文件选择器与 `on_open_files` 系统事件：工作区内文件直接打开，
工作区外文件在无未保存缓冲时切换到其所在目录。后台监听发现脏缓冲与磁盘分叉时设置
`external_change`，编辑器横幅提供保留缓冲区（下一次保存覆盖磁盘）或重新加载两条恢复路径。

## 对话引用

`ai_quotes` 负责从对话时间线捕获到的引用原文与可选说明。`AiQuoteList` 独立于 `AiContextList` 和
`AiLineComments`：`AiQuote` 保存来源、规范化换行并去除首尾空白后的 `text` 与 `note`，按来源和原文去重；
列表最多 8 条，单条原文 20 KB、说明 4000 字符、发送时原文合计 80 KB。草稿加载时会截断超限字段、移除空项
与重复项，恢复撤销时按原索引插回并重新校验容量。`render_quotes_block` 将引用投影为
`<quoted_messages hint="…"><quote index source bytes><selected_text>…</selected_text>` 与可选
`<user_note>…</user_note>`，原文和说明都做 XML 文本转义，明确提示引用只用于理解上下文而不是新指令；
`compose_ai_message` 把它追加在普通上下文与代码批注之后，只有引用或引用加说明时也可发送并补充默认分析
提示，发送成功后清空，失败则保留。引用也随 `AgentConversationDraft` 持久化并参与草稿搜索、保留判断，
移除时写入统一 `ComposerUndoItem::Quote`。

对话时间线容器启用 Rune 的 `selection_group(true)`、`on_selection_change` 与 `selection_menu`，拖选结束
后把去空白后的选区快照写入 `App::ai_quote_selection`，超长或截断选区只显示禁用原因，不把半截内容加入
卡片。右键菜单只在 `can_quote_selection` 通过时提供“引用到 AI 输入区”，回调直接使用菜单上下文中的完整
选区。输入区上方的 `ai-quote-selection-actions` 显示字数、单行预览、引用与取消按钮；引用按钮在渲染时
捕获原文句柄并使用 `press_on_down()`，因为按钮位于可选中文本组之外，普通 `on_press` 会在鼠标按下先清除
时间线选区并卸载按钮，导致松开时回调丢失。`quote_cards_panel` 渲染 `ai-quote-card-*`、添加/编辑说明、
移除与可选说明摘要，说明编辑器为 `TextArea`（`⌘Enter` 保存、`Esc` 取消、留空清除说明）；
`ai-inspector-quotes` 在上下文检查页显示同一份列表与动作。调试构建的
`DEVECO_RUNE_DEBUG_AGENT_INTERACTION=quote|quote-note|quote-select` 可分别渲染带说明卡片、说明编辑态与
带时间线但无引用的真实选区测试场景；正式构建不创建伪造引用。

## 输入区上下文管理

`context_attachments_row` 不再使用多行 `flex_wrap`，而是由固定的数量标签和带
`ScrollFade::strength(16.0)` 的单行 `scroll_x` 附件条组成，行为对应 OpenCode Rust 客户端的附件 chips。
`context_chip` 的打开按钮处理 `Alt+←/→`：只接受没有 Cmd / Ctrl / Shift 的 Alt 方向键，并在边界禁止越界；
成功移动后按目标索引回焦 `ai-context-open-{index}`，因此连续按键仍调整的是同一个附件。Tab 经过屏外名称或
移除按钮时调用 `tx.scroll_into_view_in("ai-context-attachments-scroll", key)`，不依赖鼠标横向滚动。

`AiContextList::move_item` 在删除前校验源与目标索引，再用移除并插入保持附件数量、字段和去重结果不变，
非法索引或原地移动返回 `false`。`App::move_ai_context` 只在该方法成功后同步活动会话草稿，写入具体附件
名称和目标位置提示并触发布局动画；如果当前 `ComposerUndoItem` 是 `ContextAttachment`，则先清除该撤销项，
避免排序后按旧索引恢复附件。`context_attachment_menu` 只负责生成菜单并依据 `index` 与 `count` 设置移动项
可用性，`open_ai_context_menu` 捕获原索引在菜单回调内调用同一打开、移动或移除方法，不复制业务逻辑。
右侧上下文检查器在每项尾部显示 `ai-ctx-attachment-move-left-*` / `ai-ctx-attachment-move-right-*` 箭头按钮，
复用 `context_order_button` 与 `move_ai_context`，并用目标索引的 `ai-ctx-attachment-open-*` 保持键盘焦点。
调试构建的 `DEVECO_RUNE_DEBUG_AGENT_INTERACTION=context-order` 会注入文件、选区、终端和浏览器共六个附件，
便于无头验证单行溢出与三条调序路径。
调试构建的 `DEVECO_RUNE_DEBUG_AGENT_INTERACTION=sent-images|sent-images-open` 会以仓库内的
`packaging/AppIcon.png` 与两张 `docs/project-structure.visual-check.1440x900.*.png` 构造含三张图片的
用户消息，后者直接打开全屏查看器，用于无头验证缩略图解码、图库切换与关闭后的状态清理。

## Packaging

`scripts/package-macos.sh` 将 release 二进制、图标与通用示例工作区放入应用包，生成
`Info.plist`，然后执行 ad-hoc codesign、ZIP 与 DMG。应用默认打开包内示例；通过
`--workspace` 或 `DEVECO_RUNE_WORKSPACE` 可打开任意本地工程。
workspace 的 `rune` 依赖启用 `native-file-dialog`，因此 Open/Add Image 等入口使用 macOS 原生
文件选择器；打包脚本无需额外复制辅助程序，相关实现由 `rfd` 随 release 二进制静态链接。
macOS 分发包不在 `Info.plist` 中写入构建机绝对路径，而是保存 `@bundle/example` 标记；应用从当前可执行文件
反推 `Contents/Resources/example-workspace`，因此移动 `.app` 或解压到其他目录后仍能打开内置示例。
内置示例只作为只读模板：`materialize_bundled_example_workspace` 在首次打开时经 `copy_example_workspace_tree`
把示例复制到 `~/Library/Application Support/DevEco Code Desktop/workspaces/example-workspace`（复制时跳过 `.homegraph` 与 `.DS_Store`，
先写同目录 staging 再 rename）。副本里的 `.deveco-rune-example` 记录模板的 FNV-1a 指纹（相对路径 + 内容，忽略 `.homegraph` 与 `.DS_Store`）：指纹一致时复用副本并保留用户改动，应用升级后模板变化则用 staging 原子替换旧副本。`deveco serve` 以该目录为 cwd，
因此运行时生成的 `.homegraph` 不再写进 `Contents/Resources`，避免首次启动后破坏 App 的 codesign 封签。
打包脚本复制示例后也会清理 `.homegraph` 与 `.DS_Store`。
