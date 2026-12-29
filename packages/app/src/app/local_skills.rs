use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub(super) const MAX_LOCAL_SKILLS: usize = 120;
pub(super) const MAX_LOCAL_SKILLS_PER_WORKSPACE: usize = 30;
pub(super) const MAX_LOCAL_SKILL_NAME_CHARS: usize = 40;
pub(super) const MAX_LOCAL_SKILL_DESCRIPTION_CHARS: usize = 160;
pub(super) const MAX_LOCAL_SKILL_INSTRUCTIONS_CHARS: usize = 12_000;
pub(super) const MAX_LOCAL_SKILL_PACK_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_LOCAL_SKILLS_PROMPT_CHARS: usize = 16_000;
const LOCAL_SKILL_VERSION: u32 = 1;
const LOCAL_SKILL_PACK_FORMAT: &str = "deveco-rune-local-skills";
const LOCAL_SKILL_PACK_VERSION: u32 = 1;
pub(super) const SKILL_UNDO_SECONDS: u64 = 8;
pub(super) const SKILL_UNDO_DURATION: Duration = Duration::from_secs(SKILL_UNDO_SECONDS);
const SKILL_UNDO_NAME_CHARS: usize = 18;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub(super) struct PendingSkillUndo {
    pub(super) removed: Vec<LocalSkill>,
    pub(super) summary: String,
    pub(super) undo_notice: String,
    pub(super) expires_at: Instant,
    pub(super) expires_unix: f64,
}

impl PendingSkillUndo {
    pub(super) fn new(removed: Vec<LocalSkill>, now: Instant, clock: f64) -> Self {
        let count = removed.len();
        let summary = if count == 1 {
            let name = summarize_skill_name(&removed[0].name);
            if name.is_empty() {
                "已删除本地技能".to_owned()
            } else {
                format!("已删除本地技能「{name}」")
            }
        } else {
            format!("已清空 {count} 个本地技能")
        };
        let undo_notice = if count == 1 {
            "已恢复本地技能".to_owned()
        } else {
            format!("已恢复 {count} 个本地技能")
        };
        Self {
            removed,
            summary,
            undo_notice,
            expires_at: now + SKILL_UNDO_DURATION,
            expires_unix: clock + SKILL_UNDO_SECONDS as f64,
        }
    }

    pub(super) fn is_expired(&self, now: Instant) -> bool {
        now >= self.expires_at
    }

    pub(super) fn remaining(&self, now: Instant) -> Duration {
        self.expires_at.saturating_duration_since(now)
    }
}

fn summarize_skill_name(name: &str) -> String {
    let collapsed = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= SKILL_UNDO_NAME_CHARS {
        return collapsed;
    }
    let mut truncated = collapsed
        .chars()
        .take(SKILL_UNDO_NAME_CHARS.saturating_sub(1))
        .collect::<String>();
    truncated.push('…');
    truncated
}

pub(super) fn unix_clock() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |duration| duration.as_secs_f64())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum LocalSkillFilter {
    #[default]
    All,
    Enabled,
    Disabled,
}

impl LocalSkillFilter {
    pub(super) fn matches(self, enabled: bool) -> bool {
        match self {
            Self::All => true,
            Self::Enabled => enabled,
            Self::Disabled => !enabled,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct LocalSkill {
    pub id: u64,
    pub workspace_root: String,
    pub name: String,
    pub description: String,
    pub instructions: String,
    pub enabled: bool,
    pub created_at: u64,
    pub updated_at: u64,
}

impl Default for LocalSkill {
    fn default() -> Self {
        Self {
            id: 0,
            workspace_root: String::new(),
            name: String::new(),
            description: String::new(),
            instructions: String::new(),
            enabled: true,
            created_at: 0,
            updated_at: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct LocalSkillFile {
    version: u32,
    next_id: u64,
    items: Vec<LocalSkill>,
}

impl Default for LocalSkillFile {
    fn default() -> Self {
        Self {
            version: LOCAL_SKILL_VERSION,
            next_id: 1,
            items: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct LocalSkillTransfer {
    name: String,
    description: String,
    instructions: String,
    enabled: bool,
}

impl Default for LocalSkillTransfer {
    fn default() -> Self {
        Self {
            name: String::new(),
            description: String::new(),
            instructions: String::new(),
            enabled: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct LocalSkillPack {
    format: String,
    version: u32,
    skills: Vec<LocalSkillTransfer>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct LocalSkillImportSummary {
    pub added: usize,
    pub renamed: usize,
    pub skipped: usize,
}

#[derive(Debug, Default)]
pub(super) struct LocalSkillStore {
    items: Vec<LocalSkill>,
    next_id: u64,
    path: Option<PathBuf>,
}

pub(super) fn default_local_skills_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("DEVECO_RUNE_SKILLS_PATH") {
        if path.is_empty() {
            return Err("DEVECO_RUNE_SKILLS_PATH 不能为空".to_owned());
        }
        return Ok(PathBuf::from(path));
    }
    let session_path = deveco_core::user_session_path()?;
    Ok(session_path.with_file_name("local-skills.json"))
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut truncated = text
        .chars()
        .take(limit.saturating_sub(1))
        .collect::<String>();
    truncated.push('…');
    truncated
}

fn normalize_workspace_root(workspace_root: &str) -> String {
    let trimmed = workspace_root.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let path = Path::new(trimmed);
    fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn is_skill_name_char(character: char) -> bool {
    character.is_alphanumeric() || matches!(character, '-' | '_')
}

fn is_valid_skill_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_LOCAL_SKILL_NAME_CHARS
        && name.chars().all(is_skill_name_char)
}

fn default_description(instructions: &str) -> String {
    let line = instructions
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("本地自定义技能");
    truncate_chars(line, 72)
}

fn normalize_description(description: &str, instructions: &str) -> String {
    let collapsed = description.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        default_description(instructions)
    } else {
        collapsed
    }
}

impl LocalSkill {
    pub(super) fn matches_query(&self, query: &str) -> bool {
        let terms = query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect::<Vec<_>>();
        if terms.is_empty() {
            return true;
        }
        let name = self.name.to_lowercase();
        let description = self.description.to_lowercase();
        let instructions = self.instructions.to_lowercase();
        terms.iter().all(|term| {
            name.contains(term) || description.contains(term) || instructions.contains(term)
        })
    }
}

impl LocalSkillStore {
    pub(super) fn load(path: PathBuf) -> Self {
        if !path.exists() {
            return Self {
                next_id: 1,
                path: Some(path),
                ..Self::default()
            };
        }
        let file = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<LocalSkillFile>(&text).ok())
            .filter(|file| file.version == LOCAL_SKILL_VERSION);
        let Some(file) = file else {
            return Self {
                next_id: 1,
                path: Some(path),
                ..Self::default()
            };
        };
        Self {
            items: file.items,
            next_id: file.next_id.max(1),
            path: Some(path),
        }
        .normalized()
    }

    fn normalized(mut self) -> Self {
        let mut seen_ids = std::collections::HashSet::new();
        let mut seen_names = std::collections::HashSet::new();
        let mut items = Vec::new();
        for mut item in self.items.drain(..) {
            item.workspace_root = normalize_workspace_root(&item.workspace_root);
            if item.workspace_root.is_empty() {
                continue;
            }
            item.name = item.name.trim().to_owned();
            item.instructions = item.instructions.trim().to_owned();
            if !is_valid_skill_name(&item.name) || item.instructions.is_empty() {
                continue;
            }
            if !seen_names.insert((item.workspace_root.clone(), item.name.to_lowercase())) {
                continue;
            }
            item.instructions =
                truncate_chars(&item.instructions, MAX_LOCAL_SKILL_INSTRUCTIONS_CHARS);
            item.description = truncate_chars(
                &normalize_description(&item.description, &item.instructions),
                MAX_LOCAL_SKILL_DESCRIPTION_CHARS,
            );
            if item.id == 0 || !seen_ids.insert(item.id) {
                item.id = self.next_id.max(1);
                self.next_id = item.id.saturating_add(1);
                seen_ids.insert(item.id);
            } else {
                self.next_id = self.next_id.max(item.id.saturating_add(1));
            }
            items.push(item);
        }
        self.next_id = self.next_id.max(1);
        items.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| right.id.cmp(&left.id))
        });
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        let mut capped = Vec::with_capacity(items.len().min(MAX_LOCAL_SKILLS));
        for item in items {
            if capped.len() >= MAX_LOCAL_SKILLS {
                break;
            }
            let count = counts.entry(item.workspace_root.clone()).or_insert(0);
            if *count >= MAX_LOCAL_SKILLS_PER_WORKSPACE {
                continue;
            }
            let key = (item.workspace_root.clone(), item.name.to_lowercase());
            if capped.iter().any(|existing: &LocalSkill| {
                existing.workspace_root == key.0 && existing.name.to_lowercase() == key.1
            }) {
                continue;
            }
            *count += 1;
            capped.push(item);
        }
        self.items = capped;
        self
    }

    fn sort(&mut self) {
        self.items.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| right.id.cmp(&left.id))
        });
    }

    fn validate(
        workspace_root: &str,
        name: &str,
        description: &str,
        instructions: &str,
    ) -> Result<(String, String, String, String), String> {
        let workspace_root = normalize_workspace_root(workspace_root);
        if workspace_root.is_empty() {
            return Err("当前没有打开工作区，无法保存本地技能".to_owned());
        }
        let name = name.trim();
        if name.is_empty() {
            return Err("技能名称不能为空".to_owned());
        }
        if name.chars().count() > MAX_LOCAL_SKILL_NAME_CHARS {
            return Err(format!(
                "技能名称不能超过 {MAX_LOCAL_SKILL_NAME_CHARS} 个字符"
            ));
        }
        if !name.chars().all(is_skill_name_char) {
            return Err(
                "技能名称只能包含字母、数字、汉字、连字符和下划线，不能包含空格或标点".to_owned(),
            );
        }
        let instructions = instructions.trim();
        if instructions.is_empty() {
            return Err("技能说明不能为空".to_owned());
        }
        if instructions.chars().count() > MAX_LOCAL_SKILL_INSTRUCTIONS_CHARS {
            return Err(format!(
                "技能说明不能超过 {MAX_LOCAL_SKILL_INSTRUCTIONS_CHARS} 个字符"
            ));
        }
        if description.trim().chars().count() > MAX_LOCAL_SKILL_DESCRIPTION_CHARS {
            return Err(format!(
                "技能简介不能超过 {MAX_LOCAL_SKILL_DESCRIPTION_CHARS} 个字符"
            ));
        }
        let description = normalize_description(description, instructions);
        Ok((
            workspace_root,
            name.to_owned(),
            description,
            instructions.to_owned(),
        ))
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.items.len()
    }

    pub(super) fn for_workspace(&self, workspace_root: &str) -> impl Iterator<Item = &LocalSkill> {
        let root = workspace_root.trim().to_owned();
        self.items
            .iter()
            .filter(move |item| item.workspace_root == root)
    }

    pub(super) fn count_for(&self, workspace_root: &str) -> usize {
        self.for_workspace(workspace_root).count()
    }

    pub(super) fn enabled_count_for(&self, workspace_root: &str) -> usize {
        self.for_workspace(workspace_root)
            .filter(|item| item.enabled)
            .count()
    }

    pub(super) fn get(&self, id: u64) -> Option<&LocalSkill> {
        self.items.iter().find(|item| item.id == id)
    }

    fn name_conflicts(&self, workspace_root: &str, name: &str, except_id: Option<u64>) -> bool {
        let normalized = name.to_lowercase();
        self.items.iter().any(|item| {
            Some(item.id) != except_id
                && item.workspace_root == workspace_root
                && item.name.to_lowercase() == normalized
        })
    }

    pub(super) fn add(
        &mut self,
        workspace_root: &str,
        name: &str,
        description: &str,
        instructions: &str,
    ) -> Result<u64, String> {
        let (workspace_root, name, description, instructions) =
            Self::validate(workspace_root, name, description, instructions)?;
        if self.items.len() >= MAX_LOCAL_SKILLS {
            return Err(format!(
                "本地技能总数已达上限（{MAX_LOCAL_SKILLS} 个），请先删除不用的技能"
            ));
        }
        if self.count_for(&workspace_root) >= MAX_LOCAL_SKILLS_PER_WORKSPACE {
            return Err(format!(
                "当前工作区的本地技能已达上限（{MAX_LOCAL_SKILLS_PER_WORKSPACE} 个），请先删除不用的技能"
            ));
        }
        if self.name_conflicts(&workspace_root, &name, None) {
            return Err(format!("当前工作区已有名为「{name}」的技能"));
        }
        self.next_id = self.next_id.max(1);
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let now = unix_now();
        self.items.push(LocalSkill {
            id,
            workspace_root,
            name,
            description,
            instructions,
            enabled: true,
            created_at: now,
            updated_at: now,
        });
        self.sort();
        Ok(id)
    }

    pub(super) fn update(
        &mut self,
        id: u64,
        name: &str,
        description: &str,
        instructions: &str,
    ) -> Result<(), String> {
        let Some(existing) = self.items.iter().find(|item| item.id == id) else {
            return Err("这个本地技能已不存在，请刷新后重试".to_owned());
        };
        let workspace_root = existing.workspace_root.clone();
        let (normalized_root, name, description, instructions) =
            Self::validate(&workspace_root, name, description, instructions)?;
        if normalized_root != workspace_root {
            return Err("本地技能所属工作区已变化，请重新打开后再编辑".to_owned());
        }
        if self.name_conflicts(&workspace_root, &name, Some(id)) {
            return Err(format!("当前工作区已有名为「{name}」的技能"));
        }
        let now = unix_now();
        if let Some(existing) = self.items.iter_mut().find(|item| item.id == id) {
            existing.name = name;
            existing.description = description;
            existing.instructions = instructions;
            existing.updated_at = now.max(existing.created_at);
        }
        self.sort();
        Ok(())
    }

    pub(super) fn set_enabled(&mut self, id: u64, enabled: bool) -> bool {
        let Some(entry) = self.items.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        if entry.enabled == enabled {
            return false;
        }
        entry.enabled = enabled;
        true
    }

    pub(super) fn set_enabled_many(&mut self, ids: &[u64], enabled: bool) -> usize {
        let mut changed = 0;
        for item in &mut self.items {
            if ids.contains(&item.id) && item.enabled != enabled {
                item.enabled = enabled;
                changed += 1;
            }
        }
        changed
    }

    pub(super) fn remove_for_undo(&mut self, id: u64) -> Option<LocalSkill> {
        let index = self.items.iter().position(|item| item.id == id)?;
        Some(self.items.remove(index))
    }

    pub(super) fn clear_workspace_for_undo(&mut self, workspace_root: &str) -> Vec<LocalSkill> {
        let root = normalize_workspace_root(workspace_root);
        let mut removed = Vec::new();
        let mut kept = Vec::with_capacity(self.items.len());
        for entry in std::mem::take(&mut self.items) {
            if entry.workspace_root == root {
                removed.push(entry);
            } else {
                kept.push(entry);
            }
        }
        self.items = kept;
        removed
    }

    pub(super) fn restore_removed(&mut self, removed: &[LocalSkill]) -> usize {
        let mut restored = 0;
        for entry in removed {
            if self.items.iter().any(|item| item.id == entry.id) {
                continue;
            }
            if self.items.len() >= MAX_LOCAL_SKILLS
                || self.count_for(&entry.workspace_root) >= MAX_LOCAL_SKILLS_PER_WORKSPACE
            {
                continue;
            }
            self.items.push(entry.clone());
            restored += 1;
        }
        restored
    }

    pub(super) fn prompt_block(&self, workspace_root: &str) -> Option<(String, usize)> {
        let root = normalize_workspace_root(workspace_root);
        if root.is_empty() {
            return None;
        }
        let mut entries = self
            .items
            .iter()
            .filter(|item| item.enabled && item.workspace_root == root);
        let first = entries.next()?;
        let mut block = String::from(
            "\n\n<workspace_skills hint=\"用户在本工作区设置页启用的本地技能；当当前任务与某个技能描述匹配时，先遵循对应技能说明再执行。\">\n",
        );
        let mut count = 0usize;
        let mut chars = 0usize;
        for entry in std::iter::once(first).chain(entries) {
            let mut rendered = format!("<skill name=\"{}\"", escape_attribute(&entry.name));
            let description = entry.description.trim();
            if !description.is_empty() {
                rendered.push_str(&format!(
                    " description=\"{}\"",
                    escape_attribute(description)
                ));
            }
            rendered.push_str(">\n");
            let instructions = entry.instructions.trim();
            if !instructions.is_empty() {
                rendered.push_str(&escape_text(instructions));
                rendered.push('\n');
            }
            rendered.push_str("</skill>\n");
            let rendered_chars = rendered.chars().count();
            if count > 0 && chars.saturating_add(rendered_chars) > MAX_LOCAL_SKILLS_PROMPT_CHARS {
                break;
            }
            chars = chars.saturating_add(rendered_chars);
            block.push_str(&rendered);
            count += 1;
        }
        block.push_str("</workspace_skills>");
        Some((block, count))
    }

    pub(super) fn export_pack(&self, workspace_root: &str) -> Result<String, String> {
        let root = normalize_workspace_root(workspace_root);
        if root.is_empty() {
            return Err("当前没有打开工作区，无法导出本地技能".to_owned());
        }
        let pack = LocalSkillPack {
            format: LOCAL_SKILL_PACK_FORMAT.to_owned(),
            version: LOCAL_SKILL_PACK_VERSION,
            skills: self
                .for_workspace(&root)
                .map(|item| LocalSkillTransfer {
                    name: item.name.clone(),
                    description: item.description.clone(),
                    instructions: item.instructions.clone(),
                    enabled: item.enabled,
                })
                .collect(),
        };
        if pack.skills.is_empty() {
            return Err("当前工作区没有可导出的本地技能".to_owned());
        }
        let mut encoded = serde_json::to_string_pretty(&pack)
            .map_err(|error| format!("无法序列化技能包：{error}"))?;
        encoded.push('\n');
        if encoded.len() > MAX_LOCAL_SKILL_PACK_BYTES {
            return Err(format!(
                "技能包超过 {} MiB 上限，请减少技能数量或说明长度",
                MAX_LOCAL_SKILL_PACK_BYTES / (1024 * 1024)
            ));
        }
        Ok(encoded)
    }

    pub(super) fn import_pack(
        &mut self,
        workspace_root: &str,
        encoded: &str,
    ) -> Result<LocalSkillImportSummary, String> {
        let root = normalize_workspace_root(workspace_root);
        if root.is_empty() {
            return Err("当前没有打开工作区，无法导入本地技能".to_owned());
        }
        if encoded.len() > MAX_LOCAL_SKILL_PACK_BYTES {
            return Err(format!(
                "技能包超过 {} MiB 上限",
                MAX_LOCAL_SKILL_PACK_BYTES / (1024 * 1024)
            ));
        }
        let pack = serde_json::from_str::<LocalSkillPack>(encoded)
            .map_err(|error| format!("技能包不是有效的 JSON 或字段格式不正确：{error}"))?;
        if pack.format != LOCAL_SKILL_PACK_FORMAT {
            return Err("不是 DevEco Code 本地技能包".to_owned());
        }
        if pack.version != LOCAL_SKILL_PACK_VERSION {
            return Err(format!(
                "不支持的技能包版本 {}，当前仅支持版本 {}",
                pack.version, LOCAL_SKILL_PACK_VERSION
            ));
        }
        if pack.skills.is_empty() {
            return Err("技能包中没有任何技能".to_owned());
        }
        if pack.skills.len() > MAX_LOCAL_SKILLS {
            return Err(format!(
                "技能包最多包含 {MAX_LOCAL_SKILLS} 个技能，当前有 {} 个",
                pack.skills.len()
            ));
        }

        let mut used_names = self
            .items
            .iter()
            .filter(|item| item.workspace_root == root)
            .map(|item| item.name.to_lowercase())
            .collect::<std::collections::HashSet<_>>();
        let mut summary = LocalSkillImportSummary::default();
        for (index, transfer) in pack.skills.iter().enumerate() {
            let Ok((_, name, description, instructions)) = Self::validate(
                &root,
                &transfer.name,
                &transfer.description,
                &transfer.instructions,
            ) else {
                summary.skipped += 1;
                continue;
            };
            let candidate = unique_imported_name(&name, &used_names);
            match self.add(&root, &candidate, &description, &instructions) {
                Ok(id) => {
                    if !transfer.enabled {
                        self.set_enabled(id, false);
                    }
                    used_names.insert(candidate.to_lowercase());
                    if candidate != name {
                        summary.renamed += 1;
                    }
                    summary.added += 1;
                }
                Err(_) => {
                    summary.skipped += pack.skills.len().saturating_sub(index);
                    break;
                }
            }
        }
        Ok(summary)
    }

    pub(super) fn save(&self) -> Result<(), String> {
        let Some(path) = self.path.as_deref() else {
            return Ok(());
        };
        let file = LocalSkillFile {
            version: LOCAL_SKILL_VERSION,
            next_id: self.next_id.max(1),
            items: self.items.clone(),
        };
        save_local_skill_file(path, &file)
    }
}

fn unique_imported_name(base: &str, used_names: &std::collections::HashSet<String>) -> String {
    if !used_names.contains(&base.to_lowercase()) {
        return base.to_owned();
    }
    for sequence in 2usize..=usize::MAX {
        let suffix = format!("-{sequence}");
        let base_limit = MAX_LOCAL_SKILL_NAME_CHARS.saturating_sub(suffix.chars().count());
        let mut candidate = base.chars().take(base_limit).collect::<String>();
        candidate.push_str(&suffix);
        if !used_names.contains(&candidate.to_lowercase()) {
            return candidate;
        }
    }
    base.to_owned()
}

pub(super) fn read_local_skill_pack(path: &Path) -> Result<String, String> {
    let metadata = fs::metadata(path)
        .map_err(|error| format!("无法读取技能包 {}：{error}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!("不是可导入的技能包文件：{}", path.display()));
    }
    if metadata.len() > MAX_LOCAL_SKILL_PACK_BYTES as u64 {
        return Err(format!(
            "技能包超过 {} MiB 上限",
            MAX_LOCAL_SKILL_PACK_BYTES / (1024 * 1024)
        ));
    }
    fs::read_to_string(path).map_err(|error| format!("无法读取技能包 {}：{error}", path.display()))
}

fn save_local_skill_file(path: &Path, file: &LocalSkillFile) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| format!("技能存储路径无效: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("无法创建技能存储目录 {}: {error}", parent.display()))?;
    let mut encoded =
        serde_json::to_string_pretty(file).map_err(|error| format!("无法序列化技能: {error}"))?;
    encoded.push('\n');
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".local-skills-{}-{nonce}-{sequence}.tmp",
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
        .map_err(|error| format!("无法创建临时技能文件 {}: {error}", temporary.display()))?;
    if let Err(error) = handle
        .write_all(encoded.as_bytes())
        .and_then(|()| handle.sync_all())
    {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "无法写入临时技能文件 {}: {error}",
            temporary.display()
        ));
    }
    drop(handle);
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path)
            .map_err(|error| format!("无法替换技能文件 {}: {error}", path.display()))?;
    }
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("无法安装技能文件 {}: {error}", path.display())
    })
}

fn escape_attribute(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escape_text(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn temporary_directory(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = env::temp_dir().join(format!(
            "deveco-local-skills-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn skills_are_scoped_sorted_and_exposed_in_prompt_blocks() {
        let mut store = LocalSkillStore::default();
        let first = store
            .add(
                "/tmp/alpha",
                "review",
                "审查改动",
                "逐条检查边界条件与回归风险。",
            )
            .unwrap();
        let second = store
            .add("/tmp/alpha", "发布检查", "", "运行测试并核对变更记录。")
            .unwrap();
        store
            .add("/tmp/beta", "other", "其他项目", "不应出现在 alpha")
            .unwrap();
        assert_eq!(store.count_for("/tmp/alpha"), 2);
        assert_eq!(store.count_for("/tmp/beta"), 1);
        let (block, count) = store.prompt_block("/tmp/alpha").unwrap();
        assert_eq!(count, 2);
        assert!(block.contains("name=\"review\""));
        assert!(block.contains("name=\"发布检查\""));
        assert!(block.contains("逐条检查边界条件与回归风险。"));
        assert!(!block.contains("不应出现在 alpha"));
        assert!(block.find("发布检查").unwrap() < block.find("review").unwrap());
        assert_ne!(first, second);
    }

    #[test]
    fn prompt_block_injects_only_enabled_skills_for_the_workspace() {
        let mut store = LocalSkillStore::default();
        store
            .add(
                "/tmp/alpha",
                "review-audit",
                "检查 <边界>",
                "逐条检查 <tag> 与回归风险。",
            )
            .unwrap();
        let disabled = store
            .add("/tmp/alpha", "paused", "停用", "不应注入")
            .unwrap();
        store.set_enabled(disabled, false);
        store
            .add("/tmp/beta", "other", "其他项目", "不应跨工作区注入")
            .unwrap();

        let (block, count) = store.prompt_block("/tmp/alpha").unwrap();
        assert_eq!(count, 1);
        assert!(block.contains("<workspace_skills hint="));
        assert!(block.contains("name=\"review-audit\""));
        assert!(block.contains("description=\"检查 &lt;边界&gt;\""));
        assert!(block.contains("逐条检查 &lt;tag&gt; 与回归风险。"));
        assert!(!block.contains("不应注入"));
        assert!(!block.contains("不应跨工作区注入"));
        assert!(block.ends_with("</workspace_skills>"));
        assert!(store.prompt_block("/tmp/beta").is_some());
        assert!(store.prompt_block("  ").is_none());
    }

    #[test]
    fn validates_fields_and_rejects_duplicate_names_case_insensitively() {
        let mut store = LocalSkillStore::default();
        assert!(
            store
                .add("", "review", "", "说明")
                .unwrap_err()
                .contains("工作区")
        );
        assert!(
            store
                .add("/tmp/a", "", "", "说明")
                .unwrap_err()
                .contains("名称不能为空")
        );
        assert!(
            store
                .add("/tmp/a", "bad name", "", "说明")
                .unwrap_err()
                .contains("不能包含空格")
        );
        assert!(
            store
                .add("/tmp/a", "review", "", "  ")
                .unwrap_err()
                .contains("说明不能为空")
        );
        assert!(
            store
                .add(
                    "/tmp/a",
                    "review",
                    "",
                    &"字".repeat(MAX_LOCAL_SKILL_INSTRUCTIONS_CHARS + 1)
                )
                .unwrap_err()
                .contains("不能超过")
        );
        let id = store.add("/tmp/a", "Review", "", "说明").unwrap();
        assert!(
            store
                .add("/tmp/a", "review", "", "说明")
                .unwrap_err()
                .contains("已有")
        );
        assert!(store.add("/tmp/a", "review-2", "", "说明").is_ok());
        assert!(store.add("/tmp/b", "review", "", "说明").is_ok());
        assert!(
            store
                .update(id, "REVIEW-2", "", "说明")
                .unwrap_err()
                .contains("已有")
        );
    }

    #[test]
    fn update_toggle_remove_and_clear_preserve_other_workspaces() {
        let mut store = LocalSkillStore::default();
        let alpha = store
            .add("/tmp/alpha", "review", "审查", "检查改动")
            .unwrap();
        let beta = store.add("/tmp/beta", "other", "其他", "保留").unwrap();
        store
            .update(alpha, "review", "严格审查", "检查边界与回归")
            .unwrap();
        assert_eq!(store.get(alpha).unwrap().description, "严格审查");
        assert!(store.set_enabled(alpha, false));
        assert!(!store.set_enabled(alpha, false));
        assert!(store.prompt_block("/tmp/alpha").is_none());
        assert!(store.set_enabled(alpha, true));
        assert_eq!(store.prompt_block("/tmp/alpha").unwrap().1, 1);
        assert!(store.update(999, "missing", "", "说明").is_err());
        let removed = store.remove_for_undo(beta).unwrap();
        assert_eq!(removed.name, "other");
        assert!(store.remove_for_undo(beta).is_none());
        store.add("/tmp/alpha", "second", "", "再一个技能").unwrap();
        assert_eq!(store.clear_workspace_for_undo("/tmp/alpha").len(), 2);
        assert_eq!(store.count_for("/tmp/alpha"), 0);
    }

    #[test]
    fn enforces_per_workspace_and_total_capacity() {
        let mut store = LocalSkillStore::default();
        for index in 0..MAX_LOCAL_SKILLS_PER_WORKSPACE {
            store
                .add("/tmp/a", &format!("skill-{index}"), "", "说明")
                .unwrap();
        }
        assert!(
            store
                .add("/tmp/a", "overflow", "", "说明")
                .unwrap_err()
                .contains("上限")
        );
        let mut total = LocalSkillStore::default();
        for workspace in 0..4 {
            for index in 0..MAX_LOCAL_SKILLS_PER_WORKSPACE {
                total
                    .add(
                        &format!("/tmp/w{workspace}"),
                        &format!("skill-{index}"),
                        "",
                        "说明",
                    )
                    .unwrap();
            }
        }
        assert_eq!(total.len(), MAX_LOCAL_SKILLS);
        assert!(
            total
                .add("/tmp/overflow", "skill", "", "说明")
                .unwrap_err()
                .contains("总数已达上限")
        );
    }

    #[test]
    fn normalization_drops_invalid_entries_repairs_ids_and_deduplicates_names() {
        let file = LocalSkillFile {
            version: LOCAL_SKILL_VERSION,
            next_id: 2,
            items: vec![
                LocalSkill {
                    id: 0,
                    workspace_root: " ".to_owned(),
                    name: "orphan".to_owned(),
                    instructions: "丢弃".to_owned(),
                    ..LocalSkill::default()
                },
                LocalSkill {
                    id: 1,
                    workspace_root: "/tmp/alpha".to_owned(),
                    name: "bad name".to_owned(),
                    instructions: "丢弃".to_owned(),
                    ..LocalSkill::default()
                },
                LocalSkill {
                    id: 1,
                    workspace_root: "/tmp/alpha".to_owned(),
                    name: "review".to_owned(),
                    instructions: format!(
                        "  {}\n第二行  ",
                        "长".repeat(MAX_LOCAL_SKILL_INSTRUCTIONS_CHARS + 20)
                    ),
                    ..LocalSkill::default()
                },
                LocalSkill {
                    id: 1,
                    workspace_root: "/tmp/alpha".to_owned(),
                    name: "REVIEW".to_owned(),
                    instructions: "重复名称".to_owned(),
                    ..LocalSkill::default()
                },
            ],
        };
        let directory = temporary_directory("normalize");
        let path = directory.join("local-skills.json");
        fs::write(&path, serde_json::to_string_pretty(&file).unwrap()).unwrap();
        let store = LocalSkillStore::load(path);
        assert_eq!(store.len(), 1);
        let entry = store.items.first().unwrap();
        assert_eq!(
            entry.instructions.chars().count(),
            MAX_LOCAL_SKILL_INSTRUCTIONS_CHARS
        );
        assert!(entry.description.starts_with('长'));
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn save_and_load_round_trip_and_fallbacks() {
        let directory = temporary_directory("roundtrip");
        let path = directory.join("local-skills.json");
        let mut store = LocalSkillStore::load(path.clone());
        let alpha = store
            .add("/tmp/alpha", "review", "审查改动", "检查边界条件")
            .unwrap();
        let beta = store
            .add("/tmp/beta", "release", "", "运行完整测试")
            .unwrap();
        store.set_enabled(beta, false);
        store.save().unwrap();
        let reloaded = LocalSkillStore::load(path.clone());
        assert_eq!(reloaded.len(), 2);
        assert_eq!(reloaded.get(alpha).unwrap().name, "review");
        assert!(!reloaded.get(beta).unwrap().enabled);
        assert!(reloaded.prompt_block("/tmp/beta").is_none());
        fs::write(&path, "{not json").unwrap();
        assert_eq!(LocalSkillStore::load(path.clone()).len(), 0);
        fs::write(&path, "{\"version\":999,\"next_id\":1,\"items\":[]}").unwrap();
        assert_eq!(LocalSkillStore::load(path.clone()).len(), 0);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn search_requires_every_term_across_name_description_and_instructions() {
        let mut store = LocalSkillStore::default();
        let id = store
            .add(
                "/tmp/alpha",
                "api-review",
                "边界与回归",
                "检查 API 错误处理\n保留响应上下文",
            )
            .unwrap();
        let skill = store.get(id).unwrap();
        assert!(skill.matches_query(""));
        assert!(skill.matches_query("  "));
        assert!(skill.matches_query("review 回归"));
        assert!(skill.matches_query("API 响应"));
        assert!(!skill.matches_query("review 缺失"));
        assert!(LocalSkillFilter::All.matches(true));
        assert!(LocalSkillFilter::Enabled.matches(true));
        assert!(!LocalSkillFilter::Enabled.matches(false));
        assert!(LocalSkillFilter::Disabled.matches(false));
    }

    #[test]
    fn batch_enable_changes_only_existing_requested_skills() {
        let mut store = LocalSkillStore::default();
        let first = store.add("/tmp/alpha", "first", "", "说明").unwrap();
        let second = store.add("/tmp/alpha", "second", "", "说明").unwrap();
        let other = store.add("/tmp/beta", "other", "", "说明").unwrap();
        assert_eq!(store.set_enabled_many(&[first, 999], false), 1);
        assert!(!store.get(first).unwrap().enabled);
        assert!(store.get(second).unwrap().enabled);
        assert!(store.get(other).unwrap().enabled);
        assert_eq!(store.set_enabled_many(&[first, second], true), 1);
        assert!(store.get(first).unwrap().enabled);
        assert_eq!(store.set_enabled_many(&[first, second], true), 0);
    }

    #[test]
    fn portable_pack_round_trips_without_workspace_paths_and_renames_conflicts() {
        let mut source = LocalSkillStore::default();
        source
            .add("/tmp/alpha", "Review", "审查改动", "检查边界条件")
            .unwrap();
        let release = source
            .add("/tmp/alpha", "release", "", "运行完整测试")
            .unwrap();
        source.set_enabled(release, false);
        source.add("/tmp/other", "private", "", "不应导出").unwrap();

        let encoded = source.export_pack("/tmp/alpha").unwrap();
        assert!(encoded.contains(LOCAL_SKILL_PACK_FORMAT));
        assert!(!encoded.contains("/tmp/alpha"));
        assert!(!encoded.contains("/tmp/other"));
        assert!(!encoded.contains("workspace_root"));
        assert!(!encoded.contains("private"));

        let directory = temporary_directory("portable-pack");
        let path = directory.join("local-skills.json");
        let mut target = LocalSkillStore::load(path.clone());
        target
            .add("/tmp/beta", "review", "已有技能", "不要覆盖")
            .unwrap();
        let summary = target.import_pack("/tmp/beta", &encoded).unwrap();
        assert_eq!(
            summary,
            LocalSkillImportSummary {
                added: 2,
                renamed: 1,
                skipped: 0,
            }
        );
        assert_eq!(target.count_for("/tmp/beta"), 3);
        assert_eq!(target.count_for("/tmp/alpha"), 0);
        let renamed = target
            .for_workspace("/tmp/beta")
            .find(|skill| skill.name == "Review-2")
            .unwrap();
        assert_eq!(renamed.instructions, "检查边界条件");
        let disabled = target
            .for_workspace("/tmp/beta")
            .find(|skill| skill.name == "release")
            .unwrap();
        assert!(!disabled.enabled);
        target.save().unwrap();
        let reloaded = LocalSkillStore::load(path);
        assert_eq!(reloaded.count_for("/tmp/beta"), 3);
        assert!(
            !reloaded
                .for_workspace("/tmp/beta")
                .find(|skill| skill.name == "release")
                .unwrap()
                .enabled
        );
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn import_validates_pack_metadata_and_skips_invalid_or_overflow_entries() {
        let mut store = LocalSkillStore::default();
        let wrong_format = r#"{"format":"other","version":1,"skills":[]}"#;
        assert!(
            store
                .import_pack("/tmp/alpha", wrong_format)
                .unwrap_err()
                .contains("不是 DevEco Code")
        );
        let wrong_version = r#"{"format":"deveco-rune-local-skills","version":2,"skills":[]}"#;
        assert!(
            store
                .import_pack("/tmp/alpha", wrong_version)
                .unwrap_err()
                .contains("不支持的技能包版本")
        );
        let empty = r#"{"format":"deveco-rune-local-skills","version":1,"skills":[]}"#;
        assert!(
            store
                .import_pack("/tmp/alpha", empty)
                .unwrap_err()
                .contains("没有任何技能")
        );
        let pack = r#"{
            "format": "deveco-rune-local-skills",
            "version": 1,
            "skills": [
                {"name": "valid", "instructions": "缺少 enabled 时默认启用"},
                {"name": "bad name", "instructions": "非法名称"},
                {"name": "blank", "instructions": "   "}
            ]
        }"#;
        let summary = store.import_pack("/tmp/alpha", pack).unwrap();
        assert_eq!(
            summary,
            LocalSkillImportSummary {
                added: 1,
                renamed: 0,
                skipped: 2,
            }
        );
        assert!(store.for_workspace("/tmp/alpha").next().unwrap().enabled);

        let mut full = LocalSkillStore::default();
        for index in 0..MAX_LOCAL_SKILLS_PER_WORKSPACE {
            full.add("/tmp/full", &format!("existing-{index}"), "", "说明")
                .unwrap();
        }
        let one = r#"{
            "format": "deveco-rune-local-skills",
            "version": 1,
            "skills": [{"name": "overflow", "instructions": "超过工作区上限"}]
        }"#;
        let summary = full.import_pack("/tmp/full", one).unwrap();
        assert_eq!(summary.added, 0);
        assert_eq!(summary.skipped, 1);
    }

    #[test]
    fn undo_restores_deleted_and_cleared_skills_within_capacity() {
        let mut store = LocalSkillStore::default();
        let review = store
            .add("/tmp/alpha", "review", "严格审查", "检查边界与回归")
            .unwrap();
        let deploy = store
            .add("/tmp/alpha", "deploy", "发布检查", "核对签名与公证")
            .unwrap();
        let other = store
            .add("/tmp/beta", "other", "", "另一个工作区的技能")
            .unwrap();

        let removed = store.remove_for_undo(review).unwrap();
        let pending = PendingSkillUndo::new(vec![removed.clone()], Instant::now(), 10.0);
        assert_eq!(pending.summary, "已删除本地技能「review」");
        assert_eq!(pending.undo_notice, "已恢复本地技能");
        assert!(store.get(review).is_none());
        assert_eq!(store.restore_removed(std::slice::from_ref(&removed)), 1);
        assert_eq!(store.get(review).unwrap().instructions, "检查边界与回归");
        assert_eq!(store.restore_removed(&[removed]), 0);

        let cleared = store.clear_workspace_for_undo("/tmp/alpha");
        let pending = PendingSkillUndo::new(cleared.clone(), Instant::now(), 10.0);
        assert_eq!(pending.summary, "已清空 2 个本地技能");
        assert_eq!(pending.undo_notice, "已恢复 2 个本地技能");
        assert_eq!(cleared.len(), 2);
        assert!(store.get(review).is_none());
        assert!(store.get(deploy).is_none());
        assert!(store.get(other).is_some());
        assert_eq!(store.restore_removed(&cleared), 2);
        assert!(store.get(review).is_some());
        assert!(store.get(deploy).is_some());
        assert_eq!(store.count_for("/tmp/alpha"), 2);

        let _ = store.clear_workspace_for_undo("/tmp/alpha");
        for index in 0..MAX_LOCAL_SKILLS_PER_WORKSPACE {
            store
                .add("/tmp/alpha", &format!("fill-{index}"), "", "填满工作区")
                .unwrap();
        }
        let snapshot = store
            .for_workspace("/tmp/alpha")
            .map(|item| item.id)
            .collect::<Vec<_>>();
        let mut removed = Vec::new();
        for id in snapshot.into_iter().take(2) {
            removed.push(store.remove_for_undo(id).unwrap());
        }
        for index in 0..2 {
            store
                .add("/tmp/alpha", &format!("again-{index}"), "", "补位")
                .unwrap();
        }
        assert_eq!(store.restore_removed(&removed), 0);
    }

    #[test]
    fn pending_skill_undo_truncates_long_names_and_expires() {
        let long = LocalSkill {
            name: "a-very-long-skill-name-that-overflows".to_owned(),
            ..LocalSkill::default()
        };
        let now = Instant::now();
        let pending = PendingSkillUndo::new(vec![long], now, 50.0);
        assert!(pending.summary.starts_with("已删除本地技能「"));
        assert!(pending.summary.ends_with("…」"));
        assert!(!pending.is_expired(now));
        assert!(pending.is_expired(now + SKILL_UNDO_DURATION));
        assert_eq!(pending.expires_unix, 50.0 + SKILL_UNDO_SECONDS as f64);
    }
}
