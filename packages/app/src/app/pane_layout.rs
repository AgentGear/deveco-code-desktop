use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaneLayout {
    pub editor_sidebar: f32,
    pub editor_bottom: f32,
    pub editor_split: f32,
    pub markdown_preview: f32,
    pub terminal_split: f32,
    pub ai_sidebar: f32,
    pub ai_inspector: f32,
    pub debug_inspector: f32,
}

impl PaneLayout {
    pub const DEFAULT_EDITOR_SIDEBAR: f32 = 0.205;
    pub const DEFAULT_EDITOR_BOTTOM: f32 = 0.27;
    pub const DEFAULT_EDITOR_SPLIT: f32 = 0.5;
    pub const DEFAULT_MARKDOWN_PREVIEW: f32 = 0.52;
    pub const DEFAULT_TERMINAL_SPLIT: f32 = 0.5;
    pub const DEFAULT_AI_SIDEBAR: f32 = 0.175;
    pub const DEFAULT_AI_INSPECTOR: f32 = 0.31;
    pub const DEFAULT_DEBUG_INSPECTOR: f32 = 0.32;

    pub fn normalized(self) -> Self {
        Self {
            editor_sidebar: normalize_ratio(
                self.editor_sidebar,
                Self::DEFAULT_EDITOR_SIDEBAR,
                0.12,
                0.42,
            ),
            editor_bottom: normalize_ratio(
                self.editor_bottom,
                Self::DEFAULT_EDITOR_BOTTOM,
                0.14,
                0.62,
            ),
            editor_split: normalize_ratio(
                self.editor_split,
                Self::DEFAULT_EDITOR_SPLIT,
                0.28,
                0.72,
            ),
            markdown_preview: normalize_ratio(
                self.markdown_preview,
                Self::DEFAULT_MARKDOWN_PREVIEW,
                0.26,
                0.74,
            ),
            terminal_split: normalize_ratio(
                self.terminal_split,
                Self::DEFAULT_TERMINAL_SPLIT,
                0.28,
                0.72,
            ),
            ai_sidebar: normalize_ratio(self.ai_sidebar, Self::DEFAULT_AI_SIDEBAR, 0.12, 0.34),
            ai_inspector: normalize_ratio(self.ai_inspector, Self::DEFAULT_AI_INSPECTOR, 0.2, 0.48),
            debug_inspector: normalize_ratio(
                self.debug_inspector,
                Self::DEFAULT_DEBUG_INSPECTOR,
                0.2,
                0.52,
            ),
        }
    }
}

impl Default for PaneLayout {
    fn default() -> Self {
        Self {
            editor_sidebar: Self::DEFAULT_EDITOR_SIDEBAR,
            editor_bottom: Self::DEFAULT_EDITOR_BOTTOM,
            editor_split: Self::DEFAULT_EDITOR_SPLIT,
            markdown_preview: Self::DEFAULT_MARKDOWN_PREVIEW,
            terminal_split: Self::DEFAULT_TERMINAL_SPLIT,
            ai_sidebar: Self::DEFAULT_AI_SIDEBAR,
            ai_inspector: Self::DEFAULT_AI_INSPECTOR,
            debug_inspector: Self::DEFAULT_DEBUG_INSPECTOR,
        }
    }
}

fn normalize_ratio(value: f32, fallback: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

pub fn default_pane_layout_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("DEVECO_RUNE_LAYOUT_PATH") {
        if path.is_empty() {
            return Err("DEVECO_RUNE_LAYOUT_PATH 不能为空".to_owned());
        }
        return Ok(PathBuf::from(path));
    }
    Ok(deveco_core::user_session_path()?.with_file_name("layout.json"))
}

pub fn load_pane_layout(path: &Path) -> Result<Option<PaneLayout>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(path)
        .map_err(|error| format!("无法读取面板布局 {}: {error}", path.display()))?;
    let layout = serde_json::from_str::<PaneLayout>(&text)
        .map_err(|error| format!("无法解析面板布局 {}: {error}", path.display()))?;
    Ok(Some(layout.normalized()))
}

pub fn save_pane_layout(path: &Path, layout: &PaneLayout) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| format!("面板布局路径无效: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("无法创建面板布局目录 {}: {error}", parent.display()))?;
    let mut encoded = serde_json::to_string_pretty(&layout.clone().normalized())
        .map_err(|error| format!("无法序列化面板布局: {error}"))?;
    encoded.push('\n');
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".layout-{}-{nonce}-{sequence}.tmp",
        std::process::id()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    let mut file = options
        .open(&temporary)
        .map_err(|error| format!("无法创建临时布局文件 {}: {error}", temporary.display()))?;
    if let Err(error) = file
        .write_all(encoded.as_bytes())
        .and_then(|()| file.sync_all())
    {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "无法写入临时布局文件 {}: {error}",
            temporary.display()
        ));
    }
    drop(file);
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path)
            .map_err(|error| format!("无法替换面板布局 {}: {error}", path.display()))?;
    }
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("无法保存面板布局 {}: {error}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        env::temp_dir().join(format!(
            "deveco-rune-layout-{}-{name}.json",
            std::process::id()
        ))
    }

    #[test]
    fn normalized_clamps_invalid_and_extreme_ratios() {
        let layout = PaneLayout {
            editor_sidebar: 0.99,
            editor_bottom: f32::NAN,
            editor_split: 0.05,
            markdown_preview: 0.95,
            terminal_split: 0.9,
            ai_sidebar: 0.01,
            ai_inspector: 0.9,
            debug_inspector: f32::INFINITY,
        }
        .normalized();
        assert!((layout.editor_sidebar - 0.42).abs() < 1e-6);
        assert!((layout.editor_bottom - PaneLayout::DEFAULT_EDITOR_BOTTOM).abs() < 1e-6);
        assert!((layout.editor_split - 0.28).abs() < 1e-6);
        assert!((layout.markdown_preview - 0.74).abs() < 1e-6);
        assert!((layout.terminal_split - 0.72).abs() < 1e-6);
        assert!((layout.ai_sidebar - 0.12).abs() < 1e-6);
        assert!((layout.ai_inspector - 0.48).abs() < 1e-6);
        assert!((layout.debug_inspector - PaneLayout::DEFAULT_DEBUG_INSPECTOR).abs() < 1e-6);
    }

    #[test]
    fn round_trips_layout_file() {
        let path = temp_path("roundtrip");
        let layout = PaneLayout {
            editor_sidebar: 0.31,
            editor_bottom: 0.44,
            editor_split: 0.61,
            markdown_preview: 0.56,
            terminal_split: 0.57,
            ai_sidebar: 0.22,
            ai_inspector: 0.37,
            debug_inspector: 0.33,
        };
        save_pane_layout(&path, &layout).expect("save layout");
        let loaded = load_pane_layout(&path)
            .expect("load layout")
            .expect("layout exists");
        assert_eq!(loaded, layout);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn missing_file_returns_none() {
        let path = temp_path("missing");
        assert_eq!(load_pane_layout(&path).expect("load missing"), None);
    }

    #[test]
    fn partial_json_uses_defaults_for_new_fields() {
        let layout: PaneLayout =
            serde_json::from_str(r#"{"editor_sidebar": 0.3}"#).expect("partial layout");
        assert!((layout.editor_sidebar - 0.3).abs() < 1e-6);
        assert!((layout.editor_bottom - PaneLayout::DEFAULT_EDITOR_BOTTOM).abs() < 1e-6);
        assert!((layout.editor_split - PaneLayout::DEFAULT_EDITOR_SPLIT).abs() < 1e-6);
        assert!((layout.terminal_split - PaneLayout::DEFAULT_TERMINAL_SPLIT).abs() < 1e-6);
    }
}
