//! Shared native services for the generic DevEco Code Desktop workbench.
//!
//! It provides workspace access, multi-language navigation, formatting, folding,
//! terminal, Git and persisted editor state without a platform SDK dependency.

pub mod analysis;
pub mod change_review;
pub mod cmake;
pub mod editing;
pub mod folding;
pub mod formatter;
pub mod git;
pub mod occurrences;
pub mod output_diagnostics;
pub mod session;
pub mod settings;
pub mod terminal;
pub mod terminal_text;
pub mod watch;
pub mod workspace;

pub use analysis::{
    CompletionItem, CompletionKind, DefinitionTarget, DiagnosticSeverity, FileAnalysis,
    ModulePathEdit, ReferenceLocation, SourceDiagnostic, SourceSymbol, SymbolKind,
    WorkspaceAnalysis, analyze_source, analyze_workspace, apply_module_path_edits,
    apply_reference_renames, complete, complete_for_path, complete_import_specifiers,
    completion_prefix, definition_at, definition_for_path, identifier_at, identifier_prefix,
    identifier_references_for_path, import_specifier_text, in_import_specifier,
    is_valid_symbol_name, local_import_alias_at, module_path_edits_for_move,
    module_references_for_path, references_for_path,
};
pub use change_review::{
    ChangeBaseline, ChangeComparison, ChangedTextFile, DiffLineKind, HunkDecision, ReviewDiff,
    ReviewDiffLine, ReviewHunk, compose_review_text, diff_text, restore_review_file,
};
pub use cmake::{CmakeFileCandidate, complete_cmake, complete_cmake_with_files};
pub use editing::{
    ColumnSelectionState, ColumnSelectionStep, LineClipboard, TextCase, TextEditOperation,
    TextSelectionRange, auto_indent_multi_paste, auto_indent_pasted_text, delete_lines,
    duplicate_lines, expand_line_selection, expand_selection, indent_lines, insert_line,
    join_lines, line_clipboard, move_lines, outdent_lines, replace_selection,
    selected_line_end_positions, shrink_selection, sort_lines, step_column_selection,
    toggle_block_comment, toggle_line_comment, transform_case, transform_case_selections,
    trim_trailing_whitespace,
};
pub use folding::{
    FoldRange, FoldRegion, FoldState, MAX_FOLD_LINES, MAX_FOLD_REGIONS, MAX_FOLD_SOURCE_BYTES,
    compute_fold_regions,
};
pub use formatter::{FormatOptions, FormatResult, format_source};
pub use git::{
    GitBranch, GitChange, GitChangeKind, GitCommit, GitError, GitHunkOperation, GitMergeOutcome,
    GitMergeResult, GitRebaseContinueResult, GitRebaseOutcome, GitRebaseResult, GitRemote,
    GitRemoteOperation, GitRemoteResult, GitStashEntry, GitStatus, GitWorktree,
    GitWorktreeCreateResult, git_apply_hunk, git_branches, git_commit, git_commit_diff,
    git_create_branch, git_diff, git_diff_paths, git_hunk_patch, git_init, git_log,
    git_merge_abort, git_merge_branch, git_rebase_abort, git_rebase_branch, git_rebase_continue,
    git_remote_operation, git_remotes, git_stage, git_stash_drop, git_stash_list, git_stash_pop,
    git_stash_push, git_status, git_switch_branch, git_unstage, git_worktree_add,
    git_worktree_destination, git_worktrees, parse_git_branches, parse_git_log, parse_git_remotes,
    parse_git_stash_list,
};
pub use occurrences::{TextOccurrences, find_text_occurrences};
pub use output_diagnostics::parse_output_diagnostics;
pub use session::{
    EditorDocumentSession, EditorSplitSession, MAX_SESSION_COLLAPSED_DIRECTORIES,
    MAX_SESSION_EDITOR_VIEWS, MAX_SESSION_OPEN_FILES, MAX_SESSION_RECENT_FILES,
    MAX_STORED_WORKSPACES, WorkspaceSession, WorkspaceSessionStore, load_workspace_session,
    load_workspace_session_store, save_workspace_session, save_workspace_session_store,
    user_session_path, user_session_store_path,
};
pub use settings::{
    EditorSettings, MAX_AUTO_SAVE_DELAY_MS, MAX_EDITOR_FONT_SIZE, MAX_EDITOR_TAB_WIDTH,
    MIN_AUTO_SAVE_DELAY_MS, MIN_EDITOR_FONT_SIZE, MIN_EDITOR_TAB_WIDTH, load_editor_settings,
    save_editor_settings, user_editor_settings_path,
};
pub use terminal::{
    DEFAULT_TERMINAL_COLUMNS, DEFAULT_TERMINAL_ROWS, MAX_TERMINAL_SCROLLBACK, TerminalColor,
    TerminalCursor, TerminalError, TerminalEvent, TerminalLine, TerminalProcess, TerminalScreen,
    TerminalSnapshot, TerminalStyle, TerminalStyleSpan,
};
pub use terminal_text::{
    MAX_TERMINAL_HISTORY, MAX_TERMINAL_HISTORY_COMMAND_CHARS, TerminalCommandDraft,
    TerminalHistory, TerminalPoint, TerminalSelection, TerminalTextMatch, byte_offset_for_column,
    find_terminal_matches,
};
pub use watch::WorkspaceWatcher;
pub use workspace::{
    EntryKind, Language, ProjectKind, Workspace, WorkspaceEntry, WorkspaceError, WorkspaceSnapshot,
    is_editable_relative_path, is_visible_relative_path,
};

fn legacy_or_new_data_directory(
    new: std::path::PathBuf,
    old: std::path::PathBuf,
) -> std::path::PathBuf {
    if new.exists() {
        return new;
    }
    if old.exists() {
        if std::fs::rename(&old, &new).is_ok() {
            return new;
        }
        return old;
    }
    new
}

fn default_user_data_directory() -> Option<std::path::PathBuf> {
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        let base = std::path::PathBuf::from(home)
            .join("Library")
            .join("Application Support");
        return Some(legacy_or_new_data_directory(
            base.join("DevEco Code Desktop"),
            base.join("DevEco Rune"),
        ));
    }
    #[cfg(windows)]
    if let Some(directory) = std::env::var_os("APPDATA") {
        let base = std::path::PathBuf::from(directory);
        return Some(legacy_or_new_data_directory(
            base.join("DevEco Code Desktop"),
            base.join("DevEco Rune"),
        ));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".config"))
            });
        if let Some(base) = base {
            return Some(legacy_or_new_data_directory(
                base.join("deveco-code-desktop"),
                base.join("deveco-rune"),
            ));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::legacy_or_new_data_directory;
    use std::fs;

    fn test_root(label: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "deveco-core-data-dir-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn legacy_user_data_directory_is_migrated_to_the_new_brand() {
        let root = test_root("migrate");
        let old = root.join("DevEco Rune");
        let new = root.join("DevEco Code Desktop");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("session.json"), "{}").unwrap();

        let resolved = legacy_or_new_data_directory(new.clone(), old.clone());

        assert_eq!(resolved, new);
        assert!(new.join("session.json").is_file());
        assert!(!old.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn existing_new_user_data_directory_wins_over_legacy() {
        let root = test_root("existing");
        let old = root.join("DevEco Rune");
        let new = root.join("DevEco Code Desktop");
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&new).unwrap();
        fs::write(new.join("session.json"), "new").unwrap();

        let resolved = legacy_or_new_data_directory(new.clone(), old.clone());

        assert_eq!(resolved, new);
        assert_eq!(fs::read_to_string(new.join("session.json")).unwrap(), "new");
        assert!(old.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
