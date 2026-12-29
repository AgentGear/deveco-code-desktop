use std::collections::HashMap;
use std::path::{Path, PathBuf};

use deveco_core::{EntryKind, WorkspaceEntry};

pub(super) const TOOL_DETAIL_PREVIEW_CHARS: usize = 24_000;

#[derive(Default)]
pub(super) struct AiToolPresentation {
    overrides: HashMap<usize, bool>,
    keyed_overrides: HashMap<String, bool>,
    group_overrides: HashMap<String, bool>,
    reasoning_overrides: HashMap<String, bool>,
}

impl AiToolPresentation {
    pub(super) fn clear(&mut self) {
        self.overrides.clear();
        self.keyed_overrides.clear();
        self.group_overrides.clear();
        self.reasoning_overrides.clear();
    }

    pub(super) fn expanded(&self, index: usize, status: &str) -> bool {
        self.overrides
            .get(&index)
            .copied()
            .unwrap_or(status == "error")
    }

    pub(super) fn toggle(&mut self, index: usize, status: &str) -> bool {
        let next = !self.expanded(index, status);
        self.overrides.insert(index, next);
        next
    }

    pub(super) fn keyed_expanded(&self, key: &str, status: &str) -> bool {
        self.keyed_overrides
            .get(key)
            .copied()
            .unwrap_or(status == "error")
    }

    pub(super) fn toggle_keyed(&mut self, key: &str, status: &str) -> bool {
        let next = !self.keyed_expanded(key, status);
        self.keyed_overrides.insert(key.to_owned(), next);
        next
    }

    pub(super) fn group_expanded(&self, key: &str) -> bool {
        self.group_overrides.get(key).copied().unwrap_or(false)
    }

    pub(super) fn toggle_group(&mut self, key: &str) -> bool {
        let next = !self.group_expanded(key);
        self.group_overrides.insert(key.to_owned(), next);
        next
    }

    pub(super) fn reasoning_expanded(&self, key: &str, streaming: bool) -> bool {
        self.reasoning_overrides
            .get(key)
            .copied()
            .unwrap_or(streaming)
    }

    pub(super) fn toggle_reasoning(&mut self, key: &str, streaming: bool) -> bool {
        let next = !self.reasoning_expanded(key, streaming);
        self.reasoning_overrides.insert(key.to_owned(), next);
        next
    }
}

pub(super) fn tool_status_label(status: &str) -> String {
    match status {
        "completed" => "已完成".to_owned(),
        "error" => "失败".to_owned(),
        "running" => "运行中".to_owned(),
        "pending" => "等待中".to_owned(),
        "cancelled" => "已中断".to_owned(),
        other => other.to_owned(),
    }
}

pub(super) fn tool_activity_text(
    name: &str,
    status: &str,
    title: &str,
    command: Option<&str>,
    duration_ms: Option<u64>,
) -> String {
    let raw_title = title;
    let normalized = normalize_tool_name(name);
    let compact = |value: &str| value.split_whitespace().collect::<Vec<_>>().join(" ");
    let title = compact(title);
    let command = command.map(compact).filter(|command| !command.is_empty());
    let is_shell = matches!(
        normalized.as_str(),
        "bash" | "terminal" | "shell" | "execute" | "run" | "command"
    );
    let subject = if is_shell {
        command.unwrap_or_else(|| title.clone())
    } else {
        title
    };
    let subject = if subject.is_empty() {
        name.trim().to_owned()
    } else {
        subject
    };
    let duration = duration_ms.map(format_tool_duration);
    if is_goal_update_tool(name) {
        return goal_update_activity(status, &subject);
    }
    if normalized == "skill" {
        return skill_activity(status, &subject);
    }
    if normalized == "question" {
        return question_activity(status, &subject);
    }
    if normalized == "debugexit" {
        return debug_exit_activity(status, &subject);
    }
    if normalized == "planwrite" {
        return plan_write_activity(status, &subject);
    }
    if normalized == "specwrite" {
        return spec_write_activity(status);
    }
    if normalized == "verifyui" {
        return verify_ui_activity(status);
    }
    if normalized == "getuiverificationrecord" {
        return ui_verification_record_activity(status);
    }
    if normalized == "planenter" {
        return plan_enter_activity(status);
    }
    if normalized == "planexit" {
        return plan_exit_activity(status);
    }
    if normalized == "switchcwd" {
        return switch_cwd_activity(status, &subject);
    }
    if normalized == "listchatsessions" {
        return chat_session_list_activity(status, &subject);
    }
    if normalized == "readchatsession" {
        return read_chat_session_activity(status, &subject);
    }
    if normalized == "invalid" {
        return invalid_tool_activity(status);
    }
    if normalized == "recognizeuicomponents" {
        return ui_component_recognition_activity(status, &subject);
    }
    if normalized == "compareimages" {
        return image_comparison_activity(status, &subject);
    }
    if normalized == "arktsstaticcheck" {
        return arkts_static_check_activity(status, &subject);
    }
    if normalized == "uxtruncationcheck" {
        return ux_truncation_check_activity(status, &subject);
    }
    if normalized == "todowrite" || normalized == "todo" {
        return todo_write_activity(status, &subject);
    }
    if normalized == "lsp" {
        return lsp_activity(status, &subject);
    }
    if normalized == "websearch" {
        return web_search_activity(status, &subject);
    }
    if normalized == "applypatch" {
        return apply_patch_activity(status, raw_title);
    }
    if normalized == "glob" {
        return glob_activity(status, &subject);
    }
    if normalized == "task" {
        return task_activity(status, &subject);
    }
    if let Some((past, present, short)) = non_shell_action(&normalized) {
        let action_title = classify_action_title(&subject);
        let is_list = normalized == "list";
        return match status {
            "running" => match &action_title {
                ActionTitle::Chinese(title) => join_action("正在", title),
                ActionTitle::English(title) => format!("{present} {title}"),
                ActionTitle::Plain => format!("{present} {subject}"),
            },
            "error" => match &action_title {
                ActionTitle::Chinese(title) => format!("{title} 失败"),
                ActionTitle::English(title) => format!("{short}失败 {title}"),
                ActionTitle::Plain => format!("{short}失败 {subject}"),
            },
            "pending" => format!("等待执行 {subject}"),
            "cancelled" => match &action_title {
                ActionTitle::Chinese(title) => format!("{title} 已中断"),
                ActionTitle::English(title) => format!("已中断{short} {title}"),
                ActionTitle::Plain => format!("{short}已中断 {subject}"),
            },
            _ => match &action_title {
                ActionTitle::Chinese(title) => join_action("已", title),
                ActionTitle::English(title) => format!("{past} {title}"),
                ActionTitle::Plain if is_list => format!("已列出 {subject} 中的文件"),
                ActionTitle::Plain => format!("{past} {subject}"),
            },
        };
    }
    match status {
        "running" if is_shell => format!("正在运行 {subject}"),
        "running" => format!("正在执行 {subject}"),
        "error" if is_shell => format!("运行失败 {subject}"),
        "error" => format!("执行失败 {subject}"),
        "pending" => format!("等待执行 {subject}"),
        "cancelled" if is_shell => format!("运行已中断 {subject}"),
        "cancelled" => format!("执行已中断 {subject}"),
        _ if is_shell => match duration {
            Some(duration) => format!("已在 {duration} 内运行 {subject}"),
            None => format!("已运行 {subject}"),
        },
        _ => match duration {
            Some(duration) => format!("已在 {duration} 内完成 {subject}"),
            None => format!("已完成 {subject}"),
        },
    }
}

fn non_shell_action<'a>(normalized: &str) -> Option<(&'a str, &'a str, &'a str)> {
    match normalized {
        "read" => Some(("已读取", "正在读取", "读取")),
        "write" | "edit" | "apply_patch" | "patch" | "multiedit" | "plan_write" => {
            Some(("已编辑", "正在编辑", "编辑"))
        }
        "glob" | "grep" | "search" => Some(("已搜索", "正在搜索", "搜索")),
        "list" => Some(("已列出", "正在列出", "列出")),
        "webfetch" | "websearch" => Some(("已获取", "正在获取", "获取")),
        _ => None,
    }
}

fn arkts_static_check_activity(status: &str, subject: &str) -> String {
    match status {
        "running" => "正在检查 ArkTS 代码".to_owned(),
        "pending" => "等待检查 ArkTS 代码".to_owned(),
        "cancelled" => "ArkTS 代码检查已中断".to_owned(),
        "error" => "ArkTS 代码检查失败".to_owned(),
        _ => {
            let lowered = subject.to_ascii_lowercase();
            if lowered.contains("already") {
                "ArkTS 检查已调用过".to_owned()
            } else if lowered.contains("found") {
                "ArkTS 检查发现错误".to_owned()
            } else if lowered.contains("failed to run") {
                "ArkTS 检查未运行".to_owned()
            } else if lowered.contains("passed") {
                "ArkTS 检查通过".to_owned()
            } else {
                "已完成 ArkTS 代码检查".to_owned()
            }
        }
    }
}

fn ux_truncation_check_activity(status: &str, subject: &str) -> String {
    match status {
        "running" => "正在检测界面截断".to_owned(),
        "pending" => "等待检测界面截断".to_owned(),
        "cancelled" => "界面截断检测已中断".to_owned(),
        "error" => "界面截断检测失败".to_owned(),
        _ => {
            let lowered = subject.to_ascii_lowercase();
            if lowered.contains("不可用") || lowered.contains("失败") || lowered.contains("failed")
            {
                "界面截断检测未完成".to_owned()
            } else if lowered.contains("清单") {
                "已列出截断检测模型".to_owned()
            } else if lowered.contains("校验") {
                "界面截断检测环境校验通过".to_owned()
            } else {
                "已完成界面截断检测".to_owned()
            }
        }
    }
}

enum ActionTitle<'a> {
    Chinese(&'a str),
    English(&'a str),
    Plain,
}

/// Upstream 的 `task` 工具标题有时是子任务描述，有时带 `(@agent subagent)`
/// 后缀或「委派」前缀；统一收敛为 `已委派 [agent] 描述`，避免重复前缀。
fn split_task_agent_suffix(title: &str) -> (&str, Option<&str>) {
    let Some(open) = title.rfind(" (@") else {
        return (title, None);
    };
    let Some(inner) = title[open + 2..].strip_suffix(')') else {
        return (title, None);
    };
    let inner = inner.strip_prefix('@').unwrap_or(inner);
    let marker_len = " subagent".len();
    let Some((agent, marker)) = inner
        .get(..inner.len().saturating_sub(marker_len))
        .zip(inner.get(inner.len().saturating_sub(marker_len)..))
    else {
        return (title, None);
    };
    if !marker.eq_ignore_ascii_case(" subagent") {
        return (title, None);
    }
    let agent = agent.trim();
    if agent.is_empty() {
        return (title, None);
    }
    (title[..open].trim_end(), Some(agent))
}

fn task_activity(status: &str, subject: &str) -> String {
    let raw = subject.trim();
    let raw = if raw.is_empty()
        || raw.eq_ignore_ascii_case("task")
        || raw.eq_ignore_ascii_case("subtask")
    {
        ""
    } else {
        raw
    };
    let (description, agent) = split_task_agent_suffix(raw);
    let description = description
        .strip_prefix("委派给")
        .or_else(|| description.strip_prefix("委派"))
        .map(str::trim_start)
        .unwrap_or(description);
    let mut parts: Vec<&str> = Vec::new();
    if let Some(agent) = agent.filter(|agent| !agent.is_empty()) {
        parts.push(agent);
    }
    if !description.is_empty() {
        parts.push(description);
    }
    let detail = parts.join(" ");
    let with_prefix = |prefix: &str, fallback: &str| {
        if detail.is_empty() {
            fallback.to_owned()
        } else {
            format!("{prefix} {detail}")
        }
    };
    match status {
        "running" => with_prefix("正在委派", "正在委派子 Agent"),
        "error" => with_prefix("委派失败", "委派失败"),
        "pending" => with_prefix("等待执行", "等待执行委派任务"),
        "cancelled" => with_prefix("委派已中断", "委派已中断"),
        _ => with_prefix("已委派", "已委派子 Agent"),
    }
}

fn classify_action_title(subject: &str) -> ActionTitle<'_> {
    const CHINESE: &[&str] = &[
        "读取", "查看", "写入", "编辑", "修改", "更改", "创建", "删除", "列出", "列举", "搜索",
        "查找", "检索", "获取", "抓取", "运行", "执行", "检查", "分析", "保存", "应用", "更新",
    ];
    const ENGLISH: &[&str] = &[
        "read", "write", "edit", "modify", "update", "create", "delete", "remove", "list",
        "search", "find", "grep", "glob", "fetch", "get", "load", "run", "check", "inspect",
        "analyze", "analyse", "apply", "patch", "delegate", "execute", "save",
    ];
    let subject = subject.trim_start();
    if CHINESE.iter().any(|verb| subject.starts_with(verb)) {
        return ActionTitle::Chinese(subject);
    }
    let lower = subject.to_ascii_lowercase();
    for verb in ENGLISH {
        let Some(rest) = lower.strip_prefix(verb) else {
            continue;
        };
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            let title = subject[verb.len()..].trim_start();
            if !title.is_empty() {
                return ActionTitle::English(title);
            }
        }
    }
    ActionTitle::Plain
}

fn join_action(prefix: &str, subject: &str) -> String {
    if subject.starts_with(|character: char| character.is_ascii_alphanumeric()) {
        format!("{prefix} {subject}")
    } else {
        format!("{prefix}{subject}")
    }
}

fn normalize_tool_name(name: &str) -> String {
    name.chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The goal loop's own `update_goal` tool reports English titles such as
/// `Goal complete`; the conversation flow keeps that state Chinese so the
/// goal row matches the Goal badge and dock wording.
pub(super) fn is_goal_update_tool(name: &str) -> bool {
    normalize_tool_name(name) == "updategoal"
}

fn goal_update_activity(status: &str, title: &str) -> String {
    match status {
        "running" => return "正在更新目标".to_owned(),
        "pending" => return "等待更新目标".to_owned(),
        "cancelled" => return "目标更新已中断".to_owned(),
        "error" => return "更新目标失败".to_owned(),
        _ => {}
    }
    let normalized = title.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "goal complete" | "goal completed" => "目标已完成",
        "goal paused" => "目标已暂停",
        "goal resumed" => "目标已恢复",
        "goal cleared" => "目标已清除",
        "goal already active" => "目标已在进行中",
        "goal not resumed" => "目标未能恢复",
        "goal not cleared" => "目标未能清除",
        "goal changed" => "目标已被更新",
        "no active goal" => "当前没有进行中的目标",
        _ => "已更新目标",
    }
    .to_owned()
}

fn loaded_skill_subject(title: &str) -> Option<String> {
    let trimmed = title.trim();
    let lowered = trimmed.to_ascii_lowercase();
    if let Some(rest) = lowered.strip_prefix("loaded skill:") {
        let offset = trimmed.len().saturating_sub(rest.len());
        let name = trimmed.get(offset..).unwrap_or_default().trim();
        return (!name.is_empty()).then(|| name.to_owned());
    }
    if trimmed.is_empty() || lowered == "skill" {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn skill_activity(status: &str, title: &str) -> String {
    let subject = loaded_skill_subject(title);
    let with_subject = |prefix: &'static str| match subject.as_deref() {
        Some(name) => format!("{prefix} {name}"),
        None => prefix.to_owned(),
    };
    match status {
        "running" => with_subject("正在加载技能"),
        "error" => with_subject("加载技能失败"),
        "pending" => with_subject("等待加载技能"),
        "cancelled" => with_subject("技能加载已中断"),
        _ => with_subject("已加载技能"),
    }
}

fn question_activity(status: &str, title: &str) -> String {
    match status {
        "running" => return "正在等待你的回答".to_owned(),
        "pending" => return "准备向你提问".to_owned(),
        "cancelled" => return "提问已取消".to_owned(),
        "error" => return "提问失败".to_owned(),
        _ => {}
    }
    let trimmed = title.trim();
    let lowered = trimmed.to_ascii_lowercase();
    if lowered.starts_with("no answer within") {
        if let Some(minutes) = trimmed
            .split_whitespace()
            .find_map(|word| word.parse::<u32>().ok())
        {
            return format!("等待回答超时（{minutes} 分钟）");
        }
        return "等待回答超时".to_owned();
    }
    if lowered.starts_with("asked ")
        && let Some(count) = trimmed
            .split_whitespace()
            .nth(1)
            .and_then(|word| word.parse::<u32>().ok())
    {
        return format!("已收到 {count} 个问题的回答");
    }
    "已完成提问".to_owned()
}

fn debug_exit_activity(status: &str, title: &str) -> String {
    match status {
        "running" => return "正在退出调试模式".to_owned(),
        "pending" => return "等待退出调试模式".to_owned(),
        "cancelled" => return "退出调试模式已中断".to_owned(),
        "error" => return "退出调试模式失败".to_owned(),
        _ => {}
    }
    match title.trim().to_ascii_lowercase().as_str() {
        "debug mode unchanged" => "调试模式保持不变".to_owned(),
        "debug exit deferred" => "稍后再退出调试模式".to_owned(),
        "debug mode already inactive" => "调试模式已关闭".to_owned(),
        "exited debug mode" => "已退出调试模式".to_owned(),
        _ => "已更新调试模式".to_owned(),
    }
}

fn plan_write_activity(status: &str, title: &str) -> String {
    match status {
        "running" => return "正在写入计划文件".to_owned(),
        "pending" => return "等待写入计划文件".to_owned(),
        "cancelled" => return "写入计划文件已中断".to_owned(),
        "error" => return "写入计划文件失败".to_owned(),
        _ => {}
    }
    let detail = title.trim();
    if detail.is_empty() || detail.eq_ignore_ascii_case("plan written") {
        "已写入计划文件".to_owned()
    } else {
        format!("已写入计划 {detail}")
    }
}

fn spec_write_activity(status: &str) -> String {
    match status {
        "running" => "正在写入规范文档".to_owned(),
        "pending" => "等待写入规范文档".to_owned(),
        "cancelled" => "写入规范文档已中断".to_owned(),
        "error" => "写入规范文档失败".to_owned(),
        _ => "已写入规范文档".to_owned(),
    }
}

fn verify_ui_activity(status: &str) -> String {
    match status {
        "running" => "正在验证界面功能".to_owned(),
        "pending" => "等待验证界面功能".to_owned(),
        "cancelled" => "界面功能验证已中断".to_owned(),
        "error" => "界面功能验证失败".to_owned(),
        _ => "已完成界面功能验证".to_owned(),
    }
}

fn ui_verification_record_activity(status: &str) -> String {
    match status {
        "running" => "正在导出界面校验记录".to_owned(),
        "pending" => "等待导出界面校验记录".to_owned(),
        "cancelled" => "导出界面校验记录已中断".to_owned(),
        "error" => "导出界面校验记录失败".to_owned(),
        _ => "已导出界面校验记录".to_owned(),
    }
}

fn plan_enter_activity(status: &str) -> String {
    match status {
        "running" => "正在进入 Plan 模式".to_owned(),
        "pending" => "等待进入 Plan 模式".to_owned(),
        "cancelled" => "进入 Plan 模式已中断".to_owned(),
        "error" => "进入 Plan 模式失败".to_owned(),
        _ => "已切换到 Plan 模式".to_owned(),
    }
}

fn plan_exit_activity(status: &str) -> String {
    match status {
        "running" => "正在整理计划".to_owned(),
        "pending" => "等待整理计划".to_owned(),
        "cancelled" => "整理计划已中断".to_owned(),
        "error" => "整理计划失败".to_owned(),
        _ => "计划已就绪，等待批准".to_owned(),
    }
}

fn switch_cwd_activity(status: &str, subject: &str) -> String {
    match status {
        "running" => return "正在切换项目目录".to_owned(),
        "pending" => return "等待切换项目目录".to_owned(),
        "cancelled" => return "切换项目目录已中断".to_owned(),
        "error" => return "切换项目目录失败".to_owned(),
        _ => {}
    }
    let target = subject.trim();
    if target.is_empty() || target.eq_ignore_ascii_case("switch project context") {
        "已切换项目目录".to_owned()
    } else {
        format!("已切换项目目录到 {target}")
    }
}

fn chat_session_list_activity(status: &str, title: &str) -> String {
    match status {
        "running" => return "正在列出会话".to_owned(),
        "pending" => return "等待列出会话".to_owned(),
        "cancelled" => return "列出会话已中断".to_owned(),
        "error" => return "列出会话失败".to_owned(),
        _ => {}
    }
    match title
        .split_whitespace()
        .next()
        .and_then(|word| word.parse::<usize>().ok())
    {
        Some(0) => "没有找到会话".to_owned(),
        Some(count) => format!("已列出 {count} 个会话"),
        None => "已列出会话".to_owned(),
    }
}

fn read_chat_session_activity(status: &str, title: &str) -> String {
    match status {
        "running" => return "正在读取会话".to_owned(),
        "pending" => return "等待读取会话".to_owned(),
        "cancelled" => return "读取会话已中断".to_owned(),
        "error" => return "读取会话失败".to_owned(),
        _ => {}
    }
    let trimmed = title.trim();
    if trimmed.eq_ignore_ascii_case("session not found") {
        return "未找到会话".to_owned();
    }
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("read_chat_session") {
        return "已读取会话".to_owned();
    }
    format!("已读取会话 {trimmed}")
}

fn invalid_tool_activity(status: &str) -> String {
    match status {
        "running" => "正在校验工具参数".to_owned(),
        "pending" => "等待校验工具参数".to_owned(),
        "cancelled" => "工具参数校验已中断".to_owned(),
        "error" => "工具调用无效".to_owned(),
        _ => "工具调用无效".to_owned(),
    }
}

fn ui_component_recognition_activity(status: &str, title: &str) -> String {
    match status {
        "running" => return "正在识别界面组件".to_owned(),
        "pending" => return "等待识别界面组件".to_owned(),
        "cancelled" => return "识别界面组件已中断".to_owned(),
        "error" => return "识别界面组件失败".to_owned(),
        _ => {}
    }
    let trimmed = title.trim();
    let lowered = trimmed.to_ascii_lowercase();
    if lowered == "ui component recognition unavailable" {
        return "界面组件识别不可用".to_owned();
    }
    if lowered == "ui component recognition failed" {
        return "界面组件识别失败".to_owned();
    }
    if let Some((_, path)) = trimmed.split_once(':')
        && trimmed
            .to_ascii_lowercase()
            .starts_with("ui component recognition")
    {
        let path = path.trim();
        if !path.is_empty() {
            return format!("已识别界面组件 {path}");
        }
    }
    if trimmed.eq_ignore_ascii_case("recognize_ui_components") {
        return "已识别界面组件".to_owned();
    }
    format!("已识别界面组件 {trimmed}")
}

fn image_comparison_activity(status: &str, title: &str) -> String {
    match status {
        "running" => return "正在对比图片".to_owned(),
        "pending" => return "等待对比图片".to_owned(),
        "cancelled" => return "图片对比已中断".to_owned(),
        "error" => return "图片对比失败".to_owned(),
        _ => {}
    }
    let trimmed = title.trim();
    let lowered = trimmed.to_ascii_lowercase();
    if lowered == "image comparison unavailable" {
        return "图片对比不可用".to_owned();
    }
    if lowered == "image comparison failed" {
        return "图片对比失败".to_owned();
    }
    if lowered == "image comparison" || lowered == "compare_images" || trimmed.is_empty() {
        return "已完成图片对比".to_owned();
    }
    format!("已完成图片对比 {trimmed}")
}

fn todo_write_activity(status: &str, title: &str) -> String {
    match status {
        "running" => return "正在更新任务清单".to_owned(),
        "pending" => return "等待更新任务清单".to_owned(),
        "cancelled" => return "任务清单更新已中断".to_owned(),
        "error" => return "更新任务清单失败".to_owned(),
        _ => {}
    }
    match title
        .split_whitespace()
        .next()
        .and_then(|word| word.parse::<usize>().ok())
    {
        Some(0) => "任务清单已全部完成".to_owned(),
        Some(count) => format!("已更新任务清单（{count} 项待办）"),
        None => "已更新任务清单".to_owned(),
    }
}

fn lsp_operation_label(operation: &str) -> Option<&'static str> {
    match operation {
        "goToDefinition" => Some("查找定义"),
        "findReferences" => Some("查找引用"),
        "hover" => Some("读取悬停信息"),
        "documentSymbol" => Some("列出文档符号"),
        "workspaceSymbol" => Some("搜索工作区符号"),
        "goToImplementation" => Some("查找实现"),
        "prepareCallHierarchy" => Some("分析调用层级"),
        "incomingCalls" => Some("查找调用方"),
        "outgoingCalls" => Some("查找被调用方"),
        _ => None,
    }
}

fn lsp_activity(status: &str, title: &str) -> String {
    let trimmed = title.trim();
    let (operation, detail) = match trimmed.split_once(char::is_whitespace) {
        Some((operation, detail)) => (operation.trim(), detail.trim()),
        None => (trimmed, ""),
    };
    let Some(label) = lsp_operation_label(operation) else {
        return match status {
            "running" => "正在查询代码符号".to_owned(),
            "pending" => "等待查询代码符号".to_owned(),
            "cancelled" => "代码符号查询已中断".to_owned(),
            "error" => "代码符号查询失败".to_owned(),
            _ => "已查询代码符号".to_owned(),
        };
    };
    let with_detail = |prefix: &str| {
        if detail.is_empty() {
            prefix.to_owned()
        } else {
            format!("{prefix} {detail}")
        }
    };
    match status {
        "running" => with_detail(&format!("正在{label}")),
        "pending" => with_detail(&format!("等待{label}")),
        "cancelled" => with_detail(&format!("{label}已中断")),
        "error" => with_detail(&format!("{label}失败")),
        _ => with_detail(&format!("已{label}")),
    }
}

fn split_web_search_subject(title: &str) -> (Option<&'static str>, &str) {
    let trimmed = title.trim();
    let Some((head, tail)) = trimmed.split_once(':') else {
        return (None, trimmed);
    };
    let head = head.trim().to_ascii_lowercase();
    let query = tail.trim();
    match head.as_str() {
        "exa web search" | "exa" => (Some("Exa"), query),
        "parallel web search" | "parallel" => (Some("Parallel"), query),
        "web search" => (None, query),
        _ => (None, trimmed),
    }
}

fn web_search_activity(status: &str, title: &str) -> String {
    let (provider, query) = split_web_search_subject(title);
    let query = if query.eq_ignore_ascii_case("websearch") {
        ""
    } else {
        query
    };
    let with_target = |prefix: &str| {
        let mut text = prefix.to_owned();
        if !query.is_empty() {
            text.push(' ');
            text.push_str(query);
        }
        if let Some(provider) = provider {
            text.push_str(&format!("（{provider}）"));
        }
        text
    };
    match status {
        "running" => with_target("正在联网搜索"),
        "pending" => with_target("等待联网搜索"),
        "cancelled" => "联网搜索已中断".to_owned(),
        "error" => "联网搜索失败".to_owned(),
        _ => with_target("已联网搜索"),
    }
}

fn apply_patch_activity(status: &str, title: &str) -> String {
    match status {
        "running" => return "正在应用补丁".to_owned(),
        "pending" => return "等待应用补丁".to_owned(),
        "cancelled" => return "应用补丁已中断".to_owned(),
        "error" => return "应用补丁失败".to_owned(),
        _ => {}
    }
    let text = title.trim();
    if text.is_empty()
        || text.eq_ignore_ascii_case("apply_patch")
        || text.eq_ignore_ascii_case("applypatch")
    {
        return "已编辑文件".to_owned();
    }
    if let Some((_, files)) = text.split_once("Updated the following files:") {
        let mut edits = Vec::new();
        for line in files.lines() {
            let line = line.trim();
            let Some((kind, path)) = line.split_once(char::is_whitespace) else {
                continue;
            };
            let mut kinds = kind.chars();
            let Some(code) = kinds.next() else {
                continue;
            };
            if kinds.next().is_some() || !matches!(code, 'A' | 'M' | 'D' | 'R') {
                continue;
            }
            let path = path.trim();
            if !path.is_empty() {
                edits.push((code, path.to_owned()));
            }
        }
        let has_diagnostics = text.contains("LSP errors detected");
        if edits.len() == 1 {
            let (code, path) = &edits[0];
            let action = match code {
                'A' => "已新增",
                'D' => "已删除",
                _ => "已修改",
            };
            let mut summary = format!("{action} {path}");
            if has_diagnostics {
                summary.push_str("（检测到诊断错误）");
            }
            return summary;
        }
        if edits.len() > 1 {
            return if has_diagnostics {
                format!("已编辑 {} 个文件（检测到诊断错误）", edits.len())
            } else {
                format!("已编辑 {} 个文件", edits.len())
            };
        }
        return if has_diagnostics {
            "已应用补丁（检测到诊断错误）".to_owned()
        } else {
            "已更新文件".to_owned()
        };
    }
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("已编辑 {compact}")
}

fn glob_activity(status: &str, title: &str) -> String {
    let trimmed = title.trim().trim_start_matches("./");
    let scope = (!trimmed.is_empty() && trimmed != "." && !trimmed.eq_ignore_ascii_case("glob"))
        .then_some(trimmed);
    match status {
        "running" => scope.map_or_else(
            || "正在查找工作区文件".to_owned(),
            |scope| format!("正在查找 {scope} 中的文件"),
        ),
        "pending" => scope.map_or_else(
            || "等待查找工作区文件".to_owned(),
            |scope| format!("等待查找 {scope} 中的文件"),
        ),
        "cancelled" => scope.map_or_else(
            || "查找文件已中断".to_owned(),
            |scope| format!("查找 {scope} 中的文件已中断"),
        ),
        "error" => scope.map_or_else(
            || "查找文件失败".to_owned(),
            |scope| format!("查找 {scope} 中的文件失败"),
        ),
        _ => scope.map_or_else(
            || "已列出工作区文件".to_owned(),
            |scope| format!("已列出 {scope} 中的文件"),
        ),
    }
}

fn format_tool_duration(ms: u64) -> String {
    if ms < 1000 {
        return format!("{ms}ms");
    }
    let seconds = ms / 1000;
    if seconds < 60 {
        if seconds < 10 && ms % 1000 >= 100 {
            format!("{}.{}s", seconds, (ms % 1000) / 100)
        } else {
            format!("{seconds}s")
        }
    } else if seconds < 3600 {
        let minutes = seconds / 60;
        let remainder = seconds % 60;
        if remainder == 0 {
            format!("{minutes}m")
        } else {
            format!("{minutes}m {remainder}s")
        }
    } else {
        let hours = seconds / 3600;
        let minutes = (seconds % 3600) / 60;
        if minutes == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h {minutes}m")
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToolGroupAction {
    Read,
    Search,
    Edit,
    Spec,
    Verify,
    Run,
    List,
    Web,
    Task,
    Skill,
    Goal,
    Chat,
    Todo,
    Design,
    Debug,
    SwitchCwd,
    Check,
    Lsp,
    Other,
}

impl ToolGroupAction {
    fn summary(self, count: usize) -> String {
        match self {
            Self::Read if count > 1 => format!("读取了 {count} 个文件"),
            Self::Read => "读取了文件".to_owned(),
            Self::Search if count > 1 => format!("搜索了 {count} 次"),
            Self::Search => "搜索了代码".to_owned(),
            Self::Edit => "编辑了文件".to_owned(),
            Self::Spec => "编写了规范文档".to_owned(),
            Self::Verify => "验证了界面功能".to_owned(),
            Self::Run if count > 1 => format!("运行了 {count} 条命令"),
            Self::Run => "运行了命令".to_owned(),
            Self::List => "列出了目录".to_owned(),
            Self::Web => "获取了网页".to_owned(),
            Self::Task => "委派了任务".to_owned(),
            Self::Skill => "执行了技能".to_owned(),
            Self::Goal => "更新了目标".to_owned(),
            Self::Chat => "读取了会话".to_owned(),
            Self::Todo => "更新了任务清单".to_owned(),
            Self::Design => "分析了界面".to_owned(),
            Self::Debug => "调整了调试模式".to_owned(),
            Self::SwitchCwd => "切换了项目目录".to_owned(),
            Self::Check => "检查了 ArkTS 代码".to_owned(),
            Self::Lsp => "查询了代码符号".to_owned(),
            Self::Other => "调用了工具".to_owned(),
        }
    }
}

fn tool_group_action(name: &str) -> ToolGroupAction {
    match normalize_tool_name(name).as_str() {
        "read" => ToolGroupAction::Read,
        "glob" | "grep" | "search" => ToolGroupAction::Search,
        "write" | "edit" | "apply_patch" | "patch" | "multiedit" | "planwrite" => {
            ToolGroupAction::Edit
        }
        "specwrite" => ToolGroupAction::Spec,
        "verifyui" | "getuiverificationrecord" => ToolGroupAction::Verify,
        "bash" | "terminal" | "shell" | "execute" | "run" | "command" => ToolGroupAction::Run,
        "list" => ToolGroupAction::List,
        "webfetch" | "websearch" => ToolGroupAction::Web,
        "task" => ToolGroupAction::Task,
        "skill" => ToolGroupAction::Skill,
        "updategoal" => ToolGroupAction::Goal,
        "listchatsessions" | "readchatsession" => ToolGroupAction::Chat,
        "todowrite" | "todo" => ToolGroupAction::Todo,
        "recognizeuicomponents" | "compareimages" | "uxtruncationcheck" => ToolGroupAction::Design,
        "arktsstaticcheck" => ToolGroupAction::Check,
        "debugexit" => ToolGroupAction::Debug,
        "switchcwd" => ToolGroupAction::SwitchCwd,
        "lsp" => ToolGroupAction::Lsp,
        _ => ToolGroupAction::Other,
    }
}

pub(super) fn tool_group_summary_text(names: &[&str], duration_ms: Option<u64>) -> String {
    let mut groups: Vec<(ToolGroupAction, usize)> = Vec::new();
    for name in names {
        let action = tool_group_action(name);
        if let Some((_, count)) = groups.iter_mut().find(|(existing, _)| *existing == action) {
            *count += 1;
        } else {
            groups.push((action, 1));
        }
    }
    let mut parts = groups
        .iter()
        .map(|(action, count)| action.summary(*count))
        .collect::<Vec<_>>();
    let mut summary = match parts.len() {
        0 => format!("已使用 {} 个工具", names.len()),
        1..=3 => parts.join(" · "),
        _ => {
            let head = parts.drain(..3).collect::<Vec<_>>().join(" · ");
            format!("{head} 等 {} 项", groups.len())
        }
    };
    if let Some(duration) = duration_ms.filter(|duration| *duration > 0) {
        summary.push_str(" · ");
        summary.push_str(&format_tool_duration(duration));
    }
    summary
}

pub(super) fn tool_web_url(name: &str, title: &str, detail: Option<&str>) -> Option<String> {
    let normalized: String = name
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    if normalized != "webfetch" {
        return None;
    }
    extract_http_url(title).or_else(|| detail.and_then(extract_http_url))
}

fn extract_http_url(text: &str) -> Option<String> {
    for (start, _) in text.match_indices("http") {
        let rest = &text[start..];
        if !(rest.starts_with("http://") || rest.starts_with("https://")) {
            continue;
        }
        let end = rest
            .find(|character: char| {
                character.is_whitespace()
                    || matches!(
                        character,
                        '"' | '\'' | '<' | '>' | '`' | '“' | '”' | '「' | '」'
                    )
            })
            .unwrap_or(rest.len());
        let candidate = trim_url_candidate(&rest[..end]);
        if let Ok(url) = url::Url::parse(candidate)
            && matches!(url.scheme(), "http" | "https")
        {
            return Some(url.to_string());
        }
    }
    None
}

fn trim_url_candidate(mut value: &str) -> &str {
    loop {
        let before = value.len();
        value = value.trim_end_matches(|character: char| {
            matches!(
                character,
                '.' | ',' | ';' | ':' | '!' | '?' | '。' | '，' | '；' | '：' | '！' | '？'
            )
        });
        if let Some(last) = value.chars().last() {
            let open = match last {
                ')' => Some('('),
                ']' => Some('['),
                '}' => Some('{'),
                _ => None,
            };
            if let Some(open) = open
                && value.matches(open).count() < value.matches(last).count()
            {
                value = &value[..value.len() - last.len_utf8()];
            }
        }
        if value.len() == before {
            break;
        }
    }
    value
}

fn slash_text(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn trim_path_punctuation(value: &str) -> &str {
    value.trim_matches(|c: char| {
        matches!(
            c,
            '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | ',' | ';' | ':'
        )
    })
}

fn strip_line_suffix(value: &str) -> &str {
    let mut candidate = value;
    for _ in 0..2 {
        let Some((head, tail)) = candidate.rsplit_once(':') else {
            break;
        };
        if tail.is_empty() || !tail.chars().all(|c| c.is_ascii_digit()) {
            break;
        }
        candidate = head;
    }
    candidate
}

fn path_tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split(|ch: char| {
        ch.is_whitespace()
            || matches!(
                ch,
                '`' | '"'
                    | '\''
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '<'
                    | '>'
                    | ','
                    | ';'
                    | '!'
                    | '?'
                    | '，'
                    | '。'
                    | '；'
                    | '：'
                    | '！'
                    | '？'
                    | '、'
                    | '（'
                    | '）'
                    | '【'
                    | '】'
                    | '「'
                    | '」'
                    | '『'
                    | '』'
                    | '《'
                    | '》'
                    | '“'
                    | '”'
                    | '‘'
                    | '’'
            )
    })
    .filter(|token| !token.is_empty())
}

fn resolve_workspace_file_candidate(
    token: &str,
    root_prefix: &str,
    entries: &[WorkspaceEntry],
) -> Option<PathBuf> {
    let without_suffix = strip_line_suffix(trim_path_punctuation(token));
    let candidate = trim_path_punctuation(without_suffix).replace('\\', "/");
    resolve_normalized_file_candidate(&candidate, root_prefix, entries).or_else(|| {
        candidate
            .strip_suffix('.')
            .and_then(|stripped| resolve_normalized_file_candidate(stripped, root_prefix, entries))
    })
}

fn resolve_normalized_file_candidate(
    candidate: &str,
    root_prefix: &str,
    entries: &[WorkspaceEntry],
) -> Option<PathBuf> {
    let candidate = candidate.strip_prefix("./").unwrap_or(candidate);
    let candidate = candidate.strip_prefix(root_prefix).unwrap_or(candidate);
    if candidate.is_empty()
        || candidate.starts_with('/')
        || candidate.split('/').any(|part| part == "..")
    {
        return None;
    }
    if let Some(entry) = entries.iter().find(|entry| {
        entry.kind == EntryKind::File && slash_text(&entry.relative_path) == candidate
    }) {
        return Some(entry.relative_path.clone());
    }
    let suffix = format!("/{candidate}");
    let mut matches = entries.iter().filter(|entry| {
        entry.kind == EntryKind::File && slash_text(&entry.relative_path).ends_with(&suffix)
    });
    if let Some(entry) = matches.next()
        && matches.next().is_none()
    {
        return Some(entry.relative_path.clone());
    }
    None
}

pub(super) fn workspace_file_references(
    text: &str,
    root: &Path,
    entries: &[WorkspaceEntry],
    limit: usize,
) -> Vec<PathBuf> {
    if limit == 0 {
        return Vec::new();
    }
    let root_text = slash_text(root);
    let root_prefix = format!("{}/", root_text.trim_end_matches('/'));
    let mut found = Vec::new();
    for token in path_tokens(text) {
        if !token.contains('/') && !token.contains('\\') && !token.contains('.') {
            continue;
        }
        if let Some(path) = resolve_workspace_file_candidate(token, &root_prefix, entries)
            && !found.contains(&path)
        {
            found.push(path);
            if found.len() >= limit {
                break;
            }
        }
    }
    found
}

pub(super) fn workspace_file_reference(
    text: &str,
    root: &Path,
    entries: &[WorkspaceEntry],
) -> Option<PathBuf> {
    workspace_file_references(text, root, entries, 1)
        .into_iter()
        .next()
}

pub(super) fn sanitize_terminal_output(raw: &str) -> String {
    let mut output = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\u{1b}' => skip_escape(&mut chars),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                output.push('\n');
            }
            '\u{8}' => {
                if output.chars().next_back().is_some_and(|last| last != '\n') {
                    output.pop();
                }
            }
            '\n' | '\t' => output.push(ch),
            ch if ch.is_control() => {}
            ch => output.push(ch),
        }
    }
    output.trim_end().to_owned()
}

fn skip_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    match chars.next() {
        Some('[') => {
            for ch in chars.by_ref() {
                if ('@'..='~').contains(&ch) {
                    break;
                }
            }
        }
        Some(']') => {
            while let Some(ch) = chars.next() {
                if ch == '\u{7}' {
                    break;
                }
                if ch == '\u{1b}' && chars.peek() == Some(&'\\') {
                    chars.next();
                    break;
                }
            }
        }
        Some(_) | None => {}
    }
}

pub(super) fn output_preview(detail: &str) -> (String, bool) {
    let count = detail.chars().count();
    if count <= TOOL_DETAIL_PREVIEW_CHARS {
        return (detail.to_owned(), false);
    }
    let mut preview: String = detail.chars().take(TOOL_DETAIL_PREVIEW_CHARS).collect();
    preview.push('\n');
    (preview, true)
}

pub(super) fn output_line_count(detail: &str) -> usize {
    if detail.is_empty() {
        0
    } else {
        detail.lines().count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_entry(path: &str) -> WorkspaceEntry {
        WorkspaceEntry {
            relative_path: PathBuf::from(path),
            depth: path.matches('/').count(),
            kind: EntryKind::File,
            language: None,
        }
    }

    #[test]
    fn workspace_file_reference_matches_quoted_paths_and_line_suffixes() {
        let root = Path::new("/tmp/demo");
        let entries = vec![
            file_entry("src/app.ts"),
            file_entry("src/other.ts"),
            WorkspaceEntry {
                relative_path: PathBuf::from("src"),
                depth: 0,
                kind: EntryKind::Directory,
                language: None,
            },
        ];
        assert_eq!(
            workspace_file_reference("Update `src/app.ts`, done", root, &entries),
            Some(PathBuf::from("src/app.ts"))
        );
        assert_eq!(
            workspace_file_reference("Read src/app.ts:42:7", root, &entries),
            Some(PathBuf::from("src/app.ts"))
        );
        assert_eq!(
            workspace_file_reference("Edit /tmp/demo/src/app.ts", root, &entries),
            Some(PathBuf::from("src/app.ts"))
        );
        assert_eq!(
            workspace_file_reference("Inspect src\\app.ts", root, &entries),
            Some(PathBuf::from("src/app.ts"))
        );
        assert_eq!(
            workspace_file_reference("Edit /other/src/app.ts", root, &entries),
            None
        );
        assert_eq!(
            workspace_file_reference("Inspect ../src/app.ts", root, &entries),
            None
        );
    }

    #[test]
    fn workspace_file_reference_accepts_unique_basenames_only() {
        let root = Path::new("/tmp/demo");
        let unique = vec![file_entry("src/app.ts"), file_entry("src/lib.ts")];
        assert_eq!(
            workspace_file_reference("Update app.ts", root, &unique),
            Some(PathBuf::from("src/app.ts"))
        );
        let ambiguous = vec![
            file_entry("src/app.ts"),
            file_entry("tests/app.ts"),
            file_entry("src/lib.ts"),
        ];
        assert_eq!(
            workspace_file_reference("Update app.ts", root, &ambiguous),
            None
        );
        assert_eq!(
            workspace_file_reference("Update tests/app.ts", root, &ambiguous),
            Some(PathBuf::from("tests/app.ts"))
        );
        assert_eq!(
            workspace_file_reference("cargo test --workspace", root, &ambiguous),
            None
        );
        assert_eq!(workspace_file_reference("src", root, &ambiguous), None);
    }

    #[test]
    fn workspace_file_references_collects_unique_paths_across_prose_and_markdown() {
        let root = Path::new("/tmp/demo");
        let entries = vec![
            file_entry("src/app.ts"),
            file_entry("src/lib.ts"),
            file_entry("tests/app.ts"),
            file_entry("docs/guide.md"),
        ];
        let message = "已修改 `src/app.ts:12:4`，并补充 [说明](docs/guide.md)。\
                       另外检查 src/lib.ts. 再次确认 src/app.ts 与 app.ts。";
        assert_eq!(
            workspace_file_references(message, root, &entries, 6),
            vec![
                PathBuf::from("src/app.ts"),
                PathBuf::from("docs/guide.md"),
                PathBuf::from("src/lib.ts"),
            ]
        );
        assert_eq!(
            workspace_file_references(message, root, &entries, 2),
            vec![PathBuf::from("src/app.ts"), PathBuf::from("docs/guide.md")]
        );
        assert!(workspace_file_references(message, root, &entries, 0).is_empty());
        assert!(
            workspace_file_references("请检查 src/app.ts 和 tests/app.ts", root, &entries, 6)
                .contains(&PathBuf::from("tests/app.ts"))
        );
        assert!(workspace_file_references("没有文件路径的普通回复", root, &entries, 6).is_empty());
    }

    #[test]
    fn sanitizes_terminal_escapes_and_carriage_returns() {
        let raw = "\u{1b}[31merror\u{1b}[0m\r\nline2\rline3\u{1b}]0;title\u{7}done\n";
        assert_eq!(sanitize_terminal_output(raw), "error\nline2\nline3done");
    }

    #[test]
    fn sanitizes_backspace_tabs_and_other_controls() {
        let raw = "abc\u{8}d\t\u{1b}\u{7}";
        assert_eq!(sanitize_terminal_output(raw), "abd");
        assert_eq!(sanitize_terminal_output("ab\u{8}"), "a");
        assert_eq!(sanitize_terminal_output("\u{8}"), "");
    }

    #[test]
    fn preview_truncates_on_character_boundary() {
        let detail = "汉".repeat(TOOL_DETAIL_PREVIEW_CHARS + 5);
        let (preview, truncated) = output_preview(&detail);
        assert!(truncated);
        assert_eq!(preview.chars().count(), TOOL_DETAIL_PREVIEW_CHARS + 1);
        assert!(preview.ends_with('\n'));

        let (full, truncated) = output_preview("short");
        assert_eq!(full, "short");
        assert!(!truncated);
    }

    #[test]
    fn output_line_count_counts_nonempty_output_lines() {
        assert_eq!(output_line_count(""), 0);
        assert_eq!(output_line_count("a\nb\n"), 2);
    }

    #[test]
    fn errors_start_expanded_and_manual_toggles_override_defaults() {
        let mut presentation = AiToolPresentation::default();
        assert!(presentation.expanded(0, "error"));
        assert!(!presentation.expanded(0, "completed"));
        assert!(presentation.toggle(0, "completed"));
        assert!(presentation.expanded(0, "completed"));
        assert!(!presentation.toggle(0, "completed"));
        assert!(!presentation.expanded(0, "completed"));
        assert!(!presentation.toggle(1, "error"));
        assert!(!presentation.expanded(1, "error"));
        assert!(!presentation.expanded(1, "completed"));
        presentation.clear();
        assert!(presentation.expanded(1, "error"));
    }

    #[test]
    fn reasoning_starts_expanded_while_streaming_and_can_be_pinned() {
        let mut presentation = AiToolPresentation::default();
        assert!(presentation.reasoning_expanded("main-0", true));
        assert!(!presentation.reasoning_expanded("main-0", false));
        assert!(!presentation.toggle_reasoning("main-0", true));
        assert!(!presentation.reasoning_expanded("main-0", true));
        assert!(!presentation.reasoning_expanded("main-0", false));
        assert!(presentation.toggle_reasoning("child-0", false));
        assert!(presentation.reasoning_expanded("child-0", false));
        presentation.clear();
        assert!(presentation.reasoning_expanded("child-0", true));
        assert!(!presentation.reasoning_expanded("child-0", false));
    }

    #[test]
    fn status_labels_cover_known_states() {
        assert_eq!(tool_status_label("completed"), "已完成");
        assert_eq!(tool_status_label("error"), "失败");
        assert_eq!(tool_status_label("running"), "运行中");
        assert_eq!(tool_status_label("pending"), "等待中");
        assert_eq!(tool_status_label("cancelled"), "已中断");
        assert_eq!(tool_status_label("custom"), "custom");
    }

    #[test]
    fn webfetch_tool_cards_expose_their_browser_url() {
        assert_eq!(
            tool_web_url(
                "webfetch",
                "https://example.com/docs (text/html; charset=utf-8)",
                None
            )
            .as_deref(),
            Some("https://example.com/docs")
        );
        assert_eq!(
            tool_web_url(
                "web_fetch",
                "https://en.wikipedia.org/wiki/Rust_(programming_language) (text/html)",
                None
            )
            .as_deref(),
            Some("https://en.wikipedia.org/wiki/Rust_(programming_language)")
        );
        assert_eq!(
            tool_web_url(
                "webfetch",
                "Fetching docs",
                Some("URL: https://example.com/guide).\n# Guide")
            )
            .as_deref(),
            Some("https://example.com/guide")
        );
        assert_eq!(
            tool_web_url("websearch", "https://example.com/docs", None),
            None
        );
        assert_eq!(tool_web_url("webfetch", "no url", Some("plain text")), None);
    }

    #[test]
    fn keyed_tool_panels_remember_their_own_expansion() {
        let mut presentation = AiToolPresentation::default();
        assert!(presentation.keyed_expanded("task-0-tool-1", "error"));
        assert!(!presentation.keyed_expanded("task-0-tool-1", "completed"));
        assert!(!presentation.keyed_expanded("task-0-tool-2", "completed"));
        assert!(presentation.toggle_keyed("task-0-tool-2", "completed"));
        assert!(presentation.keyed_expanded("task-0-tool-2", "completed"));
        assert!(!presentation.keyed_expanded("task-0-tool-1", "completed"));
        presentation.clear();
        assert!(!presentation.keyed_expanded("task-0-tool-2", "completed"));
    }

    #[test]
    fn compact_tool_groups_start_collapsed_and_remember_expansion() {
        let mut presentation = AiToolPresentation::default();
        assert!(!presentation.group_expanded("ai-tool-group-3"));
        assert!(presentation.toggle_group("ai-tool-group-3"));
        assert!(presentation.group_expanded("ai-tool-group-3"));
        assert!(!presentation.group_expanded("ai-tool-group-8"));
        assert!(!presentation.toggle_group("ai-tool-group-3"));
        assert!(!presentation.group_expanded("ai-tool-group-3"));
        presentation.toggle_group("ai-tool-group-3");
        presentation.clear();
        assert!(!presentation.group_expanded("ai-tool-group-3"));
    }

    #[test]
    fn tool_activity_lines_describe_shell_commands_and_durations() {
        assert_eq!(
            tool_activity_text(
                "bash",
                "completed",
                "Build",
                Some("cargo build -p deveco-rune --locked --offline"),
                Some(12_000),
            ),
            "已在 12s 内运行 cargo build -p deveco-rune --locked --offline"
        );
        assert_eq!(
            tool_activity_text(
                "bash",
                "completed",
                "List auth files",
                Some("ls -l /tmp/rune-auth-test-user\n/tmp/rune-auth-test-pass"),
                None,
            ),
            "已运行 ls -l /tmp/rune-auth-test-user /tmp/rune-auth-test-pass"
        );
        assert_eq!(
            tool_activity_text("bash", "running", "Test", Some("cargo test"), None),
            "正在运行 cargo test"
        );
        assert_eq!(
            tool_activity_text("bash", "error", "Build", Some("cargo build"), Some(2_000),),
            "运行失败 cargo build"
        );
        assert_eq!(
            tool_activity_text("list", "completed", "app-home", None, None),
            "已列出 app-home 中的文件"
        );
        assert_eq!(
            tool_activity_text("glob", "completed", "src", None, None),
            "已列出 src 中的文件"
        );
        assert_eq!(
            tool_activity_text("glob", "completed", "./packages/app", None, None),
            "已列出 packages/app 中的文件"
        );
        assert_eq!(
            tool_activity_text("glob", "completed", ".", None, None),
            "已列出工作区文件"
        );
        assert_eq!(
            tool_activity_text("glob", "completed", "glob", None, None),
            "已列出工作区文件"
        );
        assert_eq!(
            tool_activity_text("glob", "running", "src", None, None),
            "正在查找 src 中的文件"
        );
        assert_eq!(
            tool_activity_text("glob", "error", "src", None, None),
            "查找 src 中的文件失败"
        );
        assert_eq!(
            tool_activity_text("glob", "cancelled", "src", None, None),
            "查找 src 中的文件已中断"
        );
        assert_eq!(
            tool_activity_text("read", "completed", "src/lib.rs", None, None),
            "已读取 src/lib.rs"
        );
        assert_eq!(
            tool_activity_text("read", "completed", "读取 README.md", None, None),
            "已读取 README.md"
        );
        assert_eq!(
            tool_activity_text("read", "running", "读取 README.md", None, None),
            "正在读取 README.md"
        );
        assert_eq!(
            tool_activity_text("read", "error", "读取 README.md", None, None),
            "读取 README.md 失败"
        );
        assert_eq!(
            tool_activity_text("list", "completed", "列出 app-home 中的文件", None, None),
            "已列出 app-home 中的文件"
        );
        assert_eq!(
            tool_activity_text("edit", "completed", "Edit src/app.ts", None, None),
            "已编辑 src/app.ts"
        );
        assert_eq!(
            tool_activity_text("task", "completed", "检查渲染", None, Some(5_000)),
            "已委派 检查渲染"
        );
        assert_eq!(
            tool_activity_text("task", "cancelled", "检查渲染", None, Some(5_000)),
            "委派已中断 检查渲染"
        );
        assert_eq!(
            tool_activity_text("task", "completed", "委派 review 检查筛选边界", None, None),
            "已委派 review 检查筛选边界"
        );
        assert_eq!(
            tool_activity_text("task", "running", "委派 review 检查筛选边界", None, None),
            "正在委派 review 检查筛选边界"
        );
        assert_eq!(
            tool_activity_text(
                "task",
                "completed",
                "检查筛选边界 (@review subagent)",
                None,
                None
            ),
            "已委派 review 检查筛选边界"
        );
        assert_eq!(
            tool_activity_text(
                "task",
                "cancelled",
                "检查渲染 (@explore subagent)",
                None,
                None
            ),
            "委派已中断 explore 检查渲染"
        );
        assert_eq!(
            tool_activity_text("task", "completed", "task", None, None),
            "已委派子 Agent"
        );
        assert_eq!(
            tool_activity_text(
                "edit",
                "completed",
                "更新 packages/app/src/app/ai_library.rs",
                None,
                None
            ),
            "已更新 packages/app/src/app/ai_library.rs"
        );
        assert_eq!(
            tool_activity_text(
                "edit",
                "running",
                "更新 packages/app/src/app/ai_library.rs",
                None,
                None
            ),
            "正在更新 packages/app/src/app/ai_library.rs"
        );
        assert_eq!(
            tool_activity_text("bash", "cancelled", "Test", Some("cargo test"), None),
            "运行已中断 cargo test"
        );
        assert_eq!(
            tool_activity_text("read", "cancelled", "src/lib.rs", None, None),
            "读取已中断 src/lib.rs"
        );
        assert_eq!(
            tool_activity_text("read", "cancelled", "读取 README.md", None, None),
            "读取 README.md 已中断"
        );
        assert_eq!(
            tool_activity_text("read", "cancelled", "Read README.md", None, None),
            "已中断读取 README.md"
        );
        assert_eq!(
            tool_activity_text("custom_tool", "cancelled", "同步索引", None, None),
            "执行已中断 同步索引"
        );
    }

    #[test]
    fn tool_group_summary_describes_actions_and_then_duration() {
        assert_eq!(tool_group_summary_text(&[], None), "已使用 0 个工具");
        assert_eq!(
            tool_group_summary_text(&["read", "read", "read"], None),
            "读取了 3 个文件"
        );
        assert_eq!(
            tool_group_summary_text(&["bash", "bash", "grep"], Some(900)),
            "运行了 2 条命令 · 搜索了代码 · 900ms"
        );
        assert_eq!(
            tool_group_summary_text(&["edit", "read", "grep", "bash", "bash"], Some(12_300)),
            "编辑了文件 · 读取了文件 · 搜索了代码 等 4 项 · 12s"
        );
        assert_eq!(
            tool_group_summary_text(&["read", "grep"], Some(0)),
            "读取了文件 · 搜索了代码"
        );
        assert_eq!(
            tool_group_summary_text(&["read", "update_goal"], Some(300)),
            "读取了文件 · 更新了目标 · 300ms"
        );
    }

    #[test]
    fn goal_update_tool_reads_as_chinese_goal_state() {
        assert!(is_goal_update_tool("update_goal"));
        assert!(is_goal_update_tool("Update-Goal"));
        assert!(!is_goal_update_tool("goal"));
        assert_eq!(
            tool_activity_text("update_goal", "completed", "Goal complete", None, None),
            "目标已完成"
        );
        assert_eq!(
            tool_activity_text("update_goal", "completed", "Goal paused", None, None),
            "目标已暂停"
        );
        assert_eq!(
            tool_activity_text("update_goal", "completed", "Goal resumed", None, None),
            "目标已恢复"
        );
        assert_eq!(
            tool_activity_text("update_goal", "completed", "Goal cleared", None, None),
            "目标已清除"
        );
        assert_eq!(
            tool_activity_text("update_goal", "completed", "No active goal", None, None),
            "当前没有进行中的目标"
        );
        assert_eq!(
            tool_activity_text("update_goal", "completed", "some reason", None, None),
            "已更新目标"
        );
        assert_eq!(
            tool_activity_text("update_goal", "running", "update_goal", None, None),
            "正在更新目标"
        );
        assert_eq!(
            tool_activity_text("update_goal", "error", "update_goal", None, None),
            "更新目标失败"
        );
        assert_eq!(
            tool_activity_text("update_goal", "cancelled", "Goal complete", None, None),
            "目标更新已中断"
        );
    }

    #[test]
    fn skill_and_question_tools_read_as_chinese_activity() {
        assert_eq!(
            tool_activity_text("skill", "completed", "Loaded skill: pdf", None, None),
            "已加载技能 pdf"
        );
        assert_eq!(
            tool_activity_text("skill", "completed", "loaded skill:  文档处理 ", None, None),
            "已加载技能 文档处理"
        );
        assert_eq!(
            tool_activity_text("skill", "completed", "生成文档", None, None),
            "已加载技能 生成文档"
        );
        assert_eq!(
            tool_activity_text("skill", "completed", "skill", None, None),
            "已加载技能"
        );
        assert_eq!(
            tool_activity_text("skill", "running", "skill", None, None),
            "正在加载技能"
        );
        assert_eq!(
            tool_activity_text("skill", "error", "skill", None, None),
            "加载技能失败"
        );
        assert_eq!(
            tool_activity_text("skill", "cancelled", "Loaded skill: pdf", None, None),
            "技能加载已中断 pdf"
        );
        assert_eq!(
            tool_activity_text("question", "completed", "Asked 2 questions", None, None),
            "已收到 2 个问题的回答"
        );
        assert_eq!(
            tool_activity_text("question", "completed", "Asked 1 question", None, None),
            "已收到 1 个问题的回答"
        );
        assert_eq!(
            tool_activity_text(
                "question",
                "completed",
                "No answer within 30 minutes",
                None,
                None
            ),
            "等待回答超时（30 分钟）"
        );
        assert_eq!(
            tool_activity_text("question", "running", "question", None, None),
            "正在等待你的回答"
        );
        assert_eq!(
            tool_activity_text("question", "pending", "question", None, None),
            "准备向你提问"
        );
        assert_eq!(
            tool_activity_text("question", "error", "question", None, None),
            "提问失败"
        );
        assert_eq!(
            tool_activity_text("question", "cancelled", "question", None, None),
            "提问已取消"
        );
    }

    #[test]
    fn remaining_upstream_tools_read_as_chinese_activity() {
        assert_eq!(
            tool_activity_text("debug_exit", "completed", "Exited debug mode", None, None),
            "已退出调试模式"
        );
        assert_eq!(
            tool_activity_text(
                "debug_exit",
                "completed",
                "Debug mode unchanged",
                None,
                None
            ),
            "调试模式保持不变"
        );
        assert_eq!(
            tool_activity_text("debug_exit", "completed", "Debug exit deferred", None, None),
            "稍后再退出调试模式"
        );
        assert_eq!(
            tool_activity_text(
                "debug_exit",
                "completed",
                "Debug mode already inactive",
                None,
                None
            ),
            "调试模式已关闭"
        );
        assert_eq!(
            tool_activity_text("debug_exit", "running", "debug_exit", None, None),
            "正在退出调试模式"
        );
        assert_eq!(
            tool_activity_text("debug_exit", "cancelled", "debug_exit", None, None),
            "退出调试模式已中断"
        );

        assert_eq!(
            tool_activity_text(
                "list_chat_sessions",
                "completed",
                "3 chat session(s)",
                None,
                None
            ),
            "已列出 3 个会话"
        );
        assert_eq!(
            tool_activity_text(
                "list_chat_sessions",
                "completed",
                "0 chat session(s)",
                None,
                None
            ),
            "没有找到会话"
        );
        assert_eq!(
            tool_activity_text(
                "list_chat_sessions",
                "running",
                "list_chat_sessions",
                None,
                None
            ),
            "正在列出会话"
        );
        assert_eq!(
            tool_activity_text("read_chat_session", "completed", "你好", None, None),
            "已读取会话 你好"
        );
        assert_eq!(
            tool_activity_text(
                "read_chat_session",
                "completed",
                "Session not found",
                None,
                None
            ),
            "未找到会话"
        );
        assert_eq!(
            tool_activity_text(
                "read_chat_session",
                "running",
                "read_chat_session",
                None,
                None
            ),
            "正在读取会话"
        );
        assert_eq!(
            tool_activity_text("invalid", "completed", "Invalid Tool", None, None),
            "工具调用无效"
        );
        assert_eq!(
            tool_activity_text(
                "recognize_ui_components",
                "completed",
                "UI component recognition: out/screen.json",
                None,
                None
            ),
            "已识别界面组件 out/screen.json"
        );
        assert_eq!(
            tool_activity_text(
                "recognize_ui_components",
                "completed",
                "UI component recognition unavailable",
                None,
                None
            ),
            "界面组件识别不可用"
        );
        assert_eq!(
            tool_activity_text(
                "recognize_ui_components",
                "completed",
                "UI component recognition failed",
                None,
                None
            ),
            "界面组件识别失败"
        );
        assert_eq!(
            tool_activity_text(
                "recognize_ui_components",
                "running",
                "recognize_ui_components",
                None,
                None
            ),
            "正在识别界面组件"
        );
        assert_eq!(
            tool_activity_text(
                "compare_images",
                "completed",
                "Image comparison",
                None,
                None
            ),
            "已完成图片对比"
        );
        assert_eq!(
            tool_activity_text(
                "compare_images",
                "completed",
                "Image comparison unavailable",
                None,
                None
            ),
            "图片对比不可用"
        );
        assert_eq!(
            tool_activity_text(
                "compare_images",
                "completed",
                "Image comparison failed",
                None,
                None
            ),
            "图片对比失败"
        );
        assert_eq!(
            tool_activity_text("compare_images", "running", "compare_images", None, None),
            "正在对比图片"
        );
        assert_eq!(
            tool_activity_text("todowrite", "completed", "2 todos", None, None),
            "已更新任务清单（2 项待办）"
        );
        assert_eq!(
            tool_activity_text("todowrite", "completed", "0 todos", None, None),
            "任务清单已全部完成"
        );
        assert_eq!(
            tool_activity_text("todowrite", "running", "todowrite", None, None),
            "正在更新任务清单"
        );
        assert_eq!(
            tool_activity_text(
                "lsp",
                "completed",
                "goToDefinition src/main.rs:10:2",
                None,
                None
            ),
            "已查找定义 src/main.rs:10:2"
        );
        assert_eq!(
            tool_activity_text(
                "lsp",
                "running",
                "findReferences src/lib.rs:1:1",
                None,
                None
            ),
            "正在查找引用 src/lib.rs:1:1"
        );
        assert_eq!(
            tool_activity_text("lsp", "error", "hover src/lib.rs:2:3", None, None),
            "读取悬停信息失败 src/lib.rs:2:3"
        );
        assert_eq!(
            tool_activity_text("lsp", "completed", "unknownOperation", None, None),
            "已查询代码符号"
        );
        assert_eq!(
            tool_activity_text(
                "websearch",
                "completed",
                "Exa Web Search: rust async",
                None,
                None
            ),
            "已联网搜索 rust async（Exa）"
        );
        assert_eq!(
            tool_activity_text(
                "websearch",
                "completed",
                "Parallel Web Search: rust async",
                None,
                None
            ),
            "已联网搜索 rust async（Parallel）"
        );
        assert_eq!(
            tool_activity_text(
                "websearch",
                "completed",
                "Web Search: rust async",
                None,
                None
            ),
            "已联网搜索 rust async"
        );
        assert_eq!(
            tool_activity_text(
                "websearch",
                "running",
                "Exa Web Search: rust async",
                None,
                None
            ),
            "正在联网搜索 rust async（Exa）"
        );
        assert_eq!(
            tool_activity_text(
                "websearch",
                "error",
                "Exa Web Search: rust async",
                None,
                None
            ),
            "联网搜索失败"
        );
        assert_eq!(
            tool_activity_text("websearch", "completed", "rust async", None, None),
            "已联网搜索 rust async"
        );
    }

    #[test]
    fn new_tool_groups_summarize_in_chinese() {
        assert_eq!(
            tool_group_summary_text(&["read_chat_session", "todowrite"], None),
            "读取了会话 · 更新了任务清单"
        );
        assert_eq!(
            tool_group_summary_text(&["compare_images", "debug_exit", "lsp"], None),
            "分析了界面 · 调整了调试模式 · 查询了代码符号"
        );
    }

    #[test]
    fn apply_patch_summaries_are_readable_chinese() {
        assert_eq!(
            tool_activity_text(
                "apply_patch",
                "completed",
                "Success. Updated the following files:\nM src/settings_panel.rs",
                None,
                None
            ),
            "已修改 src/settings_panel.rs"
        );
        assert_eq!(
            tool_activity_text(
                "apply_patch",
                "completed",
                "Success. Updated the following files:\nA src/new_module.rs",
                None,
                None
            ),
            "已新增 src/new_module.rs"
        );
        assert_eq!(
            tool_activity_text(
                "apply_patch",
                "completed",
                "Success. Updated the following files:\nD src/legacy.rs",
                None,
                None
            ),
            "已删除 src/legacy.rs"
        );
        assert_eq!(
            tool_activity_text(
                "apply_patch",
                "completed",
                "Success. Updated the following files:\nA src/a.rs\nM src/b.rs\n\nLSP errors detected in src/b.rs, please fix:\nerror[1]: boom",
                None,
                None
            ),
            "已编辑 2 个文件（检测到诊断错误）"
        );
        assert_eq!(
            tool_activity_text(
                "apply_patch",
                "completed",
                "Success. Updated the following files:\nA src/a.rs\nM src/b.rs\nD src/c.rs",
                None,
                None
            ),
            "已编辑 3 个文件"
        );
        assert_eq!(
            tool_activity_text(
                "apply_patch",
                "completed",
                "Success. Updated the following files:\n\nLSP errors detected, please fix:",
                None,
                None
            ),
            "已应用补丁（检测到诊断错误）"
        );
        assert_eq!(
            tool_activity_text(
                "apply_patch",
                "completed",
                "Success. Updated the following files:\n",
                None,
                None
            ),
            "已更新文件"
        );
        assert_eq!(
            tool_activity_text("apply_patch", "completed", "src/main.rs", None, None),
            "已编辑 src/main.rs"
        );
        assert_eq!(
            tool_activity_text("apply_patch", "completed", "apply_patch", None, None),
            "已编辑文件"
        );
        assert_eq!(
            tool_activity_text("apply_patch", "running", "apply_patch", None, None),
            "正在应用补丁"
        );
        assert_eq!(
            tool_activity_text("apply_patch", "cancelled", "apply_patch", None, None),
            "应用补丁已中断"
        );
        assert_eq!(
            tool_activity_text("apply_patch", "error", "apply_patch", None, None),
            "应用补丁失败"
        );
    }

    #[test]
    fn tool_duration_labels_stay_compact() {
        assert_eq!(format_tool_duration(420), "420ms");
        assert_eq!(format_tool_duration(1_500), "1.5s");
        assert_eq!(format_tool_duration(12_000), "12s");
        assert_eq!(format_tool_duration(68_000), "1m 8s");
        assert_eq!(format_tool_duration(3_600_000), "1h");
        assert_eq!(format_tool_duration(3_900_000), "1h 5m");
    }

    #[test]
    fn plan_tools_report_mode_switches_and_plan_writes() {
        assert_eq!(
            tool_activity_text("plan_write", "running", "Plan Written", None, None),
            "正在写入计划文件"
        );
        assert_eq!(
            tool_activity_text("plan_write", "completed", "Plan Written", None, None),
            "已写入计划文件"
        );
        assert_eq!(
            tool_activity_text("plan_enter", "completed", "Enter plan mode", None, None),
            "已切换到 Plan 模式"
        );
        assert_eq!(
            tool_activity_text(
                "plan_exit",
                "completed",
                "Plan ready for approval",
                None,
                None
            ),
            "计划已就绪，等待批准"
        );
    }

    #[test]
    fn switch_cwd_reports_the_target_project_directory() {
        assert_eq!(
            tool_activity_text("switch_cwd", "running", "/tmp/demo", None, None),
            "正在切换项目目录"
        );
        assert_eq!(
            tool_activity_text("switch_cwd", "completed", "/tmp/demo", None, None),
            "已切换项目目录到 /tmp/demo"
        );
        assert_eq!(
            tool_activity_text(
                "switch_cwd",
                "completed",
                "Switch project context",
                None,
                None
            ),
            "已切换项目目录"
        );
        assert_eq!(
            tool_activity_text("switch_cwd", "error", "/tmp/demo", None, None),
            "切换项目目录失败"
        );
    }
}
