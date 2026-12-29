use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::ai_discover::AiDiscoverTemplateId;

const AI_DISCOVER_STATE_VERSION: u32 = 1;
pub(super) const MAX_RECENT_AI_DISCOVER_TEMPLATES: usize = 6;
pub(super) const MAX_RECENT_AI_DISCOVER_SEARCHES: usize = 6;
const MAX_AI_DISCOVER_SEARCH_CHARS: usize = 80;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct AiDiscoverState {
    pub(super) favorites: Vec<AiDiscoverTemplateId>,
    pub(super) recent: Vec<AiDiscoverTemplateId>,
    pub(super) recent_searches: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct AiDiscoverStateFile {
    version: u32,
    favorites: Vec<String>,
    recent: Vec<String>,
    recent_searches: Vec<String>,
}

fn normalize_template_ids(
    ids: impl IntoIterator<Item = AiDiscoverTemplateId>,
    limit: Option<usize>,
) -> Vec<AiDiscoverTemplateId> {
    let mut normalized = Vec::new();
    for id in ids {
        if normalized.contains(&id) {
            continue;
        }
        normalized.push(id);
        if limit.is_some_and(|limit| normalized.len() == limit) {
            break;
        }
    }
    normalized
}

pub(super) fn normalize_ai_discover_state(state: AiDiscoverState) -> AiDiscoverState {
    AiDiscoverState {
        favorites: normalize_template_ids(state.favorites, None),
        recent: normalize_template_ids(state.recent, Some(MAX_RECENT_AI_DISCOVER_TEMPLATES)),
        recent_searches: normalize_recent_searches(
            state.recent_searches,
            MAX_RECENT_AI_DISCOVER_SEARCHES,
        ),
    }
}

pub(super) fn normalize_ai_discover_search_query(query: &str) -> String {
    let collapsed = query.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed
        .chars()
        .take(MAX_AI_DISCOVER_SEARCH_CHARS)
        .collect()
}

fn normalize_recent_searches(
    searches: impl IntoIterator<Item = String>,
    limit: usize,
) -> Vec<String> {
    let mut normalized = Vec::new();
    for raw in searches {
        let query = normalize_ai_discover_search_query(&raw);
        if query.is_empty() {
            continue;
        }
        let folded = query.to_lowercase();
        if normalized
            .iter()
            .any(|existing: &String| existing.to_lowercase() == folded)
        {
            continue;
        }
        normalized.push(query);
        if normalized.len() == limit {
            break;
        }
    }
    normalized
}

pub(super) fn toggle_ai_discover_favorite(
    state: &mut AiDiscoverState,
    template_id: AiDiscoverTemplateId,
) -> bool {
    if let Some(index) = state.favorites.iter().position(|id| *id == template_id) {
        state.favorites.remove(index);
        false
    } else {
        state.favorites.push(template_id);
        true
    }
}

pub(super) fn record_recent_ai_discover_template(
    state: &mut AiDiscoverState,
    template_id: AiDiscoverTemplateId,
) -> bool {
    let previous = state.recent.clone();
    state.recent.retain(|id| *id != template_id);
    state.recent.insert(0, template_id);
    state.recent.truncate(MAX_RECENT_AI_DISCOVER_TEMPLATES);
    state.recent != previous
}

pub(super) fn record_recent_ai_discover_search(state: &mut AiDiscoverState, query: &str) -> bool {
    let query = normalize_ai_discover_search_query(query);
    if query.is_empty() {
        return false;
    }
    let previous = state.recent_searches.clone();
    let folded = query.to_lowercase();
    state
        .recent_searches
        .retain(|existing| existing.to_lowercase() != folded);
    state.recent_searches.insert(0, query);
    state
        .recent_searches
        .truncate(MAX_RECENT_AI_DISCOVER_SEARCHES);
    state.recent_searches != previous
}

pub(super) fn clear_recent_ai_discover_searches(state: &mut AiDiscoverState) -> bool {
    let changed = !state.recent_searches.is_empty();
    state.recent_searches.clear();
    changed
}

pub(super) fn default_ai_discover_store_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("DEVECO_RUNE_DISCOVER_STATE_PATH") {
        if path.is_empty() {
            return Err("DEVECO_RUNE_DISCOVER_STATE_PATH 不能为空".to_owned());
        }
        return Ok(PathBuf::from(path));
    }
    Ok(deveco_core::user_session_path()?.with_file_name("ai-discover.json"))
}

pub(super) fn load_ai_discover_state(path: &Path) -> Result<Option<AiDiscoverState>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(path)
        .map_err(|error| format!("无法读取 Agent 发现偏好 {}: {error}", path.display()))?;
    let file = serde_json::from_str::<AiDiscoverStateFile>(&text)
        .map_err(|error| format!("无法解析 Agent 发现偏好 {}: {error}", path.display()))?;
    let version = if file.version == 0 {
        AI_DISCOVER_STATE_VERSION
    } else {
        file.version
    };
    if version != AI_DISCOVER_STATE_VERSION {
        return Ok(None);
    }
    Ok(Some(normalize_ai_discover_state(AiDiscoverState {
        favorites: file
            .favorites
            .iter()
            .filter_map(|value| AiDiscoverTemplateId::from_key(value))
            .collect(),
        recent: file
            .recent
            .iter()
            .filter_map(|value| AiDiscoverTemplateId::from_key(value))
            .collect(),
        recent_searches: file.recent_searches,
    })))
}

pub(super) fn save_ai_discover_state(path: &Path, state: &AiDiscoverState) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| format!("Agent 发现偏好路径无效: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("无法创建 Agent 发现偏好目录 {}: {error}", parent.display()))?;
    let state = normalize_ai_discover_state(state.clone());
    let file = AiDiscoverStateFile {
        version: AI_DISCOVER_STATE_VERSION,
        favorites: state
            .favorites
            .iter()
            .map(|id| id.key().to_owned())
            .collect(),
        recent: state.recent.iter().map(|id| id.key().to_owned()).collect(),
        recent_searches: state.recent_searches.clone(),
    };
    let mut encoded = serde_json::to_string_pretty(&file)
        .map_err(|error| format!("无法序列化 Agent 发现偏好: {error}"))?;
    encoded.push('\n');
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".ai-discover-{}-{nonce}-{sequence}.tmp",
        std::process::id()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut handle = options.open(&temporary).map_err(|error| {
        format!(
            "无法创建临时 Agent 发现偏好文件 {}: {error}",
            temporary.display()
        )
    })?;
    if let Err(error) = handle
        .write_all(encoded.as_bytes())
        .and_then(|()| handle.sync_all())
    {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "无法写入临时 Agent 发现偏好文件 {}: {error}",
            temporary.display()
        ));
    }
    drop(handle);
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path)
            .map_err(|error| format!("无法替换 Agent 发现偏好 {}: {error}", path.display()))?;
    }
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("无法保存 Agent 发现偏好 {}: {error}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ai_discover::AI_DISCOVER_TEMPLATES;

    fn temporary_directory(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "deveco-ai-discover-{label}-{}-{nonce}",
            std::process::id()
        ))
    }

    #[test]
    fn state_normalization_deduplicates_and_caps_recent_templates() {
        let ids = AI_DISCOVER_TEMPLATES.map(|template| template.id);
        let favorites = vec![ids[0], ids[1], ids[0]];
        let recent = vec![
            ids[5], ids[4], ids[3], ids[2], ids[1], ids[0], ids[11], ids[4], ids[5],
        ];
        let normalized = normalize_ai_discover_state(AiDiscoverState {
            favorites,
            recent,
            recent_searches: vec![
                "  测试   发布 ".to_owned(),
                "测试 发布".to_owned(),
                "   ".to_owned(),
            ],
        });
        assert_eq!(normalized.favorites, vec![ids[0], ids[1]]);
        assert_eq!(normalized.recent.len(), MAX_RECENT_AI_DISCOVER_TEMPLATES);
        assert_eq!(
            normalized.recent,
            vec![ids[5], ids[4], ids[3], ids[2], ids[1], ids[0]]
        );
        assert_eq!(normalized.recent_searches, vec!["测试 发布"]);
        let mut unique = normalized.recent.clone();
        unique.sort_by_key(|id| id.key());
        unique.dedup();
        assert_eq!(unique.len(), normalized.recent.len());
    }

    #[test]
    fn favorites_toggle_and_recent_templates_move_to_front() {
        use AiDiscoverTemplateId::{AddTests, Feature, Performance};

        let mut state = AiDiscoverState::default();
        assert!(toggle_ai_discover_favorite(&mut state, Feature));
        assert!(!toggle_ai_discover_favorite(&mut state, Feature));
        assert!(state.favorites.is_empty());

        assert!(record_recent_ai_discover_template(&mut state, AddTests));
        assert!(record_recent_ai_discover_template(&mut state, Performance));
        assert!(record_recent_ai_discover_template(&mut state, AddTests));
        assert_eq!(state.recent, vec![AddTests, Performance]);
        assert!(!record_recent_ai_discover_template(&mut state, AddTests));
    }

    #[test]
    fn state_round_trips_and_ignores_unknown_template_keys() {
        let directory = temporary_directory("roundtrip");
        let path = directory.join("ai-discover.json");
        let state = AiDiscoverState {
            favorites: vec![
                AiDiscoverTemplateId::ReviewChanges,
                AiDiscoverTemplateId::AddTests,
            ],
            recent: vec![AiDiscoverTemplateId::Performance],
            recent_searches: vec!["测试 发布".to_owned(), "重构".to_owned()],
        };
        save_ai_discover_state(&path, &state).unwrap();
        assert_eq!(load_ai_discover_state(&path).unwrap(), Some(state));

        fs::write(
            &path,
            r#"{"version":1,"favorites":["future-template","feature"],"recent":["performance"]}"#,
        )
        .unwrap();
        let loaded = load_ai_discover_state(&path).unwrap().unwrap();
        assert_eq!(loaded.favorites, vec![AiDiscoverTemplateId::Feature]);
        assert_eq!(loaded.recent, vec![AiDiscoverTemplateId::Performance]);
        assert!(loaded.recent_searches.is_empty());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn recent_searches_normalize_move_to_front_and_cap() {
        let mut state = AiDiscoverState::default();
        assert!(!record_recent_ai_discover_search(&mut state, "   "));
        assert!(record_recent_ai_discover_search(
            &mut state,
            "  测试   发布 "
        ));
        assert_eq!(state.recent_searches, vec!["测试 发布"]);
        assert!(!record_recent_ai_discover_search(&mut state, "测试 发布"));

        assert!(record_recent_ai_discover_search(&mut state, "重构"));
        assert!(record_recent_ai_discover_search(&mut state, "CLI"));
        assert!(record_recent_ai_discover_search(&mut state, "测试 发布"));
        assert_eq!(state.recent_searches[0], "测试 发布");
        assert_eq!(state.recent_searches.len(), 3);

        assert!(record_recent_ai_discover_search(&mut state, "cli"));
        assert_eq!(state.recent_searches[0], "cli");
        assert_eq!(
            state
                .recent_searches
                .iter()
                .filter(|query| query.eq_ignore_ascii_case("cli"))
                .count(),
            1
        );

        for query in ["文档", "性能", "审查", "实现", "目标", "依赖"] {
            record_recent_ai_discover_search(&mut state, query);
        }
        assert_eq!(state.recent_searches.len(), MAX_RECENT_AI_DISCOVER_SEARCHES);

        let long = "a".repeat(MAX_AI_DISCOVER_SEARCH_CHARS + 24);
        record_recent_ai_discover_search(&mut state, &long);
        assert_eq!(
            state.recent_searches[0].chars().count(),
            MAX_AI_DISCOVER_SEARCH_CHARS
        );
    }

    #[test]
    fn clearing_recent_searches_reports_changes() {
        let mut state = AiDiscoverState::default();
        assert!(!clear_recent_ai_discover_searches(&mut state));
        record_recent_ai_discover_search(&mut state, "测试");
        assert!(clear_recent_ai_discover_searches(&mut state));
        assert!(state.recent_searches.is_empty());
        assert!(!clear_recent_ai_discover_searches(&mut state));
    }

    #[test]
    fn invalid_json_and_unknown_versions_are_handled_safely() {
        let directory = temporary_directory("invalid");
        let path = directory.join("ai-discover.json");
        fs::create_dir_all(&directory).unwrap();
        fs::write(&path, "{not json").unwrap();
        assert!(load_ai_discover_state(&path).is_err());
        fs::write(&path, r#"{"version":99,"favorites":["feature"]}"#).unwrap();
        assert_eq!(load_ai_discover_state(&path).unwrap(), None);
        let _ = fs::remove_dir_all(directory);
    }
}
