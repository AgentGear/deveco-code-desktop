use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::workspace::{is_editable_relative_path, is_visible_relative_path};

pub const MAX_SESSION_OPEN_FILES: usize = 32;
pub const MAX_SESSION_RECENT_FILES: usize = 12;
pub const MAX_SESSION_COLLAPSED_DIRECTORIES: usize = 256;
pub const MAX_SESSION_EDITOR_VIEWS: usize = MAX_SESSION_OPEN_FILES;
pub const MAX_STORED_WORKSPACES: usize = 24;
const SESSION_VERSION: u32 = 1;
const SESSION_STORE_VERSION: u32 = 1;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorSplitSession {
    pub primary_tabs: Vec<PathBuf>,
    pub secondary_tabs: Vec<PathBuf>,
    pub active_primary: Option<PathBuf>,
    pub active_secondary: Option<PathBuf>,
    pub secondary_focused: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorDocumentSession {
    pub path: PathBuf,
    pub anchor: usize,
    pub focus: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceSession {
    pub version: u32,
    pub workspace_root: PathBuf,
    pub open_files: Vec<PathBuf>,
    pub active_file: Option<PathBuf>,
    pub recent_files: Vec<PathBuf>,
    pub collapsed_directories: Vec<PathBuf>,
    pub editor_split: Option<EditorSplitSession>,
    pub editor_views: Vec<EditorDocumentSession>,
}

impl Default for WorkspaceSession {
    fn default() -> Self {
        Self {
            version: SESSION_VERSION,
            workspace_root: PathBuf::new(),
            open_files: Vec::new(),
            active_file: None,
            recent_files: Vec::new(),
            collapsed_directories: Vec::new(),
            editor_split: None,
            editor_views: Vec::new(),
        }
    }
}

impl WorkspaceSession {
    pub fn normalized(mut self) -> Self {
        self.version = SESSION_VERSION;
        normalize_relative_paths(&mut self.open_files, MAX_SESSION_OPEN_FILES, false);
        normalize_relative_paths(&mut self.recent_files, MAX_SESSION_RECENT_FILES, false);
        self.recent_files
            .retain(|path| !self.open_files.contains(path));
        normalize_relative_paths(
            &mut self.collapsed_directories,
            MAX_SESSION_COLLAPSED_DIRECTORIES,
            true,
        );
        normalize_editor_views(&mut self.editor_views, &self.open_files);
        if self
            .active_file
            .as_ref()
            .is_some_and(|active| !self.open_files.contains(active))
        {
            self.active_file = None;
        }
        if let Some(mut split) = self.editor_split.take() {
            normalize_relative_paths(&mut split.primary_tabs, MAX_SESSION_OPEN_FILES, false);
            normalize_relative_paths(&mut split.secondary_tabs, MAX_SESSION_OPEN_FILES, false);
            split
                .primary_tabs
                .retain(|path| self.open_files.contains(path));
            split
                .secondary_tabs
                .retain(|path| self.open_files.contains(path));
            split.active_primary = split
                .active_primary
                .take()
                .filter(|path| split.primary_tabs.contains(path))
                .or_else(|| split.primary_tabs.first().cloned());
            split.active_secondary = split
                .active_secondary
                .take()
                .filter(|path| split.secondary_tabs.contains(path))
                .or_else(|| split.secondary_tabs.first().cloned());
            if !split.primary_tabs.is_empty() || !split.secondary_tabs.is_empty() {
                if split.secondary_tabs.is_empty() {
                    split.secondary_focused = false;
                } else if split.primary_tabs.is_empty() {
                    split.secondary_focused = true;
                }
                if let Some(active) = if split.secondary_focused {
                    split.active_secondary.clone()
                } else {
                    split.active_primary.clone()
                } {
                    self.active_file = Some(active);
                }
                self.editor_split = Some(split);
            }
        }
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceSessionStore {
    pub version: u32,
    pub sessions: Vec<WorkspaceSession>,
}

impl Default for WorkspaceSessionStore {
    fn default() -> Self {
        Self {
            version: SESSION_STORE_VERSION,
            sessions: Vec::new(),
        }
    }
}

impl WorkspaceSessionStore {
    pub fn normalized(mut self) -> Self {
        self.version = SESSION_STORE_VERSION;
        let mut sessions = Vec::new();
        for session in self.sessions.drain(..) {
            let session = session.normalized();
            if session.workspace_root.as_os_str().is_empty()
                || sessions
                    .iter()
                    .any(|saved: &WorkspaceSession| saved.workspace_root == session.workspace_root)
            {
                continue;
            }
            sessions.push(session);
            if sessions.len() == MAX_STORED_WORKSPACES {
                break;
            }
        }
        self.sessions = sessions;
        self
    }

    pub fn find(&self, root: &Path) -> Option<&WorkspaceSession> {
        self.sessions
            .iter()
            .find(|session| session.workspace_root == root)
    }

    pub fn upsert(&mut self, session: WorkspaceSession) {
        let root = session.workspace_root.clone();
        self.sessions.retain(|saved| saved.workspace_root != root);
        self.sessions.insert(0, session);
        self.sessions.truncate(MAX_STORED_WORKSPACES);
        *self = std::mem::take(self).normalized();
    }
}

fn normalize_relative_paths(paths: &mut Vec<PathBuf>, limit: usize, allow_directory: bool) {
    paths.retain(|path| {
        path != Path::new("")
            && if allow_directory {
                is_visible_relative_path(path)
            } else {
                is_editable_relative_path(path)
            }
    });
    let mut unique = Vec::new();
    for path in paths.drain(..) {
        if !unique.contains(&path) {
            unique.push(path);
        }
        if unique.len() == limit {
            break;
        }
    }
    *paths = unique;
}

fn normalize_editor_views(views: &mut Vec<EditorDocumentSession>, open_files: &[PathBuf]) {
    let mut normalized: Vec<EditorDocumentSession> = Vec::new();
    for view in views.drain(..) {
        if !open_files.contains(&view.path)
            || normalized.iter().any(|saved| saved.path == view.path)
        {
            continue;
        }
        normalized.push(view);
        if normalized.len() == MAX_SESSION_EDITOR_VIEWS {
            break;
        }
    }
    *views = normalized;
}

pub fn user_session_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("DEVECO_RUNE_SESSION_PATH") {
        if path.is_empty() {
            return Err("DEVECO_RUNE_SESSION_PATH 不能为空".to_owned());
        }
        return Ok(PathBuf::from(path));
    }
    if let Some(directory) = crate::default_user_data_directory() {
        return Ok(directory.join("session.json"));
    }
    Err("无法确定用户会话目录，请设置 DEVECO_RUNE_SESSION_PATH".to_owned())
}

pub fn user_session_store_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("DEVECO_RUNE_SESSION_STORE_PATH") {
        if path.is_empty() {
            return Err("DEVECO_RUNE_SESSION_STORE_PATH 不能为空".to_owned());
        }
        return Ok(PathBuf::from(path));
    }
    Ok(user_session_path()?.with_file_name("workspace-sessions.json"))
}

pub fn load_workspace_session(path: &Path) -> Result<Option<WorkspaceSession>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(path)
        .map_err(|error| format!("无法读取工作区会话 {}: {error}", path.display()))?;
    let session = serde_json::from_str::<WorkspaceSession>(&text)
        .map_err(|error| format!("无法解析工作区会话 {}: {error}", path.display()))?;
    if session.version != SESSION_VERSION {
        return Ok(None);
    }
    if session.workspace_root.as_os_str().is_empty() {
        return Ok(None);
    }
    Ok(Some(session.normalized()))
}

pub fn load_workspace_session_store(path: &Path) -> Result<Option<WorkspaceSessionStore>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(path)
        .map_err(|error| format!("无法读取工作区会话集合 {}: {error}", path.display()))?;
    let store = serde_json::from_str::<WorkspaceSessionStore>(&text)
        .map_err(|error| format!("无法解析工作区会话集合 {}: {error}", path.display()))?;
    if store.version != SESSION_STORE_VERSION {
        return Ok(None);
    }
    Ok(Some(store.normalized()))
}

pub fn save_workspace_session_store(
    path: &Path,
    store: &WorkspaceSessionStore,
) -> Result<(), String> {
    write_atomic_json(
        path,
        &store.clone().normalized(),
        "工作区会话集合",
        "workspace-sessions",
    )
}

pub fn save_workspace_session(path: &Path, session: &WorkspaceSession) -> Result<(), String> {
    write_atomic_json(path, &session.clone().normalized(), "工作区会话", "session")
}

fn write_atomic_json<T: Serialize>(
    path: &Path,
    value: &T,
    label: &str,
    temporary_prefix: &str,
) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| format!("{label}路径无效: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("无法创建{label}目录 {}: {error}", parent.display()))?;
    let mut encoded = serde_json::to_string_pretty(value)
        .map_err(|error| format!("无法序列化{label}: {error}"))?;
    encoded.push('\n');
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".{temporary_prefix}-{}-{nonce}-{sequence}.tmp",
        std::process::id()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temporary)
        .map_err(|error| format!("无法创建临时{label}文件 {}: {error}", temporary.display()))?;
    if let Err(error) = file
        .write_all(encoded.as_bytes())
        .and_then(|()| file.sync_all())
    {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "无法写入临时{label}文件 {}: {error}",
            temporary.display()
        ));
    }
    drop(file);
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path)
            .map_err(|error| format!("无法替换{label} {}: {error}", path.display()))?;
    }
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("无法安装{label} {}: {error}", path.display())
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
            "deveco-session-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn normalizes_paths_limits_duplicates_and_missing_active_file() {
        let session = WorkspaceSession {
            workspace_root: PathBuf::from("/workspace"),
            open_files: vec![
                PathBuf::from("src/Index.ts"),
                PathBuf::from("src/Index.ts"),
                PathBuf::from("../outside.ts"),
                PathBuf::from(".hidden.ts"),
            ],
            active_file: Some(PathBuf::from("missing.ts")),
            recent_files: vec![
                PathBuf::from("src/Index.ts"),
                PathBuf::from("src/Other.ts"),
                PathBuf::from("src/Other.ts"),
            ],
            collapsed_directories: vec![
                PathBuf::from("src"),
                PathBuf::from("src"),
                PathBuf::from(".hidden"),
            ],
            ..WorkspaceSession::default()
        }
        .normalized();
        assert_eq!(session.open_files, [PathBuf::from("src/Index.ts")]);
        assert_eq!(session.recent_files, [PathBuf::from("src/Other.ts")]);
        assert_eq!(session.collapsed_directories, [PathBuf::from("src")]);
        assert_eq!(session.active_file, None);
    }

    #[test]
    fn session_round_trips_with_atomic_replacement() {
        let root = temporary_directory("round-trip");
        let path = root.join("nested/session.json");
        let session = WorkspaceSession {
            workspace_root: PathBuf::from("/tmp/demo"),
            open_files: vec![
                PathBuf::from("src/pages/Index.ts"),
                PathBuf::from("src/model/Todo.ts"),
            ],
            active_file: Some(PathBuf::from("src/model/Todo.ts")),
            recent_files: vec![PathBuf::from("README.md")],
            collapsed_directories: vec![PathBuf::from("src")],
            editor_split: Some(EditorSplitSession {
                primary_tabs: vec![
                    PathBuf::from("src/pages/Index.ts"),
                    PathBuf::from("src/model/Todo.ts"),
                ],
                secondary_tabs: vec![
                    PathBuf::from("src/model/Todo.ts"),
                    PathBuf::from("src/pages/Index.ts"),
                ],
                active_primary: Some(PathBuf::from("src/pages/Index.ts")),
                active_secondary: Some(PathBuf::from("src/model/Todo.ts")),
                secondary_focused: true,
            }),
            ..WorkspaceSession::default()
        };
        save_workspace_session(&path, &session).unwrap();
        assert_eq!(load_workspace_session(&path).unwrap(), Some(session));
        assert!(fs::read_dir(path.parent().unwrap()).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")
        }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_malformed_and_unknown_version_sessions() {
        let root = temporary_directory("invalid");
        let path = root.join("session.json");
        fs::write(&path, "{broken").unwrap();
        assert!(
            load_workspace_session(&path)
                .unwrap_err()
                .contains("session.json")
        );
        fs::write(
            &path,
            r#"{"version":99,"workspace_root":"/tmp/demo","open_files":[]}"#,
        )
        .unwrap();
        assert_eq!(load_workspace_session(&path).unwrap(), None);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn normalizes_editor_split_groups_active_files_and_focus() {
        let session = WorkspaceSession {
            workspace_root: PathBuf::from("/workspace"),
            open_files: vec![PathBuf::from("src/a.ts"), PathBuf::from("src/b.ts")],
            active_file: Some(PathBuf::from("src/b.ts")),
            editor_split: Some(EditorSplitSession {
                primary_tabs: vec![
                    PathBuf::from("src/a.ts"),
                    PathBuf::from("missing.ts"),
                    PathBuf::from("../outside.ts"),
                    PathBuf::from("src/a.ts"),
                ],
                secondary_tabs: vec![PathBuf::from("../outside.ts"), PathBuf::from("src/b.ts")],
                active_primary: Some(PathBuf::from("missing.ts")),
                active_secondary: Some(PathBuf::from("src/b.ts")),
                secondary_focused: false,
            }),
            ..WorkspaceSession::default()
        }
        .normalized();
        let split = session.editor_split.expect("split survives normalization");
        assert_eq!(split.primary_tabs, [PathBuf::from("src/a.ts")]);
        assert_eq!(split.secondary_tabs, [PathBuf::from("src/b.ts")]);
        assert_eq!(split.active_primary, Some(PathBuf::from("src/a.ts")));
        assert_eq!(split.active_secondary, Some(PathBuf::from("src/b.ts")));
        assert!(!split.secondary_focused);
        assert_eq!(session.active_file, Some(PathBuf::from("src/a.ts")));

        let promoted = WorkspaceSession {
            workspace_root: PathBuf::from("/workspace"),
            open_files: vec![PathBuf::from("src/a.ts")],
            editor_split: Some(EditorSplitSession {
                primary_tabs: Vec::new(),
                secondary_tabs: vec![PathBuf::from("src/a.ts")],
                active_secondary: Some(PathBuf::from("src/a.ts")),
                secondary_focused: false,
                ..EditorSplitSession::default()
            }),
            ..WorkspaceSession::default()
        }
        .normalized();
        let split = promoted.editor_split.expect("secondary split is promoted");
        assert!(split.secondary_focused);
        assert_eq!(promoted.active_file, Some(PathBuf::from("src/a.ts")));

        let empty = WorkspaceSession {
            workspace_root: PathBuf::from("/workspace"),
            open_files: vec![PathBuf::from("src/a.ts")],
            editor_split: Some(EditorSplitSession {
                primary_tabs: vec![PathBuf::from("missing.ts")],
                ..EditorSplitSession::default()
            }),
            ..WorkspaceSession::default()
        }
        .normalized();
        assert_eq!(empty.editor_split, None);
    }

    #[test]
    fn normalizes_editor_views_against_open_files_and_duplicate_paths() {
        let session = WorkspaceSession {
            workspace_root: PathBuf::from("/workspace"),
            open_files: vec![PathBuf::from("src/a.ts"), PathBuf::from("src/b.ts")],
            editor_views: vec![
                EditorDocumentSession {
                    path: PathBuf::from("src/b.ts"),
                    anchor: 8,
                    focus: 2,
                },
                EditorDocumentSession {
                    path: PathBuf::from("src/b.ts"),
                    anchor: 99,
                    focus: 99,
                },
                EditorDocumentSession {
                    path: PathBuf::from("src/missing.ts"),
                    anchor: 4,
                    focus: 4,
                },
                EditorDocumentSession {
                    path: PathBuf::from("../outside.ts"),
                    anchor: 1,
                    focus: 1,
                },
            ],
            ..WorkspaceSession::default()
        }
        .normalized();
        assert_eq!(
            session.editor_views,
            vec![EditorDocumentSession {
                path: PathBuf::from("src/b.ts"),
                anchor: 8,
                focus: 2,
            }]
        );
    }

    #[test]
    fn workspace_session_store_keeps_recent_unique_workspaces() {
        let session = |root: &str, open: &str| WorkspaceSession {
            workspace_root: PathBuf::from(root),
            open_files: vec![PathBuf::from(open)],
            ..WorkspaceSession::default()
        };
        let mut store = WorkspaceSessionStore::default();
        store.upsert(session("/workspace/a", "a.ts"));
        store.upsert(session("/workspace/b", "b.ts"));
        store.upsert(session("/workspace/a", "updated.ts"));
        assert_eq!(
            store.sessions[0].workspace_root,
            PathBuf::from("/workspace/a")
        );
        assert_eq!(store.sessions[0].open_files, [PathBuf::from("updated.ts")]);
        assert_eq!(
            store.sessions[1].workspace_root,
            PathBuf::from("/workspace/b")
        );
        assert!(store.find(Path::new("/workspace/a")).is_some());
        assert!(store.find(Path::new("/workspace/missing")).is_none());

        for index in 0..(MAX_STORED_WORKSPACES + 4) {
            store.upsert(session(&format!("/workspace/{index}"), "file.ts"));
        }
        assert_eq!(store.sessions.len(), MAX_STORED_WORKSPACES);
        assert_eq!(
            store.sessions[0].workspace_root,
            PathBuf::from(format!("/workspace/{}", MAX_STORED_WORKSPACES + 3))
        );
    }

    #[test]
    fn session_store_round_trips_atomically_and_rejects_unknown_versions() {
        let root = temporary_directory("store");
        let path = root.join("nested/workspace-sessions.json");
        let mut store = WorkspaceSessionStore::default();
        store.upsert(WorkspaceSession {
            workspace_root: PathBuf::from("/workspace/a"),
            open_files: vec![PathBuf::from("src/a.ts")],
            editor_views: vec![EditorDocumentSession {
                path: PathBuf::from("src/a.ts"),
                anchor: 3,
                focus: 7,
            }],
            ..WorkspaceSession::default()
        });
        save_workspace_session_store(&path, &store).unwrap();
        assert_eq!(load_workspace_session_store(&path).unwrap(), Some(store));
        assert!(fs::read_dir(path.parent().unwrap()).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")
        }));
        fs::write(&path, r#"{"version":99,"sessions":[]}"#).unwrap();
        assert_eq!(load_workspace_session_store(&path).unwrap(), None);
        fs::remove_dir_all(root).unwrap();
    }
}
