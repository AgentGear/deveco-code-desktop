use std::path::Path;

use deveco_core::Workspace;
use serde_json::Value;

const MAX_TASKS: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Task {
    pub label: String,
    pub command: String,
    pub source: &'static str,
}

pub(super) fn discover_tasks(workspace: &Workspace) -> Vec<Task> {
    let root = workspace.root();
    let is_file = |name: &str| root.join(name).is_file();
    let mut tasks = Vec::new();

    if is_file("package.json")
        && let Ok(text) = workspace.read_text(Path::new("package.json"))
        && let Ok(manifest) = serde_json::from_str::<Value>(&text)
        && let Some(scripts) = manifest.get("scripts").and_then(Value::as_object)
    {
        for (name, _) in scripts {
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            tasks.push(Task {
                label: name.to_owned(),
                command: format!("npm run {}", shell_quote(name)),
                source: "package.json",
            });
        }
    }

    if is_file("Cargo.toml") {
        tasks.push(Task {
            label: "检查 Rust 项目".to_owned(),
            command: "cargo check".to_owned(),
            source: "Cargo.toml",
        });
        tasks.push(Task {
            label: "运行 Rust 测试".to_owned(),
            command: "cargo test".to_owned(),
            source: "Cargo.toml",
        });
        tasks.push(Task {
            label: "构建 Rust 项目".to_owned(),
            command: "cargo build".to_owned(),
            source: "Cargo.toml",
        });
    }

    if is_file("Makefile") {
        tasks.push(Task {
            label: "运行 Makefile".to_owned(),
            command: "make".to_owned(),
            source: "Makefile",
        });
    }

    if is_file("CMakeLists.txt") {
        tasks.push(Task {
            label: "配置 CMake".to_owned(),
            command: "cmake -S . -B build".to_owned(),
            source: "CMakeLists.txt",
        });
        tasks.push(Task {
            label: "构建 CMake".to_owned(),
            command: "cmake --build build".to_owned(),
            source: "CMakeLists.txt",
        });
    }

    if is_file("main.py") {
        tasks.push(Task {
            label: "运行 main.py".to_owned(),
            command: "python3 main.py".to_owned(),
            source: "main.py",
        });
    }
    if is_file("pyproject.toml") && root.join("tests").exists() {
        tasks.push(Task {
            label: "运行 Python 测试".to_owned(),
            command: "python3 -m pytest".to_owned(),
            source: "pyproject.toml",
        });
    }

    let mut seen = Vec::new();
    tasks.retain(|task| {
        if seen.contains(&task.command) {
            false
        } else {
            seen.push(task.command.clone());
            true
        }
    });
    tasks.truncate(MAX_TASKS);
    tasks
}

fn shell_quote(value: &str) -> String {
    if !value.is_empty()
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || ":_./@-".contains(character))
    {
        return value.to_owned();
    }
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    static SEQUENCE: AtomicU64 = AtomicU64::new(0);

    fn workspace(name: &str, files: &[(&str, &str)]) -> (PathBuf, Workspace) {
        let root = std::env::temp_dir().join(format!(
            "deveco-rune-tasks-{}-{}-{name}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).expect("create temp workspace");
        for (relative, content) in files {
            let path = root.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("create parent directory");
            }
            fs::write(path, content).expect("write fixture file");
        }
        let workspace = Workspace::open(&root).expect("open workspace");
        (root, workspace)
    }

    #[test]
    fn discovers_package_scripts_with_safe_quoting() {
        let (root, workspace) = workspace(
            "npm",
            &[(
                "package.json",
                r#"{"scripts":{"build":"vite build","dev":"vite","lint:check":"biome ci"}}"#,
            )],
        );
        let tasks = discover_tasks(&workspace);
        let commands = tasks
            .iter()
            .map(|task| task.command.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            commands,
            vec!["npm run build", "npm run dev", "npm run lint:check"]
        );
        assert!(tasks.iter().all(|task| task.source == "package.json"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn quotes_script_names_that_need_a_shell_escape() {
        let (root, workspace) = workspace(
            "quote",
            &[("package.json", r#"{"scripts":{"check all":"echo ok"}}"#)],
        );
        let tasks = discover_tasks(&workspace);
        assert_eq!(tasks[0].command, "npm run 'check all'");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ignores_invalid_manifest_and_finds_other_sources() {
        let (root, workspace) = workspace(
            "mixed",
            &[
                ("package.json", "{not json"),
                ("Cargo.toml", "[package]\nname = \"demo\"\n"),
                ("Makefile", "all:\n\techo ok\n"),
                ("CMakeLists.txt", "cmake_minimum_required(VERSION 3.20)\n"),
                ("main.py", "print('ok')\n"),
            ],
        );
        let tasks = discover_tasks(&workspace);
        let commands = tasks
            .iter()
            .map(|task| task.command.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            commands,
            vec![
                "cargo check",
                "cargo test",
                "cargo build",
                "make",
                "cmake -S . -B build",
                "cmake --build build",
                "python3 main.py",
            ]
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn caps_task_list_and_deduplicates_commands() {
        let scripts = (0..12)
            .map(|index| format!(r#""s{index}":"echo {index}""#))
            .collect::<Vec<_>>()
            .join(",");
        let manifest = format!(r#"{{"scripts":{{{scripts}}}}}"#);
        let (root, workspace) = workspace("cap", &[("package.json", &manifest)]);
        assert_eq!(discover_tasks(&workspace).len(), MAX_TASKS);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn empty_workspace_has_no_tasks() {
        let (root, workspace) = workspace("empty", &[("README.md", "# Demo\n")]);
        assert!(discover_tasks(&workspace).is_empty());
        let _ = fs::remove_dir_all(root);
    }
}
