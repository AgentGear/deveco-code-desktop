use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use deveco_core::{MAX_TERMINAL_HISTORY_COMMAND_CHARS, TerminalHistory};
use serde::{Deserialize, Serialize};

const TERMINAL_HISTORY_VERSION: u32 = 1;
const MAX_HISTORY_WORKSPACES: usize = 24;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceTerminalHistory {
    pub root: String,
    pub history: TerminalHistory,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalHistoryStore {
    pub version: u32,
    pub workspaces: Vec<WorkspaceTerminalHistory>,
}

impl Default for TerminalHistoryStore {
    fn default() -> Self {
        Self {
            version: TERMINAL_HISTORY_VERSION,
            workspaces: Vec::new(),
        }
    }
}

impl TerminalHistoryStore {
    pub fn normalized(mut self) -> Self {
        self.version = TERMINAL_HISTORY_VERSION;
        let mut normalized = Vec::new();
        for workspace in self.workspaces.drain(..) {
            let mut workspace = WorkspaceTerminalHistory {
                root: workspace.root,
                history: workspace.history.normalized(),
            };
            if workspace.history.commands.is_empty() {
                continue;
            }
            if let Some(index) = normalized
                .iter()
                .position(|entry: &WorkspaceTerminalHistory| entry.root == workspace.root)
            {
                let previous = normalized.remove(index);
                let mut history = previous.history;
                for command in workspace.history.commands {
                    history.record(&command);
                }
                workspace.history = history;
            }
            normalized.push(workspace);
        }
        if normalized.len() > MAX_HISTORY_WORKSPACES {
            normalized.drain(..normalized.len() - MAX_HISTORY_WORKSPACES);
        }
        self.workspaces = normalized;
        self
    }

    pub fn record(&mut self, workspace_root: &str, command: &str) -> bool {
        let Some(command) = terminal_command(command) else {
            return false;
        };
        let mut workspace = self
            .workspaces
            .iter()
            .position(|entry| entry.root == workspace_root)
            .map(|index| self.workspaces.remove(index))
            .unwrap_or_else(|| WorkspaceTerminalHistory {
                root: workspace_root.to_owned(),
                history: TerminalHistory::default(),
            });
        let recorded = workspace.history.record(&command);
        self.workspaces.push(workspace);
        if self.workspaces.len() > MAX_HISTORY_WORKSPACES {
            self.workspaces
                .drain(..self.workspaces.len() - MAX_HISTORY_WORKSPACES);
        }
        recorded
    }

    pub fn filtered(&self, workspace_root: &str, query: &str, limit: usize) -> Vec<String> {
        self.workspaces
            .iter()
            .find(|entry| entry.root == workspace_root)
            .map_or_else(Vec::new, |entry| entry.history.filtered(query, limit))
    }
}

fn terminal_command(command: &str) -> Option<String> {
    let command = command.trim();
    if command.is_empty()
        || command
            .chars()
            .any(|character| matches!(character, '\n' | '\r' | '\0'))
    {
        return None;
    }
    Some(
        command
            .chars()
            .take(MAX_TERMINAL_HISTORY_COMMAND_CHARS)
            .collect(),
    )
}

pub fn default_terminal_history_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("DEVECO_RUNE_TERMINAL_HISTORY_PATH") {
        if path.is_empty() {
            return Err("DEVECO_RUNE_TERMINAL_HISTORY_PATH 不能为空".to_owned());
        }
        return Ok(PathBuf::from(path));
    }
    Ok(deveco_core::user_session_path()?.with_file_name("terminal-history.json"))
}

pub fn load_terminal_history(path: &Path) -> Result<Option<TerminalHistoryStore>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(path)
        .map_err(|error| format!("无法读取终端历史 {}: {error}", path.display()))?;
    let store = serde_json::from_str::<TerminalHistoryStore>(&text)
        .map_err(|error| format!("无法解析终端历史 {}: {error}", path.display()))?;
    if store.version != TERMINAL_HISTORY_VERSION {
        return Ok(None);
    }
    Ok(Some(store.normalized()))
}

pub fn save_terminal_history(path: &Path, store: &TerminalHistoryStore) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| format!("终端历史路径无效: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("无法创建终端历史目录 {}: {error}", parent.display()))?;
    let mut encoded = serde_json::to_string_pretty(&store.clone().normalized())
        .map_err(|error| format!("无法序列化终端历史: {error}"))?;
    encoded.push('\n');
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".terminal-history-{}-{nonce}-{sequence}.tmp",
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
        .map_err(|error| format!("无法创建临时终端历史文件 {}: {error}", temporary.display()))?;
    if let Err(error) = file
        .write_all(encoded.as_bytes())
        .and_then(|()| file.sync_all())
    {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "无法写入临时终端历史文件 {}: {error}",
            temporary.display()
        ));
    }
    drop(file);
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path)
            .map_err(|error| format!("无法替换终端历史 {}: {error}", path.display()))?;
    }
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(format!("无法保存终端历史 {}: {error}", path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_path(name: &str) -> PathBuf {
        env::temp_dir().join(format!(
            "deveco-terminal-history-{name}-{}-{}.json",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ))
    }

    #[test]
    fn store_keeps_history_per_workspace_and_prioritizes_recent_ones() {
        let mut store = TerminalHistoryStore::default();
        assert!(store.record("/one", "cargo test"));
        assert!(store.record("/two", "npm run build"));
        assert!(store.record("/one", "pwd"));
        assert_eq!(store.filtered("/one", "", 10), vec!["pwd", "cargo test"]);
        assert_eq!(store.filtered("/one", "CARGO", 10), vec!["cargo test"]);
        assert_eq!(store.filtered("/two", "", 10), vec!["npm run build"]);
        assert!(store.record("/one", "cargo test"));
        assert_eq!(store.filtered("/one", "", 10), vec!["cargo test", "pwd"]);
    }

    #[test]
    fn store_round_trips_and_normalizes_legacy_or_duplicate_workspaces() {
        let path = temporary_path("roundtrip");
        let mut store = TerminalHistoryStore::default();
        store.record("/workspace", "git status");
        save_terminal_history(&path, &store).unwrap();
        let loaded = load_terminal_history(&path).unwrap().unwrap();
        assert_eq!(loaded.filtered("/workspace", "", 10), vec!["git status"]);
        let _ = fs::remove_file(path);

        let duplicate = TerminalHistoryStore {
            version: 0,
            workspaces: vec![
                WorkspaceTerminalHistory {
                    root: "/workspace".to_owned(),
                    history: TerminalHistory {
                        commands: vec!["one".to_owned()],
                    },
                },
                WorkspaceTerminalHistory {
                    root: "/workspace".to_owned(),
                    history: TerminalHistory {
                        commands: vec!["one".to_owned(), "two".to_owned()],
                    },
                },
                WorkspaceTerminalHistory {
                    root: "/empty".to_owned(),
                    history: TerminalHistory::default(),
                },
            ],
        }
        .normalized();
        assert_eq!(duplicate.version, TERMINAL_HISTORY_VERSION);
        assert_eq!(duplicate.workspaces.len(), 1);
        assert_eq!(duplicate.filtered("/workspace", "", 10), vec!["two", "one"]);
    }
}
