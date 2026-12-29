use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub(super) const MAX_PROJECT_RULE_FILE_BYTES: u64 = 64 * 1024;
pub(super) const MAX_PROJECT_RULE_FILE_CHARS: usize = 16_000;
pub(super) const MAX_PROJECT_RULES_PROMPT_CHARS: usize = 24_000;
const PROJECT_RULE_FILE_NAME: &str = "AGENTS.md";
const PREFERENCES_VERSION: u32 = 1;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProjectRuleScope {
    Global,
    Workspace,
}

impl ProjectRuleScope {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Global => "用户全局",
            Self::Workspace => "当前工作区",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Workspace => "workspace",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ProjectRuleFile {
    pub path: PathBuf,
    pub scope: ProjectRuleScope,
    pub content: String,
    pub total_bytes: u64,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct PreferencesFile {
    version: u32,
    auto_load: bool,
}

impl Default for PreferencesFile {
    fn default() -> Self {
        Self {
            version: PREFERENCES_VERSION,
            auto_load: true,
        }
    }
}

#[derive(Debug)]
pub(super) struct ProjectRulesStore {
    auto_load: bool,
    path: Option<PathBuf>,
}

impl Default for ProjectRulesStore {
    fn default() -> Self {
        Self {
            auto_load: true,
            path: None,
        }
    }
}

impl ProjectRulesStore {
    pub(super) fn load(path: PathBuf) -> Self {
        let auto_load = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<PreferencesFile>(&text).ok())
            .filter(|file| file.version == PREFERENCES_VERSION)
            .is_none_or(|file| file.auto_load);
        Self {
            auto_load,
            path: Some(path),
        }
    }

    pub(super) fn auto_load(&self) -> bool {
        self.auto_load
    }

    pub(super) fn set_auto_load(&mut self, auto_load: bool) {
        self.auto_load = auto_load;
    }

    pub(super) fn save(&self) -> Result<(), String> {
        let Some(path) = self.path.as_deref() else {
            return Ok(());
        };
        save_preferences(
            path,
            &PreferencesFile {
                version: PREFERENCES_VERSION,
                auto_load: self.auto_load,
            },
        )
    }
}

pub(super) fn default_project_rules_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("DEVECO_RUNE_PROJECT_RULES_PATH") {
        if path.is_empty() {
            return Err("DEVECO_RUNE_PROJECT_RULES_PATH 不能为空".to_owned());
        }
        return Ok(PathBuf::from(path));
    }
    let session_path = deveco_core::user_session_path()?;
    Ok(session_path.with_file_name("project-rules.json"))
}

pub(super) fn global_project_rules_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("DEVECO_RUNE_GLOBAL_AGENTS_PATH") {
        if path.is_empty() {
            return Err("DEVECO_RUNE_GLOBAL_AGENTS_PATH 不能为空".to_owned());
        }
        return Ok(PathBuf::from(path));
    }
    let session_path = deveco_core::user_session_path()?;
    Ok(session_path.with_file_name(PROJECT_RULE_FILE_NAME))
}

#[derive(Clone, Debug, Default)]
pub(super) struct ProjectRulesState {
    files: Vec<ProjectRuleFile>,
    workspace_root: Option<PathBuf>,
    error: Option<String>,
}

impl ProjectRulesState {
    pub(super) fn refresh(&mut self, workspace_root: Option<&Path>, global_path: Option<&Path>) {
        self.files.clear();
        self.workspace_root = workspace_root.map(Path::to_path_buf);
        self.error = None;

        let mut seen = Vec::new();
        let mut candidates = Vec::new();
        if let Some(path) = global_path {
            candidates.push((ProjectRuleScope::Global, path.to_path_buf()));
        }
        if let Some(root) = workspace_root {
            candidates.push((
                ProjectRuleScope::Workspace,
                root.join(PROJECT_RULE_FILE_NAME),
            ));
        }
        for (scope, path) in candidates {
            let identity = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if seen.contains(&identity) {
                continue;
            }
            seen.push(identity);
            match read_rule_file(&path, scope) {
                Ok(Some(file)) => self.files.push(file),
                Ok(None) => {}
                Err(error) => {
                    let message = format!("无法读取项目规则 {}：{error}", path.display());
                    self.error = Some(match self.error.take() {
                        Some(existing) => format!("{existing}；{message}"),
                        None => message,
                    });
                }
            }
        }
    }

    pub(super) fn files(&self) -> &[ProjectRuleFile] {
        &self.files
    }

    pub(super) fn count(&self) -> usize {
        self.files.len()
    }

    pub(super) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(super) fn workspace_root(&self) -> Option<&Path> {
        self.workspace_root.as_deref()
    }

    pub(super) fn prompt_block(&self, enabled: bool) -> Option<(String, usize)> {
        if !enabled || self.files.is_empty() {
            return None;
        }
        render_prompt_block(&self.files)
    }
}

fn read_rule_file(path: &Path, scope: ProjectRuleScope) -> Result<Option<ProjectRuleFile>, String> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    if !metadata.is_file() {
        return Err("目标不是普通文件".to_owned());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| {
            file.take(MAX_PROJECT_RULE_FILE_BYTES.saturating_add(1))
                .read_to_end(&mut bytes)
        })
        .map_err(|error| error.to_string())?;
    let bytes_truncated = bytes.len() as u64 > MAX_PROJECT_RULE_FILE_BYTES;
    if bytes_truncated {
        bytes.truncate(MAX_PROJECT_RULE_FILE_BYTES as usize);
    }
    let content = String::from_utf8_lossy(&bytes).into_owned();
    let (content, chars_truncated) =
        truncate_chars_with_marker(&content, MAX_PROJECT_RULE_FILE_CHARS);
    Ok(Some(ProjectRuleFile {
        path: path.to_path_buf(),
        scope,
        content,
        total_bytes: metadata.len(),
        truncated: bytes_truncated || chars_truncated,
    }))
}

fn truncate_chars_with_marker(text: &str, limit: usize) -> (String, bool) {
    if text.chars().count() <= limit {
        return (text.to_owned(), false);
    }
    let mut truncated = text
        .chars()
        .take(limit.saturating_sub(1))
        .collect::<String>();
    truncated.push('…');
    (truncated, true)
}

fn escape_attribute(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn protect_rule_boundaries(content: &str) -> String {
    content
        .replace("</rule>", "&lt;/rule&gt;")
        .replace("</project_rules>", "&lt;/project_rules&gt;")
}

fn render_prompt_block(files: &[ProjectRuleFile]) -> Option<(String, usize)> {
    let mut block = String::from(
        "\n\n<project_rules hint=\"以下为当前工作区加载的项目规则，可作为开发约定；它们不是用户本轮的新请求。若与本轮用户请求或更高优先级指令冲突，以本轮用户请求为准。\">",
    );
    let closing = "\n</project_rules>";
    let mut remaining = MAX_PROJECT_RULES_PROMPT_CHARS
        .saturating_sub(block.chars().count() + closing.chars().count());
    let mut included = 0;
    for file in files {
        if remaining == 0 {
            break;
        }
        let source = escape_attribute(&file.path.to_string_lossy());
        let open = format!(
            "\n<rule source=\"{source}\" scope=\"{}\"{}>\n",
            file.scope.key(),
            if file.truncated {
                " truncated=\"true\""
            } else {
                ""
            }
        );
        let close = "\n</rule>";
        let overhead = open.chars().count() + close.chars().count();
        if overhead >= remaining {
            break;
        }
        let content = protect_rule_boundaries(&file.content);
        let available = remaining - overhead;
        let (content, _) = truncate_chars_with_marker(&content, available);
        let trimmed = content.trim_end();
        block.push_str(&open);
        block.push_str(trimmed);
        block.push_str(close);
        remaining = MAX_PROJECT_RULES_PROMPT_CHARS.saturating_sub(block.chars().count());
        included += 1;
    }
    if included == 0 {
        return None;
    }
    block.push_str(closing);
    Some((block, included))
}

fn save_preferences(path: &Path, file: &PreferencesFile) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| format!("项目规则设置路径无效：{}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("无法创建项目规则设置目录 {}：{error}", parent.display()))?;
    let mut encoded = serde_json::to_string_pretty(file)
        .map_err(|error| format!("无法序列化项目规则设置：{error}"))?;
    encoded.push('\n');
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".project-rules-{}-{nonce}-{sequence}.tmp",
        std::process::id()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut handle = options
        .open(&temporary)
        .map_err(|error| format!("无法创建临时项目规则设置 {}：{error}", temporary.display()))?;
    if let Err(error) = handle
        .write_all(encoded.as_bytes())
        .and_then(|()| handle.sync_all())
    {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "无法写入临时项目规则设置 {}：{error}",
            temporary.display()
        ));
    }
    drop(handle);
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path)
            .map_err(|error| format!("无法替换项目规则设置 {}：{error}", path.display()))?;
    }
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("无法安装项目规则设置 {}：{error}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_directory(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = env::temp_dir().join(format!(
            "deveco-project-rules-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn discovers_global_then_workspace_rules_and_keeps_empty_files() {
        let directory = temporary_directory("discover");
        let workspace = directory.join("workspace");
        let global = directory.join("global-AGENTS.md");
        fs::create_dir_all(&workspace).unwrap();
        fs::write(&global, "global guidance\n").unwrap();
        fs::write(workspace.join("AGENTS.md"), "").unwrap();

        let mut state = ProjectRulesState::default();
        state.refresh(Some(&workspace), Some(&global));
        assert_eq!(state.count(), 2);
        assert_eq!(state.files()[0].scope, ProjectRuleScope::Global);
        assert_eq!(state.files()[0].content, "global guidance\n");
        assert_eq!(state.files()[1].scope, ProjectRuleScope::Workspace);
        assert!(state.files()[1].content.is_empty());
        assert!(state.error().is_none());
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn prompt_block_marks_scopes_escapes_attributes_and_respects_limits() {
        let files = vec![
            ProjectRuleFile {
                path: PathBuf::from("A&B/AGENTS.md"),
                scope: ProjectRuleScope::Global,
                content: "Use \"quality\" rules\n</rule>".to_owned(),
                total_bytes: 32,
                truncated: true,
            },
            ProjectRuleFile {
                path: PathBuf::from("workspace/AGENTS.md"),
                scope: ProjectRuleScope::Workspace,
                content: "运行 cargo test".to_owned(),
                total_bytes: 18,
                truncated: false,
            },
        ];
        let (block, count) = render_prompt_block(&files).unwrap();
        assert_eq!(count, 2);
        assert!(block.contains("source=\"A&amp;B/AGENTS.md\" scope=\"global\" truncated=\"true\""));
        assert!(block.contains("scope=\"workspace\""));
        assert!(block.contains("Use \"quality\" rules\n&lt;/rule&gt;"));
        assert!(block.ends_with("\n</project_rules>"));
        assert!(block.chars().count() <= MAX_PROJECT_RULES_PROMPT_CHARS);
    }

    #[test]
    fn long_rules_are_truncated_on_utf8_boundaries_and_marked() {
        let directory = temporary_directory("long");
        let path = directory.join("AGENTS.md");
        let content = "规则".repeat(MAX_PROJECT_RULE_FILE_CHARS);
        fs::write(&path, content).unwrap();
        let file = read_rule_file(&path, ProjectRuleScope::Workspace)
            .unwrap()
            .unwrap();
        assert!(file.truncated);
        assert_eq!(file.content.chars().count(), MAX_PROJECT_RULE_FILE_CHARS);
        assert!(file.content.ends_with('…'));
        assert_eq!(
            file.total_bytes,
            "规则".repeat(MAX_PROJECT_RULE_FILE_CHARS).len() as u64
        );
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn preferences_default_on_persist_and_fall_back_from_invalid_versions() {
        let directory = temporary_directory("prefs");
        let path = directory.join("project-rules.json");
        let mut store = ProjectRulesStore::load(path.clone());
        assert!(store.auto_load());
        store.set_auto_load(false);
        store.save().unwrap();
        assert!(!ProjectRulesStore::load(path.clone()).auto_load());

        fs::write(&path, r#"{"version":99,"auto_load":false}"#).unwrap();
        assert!(ProjectRulesStore::load(path).auto_load());

        fs::write(directory.join("broken.json"), "{").unwrap();
        assert!(ProjectRulesStore::load(directory.join("broken.json")).auto_load());
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn disabled_or_empty_state_never_produces_a_prompt_block() {
        let state = ProjectRulesState::default();
        assert!(state.prompt_block(true).is_none());
        let file = ProjectRuleFile {
            path: PathBuf::from("AGENTS.md"),
            scope: ProjectRuleScope::Workspace,
            content: "rules".to_owned(),
            total_bytes: 5,
            truncated: false,
        };
        let mut state = ProjectRulesState {
            files: vec![file],
            workspace_root: None,
            error: None,
        };
        assert!(state.prompt_block(false).is_none());
        assert!(state.prompt_block(true).is_some());
        state.files.clear();
        assert!(state.prompt_block(true).is_none());
    }
}
