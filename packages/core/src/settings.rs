use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const MIN_EDITOR_FONT_SIZE: f32 = 10.0;
pub const MAX_EDITOR_FONT_SIZE: f32 = 24.0;
pub const MIN_EDITOR_TAB_WIDTH: usize = 1;
pub const MAX_EDITOR_TAB_WIDTH: usize = 8;
pub const MIN_AUTO_SAVE_DELAY_MS: u64 = 250;
pub const MAX_AUTO_SAVE_DELAY_MS: u64 = 10_000;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorSettings {
    pub font_size: f32,
    pub tab_width: usize,
    pub use_tabs: bool,
    pub word_wrap: bool,
    pub show_line_numbers: bool,
    pub highlight_active_line: bool,
    pub highlight_matching_brackets: bool,
    pub highlight_occurrences: bool,
    pub auto_indent: bool,
    pub auto_close_pairs: bool,
    pub auto_save: bool,
    pub auto_save_delay_ms: u64,
    pub format_on_save: bool,
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            font_size: 13.0,
            tab_width: 4,
            use_tabs: false,
            word_wrap: false,
            show_line_numbers: true,
            highlight_active_line: true,
            highlight_matching_brackets: true,
            highlight_occurrences: true,
            auto_indent: true,
            auto_close_pairs: true,
            auto_save: false,
            auto_save_delay_ms: 1000,
            format_on_save: false,
        }
    }
}

impl EditorSettings {
    pub fn normalized(mut self) -> Self {
        self.font_size = if self.font_size.is_finite() {
            ((self.font_size * 2.0).round() / 2.0).clamp(MIN_EDITOR_FONT_SIZE, MAX_EDITOR_FONT_SIZE)
        } else {
            Self::default().font_size
        };
        self.tab_width = self
            .tab_width
            .clamp(MIN_EDITOR_TAB_WIDTH, MAX_EDITOR_TAB_WIDTH);
        self.auto_save_delay_ms = self
            .auto_save_delay_ms
            .clamp(MIN_AUTO_SAVE_DELAY_MS, MAX_AUTO_SAVE_DELAY_MS);
        self
    }
}

pub fn user_editor_settings_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("DEVECO_RUNE_SETTINGS_PATH") {
        if path.is_empty() {
            return Err("DEVECO_RUNE_SETTINGS_PATH 不能为空".to_owned());
        }
        return Ok(PathBuf::from(path));
    }
    if let Some(directory) = crate::default_user_data_directory() {
        return Ok(directory.join("settings.json"));
    }
    Err("无法确定用户设置目录，请设置 DEVECO_RUNE_SETTINGS_PATH".to_owned())
}

pub fn load_editor_settings(path: &Path) -> Result<Option<EditorSettings>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(path)
        .map_err(|error| format!("无法读取编辑器设置 {}: {error}", path.display()))?;
    let settings = serde_json::from_str::<EditorSettings>(&text)
        .map_err(|error| format!("无法解析编辑器设置 {}: {error}", path.display()))?;
    Ok(Some(settings.normalized()))
}

pub fn save_editor_settings(path: &Path, settings: &EditorSettings) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| format!("编辑器设置路径无效: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("无法创建设置目录 {}: {error}", parent.display()))?;
    let mut encoded = serde_json::to_string_pretty(&settings.clone().normalized())
        .map_err(|error| format!("无法序列化编辑器设置: {error}"))?;
    encoded.push('\n');
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".settings-{}-{nonce}-{sequence}.tmp",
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
        .map_err(|error| format!("无法创建临时设置文件 {}: {error}", temporary.display()))?;
    if let Err(error) = file
        .write_all(encoded.as_bytes())
        .and_then(|()| file.sync_all())
    {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "无法写入临时设置文件 {}: {error}",
            temporary.display()
        ));
    }
    drop(file);
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path)
            .map_err(|error| format!("无法替换编辑器设置 {}: {error}", path.display()))?;
    }
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("无法安装编辑器设置 {}: {error}", path.display())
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
            "deveco-settings-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn defaults_match_the_native_editor_configuration() {
        let settings = EditorSettings::default();
        assert_eq!(settings.font_size, 13.0);
        assert_eq!(settings.tab_width, 4);
        assert!(!settings.use_tabs);
        assert!(!settings.word_wrap);
        assert!(settings.show_line_numbers);
        assert!(settings.highlight_active_line);
        assert!(settings.highlight_matching_brackets);
        assert!(settings.highlight_occurrences);
        assert!(settings.auto_indent);
        assert!(settings.auto_close_pairs);
        assert!(!settings.auto_save);
        assert_eq!(settings.auto_save_delay_ms, 1000);
        assert!(!settings.format_on_save);
    }

    #[test]
    fn normalization_clamps_unsupported_values() {
        let settings = EditorSettings {
            font_size: 99.0,
            tab_width: 0,
            auto_save_delay_ms: 0,
            ..EditorSettings::default()
        }
        .normalized();
        assert_eq!(settings.font_size, 24.0);
        assert_eq!(settings.tab_width, 1);
        assert_eq!(settings.auto_save_delay_ms, MIN_AUTO_SAVE_DELAY_MS);

        let settings = EditorSettings {
            font_size: f32::NAN,
            tab_width: usize::MAX,
            auto_save_delay_ms: u64::MAX,
            ..EditorSettings::default()
        }
        .normalized();
        assert_eq!(settings.font_size, 13.0);
        assert_eq!(settings.tab_width, 8);
        assert_eq!(settings.auto_save_delay_ms, MAX_AUTO_SAVE_DELAY_MS);
    }

    #[test]
    fn settings_round_trip_and_atomically_replace_the_previous_file() {
        let root = temporary_directory("round-trip");
        let path = root.join("nested/settings.json");
        assert_eq!(load_editor_settings(&path).unwrap(), None);

        let first = EditorSettings {
            font_size: 16.0,
            tab_width: 2,
            use_tabs: true,
            word_wrap: true,
            format_on_save: true,
            ..EditorSettings::default()
        };
        save_editor_settings(&path, &first).unwrap();
        assert_eq!(load_editor_settings(&path).unwrap(), Some(first.clone()));

        let second = EditorSettings {
            font_size: 11.0,
            auto_close_pairs: false,
            ..first
        };
        save_editor_settings(&path, &second).unwrap();
        assert_eq!(load_editor_settings(&path).unwrap(), Some(second));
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
    fn malformed_settings_report_the_source_path() {
        let root = temporary_directory("malformed");
        let path = root.join("settings.json");
        fs::write(&path, "{not valid json").unwrap();
        let error = load_editor_settings(&path).unwrap_err();
        assert!(error.contains(&path.display().to_string()));
        fs::remove_dir_all(root).unwrap();
    }
}
