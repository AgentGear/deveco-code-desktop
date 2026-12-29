use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use deveco_agent::{AgentPrompt, AgentUpdate, fresh_message_id};
use deveco_core::{GitChange, GitStatus, git_diff_paths};
use rune::TextEdit;

use super::App;
use super::ai_code_blocks::parse_fenced_code_blocks;

const MAX_COMMIT_DIFF_BYTES: usize = 48 * 1024;
const MAX_COMMIT_MESSAGE_BYTES: usize = 4 * 1024;
const MAX_COMMIT_SUBJECT_CHARS: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StagedCommitInput {
    paths: Vec<String>,
    patch: String,
    truncated: bool,
    binary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CommitMessageResponse {
    request_id: String,
    session_id: Option<String>,
    active_part: Option<String>,
    text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CommitMessagePhase {
    Idle,
    Waiting(CommitMessageResponse),
    Ready { suggestion: String, applied: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AgentCommitState {
    draft_at_start: String,
    staged_signature: String,
    patch_fingerprint: u64,
    pub(super) phase: CommitMessagePhase,
    pub(super) error: Option<String>,
}

enum CommitMessageObservation {
    Ignored,
    Handled,
    Completed {
        session_id: String,
        response: String,
    },
    Failed {
        session_id: Option<String>,
        message: String,
    },
}

pub(super) fn collect_staged_commit_input(status: &GitStatus) -> Result<StagedCommitInput, String> {
    let staged = status
        .changes
        .iter()
        .filter(|change| change.staged)
        .collect::<Vec<_>>();
    if staged.is_empty() {
        return Err("暂存区为空，请先暂存更改".to_owned());
    }
    let diff_paths = staged_diff_paths(&staged);
    let display_paths = staged
        .iter()
        .map(|change| commit_path_label(change))
        .collect::<Vec<_>>();
    let patch = git_diff_paths(&status.repo_root, &diff_paths, true)
        .map_err(|error| format!("读取暂存差异失败：{error}"))?;
    if patch.trim().is_empty() {
        return Err("暂存区没有可读取的文本差异".to_owned());
    }
    let binary = patch
        .lines()
        .any(|line| line.starts_with("Binary files ") || line.starts_with("GIT binary patch"));
    let (patch, truncated) = clip_commit_diff(&patch, MAX_COMMIT_DIFF_BYTES);
    Ok(StagedCommitInput {
        paths: display_paths,
        patch,
        truncated,
        binary,
    })
}

fn staged_diff_paths(staged: &[&GitChange]) -> Vec<String> {
    let mut paths = Vec::new();
    for change in staged {
        if let Some(original) = change.original_path.as_deref()
            && !paths.iter().any(|path| path == original)
        {
            paths.push(original.to_owned());
        }
        if !paths.iter().any(|path| path == &change.path) {
            paths.push(change.path.clone());
        }
    }
    paths
}

fn commit_path_label(change: &GitChange) -> String {
    let status = change.kind.code();
    match change.original_path.as_deref() {
        Some(original) => format!("{status} {original} -> {}", change.path),
        None => format!("{status} {}", change.path),
    }
}

fn clip_commit_diff(patch: &str, max_bytes: usize) -> (String, bool) {
    if patch.len() <= max_bytes {
        return (patch.to_owned(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !patch.is_char_boundary(end) {
        end -= 1;
    }
    let slice = &patch[..end];
    let clipped_end = slice
        .rfind('\n')
        .filter(|index| *index > 0)
        .unwrap_or(slice.len());
    let mut clipped = patch[..clipped_end].to_owned();
    clipped.push_str(&format!(
        "\n[... 暂存差异超过 {} KiB，已截断，仅保留前部分内容。]\n",
        MAX_COMMIT_DIFF_BYTES / 1024
    ));
    (clipped, true)
}

pub(super) fn build_commit_message_prompt(input: &StagedCommitInput) -> String {
    let files = input.paths.join("\n- ");
    let truncation_note = if input.truncated {
        "\n注意：由于长度限制，<staged_diff> 已截断，仅包含部分暂存差异。请仅根据可见内容总结，不要猜测未显示的部分。\n"
    } else {
        ""
    };
    let binary_note = if input.binary {
        "\n注意：暂存区包含二进制文件或未展开的差异，请谨慎概括，不要虚构具体实现细节。\n"
    } else {
        ""
    };
    format!(
        "你是 DevEco Code Desktop IDE 的 Git 提交信息生成助手。请严格根据 <staged_diff> 中的暂存区差异，为本次提交生成一条简洁、准确的提交信息。\n\
\n\
输出要求：\n\
1. 只输出一条单行 Conventional Commit 风格的提交信息，格式为 type(scope): 摘要；scope 可省略，type 使用 feat/fix/refactor/docs/test/chore/perf/build/ci/style/revert 等。\n\
2. 摘要优先使用中文，准确说明最重要的改动；不要包含句号、引号、Markdown、代码围栏、解释、前缀说明、命令或多个候选。\n\
3. 只依据 <staged_diff>，不要虚构未出现的文件、接口、测试或功能。\n\
4. 总长度尽量不超过 72 个字符（中文不超过 40 个汉字）。\n\
\n\
暂存文件（{count} 项）：\n- {files}\n{truncation_note}{binary_note}\n\
<staged_diff>\n{patch}\n</staged_diff>",
        count = input.paths.len(),
        patch = input.patch,
    )
}

pub(super) fn parse_commit_message_response(response: &str) -> Result<String, String> {
    if response.trim().is_empty() {
        return Err("AI 返回了空响应，请重试".to_owned());
    }
    let blocks = parse_fenced_code_blocks(response);
    let contains_fence = response.lines().any(|line| {
        let line = line.trim_start();
        line.starts_with("```") || line.starts_with("~~~")
    });
    if blocks.is_empty() && contains_fence {
        return Err("AI 返回的代码围栏不完整或为空，请重试".to_owned());
    }
    let body = blocks
        .into_iter()
        .next()
        .map(|block| block.code)
        .unwrap_or_else(|| response.to_owned());
    let mut first_non_empty = None;
    let mut conventional = None;
    for line in body.lines() {
        let Some(cleaned) = clean_commit_line(line) else {
            continue;
        };
        if conventional.is_none() && looks_like_conventional_commit(&cleaned) {
            conventional = Some(cleaned.clone());
        }
        if first_non_empty.is_none() {
            first_non_empty = Some(cleaned);
        }
    }
    let mut candidate = conventional
        .or(first_non_empty)
        .ok_or_else(|| "AI 返回了空的提交信息，请重试".to_owned())?;
    if candidate.len() > MAX_COMMIT_MESSAGE_BYTES {
        return Err(format!(
            "AI 返回了 {} KB 提交信息，超过 {} KB 上限",
            candidate.len().div_ceil(1024),
            MAX_COMMIT_MESSAGE_BYTES / 1024
        ));
    }
    normalize_conventional_colon(&mut candidate);
    let clipped = clip_commit_subject(&candidate);
    if clipped.is_empty() {
        return Err("AI 返回了空的提交信息，请重试".to_owned());
    }
    if clipped.ends_with(':') || clipped.ends_with('：') {
        let prefix = clipped.trim_end_matches([':', '：']);
        if is_known_conventional_prefix(prefix) {
            return Err("AI 返回的提交信息缺少摘要，请重试".to_owned());
        }
    }
    Ok(clipped)
}

fn clean_commit_line(raw: &str) -> Option<String> {
    let mut line = raw.trim();
    if line.is_empty() || line.starts_with("```") || line.starts_with("~~~") {
        return None;
    }
    for _ in 0..4 {
        let before = line;
        line = strip_list_marker(line).unwrap_or(line).trim();
        line = strip_surrounding_wrappers(line).unwrap_or(line).trim();
        line = strip_commit_label(line).unwrap_or(line).trim();
        if line == before {
            break;
        }
    }
    if line.is_empty() || line.starts_with("```") || line.starts_with("~~~") {
        None
    } else {
        Some(line.to_owned())
    }
}

fn strip_list_marker(line: &str) -> Option<&str> {
    for marker in ["> ", "- ", "* ", "• "] {
        if let Some(rest) = line.strip_prefix(marker) {
            return Some(rest);
        }
    }
    if let Some(rest) = line.strip_prefix('>') {
        return Some(rest);
    }
    let bytes = line.as_bytes();
    let digits = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if (1..=3).contains(&digits)
        && bytes.len() > digits + 1
        && matches!(bytes[digits], b'.' | b')')
        && bytes[digits + 1].is_ascii_whitespace()
    {
        return Some(&line[digits + 1..]);
    }
    None
}

fn strip_surrounding_wrappers(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    for (open, close) in [
        ("**", "**"),
        ("__", "__"),
        ("`", "`"),
        ("\"", "\""),
        ("'", "'"),
        ("“", "”"),
        ("‘", "’"),
        ("「", "」"),
    ] {
        if trimmed.len() >= open.len() + close.len()
            && trimmed.starts_with(open)
            && trimmed.ends_with(close)
        {
            let inner = &trimmed[open.len()..trimmed.len() - close.len()];
            let inner = inner.trim();
            if !inner.is_empty() {
                return Some(inner);
            }
        }
    }
    None
}

fn strip_commit_label(line: &str) -> Option<&str> {
    for label in [
        "here is a commit message",
        "here's a commit message",
        "here is the commit message",
        "suggested commit message",
        "conventional commit message",
        "generated commit message",
        "commit message",
        "commit msg",
        "message",
        "以下是建议的提交信息",
        "以下是提交信息",
        "提交信息如下",
        "提交信息",
        "提交说明",
        "建议提交信息",
        "建议的提交信息",
        "推荐提交信息",
        "生成的提交信息",
    ] {
        if line.len() <= label.len() || !line.is_char_boundary(label.len()) {
            continue;
        }
        let (prefix, rest) = line.split_at(label.len());
        if !prefix.eq_ignore_ascii_case(label) {
            continue;
        }
        let rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix(':').or_else(|| rest.strip_prefix('：')) {
            let cleaned = after.trim();
            if !cleaned.is_empty() {
                return Some(cleaned);
            }
        }
    }
    None
}

fn looks_like_conventional_commit(line: &str) -> bool {
    let Some((prefix, description)) = line.split_once(':').or_else(|| line.split_once('：'))
    else {
        return false;
    };
    !description.trim().is_empty() && is_known_conventional_prefix(prefix)
}

fn is_known_conventional_prefix(prefix: &str) -> bool {
    let prefix = prefix.trim();
    let prefix = prefix.strip_suffix('!').unwrap_or(prefix);
    let (kind, scope) = match prefix.split_once('(') {
        Some((kind, scope)) => match scope.strip_suffix(')') {
            Some(scope) => (kind.trim(), Some(scope.trim())),
            None => return false,
        },
        None => (prefix, None),
    };
    if scope.is_some_and(|scope| scope.is_empty() || scope.contains(['(', ')'])) {
        return false;
    }
    matches!(
        kind.to_ascii_lowercase().as_str(),
        "feat"
            | "fix"
            | "docs"
            | "style"
            | "refactor"
            | "perf"
            | "test"
            | "build"
            | "ci"
            | "chore"
            | "revert"
    )
}

fn normalize_conventional_colon(line: &mut String) {
    if !looks_like_conventional_commit(line) {
        return;
    }
    if let Some((prefix, rest)) = line.split_once('：') {
        *line = format!("{}: {}", prefix.trim(), rest.trim());
    } else if let Some((prefix, rest)) = line.split_once(':') {
        *line = format!("{}: {}", prefix.trim(), rest.trim());
    }
}

fn clip_commit_subject(line: &str) -> String {
    let cleaned = line.trim().trim_end_matches(['。', '.']).trim();
    if cleaned.chars().count() <= MAX_COMMIT_SUBJECT_CHARS {
        return cleaned.to_owned();
    }
    let mut truncated = cleaned
        .chars()
        .take(MAX_COMMIT_SUBJECT_CHARS.saturating_sub(1))
        .collect::<String>();
    truncated = truncated.trim_end().to_owned();
    truncated.push('…');
    truncated
}

fn staged_signature(status: &GitStatus) -> String {
    let mut items = status
        .changes
        .iter()
        .filter(|change| change.staged)
        .map(|change| {
            format!(
                "{}\0{}\0{}",
                change.path,
                change.original_path.as_deref().unwrap_or_default(),
                change.kind.code()
            )
        })
        .collect::<Vec<_>>();
    items.sort();
    format!("{}\0{}", status.repo_root.display(), items.join("\u{1f}"))
}

fn fingerprint_commit_input(input: &StagedCommitInput) -> u64 {
    let mut hasher = DefaultHasher::new();
    input.paths.hash(&mut hasher);
    input.patch.hash(&mut hasher);
    input.truncated.hash(&mut hasher);
    input.binary.hash(&mut hasher);
    hasher.finish()
}

fn apply_commit_suggestion_decision(
    draft: &mut TextEdit,
    draft_at_start: &str,
    suggestion: String,
) -> bool {
    if draft.text == draft_at_start {
        draft.replace_text(&suggestion);
        true
    } else {
        false
    }
}

impl App {
    pub(super) fn generate_git_commit_message(&mut self) {
        if self
            .agent_commit
            .as_ref()
            .is_some_and(|state| matches!(state.phase, CommitMessagePhase::Waiting(_)))
        {
            return;
        }
        let Some(status) = self.git_status.as_ref() else {
            self.notice = Some("当前工作区不是 Git 仓库，无法生成提交信息".to_owned());
            return;
        };
        if status.staged_count() == 0 {
            self.agent_commit = None;
            self.notice = Some("暂存区为空，请先暂存更改".to_owned());
            return;
        }
        let input = match collect_staged_commit_input(status) {
            Ok(input) => input,
            Err(message) => {
                self.fail_agent_commit(message);
                return;
            }
        };
        let request = build_commit_message_prompt(&input);
        let request_id = format!("commit-{}", fresh_message_id());
        self.release_agent_commit_session();
        self.agent_commit = Some(AgentCommitState {
            draft_at_start: self.git_message.text.clone(),
            staged_signature: staged_signature(status),
            patch_fingerprint: fingerprint_commit_input(&input),
            phase: CommitMessagePhase::Waiting(CommitMessageResponse {
                request_id: request_id.clone(),
                session_id: None,
                active_part: None,
                text: String::new(),
            }),
            error: None,
        });
        self.agent
            .start_commit_message(request_id, AgentPrompt::new(request));
        self.notice = Some("AI 正在根据暂存区生成提交信息…".to_owned());
    }

    pub(super) fn cancel_git_commit_message(&mut self) {
        let had_waiting = self
            .agent_commit
            .as_ref()
            .is_some_and(|state| matches!(state.phase, CommitMessagePhase::Waiting(_)));
        self.release_agent_commit_session();
        self.agent_commit = None;
        if had_waiting {
            self.notice = Some("已取消 AI 提交信息生成".to_owned());
        }
    }

    pub(super) fn apply_agent_commit_suggestion(&mut self) {
        let Some(state) = self.agent_commit.as_ref() else {
            return;
        };
        let CommitMessagePhase::Ready { suggestion, .. } = &state.phase else {
            return;
        };
        let suggestion = suggestion.clone();
        self.git_message.replace_text(&suggestion);
        if let Some(state) = self.agent_commit.as_mut()
            && let CommitMessagePhase::Ready { applied, .. } = &mut state.phase
        {
            *applied = true;
        }
        self.notice = Some("已将 AI 建议填入提交信息，可继续编辑".to_owned());
    }

    pub(super) fn dismiss_agent_commit_suggestion(&mut self) {
        if self
            .agent_commit
            .as_ref()
            .is_some_and(|state| matches!(state.phase, CommitMessagePhase::Ready { .. }))
        {
            self.agent_commit = None;
            self.notice = Some("已忽略 AI 提交信息建议".to_owned());
        }
    }

    pub(super) fn route_agent_commit_update(&mut self, update: &AgentUpdate) -> bool {
        if matches!(update, AgentUpdate::Stopped)
            && self
                .agent_commit
                .as_ref()
                .is_some_and(|state| matches!(state.phase, CommitMessagePhase::Waiting(_)))
        {
            self.fail_agent_commit("deveco-code 服务已停止，未生成提交信息");
            return false;
        }
        let Some(state) = self.agent_commit.as_mut() else {
            return false;
        };
        match observe_commit_message_update(state, update) {
            CommitMessageObservation::Ignored => false,
            CommitMessageObservation::Handled => true,
            CommitMessageObservation::Completed {
                session_id,
                response,
            } => {
                self.agent.finish_commit_message(session_id);
                self.finish_agent_commit_response(response);
                true
            }
            CommitMessageObservation::Failed {
                session_id,
                message,
            } => {
                if let Some(session_id) = session_id {
                    self.agent.finish_commit_message(session_id);
                }
                self.fail_agent_commit(message);
                true
            }
        }
    }

    pub(super) fn sync_agent_commit_with_git(&mut self) {
        let Some(state) = self.agent_commit.as_ref() else {
            return;
        };
        let current = self
            .git_status
            .as_ref()
            .map(staged_signature)
            .unwrap_or_default();
        if state.staged_signature == current {
            return;
        }
        let was_waiting = matches!(state.phase, CommitMessagePhase::Waiting(_));
        if was_waiting {
            self.release_agent_commit_session();
            self.notice = Some("暂存区已变化，已取消 AI 提交信息生成".to_owned());
        }
        self.agent_commit = None;
    }

    pub(super) fn reset_agent_commit(&mut self) {
        self.release_agent_commit_session();
        self.agent_commit = None;
    }

    fn release_agent_commit_session(&self) {
        if let Some(CommitMessagePhase::Waiting(response)) =
            self.agent_commit.as_ref().map(|state| &state.phase)
            && let Some(session_id) = &response.session_id
        {
            self.agent.finish_commit_message(session_id.clone());
        }
    }

    fn fail_agent_commit(&mut self, message: impl Into<String>) {
        let message = message.into();
        if let Some(state) = self.agent_commit.as_mut() {
            state.phase = CommitMessagePhase::Idle;
            state.error = Some(message.clone());
        } else {
            self.agent_commit = Some(AgentCommitState {
                draft_at_start: self.git_message.text.clone(),
                staged_signature: self
                    .git_status
                    .as_ref()
                    .map(staged_signature)
                    .unwrap_or_default(),
                patch_fingerprint: 0,
                phase: CommitMessagePhase::Idle,
                error: Some(message.clone()),
            });
        }
        self.notice = Some(message);
    }

    fn finish_agent_commit_response(&mut self, response: String) {
        let suggestion = match parse_commit_message_response(&response) {
            Ok(suggestion) => suggestion,
            Err(message) => {
                self.fail_agent_commit(message);
                return;
            }
        };
        let Some(state) = self.agent_commit.as_ref() else {
            return;
        };
        let draft_at_start = state.draft_at_start.clone();
        let expected_fingerprint = state.patch_fingerprint;
        let Some(status) = self.git_status.as_ref() else {
            self.fail_agent_commit("当前工作区不是 Git 仓库，无法生成提交信息");
            return;
        };
        let current = match collect_staged_commit_input(status) {
            Ok(input) => input,
            Err(message) => {
                self.fail_agent_commit(message);
                return;
            }
        };
        if fingerprint_commit_input(&current) != expected_fingerprint {
            self.fail_agent_commit("暂存区已变化，请重新生成提交信息");
            return;
        }
        let applied = apply_commit_suggestion_decision(
            &mut self.git_message,
            &draft_at_start,
            suggestion.clone(),
        );
        if let Some(state) = self.agent_commit.as_mut() {
            state.error = None;
            state.phase = CommitMessagePhase::Ready {
                suggestion,
                applied,
            };
        }
        self.notice = Some(if applied {
            "AI 已生成并填入提交信息，可继续编辑后手动提交".to_owned()
        } else {
            "AI 已生成提交信息建议；检测到草稿已编辑，未自动覆盖".to_owned()
        });
    }
}

fn observe_commit_message_update(
    state: &mut AgentCommitState,
    update: &AgentUpdate,
) -> CommitMessageObservation {
    match update {
        AgentUpdate::CommitMessageStarted {
            request_id,
            session_id,
        } => {
            let CommitMessagePhase::Waiting(response) = &mut state.phase else {
                return CommitMessageObservation::Ignored;
            };
            if response.request_id != *request_id {
                return CommitMessageObservation::Ignored;
            }
            response.session_id = Some(session_id.clone());
            CommitMessageObservation::Handled
        }
        AgentUpdate::CommitMessageAccepted { request_id } => {
            let CommitMessagePhase::Waiting(response) = &state.phase else {
                return CommitMessageObservation::Ignored;
            };
            if response.request_id == *request_id {
                CommitMessageObservation::Handled
            } else {
                CommitMessageObservation::Ignored
            }
        }
        AgentUpdate::CommitMessageFailed {
            request_id,
            message,
        } => {
            let CommitMessagePhase::Waiting(response) = &state.phase else {
                return CommitMessageObservation::Ignored;
            };
            if response.request_id != *request_id {
                return CommitMessageObservation::Ignored;
            }
            state.phase = CommitMessagePhase::Idle;
            state.error = Some(message.clone());
            CommitMessageObservation::Handled
        }
        AgentUpdate::TextDelta {
            session_id,
            part_id,
            delta,
        } => {
            let CommitMessagePhase::Waiting(response) = &mut state.phase else {
                return CommitMessageObservation::Ignored;
            };
            if response.session_id.as_deref() != Some(session_id.as_str()) {
                return CommitMessageObservation::Ignored;
            }
            if response
                .active_part
                .as_deref()
                .is_none_or(|active| active == part_id)
            {
                response.active_part = Some(part_id.clone());
                response.text.push_str(delta);
            }
            CommitMessageObservation::Handled
        }
        AgentUpdate::TextPart {
            session_id,
            part_id,
            text,
        } => {
            let CommitMessagePhase::Waiting(response) = &mut state.phase else {
                return CommitMessageObservation::Ignored;
            };
            if response.session_id.as_deref() != Some(session_id.as_str()) {
                return CommitMessageObservation::Ignored;
            }
            if response
                .active_part
                .as_deref()
                .is_none_or(|active| active == part_id)
            {
                response.active_part = Some(part_id.clone());
                response.text = text.clone();
            }
            CommitMessageObservation::Handled
        }
        AgentUpdate::SessionIdle { session_id } => {
            let CommitMessagePhase::Waiting(response) = &state.phase else {
                return CommitMessageObservation::Ignored;
            };
            if response.session_id.as_deref() != Some(session_id.as_str()) {
                return CommitMessageObservation::Ignored;
            }
            CommitMessageObservation::Completed {
                session_id: session_id.clone(),
                response: response.text.clone(),
            }
        }
        AgentUpdate::SessionError {
            session_id,
            message,
            ..
        } => {
            let CommitMessagePhase::Waiting(response) = &state.phase else {
                return CommitMessageObservation::Ignored;
            };
            let Some(active_session) = response.session_id.as_deref() else {
                return CommitMessageObservation::Ignored;
            };
            if session_id.as_deref() != Some(active_session) {
                return CommitMessageObservation::Ignored;
            }
            CommitMessageObservation::Failed {
                session_id: response.session_id.clone(),
                message: message.clone(),
            }
        }
        AgentUpdate::PermissionAsked { session_id, .. }
        | AgentUpdate::QuestionAsked { session_id, .. } => {
            let CommitMessagePhase::Waiting(response) = &state.phase else {
                return CommitMessageObservation::Ignored;
            };
            if response.session_id.as_deref() != Some(session_id.as_str()) {
                return CommitMessageObservation::Ignored;
            }
            CommitMessageObservation::Failed {
                session_id: response.session_id.clone(),
                message: "AI 请求了额外权限或输入，已取消本次提交信息生成".to_owned(),
            }
        }
        AgentUpdate::SessionBusy { session_id } => {
            let CommitMessagePhase::Waiting(response) = &state.phase else {
                return CommitMessageObservation::Ignored;
            };
            if response.session_id.as_deref() == Some(session_id.as_str()) {
                CommitMessageObservation::Handled
            } else {
                CommitMessageObservation::Ignored
            }
        }
        _ => CommitMessageObservation::Ignored,
    }
}

#[cfg(debug_assertions)]
pub(super) fn debug_commit_state(kind: &str, status: &GitStatus) -> Option<AgentCommitState> {
    let suggestion = "feat(git): 支持 AI 根据暂存区生成提交信息".to_owned();
    let (phase, error) = match kind {
        "waiting" => (
            CommitMessagePhase::Waiting(CommitMessageResponse {
                request_id: "commit-debug".to_owned(),
                session_id: Some("ses-debug".to_owned()),
                active_part: None,
                text: String::new(),
            }),
            None,
        ),
        "ready" => (
            CommitMessagePhase::Ready {
                suggestion,
                applied: true,
            },
            None,
        ),
        "suggestion" => (
            CommitMessagePhase::Ready {
                suggestion,
                applied: false,
            },
            None,
        ),
        "error" => (
            CommitMessagePhase::Idle,
            Some("连接 deveco-code 服务失败，请检查服务后重试".to_owned()),
        ),
        _ => return None,
    };
    Some(AgentCommitState {
        draft_at_start: String::new(),
        staged_signature: staged_signature(status),
        patch_fingerprint: 0,
        phase,
        error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use deveco_core::{GitChange, GitChangeKind, GitStatus, git_init, git_stage, git_status};
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn status_with_changes(changes: Vec<GitChange>) -> GitStatus {
        GitStatus {
            repo_root: PathBuf::from("/tmp/demo"),
            branch: Some("main".to_owned()),
            detached: false,
            merge_in_progress: false,
            rebase_in_progress: false,
            rebase_branch: None,
            ahead: 0,
            behind: 0,
            has_head: true,
            changes,
        }
    }

    fn waiting_state() -> AgentCommitState {
        AgentCommitState {
            draft_at_start: String::new(),
            staged_signature: String::new(),
            patch_fingerprint: 0,
            phase: CommitMessagePhase::Waiting(CommitMessageResponse {
                request_id: "commit-1".to_owned(),
                session_id: None,
                active_part: None,
                text: String::new(),
            }),
            error: None,
        }
    }

    #[test]
    fn staged_diff_paths_include_staged_files_and_renames_only() {
        let changes = vec![
            GitChange {
                path: "src/staged.ts".to_owned(),
                original_path: None,
                kind: GitChangeKind::Modified,
                staged: true,
                unstaged: true,
            },
            GitChange {
                path: "src/working-only.ts".to_owned(),
                original_path: None,
                kind: GitChangeKind::Modified,
                staged: false,
                unstaged: true,
            },
            GitChange {
                path: "src/new-name.ts".to_owned(),
                original_path: Some("src/old-name.ts".to_owned()),
                kind: GitChangeKind::Renamed,
                staged: true,
                unstaged: false,
            },
        ];
        let status = status_with_changes(changes);
        let staged = status
            .changes
            .iter()
            .filter(|change| change.staged)
            .collect::<Vec<_>>();
        let paths = staged_diff_paths(&staged);
        assert!(paths.contains(&"src/staged.ts".to_owned()));
        assert!(paths.contains(&"src/old-name.ts".to_owned()));
        assert!(paths.contains(&"src/new-name.ts".to_owned()));
        assert!(!paths.contains(&"src/working-only.ts".to_owned()));
    }

    #[test]
    fn empty_staged_area_is_rejected_before_reading_git() {
        let error = collect_staged_commit_input(&status_with_changes(Vec::new())).unwrap_err();
        assert!(error.contains("暂存区为空"));
    }

    #[test]
    fn staged_input_reads_index_content_and_excludes_unstaged_edits() {
        if std::process::Command::new("git")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "deveco-rune-commit-test-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        git_init(&root).unwrap();
        fs::write(root.join("app.ts"), "export const value = 1;\n").unwrap();
        git_stage(&root, &["app.ts".to_owned()]).unwrap();
        fs::write(
            root.join("app.ts"),
            "export const value = 1;\nexport const unstaged = 2;\n",
        )
        .unwrap();

        let status = git_status(&root).unwrap();
        assert!(
            status
                .changes
                .iter()
                .any(|change| change.path == "app.ts" && change.staged && change.unstaged)
        );
        let input = collect_staged_commit_input(&status).unwrap();
        assert!(input.patch.contains("+export const value = 1;"));
        assert!(!input.patch.contains("unstaged"));
        assert_eq!(input.paths, vec!["A app.ts".to_owned()]);
        assert!(!input.truncated);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn prompt_contains_files_staged_diff_and_single_line_contract() {
        let input = StagedCommitInput {
            paths: vec!["M src/editor.ts".to_owned()],
            patch: "diff --git a/src/editor.ts b/src/editor.ts\n+let answer = 42;\n".to_owned(),
            truncated: true,
            binary: true,
        };
        let prompt = build_commit_message_prompt(&input);
        assert!(prompt.contains("暂存文件（1 项）：\n- M src/editor.ts"));
        assert!(prompt.contains("<staged_diff>\ndiff --git"));
        assert!(prompt.contains("只输出一条单行 Conventional Commit 风格"));
        assert!(prompt.contains("已截断"));
        assert!(prompt.contains("二进制文件"));
    }

    #[test]
    fn diff_truncation_respects_the_byte_cap_and_adds_a_note() {
        let diff = (0..800)
            .map(|index| format!("+line {index} 这是一段较长的内容\n"))
            .collect::<String>();
        let (clipped, truncated) = clip_commit_diff(&diff, 512);
        assert!(truncated);
        assert!(clipped.len() < diff.len());
        assert!(clipped.contains("已截断"));
        assert!(clipped.starts_with("+line 0"));
    }

    #[test]
    fn response_parser_handles_fences_labels_and_explanations() {
        assert_eq!(
            parse_commit_message_response("```text\nfeat(git): 支持 AI 生成提交信息\n```").unwrap(),
            "feat(git): 支持 AI 生成提交信息"
        );
        assert_eq!(
            parse_commit_message_response("提交信息：fix(editor): 修复光标偏移").unwrap(),
            "fix(editor): 修复光标偏移"
        );
        assert_eq!(
            parse_commit_message_response(
                "Here is a commit message:\n\n**refactor(ui)：统一卡片圆角**"
            )
            .unwrap(),
            "refactor(ui): 统一卡片圆角"
        );
        assert_eq!(
            parse_commit_message_response("- `chore: 更新依赖`").unwrap(),
            "chore: 更新依赖"
        );
        assert_eq!(
            parse_commit_message_response("Here is a commit message: feat: 添加快速打开").unwrap(),
            "feat: 添加快速打开"
        );
        assert_eq!(
            parse_commit_message_response("以下是提交信息：fix: 修复窄窗口溢出").unwrap(),
            "fix: 修复窄窗口溢出"
        );
    }

    #[test]
    fn response_parser_rejects_empty_output_and_clips_long_subjects() {
        assert!(parse_commit_message_response("   ").is_err());
        assert!(parse_commit_message_response("```text\n\n```").is_err());
        assert!(parse_commit_message_response("feat(git):").is_err());
        let long = format!("feat(agent): {}", "很长的摘要".repeat(40));
        let parsed = parse_commit_message_response(&long).unwrap();
        assert!(parsed.chars().count() <= MAX_COMMIT_SUBJECT_CHARS);
        assert!(parsed.ends_with('…'));
        let oversized = "x".repeat(MAX_COMMIT_MESSAGE_BYTES + 1);
        assert!(parse_commit_message_response(&oversized).is_err());
    }

    #[test]
    fn user_edits_are_never_overwritten_by_generated_suggestions() {
        let mut edited = TextEdit::new("我的提交草稿");
        let applied =
            apply_commit_suggestion_decision(&mut edited, "", "feat: AI 生成内容".to_owned());
        assert!(!applied);
        assert_eq!(edited.text, "我的提交草稿");

        let mut untouched = TextEdit::new("旧草稿");
        let applied = apply_commit_suggestion_decision(
            &mut untouched,
            "旧草稿",
            "fix: 修复暂存区差异分析".to_owned(),
        );
        assert!(applied);
        assert_eq!(untouched.text, "fix: 修复暂存区差异分析");
    }

    #[test]
    fn response_events_are_isolated_to_the_commit_message_session() {
        let mut state = waiting_state();
        assert!(matches!(
            observe_commit_message_update(
                &mut state,
                &AgentUpdate::CommitMessageStarted {
                    request_id: "commit-1".to_owned(),
                    session_id: "ses_commit".to_owned(),
                }
            ),
            CommitMessageObservation::Handled
        ));
        assert!(matches!(
            observe_commit_message_update(
                &mut state,
                &AgentUpdate::TextDelta {
                    session_id: "ses_chat".to_owned(),
                    part_id: "part_chat".to_owned(),
                    delta: "主会话输出".to_owned(),
                }
            ),
            CommitMessageObservation::Ignored
        ));
        assert!(matches!(
            observe_commit_message_update(
                &mut state,
                &AgentUpdate::SessionError {
                    session_id: Some("ses_chat".to_owned()),
                    message: "主会话错误".to_owned(),
                    reference: None,
                }
            ),
            CommitMessageObservation::Ignored
        ));
        assert!(matches!(
            observe_commit_message_update(
                &mut state,
                &AgentUpdate::SessionIdle {
                    session_id: "ses_chat".to_owned(),
                }
            ),
            CommitMessageObservation::Ignored
        ));
        observe_commit_message_update(
            &mut state,
            &AgentUpdate::TextDelta {
                session_id: "ses_commit".to_owned(),
                part_id: "part_1".to_owned(),
                delta: "feat(git): ".to_owned(),
            },
        );
        observe_commit_message_update(
            &mut state,
            &AgentUpdate::TextPart {
                session_id: "ses_commit".to_owned(),
                part_id: "part_1".to_owned(),
                text: "feat(git): 支持生成提交信息".to_owned(),
            },
        );
        let observation = observe_commit_message_update(
            &mut state,
            &AgentUpdate::SessionIdle {
                session_id: "ses_commit".to_owned(),
            },
        );
        assert!(matches!(
            observation,
            CommitMessageObservation::Completed { session_id, response }
                if session_id == "ses_commit" && response == "feat(git): 支持生成提交信息"
        ));
    }

    #[test]
    fn permission_requests_cancel_the_isolated_commit_request() {
        let mut state = waiting_state();
        observe_commit_message_update(
            &mut state,
            &AgentUpdate::CommitMessageStarted {
                request_id: "commit-1".to_owned(),
                session_id: "ses_commit".to_owned(),
            },
        );
        let observation = observe_commit_message_update(
            &mut state,
            &AgentUpdate::PermissionAsked {
                session_id: "ses_commit".to_owned(),
                request_id: "perm-1".to_owned(),
                permission: "bash".to_owned(),
                patterns: Vec::new(),
                preview: None,
            },
        );
        assert!(matches!(
            observation,
            CommitMessageObservation::Failed { session_id: Some(ref session_id), ref message }
                if session_id == "ses_commit" && message.contains("额外权限")
        ));
    }
}
