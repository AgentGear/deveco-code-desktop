use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::workspace::{EntryKind, Workspace, WorkspaceError};

pub const MAX_REVIEW_FILE_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_REVIEW_BASELINE_BYTES: usize = 32 * 1024 * 1024;
const MAX_DIFF_LINES: usize = 2_400;
const MAX_DIFF_EDIT_DISTANCE: usize = 1_500;
const DIFF_CONTEXT_LINES: usize = 3;

#[derive(Clone, Debug, Default)]
pub struct ChangeBaseline {
    files: BTreeMap<PathBuf, String>,
    known_paths: BTreeSet<PathBuf>,
    truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedTextFile {
    pub relative_path: PathBuf,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangeComparison {
    pub files: Vec<ChangedTextFile>,
    pub complete: bool,
}

impl ChangeBaseline {
    /// Captures textual workspace files. Binary files and files above the review limit are not
    /// included; `complete` is false when a size or count limit prevented full coverage.
    pub fn capture(workspace: &Workspace) -> Self {
        let (files, known_paths, truncated) = capture_text_files(workspace);
        Self {
            files,
            known_paths,
            truncated,
        }
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn is_complete(&self) -> bool {
        !self.truncated
    }

    /// Compares the baseline with the workspace's current snapshot. Callers must refresh the
    /// workspace before comparing so newly created and deleted files are represented.
    pub fn compare(&self, workspace: &Workspace) -> ChangeComparison {
        let (current, current_known_paths, current_truncated) = capture_text_files(workspace);
        let baseline_paths = self.files.keys().cloned().collect::<BTreeSet<_>>();
        let current_paths = current.keys().cloned().collect::<BTreeSet<_>>();
        let mut complete = !self.truncated && !current_truncated;
        let mut files = Vec::new();

        for path in &current_paths {
            let after = current.get(path).cloned().unwrap_or_default();
            match self.files.get(path) {
                Some(before) if before != &after => files.push(ChangedTextFile {
                    relative_path: path.clone(),
                    before: Some(before.clone()),
                    after: Some(after),
                }),
                Some(_) => {}
                None if self.known_paths.contains(path) => {
                    // The file existed at baseline but was binary or too large to review.
                    complete = false;
                }
                None => files.push(ChangedTextFile {
                    relative_path: path.clone(),
                    before: None,
                    after: Some(after),
                }),
            }
        }
        for path in &baseline_paths {
            if current_known_paths.contains(path) && !current_paths.contains(path) {
                // The file still exists but is no longer a reviewable text file.
                complete = false;
            }
        }
        for path in &baseline_paths {
            if !current_known_paths.contains(path) {
                files.push(ChangedTextFile {
                    relative_path: path.clone(),
                    before: self.files.get(path).cloned(),
                    after: None,
                });
            }
        }
        files.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
        ChangeComparison { files, complete }
    }
}

fn capture_text_files(
    workspace: &Workspace,
) -> (BTreeMap<PathBuf, String>, BTreeSet<PathBuf>, bool) {
    let mut files = BTreeMap::new();
    let known_paths = workspace
        .snapshot()
        .entries
        .iter()
        .filter(|entry| entry.kind == EntryKind::File)
        .map(|entry| entry.relative_path.clone())
        .collect::<BTreeSet<_>>();
    let mut total_bytes = 0usize;
    let mut truncated = false;

    for entry in &workspace.snapshot().entries {
        if entry.kind != EntryKind::File {
            continue;
        }
        let absolute = workspace.root().join(&entry.relative_path);
        let Ok(metadata) = fs::metadata(&absolute) else {
            truncated = true;
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        if metadata.len() > MAX_REVIEW_FILE_BYTES {
            truncated = true;
            continue;
        }
        let text = match workspace.read_text(&entry.relative_path) {
            Ok(text) => text,
            Err(WorkspaceError::Binary { .. }) => continue,
            Err(_) => {
                truncated = true;
                continue;
            }
        };
        if total_bytes.saturating_add(text.len()) > MAX_REVIEW_BASELINE_BYTES {
            truncated = true;
            break;
        }
        total_bytes += text.len();
        files.insert(entry.relative_path.clone(), text);
    }
    (files, known_paths, truncated)
}

pub fn restore_review_file(
    workspace: &Workspace,
    relative: &Path,
    content: Option<&str>,
) -> Result<(), WorkspaceError> {
    match content {
        Some(text) => {
            let absolute = workspace.root().join(relative);
            if absolute.is_file() {
                workspace.write_text(relative, text)
            } else if absolute.exists() {
                Err(WorkspaceError::NotFile { path: absolute })
            } else {
                if let Some(parent) = relative
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    && !workspace.root().join(parent).is_dir()
                {
                    workspace.create_directory(parent)?;
                }
                workspace.create_file(relative, text)
            }
        }
        None => {
            let absolute = workspace.root().join(relative);
            match fs::symlink_metadata(&absolute) {
                Ok(metadata) if metadata.is_file() => workspace.remove_file(relative),
                Ok(_) => Err(WorkspaceError::NotFile { path: absolute }),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(WorkspaceError::Io {
                    path: absolute,
                    message: error.to_string(),
                }),
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffLineKind {
    Hunk,
    Context,
    Added,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewDiffLine {
    pub kind: DiffLineKind,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewHunk {
    pub header: String,
    pub lines: Vec<ReviewDiffLine>,
    pub added: usize,
    pub removed: usize,
    pub old_byte_start: usize,
    pub old_byte_end: usize,
    pub new_byte_start: usize,
    pub new_byte_end: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HunkDecision {
    Pending,
    Accepted,
    Rejected,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewDiff {
    pub lines: Vec<ReviewDiffLine>,
    pub hunks: Vec<ReviewHunk>,
    pub added: usize,
    pub removed: usize,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edit {
    Equal,
    Delete,
    Insert,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RawKind {
    Context,
    Added,
    Removed,
}

struct RawLine<'a> {
    kind: RawKind,
    text: &'a str,
}

pub fn diff_text(before: &str, after: &str) -> ReviewDiff {
    if before == after {
        return ReviewDiff::default();
    }
    let before_lines = source_lines(before);
    let after_lines = source_lines(after);
    let old_offsets = line_offsets(&before_lines);
    let new_offsets = line_offsets(&after_lines);
    let (ops, coarse) = edit_script(&before_lines, &after_lines);
    let mut raw = Vec::with_capacity(before_lines.len() + after_lines.len());
    let mut before_index = 0usize;
    let mut after_index = 0usize;
    let mut added = 0usize;
    let mut removed = 0usize;

    for operation in ops {
        match operation {
            Edit::Equal => {
                raw.push(RawLine {
                    kind: RawKind::Context,
                    text: before_lines[before_index],
                });
                before_index += 1;
                after_index += 1;
            }
            Edit::Delete => {
                raw.push(RawLine {
                    kind: RawKind::Removed,
                    text: before_lines[before_index],
                });
                before_index += 1;
                removed += 1;
            }
            Edit::Insert => {
                raw.push(RawLine {
                    kind: RawKind::Added,
                    text: after_lines[after_index],
                });
                after_index += 1;
                added += 1;
            }
        }
    }

    let mut windows = Vec::<(usize, usize)>::new();
    for (index, line) in raw.iter().enumerate() {
        if line.kind == RawKind::Context {
            continue;
        }
        let start = index.saturating_sub(DIFF_CONTEXT_LINES);
        let end = (index + DIFF_CONTEXT_LINES + 1).min(raw.len());
        if let Some(last) = windows.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            windows.push((start, end));
        }
    }

    let mut old_prefix = Vec::with_capacity(raw.len() + 1);
    let mut new_prefix = Vec::with_capacity(raw.len() + 1);
    old_prefix.push(0usize);
    new_prefix.push(0usize);
    for line in &raw {
        let next_old =
            old_prefix.last().copied().unwrap_or(0) + usize::from(line.kind != RawKind::Added);
        let next_new =
            new_prefix.last().copied().unwrap_or(0) + usize::from(line.kind != RawKind::Removed);
        old_prefix.push(next_old);
        new_prefix.push(next_new);
    }

    let mut lines = Vec::new();
    let mut hunks = Vec::new();
    let mut truncated = coarse;
    'windows: for (start, end) in windows {
        let old_count = old_prefix[end] - old_prefix[start];
        let new_count = new_prefix[end] - new_prefix[start];
        let old_start = if old_count == 0 {
            old_prefix[start]
        } else {
            old_prefix[start] + 1
        };
        let new_start = if new_count == 0 {
            new_prefix[start]
        } else {
            new_prefix[start] + 1
        };
        if lines.len() >= MAX_DIFF_LINES {
            truncated = true;
            break;
        }
        let header = format!("@@ -{old_start},{old_count} +{new_start},{new_count} @@");
        lines.push(ReviewDiffLine {
            kind: DiffLineKind::Hunk,
            text: header.clone(),
        });
        let mut hunk_lines = Vec::with_capacity(end - start);
        let mut hunk_added = 0usize;
        let mut hunk_removed = 0usize;
        for line in &raw[start..end] {
            if lines.len() >= MAX_DIFF_LINES {
                truncated = true;
                break 'windows;
            }
            let (kind, prefix) = match line.kind {
                RawKind::Context => (DiffLineKind::Context, ' '),
                RawKind::Added => (DiffLineKind::Added, '+'),
                RawKind::Removed => (DiffLineKind::Removed, '-'),
            };
            if kind == DiffLineKind::Added {
                hunk_added += 1;
            } else if kind == DiffLineKind::Removed {
                hunk_removed += 1;
            }
            let rendered = ReviewDiffLine {
                kind,
                text: format!("{prefix} {}", display_line(line.text)),
            };
            lines.push(rendered.clone());
            hunk_lines.push(rendered);
        }
        let old_index_start = old_prefix[start];
        let old_index_end = old_prefix[end];
        let new_index_start = new_prefix[start];
        let new_index_end = new_prefix[end];
        hunks.push(ReviewHunk {
            header,
            lines: hunk_lines,
            added: hunk_added,
            removed: hunk_removed,
            old_byte_start: old_offsets[old_index_start],
            old_byte_end: old_offsets[old_index_end],
            new_byte_start: new_offsets[new_index_start],
            new_byte_end: new_offsets[new_index_end],
        });
    }

    ReviewDiff {
        lines,
        hunks,
        added,
        removed,
        truncated,
    }
}

pub fn compose_review_text(
    before: &str,
    after: &str,
    diff: &ReviewDiff,
    decisions: &[HunkDecision],
) -> Option<String> {
    if diff.truncated || decisions.len() != diff.hunks.len() {
        return None;
    }
    let mut output = String::with_capacity(before.len());
    let mut old_cursor = 0usize;
    for (hunk, decision) in diff.hunks.iter().zip(decisions) {
        if hunk.old_byte_start < old_cursor
            || hunk.old_byte_end < hunk.old_byte_start
            || hunk.old_byte_end > before.len()
            || hunk.new_byte_end < hunk.new_byte_start
            || hunk.new_byte_end > after.len()
            || !before.is_char_boundary(hunk.old_byte_start)
            || !before.is_char_boundary(hunk.old_byte_end)
            || !after.is_char_boundary(hunk.new_byte_start)
            || !after.is_char_boundary(hunk.new_byte_end)
        {
            return None;
        }
        output.push_str(&before[old_cursor..hunk.old_byte_start]);
        match decision {
            HunkDecision::Pending | HunkDecision::Accepted => {
                output.push_str(&after[hunk.new_byte_start..hunk.new_byte_end]);
            }
            HunkDecision::Rejected => {
                output.push_str(&before[hunk.old_byte_start..hunk.old_byte_end]);
            }
        }
        old_cursor = hunk.old_byte_end;
    }
    output.push_str(&before[old_cursor..]);
    Some(output)
}

fn source_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        Vec::new()
    } else {
        text.split_inclusive('\n').collect()
    }
}

fn line_offsets(lines: &[&str]) -> Vec<usize> {
    let mut offsets = Vec::with_capacity(lines.len() + 1);
    let mut total = 0usize;
    offsets.push(0);
    for line in lines {
        total += line.len();
        offsets.push(total);
    }
    offsets
}

fn display_line(line: &str) -> &str {
    line.strip_suffix('\n')
        .unwrap_or(line)
        .strip_suffix('\r')
        .unwrap_or_else(|| line.strip_suffix('\n').unwrap_or(line))
}

fn edit_script(before: &[&str], after: &[&str]) -> (Vec<Edit>, bool) {
    let mut prefix = 0usize;
    let common = before.len().min(after.len());
    while prefix < common && before[prefix] == after[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < before.len().saturating_sub(prefix)
        && suffix < after.len().saturating_sub(prefix)
        && before[before.len() - 1 - suffix] == after[after.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let before_middle = &before[prefix..before.len() - suffix];
    let after_middle = &after[prefix..after.len() - suffix];
    let mut operations = vec![Edit::Equal; prefix];
    let (middle, coarse) = match myers_operations(before_middle, after_middle) {
        Some(middle) => (middle, false),
        None => {
            let mut fallback = vec![Edit::Delete; before_middle.len()];
            fallback.extend(std::iter::repeat_n(Edit::Insert, after_middle.len()));
            (fallback, true)
        }
    };
    operations.extend(middle);
    operations.extend(std::iter::repeat_n(Edit::Equal, suffix));
    (operations, coarse)
}

fn myers_operations(before: &[&str], after: &[&str]) -> Option<Vec<Edit>> {
    let before_len = before.len();
    let after_len = after.len();
    if before_len == 0 {
        return Some(vec![Edit::Insert; after_len]);
    }
    if after_len == 0 {
        return Some(vec![Edit::Delete; before_len]);
    }
    let maximum = before_len + after_len;
    let limit = maximum.min(MAX_DIFF_EDIT_DISTANCE);
    let offset = maximum as isize;
    let mut frontier = vec![0isize; maximum * 2 + 3];
    let mut trace = Vec::new();
    let mut completed_depth = None;

    'search: for depth in 0..=limit {
        trace.push(frontier.clone());
        let depth_signed = depth as isize;
        for diagonal in (-depth_signed..=depth_signed).step_by(2) {
            let index = (diagonal + offset + 1) as usize;
            let down = diagonal == -depth_signed
                || (diagonal != depth_signed && frontier[index - 1] < frontier[index + 1]);
            let mut x = if down {
                frontier[index + 1]
            } else {
                frontier[index - 1] + 1
            };
            let mut y = x - diagonal;
            while x < before_len as isize
                && y < after_len as isize
                && before[x as usize] == after[y as usize]
            {
                x += 1;
                y += 1;
            }
            frontier[index] = x;
            if x >= before_len as isize && y >= after_len as isize {
                completed_depth = Some(depth);
                break 'search;
            }
        }
    }

    let completed_depth = completed_depth?;
    let mut operations = Vec::new();
    let mut x = before_len as isize;
    let mut y = after_len as isize;
    for depth in (0..=completed_depth).rev() {
        let previous = &trace[depth];
        let diagonal = x - y;
        let depth_signed = depth as isize;
        let index = (diagonal + offset + 1) as usize;
        let previous_diagonal = if diagonal == -depth_signed
            || (diagonal != depth_signed && previous[index - 1] < previous[index + 1])
        {
            diagonal + 1
        } else {
            diagonal - 1
        };
        let previous_x = previous[(previous_diagonal + offset + 1) as usize];
        let previous_y = previous_x - previous_diagonal;
        while x > previous_x && y > previous_y {
            operations.push(Edit::Equal);
            x -= 1;
            y -= 1;
        }
        if depth > 0 {
            if x == previous_x {
                operations.push(Edit::Insert);
                y -= 1;
            } else {
                operations.push(Edit::Delete);
                x -= 1;
            }
        }
    }
    operations.reverse();
    Some(operations)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace_with(files: &[(&str, &str)]) -> (PathBuf, Workspace) {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("deveco-change-review-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        for (path, text) in files {
            let absolute = root.join(path);
            if let Some(parent) = absolute.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(absolute, text).unwrap();
        }
        let workspace = Workspace::open(&root).unwrap();
        (root, workspace)
    }

    #[test]
    fn compares_modified_added_and_deleted_text_files() {
        let (root, workspace) =
            workspace_with(&[("src/edit.ts", "old\n"), ("src/gone.ts", "bye\n")]);
        let baseline = ChangeBaseline::capture(&workspace);
        fs::write(root.join("src/edit.ts"), "new\n").unwrap();
        fs::remove_file(root.join("src/gone.ts")).unwrap();
        fs::write(root.join("src/added.ts"), "hello\n").unwrap();
        let mut workspace = workspace;
        workspace.refresh();

        let comparison = baseline.compare(&workspace);
        assert!(comparison.complete);
        assert_eq!(comparison.files.len(), 3);
        assert_eq!(
            comparison.files[0].relative_path,
            PathBuf::from("src/added.ts")
        );
        assert_eq!(comparison.files[0].before, None);
        assert_eq!(comparison.files[0].after.as_deref(), Some("hello\n"));
        assert_eq!(
            comparison.files[1].relative_path,
            PathBuf::from("src/edit.ts")
        );
        assert_eq!(comparison.files[1].before.as_deref(), Some("old\n"));
        assert_eq!(comparison.files[1].after.as_deref(), Some("new\n"));
        assert_eq!(
            comparison.files[2].relative_path,
            PathBuf::from("src/gone.ts")
        );
        assert_eq!(comparison.files[2].before.as_deref(), Some("bye\n"));
        assert_eq!(comparison.files[2].after, None);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn restores_modified_added_deleted_and_nested_files() {
        let (root, workspace) = workspace_with(&[("edit.ts", "before\n"), ("delete.ts", "back\n")]);
        restore_review_file(&workspace, Path::new("edit.ts"), Some("original\n")).unwrap();
        restore_review_file(&workspace, Path::new("delete.ts"), Some("restored\n")).unwrap();
        restore_review_file(&workspace, Path::new("nested/new.ts"), Some("new\n")).unwrap();
        restore_review_file(&workspace, Path::new("nested/new.ts"), None).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("edit.ts")).unwrap(),
            "original\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("delete.ts")).unwrap(),
            "restored\n"
        );
        assert!(!root.join("nested/new.ts").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn skips_files_that_cross_the_text_boundary() {
        let (root, mut workspace) = workspace_with(&[("src/text.ts", "before\n")]);
        fs::write(root.join("src/image.bin"), [0_u8, 1, 2, 3]).unwrap();
        workspace.refresh();
        let baseline = ChangeBaseline::capture(&workspace);
        fs::write(root.join("src/image.bin"), "now text\n").unwrap();
        fs::write(root.join("src/text.ts"), [0_u8, 7, 8]).unwrap();
        workspace.refresh();

        let comparison = baseline.compare(&workspace);
        assert!(comparison.files.is_empty());
        assert!(!comparison.complete);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn computes_line_diff_with_hunks_and_counts() {
        let before = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\n";
        let after = "one\nTWO\nthree\nfour\nfive\nsix\nseven\neight\nnine\n";
        let diff = diff_text(before, after);
        assert_eq!(diff.added, 2);
        assert_eq!(diff.removed, 1);
        assert!(!diff.truncated);
        assert!(
            diff.lines
                .iter()
                .any(|line| { line.kind == DiffLineKind::Removed && line.text == "- two" })
        );
        assert!(
            diff.lines
                .iter()
                .any(|line| { line.kind == DiffLineKind::Added && line.text == "+ TWO" })
        );
        assert!(
            diff.lines
                .iter()
                .any(|line| { line.kind == DiffLineKind::Added && line.text == "+ nine" })
        );
        assert!(
            diff.lines
                .iter()
                .any(|line| line.kind == DiffLineKind::Hunk)
        );
    }

    #[test]
    fn diff_handles_insertions_deletions_and_no_final_newline() {
        assert_eq!(diff_text("", "a\nb").added, 2);
        assert_eq!(diff_text("a\nb", "").removed, 2);
        let changed = diff_text("first\nsecond", "first\nchanged");
        assert_eq!(changed.added, 1);
        assert_eq!(changed.removed, 1);
        assert!(
            changed
                .lines
                .iter()
                .any(|line| line.kind == DiffLineKind::Added && line.text == "+ changed")
        );
    }

    #[test]
    fn diff_coalesces_nearby_changes_and_splits_distant_hunks() {
        let before = (1..=20).map(|n| format!("line {n}\n")).collect::<String>();
        let mut after_lines = before.lines().map(ToOwned::to_owned).collect::<Vec<_>>();
        after_lines[1] = "changed 2".to_owned();
        after_lines[2] = "changed 3".to_owned();
        after_lines[17] = "changed 18".to_owned();
        let after = format!("{}\n", after_lines.join("\n"));
        let diff = diff_text(&before, &after);
        assert_eq!(
            diff.lines
                .iter()
                .filter(|line| line.kind == DiffLineKind::Hunk)
                .count(),
            2
        );
    }

    #[test]
    fn huge_replacements_fall_back_to_bounded_output() {
        let before = (0..3_000)
            .map(|index| format!("before {index}\n"))
            .collect::<String>();
        let after = (0..3_000)
            .map(|index| format!("after {index}\n"))
            .collect::<String>();
        let diff = diff_text(&before, &after);
        assert!(diff.truncated);
        assert_eq!(diff.added, 3_000);
        assert_eq!(diff.removed, 3_000);
        assert!(diff.lines.len() <= MAX_DIFF_LINES);
    }

    #[test]
    fn exposes_review_hunks_and_composes_mixed_decisions() {
        let before = (1..=20).map(|n| format!("line {n}\n")).collect::<String>();
        let after_lines = (1..=20)
            .map(|n| {
                if n == 2 || n == 3 {
                    format!("changed {n}\n")
                } else if n == 18 {
                    "changed 18\n".to_owned()
                } else {
                    format!("line {n}\n")
                }
            })
            .collect::<Vec<_>>();
        let after = after_lines.concat();
        let diff = diff_text(&before, &after);

        assert!(!diff.truncated);
        assert_eq!(diff.hunks.len(), 2);
        assert_eq!(
            diff.lines
                .iter()
                .filter(|line| line.kind == DiffLineKind::Hunk)
                .count(),
            diff.hunks.len()
        );
        assert_eq!(
            diff.hunks.iter().map(|hunk| hunk.added).sum::<usize>(),
            diff.added
        );
        assert_eq!(
            diff.hunks.iter().map(|hunk| hunk.removed).sum::<usize>(),
            diff.removed
        );

        assert_eq!(
            compose_review_text(
                &before,
                &after,
                &diff,
                &[HunkDecision::Pending, HunkDecision::Pending]
            ),
            Some(after.clone())
        );
        assert_eq!(
            compose_review_text(
                &before,
                &after,
                &diff,
                &[HunkDecision::Rejected, HunkDecision::Rejected]
            ),
            Some(before.clone())
        );

        let first_only = after_lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                if index == 17 {
                    format!("line {}\n", index + 1)
                } else {
                    line.clone()
                }
            })
            .collect::<String>();
        assert_eq!(
            compose_review_text(
                &before,
                &after,
                &diff,
                &[HunkDecision::Accepted, HunkDecision::Rejected]
            ),
            Some(first_only)
        );
        let second_only = after_lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                if index == 1 || index == 2 {
                    format!("line {}\n", index + 1)
                } else {
                    line.clone()
                }
            })
            .collect::<String>();
        assert_eq!(
            compose_review_text(
                &before,
                &after,
                &diff,
                &[HunkDecision::Rejected, HunkDecision::Accepted]
            ),
            Some(second_only)
        );
    }

    #[test]
    fn composes_added_deleted_and_no_final_newline_files() {
        let added_before = "";
        let added_after = "a\nb\n";
        let added_diff = diff_text(added_before, added_after);
        assert_eq!(added_diff.hunks.len(), 1);
        assert_eq!(
            compose_review_text(
                added_before,
                added_after,
                &added_diff,
                &[HunkDecision::Rejected]
            )
            .as_deref(),
            Some("")
        );
        assert_eq!(
            compose_review_text(
                added_before,
                added_after,
                &added_diff,
                &[HunkDecision::Accepted]
            )
            .as_deref(),
            Some(added_after)
        );

        let deleted_diff = diff_text(added_after, "");
        assert_eq!(deleted_diff.hunks.len(), 1);
        assert_eq!(
            compose_review_text("a\nb\n", "", &deleted_diff, &[HunkDecision::Accepted]).as_deref(),
            Some("")
        );
        assert_eq!(
            compose_review_text("a\nb\n", "", &deleted_diff, &[HunkDecision::Rejected]).as_deref(),
            Some("a\nb\n")
        );

        let before = "first\nsecond";
        let after = "first\nchanged";
        let no_newline = diff_text(before, after);
        assert_eq!(
            compose_review_text(before, after, &no_newline, &[HunkDecision::Rejected]).as_deref(),
            Some(before)
        );
        assert_eq!(
            compose_review_text(before, after, &no_newline, &[HunkDecision::Accepted]).as_deref(),
            Some(after)
        );
    }

    #[test]
    fn refuses_hunk_composition_for_truncated_or_mismatched_diffs() {
        let before = (0..3_000)
            .map(|index| format!("before {index}\n"))
            .collect::<String>();
        let after = (0..3_000)
            .map(|index| format!("after {index}\n"))
            .collect::<String>();
        let truncated = diff_text(&before, &after);
        assert!(truncated.truncated);
        assert_eq!(
            compose_review_text(
                &before,
                &after,
                &truncated,
                &vec![HunkDecision::Accepted; truncated.hunks.len()]
            ),
            None
        );

        let diff = diff_text("one\n", "two\n");
        assert_eq!(compose_review_text("one\n", "two\n", &diff, &[]), None);
        assert_eq!(
            compose_review_text(
                "one\n",
                "two\n",
                &diff,
                &[HunkDecision::Accepted, HunkDecision::Rejected]
            ),
            None
        );
    }
}
