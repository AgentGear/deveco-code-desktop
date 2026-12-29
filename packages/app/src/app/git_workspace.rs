use std::fs;
use std::path::Path;

use deveco_core::{
    GitBranch, GitChange, GitChangeKind, GitCommit, GitHunkOperation, GitMergeOutcome,
    GitRebaseOutcome, GitStashEntry, GitStatus, git_apply_hunk, git_branches, git_commit_diff,
    git_create_branch, git_diff, git_log, git_merge_abort, git_merge_branch, git_rebase_abort,
    git_rebase_continue, git_stage, git_stash_drop, git_stash_list, git_stash_pop, git_stash_push,
    git_switch_branch, git_unstage,
};
use rune::{Beat, Color, Easing, El, ScrollSpec, Sequence, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Checkbox, ControlSize, Kit, TextInput};

use super::agent_commit::CommitMessagePhase;
use super::{
    App, blue, blue_soft, green, line, mono, own, panel, panel_raised, red, text_hi, text_low,
    text_mid, theme, ui,
};

const GIT_HISTORY_LIMIT: usize = 80;
const GIT_DIFF_LINE_LIMIT: usize = 2400;
const MAX_UNTRACKED_DIFF_BYTES: u64 = 512 * 1024;
const COMMIT_ACCENT_BEATS: &[Beat] = &[
    Beat::new(0.0).opacity(0.45),
    Beat::new(0.95).opacity(1.0).easing(Easing::EASE_IN_OUT),
    Beat::new(1.9).opacity(0.45).easing(Easing::EASE_IN_OUT),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GitSidebarTab {
    Changes,
    Branches,
    History,
    Stashes,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum GitDiffSource {
    Working { path: String, staged: bool },
    Commit { hash: String },
}

#[derive(Clone, Debug)]
pub(super) struct GitDiffView {
    source: GitDiffSource,
    title: String,
    subtitle: String,
    patch: String,
    hunk_actions: bool,
    other_stage: Option<bool>,
}

#[derive(Clone)]
enum GitConfirmAction {
    DropStash { index: usize },
    DiscardHunk { hunk_index: usize, patch: String },
}

#[derive(Clone)]
pub(super) struct GitConfirmDialog {
    title: String,
    message: String,
    action: GitConfirmAction,
}

pub(super) struct GitAuxState {
    tab: GitSidebarTab,
    branches: Vec<GitBranch>,
    history: Vec<GitCommit>,
    stashes: Vec<GitStashEntry>,
    new_branch: TextEdit,
    stash_message: TextEdit,
    stash_include_untracked: bool,
    error: Option<String>,
    diff: Option<GitDiffView>,
}

impl GitAuxState {
    pub(super) fn new() -> Self {
        Self {
            tab: GitSidebarTab::Changes,
            branches: Vec::new(),
            history: Vec::new(),
            stashes: Vec::new(),
            new_branch: TextEdit::new(""),
            stash_message: TextEdit::new(""),
            stash_include_untracked: false,
            error: None,
            diff: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.tab = GitSidebarTab::Changes;
        self.branches.clear();
        self.history.clear();
        self.stashes.clear();
        self.new_branch.replace_text("");
        self.stash_message.replace_text("");
        self.stash_include_untracked = false;
        self.error = None;
        self.diff = None;
    }

    pub(super) fn has_diff(&self) -> bool {
        self.diff.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DiffLineKind {
    Meta,
    Hunk,
    Context,
    Added,
    Removed,
    Note,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DiffLine {
    kind: DiffLineKind,
    hunk: Option<usize>,
    text: String,
}

impl App {
    pub(super) fn refresh_git_details(&mut self) {
        let Some(root) = self
            .git_status
            .as_ref()
            .map(|status| status.repo_root.clone())
        else {
            self.git_aux.branches.clear();
            self.git_aux.history.clear();
            self.git_aux.stashes.clear();
            self.git_aux.error = None;
            self.git_aux.diff = None;
            return;
        };
        let mut error = None;
        match git_branches(&root) {
            Ok(branches) => self.git_aux.branches = branches,
            Err(cause) => error = Some(cause.to_string()),
        }
        match git_log(&root, GIT_HISTORY_LIMIT) {
            Ok(history) => self.git_aux.history = history,
            Err(cause) => {
                if error.is_none() {
                    error = Some(cause.to_string());
                }
            }
        }
        match git_stash_list(&root) {
            Ok(stashes) => self.git_aux.stashes = stashes,
            Err(cause) => {
                if error.is_none() {
                    error = Some(cause.to_string());
                }
            }
        }
        self.git_aux.error = error;
        self.reload_open_git_diff();
    }

    fn reload_open_git_diff(&mut self) {
        let Some(view) = self.git_aux.diff.as_ref() else {
            return;
        };
        let GitDiffSource::Working { path, staged } = view.source.clone() else {
            return;
        };
        if !self
            .git_status
            .as_ref()
            .is_some_and(|status| status.changes.iter().any(|change| change.path == path))
        {
            self.git_aux.diff = None;
            return;
        }
        match self.build_working_diff(&path, staged) {
            Ok(mut view) => {
                if view.patch.trim().is_empty()
                    && let Some(other_stage) = view.other_stage
                    && let Ok(other) = self.build_working_diff(&path, other_stage)
                    && !other.patch.trim().is_empty()
                {
                    view = other;
                }
                self.git_aux.diff = Some(view);
            }
            Err(error) => self.git_aux.error = Some(error),
        }
    }

    fn build_working_diff(&self, path: &str, staged: bool) -> Result<GitDiffView, String> {
        let status = self
            .git_status
            .as_ref()
            .ok_or_else(|| "当前工作区不是 Git 仓库".to_owned())?;
        let change = status
            .changes
            .iter()
            .find(|change| change.path == path)
            .cloned()
            .ok_or_else(|| format!("变更已不存在：{path}"))?;
        let mut patch =
            git_diff(&status.repo_root, path, staged).map_err(|error| error.to_string())?;
        let untracked = change.kind == GitChangeKind::Untracked && !staged;
        if untracked && patch.trim().is_empty() {
            patch = untracked_patch(&status.repo_root, path)?;
        }
        let hunk_actions = !untracked && patch.lines().any(|line| line.starts_with("@@ "));
        let other_stage = if staged {
            change.unstaged.then_some(false)
        } else {
            change.staged.then_some(true)
        };
        Ok(GitDiffView {
            source: GitDiffSource::Working {
                path: path.to_owned(),
                staged,
            },
            title: path.to_owned(),
            subtitle: if staged {
                "暂存区中的更改".to_owned()
            } else if untracked {
                "未跟踪的新文件".to_owned()
            } else {
                "工作区中的更改".to_owned()
            },
            patch,
            hunk_actions,
            other_stage,
        })
    }

    pub(super) fn open_git_diff_for_path(&mut self, path: &str, staged: bool) {
        match self.build_working_diff(path, staged) {
            Ok(view) => self.git_aux.diff = Some(view),
            Err(error) => self.notice = Some(format!("无法读取差异：{error}")),
        }
    }

    pub(super) fn open_git_commit_diff(&mut self, hash: &str) {
        let Some(root) = self
            .git_status
            .as_ref()
            .map(|status| status.repo_root.clone())
        else {
            return;
        };
        let commit = self
            .git_aux
            .history
            .iter()
            .find(|commit| commit.hash == hash)
            .cloned();
        match git_commit_diff(&root, hash) {
            Ok(patch) => {
                let title = commit
                    .as_ref()
                    .map(|commit| format!("{}  {}", commit.short_hash, commit.subject))
                    .unwrap_or_else(|| hash.chars().take(12).collect());
                let subtitle = commit
                    .as_ref()
                    .map(|commit| format!("{} · {}", commit.author, commit.date))
                    .unwrap_or_else(|| "提交差异".to_owned());
                self.git_aux.diff = Some(GitDiffView {
                    source: GitDiffSource::Commit {
                        hash: hash.to_owned(),
                    },
                    title,
                    subtitle,
                    patch,
                    hunk_actions: false,
                    other_stage: None,
                });
            }
            Err(error) => self.notice = Some(format!("无法读取提交差异：{error}")),
        }
    }

    pub(super) fn close_git_diff(&mut self) {
        self.git_aux.diff = None;
    }

    pub(super) fn stage_all_git_changes(&mut self) {
        let Some(status) = self.git_status.as_ref() else {
            return;
        };
        let paths = status
            .changes
            .iter()
            .filter(|change| change.unstaged)
            .map(|change| change.path.clone())
            .collect::<Vec<_>>();
        if paths.is_empty() {
            return;
        }
        match git_stage(&status.repo_root, &paths) {
            Ok(()) => {
                self.notice = Some(format!("已暂存 {} 项变更", paths.len()));
                self.refresh_git();
            }
            Err(error) => self.notice = Some(format!("暂存失败：{error}")),
        }
    }

    pub(super) fn unstage_all_git_changes(&mut self) {
        let Some(status) = self.git_status.as_ref() else {
            return;
        };
        let paths = status
            .changes
            .iter()
            .filter(|change| change.staged)
            .map(|change| change.path.clone())
            .collect::<Vec<_>>();
        if paths.is_empty() {
            return;
        }
        match git_unstage(&status.repo_root, &paths, status.has_head) {
            Ok(()) => {
                self.notice = Some(format!("已取消暂存 {} 项变更", paths.len()));
                self.refresh_git();
            }
            Err(error) => self.notice = Some(format!("取消暂存失败：{error}")),
        }
    }

    pub(super) fn switch_git_branch(&mut self, name: String) {
        let Some(status) = self.git_status.as_ref() else {
            return;
        };
        if status.branch.as_deref() == Some(name.as_str()) {
            return;
        }
        match git_switch_branch(&status.repo_root, &name) {
            Ok(()) => {
                self.notice = Some(format!("已切换到分支 {name}"));
                self.refresh_git();
            }
            Err(error) => self.notice = Some(format!("切换分支失败：{error}")),
        }
    }

    pub(super) fn create_git_branch(&mut self) {
        let name = self.git_aux.new_branch.text.trim().to_owned();
        if name.is_empty() {
            self.notice = Some("请输入分支名称".to_owned());
            return;
        }
        let Some(status) = self.git_status.as_ref() else {
            return;
        };
        match git_create_branch(&status.repo_root, &name, true) {
            Ok(()) => {
                self.git_aux.new_branch.replace_text("");
                self.notice = Some(format!("已创建并切换到分支 {name}"));
                self.refresh_git();
            }
            Err(error) => self.notice = Some(format!("创建分支失败：{error}")),
        }
    }

    pub(super) fn merge_git_branch(&mut self, source: String) {
        let Some(status) = self.git_status.as_ref() else {
            return;
        };
        match git_merge_branch(&status.repo_root, &source) {
            Ok(result) => {
                self.notice = Some(match result.outcome {
                    GitMergeOutcome::AlreadyUpToDate => {
                        format!("{} 已包含在当前分支中", result.source_branch)
                    }
                    GitMergeOutcome::FastForwarded => {
                        format!("已快进合并 {}", result.source_branch)
                    }
                    GitMergeOutcome::Merged => format!("已合并 {}", result.source_branch),
                    GitMergeOutcome::Conflicts { paths } => {
                        format!(
                            "合并 {} 时出现 {} 个冲突，请解决后暂存并提交",
                            result.source_branch,
                            paths.len()
                        )
                    }
                });
                self.refresh_git();
            }
            Err(error) => self.notice = Some(format!("合并分支失败：{error}")),
        }
    }

    pub(super) fn abort_git_merge(&mut self) {
        let Some(root) = self
            .git_status
            .as_ref()
            .map(|status| status.repo_root.clone())
        else {
            return;
        };
        match git_merge_abort(&root) {
            Ok(()) => {
                self.notice = Some("已放弃合并".to_owned());
                self.refresh_git();
            }
            Err(error) => self.notice = Some(format!("无法放弃合并：{error}")),
        }
    }

    pub(super) fn continue_git_rebase(&mut self) {
        let Some(root) = self
            .git_status
            .as_ref()
            .map(|status| status.repo_root.clone())
        else {
            return;
        };
        match git_rebase_continue(&root) {
            Ok(result) => {
                self.notice = Some(match result.outcome {
                    GitRebaseOutcome::AlreadyUpToDate => "变基已经是最新状态".to_owned(),
                    GitRebaseOutcome::Completed => "变基已完成".to_owned(),
                    GitRebaseOutcome::Conflicts { paths } => {
                        format!("仍有 {} 个冲突需要解决", paths.len())
                    }
                });
                self.refresh_git();
            }
            Err(error) => self.notice = Some(format!("继续变基失败：{error}")),
        }
    }

    pub(super) fn abort_git_rebase(&mut self) {
        let Some(root) = self
            .git_status
            .as_ref()
            .map(|status| status.repo_root.clone())
        else {
            return;
        };
        match git_rebase_abort(&root) {
            Ok(()) => {
                self.notice = Some("已放弃变基".to_owned());
                self.refresh_git();
            }
            Err(error) => self.notice = Some(format!("无法放弃变基：{error}")),
        }
    }

    pub(super) fn stash_git_changes(&mut self) {
        let Some(root) = self
            .git_status
            .as_ref()
            .map(|status| status.repo_root.clone())
        else {
            return;
        };
        let message = self.git_aux.stash_message.text.trim().to_owned();
        match git_stash_push(
            &root,
            (!message.is_empty()).then_some(message.as_str()),
            self.git_aux.stash_include_untracked,
        ) {
            Ok(true) => {
                self.git_aux.stash_message.replace_text("");
                self.notice = Some("已保存到 Stash".to_owned());
                self.refresh_git();
            }
            Ok(false) => self.notice = Some("没有可保存的本地更改".to_owned()),
            Err(error) => self.notice = Some(format!("保存 Stash 失败：{error}")),
        }
    }

    pub(super) fn pop_git_stash(&mut self, index: usize) {
        let Some(root) = self
            .git_status
            .as_ref()
            .map(|status| status.repo_root.clone())
        else {
            return;
        };
        match git_stash_pop(&root, index) {
            Ok(()) => {
                self.notice = Some(format!("已恢复 stash@{{{index}}}"));
                self.refresh_git();
            }
            Err(error) => self.notice = Some(format!("恢复 Stash 失败：{error}")),
        }
    }

    fn request_drop_git_stash(&mut self, index: usize, message: &str) {
        self.git_confirm = Some(GitConfirmDialog {
            title: "删除 Stash".to_owned(),
            message: format!("将从 Stash 列表永久删除 stash@{{{index}}}：{message}"),
            action: GitConfirmAction::DropStash { index },
        });
    }

    pub(super) fn apply_git_hunk(&mut self, hunk_index: usize, operation: GitHunkOperation) {
        let Some(view) = self.git_aux.diff.as_ref().cloned() else {
            return;
        };
        let GitDiffSource::Working { path: _, staged } = view.source else {
            return;
        };
        if operation == GitHunkOperation::Stage && staged
            || operation == GitHunkOperation::Unstage && !staged
        {
            return;
        }
        let Some(root) = self
            .git_status
            .as_ref()
            .map(|status| status.repo_root.clone())
        else {
            return;
        };
        match git_apply_hunk(&root, &view.patch, hunk_index, operation) {
            Ok(()) => {
                self.notice = Some(match operation {
                    GitHunkOperation::Stage => "已暂存所选 Hunk".to_owned(),
                    GitHunkOperation::Unstage => "已取消暂存所选 Hunk".to_owned(),
                    GitHunkOperation::Discard => "已丢弃所选 Hunk".to_owned(),
                });
                self.refresh_git();
            }
            Err(error) => {
                self.notice = Some(format!("Hunk 操作失败：{error}"));
                self.refresh_git();
            }
        }
    }

    fn request_discard_git_hunk(&mut self, hunk_index: usize) {
        let Some(view) = self.git_aux.diff.as_ref() else {
            return;
        };
        let GitDiffSource::Working {
            path,
            staged: false,
        } = &view.source
        else {
            return;
        };
        let path = path.clone();
        if self
            .documents
            .iter()
            .any(|document| document.dirty() && document.relative_path.to_string_lossy() == path)
        {
            self.notice = Some("该文件有未保存的编辑，请先保存或关闭后再丢弃 Hunk".to_owned());
            return;
        }
        self.git_confirm = Some(GitConfirmDialog {
            title: "丢弃 Hunk".to_owned(),
            message: format!(
                "将永久丢弃 {path} 中第 {} 个 Hunk 的工作区修改。",
                hunk_index + 1
            ),
            action: GitConfirmAction::DiscardHunk {
                hunk_index,
                patch: view.patch.clone(),
            },
        });
    }

    pub(super) fn confirm_git_action(&mut self) {
        let Some(dialog) = self.git_confirm.take() else {
            return;
        };
        let Some(root) = self
            .git_status
            .as_ref()
            .map(|status| status.repo_root.clone())
        else {
            return;
        };
        match dialog.action {
            GitConfirmAction::DropStash { index } => match git_stash_drop(&root, index) {
                Ok(()) => {
                    self.notice = Some(format!("已删除 stash@{{{index}}}"));
                    self.refresh_git();
                }
                Err(error) => self.notice = Some(format!("删除 Stash 失败：{error}")),
            },
            GitConfirmAction::DiscardHunk { hunk_index, patch } => {
                match git_apply_hunk(&root, &patch, hunk_index, GitHunkOperation::Discard) {
                    Ok(()) => {
                        self.notice = Some("已丢弃所选 Hunk".to_owned());
                    }
                    Err(error) => self.notice = Some(format!("丢弃 Hunk 失败：{error}")),
                }
                self.refresh_git();
            }
        }
    }
}

fn untracked_patch(root: &Path, path: &str) -> Result<String, String> {
    let absolute = root.join(path);
    let metadata = fs::metadata(&absolute)
        .map_err(|error| format!("无法读取 {}：{error}", absolute.display()))?;
    if metadata.len() > MAX_UNTRACKED_DIFF_BYTES {
        return Ok(format!(
            "Binary or large file ({})\nFile exceeds the {} KiB preview limit.\n",
            path,
            MAX_UNTRACKED_DIFF_BYTES / 1024
        ));
    }
    let bytes =
        fs::read(&absolute).map_err(|error| format!("无法读取 {}：{error}", absolute.display()))?;
    if bytes.contains(&0) {
        return Ok(format!("Binary file: {path}\n"));
    }
    let content = String::from_utf8_lossy(&bytes);
    let line_count = content.lines().count();
    let mut patch = format!(
        "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{line_count} @@\n"
    );
    for line in content.split_inclusive('\n') {
        let line = line.strip_suffix('\n').unwrap_or(line);
        let line = line.strip_suffix('\r').unwrap_or(line);
        patch.push('+');
        patch.push_str(line);
        patch.push('\n');
    }
    Ok(patch)
}

fn diff_stats(patch: &str) -> (usize, usize) {
    let mut added = 0;
    let mut removed = 0;
    for line in patch.lines() {
        if line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        if line.starts_with('+') {
            added += 1;
        } else if line.starts_with('-') {
            removed += 1;
        }
    }
    (added, removed)
}

fn parse_diff_lines(patch: &str, limit: usize) -> (Vec<DiffLine>, bool) {
    let mut lines = Vec::new();
    let mut in_hunk = false;
    let mut hunk_index = 0usize;
    let mut truncated = false;
    for raw in patch.lines() {
        if lines.len() >= limit {
            truncated = true;
            break;
        }
        let (kind, hunk) = if raw.starts_with("@@ ") {
            let index = hunk_index;
            hunk_index += 1;
            in_hunk = true;
            (DiffLineKind::Hunk, Some(index))
        } else if in_hunk && raw.starts_with('+') {
            (DiffLineKind::Added, Some(hunk_index.saturating_sub(1)))
        } else if in_hunk && raw.starts_with('-') {
            (DiffLineKind::Removed, Some(hunk_index.saturating_sub(1)))
        } else if in_hunk && raw.starts_with('\\') {
            (DiffLineKind::Note, Some(hunk_index.saturating_sub(1)))
        } else if in_hunk {
            (DiffLineKind::Context, Some(hunk_index.saturating_sub(1)))
        } else if raw.starts_with("Binary file")
            || raw.starts_with("rename ")
            || raw.starts_with("similarity ")
            || raw.starts_with("Binary or large file")
            || raw.starts_with("File exceeds")
        {
            (DiffLineKind::Meta, None)
        } else {
            continue;
        };
        lines.push(DiffLine {
            kind,
            hunk,
            text: raw.to_owned(),
        });
    }
    (lines, truncated)
}

pub(super) fn source_control_sidebar(s: &App, k: &Kit) -> El {
    let mut panel_body = col()
        .key("source-control-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0);
    panel_body = panel_body
        .child(git_tab_bar(s))
        .child(el().w_full().h(1.0).fill(line()));
    let content = if s.workspace.is_none() {
        git_empty_message("打开工作区后可查看 Git 状态。")
    } else if let Some(error) = s.git_error.as_ref() {
        col()
            .w_full()
            .padding(12.0)
            .gap(8.0)
            .child(text(error).font(ui(10.0, 440.0)).color(red()).wrap())
            .child(
                Button::new("重试")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(App::refresh_git)
                    .build(k),
            )
    } else if let Some(status) = s.git_status.as_ref() {
        match s.git_aux.tab {
            GitSidebarTab::Changes => changes_panel(s, status, k),
            GitSidebarTab::Branches => branches_panel(s, status, k),
            GitSidebarTab::History => history_panel(s, k),
            GitSidebarTab::Stashes => stashes_panel(s, k),
        }
    } else if !s.git_checked {
        git_empty_message("正在读取 Git 状态…")
    } else {
        col()
            .w_full()
            .padding(12.0)
            .gap(9.0)
            .child(
                text("当前工作区不是 Git 仓库。")
                    .font(ui(10.5, 440.0))
                    .color(text_low())
                    .wrap(),
            )
            .child(
                Button::new("初始化 Git 仓库")
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Small)
                    .on_press(App::git_init)
                    .build(k),
            )
    };
    panel_body = panel_body.child(
        col()
            .key(format!("git-panel-scroll-{:?}", s.git_aux.tab))
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(content),
    );
    col()
        .key("left-sidebar")
        .w_full()
        .h_full()
        .min_h(0.0)
        .min_w(0.0)
        .radius(0.0)
        .fill(panel())
        .clip_rounded(0.0)
        .child(
            row()
                .w_full()
                .h(40.0)
                .pl(12.0)
                .pr(6.0)
                .center_y()
                .child(
                    text("源代码管理")
                        .font(ui(11.0, 640.0))
                        .color(text_hi())
                        .grow(1.0),
                )
                .child(
                    Button::new("刷新")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(App::refresh_git)
                        .build(k),
                ),
        )
        .child(panel_body)
}

fn git_empty_message(message: &'static str) -> El {
    col()
        .w_full()
        .padding(14.0)
        .child(text(message).font(ui(10.0, 440.0)).color(text_low()).wrap())
}

fn git_tab_bar(s: &App) -> El {
    let change_count = s
        .git_status
        .as_ref()
        .map_or(0, |status| status.changes.len());
    let tabs = [
        (
            GitSidebarTab::Changes,
            if change_count > 0 {
                format!("变更 {change_count}")
            } else {
                "变更".to_owned()
            },
            "git-tab-changes",
        ),
        (
            GitSidebarTab::Branches,
            "分支".to_owned(),
            "git-tab-branches",
        ),
        (GitSidebarTab::History, "历史".to_owned(), "git-tab-history"),
        (
            GitSidebarTab::Stashes,
            "Stash".to_owned(),
            "git-tab-stashes",
        ),
    ];
    let mut bar = row().w_full().h(34.0).px(6.0).gap(2.0).center_y();
    for (tab, label, key) in tabs {
        let active = s.git_aux.tab == tab;
        let mut item = row()
            .key(key)
            .grow(1.0)
            .h(28.0)
            .center()
            .radius(4.0)
            .focusable(true)
            .focus_fill(if active {
                blue().alpha(0.20)
            } else {
                Color::WHITE.alpha(0.06)
            })
            .no_focus_ring()
            .role("tab")
            .checked(active)
            .on_press(move |s: &mut App| s.git_aux.tab = tab)
            .child(
                text(label)
                    .font(ui(9.5, if active { 620.0 } else { 460.0 }))
                    .color(if active { text_hi() } else { text_low() }),
            );
        item = if active {
            item.fill(blue().alpha(0.16))
        } else {
            item.hover_fill(Color::WHITE.alpha(0.045))
        };
        bar = bar.child(item);
    }
    bar
}

fn changes_panel(s: &App, status: &GitStatus, k: &Kit) -> El {
    let mut body = col().w_full().gap(8.0).padding(10.0);
    if status.merge_in_progress {
        body = body.child(operation_banner(
            "合并尚未完成，解决冲突并暂存后提交。",
            "放弃合并",
            "git-abort-merge",
            App::abort_git_merge,
            k,
        ));
    }
    if status.rebase_in_progress {
        let target = status
            .rebase_branch
            .as_deref()
            .map_or_else(|| "目标分支".to_owned(), |branch| branch.to_owned());
        body = body.child(
            col()
                .w_full()
                .gap(5.0)
                .padding(8.0)
                .radius(6.0)
                .fill(theme::warning().alpha(0.10))
                .child(
                    text(format!("正在变基到 {target}"))
                        .font(ui(9.8, 560.0))
                        .color(theme::warning()),
                )
                .child(
                    row()
                        .w_full()
                        .gap(4.0)
                        .child(
                            Button::new("继续")
                                .variant(ButtonVariant::Submit)
                                .control_size(ControlSize::Small)
                                .on_press(App::continue_git_rebase)
                                .build(k),
                        )
                        .child(
                            Button::new("放弃")
                                .variant(ButtonVariant::Danger)
                                .control_size(ControlSize::Small)
                                .on_press(App::abort_git_rebase)
                                .build(k),
                        ),
                ),
        );
    }
    body = body.child(commit_message_card(s, status, k));
    body = body.child(
        Button::new(format!("提交已暂存的 {} 项", status.staged_count()))
            .variant(ButtonVariant::Submit)
            .control_size(ControlSize::Small)
            .disabled(status.staged_count() == 0)
            .on_press(App::commit_staged)
            .build(k)
            .w_full()
            .key("git-commit"),
    );
    if status.unstaged_count() > 0 || status.staged_count() > 0 {
        body = body.child(
            row()
                .w_full()
                .gap(4.0)
                .flex_wrap()
                .child(
                    Button::new("全部暂存")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .disabled(status.unstaged_count() == 0)
                        .on_press(App::stage_all_git_changes)
                        .build(k)
                        .key("git-stage-all"),
                )
                .child(
                    Button::new("全部取消")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .disabled(status.staged_count() == 0)
                        .on_press(App::unstage_all_git_changes)
                        .build(k)
                        .key("git-unstage-all"),
                )
                .child(
                    Button::new("保存到 Stash")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut App| s.stash_git_changes())
                        .build(k)
                        .key("git-stash-all"),
                ),
        );
    }
    let staged = status
        .changes
        .iter()
        .filter(|change| change.staged)
        .collect::<Vec<_>>();
    let unstaged = status
        .changes
        .iter()
        .filter(|change| change.unstaged)
        .collect::<Vec<_>>();
    if staged.is_empty() && unstaged.is_empty() {
        body = body.child(
            row()
                .w_full()
                .padding(8.0)
                .gap(7.0)
                .center_y()
                .child(el().size(6.0, 6.0).radius(3.0).fill(green()))
                .child(text("工作区干净").font(ui(10.0, 450.0)).color(text_low())),
        );
    }
    if !staged.is_empty() {
        body = body.child(change_group(s, "已暂存更改", &staged, true, k));
    }
    if !unstaged.is_empty() {
        body = body.child(change_group(s, "更改", &unstaged, false, k));
    }
    body
}

fn commit_gradient_stops(alpha: f32) -> [(f32, Color); 4] {
    [
        (0.0, theme::brand_violet().alpha(alpha)),
        (0.38, theme::brand_blue().alpha(alpha)),
        (0.72, theme::brand_cyan().alpha(alpha)),
        (1.0, theme::brand_mint().alpha(alpha)),
    ]
}

fn commit_message_card(s: &App, status: &GitStatus, k: &Kit) -> El {
    let state = s.agent_commit.as_ref();
    let waiting = state.is_some_and(|state| matches!(state.phase, CommitMessagePhase::Waiting(_)));
    let ready = state.and_then(|state| match &state.phase {
        CommitMessagePhase::Ready {
            suggestion,
            applied,
        } => Some((suggestion.as_str(), *applied)),
        _ => None,
    });
    let failed = state.and_then(|state| state.error.as_deref());
    let staged_count = status.staged_count();
    let accent = el()
        .key("git-commit-accent")
        .w_full()
        .h(2.0)
        .fill(theme::brand_violet().alpha(0.08))
        .linear_gradient(std::f32::consts::FRAC_PI_2, commit_gradient_stops(0.92));
    let accent = if waiting {
        accent.sequence(Sequence::new(COMMIT_ACCENT_BEATS).repeating())
    } else {
        accent
    };
    let header_title = row()
        .min_w(0.0)
        .gap(7.0)
        .center_y()
        .flex_wrap()
        .child(
            row()
                .size(22.0, 22.0)
                .center()
                .radius(6.0)
                .fill(theme::brand_violet().alpha(0.16))
                .border(0.5, theme::brand_violet().alpha(0.28))
                .child(icon(&own::SPARK, 12.5).color(if waiting {
                    theme::brand_cyan()
                } else {
                    blue_soft()
                })),
        )
        .child(text("提交信息").font(ui(10.2, 610.0)).color(text_hi()))
        .child(
            row()
                .h(19.0)
                .px(6.0)
                .center()
                .radius(5.0)
                .fill(Color::WHITE.alpha(0.055))
                .child(
                    text(if staged_count == 0 {
                        "暂无暂存".to_owned()
                    } else {
                        format!("{staged_count} 项已暂存")
                    })
                    .font(ui(8.6, 500.0))
                    .color(if staged_count == 0 {
                        text_low()
                    } else {
                        text_mid()
                    }),
                ),
        );
    let mut header = row()
        .key("git-commit-header")
        .w_full()
        .min_w(0.0)
        .min_h(24.0)
        .gap(7.0)
        .center_y()
        .flex_wrap()
        .justify_between()
        .child(header_title);
    header = if waiting {
        header.child(
            Button::new("取消")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut App| s.cancel_git_commit_message())
                .build(k)
                .key("git-commit-ai-cancel"),
        )
    } else {
        header.child(
            Button::new(if ready.is_some() {
                "重新生成"
            } else {
                "AI 生成"
            })
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .disabled(staged_count == 0)
            .on_press(|s: &mut App| s.generate_git_commit_message())
            .build(k)
            .key("git-commit-ai"),
        )
    };
    let body = col()
        .key("git-commit-card-body")
        .w_full()
        .gap(7.0)
        .padding(9.0)
        .px(10.0)
        .child(header)
        .child(
            TextInput::new(&s.git_message)
                .label("提交信息")
                .placeholder("描述本次更改，或让 AI 根据暂存区生成")
                .width(None)
                .height(34.0)
                .on_edit(|s: &mut App| &mut s.git_message)
                .on_submit(|s: &mut App, _| s.commit_staged())
                .build(k)
                .key("git-commit-message"),
        )
        .child(commit_message_status(
            s,
            k,
            staged_count,
            waiting,
            ready,
            failed,
        ));
    col()
        .key("git-commit-card")
        .w_full()
        .gap(0.0)
        .radius(10.0)
        .fill(theme::raised().alpha(0.97))
        .border_gradient(
            1.0,
            theme::brand_violet().alpha(if waiting { 0.68 } else { 0.42 }),
            theme::brand_cyan().alpha(if waiting { 0.52 } else { 0.28 }),
        )
        .shadow(4.0, 14.0, Color::BLACK.alpha(0.18))
        .clip_rounded(10.0)
        .child(accent)
        .child(body)
}

fn commit_message_status(
    s: &App,
    k: &Kit,
    staged_count: usize,
    waiting: bool,
    ready: Option<(&str, bool)>,
    failed: Option<&str>,
) -> El {
    if waiting {
        return row()
            .key("git-commit-status-waiting")
            .w_full()
            .min_h(24.0)
            .gap(7.0)
            .center_y()
            .padding(6.0)
            .px(8.0)
            .radius(6.0)
            .fill(theme::brand_blue().alpha(0.08))
            .child(
                el().key("git-commit-pulse")
                    .size(6.0, 6.0)
                    .radius(3.0)
                    .fill(theme::brand_cyan())
                    .shadow(0.0, 6.0, theme::brand_cyan().alpha(0.45))
                    .sequence(Sequence::new(COMMIT_ACCENT_BEATS).repeating()),
            )
            .child(
                text("正在阅读暂存差异并生成提交信息…")
                    .font(ui(9.1, 470.0))
                    .color(text_mid())
                    .grow(1.0)
                    .truncate(),
            );
    }
    if let Some((suggestion, applied)) = ready {
        if applied {
            let edited = s.git_message.text != suggestion;
            return row()
                .key("git-commit-status-ready")
                .w_full()
                .min_h(22.0)
                .gap(6.0)
                .center_y()
                .child(el().size(5.0, 5.0).radius(2.5).fill(green()))
                .child(
                    text(if edited {
                        "已填入草稿，可继续编辑或重新生成"
                    } else {
                        "已根据暂存区生成，可继续编辑后手动提交"
                    })
                    .font(ui(8.8, 460.0))
                    .color(text_low())
                    .grow(1.0)
                    .truncate(),
                );
        }
        return col()
            .key("git-commit-suggestion")
            .w_full()
            .gap(5.0)
            .padding(7.0)
            .px(8.0)
            .radius(7.0)
            .fill(theme::brand_violet().alpha(0.08))
            .border(0.5, theme::brand_violet().alpha(0.24))
            .child(
                row()
                    .w_full()
                    .gap(5.0)
                    .center_y()
                    .child(
                        text("AI 建议")
                            .font(ui(8.6, 580.0))
                            .color(theme::brand_cyan())
                            .grow(1.0),
                    )
                    .child(
                        Button::new("忽略")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut App| s.dismiss_agent_commit_suggestion())
                            .build(k)
                            .key("git-commit-ai-dismiss"),
                    )
                    .child(
                        Button::new("填入")
                            .variant(ButtonVariant::Submit)
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut App| s.apply_agent_commit_suggestion())
                            .build(k)
                            .key("git-commit-ai-apply"),
                    ),
            )
            .child(
                text(suggestion.to_owned())
                    .font(ui(9.4, 480.0))
                    .color(text_hi())
                    .w_full()
                    .wrap(),
            )
            .child(
                text("等待期间你已编辑草稿，未自动覆盖。")
                    .font(ui(8.4, 440.0))
                    .color(text_low())
                    .w_full(),
            );
    }
    if let Some(error) = failed {
        return row()
            .key("git-commit-status-error")
            .w_full()
            .min_h(26.0)
            .gap(6.0)
            .center_y()
            .padding(6.0)
            .px(8.0)
            .radius(6.0)
            .fill(red().alpha(0.08))
            .border(0.5, red().alpha(0.20))
            .child(el().size(5.0, 5.0).radius(2.5).fill(red()))
            .child(
                text(error.to_owned())
                    .font(ui(8.9, 460.0))
                    .color(red())
                    .grow(1.0)
                    .wrap(),
            )
            .child(
                Button::new("重试")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .disabled(staged_count == 0)
                    .on_press(|s: &mut App| s.generate_git_commit_message())
                    .build(k)
                    .key("git-commit-ai-retry"),
            );
    }
    text(if staged_count == 0 {
        "暂存更改后即可让 AI 生成提交信息"
    } else {
        "仅分析暂存区差异，不会自动提交"
    })
    .key("git-commit-status-hint")
    .font(ui(8.7, 450.0))
    .color(text_low())
    .w_full()
}

fn operation_banner(
    message: &'static str,
    action: &'static str,
    key: &'static str,
    handler: fn(&mut App),
    k: &Kit,
) -> El {
    row()
        .w_full()
        .gap(6.0)
        .center_y()
        .padding(8.0)
        .radius(6.0)
        .fill(theme::warning().alpha(0.10))
        .child(
            text(message)
                .font(ui(9.6, 500.0))
                .color(theme::warning())
                .grow(1.0)
                .wrap(),
        )
        .child(
            Button::new(action)
                .variant(ButtonVariant::Danger)
                .control_size(ControlSize::Small)
                .on_press(handler)
                .build(k)
                .key(key),
        )
}

fn change_group(s: &App, title: &str, changes: &[&GitChange], staged: bool, k: &Kit) -> El {
    let mut group = col()
        .key(format!("git-group-{staged}"))
        .w_full()
        .gap(2.0)
        .child(
            row()
                .w_full()
                .px(2.0)
                .pb(2.0)
                .gap(6.0)
                .child(
                    text(title.to_owned())
                        .font(ui(9.2, 600.0))
                        .color(text_low())
                        .grow(1.0),
                )
                .child(
                    text(changes.len().to_string())
                        .font(mono(8.4))
                        .color(text_low()),
                ),
        );
    for (index, change) in changes.iter().enumerate() {
        group = group.child(git_change_row(s, change, index, staged, k));
    }
    group
}

fn git_change_row(s: &App, change: &GitChange, index: usize, staged: bool, k: &Kit) -> El {
    let path = change.path.clone();
    let action_path = change.path.clone();
    let active = s.git_aux.diff.as_ref().is_some_and(|view| {
        view.source
            == GitDiffSource::Working {
                path: change.path.clone(),
                staged,
            }
    });
    let change_color = match change.kind {
        GitChangeKind::Modified => theme::warning(),
        GitChangeKind::Added | GitChangeKind::Untracked => green(),
        GitChangeKind::Deleted | GitChangeKind::Unmerged => red(),
        _ => blue_soft(),
    };
    row()
        .key(format!("git-change-{staged}-{index}"))
        .w_full()
        .min_h(30.0)
        .gap(4.0)
        .center_y()
        .radius(5.0)
        .hover_fill(Color::WHITE.alpha(0.035))
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .h(30.0)
                .gap(5.0)
                .center_y()
                .focusable(true)
                .focus_fill(Color::WHITE.alpha(0.06))
                .no_focus_ring()
                .role("button")
                .label(format!("查看 {} 的差异", change.path))
                .on_press(move |s: &mut App| s.open_git_diff_for_path(&path, staged))
                .child(
                    text(change.kind.code())
                        .font(mono(9.2))
                        .color(change_color)
                        .w(12.0),
                )
                .child(
                    text(change.path.clone())
                        .font(ui(9.7, if active { 570.0 } else { 450.0 }))
                        .color(if active { text_hi() } else { text_mid() })
                        .grow(1.0)
                        .truncate(),
                ),
        )
        .child(if staged {
            Button::new("取消")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut App| s.unstage_path(action_path.clone()))
                .build(k)
        } else {
            Button::new("暂存")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut App| s.stage_path(action_path.clone()))
                .build(k)
        })
        .fill(if active {
            blue().alpha(0.10)
        } else {
            Color::TRANSPARENT
        })
}

fn branches_panel(s: &App, status: &GitStatus, k: &Kit) -> El {
    let mut body = col().w_full().gap(7.0).padding(10.0);
    let current = status.branch.clone().unwrap_or_else(|| "HEAD".to_owned());
    body = body.child(
        row()
            .w_full()
            .gap(6.0)
            .center_y()
            .child(icon(&own::GIT, 13.0).color(green()))
            .child(
                text(current)
                    .font(ui(10.4, 610.0))
                    .color(text_hi())
                    .grow(1.0)
                    .truncate(),
            )
            .child(
                text(format!("↑{} ↓{}", status.ahead, status.behind))
                    .font(mono(8.6))
                    .color(text_low()),
            ),
    );
    body = body.child(
        TextInput::new(&s.git_aux.new_branch)
            .label("新分支名称")
            .placeholder("例如 feature/editor")
            .width(None)
            .on_edit(|s: &mut App| &mut s.git_aux.new_branch)
            .on_submit(|s: &mut App, _| s.create_git_branch())
            .build(k)
            .key("git-new-branch"),
    );
    body = body.child(
        Button::new("创建并切换")
            .variant(ButtonVariant::Submit)
            .control_size(ControlSize::Small)
            .on_press(App::create_git_branch)
            .build(k)
            .w_full(),
    );
    if let Some(error) = s.git_aux.error.as_ref() {
        body = body.child(text(error).font(ui(9.4, 440.0)).color(red()).wrap());
    }
    if s.git_aux.branches.is_empty() {
        body = body.child(git_empty_message("仓库尚无本地分支。"));
    }
    for (index, branch) in s.git_aux.branches.iter().enumerate() {
        let name = branch.name.clone();
        let merge_name = branch.name.clone();
        let is_current = branch.current;
        let mut item = row()
            .key(format!("git-branch-{index}"))
            .w_full()
            .min_h(36.0)
            .gap(5.0)
            .center_y()
            .radius(5.0)
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(1.0)
                    .focusable(true)
                    .focus_fill(Color::WHITE.alpha(0.06))
                    .no_focus_ring()
                    .role("button")
                    .on_press(move |s: &mut App| s.switch_git_branch(name.clone()))
                    .child(
                        row()
                            .w_full()
                            .gap(5.0)
                            .center_y()
                            .child(
                                text(branch.name.clone())
                                    .font(ui(9.8, if is_current { 610.0 } else { 470.0 }))
                                    .color(if is_current { text_hi() } else { text_mid() })
                                    .truncate(),
                            )
                            .child(if is_current {
                                text("当前").font(ui(8.4, 580.0)).color(blue_soft())
                            } else {
                                el()
                            }),
                    )
                    .child(
                        text(branch.last_subject.clone())
                            .font(ui(8.8, 420.0))
                            .color(text_low())
                            .truncate(),
                    ),
            );
        if !is_current && !status.detached {
            item = item.child(
                Button::new("合并")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut App| s.merge_git_branch(merge_name.clone()))
                    .build(k)
                    .key(format!("git-branch-merge-{index}")),
            );
        }
        if is_current {
            item = item.fill(blue().alpha(0.10));
        }
        body = body.child(item);
    }
    body
}

fn history_panel(s: &App, k: &Kit) -> El {
    let _ = k;
    let mut body = col().w_full().gap(2.0).padding(8.0);
    if s.git_aux.history.is_empty() {
        return git_empty_message("当前分支还没有提交记录。");
    }
    for (index, commit) in s.git_aux.history.iter().enumerate() {
        let hash = commit.hash.clone();
        body = body.child(
            row()
                .key(format!("git-history-{index}"))
                .w_full()
                .min_h(44.0)
                .px(5.0)
                .gap(7.0)
                .center_y()
                .radius(5.0)
                .hover_fill(Color::WHITE.alpha(0.04))
                .focusable(true)
                .focus_fill(Color::WHITE.alpha(0.06))
                .no_focus_ring()
                .role("button")
                .on_press(move |s: &mut App| s.open_git_commit_diff(&hash))
                .child(
                    col()
                        .w(9.0)
                        .center()
                        .child(el().size(6.0, 6.0).radius(3.0).fill(blue())),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(commit.subject.clone())
                                .font(ui(9.7, 500.0))
                                .color(text_mid())
                                .truncate(),
                        )
                        .child(
                            row()
                                .w_full()
                                .gap(5.0)
                                .child(
                                    text(commit.short_hash.clone())
                                        .font(mono(8.4))
                                        .color(blue_soft()),
                                )
                                .child(
                                    text(commit.author.clone())
                                        .font(ui(8.7, 420.0))
                                        .color(text_low())
                                        .grow(1.0)
                                        .truncate(),
                                ),
                        ),
                ),
        );
    }
    body
}

fn stashes_panel(s: &App, k: &Kit) -> El {
    let mut body = col().w_full().gap(7.0).padding(10.0);
    body = body
        .child(
            TextInput::new(&s.git_aux.stash_message)
                .label("Stash 说明")
                .placeholder("可选说明")
                .width(None)
                .on_edit(|s: &mut App| &mut s.git_aux.stash_message)
                .on_submit(|s: &mut App, _| s.stash_git_changes())
                .build(k)
                .key("git-stash-message"),
        )
        .child(
            Checkbox::new(s.git_aux.stash_include_untracked)
                .label("同时保存未跟踪文件")
                .on_toggle(|s: &mut App| {
                    s.git_aux.stash_include_untracked = !s.git_aux.stash_include_untracked
                })
                .build(k)
                .key("git-stash-include-untracked"),
        )
        .child(
            Button::new("保存当前更改")
                .variant(ButtonVariant::Submit)
                .control_size(ControlSize::Small)
                .on_press(App::stash_git_changes)
                .build(k)
                .w_full(),
        );
    if s.git_aux.stashes.is_empty() {
        body = body.child(git_empty_message("没有已保存的 Stash。"));
    }
    for (index, stash) in s.git_aux.stashes.iter().enumerate() {
        let pop_index = stash.index;
        let drop_index = stash.index;
        let drop_message = stash.message.clone();
        body = body.child(
            col()
                .key(format!("git-stash-{index}"))
                .w_full()
                .gap(5.0)
                .padding(7.0)
                .radius(6.0)
                .fill(Color::WHITE.alpha(0.025))
                .child(
                    text(stash.message.clone())
                        .font(ui(9.8, 500.0))
                        .color(text_mid())
                        .wrap(),
                )
                .child(
                    text(format!("{} · {}", stash.selector, stash.date))
                        .font(mono(8.3))
                        .color(text_low())
                        .truncate(),
                )
                .child(
                    row()
                        .w_full()
                        .gap(4.0)
                        .child(
                            Button::new("恢复")
                                .variant(ButtonVariant::Submit)
                                .control_size(ControlSize::Small)
                                .on_press(move |s: &mut App| s.pop_git_stash(pop_index))
                                .build(k)
                                .key(format!("git-stash-pop-{index}")),
                        )
                        .child(
                            Button::new("删除")
                                .variant(ButtonVariant::Danger)
                                .control_size(ControlSize::Small)
                                .on_press(move |s: &mut App| {
                                    s.request_drop_git_stash(drop_index, &drop_message)
                                })
                                .build(k)
                                .key(format!("git-stash-drop-{index}")),
                        ),
                ),
        );
    }
    body
}

pub(super) fn diff_island(s: &App, k: &Kit) -> El {
    let Some(view) = s.git_aux.diff.as_ref() else {
        return el();
    };
    let (added, removed) = diff_stats(&view.patch);
    let mut header = row()
        .key("git-diff-header")
        .w_full()
        .h(40.0)
        .pl(12.0)
        .pr(7.0)
        .gap(6.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], line())
        .child(icon(&own::GIT, 14.0).color(blue_soft()))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(0.5)
                .child(
                    text(view.title.clone())
                        .font(ui(10.5, 600.0))
                        .color(text_hi())
                        .truncate(),
                )
                .child(
                    text(view.subtitle.clone())
                        .font(ui(8.8, 430.0))
                        .color(text_low())
                        .truncate(),
                ),
        )
        .child(text(format!("+{added}")).font(mono(8.8)).color(green()))
        .child(text(format!("−{removed}")).font(mono(8.8)).color(red()));
    if let GitDiffSource::Working { path, staged } = &view.source {
        if let Some(other_stage) = view.other_stage {
            header = header.child(
                Button::new(if other_stage {
                    "查看暂存区"
                } else {
                    "查看工作区"
                })
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press({
                    let path = path.clone();
                    move |s: &mut App| s.open_git_diff_for_path(&path, other_stage)
                })
                .build(k),
            );
        }
        let open_path = path.clone();
        header = header.child(
            Button::new("编辑文件")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    if let Some(root) = s.git_status.as_ref().map(|status| status.repo_root.clone())
                    {
                        s.close_git_diff();
                        s.open_git_change(&root, &open_path, tx);
                    }
                })
                .build(k),
        );
        if *staged {
            let unstage_path = path.clone();
            header = header.child(
                Button::new("取消全部暂存")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut App| s.unstage_path(unstage_path.clone()))
                    .build(k)
                    .key("git-diff-unstage-all"),
            );
        } else {
            let stage_path = path.clone();
            header = header.child(
                Button::new("全部暂存")
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut App| s.stage_path(stage_path.clone()))
                    .build(k)
                    .key("git-diff-stage-all"),
            );
        }
    }
    header = header.child(
        Button::new("关闭")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(App::close_git_diff)
            .build(k)
            .key("git-diff-close"),
    );

    let (lines, truncated) = parse_diff_lines(&view.patch, GIT_DIFF_LINE_LIMIT);
    let content = if lines.is_empty() {
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .center()
            .gap(5.0)
            .child(
                text("没有可显示的文本差异")
                    .font(ui(11.0, 540.0))
                    .color(text_mid()),
            )
            .child(
                text("文件可能是二进制，或当前区域已经没有更改。")
                    .font(ui(9.5, 430.0))
                    .color(text_low()),
            )
    } else {
        let mut rows = col().key("git-diff-lines").w_full().padding(6.0).gap(1.0);
        for (index, line) in lines.iter().enumerate() {
            rows = rows.child(diff_line_row(view, line, index, k));
        }
        if truncated {
            rows = rows.child(
                row().w_full().padding(8.0).child(
                    text(format!("差异较长，仅显示前 {GIT_DIFF_LINE_LIMIT} 行。"))
                        .font(ui(9.5, 480.0))
                        .color(theme::warning()),
                ),
            );
        }
        col()
            .key("git-diff-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(rows)
    };
    col()
        .key("git-diff-island")
        .w_full()
        .h_full()
        .min_h(0.0)
        .radius(0.0)
        .fill(panel())
        .clip_rounded(0.0)
        .child(header)
        .child(content)
}

fn diff_line_row(view: &GitDiffView, line: &DiffLine, index: usize, k: &Kit) -> El {
    match line.kind {
        DiffLineKind::Hunk => {
            let hunk_index = line.hunk.unwrap_or(0);
            let mut item = row()
                .key(format!("git-diff-line-{index}"))
                .w_full()
                .min_h(28.0)
                .px(8.0)
                .py(3.0)
                .gap(5.0)
                .center_y()
                .radius(4.0)
                .fill(blue().alpha(0.09))
                .child(
                    text(line.text.clone())
                        .font(mono(9.4))
                        .color(blue_soft())
                        .grow(1.0)
                        .wrap()
                        .selectable(true),
                );
            if view.hunk_actions {
                let GitDiffSource::Working { staged, .. } = view.source else {
                    return item;
                };
                if staged {
                    item = item.child(
                        Button::new("取消暂存")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Small)
                            .on_press(move |s: &mut App| {
                                s.apply_git_hunk(hunk_index, GitHunkOperation::Unstage)
                            })
                            .build(k)
                            .key(format!("git-hunk-unstage-{hunk_index}")),
                    );
                } else {
                    item = item
                        .child(
                            Button::new("暂存")
                                .variant(ButtonVariant::Ghost)
                                .control_size(ControlSize::Small)
                                .on_press(move |s: &mut App| {
                                    s.apply_git_hunk(hunk_index, GitHunkOperation::Stage)
                                })
                                .build(k)
                                .key(format!("git-hunk-stage-{hunk_index}")),
                        )
                        .child(
                            Button::new("丢弃")
                                .variant(ButtonVariant::Danger)
                                .control_size(ControlSize::Small)
                                .on_press(move |s: &mut App| s.request_discard_git_hunk(hunk_index))
                                .build(k)
                                .key(format!("git-hunk-discard-{hunk_index}")),
                        );
                }
            }
            item
        }
        DiffLineKind::Added
        | DiffLineKind::Removed
        | DiffLineKind::Context
        | DiffLineKind::Note
        | DiffLineKind::Meta => {
            let (fill, color) = match line.kind {
                DiffLineKind::Added => (green().alpha(0.10), Color::srgb(0xA7D8B9)),
                DiffLineKind::Removed => (red().alpha(0.10), Color::srgb(0xE6A2A8)),
                DiffLineKind::Note | DiffLineKind::Meta => (Color::TRANSPARENT, text_low()),
                _ => (Color::TRANSPARENT, text_mid()),
            };
            let mut item = row()
                .key(format!("git-diff-line-{index}"))
                .w_full()
                .min_h(22.0)
                .px(9.0)
                .py(2.0)
                .radius(3.0)
                .fill(fill)
                .child(
                    text(line.text.clone())
                        .font(mono(9.4))
                        .color(color)
                        .grow(1.0)
                        .wrap()
                        .selectable(true),
                );
            if matches!(line.kind, DiffLineKind::Note | DiffLineKind::Meta) {
                item = item.fill(panel_raised());
            }
            item
        }
    }
}

pub(super) fn confirm_overlay(s: &App, k: &Kit, window_height: f32) -> El {
    let Some(dialog) = s.git_confirm.as_ref() else {
        return el();
    };
    let (top, card_max_height) = super::pages::dialog_vertical_bounds(window_height, 110.0, 320.0);
    col()
        .key("git-confirm-layer")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .items_center()
        .justify_start()
        .pt(top)
        .px(16.0)
        .fill(Color::BLACK.alpha(0.56))
        .role("dialog")
        .label(dialog.title.clone())
        .child(
            col()
                .key("git-confirm-dialog")
                .w_full()
                .max_w(440.0)
                .min_w(0.0)
                .max_h(card_max_height)
                .padding(14.0)
                .gap(10.0)
                .radius(6.0)
                .fill(panel_raised())
                .border(1.0, line())
                .child(
                    text(dialog.title.clone())
                        .font(ui(12.5, 650.0))
                        .color(text_hi()),
                )
                .child(
                    col()
                        .key("git-confirm-message")
                        .w_full()
                        .shrink()
                        .min_h(0.0)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(
                            text(dialog.message.clone())
                                .font(ui(10.5, 450.0))
                                .color(text_mid())
                                .wrap(),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .center_y()
                        .child(el().grow(1.0))
                        .child(
                            Button::new("取消")
                                .variant(ButtonVariant::Ghost)
                                .control_size(ControlSize::Small)
                                .on_press(|s: &mut App| s.git_confirm = None)
                                .build(k),
                        )
                        .child(
                            Button::new("确认")
                                .variant(ButtonVariant::Danger)
                                .control_size(ControlSize::Small)
                                .on_press(App::confirm_git_action)
                                .build(k)
                                .key("git-confirm-accept"),
                        ),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_parser_marks_hunks_and_changed_lines() {
        let patch = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,2 +1,2 @@\n-old\n+new\n same\n@@ -8 +8 @@\n-tail\n+tail2\n";
        let (lines, truncated) = parse_diff_lines(patch, 100);
        assert!(!truncated);
        assert_eq!(
            lines
                .iter()
                .map(|line| (line.kind, line.hunk))
                .collect::<Vec<_>>(),
            vec![
                (DiffLineKind::Hunk, Some(0)),
                (DiffLineKind::Removed, Some(0)),
                (DiffLineKind::Added, Some(0)),
                (DiffLineKind::Context, Some(0)),
                (DiffLineKind::Hunk, Some(1)),
                (DiffLineKind::Removed, Some(1)),
                (DiffLineKind::Added, Some(1)),
            ]
        );
    }

    #[test]
    fn diff_parser_reports_truncation_without_losing_order() {
        let patch = "@@ -1 +1 @@\n-a\n+b\n+c\n";
        let (lines, truncated) = parse_diff_lines(patch, 3);
        assert!(truncated);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[2].text, "+b");
    }

    #[test]
    fn diff_stats_ignore_file_header_markers() {
        let patch = "--- a/a\n+++ b/a\n@@ -1 +1 @@\n-old\n+new\n+mix\n";
        assert_eq!(diff_stats(patch), (2, 1));
    }
}
