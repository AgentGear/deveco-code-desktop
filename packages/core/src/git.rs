use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const GIT_REMOTE_TIMEOUT: Duration = Duration::from_secs(300);
const GIT_REMOTE_OUTPUT_LIMIT: usize = 256 * 1024;
const GIT_REMOTE_OUTPUT_TRUNCATED: &[u8] = b"[... earlier git output truncated ...]\n";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Unmerged,
    Untracked,
    Other,
}

impl GitChangeKind {
    pub fn code(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Copied => "C",
            Self::TypeChanged => "T",
            Self::Unmerged => "U",
            Self::Untracked => "?",
            Self::Other => "•",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Modified => "已修改",
            Self::Added => "已新增",
            Self::Deleted => "已删除",
            Self::Renamed => "已重命名",
            Self::Copied => "已复制",
            Self::TypeChanged => "类型变化",
            Self::Unmerged => "合并冲突",
            Self::Untracked => "未跟踪",
            Self::Other => "已变化",
        }
    }

    fn from_code(code: u8) -> Self {
        match code {
            b'M' => Self::Modified,
            b'A' => Self::Added,
            b'D' => Self::Deleted,
            b'R' => Self::Renamed,
            b'C' => Self::Copied,
            b'T' => Self::TypeChanged,
            b'U' => Self::Unmerged,
            b'?' => Self::Untracked,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitChange {
    /// Path relative to [`GitStatus::repo_root`], using Git's `/` separators.
    pub path: String,
    pub original_path: Option<String>,
    pub kind: GitChangeKind,
    pub staged: bool,
    pub unstaged: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitStatus {
    pub repo_root: PathBuf,
    pub branch: Option<String>,
    pub detached: bool,
    pub merge_in_progress: bool,
    pub rebase_in_progress: bool,
    pub rebase_branch: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub has_head: bool,
    pub changes: Vec<GitChange>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitWorktree {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub main: bool,
    pub detached: bool,
    pub bare: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitWorktreeCreateResult {
    pub path: PathBuf,
    pub branch: String,
    pub repo_root: PathBuf,
}

impl GitStatus {
    pub fn staged_count(&self) -> usize {
        self.changes.iter().filter(|change| change.staged).count()
    }

    pub fn unstaged_count(&self) -> usize {
        self.changes.iter().filter(|change| change.unstaged).count()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitCommit {
    pub hash: String,
    pub short_hash: String,
    pub subject: String,
    pub author: String,
    pub date: String,
    pub refs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitBranch {
    pub name: String,
    pub current: bool,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub short_hash: String,
    pub last_subject: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRemote {
    pub name: String,
    pub fetch_url: String,
    pub push_url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitRemoteOperation {
    Fetch,
    Pull,
    Push,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRemoteResult {
    pub operation: GitRemoteOperation,
    pub remote: String,
    pub branch: Option<String>,
    pub output: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitMergeOutcome {
    AlreadyUpToDate,
    FastForwarded,
    Merged,
    Conflicts { paths: Vec<String> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitMergeResult {
    pub current_branch: String,
    pub source_branch: String,
    pub outcome: GitMergeOutcome,
    pub output: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitRebaseOutcome {
    AlreadyUpToDate,
    Completed,
    Conflicts { paths: Vec<String> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRebaseResult {
    pub branch: String,
    pub target: String,
    pub outcome: GitRebaseOutcome,
    pub output: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRebaseContinueResult {
    pub branch: Option<String>,
    pub outcome: GitRebaseOutcome,
    pub output: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitStashEntry {
    pub index: usize,
    pub selector: String,
    pub message: String,
    pub date: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitError {
    NotRepository,
    Unavailable(String),
    InvalidPath(String),
    InvalidBranchName(String),
    InvalidRemoteName(String),
    InvalidCommit(String),
    EmptyMessage,
    Command(String),
}

impl std::fmt::Display for GitError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotRepository => formatter.write_str("当前工作区不是 Git 仓库"),
            Self::Unavailable(message) => write!(formatter, "无法启动 Git：{message}"),
            Self::InvalidPath(path) => write!(formatter, "拒绝不安全的 Git 路径：{path}"),
            Self::InvalidBranchName(message) => write!(formatter, "Git 分支名无效：{message}"),
            Self::InvalidRemoteName(name) => write!(formatter, "Git 远端名无效：`{name}`"),
            Self::InvalidCommit(hash) => write!(formatter, "Git 提交引用无效：{hash}"),
            Self::EmptyMessage => formatter.write_str("提交信息不能为空"),
            Self::Command(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for GitError {}

pub fn git_status(root: &Path) -> Result<GitStatus, GitError> {
    let top = run_git(root, &["rev-parse", "--show-toplevel"], false)?;
    if !top.status.success() {
        let message = command_message(&top);
        return if top.status.code() == Some(128)
            && (message
                .to_ascii_lowercase()
                .contains("not a git repository")
                || message.contains("不是一个 git 仓库"))
        {
            Err(GitError::NotRepository)
        } else {
            Err(GitError::Command(message))
        };
    }
    let repo_root = PathBuf::from(String::from_utf8_lossy(&top.stdout).trim());
    let output = run_git(
        &repo_root,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--untracked-files=all",
        ],
        true,
    )?;
    if !output.status.success() {
        return Err(GitError::Command(command_message(&output)));
    }
    let mut status = parse_porcelain_v2(&repo_root, &output.stdout);
    status.merge_in_progress = git_merge_in_progress(&repo_root);
    status.rebase_in_progress = git_rebase_in_progress(&repo_root);
    status.rebase_branch = if status.rebase_in_progress {
        git_rebase_branch_name(&repo_root)
    } else {
        None
    };
    Ok(status)
}

pub fn parse_porcelain_v2(repo_root: &Path, output: &[u8]) -> GitStatus {
    let mut status = GitStatus {
        repo_root: repo_root.to_path_buf(),
        branch: None,
        detached: false,
        merge_in_progress: false,
        rebase_in_progress: false,
        rebase_branch: None,
        ahead: 0,
        behind: 0,
        has_head: false,
        changes: Vec::new(),
    };
    let records: Vec<&[u8]> = output.split(|byte| *byte == 0).collect();
    let mut index = 0;
    while index < records.len() {
        let record = records[index];
        index += 1;
        if record.is_empty() {
            continue;
        }
        if record.starts_with(b"#") {
            let line = String::from_utf8_lossy(record);
            if let Some(value) = line.strip_prefix("# branch.head ") {
                if value == "(detached)" {
                    status.detached = true;
                    status.branch = None;
                } else {
                    status.branch = Some(value.to_owned());
                }
            } else if let Some(value) = line.strip_prefix("# branch.oid ") {
                status.has_head = value != "(initial)";
            } else if let Some(value) = line.strip_prefix("# branch.ab ") {
                for part in value.split_whitespace() {
                    if let Some(count) = part.strip_prefix('+') {
                        status.ahead = count.parse().unwrap_or(0);
                    } else if let Some(count) = part.strip_prefix('-') {
                        status.behind = count.parse().unwrap_or(0);
                    }
                }
            }
            continue;
        }
        match record[0] {
            b'1' if record.starts_with(b"1 ") => {
                let mut fields = record.splitn(9, |byte| *byte == b' ');
                let _ = fields.next();
                let xy = fields.next().unwrap_or_default();
                for _ in 0..6 {
                    let _ = fields.next();
                }
                if let Some(path) = fields.next() {
                    status
                        .changes
                        .push(change_from_xy(xy, path_from_bytes(path), None));
                }
            }
            b'2' if record.starts_with(b"2 ") => {
                let mut fields = record.splitn(10, |byte| *byte == b' ');
                let _ = fields.next();
                let xy = fields.next().unwrap_or_default();
                for _ in 0..6 {
                    let _ = fields.next();
                }
                let _ = fields.next();
                let path = fields.next().map(path_from_bytes);
                let original = records.get(index).map(|raw| path_from_bytes(raw));
                index += 1;
                if let Some(path) = path {
                    status.changes.push(change_from_xy(xy, path, original));
                }
            }
            b'u' if record.starts_with(b"u ") => {
                let mut fields = record.splitn(11, |byte| *byte == b' ');
                let _ = fields.next();
                let _ = fields.next();
                for _ in 0..8 {
                    let _ = fields.next();
                }
                if let Some(path) = fields.next() {
                    status.changes.push(GitChange {
                        path: path_from_bytes(path),
                        original_path: None,
                        kind: GitChangeKind::Unmerged,
                        staged: false,
                        unstaged: true,
                    });
                }
            }
            b'?' if record.starts_with(b"? ") => {
                status.changes.push(GitChange {
                    path: path_from_bytes(&record[2..]),
                    original_path: None,
                    kind: GitChangeKind::Untracked,
                    staged: false,
                    unstaged: true,
                });
            }
            _ => {}
        }
    }
    status.changes.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.original_path.cmp(&right.original_path))
    });
    status
}

fn change_from_xy(xy: &[u8], path: String, original_path: Option<String>) -> GitChange {
    let index = xy.first().copied().unwrap_or(b'.');
    let worktree = xy.get(1).copied().unwrap_or(b'.');
    let staged = index != b'.' && index != b' ' && index != b'?';
    let unstaged = worktree != b'.' && worktree != b' ' && worktree != b'?';
    let kind = if staged {
        GitChangeKind::from_code(index)
    } else {
        GitChangeKind::from_code(worktree)
    };
    let kind = if kind == GitChangeKind::Other && original_path.is_some() {
        GitChangeKind::Renamed
    } else {
        kind
    };
    GitChange {
        path,
        original_path,
        kind,
        staged,
        unstaged,
    }
}

fn path_from_bytes(path: &[u8]) -> String {
    String::from_utf8_lossy(path).into_owned()
}

fn git_merge_in_progress(root: &Path) -> bool {
    let Ok(output) = run_git(root, &["rev-parse", "--git-path", "MERGE_HEAD"], true) else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    let path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    let path = if path.is_absolute() {
        path
    } else {
        root.join(path)
    };
    fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}

fn git_metadata_path(root: &Path, name: &str) -> Option<PathBuf> {
    let output = run_git(root, &["rev-parse", "--git-path", name], true).ok()?;
    if !output.status.success() {
        return None;
    }
    let path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    Some(if path.is_absolute() {
        path
    } else {
        root.join(path)
    })
}

fn git_rebase_in_progress(root: &Path) -> bool {
    git_metadata_path(root, "rebase-merge")
        .is_some_and(|path| fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()))
        || git_metadata_path(root, "rebase-apply/rebasing")
            .is_some_and(|path| fs::metadata(path).is_ok_and(|metadata| metadata.is_file()))
}

fn git_rebase_branch_name(root: &Path) -> Option<String> {
    for name in ["rebase-merge/head-name", "rebase-apply/head-name"] {
        let Some(path) = git_metadata_path(root, name) else {
            continue;
        };
        let Ok(value) = fs::read_to_string(path) else {
            continue;
        };
        let value = value.trim();
        if let Some(branch) = value.strip_prefix("refs/heads/")
            && !branch.is_empty()
        {
            return Some(branch.to_owned());
        }
    }
    None
}

fn reject_active_git_operation(root: &Path, action: &str) -> Result<(), GitError> {
    if git_merge_in_progress(root) {
        return Err(GitError::Command(format!(
            "请先完成或放弃当前合并，再{action}"
        )));
    }
    if git_rebase_in_progress(root) {
        return Err(GitError::Command(format!(
            "请先继续或放弃当前变基，再{action}"
        )));
    }
    Ok(())
}

fn validate_git_path(path: &str) -> Result<(), GitError> {
    if path.is_empty() || path.contains('\0') || path.starts_with('/') || path.starts_with('\\') {
        return Err(GitError::InvalidPath(path.to_owned()));
    }
    if Path::new(path).components().any(|component| {
        matches!(
            component,
            Component::ParentDir | Component::RootDir | Component::Prefix(_) | Component::CurDir
        )
    }) {
        return Err(GitError::InvalidPath(path.to_owned()));
    }
    Ok(())
}

pub fn git_stage(root: &Path, paths: &[String]) -> Result<(), GitError> {
    if paths.is_empty() {
        return Ok(());
    }
    for path in paths {
        validate_git_path(path)?;
    }
    let mut arguments = vec!["add".to_owned(), "--".to_owned()];
    arguments.extend(paths.iter().cloned());
    run_git_checked(root, &arguments)
}

pub fn git_unstage(root: &Path, paths: &[String], has_head: bool) -> Result<(), GitError> {
    if paths.is_empty() {
        return Ok(());
    }
    for path in paths {
        validate_git_path(path)?;
    }
    let repo_root = repository_root(root)?;
    reject_active_git_operation(&repo_root, "取消暂存")?;
    let mut arguments = if has_head {
        vec![
            "reset".to_owned(),
            "-q".to_owned(),
            "HEAD".to_owned(),
            "--".to_owned(),
        ]
    } else {
        vec![
            "rm".to_owned(),
            "--cached".to_owned(),
            "-q".to_owned(),
            "--ignore-unmatch".to_owned(),
            "--".to_owned(),
        ]
    };
    arguments.extend(paths.iter().cloned());
    run_git_checked(&repo_root, &arguments)
}

pub fn git_commit(root: &Path, message: &str) -> Result<(), GitError> {
    let message = message.trim();
    if message.is_empty() {
        return Err(GitError::EmptyMessage);
    }
    let repo_root = repository_root(root)?;
    if git_rebase_in_progress(&repo_root) {
        return Err(GitError::Command(
            "正在变基，请先解决冲突并点击“继续变基”，或放弃变基".to_owned(),
        ));
    }
    run_git_checked(
        &repo_root,
        &["commit".to_owned(), "-m".to_owned(), message.to_owned()],
    )
}

pub fn git_init(root: &Path) -> Result<(), GitError> {
    run_git_checked(root, &["init".to_owned()])
}

/// Returns up to `limit` commits from `HEAD`, newest first. An unborn repository yields an empty
/// list instead of an error.
pub fn git_log(root: &Path, limit: usize) -> Result<Vec<GitCommit>, GitError> {
    let repo_root = repository_root(root)?;
    let limit = limit.clamp(1, 200);
    let head = run_git(
        &repo_root,
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        true,
    )?;
    if !head.status.success() {
        return Ok(Vec::new());
    }
    let max_count = format!("--max-count={limit}");
    let format = "--pretty=format:%H%x1f%h%x1f%s%x1f%an%x1f%aI%x1f%D%x1e";
    let output = run_git(&repo_root, &["log", &max_count, format], true)?;
    if !output.status.success() {
        return Err(GitError::Command(command_message(&output)));
    }
    Ok(parse_git_log(&String::from_utf8_lossy(&output.stdout)))
}

pub fn parse_git_log(output: &str) -> Vec<GitCommit> {
    output
        .split('\x1e')
        .filter_map(|record| {
            let record = record.trim_start_matches(['\n', '\r']);
            if record.is_empty() {
                return None;
            }
            let fields: Vec<&str> = record.split('\x1f').collect();
            if fields.len() < 6 {
                return None;
            }
            let refs = fields[5]
                .split(',')
                .map(str::trim)
                .filter(|reference| !reference.is_empty())
                .map(str::to_owned)
                .collect();
            Some(GitCommit {
                hash: fields[0].to_owned(),
                short_hash: fields[1].to_owned(),
                subject: fields[2].to_owned(),
                author: fields[3].to_owned(),
                date: fields[4].to_owned(),
                refs,
            })
        })
        .collect()
}

pub fn git_branches(root: &Path) -> Result<Vec<GitBranch>, GitError> {
    let repo_root = repository_root(root)?;
    let output = run_git(
        &repo_root,
        &[
            "for-each-ref",
            "--sort=refname",
            "--format=%(refname:short)%00%(HEAD)%00%(upstream:short)%00%(upstream:track)%00%(objectname:short)%00%(contents:subject)",
            "refs/heads",
        ],
        true,
    )?;
    if !output.status.success() {
        return Err(GitError::Command(command_message(&output)));
    }
    Ok(parse_git_branches(&String::from_utf8_lossy(&output.stdout)))
}

pub fn parse_git_branches(output: &str) -> Vec<GitBranch> {
    output
        .split('\n')
        .filter_map(|line| {
            if line.is_empty() {
                return None;
            }
            let fields: Vec<&str> = line.split('\0').collect();
            if fields.len() < 6 {
                return None;
            }
            let name = fields[0].trim();
            if name.is_empty() {
                return None;
            }
            let upstream = fields[2].trim();
            let track = fields[3].trim();
            Some(GitBranch {
                name: name.to_owned(),
                current: fields[1].trim() == "*",
                upstream: (!upstream.is_empty()).then(|| upstream.to_owned()),
                ahead: track_number(track, "ahead"),
                behind: track_number(track, "behind"),
                short_hash: fields[4].trim().to_owned(),
                last_subject: fields[5].trim().to_owned(),
            })
        })
        .collect()
}

pub fn git_worktrees(root: &Path) -> Result<Vec<GitWorktree>, GitError> {
    let repo_root = repository_root(root)?;
    let output = run_git(&repo_root, &["worktree", "list", "--porcelain", "-z"], true)?;
    if !output.status.success() {
        return Err(GitError::Command(command_message(&output)));
    }
    Ok(parse_git_worktrees(&String::from_utf8_lossy(
        &output.stdout,
    )))
}

fn parse_git_worktrees(output: &str) -> Vec<GitWorktree> {
    let mut worktrees = Vec::new();
    let mut current: Option<GitWorktree> = None;
    let flush = |worktrees: &mut Vec<GitWorktree>, current: &mut Option<GitWorktree>| {
        if let Some(worktree) = current.take() {
            worktrees.push(worktree);
        }
    };
    for token in output.split('\0') {
        if token.is_empty() {
            continue;
        }
        if let Some(path) = token.strip_prefix("worktree ") {
            flush(&mut worktrees, &mut current);
            current = Some(GitWorktree {
                path: PathBuf::from(path),
                branch: None,
                head: None,
                main: worktrees.is_empty(),
                detached: false,
                bare: false,
            });
            continue;
        }
        let Some(worktree) = current.as_mut() else {
            continue;
        };
        if let Some(head) = token.strip_prefix("HEAD ") {
            if !head.chars().all(|character| character == '0') {
                worktree.head = Some(head.to_owned());
            }
        } else if let Some(branch) = token.strip_prefix("branch ") {
            worktree.branch = branch
                .strip_prefix("refs/heads/")
                .or(Some(branch))
                .filter(|branch| !branch.is_empty())
                .map(str::to_owned);
        } else if token == "detached" {
            worktree.detached = true;
        } else if token == "bare" {
            worktree.bare = true;
        }
    }
    flush(&mut worktrees, &mut current);
    worktrees
}

fn track_number(track: &str, label: &str) -> u32 {
    let marker = format!("{label} ");
    let Some(index) = track.find(&marker) else {
        return 0;
    };
    track[index + marker.len()..]
        .split(|character: char| !character.is_ascii_digit())
        .next()
        .and_then(|digits| digits.parse().ok())
        .unwrap_or(0)
}

pub fn git_create_branch(root: &Path, name: &str, checkout: bool) -> Result<(), GitError> {
    let repo_root = repository_root(root)?;
    let name = validate_branch_name(name)?;
    reject_active_git_operation(&repo_root, "创建分支")?;
    if checkout {
        run_git_checked(
            &repo_root,
            &["switch".to_owned(), "-c".to_owned(), name.to_owned()],
        )
    } else {
        run_git_checked(&repo_root, &["branch".to_owned(), name.to_owned()])
    }
}

/// Resolves the destination for a new linked worktree without creating it.
///
/// The destination is always placed below `parent`, never inside the repository. Branch separators
/// and characters unsafe in directory names are replaced, and existing paths receive `-2`, `-3`,
/// and later suffixes so a worktree can never overwrite unrelated data.
pub fn git_worktree_destination(
    root: &Path,
    parent: &Path,
    branch: &str,
) -> Result<PathBuf, GitError> {
    let repo_root = repository_root(root)?;
    let repo_root = canonicalize_git_path(&repo_root).unwrap_or(repo_root);
    let branch = validate_branch_name(branch)?;
    let parent = resolve_worktree_parent(parent)?;
    if parent == repo_root || parent.starts_with(&repo_root) {
        return Err(GitError::InvalidPath(parent.display().to_string()));
    }
    let base = worktree_folder_name(branch);
    let first = parent.join(&base);
    if !path_exists(&first) {
        return Ok(first);
    }
    for suffix in 2..=10_000_u32 {
        let candidate = parent.join(format!("{base}-{suffix}"));
        if !path_exists(&candidate) {
            return Ok(candidate);
        }
    }
    Err(GitError::Command(format!(
        "无法为分支 `{branch}` 分配不冲突的工作树目录：{}",
        parent.display()
    )))
}

/// Creates a linked Git worktree and a matching local branch from the current `HEAD`.
pub fn git_worktree_add(
    root: &Path,
    parent: &Path,
    branch: &str,
) -> Result<GitWorktreeCreateResult, GitError> {
    let repo_root = repository_root(root)?;
    let repo_root = canonicalize_git_path(&repo_root).unwrap_or(repo_root);
    let branch = validate_branch_name(branch)?.to_owned();
    reject_active_git_operation(&repo_root, "新建 Git 工作树")?;
    let head = run_git(
        &repo_root,
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        true,
    )?;
    if !head.status.success() {
        return Err(GitError::Command(
            "请先在仓库中创建首次提交，再新建 Git 工作树".to_owned(),
        ));
    }
    let reference = format!("refs/heads/{branch}");
    let existing = run_git(
        &repo_root,
        &["show-ref", "--verify", "--quiet", reference.as_str()],
        true,
    )?;
    if existing.status.success() {
        return Err(GitError::InvalidBranchName(format!(
            "本地分支 `{branch}` 已存在"
        )));
    }
    if existing.status.code() != Some(1) {
        return Err(GitError::Command(command_message(&existing)));
    }
    let destination = git_worktree_destination(&repo_root, parent, &branch)?;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            GitError::Command(format!(
                "无法创建工作树父目录 {}：{error}",
                parent.display()
            ))
        })?;
    }
    let destination_text = destination
        .to_str()
        .ok_or_else(|| GitError::InvalidPath(destination.display().to_string()))?;
    run_git_checked(
        &repo_root,
        &[
            "worktree".to_owned(),
            "add".to_owned(),
            "-b".to_owned(),
            branch.clone(),
            destination_text.to_owned(),
            "HEAD".to_owned(),
        ],
    )?;
    Ok(GitWorktreeCreateResult {
        path: destination,
        branch,
        repo_root,
    })
}

fn resolve_worktree_parent(parent: &Path) -> Result<PathBuf, GitError> {
    if parent.as_os_str().is_empty()
        || parent
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(GitError::InvalidPath(parent.display().to_string()));
    }
    let absolute = if parent.is_absolute() {
        parent.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| GitError::Command(format!("无法确定工作树父目录：{error}")))?
            .join(parent)
    };
    let mut existing = absolute.as_path();
    let mut missing = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            return Err(GitError::InvalidPath(parent.display().to_string()));
        };
        missing.push(name.to_os_string());
        let Some(next) = existing.parent() else {
            return Err(GitError::InvalidPath(parent.display().to_string()));
        };
        existing = next;
    }
    if !existing.is_dir() {
        return Err(GitError::Command(format!(
            "工作树父目录不是文件夹：{}",
            existing.display()
        )));
    }
    let mut resolved = canonicalize_git_path(existing)
        .map_err(|error| GitError::Command(format!("无法解析工作树父目录：{error}")))?;
    for part in missing.into_iter().rev() {
        resolved.push(part);
    }
    Ok(resolved)
}

/// Canonicalizes a path for Git command-line use.
///
/// On Windows `fs::canonicalize` returns an extended-length `\\?\` path, which
/// Git for Windows rejects when creating linked worktrees. Strip the verbatim
/// prefix so the resolved path stays in the regular drive-letter form.
fn canonicalize_git_path(path: &Path) -> std::io::Result<PathBuf> {
    Ok(strip_windows_verbatim_prefix(fs::canonicalize(path)?))
}

#[cfg(windows)]
fn strip_windows_verbatim_prefix(path: PathBuf) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path;
    };
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path
}

#[cfg(not(windows))]
fn strip_windows_verbatim_prefix(path: PathBuf) -> PathBuf {
    path
}

fn worktree_folder_name(branch: &str) -> String {
    let mut name = String::new();
    let mut previous_dash = false;
    for character in branch.chars() {
        let next = if character.is_alphanumeric() || matches!(character, '-' | '_' | '.') {
            character
        } else {
            '-'
        };
        if next == '-' && previous_dash {
            continue;
        }
        previous_dash = next == '-';
        name.push(next);
    }
    let name = name.trim_matches(['-', '.']);
    if name.is_empty() {
        "worktree".to_owned()
    } else {
        name.to_owned()
    }
}

fn path_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

pub fn git_switch_branch(root: &Path, name: &str) -> Result<(), GitError> {
    let repo_root = repository_root(root)?;
    let name = validate_branch_name(name)?;
    reject_active_git_operation(&repo_root, "切换分支")?;
    run_git_checked(
        &repo_root,
        &[
            "switch".to_owned(),
            "--no-guess".to_owned(),
            name.to_owned(),
        ],
    )
}

/// Merges a validated local branch into the current branch.
///
/// Fast-forward updates and merge commits complete normally. A merge that stops on conflicts is
/// returned as [`GitMergeOutcome::Conflicts`] so callers can guide the user to resolve and stage
/// the listed files before creating the merge commit.
pub fn git_merge_branch(root: &Path, source: &str) -> Result<GitMergeResult, GitError> {
    let repo_root = repository_root(root)?;
    reject_active_git_operation(&repo_root, "合并分支")?;
    let source_branch = validate_branch_name(source)?.to_owned();
    let current_branch = current_branch(&repo_root)?;
    if current_branch == source_branch {
        return Err(GitError::InvalidBranchName(format!(
            "`{source_branch}` 不能与当前分支合并到自身"
        )));
    }
    let source_ref = format!("refs/heads/{source_branch}");
    let source_oid = run_git(&repo_root, &["rev-parse", "--verify", &source_ref], true)?;
    if !source_oid.status.success() {
        return Err(GitError::InvalidBranchName(format!(
            "本地分支 `{source_branch}` 不存在"
        )));
    }
    let source_oid = String::from_utf8_lossy(&source_oid.stdout)
        .trim()
        .to_owned();
    if source_oid.is_empty() {
        return Err(GitError::InvalidBranchName(format!(
            "本地分支 `{source_branch}` 没有有效的提交"
        )));
    }

    let before = git_status(&repo_root)?;
    if before
        .changes
        .iter()
        .any(|change| change.kind == GitChangeKind::Unmerged)
    {
        return Err(GitError::Command(
            "请先解决并暂存当前未解决冲突，再进行分支合并".to_owned(),
        ));
    }
    if before
        .changes
        .iter()
        .any(|change| change.kind != GitChangeKind::Untracked)
    {
        return Err(GitError::Command(
            "请先提交、暂存（Stash）或撤销已有的本地更改，再合并分支".to_owned(),
        ));
    }
    let old_head = if before.has_head {
        let output = run_git(&repo_root, &["rev-parse", "--verify", "HEAD"], true)?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        None
    };

    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(&repo_root)
        .args(["merge", "--no-edit", &source_branch])
        .env("LC_ALL", "C")
        .env("GIT_PAGER", "cat")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = command.output().map_err(git_spawn_error)?;
    let rendered_output = merge_output_text(&output);
    if !output.status.success() {
        let status = git_status(&repo_root)?;
        let paths = status
            .changes
            .iter()
            .filter(|change| change.kind == GitChangeKind::Unmerged)
            .map(|change| change.path.clone())
            .collect::<Vec<_>>();
        if !paths.is_empty() {
            return Ok(GitMergeResult {
                current_branch,
                source_branch,
                outcome: GitMergeOutcome::Conflicts { paths },
                output: rendered_output,
            });
        }
        return Err(GitError::Command(command_message(&output)));
    }

    let after = run_git(&repo_root, &["rev-parse", "--verify", "HEAD"], true)?;
    if !after.status.success() {
        return Err(GitError::Command(command_message(&after)));
    }
    let after_oid = String::from_utf8_lossy(&after.stdout).trim().to_owned();
    let outcome = if old_head.as_deref() == Some(after_oid.as_str()) {
        GitMergeOutcome::AlreadyUpToDate
    } else if after_oid == source_oid {
        GitMergeOutcome::FastForwarded
    } else {
        GitMergeOutcome::Merged
    };
    Ok(GitMergeResult {
        current_branch,
        source_branch,
        outcome,
        output: rendered_output,
    })
}

/// Aborts an in-progress merge and restores the pre-merge working tree and index.
///
/// The caller is responsible for confirming the destructive action with the user. This function
/// refuses to run when the repository is not actually in a merge state, so it cannot accidentally
/// reset unrelated local changes with `git merge --abort` side effects.
pub fn git_merge_abort(root: &Path) -> Result<(), GitError> {
    let repo_root = repository_root(root)?;
    if !git_merge_in_progress(&repo_root) {
        return Err(GitError::Command("当前没有正在进行的合并".to_owned()));
    }
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(&repo_root)
        .args(["merge", "--abort"])
        .env("LC_ALL", "C")
        .env("GIT_PAGER", "cat")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = command.output().map_err(git_spawn_error)?;
    if output.status.success() {
        Ok(())
    } else {
        Err(GitError::Command(command_message(&output)))
    }
}

fn run_git_rebase_operation(repo_root: &Path, arguments: &[&str]) -> Result<Output, GitError> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo_root)
        .args(arguments)
        .env("LC_ALL", "C")
        .env("GIT_PAGER", "cat")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .env("GIT_SEQUENCE_EDITOR", "true")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command.output().map_err(git_spawn_error)
}

fn git_unmerged_paths(repo_root: &Path) -> Result<Vec<String>, GitError> {
    Ok(git_status(repo_root)?
        .changes
        .iter()
        .filter(|change| change.kind == GitChangeKind::Unmerged)
        .map(|change| change.path.clone())
        .collect())
}

/// Rebases the current branch onto a validated local branch.
///
/// Interactive editing is disabled. Conflicts leave Git's rebase state intact and are returned as
/// [`GitRebaseOutcome::Conflicts`] so the caller can resolve and stage files before continuing or
/// aborting. No remote is contacted and rewritten commits are not pushed automatically.
pub fn git_rebase_branch(root: &Path, target: &str) -> Result<GitRebaseResult, GitError> {
    let repo_root = repository_root(root)?;
    reject_active_git_operation(&repo_root, "开始变基")?;
    let target_branch = validate_branch_name(target)?.to_owned();
    let branch = current_branch(&repo_root)?;
    if branch == target_branch {
        return Err(GitError::InvalidBranchName(format!(
            "`{branch}` 不能变基到自身"
        )));
    }
    let target_ref = format!("refs/heads/{target_branch}");
    let target_oid = run_git(&repo_root, &["rev-parse", "--verify", &target_ref], true)?;
    if !target_oid.status.success() {
        return Err(GitError::InvalidBranchName(format!(
            "本地分支 `{target_branch}` 不存在"
        )));
    }
    if String::from_utf8_lossy(&target_oid.stdout)
        .trim()
        .is_empty()
    {
        return Err(GitError::InvalidBranchName(format!(
            "本地分支 `{target_branch}` 没有有效的提交"
        )));
    }
    let before = git_status(&repo_root)?;
    if before
        .changes
        .iter()
        .any(|change| change.kind != GitChangeKind::Untracked)
    {
        return Err(GitError::Command(
            "请先提交、暂存（Stash）或撤销已有的本地更改，再变基".to_owned(),
        ));
    }
    let old_head = run_git(&repo_root, &["rev-parse", "--verify", "HEAD"], true)?;
    if !old_head.status.success() {
        return Err(GitError::Command("当前分支还没有可变基的提交".to_owned()));
    }
    let old_head = String::from_utf8_lossy(&old_head.stdout).trim().to_owned();
    let output = run_git_rebase_operation(&repo_root, &["rebase", "--empty=drop", &target_branch])?;
    let rendered_output = merge_output_text(&output);
    if !output.status.success() {
        let paths = git_unmerged_paths(&repo_root)?;
        if !paths.is_empty() {
            return Ok(GitRebaseResult {
                branch,
                target: target_branch,
                outcome: GitRebaseOutcome::Conflicts { paths },
                output: rendered_output,
            });
        }
        return Err(GitError::Command(command_message(&output)));
    }
    let after_head = run_git(&repo_root, &["rev-parse", "--verify", "HEAD"], true)?;
    if !after_head.status.success() {
        return Err(GitError::Command(command_message(&after_head)));
    }
    let after_head = String::from_utf8_lossy(&after_head.stdout)
        .trim()
        .to_owned();
    let outcome = if old_head == after_head {
        GitRebaseOutcome::AlreadyUpToDate
    } else {
        GitRebaseOutcome::Completed
    };
    Ok(GitRebaseResult {
        branch,
        target: target_branch,
        outcome,
        output: rendered_output,
    })
}

/// Continues an in-progress rebase after all conflict paths have been resolved and staged.
pub fn git_rebase_continue(root: &Path) -> Result<GitRebaseContinueResult, GitError> {
    let repo_root = repository_root(root)?;
    if !git_rebase_in_progress(&repo_root) {
        return Err(GitError::Command("当前没有正在进行的变基".to_owned()));
    }
    let paths = git_unmerged_paths(&repo_root)?;
    if !paths.is_empty() {
        return Err(GitError::Command(
            "仍有未解决的变基冲突，请先解决并暂存全部冲突文件".to_owned(),
        ));
    }
    let branch = git_rebase_branch_name(&repo_root);
    let output = run_git_rebase_operation(&repo_root, &["rebase", "--continue"])?;
    let rendered_output = merge_output_text(&output);
    if !output.status.success() {
        let paths = git_unmerged_paths(&repo_root)?;
        if !paths.is_empty() {
            return Ok(GitRebaseContinueResult {
                branch,
                outcome: GitRebaseOutcome::Conflicts { paths },
                output: rendered_output,
            });
        }
        return Err(GitError::Command(command_message(&output)));
    }
    Ok(GitRebaseContinueResult {
        branch: branch.or_else(|| git_status(&repo_root).ok().and_then(|status| status.branch)),
        outcome: GitRebaseOutcome::Completed,
        output: rendered_output,
    })
}

/// Aborts an in-progress rebase and restores the original branch and pre-rebase history.
pub fn git_rebase_abort(root: &Path) -> Result<(), GitError> {
    let repo_root = repository_root(root)?;
    if !git_rebase_in_progress(&repo_root) {
        return Err(GitError::Command("当前没有正在进行的变基".to_owned()));
    }
    let output = run_git_rebase_operation(&repo_root, &["rebase", "--abort"])?;
    if output.status.success() {
        Ok(())
    } else {
        Err(GitError::Command(command_message(&output)))
    }
}

pub fn git_remotes(root: &Path) -> Result<Vec<GitRemote>, GitError> {
    let repo_root = repository_root(root)?;
    let output = run_git(&repo_root, &["remote", "-v"], true)?;
    if !output.status.success() {
        return Err(GitError::Command(command_message(&output)));
    }
    Ok(parse_git_remotes(&String::from_utf8_lossy(&output.stdout)))
}

pub fn parse_git_remotes(output: &str) -> Vec<GitRemote> {
    let mut remotes = BTreeMap::<String, GitRemote>::new();
    for line in output.lines() {
        let Some((name, value)) = line.split_once('\t') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let (url, push) = if let Some(url) = value.strip_suffix(" (fetch)") {
            (url, false)
        } else if let Some(url) = value.strip_suffix(" (push)") {
            (url, true)
        } else {
            continue;
        };
        let entry = remotes.entry(name.to_owned()).or_insert_with(|| GitRemote {
            name: name.to_owned(),
            fetch_url: url.to_owned(),
            push_url: url.to_owned(),
        });
        if push {
            entry.push_url = url.to_owned();
        } else {
            entry.fetch_url = url.to_owned();
        }
    }
    remotes.into_values().collect()
}

/// Runs one remote synchronization operation. Pull is deliberately restricted to fast-forward
/// history, and push updates or creates the selected branch's upstream.
pub fn git_remote_operation(
    root: &Path,
    operation: GitRemoteOperation,
    remote: &str,
    branch: Option<&str>,
) -> Result<GitRemoteResult, GitError> {
    let repo_root = repository_root(root)?;
    let remote = validate_remote_name(remote)?;
    if !git_remotes(&repo_root)?
        .iter()
        .any(|candidate| candidate.name == remote)
    {
        return Err(GitError::InvalidRemoteName(format!("{remote} 不存在")));
    }
    let branch = match operation {
        GitRemoteOperation::Fetch => None,
        GitRemoteOperation::Pull | GitRemoteOperation::Push => Some(match branch {
            Some(branch) => validate_branch_name(branch)?.to_owned(),
            None => current_branch(&repo_root)?,
        }),
    };
    let arguments = match operation {
        GitRemoteOperation::Fetch => {
            vec!["fetch".to_owned(), "--prune".to_owned(), remote.to_owned()]
        }
        GitRemoteOperation::Pull => vec![
            "pull".to_owned(),
            "--ff-only".to_owned(),
            remote.to_owned(),
            branch.clone().expect("pull resolves a branch"),
        ],
        GitRemoteOperation::Push => vec![
            "push".to_owned(),
            "--set-upstream".to_owned(),
            remote.to_owned(),
            branch.clone().expect("push resolves a branch"),
        ],
    };
    let output = run_git_remote(&repo_root, &arguments)?;
    if !output.status.success() {
        return Err(GitError::Command(command_message(&output)));
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let output = match (stdout.is_empty(), stderr.is_empty()) {
        (false, false) => format!("{stdout}\n{stderr}"),
        (false, true) => stdout,
        (true, false) => stderr,
        (true, true) => "操作完成（Git 没有输出）".to_owned(),
    };
    Ok(GitRemoteResult {
        operation,
        remote: remote.to_owned(),
        branch,
        output,
    })
}

fn current_branch(repo_root: &Path) -> Result<String, GitError> {
    let output = run_git(
        repo_root,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        true,
    )?;
    if !output.status.success() {
        return Err(GitError::Command(
            "当前处于分离 HEAD 状态，拉取或推送前请先切换到本地分支".to_owned(),
        ));
    }
    let branch = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    validate_branch_name(&branch).map(str::to_owned)
}

fn validate_remote_name(name: &str) -> Result<&str, GitError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.starts_with('/')
        || trimmed.ends_with('/')
        || trimmed.ends_with('.')
        || trimmed.ends_with(".lock")
        || trimmed.contains("..")
        || trimmed.contains("//")
        || trimmed.contains("@{")
        || trimmed
            .chars()
            .any(|character| character.is_control() || character == '\x7f')
        || trimmed
            .chars()
            .any(|character| matches!(character, ' ' | '~' | '^' | ':' | '?' | '*' | '[' | '\\'))
    {
        return Err(GitError::InvalidRemoteName(trimmed.to_owned()));
    }
    Ok(trimmed)
}

/// Saves working-tree changes to the stash. Returns `false` when there was nothing to stash.
pub fn git_stash_push(
    root: &Path,
    message: Option<&str>,
    include_untracked: bool,
) -> Result<bool, GitError> {
    let repo_root = repository_root(root)?;
    reject_active_git_operation(&repo_root, "保存 Stash")?;
    let mut arguments = vec!["stash".to_owned(), "push".to_owned()];
    if include_untracked {
        arguments.push("--include-untracked".to_owned());
    }
    if let Some(message) = message.map(str::trim).filter(|message| !message.is_empty()) {
        if message.chars().any(|character| character == '\0') {
            return Err(GitError::Command("Stash 说明不能包含 NUL".to_owned()));
        }
        arguments.push("-m".to_owned());
        arguments.push(message.to_owned());
    }
    let owned = owned_args(&arguments);
    let output = run_git(&repo_root, &owned, false)?;
    if !output.status.success() {
        let message = command_message(&output);
        if message.contains("initial commit") {
            return Ok(false);
        }
        return Err(GitError::Command(message));
    }
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(!text.contains("No local changes to save"))
}

pub fn git_stash_list(root: &Path) -> Result<Vec<GitStashEntry>, GitError> {
    let repo_root = repository_root(root)?;
    let output = run_git(
        &repo_root,
        &["stash", "list", "--format=%gd%x1f%cI%x1f%gs"],
        true,
    )?;
    if !output.status.success() {
        return Err(GitError::Command(command_message(&output)));
    }
    Ok(parse_git_stash_list(&String::from_utf8_lossy(
        &output.stdout,
    )))
}

pub fn parse_git_stash_list(output: &str) -> Vec<GitStashEntry> {
    output
        .lines()
        .filter_map(|line| {
            if line.trim().is_empty() {
                return None;
            }
            let fields: Vec<&str> = line.split('\x1f').collect();
            if fields.len() < 3 {
                return None;
            }
            let selector = fields[0].trim().to_owned();
            let index = selector
                .strip_prefix("stash@{")?
                .strip_suffix('}')
                .and_then(|digits| digits.parse().ok())?;
            Some(GitStashEntry {
                index,
                selector,
                date: fields[1].trim().to_owned(),
                message: fields[2].trim().to_owned(),
            })
        })
        .collect()
}

pub fn git_stash_pop(root: &Path, index: usize) -> Result<(), GitError> {
    let repo_root = repository_root(root)?;
    reject_active_git_operation(&repo_root, "恢复 Stash")?;
    let selector = format!("stash@{{{index}}}");
    run_git_checked(
        &repo_root,
        &["stash".to_owned(), "pop".to_owned(), selector],
    )
}

pub fn git_stash_drop(root: &Path, index: usize) -> Result<(), GitError> {
    let repo_root = repository_root(root)?;
    let selector = format!("stash@{{{index}}}");
    run_git_checked(
        &repo_root,
        &["stash".to_owned(), "drop".to_owned(), selector],
    )
}

/// Returns the patch of one commit relative to its first parent. Merge commits use their first
/// parent too, matching `git show --first-parent`.
pub fn git_commit_diff(root: &Path, hash: &str) -> Result<String, GitError> {
    let repo_root = repository_root(root)?;
    let hash = hash.trim();
    if !(4..=64).contains(&hash.len())
        || !hash.chars().all(|character| character.is_ascii_hexdigit())
    {
        return Err(GitError::InvalidCommit(hash.to_owned()));
    }
    let output = run_git(
        &repo_root,
        &[
            "show",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--find-renames",
            "--first-parent",
            "-m",
            "--format=",
            "--patch",
            hash,
        ],
        true,
    )?;
    if !output.status.success() {
        return Err(GitError::Command(command_message(&output)));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn validate_branch_name(name: &str) -> Result<&str, GitError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(GitError::InvalidBranchName("分支名不能为空".to_owned()));
    }
    if trimmed.starts_with('-')
        || trimmed == "@"
        || trimmed.starts_with('/')
        || trimmed.ends_with('/')
        || trimmed.ends_with('.')
        || trimmed.ends_with(".lock")
        || trimmed.contains("..")
        || trimmed.contains("//")
        || trimmed.contains("@{")
        || trimmed
            .chars()
            .any(|character| character.is_control() || character == '\x7f')
        || trimmed
            .chars()
            .any(|character| matches!(character, ' ' | '~' | '^' | ':' | '?' | '*' | '[' | '\\'))
    {
        return Err(GitError::InvalidBranchName(format!("`{trimmed}`")));
    }
    Ok(trimmed)
}

fn repository_root(root: &Path) -> Result<PathBuf, GitError> {
    let top = run_git(root, &["rev-parse", "--show-toplevel"], true)?;
    if !top.status.success() {
        let message = command_message(&top);
        return if top.status.code() == Some(128)
            && (message
                .to_ascii_lowercase()
                .contains("not a git repository")
                || message.contains("不是一个 git 仓库"))
        {
            Err(GitError::NotRepository)
        } else {
            Err(GitError::Command(message))
        };
    }
    Ok(PathBuf::from(
        String::from_utf8_lossy(&top.stdout).trim().to_owned(),
    ))
}

fn owned_args(arguments: &[String]) -> Vec<&str> {
    arguments.iter().map(String::as_str).collect()
}

/// Returns a deterministic, colour-free unified diff for one repository-relative path.
///
/// `staged = true` compares `HEAD` (or the empty tree in an unborn repository) against the index;
/// `staged = false` compares the index against the working tree. Untracked files are not reported
/// by `git diff` and yield an empty patch; callers should render them as new files from disk.
pub fn git_diff(root: &Path, path: &str, staged: bool) -> Result<String, GitError> {
    git_diff_paths(root, &[path.to_owned()], staged)
}

/// Like [`git_diff`], but includes every listed path in the Git path spec. Passing both sides of
/// a rename lets Git perform rename detection across the selected files.
pub fn git_diff_paths(root: &Path, paths: &[String], staged: bool) -> Result<String, GitError> {
    if paths.is_empty() {
        return Ok(String::new());
    }
    for path in paths {
        validate_git_path(path)?;
    }
    let mut arguments = vec![
        "diff".to_owned(),
        "--no-color".to_owned(),
        "--no-ext-diff".to_owned(),
        "--no-textconv".to_owned(),
        "--find-renames".to_owned(),
    ];
    if staged {
        arguments.push("--cached".to_owned());
    }
    arguments.push("--".to_owned());
    arguments.extend(paths.iter().cloned());
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args(&arguments)
        .env("LC_ALL", "C")
        .env("GIT_PAGER", "cat")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = command.output().map_err(git_spawn_error)?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(GitError::Command(command_message(&output)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitHunkOperation {
    Stage,
    Unstage,
    Discard,
}

const MAX_GIT_HUNK_PATCH_BYTES: usize = 16 * 1024 * 1024;

/// Extracts one unified-diff hunk together with its original file header.
///
/// The input must be a single-file patch produced by [`git_diff`] or [`git_diff_paths`]. Keeping
/// the original header preserves paths, quoted names, modes and rename metadata exactly; the hunk
/// body is never reconstructed from lossy display text.
pub fn git_hunk_patch(diff: &str, hunk_index: usize) -> Result<String, GitError> {
    if diff.len() > MAX_GIT_HUNK_PATCH_BYTES {
        return Err(GitError::Command(format!(
            "差异补丁超过 {} MiB，无法按 Hunk 操作",
            MAX_GIT_HUNK_PATCH_BYTES / (1024 * 1024)
        )));
    }
    if diff.contains('\0') {
        return Err(GitError::Command("拒绝包含 NUL 的 Git 差异补丁".to_owned()));
    }
    let mut header = String::new();
    let mut hunks = Vec::<String>::new();
    for line in diff.split_inclusive('\n') {
        if line.starts_with("@@ ") {
            hunks.push(String::new());
        }
        if let Some(hunk) = hunks.last_mut() {
            hunk.push_str(line);
        } else {
            header.push_str(line);
        }
    }
    if header.trim().is_empty() || hunks.is_empty() {
        return Err(GitError::Command(
            "当前差异不包含可单独操作的文本 Hunk".to_owned(),
        ));
    }
    let hunk = hunks.get(hunk_index).ok_or_else(|| {
        GitError::Command(format!(
            "差异 Hunk 编号 {} 超出范围（共 {} 个）",
            hunk_index + 1,
            hunks.len()
        ))
    })?;
    let mut patch = header;
    patch.push_str(hunk);
    if !patch.ends_with('\n') {
        patch.push('\n');
    }
    Ok(patch)
}

/// Applies one hunk from a repository diff to the index or working tree.
///
/// `Stage` updates only the index with a forward patch; `Unstage` reverses that operation against
/// the index; `Discard` reverses the hunk in the working tree without touching the index. The
/// patch is passed over stdin via fixed argv, and Git's own context checks reject stale or
/// mismatched hunks instead of applying them at an approximate location.
pub fn git_apply_hunk(
    root: &Path,
    diff: &str,
    hunk_index: usize,
    operation: GitHunkOperation,
) -> Result<(), GitError> {
    let repo_root = repository_root(root)?;
    if operation == GitHunkOperation::Unstage {
        reject_active_git_operation(&repo_root, "取消暂存 Hunk")?;
    }
    let patch = git_hunk_patch(diff, hunk_index)?;
    let arguments: &[&str] = match operation {
        GitHunkOperation::Stage => &["apply", "--cached", "--whitespace=nowarn", "-"],
        GitHunkOperation::Unstage => {
            &["apply", "--cached", "--reverse", "--whitespace=nowarn", "-"]
        }
        GitHunkOperation::Discard => &["apply", "--reverse", "--whitespace=nowarn", "-"],
    };
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(&repo_root)
        .args(arguments)
        .env("LC_ALL", "C")
        .env("GIT_PAGER", "cat")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped());
    let mut child = command.spawn().map_err(git_spawn_error)?;
    if let Some(mut stdin) = child.stdin.take()
        && let Err(error) = stdin.write_all(patch.as_bytes())
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(GitError::Command(format!(
            "写入 Git Hunk 补丁失败：{error}"
        )));
    }
    let output = child.wait_with_output().map_err(git_spawn_error)?;
    if output.status.success() {
        Ok(())
    } else {
        Err(GitError::Command(command_message(&output)))
    }
}

fn run_git_checked(root: &Path, arguments: &[String]) -> Result<(), GitError> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args(arguments)
        .env("LC_ALL", "C")
        .env("GIT_PAGER", "cat")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = command.output().map_err(git_spawn_error)?;
    if output.status.success() {
        Ok(())
    } else {
        Err(GitError::Command(command_message(&output)))
    }
}

fn run_git_remote(root: &Path, arguments: &[String]) -> Result<Output, GitError> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args(arguments)
        .env("LC_ALL", "C")
        .env("GIT_PAGER", "cat")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn().map_err(git_spawn_error)?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| GitError::Unavailable("Git stdout 管道不可用".to_owned()))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| GitError::Unavailable("Git stderr 管道不可用".to_owned()))?;
    let stdout_reader = thread::spawn(move || read_remote_pipe(stdout));
    let stderr_reader = thread::spawn(move || read_remote_pipe(stderr));
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < GIT_REMOTE_TIMEOUT => {
                thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => {
                terminate_git_remote(&mut child);
                let _ = child.wait();
                return Err(GitError::Command(format!(
                    "Git 远程操作等待超时（{} 秒）",
                    GIT_REMOTE_TIMEOUT.as_secs()
                )));
            }
            Err(error) => {
                terminate_git_remote(&mut child);
                let _ = child.wait();
                return Err(GitError::Command(format!("等待 Git 远程操作失败：{error}")));
            }
        }
    };
    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn read_remote_pipe(mut pipe: impl Read) -> Vec<u8> {
    let mut ring = vec![0_u8; GIT_REMOTE_OUTPUT_LIMIT];
    let mut write_at = 0_usize;
    let mut total = 0_usize;
    let mut chunk = [0_u8; 8192];
    loop {
        let count = match pipe.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(count) => count,
        };
        total = total.saturating_add(count);
        let mut remaining = &chunk[..count];
        while !remaining.is_empty() {
            let first = remaining.len().min(GIT_REMOTE_OUTPUT_LIMIT - write_at);
            ring[write_at..write_at + first].copy_from_slice(&remaining[..first]);
            write_at = (write_at + first) % GIT_REMOTE_OUTPUT_LIMIT;
            remaining = &remaining[first..];
        }
    }
    if total <= GIT_REMOTE_OUTPUT_LIMIT {
        return ring[..total].to_vec();
    }
    let mut output =
        Vec::with_capacity(GIT_REMOTE_OUTPUT_TRUNCATED.len() + GIT_REMOTE_OUTPUT_LIMIT);
    output.extend_from_slice(GIT_REMOTE_OUTPUT_TRUNCATED);
    output.extend_from_slice(&ring[write_at..]);
    output.extend_from_slice(&ring[..write_at]);
    output
}

fn terminate_git_remote(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let pid = child.id();
        if pid > 0 && pid <= i32::MAX as u32 {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
}

fn run_git(root: &Path, arguments: &[&str], no_optional_locks: bool) -> Result<Output, GitError> {
    let mut command = Command::new("git");
    if no_optional_locks {
        command.arg("--no-optional-locks");
    }
    command
        .arg("-C")
        .arg(root)
        .args(arguments)
        .env("LC_ALL", "C")
        .env("GIT_PAGER", "cat")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command.output().map_err(git_spawn_error)
}

fn git_spawn_error(error: std::io::Error) -> GitError {
    if error.kind() == std::io::ErrorKind::NotFound {
        GitError::Unavailable("未找到 git 可执行文件".to_owned())
    } else {
        GitError::Unavailable(error.to_string())
    }
}

fn command_message(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if !stderr.is_empty() {
        return stderr;
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !stdout.is_empty() {
        return stdout;
    }
    match output.status.code() {
        Some(code) => format!("git 退出码 {code}"),
        None => "git 被信号终止".to_owned(),
    }
}

fn merge_output_text(output: &Output) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    match (stdout.is_empty(), stderr.is_empty()) {
        (false, false) => format!("{stdout}\n{stderr}"),
        (false, true) => stdout,
        (true, false) => stderr,
        (true, true) => "合并完成（Git 没有输出）".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    fn unique_temp_id() -> String {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        format!("{nanos}-{}", NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed))
    }

    fn remove_temp_dir(root: &Path) {
        for attempt in 0..40 {
            match fs::remove_dir_all(root) {
                Ok(()) => return,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
                Err(_) if attempt < 39 => {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(error) => panic!("failed to remove {}: {error}", root.display()),
            }
        }
    }

    fn git_init(root: &Path) -> Result<(), GitError> {
        super::git_init(root)?;
        run_git(root, &["config", "core.autocrlf", "false"], true)?;
        run_git(root, &["config", "core.eol", "lf"], true)?;
        run_git(root, &["config", "gc.auto", "0"], true)?;
        run_git(root, &["config", "maintenance.auto", "false"], true)?;
        Ok(())
    }

    fn worktree_test_repo(label: &str) -> (PathBuf, PathBuf) {
        if Command::new("git").arg("--version").output().is_err() {
            return (PathBuf::new(), PathBuf::new());
        }
        let unique = unique_temp_id();
        let parent = std::env::temp_dir().join(format!(
            "deveco-git-worktree-{label}-{}-{unique}",
            std::process::id()
        ));
        let root = parent.join("repo");
        fs::create_dir_all(&root).unwrap();
        git_init(&root).unwrap();
        run_git(
            &root,
            &["config", "user.email", "worktree@example.test"],
            true,
        )
        .unwrap();
        run_git(&root, &["config", "user.name", "Worktree Test"], true).unwrap();
        fs::write(root.join("main.ts"), "let value: number = 1;\n").unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_commit(&root, "initial commit").unwrap();
        (
            canonicalize_git_path(&root).unwrap(),
            canonicalize_git_path(&parent).unwrap(),
        )
    }

    #[test]
    fn parses_porcelain_worktree_inventory() {
        let worktrees = parse_git_worktrees(
            "worktree /repo\0HEAD 1111111111111111111111111111111111111111\0branch refs/heads/main\0\0worktree /work/topic\0HEAD 2222222222222222222222222222222222222222\0detached\0locked in use\0\0worktree /bare.git\0bare\0",
        );
        assert_eq!(worktrees.len(), 3);
        assert!(worktrees[0].main);
        assert_eq!(worktrees[0].branch.as_deref(), Some("main"));
        assert_eq!(worktrees[0].path, Path::new("/repo"));
        assert!(!worktrees[1].main);
        assert!(worktrees[1].detached);
        assert_eq!(worktrees[1].branch, None);
        assert!(worktrees[2].bare);
        assert_eq!(worktrees[2].head, None);
    }

    #[test]
    fn creates_lists_and_switches_to_a_linked_worktree_without_touching_the_checkout() {
        let (root, parent) = worktree_test_repo("create");
        if root.as_os_str().is_empty() {
            return;
        }
        let original_branch = git_status(&root).unwrap().branch.unwrap();
        let worktrees_parent = parent.join("worktrees");
        let destination = git_worktree_destination(&root, &worktrees_parent, "feature/ui").unwrap();
        assert_eq!(destination, worktrees_parent.join("feature-ui"));

        let created = git_worktree_add(&root, &worktrees_parent, "feature/ui").unwrap();
        assert_eq!(created.path, destination);
        assert_eq!(created.branch, "feature/ui");
        assert_eq!(created.repo_root, root);
        assert_eq!(
            fs::read_to_string(created.path.join("main.ts")).unwrap(),
            "let value: number = 1;\n"
        );
        fs::write(created.path.join("main.ts"), "let value: number = 2;\n").unwrap();
        assert_eq!(
            fs::read_to_string(root.join("main.ts")).unwrap(),
            "let value: number = 1;\n"
        );
        assert_eq!(
            git_status(&root).unwrap().branch.as_deref(),
            Some(original_branch.as_str())
        );
        assert_eq!(
            git_status(&created.path).unwrap().branch.as_deref(),
            Some("feature/ui")
        );

        let worktrees = git_worktrees(&root).unwrap();
        assert_eq!(worktrees.len(), 2);
        let main = worktrees
            .iter()
            .find(|worktree| worktree.main)
            .expect("main worktree should be listed");
        assert_eq!(main.path, root);
        assert_eq!(main.branch.as_deref(), Some(original_branch.as_str()));
        let linked = worktrees
            .iter()
            .find(|worktree| worktree.path == created.path)
            .expect("linked worktree should be listed");
        assert!(!linked.main);
        assert_eq!(linked.branch.as_deref(), Some("feature/ui"));
        assert!(linked.head.is_some());

        let second = git_worktree_destination(&root, &worktrees_parent, "feature/ui").unwrap();
        assert_eq!(second, worktrees_parent.join("feature-ui-2"));
        remove_temp_dir(&parent);
    }

    #[test]
    fn rejects_invalid_existing_unborn_and_unsafe_worktree_requests() {
        let (root, parent) = worktree_test_repo("errors");
        if root.as_os_str().is_empty() {
            return;
        }
        let worktrees_parent = parent.join("worktrees");
        assert!(matches!(
            git_worktree_add(&root, &worktrees_parent, "bad name"),
            Err(GitError::InvalidBranchName(_))
        ));
        git_create_branch(&root, "feature/existing", false).unwrap();
        assert!(matches!(
            git_worktree_add(&root, &worktrees_parent, "feature/existing"),
            Err(GitError::InvalidBranchName(message)) if message.contains("已存在")
        ));
        assert!(matches!(
            git_worktree_destination(&root, &root.join("inside"), "feature/safe"),
            Err(GitError::InvalidPath(_))
        ));

        let plain = parent.join("plain");
        fs::create_dir_all(&plain).unwrap();
        assert!(matches!(
            git_worktrees(&plain),
            Err(GitError::NotRepository)
        ));
        assert!(matches!(
            git_worktree_add(&plain, &worktrees_parent, "feature/plain"),
            Err(GitError::NotRepository)
        ));

        let unborn = parent.join("unborn");
        fs::create_dir_all(&unborn).unwrap();
        git_init(&unborn).unwrap();
        assert!(matches!(
            git_worktree_add(&unborn, &worktrees_parent, "feature/unborn"),
            Err(GitError::Command(message)) if message.contains("首次提交")
        ));
        remove_temp_dir(&parent);
    }

    #[test]
    fn parses_porcelain_v2_entries_branches_and_renames() {
        let raw = b"# branch.oid 0123456789abcdef\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\x001 .M N... 100644 100644 100644 aaa bbb entry/src/main.ts\x002 R. N... 100644 100644 100644 aaa bbb R100 moved.ts\0original.ts\0? docs/new file.md\0u UU N... 100644 100644 100644 100644 aaa bbb ccc conflict.ts\0";
        let status = parse_porcelain_v2(Path::new("/repo"), raw);
        assert_eq!(status.repo_root, Path::new("/repo"));
        assert_eq!(status.branch.as_deref(), Some("main"));
        assert!(!status.detached);
        assert!(status.has_head);
        assert_eq!((status.ahead, status.behind), (2, 1));
        assert_eq!(status.changes.len(), 4);

        let modified = &status.changes[0];
        assert_eq!(modified.path, "conflict.ts");
        assert_eq!(modified.kind, GitChangeKind::Unmerged);

        let untracked = status
            .changes
            .iter()
            .find(|change| change.path == "docs/new file.md")
            .unwrap();
        assert_eq!(untracked.kind, GitChangeKind::Untracked);
        assert!(!untracked.staged && untracked.unstaged);

        let renamed = status
            .changes
            .iter()
            .find(|change| change.path == "moved.ts")
            .unwrap();
        assert_eq!(renamed.kind, GitChangeKind::Renamed);
        assert_eq!(renamed.original_path.as_deref(), Some("original.ts"));
        assert!(renamed.staged && !renamed.unstaged);

        let mixed = status
            .changes
            .iter()
            .find(|change| change.path == "entry/src/main.ts")
            .unwrap();
        assert_eq!(mixed.kind, GitChangeKind::Modified);
        assert!(!mixed.staged && mixed.unstaged);
    }

    #[test]
    fn parses_unborn_and_detached_heads() {
        let status = parse_porcelain_v2(
            Path::new("/repo"),
            b"# branch.oid (initial)\0# branch.head (detached)\0",
        );
        assert!(!status.has_head);
        assert!(status.detached);
        assert_eq!(status.branch, None);
        assert!(status.changes.is_empty());
    }

    #[test]
    fn rejects_unsafe_git_paths() {
        for path in ["", "../escape", "/absolute", "a/\0b", "./same"] {
            assert!(validate_git_path(path).is_err(), "{path:?}");
        }
        assert!(validate_git_path("entry/src/main.ts").is_ok());
        assert!(git_stage(Path::new("/repo"), &["../escape".to_owned()]).is_err());
        assert!(git_diff(Path::new("/repo"), "../escape", false).is_err());
        assert!(
            git_diff_paths(
                Path::new("/repo"),
                &["safe.ts".to_owned(), "../escape".to_owned()],
                true,
            )
            .is_err()
        );
    }

    #[test]
    fn stages_unstages_and_commits_in_a_real_repository() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let unique = unique_temp_id();
        let root =
            std::env::temp_dir().join(format!("deveco-git-test-{}-{unique}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        git_init(&root).unwrap();
        run_git(&root, &["config", "user.email", "rune@example.test"], true).unwrap();
        run_git(&root, &["config", "user.name", "Rune Test"], true).unwrap();
        fs::write(root.join("main.ts"), "let value: number = 1;\n").unwrap();

        let status = git_status(&root).unwrap();
        assert!(status.branch.is_some());
        assert!(!status.has_head);
        assert_eq!(status.changes.len(), 1);
        assert_eq!(status.changes[0].kind, GitChangeKind::Untracked);
        assert!(status.changes[0].unstaged);

        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        let status = git_status(&root).unwrap();
        assert!(status.changes[0].staged);
        assert!(!status.changes[0].unstaged);
        assert_eq!(status.changes[0].kind, GitChangeKind::Added);

        git_unstage(&root, &["main.ts".to_owned()], status.has_head).unwrap();
        let status = git_status(&root).unwrap();
        assert!(!status.changes[0].staged);
        assert!(status.changes[0].unstaged);

        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_commit(&root, "initial commit").unwrap();
        let status = git_status(&root).unwrap();
        assert!(status.has_head);
        assert!(status.changes.is_empty());

        fs::write(root.join("main.ts"), "let value: number = 2;\n").unwrap();
        let status = git_status(&root).unwrap();
        assert_eq!(status.changes[0].kind, GitChangeKind::Modified);
        assert!(status.changes[0].unstaged);
        let unstaged = git_diff(&root, "main.ts", false).unwrap();
        assert!(unstaged.contains("-let value: number = 1;"));
        assert!(unstaged.contains("+let value: number = 2;"));
        assert!(git_diff(&root, "main.ts", true).unwrap().is_empty());

        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        fs::write(root.join("main.ts"), "let value: number = 3;\n").unwrap();
        let staged = git_diff(&root, "main.ts", true).unwrap();
        assert!(staged.contains("-let value: number = 1;"));
        assert!(staged.contains("+let value: number = 2;"));
        assert!(!staged.contains("number = 3"));
        let unstaged = git_diff(&root, "main.ts", false).unwrap();
        assert!(unstaged.contains("-let value: number = 2;"));
        assert!(unstaged.contains("+let value: number = 3;"));

        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_commit(&root, "third value").unwrap();
        fs::rename(root.join("main.ts"), root.join("moved.ts")).unwrap();
        git_stage(&root, &["main.ts".to_owned(), "moved.ts".to_owned()]).unwrap();
        let status = git_status(&root).unwrap();
        let renamed = status
            .changes
            .iter()
            .find(|change| change.kind == GitChangeKind::Renamed)
            .expect("rename should be detected after staging both paths");
        assert_eq!(renamed.path, "moved.ts");
        assert_eq!(renamed.original_path.as_deref(), Some("main.ts"));
        assert!(renamed.staged);
        let rename_patch =
            git_diff_paths(&root, &["main.ts".to_owned(), "moved.ts".to_owned()], true).unwrap();
        assert!(rename_patch.contains("rename from main.ts"));
        assert!(rename_patch.contains("rename to moved.ts"));

        remove_temp_dir(&root);
    }

    #[test]
    fn stages_unstages_and_discards_individual_hunks_in_a_real_repository() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let unique = unique_temp_id();
        let root = std::env::temp_dir().join(format!(
            "deveco-git-hunk-test-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        git_init(&root).unwrap();
        run_git(&root, &["config", "user.email", "rune@example.test"], true).unwrap();
        run_git(&root, &["config", "user.name", "Rune Test"], true).unwrap();
        let original = (1..=20)
            .map(|line| format!("const line{line} = {line};\n"))
            .collect::<String>();
        let first_edit = original.replacen("const line1 = 1;", "const line1 = 101;", 1);
        let both_edits = first_edit.replacen("const line20 = 20;", "const line20 = 200;", 1);
        fs::write(root.join("main.ts"), &original).unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_commit(&root, "base").unwrap();
        fs::write(root.join("main.ts"), &both_edits).unwrap();

        let diff = git_diff(&root, "main.ts", false).unwrap();
        let second_hunk = git_hunk_patch(&diff, 1).unwrap();
        assert!(second_hunk.starts_with("diff --git a/main.ts b/main.ts\n"));
        assert!(second_hunk.contains("line20 = 200"));
        assert!(!second_hunk.contains("line1 = 101"));
        assert_eq!(
            second_hunk
                .lines()
                .filter(|line| line.starts_with("@@ "))
                .count(),
            1
        );
        assert!(matches!(
            git_hunk_patch(&diff, 2),
            Err(GitError::Command(message)) if message.contains("超出范围")
        ));
        assert!(git_hunk_patch("", 0).is_err());
        assert!(git_hunk_patch("diff --git a/a b/a\n", 0).is_err());

        git_apply_hunk(&root, &diff, 1, GitHunkOperation::Stage).unwrap();
        let staged = git_diff(&root, "main.ts", true).unwrap();
        assert!(staged.contains("line20 = 200"));
        assert!(!staged.contains("line1 = 101"));
        let remaining = git_diff(&root, "main.ts", false).unwrap();
        assert!(remaining.contains("line1 = 101"));
        assert!(!remaining.contains("line20 = 200"));

        git_apply_hunk(&root, &staged, 0, GitHunkOperation::Unstage).unwrap();
        assert!(git_diff(&root, "main.ts", true).unwrap().is_empty());
        let unstaged = git_diff(&root, "main.ts", false).unwrap();
        assert_eq!(
            unstaged
                .lines()
                .filter(|line| line.starts_with("@@ "))
                .count(),
            2
        );
        assert!(
            fs::read_to_string(root.join("main.ts"))
                .unwrap()
                .contains("line20 = 200")
        );

        git_apply_hunk(&root, &unstaged, 0, GitHunkOperation::Discard).unwrap();
        let after_discard = fs::read_to_string(root.join("main.ts")).unwrap();
        assert!(after_discard.contains("const line1 = 1;"));
        assert!(after_discard.contains("const line20 = 200;"));
        assert!(git_diff(&root, "main.ts", true).unwrap().is_empty());
        assert!(matches!(
            git_apply_hunk(&root, &unstaged, 0, GitHunkOperation::Discard),
            Err(GitError::Command(_))
        ));
        assert_eq!(
            fs::read_to_string(root.join("main.ts")).unwrap(),
            after_discard
        );
        remove_temp_dir(&root);
    }

    #[test]
    fn parses_log_branches_and_stash_output() {
        let log = parse_git_log(
            "1111111111111111111111111111111111111111\x1f1111111\x1fsecond subject\x1fTester\x1f2026-12-18T05:00:00+08:00\x1fHEAD -> main, tag: v1.0, origin/main\x1e2222222222222222222222222222222222222222\x1f2222222\x1ffirst subject\x1fTester\x1f2026-12-17T05:00:00+08:00\x1f\x1e\n",
        );
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].short_hash, "1111111");
        assert_eq!(log[0].subject, "second subject");
        assert_eq!(
            log[0].refs,
            vec!["HEAD -> main", "tag: v1.0", "origin/main"]
        );
        assert!(log[1].refs.is_empty());
        assert_eq!(log[1].date, "2026-12-17T05:00:00+08:00");

        let branches = parse_git_branches(
            "feature/ui\0*\0origin/feature/ui\0ahead 2, behind 1\0abc1234\0feature subject\nmain\0 \0\0\0def5678\0main subject\n",
        );
        assert_eq!(branches.len(), 2);
        let feature = &branches[0];
        assert_eq!(feature.name, "feature/ui");
        assert!(feature.current);
        assert_eq!(feature.upstream.as_deref(), Some("origin/feature/ui"));
        assert_eq!((feature.ahead, feature.behind), (2, 1));
        assert_eq!(feature.short_hash, "abc1234");
        assert_eq!(feature.last_subject, "feature subject");
        assert!(!branches[1].current);
        assert_eq!(branches[1].upstream, None);
        assert_eq!((branches[1].ahead, branches[1].behind), (0, 0));

        let stashes = parse_git_stash_list(
            "stash@{0}\x1f2026-12-18T05:09:20+08:00\x1fOn main: wip probe\nstash@{1}\x1f2026-12-18T04:00:00+08:00\x1fWIP on main: abc first\n",
        );
        assert_eq!(stashes.len(), 2);
        assert_eq!(stashes[0].index, 0);
        assert_eq!(stashes[0].selector, "stash@{0}");
        assert_eq!(stashes[0].message, "On main: wip probe");
        assert_eq!(stashes[1].index, 1);
    }

    #[test]
    fn parses_distinct_fetch_and_push_remote_urls() {
        let remotes = parse_git_remotes(
            "origin\t/tmp/fetch.git (fetch)\norigin\t/tmp/push.git (push)\nupstream\thttps://example.test/repo.git (fetch)\nupstream\thttps://example.test/repo.git (push)\nmalformed line\n",
        );
        assert_eq!(remotes.len(), 2);
        assert_eq!(remotes[0].name, "origin");
        assert_eq!(remotes[0].fetch_url, "/tmp/fetch.git");
        assert_eq!(remotes[0].push_url, "/tmp/push.git");
        assert_eq!(remotes[1].name, "upstream");
        assert_eq!(remotes[1].fetch_url, "https://example.test/repo.git");
        assert_eq!(remotes[1].push_url, "https://example.test/repo.git");
    }

    #[test]
    fn bounds_remote_pipe_output_while_retaining_the_latest_bytes() {
        assert_eq!(
            read_remote_pipe(std::io::Cursor::new(b"small output")),
            b"small output"
        );
        let input = (0..GIT_REMOTE_OUTPUT_LIMIT + 12_345)
            .map(|index| (index % 251) as u8)
            .collect::<Vec<_>>();
        let output = read_remote_pipe(std::io::Cursor::new(&input));
        assert_eq!(
            output.len(),
            GIT_REMOTE_OUTPUT_TRUNCATED.len() + GIT_REMOTE_OUTPUT_LIMIT
        );
        assert!(output.starts_with(GIT_REMOTE_OUTPUT_TRUNCATED));
        assert_eq!(
            &output[GIT_REMOTE_OUTPUT_TRUNCATED.len()..],
            &input[input.len() - GIT_REMOTE_OUTPUT_LIMIT..]
        );
    }

    #[test]
    fn fetches_pulls_and_pushes_against_a_real_local_remote() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let unique = unique_temp_id();
        let parent =
            std::env::temp_dir().join(format!("deveco-git-remote-{}-{unique}", std::process::id()));
        let root = parent.join("work");
        let peer = parent.join("peer");
        let remote = parent.join("origin.git");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&remote).unwrap();
        assert!(
            Command::new("git")
                .arg("-C")
                .arg(&remote)
                .args(["init", "--bare"])
                .output()
                .unwrap()
                .status
                .success()
        );
        git_init(&root).unwrap();
        run_git(&root, &["config", "user.email", "rune@example.test"], true).unwrap();
        run_git(&root, &["config", "user.name", "Rune Test"], true).unwrap();
        let remote_path = remote.to_string_lossy().into_owned();
        run_git(&root, &["remote", "add", "origin", &remote_path], true).unwrap();
        let remotes = git_remotes(&root).unwrap();
        assert_eq!(remotes.len(), 1);
        assert_eq!(remotes[0].name, "origin");
        assert_eq!(remotes[0].fetch_url, remote_path);
        assert_eq!(remotes[0].push_url, remote_path);

        fs::write(root.join("main.ts"), "let value: number = 1;\n").unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_commit(&root, "initial remote commit").unwrap();
        let branch = git_status(&root).unwrap().branch.unwrap();
        let pushed = git_remote_operation(&root, GitRemoteOperation::Push, "origin", None).unwrap();
        assert_eq!(pushed.operation, GitRemoteOperation::Push);
        assert_eq!(pushed.remote, "origin");
        assert_eq!(pushed.branch.as_deref(), Some(branch.as_str()));
        assert!(!pushed.output.is_empty());
        assert!(
            Command::new("git")
                .arg("-C")
                .arg(&remote)
                .args(["show-ref", "--verify", &format!("refs/heads/{branch}")])
                .output()
                .unwrap()
                .status
                .success()
        );

        assert!(
            Command::new("git")
                .args(["-c", "core.autocrlf=false", "-c", "core.eol=lf"])
                .args([
                    "clone",
                    "--branch",
                    &branch,
                    &remote_path,
                    peer.to_str().unwrap(),
                ])
                .output()
                .unwrap()
                .status
                .success()
        );
        run_git(&peer, &["config", "user.email", "peer@example.test"], true).unwrap();
        run_git(&peer, &["config", "user.name", "Peer Test"], true).unwrap();
        fs::write(peer.join("main.ts"), "let value: number = 2;\n").unwrap();
        git_stage(&peer, &["main.ts".to_owned()]).unwrap();
        git_commit(&peer, "peer commit").unwrap();
        git_remote_operation(&peer, GitRemoteOperation::Push, "origin", Some(&branch)).unwrap();

        let fetched =
            git_remote_operation(&root, GitRemoteOperation::Fetch, "origin", None).unwrap();
        assert_eq!(fetched.branch, None);
        assert_eq!(git_status(&root).unwrap().behind, 1);
        let pulled =
            git_remote_operation(&root, GitRemoteOperation::Pull, "origin", Some(&branch)).unwrap();
        assert_eq!(pulled.branch.as_deref(), Some(branch.as_str()));
        assert_eq!(
            fs::read_to_string(root.join("main.ts")).unwrap(),
            "let value: number = 2;\n"
        );
        assert_eq!(git_status(&root).unwrap().behind, 0);

        for invalid in ["", "-bad", "bad name", "../remote", "x.lock"] {
            assert!(matches!(
                git_remote_operation(&root, GitRemoteOperation::Fetch, invalid, None),
                Err(GitError::InvalidRemoteName(_))
            ));
        }
        assert!(matches!(
            git_remote_operation(&root, GitRemoteOperation::Fetch, "missing", None),
            Err(GitError::InvalidRemoteName(_))
        ));
        run_git(&root, &["checkout", "--detach"], true).unwrap();
        assert!(matches!(
            git_remote_operation(&root, GitRemoteOperation::Pull, "origin", None),
            Err(GitError::Command(message)) if message.contains("分离 HEAD")
        ));
        remove_temp_dir(&parent);
    }

    #[test]
    fn merges_fast_forward_topics_and_reports_conflicts_without_losing_merge_state() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let unique = unique_temp_id();
        let root =
            std::env::temp_dir().join(format!("deveco-git-merge-{}-{unique}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        git_init(&root).unwrap();
        run_git(&root, &["config", "user.email", "merge@example.test"], true).unwrap();
        run_git(&root, &["config", "user.name", "Merge Test"], true).unwrap();
        fs::write(root.join("main.ts"), "let value: number = 0;\n").unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_commit(&root, "base").unwrap();
        let main = git_status(&root).unwrap().branch.unwrap();

        git_create_branch(&root, "feature", true).unwrap();
        fs::write(root.join("feature.ts"), "export const feature = true;\n").unwrap();
        git_stage(&root, &["feature.ts".to_owned()]).unwrap();
        git_commit(&root, "feature").unwrap();
        git_switch_branch(&root, &main).unwrap();
        let fast_forward = git_merge_branch(&root, "feature").unwrap();
        assert_eq!(fast_forward.outcome, GitMergeOutcome::FastForwarded);
        assert_eq!(fast_forward.current_branch, main);
        assert_eq!(fast_forward.source_branch, "feature");
        assert!(root.join("feature.ts").is_file());
        let repeated = git_merge_branch(&root, "feature").unwrap();
        assert_eq!(repeated.outcome, GitMergeOutcome::AlreadyUpToDate);
        assert!(git_status(&root).unwrap().changes.is_empty());

        git_create_branch(&root, "topic", true).unwrap();
        fs::write(root.join("topic.ts"), "export const topic = 1;\n").unwrap();
        git_stage(&root, &["topic.ts".to_owned()]).unwrap();
        git_commit(&root, "topic").unwrap();
        git_switch_branch(&root, &main).unwrap();
        fs::write(root.join("main.ts"), "let value: number = 1;\n").unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_commit(&root, "main").unwrap();
        let merged = git_merge_branch(&root, "topic").unwrap();
        assert_eq!(merged.outcome, GitMergeOutcome::Merged);
        assert!(root.join("topic.ts").is_file());
        assert_eq!(
            fs::read_to_string(root.join("main.ts")).unwrap(),
            "let value: number = 1;\n"
        );
        assert!(git_status(&root).unwrap().changes.is_empty());

        git_create_branch(&root, "conflict", true).unwrap();
        fs::write(root.join("main.ts"), "let value: number = 2;\n").unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_commit(&root, "conflicting topic").unwrap();
        git_switch_branch(&root, &main).unwrap();
        fs::write(root.join("main.ts"), "let value: number = 3;\n").unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_commit(&root, "conflicting main").unwrap();
        assert!(matches!(
            git_merge_branch(&root, "missing"),
            Err(GitError::InvalidBranchName(message)) if message.contains("不存在")
        ));
        let conflicted = git_merge_branch(&root, "conflict").unwrap();
        assert_eq!(
            conflicted.outcome,
            GitMergeOutcome::Conflicts {
                paths: vec!["main.ts".to_owned()]
            }
        );
        let worktree = fs::read_to_string(root.join("main.ts")).unwrap();
        assert!(worktree.contains("<<<<<<< HEAD"));
        assert!(worktree.contains("======="));
        assert!(worktree.contains(">>>>>>> conflict"));
        let conflicted_status = git_status(&root).unwrap();
        assert!(conflicted_status.merge_in_progress);
        assert!(
            conflicted_status
                .changes
                .iter()
                .any(|change| change.kind == GitChangeKind::Unmerged)
        );
        assert!(matches!(
            git_merge_branch(&root, "feature"),
            Err(GitError::Command(message)) if message.contains("当前合并")
        ));

        fs::write(root.join("main.ts"), "let value: number = 4;\n").unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        assert!(git_status(&root).unwrap().merge_in_progress);
        git_commit(&root, "resolve merge conflict").unwrap();
        let resolved_status = git_status(&root).unwrap();
        assert!(!resolved_status.merge_in_progress);
        assert!(resolved_status.changes.is_empty());
        git_create_branch(&root, "abandon-me", true).unwrap();
        fs::write(root.join("main.ts"), "let value: number = 5;\n").unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_commit(&root, "topic to abandon").unwrap();
        git_switch_branch(&root, &main).unwrap();
        fs::write(root.join("main.ts"), "let value: number = 6;\n").unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_commit(&root, "main before abandon").unwrap();
        assert!(matches!(
            git_merge_branch(&root, "abandon-me").unwrap().outcome,
            GitMergeOutcome::Conflicts { .. }
        ));
        fs::write(root.join("main.ts"), "let value: number = 7;\n").unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_merge_abort(&root).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("main.ts")).unwrap(),
            "let value: number = 6;\n"
        );
        let aborted_status = git_status(&root).unwrap();
        assert!(!aborted_status.merge_in_progress);
        assert!(aborted_status.changes.is_empty());
        assert!(matches!(
            git_merge_abort(&root),
            Err(GitError::Command(message)) if message.contains("没有正在进行")
        ));
        fs::write(root.join("main.ts"), "let pending: number = 8;\n").unwrap();
        assert!(matches!(
            git_merge_branch(&root, "feature"),
            Err(GitError::Command(message)) if message.contains("已有的本地更改")
        ));
        run_git(&root, &["checkout", "--", "main.ts"], true).unwrap();
        assert!(matches!(
            git_merge_branch(&root, &main),
            Err(GitError::InvalidBranchName(message)) if message.contains("合并到自身")
        ));
        run_git(&root, &["checkout", "--detach"], true).unwrap();
        assert!(matches!(
            git_merge_branch(&root, "feature"),
            Err(GitError::Command(message)) if message.contains("分离 HEAD")
        ));
        remove_temp_dir(&root);
    }

    #[test]
    fn rebases_resolves_conflicts_continues_and_aborts_in_a_real_repository() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let unique = unique_temp_id();
        let root =
            std::env::temp_dir().join(format!("deveco-git-rebase-{}-{unique}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        git_init(&root).unwrap();
        run_git(
            &root,
            &["config", "user.email", "rebase@example.test"],
            true,
        )
        .unwrap();
        run_git(&root, &["config", "user.name", "Rebase Test"], true).unwrap();
        fs::write(root.join("main.ts"), "const value = 1;\n").unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_commit(&root, "base").unwrap();
        let main = git_status(&root).unwrap().branch.unwrap();

        fs::write(root.join("main.ts"), "const value = 2;\n").unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_commit(&root, "main advance").unwrap();
        git_create_branch(&root, "feature", true).unwrap();
        run_git(&root, &["reset", "--hard", "HEAD~1"], true).unwrap();
        fs::write(root.join("feature.ts"), "export const feature = 1;\n").unwrap();
        git_stage(&root, &["feature.ts".to_owned()]).unwrap();
        git_commit(&root, "feature support file").unwrap();
        fs::write(root.join("main.ts"), "const value = 10;\n").unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_commit(&root, "feature value").unwrap();
        let main_oid =
            String::from_utf8_lossy(&run_git(&root, &["rev-parse", &main], true).unwrap().stdout)
                .trim()
                .to_owned();

        assert!(matches!(
            git_rebase_branch(&root, "missing"),
            Err(GitError::InvalidBranchName(message)) if message.contains("不存在")
        ));
        let conflicted = git_rebase_branch(&root, &main).unwrap();
        assert_eq!(
            conflicted.outcome,
            GitRebaseOutcome::Conflicts {
                paths: vec!["main.ts".to_owned()]
            }
        );
        let status = git_status(&root).unwrap();
        assert!(status.rebase_in_progress);
        assert_eq!(status.rebase_branch.as_deref(), Some("feature"));
        assert!(!status.merge_in_progress);
        assert!(status.branch.is_none());
        assert!(status.detached);
        assert!(
            status.changes.iter().any(|change| {
                change.path == "main.ts" && change.kind == GitChangeKind::Unmerged
            })
        );
        assert!(
            fs::read_to_string(root.join("main.ts"))
                .unwrap()
                .contains("<<<<<<<")
        );
        assert!(matches!(
            git_rebase_continue(&root),
            Err(GitError::Command(message)) if message.contains("未解决")
        ));
        assert!(matches!(
            git_commit(&root, "must not commit during rebase"),
            Err(GitError::Command(message)) if message.contains("正在变基")
        ));
        assert!(matches!(
            git_merge_branch(&root, &main),
            Err(GitError::Command(message)) if message.contains("当前变基")
        ));
        assert!(matches!(
            git_switch_branch(&root, &main),
            Err(GitError::Command(message)) if message.contains("当前变基")
        ));
        assert!(matches!(
            git_rebase_branch(&root, &main),
            Err(GitError::Command(message)) if message.contains("当前变基")
        ));

        fs::write(root.join("main.ts"), "const value = 20;\n").unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        let staged_status = git_status(&root).unwrap();
        assert!(staged_status.rebase_in_progress);
        assert!(
            staged_status
                .changes
                .iter()
                .all(|change| change.kind != GitChangeKind::Unmerged)
        );
        assert!(matches!(
            git_unstage(&root, &["main.ts".to_owned()], true),
            Err(GitError::Command(message)) if message.contains("取消暂存")
                && message.contains("当前变基")
        ));
        assert!(matches!(
            git_apply_hunk(&root, "", 0, GitHunkOperation::Unstage),
            Err(GitError::Command(message)) if message.contains("当前变基")
        ));
        assert!(matches!(
            git_stash_push(&root, None, false),
            Err(GitError::Command(message)) if message.contains("当前变基")
        ));
        assert!(matches!(
            git_stash_pop(&root, 0),
            Err(GitError::Command(message)) if message.contains("当前变基")
        ));
        let continued = git_rebase_continue(&root).unwrap();
        assert_eq!(continued.outcome, GitRebaseOutcome::Completed);
        assert_eq!(continued.branch.as_deref(), Some("feature"));
        let status = git_status(&root).unwrap();
        assert!(!status.rebase_in_progress);
        assert!(!status.merge_in_progress);
        assert_eq!(status.branch.as_deref(), Some("feature"));
        assert_eq!(status.rebase_branch, None);
        assert!(status.changes.is_empty());
        assert_eq!(
            fs::read_to_string(root.join("main.ts")).unwrap(),
            "const value = 20;\n"
        );
        assert!(
            run_git(
                &root,
                &["merge-base", "--is-ancestor", &main_oid, "HEAD"],
                true
            )
            .unwrap()
            .status
            .success()
        );
        assert_eq!(
            String::from_utf8_lossy(
                &run_git(
                    &root,
                    &[
                        "rev-list",
                        "--merges",
                        "--count",
                        &format!("{main_oid}..HEAD")
                    ],
                    true,
                )
                .unwrap()
                .stdout
            )
            .trim(),
            "0"
        );
        assert!(matches!(
            git_rebase_continue(&root),
            Err(GitError::Command(message)) if message.contains("没有正在进行")
        ));
        assert_eq!(
            git_rebase_branch(&root, &main).unwrap().outcome,
            GitRebaseOutcome::AlreadyUpToDate
        );
        assert!(matches!(
            git_rebase_branch(&root, "feature"),
            Err(GitError::InvalidBranchName(message)) if message.contains("变基到自身")
        ));

        git_create_branch(&root, "abort-topic", true).unwrap();
        fs::write(root.join("main.ts"), "const value = 30;\n").unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_commit(&root, "abort topic value").unwrap();
        let topic_before =
            String::from_utf8_lossy(&run_git(&root, &["rev-parse", "HEAD"], true).unwrap().stdout)
                .trim()
                .to_owned();
        git_switch_branch(&root, &main).unwrap();
        fs::write(root.join("main.ts"), "const value = 40;\n").unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_commit(&root, "main value 40").unwrap();
        git_switch_branch(&root, "abort-topic").unwrap();
        let aborted = git_rebase_branch(&root, &main).unwrap();
        assert!(matches!(
            aborted.outcome,
            GitRebaseOutcome::Conflicts { .. }
        ));
        fs::write(root.join("main.ts"), "const value = 50;\n").unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_rebase_abort(&root).unwrap();
        let after_abort = git_status(&root).unwrap();
        assert!(!after_abort.rebase_in_progress);
        assert_eq!(after_abort.branch.as_deref(), Some("abort-topic"));
        assert!(after_abort.changes.is_empty());
        assert_eq!(
            fs::read_to_string(root.join("main.ts")).unwrap(),
            "const value = 30;\n"
        );
        assert_eq!(
            String::from_utf8_lossy(&run_git(&root, &["rev-parse", "HEAD"], true).unwrap().stdout)
                .trim(),
            topic_before
        );
        assert!(matches!(
            git_rebase_abort(&root),
            Err(GitError::Command(message)) if message.contains("没有正在进行")
        ));

        fs::write(root.join("main.ts"), "const pending = 1;\n").unwrap();
        assert!(matches!(
            git_rebase_branch(&root, &main),
            Err(GitError::Command(message)) if message.contains("已有的本地更改")
        ));
        run_git(&root, &["checkout", "--", "main.ts"], true).unwrap();
        remove_temp_dir(&root);
    }

    #[test]
    fn logs_branches_stashes_and_commit_diffs_in_a_real_repository() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let unique = unique_temp_id();
        let root =
            std::env::temp_dir().join(format!("deveco-git-extras-{}-{unique}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        git_init(&root).unwrap();
        run_git(&root, &["config", "user.email", "rune@example.test"], true).unwrap();
        run_git(&root, &["config", "user.name", "Rune Test"], true).unwrap();

        assert!(git_log(&root, 10).unwrap().is_empty());
        assert!(git_branches(&root).unwrap().is_empty());
        assert!(!git_stash_push(&root, None, false).unwrap());

        fs::write(root.join("main.ts"), "let value: number = 1;\n").unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_commit(&root, "initial commit").unwrap();
        let base_branch = git_status(&root).unwrap().branch.unwrap();
        let initial_log = git_log(&root, 10).unwrap();
        assert_eq!(initial_log.len(), 1);
        assert_eq!(initial_log[0].subject, "initial commit");
        assert_eq!(initial_log[0].author, "Rune Test");
        assert_eq!(initial_log[0].hash.len(), 40);
        assert!(
            initial_log[0]
                .refs
                .iter()
                .any(|reference| reference.starts_with("HEAD -> "))
        );

        git_create_branch(&root, "feature/ui", true).unwrap();
        assert_eq!(
            git_status(&root).unwrap().branch.as_deref(),
            Some("feature/ui")
        );
        fs::write(root.join("main.ts"), "let value: number = 2;\n").unwrap();
        git_stage(&root, &["main.ts".to_owned()]).unwrap();
        git_commit(&root, "feature commit").unwrap();
        let feature_commit = git_log(&root, 1).unwrap().remove(0);
        assert_eq!(feature_commit.subject, "feature commit");

        let patch = git_commit_diff(&root, &feature_commit.hash).unwrap();
        assert!(patch.contains("-let value: number = 1;"));
        assert!(patch.contains("+let value: number = 2;"));
        assert!(patch.contains("diff --git a/main.ts b/main.ts"));
        assert!(matches!(
            git_commit_diff(&root, "not-a-hash"),
            Err(GitError::InvalidCommit(_))
        ));

        let branches = git_branches(&root).unwrap();
        assert_eq!(branches.len(), 2);
        let current = branches.iter().find(|branch| branch.current).unwrap();
        assert_eq!(current.name, "feature/ui");
        assert!(current.last_subject.contains("feature commit"));
        let original = branches
            .iter()
            .find(|branch| branch.name == base_branch)
            .unwrap();
        assert!(!original.current);
        assert_eq!(original.last_subject, "initial commit");

        git_create_branch(&root, "release/v1", false).unwrap();
        assert_eq!(
            git_status(&root).unwrap().branch.as_deref(),
            Some("feature/ui")
        );
        assert!(
            git_branches(&root)
                .unwrap()
                .iter()
                .any(|branch| branch.name == "release/v1")
        );

        for invalid in [
            "",
            "-bad",
            "has space",
            "a..b",
            "x.lock",
            "a~b",
            "@",
            "a//b",
            "a/",
        ] {
            assert!(
                matches!(
                    git_create_branch(&root, invalid, true),
                    Err(GitError::InvalidBranchName(_))
                ),
                "expected invalid branch name for {invalid:?}"
            );
        }
        assert!(matches!(
            git_switch_branch(&root, "missing-branch"),
            Err(GitError::Command(_))
        ));

        git_switch_branch(&root, &base_branch).unwrap();
        assert_eq!(
            git_status(&root).unwrap().branch.as_deref(),
            Some(base_branch.as_str())
        );

        fs::write(root.join("main.ts"), "let value: number = 3;\n").unwrap();
        fs::write(root.join("notes.md"), "untracked\n").unwrap();
        assert!(git_stash_push(&root, Some("wip probe"), true).unwrap());
        let status = git_status(&root).unwrap();
        assert!(status.changes.is_empty());
        assert!(!root.join("notes.md").exists());
        let stashes = git_stash_list(&root).unwrap();
        assert_eq!(stashes.len(), 1);
        assert_eq!(stashes[0].index, 0);
        assert!(stashes[0].message.contains("wip probe"));
        assert!(stashes[0].message.contains(&base_branch));
        assert!(stashes[0].date.contains('T'));

        git_stash_pop(&root, 0).unwrap();
        assert!(git_stash_list(&root).unwrap().is_empty());
        assert_eq!(
            fs::read_to_string(root.join("main.ts")).unwrap(),
            "let value: number = 3;\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("notes.md")).unwrap(),
            "untracked\n"
        );

        assert!(git_stash_push(&root, None, true).unwrap());
        assert_eq!(git_stash_list(&root).unwrap().len(), 1);
        git_stash_drop(&root, 0).unwrap();
        assert!(git_stash_list(&root).unwrap().is_empty());
        assert!(git_status(&root).unwrap().changes.is_empty());
        assert!(!root.join("notes.md").exists());

        remove_temp_dir(&root);
    }
}
