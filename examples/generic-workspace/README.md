# Rune Workspace Example

这是随 DevEco Code Desktop 分发的通用 TypeScript 示例工作区，用于验证编辑器、搜索、
问题面板、Git 与 AI 助手连接。

## 快速体验

尝试以下操作：

1. 修改 `src/greeter.ts`，把 `buildGreeting` 改为导出函数。
2. 按 `F12` 从 `src/index.ts` 跳转到定义。
3. 按 `⇧⌘F` 搜索 `Greeting`。
4. 按 `⇧⌘P` 执行“格式化文档”。
5. 按 `⇧⌘O` 在“大纲”和符号面板中跳转当前 Markdown 标题。
6. 在搜索侧栏展开“范围”，包含 `src/**`、排除 `**/*.md`，确认结果只来自源码。
7. 在“对话”视图输入一段未发送的消息并附加当前文件，切换到另一个会话再切回，
   确认提示词与上下文胶囊都已恢复。

## 工作区文件

- `src/greeter.ts`：导出问候函数。
- `src/index.ts`：导入并调用问候函数。
- `README.md`：当前示例说明。
