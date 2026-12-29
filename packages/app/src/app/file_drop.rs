use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use rune::{Color, El, col, icon, row, text};
use rune_theme_opencode::icons as ic;

use super::{App, blue_soft, mono, text_hi, text_low, text_mid, theme, ui};

const MAX_DROPPED_PATHS: usize = 32;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum DropPlan {
    OpenFiles {
        files: Vec<PathBuf>,
    },
    OpenFolder {
        directory: PathBuf,
    },
    SwitchProject {
        directory: PathBuf,
        files: Vec<PathBuf>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum DropOutcome {
    Planned(DropPlan),
    Rejected(String),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct AiDropPlan {
    pub(super) files: Vec<PathBuf>,
    pub(super) skipped: usize,
}

pub(super) fn plan_ai_context_drop(paths: &[PathBuf], workspace_root: &Path) -> AiDropPlan {
    let Ok(canonical_root) = fs::canonicalize(workspace_root) else {
        return AiDropPlan {
            files: Vec::new(),
            skipped: paths.len(),
        };
    };
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    let mut skipped = 0usize;
    for path in paths {
        let Ok(resolved) = fs::canonicalize(path) else {
            skipped += 1;
            continue;
        };
        let Ok(relative) = resolved.strip_prefix(&canonical_root) else {
            skipped += 1;
            continue;
        };
        if relative.as_os_str().is_empty() || !resolved.is_file() {
            skipped += 1;
            continue;
        }
        let relative = relative.to_path_buf();
        if seen.insert(relative.clone()) {
            files.push(relative);
        } else {
            skipped += 1;
        }
    }
    AiDropPlan { files, skipped }
}

pub(super) fn plan_drop(
    paths: &[PathBuf],
    workspace_root: Option<&Path>,
    has_dirty_documents: bool,
) -> DropOutcome {
    let mut canonical = Vec::new();
    let mut seen = HashSet::new();
    for path in paths {
        let resolved = match fs::canonicalize(path) {
            Ok(resolved) => resolved,
            Err(error) => {
                return DropOutcome::Rejected(format!(
                    "无法读取拖入的路径 {}：{error}",
                    path.display()
                ));
            }
        };
        if seen.insert(resolved.clone()) {
            canonical.push(resolved);
        }
    }
    if canonical.is_empty() {
        return DropOutcome::Rejected("没有可打开的文件或文件夹".to_owned());
    }
    if canonical.len() > MAX_DROPPED_PATHS {
        return DropOutcome::Rejected(format!("一次最多拖入 {MAX_DROPPED_PATHS} 项，请分批打开"));
    }

    let has_directory = canonical.iter().any(|path| path.is_dir());
    let has_file = canonical.iter().any(|path| path.is_file());
    if !has_directory && !has_file {
        return DropOutcome::Rejected("仅支持打开普通文件和项目文件夹".to_owned());
    }
    if has_directory {
        if canonical.len() != 1 || has_file {
            return DropOutcome::Rejected(
                "一次只能拖入一个项目文件夹，且不能与文件混合".to_owned(),
            );
        }
        let directory = canonical.remove(0);
        let current_root = workspace_root.and_then(|root| fs::canonicalize(root).ok());
        if current_root.as_deref() == Some(directory.as_path()) {
            return DropOutcome::Rejected("该文件夹已经是当前工作区".to_owned());
        }
        if has_dirty_documents {
            return DropOutcome::Rejected(
                "当前有未保存文件，请先保存或关闭后再切换工作区".to_owned(),
            );
        }
        return DropOutcome::Planned(DropPlan::OpenFolder { directory });
    }

    let current_root = workspace_root.and_then(|root| fs::canonicalize(root).ok());
    let mut inside = Vec::new();
    let mut outside = Vec::new();
    for file in canonical {
        if let Some(relative) = current_root
            .as_deref()
            .and_then(|root| file.strip_prefix(root).ok())
        {
            inside.push(relative.to_path_buf());
        } else {
            outside.push(file);
        }
    }
    if outside.is_empty() {
        return DropOutcome::Planned(DropPlan::OpenFiles { files: inside });
    }
    if !inside.is_empty() {
        return DropOutcome::Rejected(
            "不能同时打开当前项目内外的文件；请分别拖入或直接拖入项目文件夹".to_owned(),
        );
    }
    if has_dirty_documents {
        return DropOutcome::Rejected(
            "当前有未保存文件，请先保存或关闭后再打开其他目录中的文件".to_owned(),
        );
    }
    let Some(directory) = outside
        .first()
        .and_then(|file| file.parent())
        .map(Path::to_path_buf)
    else {
        return DropOutcome::Rejected("无法确定外部文件所在目录".to_owned());
    };
    if outside
        .iter()
        .any(|file| file.parent() != Some(directory.as_path()))
    {
        return DropOutcome::Rejected(
            "外部文件必须来自同一个目录；也可以直接拖入项目文件夹".to_owned(),
        );
    }
    let files = outside
        .iter()
        .filter_map(|file| file.file_name().map(PathBuf::from))
        .collect();
    DropOutcome::Planned(DropPlan::SwitchProject { directory, files })
}

pub(super) fn overlay(s: &App, window_width: f32) -> El {
    let count = s.file_drop_paths.len();
    let summary = match count {
        0 => "没有可打开的内容".to_owned(),
        1 => s
            .file_drop_paths
            .first()
            .and_then(|path| path.file_name())
            .map_or_else(
                || "1 项".to_owned(),
                |name| name.to_string_lossy().into_owned(),
            ),
        2 => s
            .file_drop_paths
            .iter()
            .filter_map(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("、"),
        _ => {
            let leading = s
                .file_drop_paths
                .iter()
                .take(2)
                .filter_map(|path| path.file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("、");
            format!("{leading} 等 {count} 项")
        }
    };
    let detail = if s.workspace.is_none() {
        "松开以打开项目文件夹或文件"
    } else if s.has_dirty_documents() {
        "当前项目内的文件可直接打开；切换项目前需先保存或关闭未保存文件"
    } else {
        "项目内文件直接打开；项目外文件或文件夹将切换工作区"
    };

    col()
        .key("file-drop-overlay")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .fill(Color::BLACK.alpha(0.56))
        .role("status")
        .label(format!("松开以打开 {summary}"))
        .child(
            col()
                .key("file-drop-prompt")
                .w((window_width - 48.0).clamp(280.0, 460.0))
                .gap(8.0)
                .px(22.0)
                .py(18.0)
                .fill(theme::raised())
                .border(2.0, blue_soft())
                .child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .center_y()
                        .child(icon(&ic::FOLDER, 20.0).color(blue_soft()))
                        .child(
                            text("打开拖入的内容")
                                .font(ui(15.0, 620.0))
                                .color(text_hi()),
                        ),
                )
                .child(text(summary).font(mono(11.0)).color(text_mid()).truncate())
                .child(text(detail).font(ui(10.2, 440.0)).color(text_low()).wrap()),
        )
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    static SEQUENCE: AtomicU64 = AtomicU64::new(0);

    fn fixture(name: &str, files: &[&str]) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "deveco-rune-file-drop-{}-{}-{name}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).expect("create fixture");
        for file in files {
            let path = root.join(file);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("create parent");
            }
            fs::write(path, file).expect("write fixture");
        }
        root
    }

    #[test]
    fn opens_project_files_without_switching_workspaces() {
        let root = fixture("inside", &["src/main.ts", "README.md"]);
        let main = fs::canonicalize(root.join("src/main.ts")).unwrap();
        let readme = fs::canonicalize(root.join("README.md")).unwrap();
        assert_eq!(
            plan_drop(&[main, readme.clone(), readme], Some(&root), true),
            DropOutcome::Planned(DropPlan::OpenFiles {
                files: vec![PathBuf::from("src/main.ts"), PathBuf::from("README.md")],
            })
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn opens_a_directory_only_when_buffers_are_clean() {
        let root = fixture("current", &["one.ts"]);
        let other = fs::canonicalize(fixture("other", &["two.ts"])).unwrap();
        assert_eq!(
            plan_drop(std::slice::from_ref(&other), Some(&root), false),
            DropOutcome::Planned(DropPlan::OpenFolder {
                directory: other.clone()
            })
        );
        assert!(matches!(
            plan_drop(std::slice::from_ref(&other), Some(&root), true),
            DropOutcome::Rejected(message) if message.contains("未保存")
        ));
        assert!(matches!(
            plan_drop(std::slice::from_ref(&root), Some(&root), false),
            DropOutcome::Rejected(message) if message.contains("已经是当前工作区")
        ));
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(other);
    }

    #[test]
    fn external_files_share_one_new_workspace() {
        let root = fixture("workspace", &["local.ts"]);
        let external = fs::canonicalize(fixture("external", &["first.ts", "second.md"])).unwrap();
        let first = external.join("first.ts");
        let second = external.join("second.md");
        assert_eq!(
            plan_drop(&[first, second], Some(&root), false),
            DropOutcome::Planned(DropPlan::SwitchProject {
                directory: external.clone(),
                files: vec![PathBuf::from("first.ts"), PathBuf::from("second.md")],
            })
        );
        assert!(matches!(
            plan_drop(
                &[external.join("first.ts"), root.join("local.ts")],
                Some(&root),
                false
            ),
            DropOutcome::Rejected(message) if message.contains("不能同时")
        ));
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(external);
    }

    #[test]
    fn rejects_mixed_and_split_external_drops() {
        let first = fixture("first", &["one.ts"]);
        let second = fixture("second", &["two.ts"]);
        let file = first.join("one.ts");
        assert!(matches!(
            plan_drop(&[first.clone(), file.clone()], None, false),
            DropOutcome::Rejected(message) if message.contains("混合")
        ));
        assert!(matches!(
            plan_drop(&[file, second.join("two.ts")], None, false),
            DropOutcome::Rejected(message) if message.contains("同一个目录")
        ));
        let _ = fs::remove_dir_all(first);
        let _ = fs::remove_dir_all(second);
    }

    #[test]
    fn ai_context_drop_keeps_workspace_files_and_skips_the_rest() {
        let root = fixture("ai-context", &["src/app.ts", "README.md"]);
        let outside = fixture("ai-context-outside", &["notes.txt"]);
        let app = fs::canonicalize(root.join("src/app.ts")).unwrap();
        let readme = fs::canonicalize(root.join("README.md")).unwrap();
        let external = fs::canonicalize(outside.join("notes.txt")).unwrap();
        let directory = fs::canonicalize(root.join("src")).unwrap();
        let plan = plan_ai_context_drop(
            &[
                app.clone(),
                readme,
                app,
                directory,
                external,
                root.join("missing.ts"),
            ],
            &root,
        );
        assert_eq!(
            plan.files,
            vec![PathBuf::from("src/app.ts"), PathBuf::from("README.md")]
        );
        assert_eq!(plan.skipped, 4);
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(outside);
    }

    #[test]
    fn ai_context_drop_rejects_paths_when_workspace_root_is_missing() {
        let missing = std::env::temp_dir().join("deveco-rune-ai-drop-missing-root");
        let plan = plan_ai_context_drop(&[PathBuf::from("a.ts"), PathBuf::from("b.ts")], &missing);
        assert!(plan.files.is_empty());
        assert_eq!(plan.skipped, 2);
    }
}
