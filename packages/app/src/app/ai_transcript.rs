use std::path::{Path, PathBuf};

use deveco_agent::{AgentSubtask, AgentTodo, AgentTodoStatus};
use deveco_core::{Workspace, WorkspaceError};

use super::AgentItem;
use super::ai_tools::{TOOL_DETAIL_PREVIEW_CHARS, sanitize_terminal_output, tool_status_label};

const TRANSCRIPT_DETAIL_LIMIT: usize = TOOL_DETAIL_PREVIEW_CHARS;
const MAX_SLUG_CHARS: usize = 32;

pub(super) fn conversation_markdown(
    title: &str,
    mode: &str,
    workspace_root: &str,
    exported_at: u64,
    items: &[AgentItem],
    todos: &[AgentTodo],
) -> String {
    let title = title.trim();
    let mut out = String::new();
    out.push_str("# ");
    out.push_str(if title.is_empty() { "AI 会话" } else { title });
    out.push_str("\n\n");
    let workspace_root = workspace_root.trim();
    if !workspace_root.is_empty() {
        out.push_str("- 工作区：");
        push_inline_code(&mut out, workspace_root);
        out.push('\n');
    }
    out.push_str("- 模式：");
    out.push_str(&super::ai_mode::agent_mode_label(mode));
    out.push('\n');
    if exported_at > 0 {
        out.push_str("- 导出时间：");
        out.push_str(&format_utc_datetime(exported_at));
        out.push_str(" UTC\n");
    }
    for item in items {
        out.push_str("\n---\n\n");
        out.push_str(item_markdown(item).trim_end());
        out.push('\n');
    }
    if !todos.is_empty() {
        out.push_str("\n---\n\n## 计划\n");
        for todo in todos {
            out.push('\n');
            out.push_str(&todo_markdown(todo));
        }
        out.push('\n');
    }
    out
}

pub(super) fn export_file_name(title: &str, exported_at: u64) -> String {
    let slug = slug_for_file(title);
    let days = (exported_at / 86_400) as i64;
    let seconds = exported_at % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{slug}-{year:04}{month:02}{day:02}-{:02}{:02}{:02}.md",
        seconds / 3600,
        (seconds % 3600) / 60,
        seconds % 60
    )
}

pub(super) fn write_transcript(
    workspace: &Workspace,
    relative: &Path,
    markdown: &str,
) -> Result<(), String> {
    let parent = relative
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| "导出路径无效".to_owned())?;
    let mut directory = PathBuf::new();
    for component in parent.components() {
        directory.push(component);
        match workspace.create_directory(&directory) {
            Ok(()) | Err(WorkspaceError::AlreadyExists { .. }) => {}
            Err(error) => return Err(format!("无法创建导出目录：{error}")),
        }
    }
    workspace
        .write_text(relative, markdown)
        .map_err(|error| format!("无法写入导出文件：{error}"))
}

fn item_markdown(item: &AgentItem) -> String {
    match item {
        AgentItem::User { text, context, .. } => {
            let mut out = String::from("## 用户\n\n");
            let text = text.trim();
            if !text.is_empty() {
                out.push_str(text);
                out.push('\n');
            }
            if !context.is_empty() {
                out.push_str("\n**上下文**\n\n");
                for label in context {
                    out.push_str("- ");
                    push_inline_code(&mut out, label);
                    out.push('\n');
                }
            }
            out
        }
        AgentItem::Assistant { text, streaming } => {
            let mut out = String::from("## 助手\n\n");
            let text = text.trim();
            if text.is_empty() {
                out.push_str(if *streaming {
                    "> 回复生成中…"
                } else {
                    "> 暂无内容"
                });
            } else {
                out.push_str(text);
                if *streaming {
                    out.push_str("\n\n> 回复生成中…");
                }
            }
            out
        }
        AgentItem::Compaction {
            status,
            summary,
            error,
            ..
        } => {
            let mut out = String::from("## 上下文压缩\n\n");
            let summary = summary.trim();
            if summary.is_empty() {
                out.push_str(match status.as_str() {
                    "running" => "> 正在压缩上下文…",
                    "failed" => "> 压缩失败，未生成摘要",
                    _ => "> 暂无摘要",
                });
            } else {
                out.push_str(summary);
            }
            if let Some(error) = error
                .as_deref()
                .map(str::trim)
                .filter(|error| !error.is_empty())
            {
                out.push_str("\n\n> 错误：");
                out.push_str(error);
            }
            out
        }
        AgentItem::Reasoning { text, streaming } => {
            let mut out = String::from("## 思考过程\n\n");
            let text = text.trim();
            if text.is_empty() {
                out.push_str(if *streaming {
                    "> 思考中…"
                } else {
                    "> 暂无内容"
                });
            } else {
                out.push_str(text);
                if *streaming {
                    out.push_str("\n\n> 思考中…");
                }
            }
            out
        }
        AgentItem::Tool {
            name,
            status,
            title,
            detail,
            command,
            subtask,
            ..
        } => {
            let mut out = String::from("### 工具");
            let name = name.trim();
            if !name.is_empty() {
                out.push(' ');
                push_inline_code(&mut out, name);
            }
            out.push_str(" · ");
            out.push_str(&tool_status_label(status));
            let title = title.trim();
            if !title.is_empty() {
                out.push_str("\n\n");
                out.push_str(title);
            }
            if let Some(command) = command
                .as_deref()
                .map(str::trim)
                .filter(|command| !command.is_empty())
            {
                out.push_str("\n\n命令：\n\n");
                push_code_block(&mut out, "sh", command);
            }
            if let Some(detail) = detail.as_deref() {
                let detail = sanitize_terminal_output(detail);
                if !detail.trim().is_empty() {
                    let (preview, truncated) = truncate_chars(&detail, TRANSCRIPT_DETAIL_LIMIT);
                    out.push_str("\n\n输出：\n\n");
                    push_code_block(&mut out, "text", &preview);
                    if truncated {
                        out.push_str(&format!(
                            "\n\n> 输出过长，已截断为前 {TRANSCRIPT_DETAIL_LIMIT} 字符"
                        ));
                    }
                }
            }
            if let Some(subtask) = subtask {
                out.push_str("\n\n");
                out.push_str(subtask_markdown(subtask).trim_end());
            }
            out
        }
        AgentItem::Error { message, model, .. } => {
            let mut out = String::from("## 错误\n\n");
            if let Some(model) = model
                .as_deref()
                .map(str::trim)
                .filter(|model| !model.is_empty())
            {
                out.push_str("模型：");
                push_inline_code(&mut out, model);
                out.push_str("\n\n");
            }
            for line in message.trim().lines() {
                out.push_str("> ");
                out.push_str(line);
                out.push('\n');
            }
            out
        }
        AgentItem::Aborted => "> 已中止本轮生成\n".to_owned(),
    }
}

fn subtask_markdown(subtask: &AgentSubtask) -> String {
    let mut out = String::from("#### 子 Agent 任务\n");
    let mut meta = String::new();
    if let Some(agent) = trimmed(subtask.agent.as_deref()) {
        meta.push_str("- Agent：");
        push_inline_code(&mut meta, agent);
        meta.push('\n');
    }
    if let Some(description) = trimmed(subtask.description.as_deref()) {
        meta.push_str("- 描述：");
        meta.push_str(&description.replace('\n', " "));
        meta.push('\n');
    }
    if let Some(session_id) = trimmed(subtask.session_id.as_deref()) {
        meta.push_str("- 子会话：");
        push_inline_code(&mut meta, session_id);
        meta.push('\n');
    }
    if subtask.background {
        meta.push_str("- 后台任务：是\n");
    }
    if !meta.is_empty() {
        out.push('\n');
        out.push_str(&meta);
    }
    if let Some(prompt) = trimmed(subtask.prompt.as_deref()) {
        out.push_str("\n提示词：\n\n");
        push_code_block(&mut out, "text", prompt);
    }
    out
}

fn todo_markdown(todo: &AgentTodo) -> String {
    let content = todo
        .content
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let (mark, suffix) = match todo.status {
        AgentTodoStatus::Completed => ("[x]", ""),
        AgentTodoStatus::Pending => ("[ ]", ""),
        AgentTodoStatus::InProgress => ("[ ]", "（进行中）"),
        AgentTodoStatus::Cancelled => ("[ ]", "（已取消）"),
    };
    format!("- {mark} {content}{suffix}")
}

fn trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn truncate_chars(text: &str, limit: usize) -> (String, bool) {
    if text.chars().count() <= limit {
        return (text.to_owned(), false);
    }
    (text.chars().take(limit).collect(), true)
}

fn push_inline_code(out: &mut String, code: &str) {
    let code = code.trim();
    if code.is_empty() {
        return;
    }
    let fence = "`".repeat(longest_backtick_run(code) + 1);
    let pad = code.starts_with('`') || code.ends_with('`');
    out.push_str(&fence);
    if pad {
        out.push(' ');
    }
    out.push_str(code);
    if pad {
        out.push(' ');
    }
    out.push_str(&fence);
}

fn push_code_block(out: &mut String, language: &str, content: &str) {
    let fence = "`".repeat(longest_backtick_run(content).max(2) + 1);
    out.push_str(&fence);
    out.push_str(language);
    out.push('\n');
    out.push_str(content.trim_end_matches('\n'));
    out.push('\n');
    out.push_str(&fence);
}

fn longest_backtick_run(text: &str) -> usize {
    let mut longest = 0usize;
    let mut current = 0usize;
    for ch in text.chars() {
        if ch == '`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    longest
}

fn slug_for_file(title: &str) -> String {
    let mut slug = String::new();
    let mut length = 0usize;
    let mut pending_dash = false;
    for ch in title.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            if pending_dash && length > 0 && length < MAX_SLUG_CHARS {
                slug.push('-');
                length += 1;
            }
            pending_dash = false;
            for lower in ch.to_lowercase() {
                if length >= MAX_SLUG_CHARS {
                    break;
                }
                slug.push(lower);
                length += 1;
            }
            if length >= MAX_SLUG_CHARS {
                break;
            }
        } else {
            pending_dash = true;
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "conversation".to_owned()
    } else {
        slug.to_owned()
    }
}

pub(super) fn format_utc_datetime(unix_secs: u64) -> String {
    let (year, month, day) = civil_from_days((unix_secs / 86_400) as i64);
    let seconds = unix_secs % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}",
        seconds / 3600,
        (seconds % 3600) / 60,
        seconds % 60
    )
}

fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn user_item(text: &str, context: Vec<String>) -> AgentItem {
        AgentItem::User {
            text: text.to_owned(),
            context,
            message_id: None,
            images: Vec::new(),
        }
    }

    fn assistant_item(text: &str) -> AgentItem {
        AgentItem::Assistant {
            text: text.to_owned(),
            streaming: false,
        }
    }

    fn tool_item(
        name: &str,
        status: &str,
        title: &str,
        detail: Option<&str>,
        command: Option<&str>,
        subtask: Option<AgentSubtask>,
    ) -> AgentItem {
        AgentItem::Tool {
            name: name.to_owned(),
            status: status.to_owned(),
            title: title.to_owned(),
            detail: detail.map(ToOwned::to_owned),
            command: command.map(ToOwned::to_owned),
            subtask,
            duration_ms: None,
        }
    }

    fn temporary_directory(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = env::temp_dir().join(format!(
            "deveco-ai-transcript-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn transcript_renders_user_assistant_tool_error_and_todos() {
        let subtask = AgentSubtask {
            session_id: Some("ses_child".to_owned()),
            agent: Some("explore".to_owned()),
            description: Some("查找入口".to_owned()),
            prompt: Some("定位 main 函数".to_owned()),
            background: true,
        };
        let items = vec![
            user_item("帮我看看 main.rs", vec!["src/main.rs".to_owned()]),
            AgentItem::Reasoning {
                text: "先确认入口，再检查调用链。".to_owned(),
                streaming: false,
            },
            assistant_item("先读取文件。"),
            tool_item(
                "read",
                "completed",
                "读取 src/main.rs",
                Some("\u{1b}[32mfn main() {}\u{1b}[0m"),
                Some("cat src/main.rs"),
                None,
            ),
            tool_item("task", "running", "委派探索任务", None, None, Some(subtask)),
            AgentItem::Error {
                message: "请求失败\n请检查网络".to_owned(),
                model: Some("glm-4".to_owned()),
                provider_id: None,
            },
        ];
        let todos = vec![
            AgentTodo {
                content: "读取文件".to_owned(),
                status: AgentTodoStatus::Completed,
            },
            AgentTodo {
                content: "修复问题".to_owned(),
                status: AgentTodoStatus::InProgress,
            },
        ];
        let markdown = conversation_markdown(
            "修复入口",
            "plan",
            "/tmp/demo",
            1_797_782_400,
            &items,
            &todos,
        );
        assert!(markdown.starts_with("# 修复入口\n"));
        assert!(markdown.contains("- 工作区：`/tmp/demo`"));
        assert!(markdown.contains("- 模式：Plan"));
        assert!(markdown.contains("- 导出时间：2026-12-20 16:00:00 UTC"));
        assert!(markdown.contains("## 用户\n\n帮我看看 main.rs"));
        assert!(markdown.contains("**上下文**\n\n- `src/main.rs`"));
        assert!(markdown.contains("## 思考过程\n\n先确认入口，再检查调用链。"));
        assert!(markdown.contains("## 助手\n\n先读取文件。"));
        assert!(markdown.contains("### 工具 `read` · 已完成"));
        assert!(markdown.contains("命令：\n\n```sh\ncat src/main.rs\n```"));
        assert!(markdown.contains("输出：\n\n```text\nfn main() {}\n```"));
        assert!(!markdown.contains('\u{1b}'));
        assert!(markdown.contains("#### 子 Agent 任务"));
        assert!(markdown.contains("- Agent：`explore`"));
        assert!(markdown.contains("- 子会话：`ses_child`"));
        assert!(markdown.contains("- 后台任务：是"));
        assert!(markdown.contains("提示词：\n\n```text\n定位 main 函数\n```"));
        assert!(markdown.contains("## 错误\n\n模型：`glm-4`\n\n> 请求失败\n> 请检查网络"));
        assert!(markdown.contains("## 计划\n\n- [x] 读取文件\n- [ ] 修复问题（进行中）"));
    }

    #[test]
    fn transcript_uses_longer_fences_when_content_contains_backticks() {
        let detail = "示例：\n```rust\nlet a = 1;\n```";
        let items = vec![tool_item(
            "shell",
            "completed",
            "执行命令",
            Some(detail),
            None,
            None,
        )];
        let markdown = conversation_markdown("围栏", "build", "", 0, &items, &[]);
        assert!(markdown.contains("````text\n示例：\n```rust\nlet a = 1;\n```\n````"));
        assert!(markdown.contains("- 模式：Build"));
        assert!(!markdown.contains("导出时间"));
    }

    #[test]
    fn transcript_marks_streaming_and_empty_assistant_replies() {
        let streaming = vec![AgentItem::Assistant {
            text: "正在分析".to_owned(),
            streaming: true,
        }];
        let markdown = conversation_markdown("流式", "build", "", 0, &streaming, &[]);
        assert!(markdown.contains("正在分析\n\n> 回复生成中…"));
        let empty = vec![AgentItem::Assistant {
            text: String::new(),
            streaming: false,
        }];
        let markdown = conversation_markdown("空", "build", "", 0, &empty, &[]);
        assert!(markdown.contains("> 暂无内容"));

        let reasoning = vec![AgentItem::Reasoning {
            text: "正在推导".to_owned(),
            streaming: true,
        }];
        let markdown = conversation_markdown("思考", "build", "", 0, &reasoning, &[]);
        assert!(markdown.contains("## 思考过程\n\n正在推导\n\n> 思考中…"));
    }

    #[test]
    fn transcript_truncates_oversized_tool_outputs() {
        let detail = "a".repeat(TRANSCRIPT_DETAIL_LIMIT + 10);
        let items = vec![tool_item(
            "shell",
            "completed",
            "大输出",
            Some(&detail),
            None,
            None,
        )];
        let markdown = conversation_markdown("长输出", "build", "", 0, &items, &[]);
        assert!(markdown.contains(&format!(
            "> 输出过长，已截断为前 {TRANSCRIPT_DETAIL_LIMIT} 字符"
        )));
        assert!(!markdown.contains(&detail));
    }

    #[test]
    fn export_file_names_are_slugged_and_stamped() {
        assert_eq!(
            export_file_name("修复 main.rs 的 / 崩溃!!!", 1_797_782_400),
            "修复-main-rs-的-崩溃-20261220-160000.md"
        );
        assert_eq!(
            export_file_name("  ！！！  ", 0),
            "conversation-19700101-000000.md"
        );
        let long = "a".repeat(60);
        let name = export_file_name(&long, 0);
        assert_eq!(name, format!("{}-19700101-000000.md", "a".repeat(32)));
    }

    #[test]
    fn utc_datetime_formatting_matches_epoch_and_leap_day() {
        assert_eq!(format_utc_datetime(0), "1970-01-01 00:00:00");
        assert_eq!(format_utc_datetime(951_782_400), "2000-02-29 00:00:00");
        assert_eq!(format_utc_datetime(1_797_782_400), "2026-12-20 16:00:00");
    }

    #[test]
    fn write_transcript_creates_hidden_export_directory() {
        let root = temporary_directory("write");
        fs::write(root.join("existing.txt"), "keep").unwrap();
        let workspace = Workspace::open(&root).unwrap();
        let relative = PathBuf::from(".deveco/exports/demo.md");
        write_transcript(&workspace, &relative, "# 导出\n").unwrap();
        assert_eq!(
            fs::read_to_string(root.join(&relative)).unwrap(),
            "# 导出\n"
        );
        write_transcript(&workspace, &relative, "# 覆盖\n").unwrap();
        assert_eq!(
            fs::read_to_string(root.join(&relative)).unwrap(),
            "# 覆盖\n"
        );
        let escape = PathBuf::from("../escape.md");
        assert!(write_transcript(&workspace, &escape, "x").is_err());
        fs::remove_dir_all(&root).unwrap();
    }
}
