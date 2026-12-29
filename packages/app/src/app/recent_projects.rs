use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_RECENT_PROJECTS: usize = 48;
pub const PROJECT_UNDO_SECONDS: u64 = 8;
pub const PROJECT_UNDO_DURATION: Duration = Duration::from_secs(PROJECT_UNDO_SECONDS);
const LEGACY_RECENT_PROJECTS_VERSION: u32 = 1;
const RECENT_PROJECTS_VERSION: u32 = 2;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecentProject {
    pub path: PathBuf,
    pub pinned_at: Option<u64>,
    pub archived_at: Option<u64>,
}

impl Default for RecentProject {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            pinned_at: None,
            archived_at: None,
        }
    }
}

impl RecentProject {
    pub fn is_pinned(&self) -> bool {
        self.pinned_at.is_some()
    }

    pub fn is_archived(&self) -> bool {
        self.archived_at.is_some()
    }

    pub fn display_name(&self) -> String {
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.path.display().to_string())
    }
}

#[derive(Debug)]
pub struct PendingProjectUndo {
    pub project: RecentProject,
    pub index: usize,
    pub summary: String,
    pub undo_notice: String,
    pub expires_at: Instant,
    pub expires_unix: f64,
}

impl PendingProjectUndo {
    pub fn new(project: RecentProject, index: usize, now: Instant, clock: f64) -> Self {
        let name = project.display_name();
        Self {
            project,
            index,
            summary: format!("已从项目列表移除「{name}」"),
            undo_notice: format!("已恢复项目「{name}」"),
            expires_at: now + PROJECT_UNDO_DURATION,
            expires_unix: clock + PROJECT_UNDO_SECONDS as f64,
        }
    }

    pub fn is_expired(&self, now: Instant) -> bool {
        now >= self.expires_at
    }

    pub fn remaining(&self, now: Instant) -> Duration {
        self.expires_at.saturating_duration_since(now)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecentProjectMove {
    Up,
    Down,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
struct LegacyRecentProjectsFile {
    version: u32,
    projects: Vec<PathBuf>,
}

impl Default for LegacyRecentProjectsFile {
    fn default() -> Self {
        Self {
            version: LEGACY_RECENT_PROJECTS_VERSION,
            projects: Vec::new(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
struct RecentProjectsFile {
    version: u32,
    projects: Vec<RecentProject>,
}

impl Default for RecentProjectsFile {
    fn default() -> Self {
        Self {
            version: RECENT_PROJECTS_VERSION,
            projects: Vec::new(),
        }
    }
}

pub fn default_recent_projects_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("DEVECO_RUNE_RECENT_PROJECTS_PATH") {
        if path.is_empty() {
            return Err("DEVECO_RUNE_RECENT_PROJECTS_PATH 不能为空".to_owned());
        }
        return Ok(PathBuf::from(path));
    }
    Ok(deveco_core::user_session_path()?.with_file_name("recent-projects.json"))
}

fn canonical_project_path(path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() || !path.is_dir() {
        return None;
    }
    Some(fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
}

fn project_group(project: &RecentProject) -> u8 {
    if project.is_archived() {
        2
    } else if project.is_pinned() {
        0
    } else {
        1
    }
}

fn normalize_projects(projects: impl IntoIterator<Item = RecentProject>) -> Vec<RecentProject> {
    let mut normalized: Vec<RecentProject> = Vec::new();
    for mut project in projects {
        let Some(path) = canonical_project_path(&project.path) else {
            continue;
        };
        if normalized.iter().any(|existing| existing.path == path) {
            continue;
        }
        project.path = path;
        if project.is_archived() {
            project.pinned_at = None;
        }
        normalized.push(project);
    }
    normalized.sort_by_key(project_group);
    normalized.truncate(MAX_RECENT_PROJECTS);
    normalized
}

fn active_insert_index(projects: &[RecentProject]) -> usize {
    projects
        .iter()
        .position(|project| project_group(project) >= 1)
        .unwrap_or(projects.len())
}

fn archived_insert_index(projects: &[RecentProject]) -> usize {
    projects
        .iter()
        .position(|project| project_group(project) == 2)
        .unwrap_or(projects.len())
}

fn take_project(projects: &mut Vec<RecentProject>, canonical: &Path) -> Option<RecentProject> {
    let index = projects
        .iter()
        .position(|project| project.path == canonical)?;
    Some(projects.remove(index))
}

pub fn record_recent_project(projects: &mut Vec<RecentProject>, root: &Path) -> bool {
    let Some(canonical) = canonical_project_path(root) else {
        return false;
    };
    if projects
        .iter()
        .any(|project| project.path == canonical && !project.is_archived())
    {
        return false;
    }
    if let Some(mut existing) = take_project(projects, &canonical) {
        if existing.archived_at.take().is_none() {
            return false;
        }
        let index = active_insert_index(projects);
        projects.insert(index, existing);
        *projects = normalize_projects(projects.drain(..));
        return true;
    }
    let insert_at = active_insert_index(projects);
    projects.insert(
        insert_at,
        RecentProject {
            path: canonical.clone(),
            pinned_at: None,
            archived_at: None,
        },
    );
    let normalized = normalize_projects(projects.drain(..));
    let recorded = normalized.iter().any(|project| project.path == canonical);
    *projects = normalized;
    recorded
}

pub fn take_recent_project(
    projects: &mut Vec<RecentProject>,
    root: &Path,
) -> Option<(usize, RecentProject)> {
    let canonical = canonical_project_path(root)?;
    let index = projects
        .iter()
        .position(|project| project.path == canonical)?;
    Some((index, projects.remove(index)))
}

pub fn restore_recent_project(
    projects: &mut Vec<RecentProject>,
    index: usize,
    project: RecentProject,
) -> bool {
    if projects
        .iter()
        .any(|existing| existing.path == project.path)
    {
        return false;
    }
    if projects.len() >= MAX_RECENT_PROJECTS {
        return false;
    }
    let canonical = canonical_project_path(&project.path);
    let insert_at = index.min(projects.len());
    projects.insert(insert_at, project);
    let restored = normalize_projects(projects.drain(..));
    let ok = canonical
        .as_ref()
        .is_some_and(|path| restored.iter().any(|entry| &entry.path == path));
    *projects = restored;
    ok
}

pub fn toggle_recent_project_pin(
    projects: &mut Vec<RecentProject>,
    root: &Path,
    now: u64,
) -> Option<bool> {
    let canonical = canonical_project_path(root)?;
    let existing = projects.iter().find(|project| project.path == canonical)?;
    if existing.is_archived() {
        return None;
    }
    let pinned = existing.is_pinned();
    let mut existing = take_project(projects, &canonical)?;
    existing.pinned_at = if pinned { None } else { Some(now) };
    if pinned {
        let index = active_insert_index(projects);
        projects.insert(index, existing);
    } else {
        projects.insert(0, existing);
    }
    *projects = normalize_projects(projects.drain(..));
    Some(!pinned)
}

pub fn toggle_recent_project_archived(
    projects: &mut Vec<RecentProject>,
    root: &Path,
    now: u64,
) -> Option<bool> {
    let canonical = canonical_project_path(root)?;
    let archived = projects
        .iter()
        .find(|project| project.path == canonical)?
        .is_archived();
    let mut existing = take_project(projects, &canonical)?;
    if archived {
        existing.archived_at = None;
        let index = active_insert_index(projects);
        projects.insert(index, existing);
    } else {
        existing.archived_at = Some(now);
        existing.pinned_at = None;
        let index = archived_insert_index(projects);
        projects.insert(index, existing);
    }
    *projects = normalize_projects(projects.drain(..));
    Some(!archived)
}

pub fn can_move_recent_project(
    projects: &[RecentProject],
    root: &Path,
    direction: RecentProjectMove,
) -> bool {
    let Some(canonical) = canonical_project_path(root) else {
        return false;
    };
    let Some(index) = projects
        .iter()
        .position(|project| project.path == canonical)
    else {
        return false;
    };
    let group = project_group(&projects[index]);
    match direction {
        RecentProjectMove::Up => projects[..index]
            .iter()
            .rev()
            .take_while(|project| project_group(project) == group)
            .next()
            .is_some(),
        RecentProjectMove::Down => projects[index + 1..]
            .iter()
            .take_while(|project| project_group(project) == group)
            .next()
            .is_some(),
    }
}

pub fn move_recent_project(
    projects: &mut [RecentProject],
    root: &Path,
    direction: RecentProjectMove,
) -> bool {
    if !can_move_recent_project(projects, root, direction) {
        return false;
    }
    let canonical = canonical_project_path(root).expect("move validates project path");
    let index = projects
        .iter()
        .position(|project| project.path == canonical)
        .expect("move validates project entry");
    let group = project_group(&projects[index]);
    let target = match direction {
        RecentProjectMove::Up => projects[..index]
            .iter()
            .rposition(|project| project_group(project) == group)
            .expect("move validates upper peer"),
        RecentProjectMove::Down => projects[index + 1..]
            .iter()
            .position(|project| project_group(project) == group)
            .map(|offset| index + 1 + offset)
            .expect("move validates lower peer"),
    };
    projects.swap(index, target);
    true
}

pub fn load_recent_projects(path: &Path) -> Result<Option<Vec<RecentProject>>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(path)
        .map_err(|error| format!("无法读取最近项目 {}: {error}", path.display()))?;
    let value = serde_json::from_str::<Value>(&text)
        .map_err(|error| format!("无法解析最近项目 {}: {error}", path.display()))?;
    let version = value
        .get("version")
        .and_then(Value::as_u64)
        .unwrap_or(u64::from(LEGACY_RECENT_PROJECTS_VERSION));
    if version == u64::from(RECENT_PROJECTS_VERSION) {
        let file = serde_json::from_value::<RecentProjectsFile>(value)
            .map_err(|error| format!("无法解析最近项目 {}: {error}", path.display()))?;
        return Ok(Some(normalize_projects(file.projects)));
    }
    if version == u64::from(LEGACY_RECENT_PROJECTS_VERSION) {
        let file = serde_json::from_value::<LegacyRecentProjectsFile>(value)
            .map_err(|error| format!("无法解析最近项目 {}: {error}", path.display()))?;
        return Ok(Some(normalize_projects(file.projects.into_iter().map(
            |path| RecentProject {
                path,
                ..RecentProject::default()
            },
        ))));
    }
    Ok(None)
}

pub fn save_recent_projects(path: &Path, projects: &[RecentProject]) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| format!("最近项目路径无效: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("无法创建最近项目目录 {}: {error}", parent.display()))?;
    let file = RecentProjectsFile {
        version: RECENT_PROJECTS_VERSION,
        projects: normalize_projects(projects.iter().cloned()),
    };
    let mut encoded = serde_json::to_string_pretty(&file)
        .map_err(|error| format!("无法序列化最近项目: {error}"))?;
    encoded.push('\n');
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".recent-projects-{}-{nonce}-{sequence}.tmp",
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
        .map_err(|error| format!("无法创建临时最近项目文件 {}: {error}", temporary.display()))?;
    if let Err(error) = handle
        .write_all(encoded.as_bytes())
        .and_then(|()| handle.sync_all())
    {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "无法写入临时最近项目文件 {}: {error}",
            temporary.display()
        ));
    }
    drop(handle);
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path)
            .map_err(|error| format!("无法替换最近项目 {}: {error}", path.display()))?;
    }
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("无法保存最近项目 {}: {error}", path.display())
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
            "deveco-recent-projects-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn project_paths(root: &Path, names: &[&str]) -> Vec<PathBuf> {
        names
            .iter()
            .map(|name| {
                let path = root.join(name);
                fs::create_dir_all(&path).unwrap();
                fs::canonicalize(path).unwrap()
            })
            .collect()
    }

    #[test]
    fn normalization_prunes_missing_directories_and_duplicates() {
        let root = temporary_directory("normalize");
        let paths = project_paths(&root, &["first", "second"]);
        let normalized = normalize_projects(vec![
            RecentProject {
                path: paths[0].clone(),
                ..RecentProject::default()
            },
            RecentProject {
                path: paths[0].clone(),
                pinned_at: Some(10),
                ..RecentProject::default()
            },
            RecentProject {
                path: root.join("missing"),
                ..RecentProject::default()
            },
            RecentProject {
                path: paths[1].clone(),
                ..RecentProject::default()
            },
        ]);
        assert_eq!(
            normalized
                .iter()
                .map(|project| project.path.clone())
                .collect::<Vec<_>>(),
            paths
        );
        assert!(!normalized[0].is_pinned());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn version_one_files_migrate_to_the_workspace_library() {
        let root = temporary_directory("migrate");
        let paths = project_paths(&root, &["alpha", "beta"]);
        let path = root.join("recent-projects.json");
        fs::write(
            &path,
            serde_json::json!({"version": 1, "projects": paths}).to_string(),
        )
        .unwrap();

        let loaded = load_recent_projects(&path).unwrap().unwrap();
        assert_eq!(
            loaded
                .iter()
                .map(|project| project.path.clone())
                .collect::<Vec<_>>(),
            paths
        );
        assert!(loaded.iter().all(|project| !project.is_pinned()));
        assert!(loaded.iter().all(|project| !project.is_archived()));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn version_two_round_trips_metadata_and_rejects_invalid_files() {
        let root = temporary_directory("roundtrip");
        let paths = project_paths(&root, &["normal", "pinned", "archived"]);
        let path = root.join("config/recent-projects.json");
        save_recent_projects(
            &path,
            &[
                RecentProject {
                    path: paths[0].clone(),
                    ..RecentProject::default()
                },
                RecentProject {
                    path: paths[1].clone(),
                    pinned_at: Some(20),
                    archived_at: None,
                },
                RecentProject {
                    path: paths[2].clone(),
                    pinned_at: Some(30),
                    archived_at: Some(40),
                },
            ],
        )
        .unwrap();
        let loaded = load_recent_projects(&path).unwrap().unwrap();
        assert_eq!(loaded[0].path, paths[1]);
        assert_eq!(loaded[0].pinned_at, Some(20));
        assert_eq!(loaded[1].path, paths[0]);
        assert_eq!(loaded[2].path, paths[2]);
        assert_eq!(loaded[2].pinned_at, None);
        assert_eq!(loaded[2].archived_at, Some(40));

        fs::write(&path, "{not valid json").unwrap();
        assert!(load_recent_projects(&path).is_err());
        fs::write(&path, r#"{"version":2,"projects":"invalid"}"#).unwrap();
        assert!(load_recent_projects(&path).is_err());
        fs::write(&path, r#"{"version":3,"projects":[]}"#).unwrap();
        assert!(load_recent_projects(&path).unwrap().is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pin_archive_and_manual_order_are_preserved() {
        let root = temporary_directory("order");
        let paths = project_paths(&root, &["alpha", "beta", "gamma"]);
        let mut projects = Vec::new();
        for path in &paths {
            assert!(record_recent_project(&mut projects, path));
        }
        assert_eq!(
            projects
                .iter()
                .map(|project| project.path.clone())
                .collect::<Vec<_>>(),
            vec![paths[2].clone(), paths[1].clone(), paths[0].clone()]
        );

        assert_eq!(
            toggle_recent_project_pin(&mut projects, &paths[1], 10),
            Some(true)
        );
        assert_eq!(
            toggle_recent_project_pin(&mut projects, &paths[2], 20),
            Some(true)
        );
        assert_eq!(projects[0].path, paths[2]);
        assert_eq!(projects[1].path, paths[1]);
        assert!(move_recent_project(
            &mut projects,
            &paths[2],
            RecentProjectMove::Down
        ));
        assert_eq!(projects[0].path, paths[1]);
        assert_eq!(projects[1].path, paths[2]);
        assert!(!can_move_recent_project(
            &projects,
            &paths[1],
            RecentProjectMove::Up
        ));

        assert_eq!(
            toggle_recent_project_archived(&mut projects, &paths[1], 30),
            Some(true)
        );
        assert_eq!(projects.last().unwrap().path, paths[1]);
        assert!(!projects.last().unwrap().is_pinned());
        assert_eq!(projects.last().unwrap().archived_at, Some(30));
        assert_eq!(
            toggle_recent_project_archived(&mut projects, &paths[1], 40),
            Some(false)
        );
        assert_eq!(projects[1].path, paths[1]);
        assert!(!projects[1].is_archived());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reopening_an_existing_archived_project_keeps_manual_order() {
        let root = temporary_directory("reopen");
        let paths = project_paths(&root, &["alpha", "beta", "gamma"]);
        let mut projects = Vec::new();
        for path in &paths {
            record_recent_project(&mut projects, path);
        }
        move_recent_project(&mut projects, &paths[0], RecentProjectMove::Up);
        let before = projects.clone();
        toggle_recent_project_archived(&mut projects, &paths[0], 10);
        assert!(record_recent_project(&mut projects, &paths[0]));
        assert_eq!(
            projects
                .iter()
                .filter(|project| project.path != paths[0])
                .map(|project| project.path.clone())
                .collect::<Vec<_>>(),
            before
                .iter()
                .filter(|project| project.path != paths[0])
                .map(|project| project.path.clone())
                .collect::<Vec<_>>()
        );
        assert!(!projects.iter().any(RecentProject::is_archived));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn archived_entries_are_evicted_before_active_projects() {
        let root = temporary_directory("capacity");
        let names = (0..=MAX_RECENT_PROJECTS)
            .map(|index| format!("project-{index:02}"))
            .collect::<Vec<_>>();
        let paths = project_paths(&root, &names.iter().map(String::as_str).collect::<Vec<_>>());
        let projects = paths
            .iter()
            .enumerate()
            .map(|(index, path)| RecentProject {
                path: path.clone(),
                pinned_at: (index == MAX_RECENT_PROJECTS).then_some(1),
                archived_at: (index == MAX_RECENT_PROJECTS - 1).then_some(1),
            })
            .collect::<Vec<_>>();
        let normalized = normalize_projects(projects);
        assert_eq!(normalized.len(), MAX_RECENT_PROJECTS);
        assert_eq!(normalized[0].path, paths[MAX_RECENT_PROJECTS]);
        assert!(
            !normalized
                .iter()
                .any(|project| { project.path == paths[MAX_RECENT_PROJECTS - 1] })
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn take_and_restore_recent_project_preserves_pin_archive_and_position() {
        let root = temporary_directory("undo");
        let paths = project_paths(&root, &["pinned", "active", "archived"]);
        let mut projects = vec![
            RecentProject {
                path: paths[0].clone(),
                pinned_at: Some(30),
                archived_at: None,
            },
            RecentProject {
                path: paths[1].clone(),
                pinned_at: None,
                archived_at: None,
            },
            RecentProject {
                path: paths[2].clone(),
                pinned_at: None,
                archived_at: Some(20),
            },
        ];
        let (index, removed) = take_recent_project(&mut projects, &paths[1]).unwrap();
        assert_eq!(index, 1);
        assert_eq!(projects.len(), 2);
        let pending = PendingProjectUndo::new(removed.clone(), index, Instant::now(), 10.0);
        assert!(pending.summary.contains("active"));
        let now = Instant::now();
        assert!(!pending.is_expired(now + Duration::from_secs(PROJECT_UNDO_SECONDS - 1)));
        assert!(pending.is_expired(now + PROJECT_UNDO_DURATION));
        assert_eq!(pending.expires_unix, 10.0 + PROJECT_UNDO_SECONDS as f64);

        assert!(restore_recent_project(
            &mut projects,
            index,
            removed.clone()
        ));
        assert_eq!(
            projects
                .iter()
                .map(|project| project.path.clone())
                .collect::<Vec<_>>(),
            paths
        );
        assert_eq!(projects[0].pinned_at, Some(30));
        assert_eq!(projects[2].archived_at, Some(20));
        assert!(!restore_recent_project(
            &mut projects,
            index,
            removed.clone()
        ));
        fs::remove_dir_all(root).unwrap();
        assert!(!restore_recent_project(&mut projects, 0, removed));
    }
}
