use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub(super) const MAX_AUTOMATIONS: usize = 50;
const MAX_AUTOMATIONS_PER_WORKSPACE: usize = 20;
pub(super) const MAX_AUTOMATION_NAME_CHARS: usize = 80;
pub(super) const MAX_AUTOMATION_PROMPT_CHARS: usize = 6000;
pub(super) const MAX_AUTOMATION_ERROR_CHARS: usize = 300;
const MIN_INTERVAL_MINUTES: u64 = 1;
const MAX_INTERVAL_MINUTES: u64 = 365 * 24 * 60;
const AUTOMATION_VERSION: u32 = 1;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);
pub(super) const AUTOMATION_UNDO_SECONDS: u64 = 8;
pub(super) const AUTOMATION_UNDO_DURATION: Duration = Duration::from_secs(AUTOMATION_UNDO_SECONDS);
const AUTOMATION_REMOVED_MID_RUN_ERROR: &str = "定时任务在运行中被删除，已中断";

#[derive(Debug)]
pub(super) struct PendingAutomationUndo {
    pub(super) workspace_root: String,
    pub(super) removed: Vec<Automation>,
    pub(super) summary: String,
    pub(super) detail: String,
    pub(super) undo_notice: String,
    pub(super) expires_at: Instant,
    pub(super) expires_unix: f64,
}

impl PendingAutomationUndo {
    pub(super) fn new(
        workspace_root: String,
        removed: Vec<Automation>,
        summary: String,
        detail: String,
        undo_notice: String,
        now: Instant,
        clock: f64,
    ) -> Self {
        Self {
            workspace_root,
            removed,
            summary,
            detail,
            undo_notice,
            expires_at: now + AUTOMATION_UNDO_DURATION,
            expires_unix: clock + AUTOMATION_UNDO_SECONDS as f64,
        }
    }

    pub(super) fn is_expired(&self, now: Instant) -> bool {
        now >= self.expires_at
    }

    pub(super) fn remaining(&self, now: Instant) -> Duration {
        self.expires_at.saturating_duration_since(now)
    }
}

pub(super) fn unix_clock() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |duration| duration.as_secs_f64())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum AutomationSchedule {
    Interval { every_minutes: u64 },
    Daily { hour: u8, minute: u8 },
    Weekly { weekday: u8, hour: u8, minute: u8 },
}

impl Default for AutomationSchedule {
    fn default() -> Self {
        Self::Interval { every_minutes: 60 }
    }
}

impl AutomationSchedule {
    pub(super) fn normalized(self) -> Option<Self> {
        match self {
            Self::Interval { every_minutes }
                if (MIN_INTERVAL_MINUTES..=MAX_INTERVAL_MINUTES).contains(&every_minutes) =>
            {
                Some(self)
            }
            Self::Daily { hour, minute } if hour < 24 && minute < 60 => Some(self),
            Self::Weekly {
                weekday,
                hour,
                minute,
            } if weekday < 7 && hour < 24 && minute < 60 => Some(self),
            _ => None,
        }
    }

    pub(super) fn label(self) -> String {
        match self {
            Self::Interval { every_minutes } => {
                if every_minutes % (24 * 60) == 0 {
                    format!("每 {} 天", every_minutes / (24 * 60))
                } else if every_minutes % 60 == 0 {
                    format!("每 {} 小时", every_minutes / 60)
                } else {
                    format!("每 {every_minutes} 分钟")
                }
            }
            Self::Daily { hour, minute } => format!("每天 {hour:02}:{minute:02}"),
            Self::Weekly {
                weekday,
                hour,
                minute,
            } => format!("每{} {hour:02}:{minute:02}", weekday_label(weekday)),
        }
    }

    pub(super) fn next_run_after(self, after: u64) -> u64 {
        match self {
            Self::Interval { every_minutes } => {
                after.saturating_add(every_minutes.saturating_mul(60))
            }
            Self::Daily { hour, minute } => next_wall_clock_run(after, hour, minute, None),
            Self::Weekly {
                weekday,
                hour,
                minute,
            } => next_wall_clock_run(after, hour, minute, Some(weekday)),
        }
    }
}

pub(super) fn weekday_label(weekday: u8) -> &'static str {
    match weekday {
        0 => "周一",
        1 => "周二",
        2 => "周三",
        3 => "周四",
        4 => "周五",
        5 => "周六",
        _ => "周日",
    }
}

#[cfg(unix)]
fn next_wall_clock_run(after: u64, hour: u8, minute: u8, weekday: Option<u8>) -> u64 {
    let Ok(raw_after) = libc::time_t::try_from(after) else {
        return after.saturating_add(24 * 60 * 60);
    };
    let mut base = unsafe { std::mem::zeroed::<libc::tm>() };
    if unsafe { libc::localtime_r(&raw_after, &mut base) }.is_null() {
        return after.saturating_add(24 * 60 * 60);
    }
    for day_offset in 0..=14 {
        let mut candidate = unsafe { std::mem::zeroed::<libc::tm>() };
        candidate.tm_year = base.tm_year;
        candidate.tm_mon = base.tm_mon;
        candidate.tm_mday = base.tm_mday.saturating_add(day_offset);
        candidate.tm_hour = i32::from(hour);
        candidate.tm_min = i32::from(minute);
        candidate.tm_sec = 0;
        candidate.tm_isdst = -1;
        let timestamp = unsafe { libc::mktime(&mut candidate) };
        if timestamp < 0 {
            continue;
        }
        let timestamp = timestamp as u64;
        let weekday_matches =
            weekday.is_none_or(|weekday| candidate.tm_wday == i32::from((weekday + 1) % 7));
        if weekday_matches && timestamp > after {
            return timestamp;
        }
    }
    after.saturating_add(24 * 60 * 60)
}

#[cfg(not(unix))]
fn next_wall_clock_run(after: u64, hour: u8, minute: u8, weekday: Option<u8>) -> u64 {
    let day = after / 86_400;
    let time_of_day = u64::from(hour) * 3_600 + u64::from(minute) * 60;
    for offset in 0..=14 {
        let candidate_day = day.saturating_add(offset);
        let weekday_matches = weekday.is_none_or(|expected| {
            let epoch_day = i64::try_from(candidate_day).unwrap_or(0);
            let days_since_monday = (epoch_day + 3).rem_euclid(7) as u8;
            days_since_monday == expected
        });
        if !weekday_matches {
            continue;
        }
        let candidate = candidate_day
            .saturating_mul(86_400)
            .saturating_add(time_of_day);
        if candidate > after {
            return candidate;
        }
    }
    after.saturating_add(24 * 60 * 60)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum AutomationRunStatus {
    #[default]
    Never,
    Waiting,
    Running,
    Succeeded,
    Failed,
}

impl AutomationRunStatus {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Never => "尚未运行",
            Self::Waiting => "等待空闲",
            Self::Running => "运行中",
            Self::Succeeded => "上次已完成",
            Self::Failed => "上次失败",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum AutomationScheduleMode {
    #[default]
    Interval,
    Daily,
    Weekly,
}

pub(super) fn parse_interval_minutes(text: &str) -> Result<u64, String> {
    let minutes = text
        .trim()
        .parse::<u64>()
        .map_err(|_| "间隔必须是整数分钟".to_owned())?;
    if !(MIN_INTERVAL_MINUTES..=MAX_INTERVAL_MINUTES).contains(&minutes) {
        return Err(format!(
            "间隔需在 {MIN_INTERVAL_MINUTES} 到 {MAX_INTERVAL_MINUTES} 分钟之间"
        ));
    }
    Ok(minutes)
}

pub(super) fn parse_clock_time(text: &str) -> Result<(u8, u8), String> {
    let text = text.trim();
    let (hour, minute) = text
        .split_once(':')
        .ok_or_else(|| "时间格式应为 HH:MM，例如 09:30".to_owned())?;
    if hour.is_empty()
        || hour.len() > 2
        || minute.len() != 2
        || !hour.chars().all(|character| character.is_ascii_digit())
        || !minute.chars().all(|character| character.is_ascii_digit())
    {
        return Err("时间格式应为 HH:MM，例如 09:30".to_owned());
    }
    let hour = hour
        .parse::<u8>()
        .map_err(|_| "时间中的小时无效".to_owned())?;
    let minute = minute
        .parse::<u8>()
        .map_err(|_| "时间中的分钟无效".to_owned())?;
    if hour > 23 || minute > 59 {
        return Err("时间需在 00:00 到 23:59 之间".to_owned());
    }
    Ok((hour, minute))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Automation {
    pub id: u64,
    pub workspace_root: String,
    pub name: String,
    pub prompt: String,
    pub enabled: bool,
    pub schedule: AutomationSchedule,
    pub created_at: u64,
    pub updated_at: u64,
    pub next_run_at: Option<u64>,
    pub last_run_at: Option<u64>,
    pub last_finished_at: Option<u64>,
    pub last_status: AutomationRunStatus,
    pub last_error: Option<String>,
    pub run_count: u64,
}

impl Default for Automation {
    fn default() -> Self {
        Self {
            id: 0,
            workspace_root: String::new(),
            name: String::new(),
            prompt: String::new(),
            enabled: true,
            schedule: AutomationSchedule::default(),
            created_at: 0,
            updated_at: 0,
            next_run_at: None,
            last_run_at: None,
            last_finished_at: None,
            last_status: AutomationRunStatus::Never,
            last_error: None,
            run_count: 0,
        }
    }
}

impl Automation {
    fn settled_for_undo(&self, now: u64) -> Self {
        let mut entry = self.clone();
        if matches!(
            entry.last_status,
            AutomationRunStatus::Running | AutomationRunStatus::Waiting
        ) {
            entry.last_status = AutomationRunStatus::Failed;
            entry.last_finished_at = Some(now);
            entry.last_error = Some(AUTOMATION_REMOVED_MID_RUN_ERROR.to_owned());
        }
        entry
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct AutomationFile {
    version: u32,
    next_id: u64,
    items: Vec<Automation>,
}

impl Default for AutomationFile {
    fn default() -> Self {
        Self {
            version: AUTOMATION_VERSION,
            next_id: 1,
            items: Vec::new(),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct AutomationStore {
    items: Vec<Automation>,
    next_id: u64,
    path: Option<PathBuf>,
}

pub(super) fn default_automations_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("DEVECO_RUNE_AUTOMATIONS_PATH") {
        if path.is_empty() {
            return Err("DEVECO_RUNE_AUTOMATIONS_PATH 不能为空".to_owned());
        }
        return Ok(PathBuf::from(path));
    }
    let session_path = deveco_core::user_session_path()?;
    Ok(session_path.with_file_name("automations.json"))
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

fn summarize_error(error: &str) -> String {
    let collapsed = error.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return "未知错误".to_owned();
    }
    truncate_chars(&collapsed, MAX_AUTOMATION_ERROR_CHARS)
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

impl AutomationStore {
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
            .and_then(|text| serde_json::from_str::<AutomationFile>(&text).ok())
            .filter(|file| file.version == AUTOMATION_VERSION);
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
        let now = unix_now();
        let mut seen = std::collections::HashSet::new();
        let mut per_workspace = std::collections::HashMap::new();
        let mut items = Vec::new();
        for mut item in self.items.drain(..) {
            item.workspace_root = normalize_workspace_root(&item.workspace_root);
            item.name = item.name.split_whitespace().collect::<Vec<_>>().join(" ");
            item.prompt = item.prompt.trim().to_owned();
            let Some(schedule) = item.schedule.normalized() else {
                continue;
            };
            if item.workspace_root.is_empty()
                || item.name.is_empty()
                || item.prompt.is_empty()
                || item.name.chars().count() > MAX_AUTOMATION_NAME_CHARS
                || item.prompt.chars().count() > MAX_AUTOMATION_PROMPT_CHARS
                || items.len() >= MAX_AUTOMATIONS
            {
                continue;
            }
            let count = per_workspace
                .entry(item.workspace_root.clone())
                .or_insert(0usize);
            if *count >= MAX_AUTOMATIONS_PER_WORKSPACE {
                continue;
            }
            *count += 1;
            item.schedule = schedule;
            if item.id == 0 || !seen.insert(item.id) {
                item.id = self.next_id.max(1);
                self.next_id = item.id.saturating_add(1);
                seen.insert(item.id);
            } else {
                self.next_id = self.next_id.max(item.id.saturating_add(1));
            }
            if item.enabled && item.next_run_at.is_none_or(|next| next == 0) {
                item.next_run_at = Some(item.schedule.next_run_after(now));
            }
            if item.last_status == AutomationRunStatus::Running {
                item.last_status = AutomationRunStatus::Failed;
                item.last_finished_at = Some(now);
                item.last_error = Some("上次运行未完成，客户端可能已退出或任务被中断".to_owned());
            }
            item.last_error = item.last_error.as_deref().map(summarize_error);
            items.push(item);
        }
        self.next_id = self.next_id.max(1);
        self.items = items;
        self.sort();
        self
    }

    fn sort(&mut self) {
        self.items.sort_by(|left, right| {
            right
                .enabled
                .cmp(&left.enabled)
                .then_with(|| {
                    left.next_run_at
                        .unwrap_or(u64::MAX)
                        .cmp(&right.next_run_at.unwrap_or(u64::MAX))
                })
                .then_with(|| right.updated_at.cmp(&left.updated_at))
                .then_with(|| right.id.cmp(&left.id))
        });
    }

    fn validate(
        workspace_root: &str,
        name: &str,
        prompt: &str,
        schedule: AutomationSchedule,
    ) -> Result<(String, String, AutomationSchedule), String> {
        if workspace_root.trim().is_empty() {
            return Err("当前没有打开工作区，无法保存定时任务".to_owned());
        }
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() {
            return Err("请填写任务名称".to_owned());
        }
        if name.chars().count() > MAX_AUTOMATION_NAME_CHARS {
            return Err(format!(
                "任务名称不能超过 {MAX_AUTOMATION_NAME_CHARS} 个字符"
            ));
        }
        let prompt = prompt.trim();
        if prompt.is_empty() {
            return Err("请填写要执行的任务提示词".to_owned());
        }
        if prompt.chars().count() > MAX_AUTOMATION_PROMPT_CHARS {
            return Err(format!(
                "任务提示词不能超过 {MAX_AUTOMATION_PROMPT_CHARS} 个字符"
            ));
        }
        let schedule = schedule
            .normalized()
            .ok_or_else(|| "调度周期无效，请检查间隔或时间".to_owned())?;
        Ok((name, prompt.to_owned(), schedule))
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.items.len()
    }

    pub(super) fn has_enabled(&self) -> bool {
        self.items.iter().any(|item| item.enabled)
    }

    pub(super) fn for_workspace(&self, workspace_root: &str) -> impl Iterator<Item = &Automation> {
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

    pub(super) fn get(&self, id: u64) -> Option<&Automation> {
        self.items.iter().find(|item| item.id == id)
    }

    pub(super) fn due(&self, now: u64) -> impl Iterator<Item = &Automation> {
        self.items.iter().filter(move |item| {
            item.enabled
                && item.last_status != AutomationRunStatus::Running
                && item.next_run_at.is_some_and(|next| next <= now)
        })
    }

    pub(super) fn add(
        &mut self,
        workspace_root: &str,
        name: &str,
        prompt: &str,
        schedule: AutomationSchedule,
        now: u64,
    ) -> Result<u64, String> {
        let workspace_root = normalize_workspace_root(workspace_root);
        if self.items.len() >= MAX_AUTOMATIONS {
            return Err(format!(
                "定时任务已达上限（{MAX_AUTOMATIONS} 条），请先删除不用的任务"
            ));
        }
        if self.count_for(&workspace_root) >= MAX_AUTOMATIONS_PER_WORKSPACE {
            return Err(format!(
                "当前工作区的定时任务已达上限（{MAX_AUTOMATIONS_PER_WORKSPACE} 条）"
            ));
        }
        let (name, prompt, schedule) = Self::validate(&workspace_root, name, prompt, schedule)?;
        self.next_id = self.next_id.max(1);
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.items.push(Automation {
            id,
            workspace_root,
            name,
            prompt,
            enabled: true,
            schedule,
            created_at: now,
            updated_at: now,
            next_run_at: Some(schedule.next_run_after(now)),
            last_run_at: None,
            last_finished_at: None,
            last_status: AutomationRunStatus::Never,
            last_error: None,
            run_count: 0,
        });
        self.sort();
        Ok(id)
    }

    pub(super) fn update(
        &mut self,
        id: u64,
        name: &str,
        prompt: &str,
        schedule: AutomationSchedule,
        now: u64,
    ) -> Result<(), String> {
        let Some(existing) = self.items.iter().find(|item| item.id == id) else {
            return Err("这条定时任务已不存在，请刷新后重试".to_owned());
        };
        let workspace_root = existing.workspace_root.clone();
        let (name, prompt, schedule) = Self::validate(&workspace_root, name, prompt, schedule)?;
        if let Some(existing) = self.items.iter_mut().find(|item| item.id == id) {
            existing.name = name;
            existing.prompt = prompt;
            existing.schedule = schedule;
            existing.updated_at = now.max(existing.created_at);
            existing.next_run_at = Some(schedule.next_run_after(now));
        }
        self.sort();
        Ok(())
    }

    pub(super) fn set_enabled(&mut self, id: u64, enabled: bool, now: u64) -> bool {
        let Some(entry) = self.items.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        if entry.enabled == enabled {
            return false;
        }
        entry.enabled = enabled;
        entry.updated_at = now.max(entry.created_at);
        if enabled {
            entry.next_run_at = Some(entry.schedule.next_run_after(now));
        }
        self.sort();
        true
    }

    pub(super) fn remove_for_undo(&mut self, id: u64, now: u64) -> Option<Automation> {
        let index = self.items.iter().position(|item| item.id == id)?;
        let entry = self.items.remove(index);
        Some(entry.settled_for_undo(now))
    }

    pub(super) fn clear_workspace_for_undo(
        &mut self,
        workspace_root: &str,
        now: u64,
    ) -> Vec<Automation> {
        let root = workspace_root.trim();
        let mut removed = Vec::new();
        let mut kept = Vec::with_capacity(self.items.len());
        for entry in std::mem::take(&mut self.items) {
            if entry.workspace_root == root {
                removed.push(entry.settled_for_undo(now));
            } else {
                kept.push(entry);
            }
        }
        self.items = kept;
        if !removed.is_empty() {
            self.sort();
        }
        removed
    }

    pub(super) fn restore_removed(&mut self, removed: &[Automation]) -> usize {
        let mut restored = 0;
        for entry in removed {
            if self.items.iter().any(|item| item.id == entry.id) {
                continue;
            }
            if self.items.len() >= MAX_AUTOMATIONS
                || self.count_for(&entry.workspace_root) >= MAX_AUTOMATIONS_PER_WORKSPACE
            {
                continue;
            }
            self.items.push(entry.clone());
            restored += 1;
        }
        if restored > 0 {
            self.sort();
        }
        restored
    }

    pub(super) fn begin_run(
        &mut self,
        id: u64,
        now: u64,
        scheduled: bool,
    ) -> Option<(AutomationSchedule, String)> {
        let entry = self.items.iter_mut().find(|item| item.id == id)?;
        if scheduled && !entry.enabled {
            return None;
        }
        entry.last_run_at = Some(now);
        entry.run_count = entry.run_count.saturating_add(1);
        entry.last_status = AutomationRunStatus::Running;
        entry.last_error = None;
        entry.last_finished_at = None;
        if scheduled || entry.next_run_at.is_some_and(|next| next <= now) {
            entry.next_run_at = Some(entry.schedule.next_run_after(now));
        }
        let result = (entry.schedule, entry.name.clone());
        self.sort();
        Some(result)
    }

    pub(super) fn mark_waiting(&mut self, id: u64, reason: &str) -> bool {
        let Some(entry) = self.items.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        if entry.last_status == AutomationRunStatus::Running {
            return false;
        }
        let reason = summarize_error(reason);
        if entry.last_status == AutomationRunStatus::Waiting
            && entry.last_error.as_deref() == Some(reason.as_str())
        {
            return false;
        }
        entry.last_status = AutomationRunStatus::Waiting;
        entry.last_error = Some(reason);
        self.sort();
        true
    }

    pub(super) fn mark_succeeded(&mut self, id: u64, now: u64) -> bool {
        let Some(entry) = self.items.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        if entry.last_status != AutomationRunStatus::Running {
            return false;
        }
        entry.last_status = AutomationRunStatus::Succeeded;
        entry.last_finished_at = Some(now);
        entry.last_error = None;
        true
    }

    pub(super) fn mark_failed(&mut self, id: u64, error: &str, now: u64) -> bool {
        let Some(entry) = self.items.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        if entry.last_status != AutomationRunStatus::Running
            && entry.last_status != AutomationRunStatus::Waiting
        {
            return false;
        }
        entry.last_status = AutomationRunStatus::Failed;
        entry.last_finished_at = Some(now);
        entry.last_error = Some(summarize_error(error));
        true
    }

    pub(super) fn save(&self) -> Result<(), String> {
        let Some(path) = self.path.as_deref() else {
            return Ok(());
        };
        let file = AutomationFile {
            version: AUTOMATION_VERSION,
            next_id: self.next_id.max(1),
            items: self.items.clone(),
        };
        save_automation_file(path, &file)
    }
}

fn save_automation_file(path: &Path, file: &AutomationFile) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| format!("定时任务存储路径无效: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("无法创建定时任务存储目录 {}: {error}", parent.display()))?;
    let mut encoded = serde_json::to_string_pretty(file)
        .map_err(|error| format!("无法序列化定时任务: {error}"))?;
    encoded.push('\n');
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".automations-{}-{nonce}-{sequence}.tmp",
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
        .map_err(|error| format!("无法创建临时定时任务文件 {}: {error}", temporary.display()))?;
    if let Err(error) = handle
        .write_all(encoded.as_bytes())
        .and_then(|()| handle.sync_all())
    {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "无法写入临时定时任务文件 {}: {error}",
            temporary.display()
        ));
    }
    drop(handle);
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path)
            .map_err(|error| format!("无法替换定时任务文件 {}: {error}", path.display()))?;
    }
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("无法安装定时任务文件 {}: {error}", path.display())
    })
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
            "deveco-automations-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn add_update_toggle_remove_and_clear_keep_other_workspaces() {
        let mut store = AutomationStore::default();
        let alpha = store
            .add(
                "/tmp/alpha",
                "每日构建",
                "运行测试并汇总失败",
                AutomationSchedule::Interval { every_minutes: 60 },
                1_000,
            )
            .unwrap();
        let beta = store
            .add(
                "/tmp/beta",
                "周报",
                "整理本周变更",
                AutomationSchedule::Weekly {
                    weekday: 0,
                    hour: 9,
                    minute: 30,
                },
                1_000,
            )
            .unwrap();
        assert_eq!(store.count_for("/tmp/alpha"), 1);
        assert_eq!(store.get(alpha).unwrap().next_run_at, Some(4_600));
        store
            .update(
                alpha,
                "每日检查",
                "检查全部诊断",
                AutomationSchedule::Daily { hour: 9, minute: 0 },
                2_000,
            )
            .unwrap();
        assert_eq!(store.get(alpha).unwrap().name, "每日检查");
        assert!(store.get(alpha).unwrap().next_run_at.unwrap() > 2_000);
        assert!(store.set_enabled(alpha, false, 2_001));
        assert!(!store.set_enabled(alpha, false, 2_001));
        assert!(store.set_enabled(alpha, true, 2_002));
        assert!(store.get(alpha).unwrap().next_run_at.unwrap() > 2_002);
        let removed = store.remove_for_undo(beta, 3_000).unwrap();
        assert_eq!(removed.name, "周报");
        store
            .add(
                "/tmp/alpha",
                "第二条",
                "检查依赖",
                AutomationSchedule::Interval { every_minutes: 15 },
                3_000,
            )
            .unwrap();
        assert_eq!(store.clear_workspace_for_undo("/tmp/alpha", 3_000).len(), 2);
        assert_eq!(store.count_for("/tmp/alpha"), 0);
    }

    #[test]
    fn validates_input_limits_and_workspace_capacity() {
        let mut store = AutomationStore::default();
        let schedule = AutomationSchedule::Interval { every_minutes: 60 };
        assert!(
            store
                .add("", "名称", "提示词", schedule, 1_000)
                .unwrap_err()
                .contains("工作区")
        );
        assert!(
            store
                .add("/tmp/a", " ", "提示词", schedule, 1_000)
                .unwrap_err()
                .contains("任务名称")
        );
        assert!(
            store
                .add("/tmp/a", "名称", "  ", schedule, 1_000)
                .unwrap_err()
                .contains("提示词")
        );
        let long_name = "名".repeat(MAX_AUTOMATION_NAME_CHARS + 1);
        let long_prompt = "提".repeat(MAX_AUTOMATION_PROMPT_CHARS + 1);
        assert!(
            store
                .add("/tmp/a", &long_name, "提示词", schedule, 1_000)
                .unwrap_err()
                .contains("不能超过")
        );
        assert!(
            store
                .add("/tmp/a", "名称", &long_prompt, schedule, 1_000)
                .unwrap_err()
                .contains("不能超过")
        );
        assert!(
            store
                .add(
                    "/tmp/a",
                    "名称",
                    "提示词",
                    AutomationSchedule::Interval { every_minutes: 0 },
                    1_000,
                )
                .unwrap_err()
                .contains("调度周期")
        );
        for index in 0..MAX_AUTOMATIONS_PER_WORKSPACE {
            store
                .add(
                    "/tmp/a",
                    &format!("任务 {index}"),
                    "提示词",
                    schedule,
                    1_000 + index as u64,
                )
                .unwrap();
        }
        let error = store
            .add("/tmp/a", "超过上限", "提示词", schedule, 2_000)
            .unwrap_err();
        assert!(error.contains("上限"));
        assert!(
            store
                .add("/tmp/b", "另一个工作区", "提示词", schedule, 2_000)
                .is_ok()
        );
    }

    #[test]
    fn parses_schedule_inputs_with_clear_errors() {
        assert_eq!(parse_interval_minutes(" 90 ").unwrap(), 90);
        assert!(parse_interval_minutes("0").unwrap_err().contains("间隔"));
        assert!(parse_interval_minutes("abc").unwrap_err().contains("整数"));
        assert_eq!(parse_clock_time("9:05").unwrap(), (9, 5));
        assert_eq!(parse_clock_time("23:59").unwrap(), (23, 59));
        assert!(parse_clock_time("24:00").unwrap_err().contains("00:00"));
        assert!(parse_clock_time("09:5").unwrap_err().contains("HH:MM"));
    }

    #[cfg(unix)]
    #[test]
    fn workspace_roots_are_canonicalized_for_symlink_aliases() {
        let directory = temporary_directory("canonical-root");
        let real = directory.join("real");
        let alias = directory.join("alias");
        fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let canonical = fs::canonicalize(&real)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let mut store = AutomationStore::default();
        let id = store
            .add(
                alias.to_string_lossy().as_ref(),
                "链接工作区",
                "检查项目",
                AutomationSchedule::Interval { every_minutes: 60 },
                1_000,
            )
            .unwrap();
        assert_eq!(store.get(id).unwrap().workspace_root, canonical);
        assert_eq!(store.for_workspace(&canonical).count(), 1);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn due_tasks_are_sorted_and_activation_advances_next_run() {
        let mut store = AutomationStore::default();
        let first = store
            .add(
                "/tmp/a",
                "每小时",
                "检查状态",
                AutomationSchedule::Interval { every_minutes: 60 },
                1_000,
            )
            .unwrap();
        let second = store
            .add(
                "/tmp/a",
                "每半小时",
                "检查变更",
                AutomationSchedule::Interval { every_minutes: 30 },
                1_000,
            )
            .unwrap();
        assert_eq!(
            store.due(4_600).map(|item| item.id).collect::<Vec<_>>(),
            vec![second, first]
        );
        let (_, name) = store.begin_run(second, 4_800, true).unwrap();
        assert_eq!(name, "每半小时");
        assert_eq!(store.get(second).unwrap().run_count, 1);
        assert_eq!(store.get(second).unwrap().next_run_at, Some(6_600));
        assert_eq!(
            store.due(6_000).map(|item| item.id).collect::<Vec<_>>(),
            vec![first]
        );
        store.begin_run(second, 6_600, false).unwrap();
        assert_eq!(store.get(second).unwrap().next_run_at, Some(8_400));
        store
            .update(
                second,
                "每半小时",
                "检查变更",
                AutomationSchedule::Interval { every_minutes: 30 },
                6_700,
            )
            .unwrap();
        assert_eq!(
            store.get(second).unwrap().last_status,
            AutomationRunStatus::Running
        );
    }

    #[test]
    fn run_statuses_track_waiting_success_failure_and_interruption() {
        let mut store = AutomationStore::default();
        let id = store
            .add(
                "/tmp/a",
                "检查",
                "检查诊断",
                AutomationSchedule::Interval { every_minutes: 15 },
                1_000,
            )
            .unwrap();
        assert!(store.mark_waiting(id, "当前对话仍在运行，等待空闲"));
        assert!(!store.mark_waiting(id, "当前对话仍在运行，等待空闲"));
        assert_eq!(
            store.get(id).unwrap().last_status,
            AutomationRunStatus::Waiting
        );
        assert!(!store.mark_succeeded(id, 2_000));
        store.begin_run(id, 2_100, true).unwrap();
        assert!(store.mark_succeeded(id, 2_200));
        assert_eq!(
            store.get(id).unwrap().last_status,
            AutomationRunStatus::Succeeded
        );
        store.begin_run(id, 3_000, true).unwrap();
        assert!(store.mark_failed(id, "  first line\n second line  ", 3_100));
        let entry = store.get(id).unwrap();
        assert_eq!(entry.last_status, AutomationRunStatus::Failed);
        assert_eq!(entry.last_error.as_deref(), Some("first line second line"));
    }

    #[test]
    fn wall_clock_schedules_return_future_matching_local_time() {
        let after = 1_798_764_000;
        for schedule in [
            AutomationSchedule::Daily { hour: 0, minute: 0 },
            AutomationSchedule::Daily {
                hour: 23,
                minute: 59,
            },
            AutomationSchedule::Weekly {
                weekday: 6,
                hour: 9,
                minute: 15,
            },
        ] {
            assert!(schedule.normalized().is_some());
            let next = schedule.next_run_after(after);
            assert!(next > after);
            assert!(next - after <= 15 * 24 * 60 * 60);
        }
        assert_eq!(
            AutomationSchedule::Interval { every_minutes: 90 }.label(),
            "每 90 分钟"
        );
        assert_eq!(
            AutomationSchedule::Interval { every_minutes: 120 }.label(),
            "每 2 小时"
        );
        assert_eq!(
            AutomationSchedule::Daily { hour: 9, minute: 5 }.label(),
            "每天 09:05"
        );
        assert_eq!(
            AutomationSchedule::Weekly {
                weekday: 0,
                hour: 8,
                minute: 0
            }
            .label(),
            "每周一 08:00"
        );
    }

    #[test]
    fn save_load_round_trip_recovers_running_and_invalid_files() {
        let directory = temporary_directory("roundtrip");
        let path = directory.join("automations.json");
        let mut store = AutomationStore::load(path.clone());
        let id = store
            .add(
                "/tmp/alpha",
                "每日构建",
                "运行全部测试",
                AutomationSchedule::Interval { every_minutes: 60 },
                10_000,
            )
            .unwrap();
        store.begin_run(id, 20_000, true).unwrap();
        store.save().unwrap();
        let reloaded = AutomationStore::load(path.clone());
        let recovered = reloaded.get(id).unwrap();
        assert_eq!(recovered.last_status, AutomationRunStatus::Failed);
        assert!(recovered.last_error.as_deref().unwrap().contains("中断"));
        assert_eq!(recovered.next_run_at, Some(23_600));
        fs::write(&path, "{not json").unwrap();
        assert_eq!(AutomationStore::load(path.clone()).len(), 0);
        fs::write(&path, "{\"version\":999,\"next_id\":1,\"items\":[]}").unwrap();
        assert_eq!(AutomationStore::load(path.clone()).len(), 0);
        let missing = directory.join("missing").join("automations.json");
        assert_eq!(AutomationStore::load(missing).len(), 0);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn normalization_drops_invalid_entries_and_repairs_ids() {
        let file = AutomationFile {
            version: AUTOMATION_VERSION,
            next_id: 2,
            items: vec![
                Automation {
                    id: 0,
                    workspace_root: " ".to_owned(),
                    name: "无效".to_owned(),
                    prompt: "丢弃".to_owned(),
                    ..Automation::default()
                },
                Automation {
                    id: 1,
                    workspace_root: "/tmp/alpha".to_owned(),
                    name: "  保留  空格 ".to_owned(),
                    prompt: "  提示词  ".to_owned(),
                    enabled: true,
                    schedule: AutomationSchedule::Interval { every_minutes: 30 },
                    created_at: 10,
                    updated_at: 10,
                    ..Automation::default()
                },
                Automation {
                    id: 1,
                    workspace_root: "/tmp/alpha".to_owned(),
                    name: "重复".to_owned(),
                    prompt: "保留".to_owned(),
                    schedule: AutomationSchedule::Interval { every_minutes: 30 },
                    ..Automation::default()
                },
                Automation {
                    id: 3,
                    workspace_root: "/tmp/alpha".to_owned(),
                    name: "无效周期".to_owned(),
                    prompt: "丢弃".to_owned(),
                    schedule: AutomationSchedule::Daily {
                        hour: 24,
                        minute: 0,
                    },
                    ..Automation::default()
                },
            ],
        };
        let directory = temporary_directory("normalize");
        let path = directory.join("automations.json");
        fs::write(&path, serde_json::to_string_pretty(&file).unwrap()).unwrap();
        let store = AutomationStore::load(path);
        assert_eq!(store.len(), 2);
        let ids = store.items.iter().map(|item| item.id).collect::<Vec<_>>();
        assert_ne!(ids[0], ids[1]);
        let entry = store.items.iter().find(|item| item.id == 1).unwrap();
        assert_eq!(entry.name, "保留 空格");
        assert_eq!(entry.prompt, "提示词");
        assert!(entry.next_run_at.unwrap() > 10);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn undo_restores_deleted_and_cleared_tasks_and_settles_interrupted_runs() {
        let mut store = AutomationStore::default();
        let daily = AutomationSchedule::Daily { hour: 9, minute: 0 };
        let first = store
            .add("/tmp/alpha", "每日构建巡检", "检查构建", daily, 100)
            .unwrap();
        let second = store
            .add(
                "/tmp/alpha",
                "每周代码审查",
                "审查变更",
                AutomationSchedule::Weekly {
                    weekday: 0,
                    hour: 9,
                    minute: 30,
                },
                100,
            )
            .unwrap();
        let other = store
            .add("/tmp/beta", "其他工作区任务", "整理周报", daily, 100)
            .unwrap();
        assert!(store.begin_run(second, 200, true).is_some());

        let removed = store.remove_for_undo(second, 200).unwrap();
        assert_eq!(removed.id, second);
        assert_eq!(removed.last_status, AutomationRunStatus::Failed);
        assert_eq!(
            removed.last_error.as_deref(),
            Some(AUTOMATION_REMOVED_MID_RUN_ERROR)
        );
        assert!(store.get(second).is_none());
        assert_eq!(store.restore_removed(std::slice::from_ref(&removed)), 1);
        let restored = store.get(second).unwrap();
        assert_eq!(restored.name, "每周代码审查");
        assert_eq!(restored.last_status, AutomationRunStatus::Failed);
        assert_eq!(restored.run_count, 1);

        let cleared = store.clear_workspace_for_undo("/tmp/alpha", 300);
        assert_eq!(cleared.len(), 2);
        assert!(store.get(first).is_none());
        assert!(store.get(second).is_none());
        assert!(store.get(other).is_some());
        assert_eq!(store.restore_removed(&cleared), 2);
        assert!(store.get(first).is_some());
        assert!(store.get(second).is_some());
        assert!(store.get(other).is_some());
        assert_eq!(store.len(), 3);
    }

    #[test]
    fn restore_removed_respects_capacity_and_skips_existing_ids() {
        let mut store = AutomationStore::default();
        let schedule = AutomationSchedule::Interval { every_minutes: 30 };
        let mut removed = Vec::new();
        for index in 0..MAX_AUTOMATIONS_PER_WORKSPACE {
            let id = store
                .add(
                    "/tmp/alpha",
                    &format!("任务 {index}"),
                    "提示词",
                    schedule,
                    100,
                )
                .unwrap();
            removed.push(store.remove_for_undo(id, 200).unwrap());
        }
        for index in 0..MAX_AUTOMATIONS_PER_WORKSPACE {
            store
                .add(
                    "/tmp/alpha",
                    &format!("新任务 {index}"),
                    "提示词",
                    schedule,
                    300,
                )
                .unwrap();
        }
        assert_eq!(store.restore_removed(&removed), 0);
        let _ = store.clear_workspace_for_undo("/tmp/alpha", 400);
        assert_eq!(
            store.restore_removed(&removed),
            MAX_AUTOMATIONS_PER_WORKSPACE
        );
        assert_eq!(store.restore_removed(&removed), 0);
        assert_eq!(store.count_for("/tmp/alpha"), MAX_AUTOMATIONS_PER_WORKSPACE);
    }
}
