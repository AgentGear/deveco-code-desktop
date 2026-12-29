//! Skill discovery and loading.
//!
//! Scans the workspace, the user config directory, the server data directory
//! and the bundled runtime resources (upstream `resources/skills`).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub location: PathBuf,
    pub content: String,
}

impl Skill {
    pub fn directory(&self) -> &Path {
        self.location.parent().unwrap_or(Path::new("."))
    }
}

fn skill_roots(directory: &Path, data_dir: &Path, resources_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut roots = vec![
        directory.join(".deveco/skills"),
        directory.join(".agents/skills"),
        directory.join(".claude/skills"),
        directory.join(".deveco/skill"),
    ];
    if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
        let home = PathBuf::from(home);
        roots.push(home.join(".config/deveco/skills"));
        roots.push(home.join(".agents/skills"));
    }
    roots.push(data_dir.join("skills"));
    if let Some(resources) = resources_dir {
        roots.push(resources.join("skills"));
    }
    roots
}

pub fn collect(directory: &Path, data_dir: &Path, resources_dir: Option<&Path>) -> Vec<Skill> {
    let mut seen = HashSet::new();
    let mut skills = Vec::new();
    for root in skill_roots(directory, data_dir, resources_dir) {
        walk(&root, 0, &mut seen, &mut skills);
    }
    skills
}

pub fn find(
    directory: &Path,
    data_dir: &Path,
    resources_dir: Option<&Path>,
    name: &str,
) -> Option<Skill> {
    let name = name.trim();
    collect(directory, data_dir, resources_dir)
        .into_iter()
        .find(|skill| skill.name == name)
}

fn walk(dir: &Path, depth: usize, seen: &mut HashSet<String>, out: &mut Vec<Skill>) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| matches!(name, "node_modules" | ".git" | "target"))
            {
                continue;
            }
            walk(&path, depth + 1, seen, out);
        } else if path.file_name().and_then(|name| name.to_str()) == Some("SKILL.md")
            && let Ok(content) = fs::read_to_string(&path)
        {
            let (name, description) = parse_frontmatter(&content, &path);
            if name.is_empty() || !seen.insert(name.clone()) {
                continue;
            }
            out.push(Skill {
                name,
                description,
                location: path,
                content,
            });
        }
    }
}

pub fn parse_frontmatter(content: &str, path: &Path) -> (String, String) {
    let mut name = String::new();
    let mut description = String::new();
    let mut lines = content.lines();
    if lines.next().map(str::trim) == Some("---") {
        let pending: Vec<&str> = lines.collect();
        let mut index = 0usize;
        while index < pending.len() {
            let line = pending[index];
            index += 1;
            let line = line.trim();
            if line == "---" {
                break;
            }
            let Some((key, raw)) = line.split_once(':') else {
                continue;
            };
            let key = key.trim();
            let raw = raw.trim();
            let value = if matches!(raw, ">" | ">-" | "|" | "|-") {
                let folded = raw.starts_with('>');
                let mut parts: Vec<String> = Vec::new();
                while index < pending.len() {
                    let next = pending[index];
                    let next_trimmed = next.trim();
                    if next_trimmed == "---"
                        || (!next.starts_with(' ')
                            && !next.starts_with('\t')
                            && next_trimmed.contains(':'))
                    {
                        break;
                    }
                    parts.push(next_trimmed.to_owned());
                    index += 1;
                }
                if folded {
                    parts.join(" ")
                } else {
                    parts.join("\n")
                }
            } else {
                raw.trim_matches('"').trim_matches('\'').to_owned()
            };
            match key {
                "name" => name = value,
                "description" => description = value,
                _ => {}
            }
        }
    }
    if name.is_empty() {
        name = path
            .parent()
            .and_then(|parent| parent.file_name())
            .and_then(|name| name.to_str())
            .unwrap_or("skill")
            .to_owned();
    }
    (name, description)
}

fn companion_files(skill: &Skill) -> (Vec<String>, Vec<String>) {
    let dir = skill.directory();
    let mut notes = Vec::new();
    let mut files = Vec::new();
    if let Ok(manifest) = fs::read_to_string(dir.join("FILES.md")) {
        for line in manifest.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some(note) = trimmed.strip_prefix("@note ") {
                notes.push(note.to_owned());
            } else {
                let candidate = dir.join(trimmed);
                if candidate.exists() {
                    files.push(candidate.to_string_lossy().into_owned());
                }
            }
        }
        return (notes, files);
    }
    let mut collected = Vec::new();
    walk_files(dir, 0, &mut collected, 10);
    files.extend(collected);
    (notes, files)
}

fn walk_files(dir: &Path, depth: usize, out: &mut Vec<String>, limit: usize) {
    if depth > 3 || out.len() >= limit {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if out.len() >= limit {
            return;
        }
        let path = entry.path();
        if path.is_dir() {
            if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| matches!(name, "node_modules" | ".git" | "target" | "evals"))
            {
                continue;
            }
            walk_files(&path, depth + 1, out, limit);
        } else if path.file_name().and_then(|name| name.to_str()) != Some("SKILL.md") {
            out.push(path.to_string_lossy().into_owned());
        }
    }
}

/// Matches the upstream `<skill_content>` payload returned by the `skill` tool.
pub fn render_skill_content(skill: &Skill) -> String {
    let dir = skill.directory();
    let base = format!("file://{}", dir.to_string_lossy());
    let (notes, files) = companion_files(skill);
    let mut entries: Vec<String> = notes
        .into_iter()
        .map(|note| format!("<note>{note}</note>"))
        .collect();
    entries.extend(files.into_iter().map(|file| format!("<file>{file}</file>")));
    format!(
        "<skill_content name=\"{}\">\n# Skill: {}\n\nBase directory for this skill: {}\nRelative paths in this skill (e.g., scripts/, reference/) are relative to this base directory.\nNote: file list is sampled.\n\n<skill_files>\n{}\n</skill_files>\n\n{}\n</skill_content>",
        skill.name,
        skill.name,
        base,
        entries.join("\n"),
        skill.content.trim()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "deveco-skills-{label}-{}-{}",
            std::process::id(),
            crate::ids::now_ms()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn discovers_workspace_and_bundled_skills() {
        let dir = temp_dir("discover");
        let data = dir.join("data");
        let resources = dir.join("resources");
        fs::create_dir_all(dir.join(".deveco/skills/demo")).unwrap();
        fs::write(
            dir.join(".deveco/skills/demo/SKILL.md"),
            "---\nname: demo\ndescription: Demo skill\n---\n# Demo\n",
        )
        .unwrap();
        fs::create_dir_all(resources.join("skills/bundled")).unwrap();
        fs::write(
            resources.join("skills/bundled/SKILL.md"),
            "---\nname: bundled\ndescription: Bundled skill\n---\n# Bundled\n",
        )
        .unwrap();
        let skills = collect(&dir, &data, Some(&resources));
        let names: Vec<_> = skills.iter().map(|skill| skill.name.as_str()).collect();
        assert!(names.contains(&"demo"));
        assert!(names.contains(&"bundled"));
        let rendered = render_skill_content(&skills[0]);
        assert!(rendered.contains("<skill_content name=\""));
        assert!(rendered.contains("<skill_files>"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn bundles_upstream_harmony_skills() {
        let resources = crate::config::default_resources_dir().expect("resources dir");
        let dir = temp_dir("bundled-harmony");
        let skills = collect(&dir, &dir.join("data"), Some(&resources));
        let names: Vec<_> = skills.iter().map(|skill| skill.name.as_str()).collect();
        assert!(names.contains(&"hmos-design-to-arkts"));
        assert!(names.contains(&"customize-deveco"));
        assert!(names.contains(&"deveco-cli"));
        assert!(names.contains(&"hmos-arkui-develop-skill"));
        assert!(names.contains(&"hmos-dfx-analyzer"));
        assert!(names.contains(&"ui-verification-with-deeplink"));
        let design = skills
            .iter()
            .find(|skill| skill.name == "hmos-design-to-arkts")
            .unwrap();
        assert!(design.description.contains("ArkTS"));
        let cli = skills
            .iter()
            .find(|skill| skill.name == "deveco-cli")
            .unwrap();
        assert!(cli.description.contains("devecocli"));
        let dfx = skills
            .iter()
            .find(|skill| skill.name == "hmos-dfx-analyzer")
            .unwrap();
        assert!(dfx.description.contains("DFX"));
        let _ = fs::remove_dir_all(dir);
    }
}
