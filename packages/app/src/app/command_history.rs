use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer, Serialize};

use super::Command;

pub const MAX_RECENT_COMMANDS: usize = 16;
const COMMAND_HISTORY_VERSION: u32 = 1;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct CommandHistoryFile {
    version: u32,
    #[serde(deserialize_with = "deserialize_known_commands")]
    commands: Vec<Command>,
}

impl Default for CommandHistoryFile {
    fn default() -> Self {
        Self {
            version: COMMAND_HISTORY_VERSION,
            commands: Vec::new(),
        }
    }
}

fn normalize_recent_commands(commands: impl IntoIterator<Item = Command>) -> Vec<Command> {
    let mut normalized = Vec::new();
    for command in commands {
        if normalized.contains(&command) {
            continue;
        }
        normalized.push(command);
        if normalized.len() == MAX_RECENT_COMMANDS {
            break;
        }
    }
    normalized
}

fn deserialize_known_commands<'de, D>(deserializer: D) -> Result<Vec<Command>, D::Error>
where
    D: Deserializer<'de>,
{
    let values = Vec::<serde_json::Value>::deserialize(deserializer)?;
    Ok(values
        .into_iter()
        .filter_map(|value| serde_json::from_value::<Command>(value).ok())
        .collect())
}

pub fn default_command_history_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("DEVECO_RUNE_COMMAND_HISTORY_PATH") {
        if path.is_empty() {
            return Err("DEVECO_RUNE_COMMAND_HISTORY_PATH 不能为空".to_owned());
        }
        return Ok(PathBuf::from(path));
    }
    Ok(deveco_core::user_session_path()?.with_file_name("command-history.json"))
}

pub fn load_command_history(path: &Path) -> Result<Option<Vec<Command>>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(path)
        .map_err(|error| format!("无法读取命令历史 {}: {error}", path.display()))?;
    let file = serde_json::from_str::<CommandHistoryFile>(&text)
        .map_err(|error| format!("无法解析命令历史 {}: {error}", path.display()))?;
    if file.version != COMMAND_HISTORY_VERSION {
        return Ok(None);
    }
    Ok(Some(normalize_recent_commands(file.commands)))
}

pub fn save_command_history(path: &Path, commands: &[Command]) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| format!("命令历史路径无效: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("无法创建命令历史目录 {}: {error}", parent.display()))?;
    let file = CommandHistoryFile {
        version: COMMAND_HISTORY_VERSION,
        commands: normalize_recent_commands(commands.iter().copied()),
    };
    let mut encoded = serde_json::to_string_pretty(&file)
        .map_err(|error| format!("无法序列化命令历史: {error}"))?;
    encoded.push('\n');
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".command-history-{}-{nonce}-{sequence}.tmp",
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
        .map_err(|error| format!("无法创建临时命令历史文件 {}: {error}", temporary.display()))?;
    if let Err(error) = handle
        .write_all(encoded.as_bytes())
        .and_then(|()| handle.sync_all())
    {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "无法写入临时命令历史文件 {}: {error}",
            temporary.display()
        ));
    }
    drop(handle);
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path)
            .map_err(|error| format!("无法替换命令历史 {}: {error}", path.display()))?;
    }
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("无法保存命令历史 {}: {error}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::AiInspectorTab;

    fn temporary_path(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        env::temp_dir().join(format!(
            "deveco-command-history-{label}-{}-{nonce}.json",
            std::process::id()
        ))
    }

    #[test]
    fn history_normalizes_duplicates_and_keeps_the_newest_unique_commands() {
        let mut commands = vec![
            Command::OpenFile,
            Command::Save,
            Command::OpenFile,
            Command::OpenAiInspector(AiInspectorTab::Files),
        ];
        commands.extend((0..MAX_RECENT_COMMANDS).map(|_| Command::ToggleSidebar));
        assert_eq!(
            normalize_recent_commands(commands),
            vec![
                Command::OpenFile,
                Command::Save,
                Command::OpenAiInspector(AiInspectorTab::Files),
                Command::ToggleSidebar,
            ]
        );
    }

    #[test]
    fn history_caps_the_recent_list_at_sixteen_unique_commands() {
        let commands = vec![
            Command::Save,
            Command::SaveAll,
            Command::RevertFile,
            Command::OpenFile,
            Command::OpenFolder,
            Command::SwitchProject,
            Command::ToggleSidebar,
            Command::WorkspaceSearch,
            Command::FindInFile,
            Command::ReplaceInFile,
            Command::GoToLine,
            Command::GoToMatchingBracket,
            Command::TogglePanel,
            Command::NewTerminal,
            Command::ToggleTerminalSplit,
            Command::RenameTerminal,
            Command::CloseTerminal,
        ];
        let normalized = normalize_recent_commands(commands);
        assert_eq!(normalized.len(), MAX_RECENT_COMMANDS);
        assert_eq!(normalized.last(), Some(&Command::RenameTerminal));
    }

    #[test]
    fn command_history_round_trips_and_rejects_corrupt_or_unknown_versions() {
        let path = temporary_path("roundtrip");
        let commands = vec![
            Command::Save,
            Command::OpenAiInspector(AiInspectorTab::Changes),
            Command::Save,
        ];
        save_command_history(&path, &commands).unwrap();
        assert_eq!(
            load_command_history(&path).unwrap(),
            Some(vec![
                Command::Save,
                Command::OpenAiInspector(AiInspectorTab::Changes),
            ])
        );

        fs::write(&path, "{not valid json").unwrap();
        assert!(load_command_history(&path).is_err());
        fs::write(
            &path,
            format!(
                "{{\"version\": {}, \"commands\": [\"Save\"]}}",
                COMMAND_HISTORY_VERSION + 1
            ),
        )
        .unwrap();
        assert_eq!(load_command_history(&path).unwrap(), None);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn command_history_skips_removed_and_unknown_commands() {
        let path = temporary_path("legacy");
        fs::write(
            &path,
            format!(
                "{{\"version\": {}, \"commands\": [\"ToggleRun\", \"Save\", \"FutureCommand\"]}}",
                COMMAND_HISTORY_VERSION
            ),
        )
        .unwrap();
        assert_eq!(
            load_command_history(&path).unwrap(),
            Some(vec![Command::Save])
        );
        let _ = fs::remove_file(path);
    }
}
