use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

const MAX_ENTRIES: usize = 4_000;
const MAX_DEPTH: usize = 12;
const MAX_COPY_ENTRIES: usize = 10_000;
const MAX_COPY_DEPTH: usize = 64;
pub const MAX_TEXT_FILE_BYTES: u64 = 4 * 1024 * 1024;

const IGNORED_DIRECTORIES: &[&str] = &[
    ".git",
    ".idea",
    ".cache",
    "build",
    "dist",
    "node_modules",
    "target",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectKind {
    Rust,
    Web,
    Generic,
}

impl ProjectKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::Web => "Web",
            Self::Generic => "Workspace",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Directory,
    File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    TypeScript,
    JavaScript,
    Json5,
    Json,
    C,
    Cpp,
    CMake,
    Rust,
    Toml,
    Markdown,
    Text,
}

impl Language {
    pub fn from_path(path: &Path) -> Self {
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let extension = path
            .extension()
            .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        match extension.as_str() {
            "ts" | "mts" | "cts" | "tsx" => Self::TypeScript,
            "js" | "mjs" | "cjs" | "jsx" => Self::JavaScript,
            "c" => Self::C,
            "cc" | "cpp" | "cxx" | "c++" | "h" | "hh" | "hpp" | "hxx" | "h++" | "inl" | "ipp"
            | "tpp" | "ixx" => Self::Cpp,
            "cmake" => Self::CMake,
            "json5" => Self::Json5,
            "json" if file_name.ends_with(".json5") => Self::Json5,
            "json" => Self::Json,
            "rs" => Self::Rust,
            "toml" => Self::Toml,
            "md" | "markdown" => Self::Markdown,
            _ if file_name == "cmakelists.txt" => Self::CMake,
            _ => Self::Text,
        }
    }

    pub const ALL: [Language; 11] = [
        Self::TypeScript,
        Self::JavaScript,
        Self::Json5,
        Self::Json,
        Self::C,
        Self::Cpp,
        Self::CMake,
        Self::Rust,
        Self::Toml,
        Self::Markdown,
        Self::Text,
    ];

    pub fn editor_id(self) -> &'static str {
        match self {
            Self::TypeScript => "ts",
            Self::JavaScript => "js",
            Self::Json5 | Self::Json => "json",
            Self::C => "c",
            Self::Cpp => "cpp",
            Self::CMake => "cmake",
            Self::Rust => "rs",
            Self::Toml => "toml",
            Self::Markdown => "md",
            Self::Text => "txt",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::TypeScript => "TypeScript",
            Self::JavaScript => "JavaScript",
            Self::Json5 => "JSON5",
            Self::Json => "JSON",
            Self::C => "C",
            Self::Cpp => "C++",
            Self::CMake => "CMake",
            Self::Rust => "Rust",
            Self::Toml => "TOML",
            Self::Markdown => "Markdown",
            Self::Text => "Text",
        }
    }

    pub fn line_comment(self) -> Option<&'static str> {
        match self {
            Self::TypeScript
            | Self::JavaScript
            | Self::C
            | Self::Cpp
            | Self::Json5
            | Self::Rust => Some("//"),
            Self::CMake | Self::Toml => Some("#"),
            Self::Json | Self::Markdown | Self::Text => None,
        }
    }

    pub fn block_comment(self) -> Option<(&'static str, &'static str, bool)> {
        match self {
            Self::TypeScript | Self::JavaScript | Self::C | Self::Cpp | Self::Json5 => {
                Some(("/*", "*/", false))
            }
            Self::Rust => Some(("/*", "*/", true)),
            Self::CMake => Some(("#[[", "]]", false)),
            Self::Markdown => Some(("<!--", "-->", false)),
            Self::Json | Self::Toml | Self::Text => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceEntry {
    pub relative_path: PathBuf,
    pub depth: usize,
    pub kind: EntryKind,
    pub language: Option<Language>,
}

impl WorkspaceEntry {
    pub fn name(&self) -> String {
        self.relative_path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceSnapshot {
    pub root: PathBuf,
    pub name: String,
    pub kind: ProjectKind,
    pub entries: Vec<WorkspaceEntry>,
    pub suggested_open: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct Workspace {
    snapshot: WorkspaceSnapshot,
}

#[derive(Debug)]
pub enum WorkspaceError {
    Open { path: PathBuf, message: String },
    UnsafePath { relative: PathBuf },
    NotFound { path: PathBuf },
    AlreadyExists { path: PathBuf },
    NotFile { path: PathBuf },
    NotDirectory { path: PathBuf },
    DirectoryNotEmpty { path: PathBuf },
    TooLarge { path: PathBuf, bytes: u64 },
    Binary { path: PathBuf },
    Io { path: PathBuf, message: String },
}

impl std::fmt::Display for WorkspaceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open { path, message } => {
                write!(
                    formatter,
                    "cannot open workspace {}: {message}",
                    path.display()
                )
            }
            Self::UnsafePath { relative } => {
                write!(
                    formatter,
                    "path escapes the workspace: {}",
                    relative.display()
                )
            }
            Self::NotFound { path } => write!(formatter, "file not found: {}", path.display()),
            Self::AlreadyExists { path } => {
                write!(formatter, "entry already exists: {}", path.display())
            }
            Self::NotFile { path } => write!(formatter, "not a regular file: {}", path.display()),
            Self::NotDirectory { path } => {
                write!(formatter, "not a directory: {}", path.display())
            }
            Self::DirectoryNotEmpty { path } => {
                write!(formatter, "directory is not empty: {}", path.display())
            }
            Self::TooLarge { path, bytes } => {
                write!(
                    formatter,
                    "file is too large to edit ({bytes} bytes): {}",
                    path.display()
                )
            }
            Self::Binary { path } => {
                write!(
                    formatter,
                    "binary files cannot be edited: {}",
                    path.display()
                )
            }
            Self::Io { path, message } => write!(formatter, "{}: {message}", path.display()),
        }
    }
}

impl std::error::Error for WorkspaceError {}

impl Workspace {
    pub fn open(root: impl AsRef<Path>) -> Result<Self, WorkspaceError> {
        let root = root.as_ref();
        let canonical = fs::canonicalize(root).map_err(|error| WorkspaceError::Open {
            path: root.to_path_buf(),
            message: error.to_string(),
        })?;
        if !canonical.is_dir() {
            return Err(WorkspaceError::Open {
                path: canonical,
                message: "workspace root is not a directory".to_owned(),
            });
        }
        Ok(Self {
            snapshot: scan_snapshot(canonical),
        })
    }

    pub fn snapshot(&self) -> &WorkspaceSnapshot {
        &self.snapshot
    }

    pub fn root(&self) -> &Path {
        &self.snapshot.root
    }

    pub fn refresh(&mut self) -> WorkspaceSnapshot {
        self.snapshot = scan_snapshot(self.snapshot.root.clone());
        self.snapshot.clone()
    }

    pub fn read_text(&self, relative: &Path) -> Result<String, WorkspaceError> {
        let path = self.safe_path(relative)?;
        let metadata = fs::metadata(&path).map_err(|error| io_error(&path, error))?;
        if !metadata.is_file() {
            return Err(WorkspaceError::NotFound { path });
        }
        if metadata.len() > MAX_TEXT_FILE_BYTES {
            return Err(WorkspaceError::TooLarge {
                path,
                bytes: metadata.len(),
            });
        }
        let bytes = fs::read(&path).map_err(|error| io_error(&path, error))?;
        if bytes.iter().take(8192).any(|byte| *byte == 0) {
            return Err(WorkspaceError::Binary { path });
        }
        String::from_utf8(bytes).map_err(|_| WorkspaceError::Binary { path })
    }

    pub fn text_file_bytes(&self, relative: &Path) -> Result<u64, WorkspaceError> {
        let path = self.safe_path(relative)?;
        let metadata = fs::metadata(&path).map_err(|error| io_error(&path, error))?;
        if !metadata.is_file() {
            return Err(WorkspaceError::NotFound { path });
        }
        if metadata.len() > MAX_TEXT_FILE_BYTES {
            return Err(WorkspaceError::TooLarge {
                path,
                bytes: metadata.len(),
            });
        }
        Ok(metadata.len())
    }

    pub fn write_text(&self, relative: &Path, text: &str) -> Result<(), WorkspaceError> {
        let path = self.safe_path(relative)?;
        let parent = path.parent().ok_or_else(|| WorkspaceError::UnsafePath {
            relative: relative.to_path_buf(),
        })?;
        if !parent.is_dir() {
            return Err(WorkspaceError::NotFound {
                path: parent.to_path_buf(),
            });
        }
        if path.is_dir() {
            return Err(WorkspaceError::Io {
                path,
                message: "cannot overwrite a directory".to_owned(),
            });
        }

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let temporary = parent.join(format!(".deveco-rune-{nonce}.tmp"));
        fs::write(&temporary, text.as_bytes()).map_err(|error| io_error(&temporary, error))?;
        if let Ok(metadata) = fs::metadata(&path) {
            let _ = fs::set_permissions(&temporary, metadata.permissions());
        }
        if let Err(error) = fs::rename(&temporary, &path) {
            #[cfg(windows)]
            {
                if path.exists() {
                    let _ = fs::remove_file(&path);
                    fs::rename(&temporary, &path).map_err(|retry| io_error(&path, retry))?;
                } else {
                    let _ = fs::remove_file(&temporary);
                    return Err(io_error(&path, error));
                }
            }
            #[cfg(not(windows))]
            {
                let _ = fs::remove_file(&temporary);
                return Err(io_error(&path, error));
            }
        }
        Ok(())
    }

    /// Creates a new text file without replacing an existing entry.
    pub fn create_file(&self, relative: &Path, text: &str) -> Result<(), WorkspaceError> {
        let path = self.safe_path(relative)?;
        self.require_parent_directory(relative, &path)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    WorkspaceError::AlreadyExists { path: path.clone() }
                } else {
                    io_error(&path, error)
                }
            })?;
        file.write_all(text.as_bytes())
            .map_err(|error| io_error(&path, error))
    }

    /// Creates a directory and any missing parents inside the workspace.
    pub fn create_directory(&self, relative: &Path) -> Result<(), WorkspaceError> {
        let path = self.safe_path(relative)?;
        if path.exists() {
            return Err(WorkspaceError::AlreadyExists { path });
        }
        fs::create_dir_all(&path).map_err(|error| io_error(&path, error))
    }

    /// Renames a file or directory inside the workspace without overwriting the destination.
    pub fn rename_entry(&self, from: &Path, to: &Path) -> Result<(), WorkspaceError> {
        let source = self.safe_path(from)?;
        let destination = self.safe_path(to)?;
        match fs::symlink_metadata(&source) {
            Ok(metadata) if metadata.is_file() || metadata.is_dir() => {}
            Ok(_) => {
                return Err(WorkspaceError::NotFile { path: source });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(WorkspaceError::NotFound { path: source });
            }
            Err(error) => return Err(io_error(&source, error)),
        }
        if destination.exists() {
            return Err(WorkspaceError::AlreadyExists { path: destination });
        }
        let parent = destination
            .parent()
            .ok_or_else(|| WorkspaceError::UnsafePath {
                relative: to.to_path_buf(),
            })?;
        if !parent.is_dir() {
            return Err(WorkspaceError::NotDirectory {
                path: parent.to_path_buf(),
            });
        }
        if source.is_dir() && destination.starts_with(&source) {
            return Err(WorkspaceError::Io {
                path: destination,
                message: "cannot move a directory into itself".to_owned(),
            });
        }
        fs::rename(&source, &destination).map_err(|error| io_error(&source, error))
    }

    /// Copies a file or directory tree inside the workspace without overwriting anything.
    pub fn copy_entry(&self, from: &Path, to: &Path) -> Result<(), WorkspaceError> {
        let source = self.safe_path(from)?;
        let destination = self.safe_path(to)?;
        let metadata = fs::symlink_metadata(&source).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                WorkspaceError::NotFound {
                    path: source.clone(),
                }
            } else {
                io_error(&source, error)
            }
        })?;
        if metadata.file_type().is_symlink() {
            return Err(WorkspaceError::UnsafePath {
                relative: from.to_path_buf(),
            });
        }
        if !metadata.is_file() && !metadata.is_dir() {
            return Err(WorkspaceError::NotFile { path: source });
        }
        if destination == source {
            return Err(WorkspaceError::AlreadyExists { path: destination });
        }
        if fs::symlink_metadata(&destination).is_ok() {
            return Err(WorkspaceError::AlreadyExists { path: destination });
        }
        let parent = destination
            .parent()
            .ok_or_else(|| WorkspaceError::UnsafePath {
                relative: to.to_path_buf(),
            })?;
        if !parent.is_dir() {
            return Err(WorkspaceError::NotDirectory {
                path: parent.to_path_buf(),
            });
        }
        if metadata.is_dir() && destination.starts_with(&source) {
            return Err(WorkspaceError::Io {
                path: destination,
                message: "cannot copy a directory into itself".to_owned(),
            });
        }

        let mut budget = MAX_COPY_ENTRIES;
        let result = copy_entry_tree(&source, &destination, 0, &mut budget);
        if result.is_err() {
            if metadata.is_dir() {
                let _ = fs::remove_dir_all(&destination);
            } else {
                let _ = fs::remove_file(&destination);
            }
        }
        result
    }

    /// Deletes one regular file. Symlinks are rejected rather than followed.
    pub fn remove_file(&self, relative: &Path) -> Result<(), WorkspaceError> {
        let path = self.safe_path(relative)?;
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                WorkspaceError::NotFound { path: path.clone() }
            } else {
                io_error(&path, error)
            }
        })?;
        if !metadata.is_file() {
            return Err(WorkspaceError::NotFile { path });
        }
        fs::remove_file(&path).map_err(|error| io_error(&path, error))
    }

    /// Deletes an empty directory. Recursive deletion is intentionally not implicit.
    pub fn remove_directory(&self, relative: &Path) -> Result<(), WorkspaceError> {
        let path = self.safe_path(relative)?;
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                WorkspaceError::NotFound { path: path.clone() }
            } else {
                io_error(&path, error)
            }
        })?;
        if !metadata.is_dir() {
            return Err(WorkspaceError::NotDirectory { path });
        }
        fs::remove_dir(&path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::DirectoryNotEmpty {
                WorkspaceError::DirectoryNotEmpty { path: path.clone() }
            } else {
                io_error(&path, error)
            }
        })
    }

    fn require_parent_directory(&self, relative: &Path, path: &Path) -> Result<(), WorkspaceError> {
        let parent = path.parent().ok_or_else(|| WorkspaceError::UnsafePath {
            relative: relative.to_path_buf(),
        })?;
        if !parent.is_dir() {
            return Err(WorkspaceError::NotDirectory {
                path: parent.to_path_buf(),
            });
        }
        Ok(())
    }

    fn safe_path(&self, relative: &Path) -> Result<PathBuf, WorkspaceError> {
        if relative.as_os_str().is_empty() {
            return Err(WorkspaceError::UnsafePath {
                relative: relative.to_path_buf(),
            });
        }
        let mut inspected = self.snapshot.root.clone();
        let mut has_name = false;
        for component in relative.components() {
            match component {
                Component::Normal(part) => {
                    has_name = true;
                    inspected.push(part);
                    if let Ok(metadata) = fs::symlink_metadata(&inspected)
                        && metadata.file_type().is_symlink()
                    {
                        return Err(WorkspaceError::UnsafePath {
                            relative: relative.to_path_buf(),
                        });
                    }
                }
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(WorkspaceError::UnsafePath {
                        relative: relative.to_path_buf(),
                    });
                }
            }
        }
        if !has_name {
            return Err(WorkspaceError::UnsafePath {
                relative: relative.to_path_buf(),
            });
        }
        Ok(inspected)
    }
}

fn scan_snapshot(root: PathBuf) -> WorkspaceSnapshot {
    let kind = detect_project_kind(&root);
    let mut entries = Vec::new();
    collect_entries(&root, &root, 0, &mut entries);
    let suggested_open = suggest_file(&root, &entries);
    let name = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string());

    WorkspaceSnapshot {
        root,
        name,
        kind,
        entries,
        suggested_open,
    }
}

fn copy_entry_tree(
    source: &Path,
    destination: &Path,
    depth: usize,
    budget: &mut usize,
) -> Result<(), WorkspaceError> {
    if depth > MAX_COPY_DEPTH {
        return Err(WorkspaceError::Io {
            path: destination.to_path_buf(),
            message: "directory nesting limit exceeded while copying".to_owned(),
        });
    }
    *budget = budget.checked_sub(1).ok_or_else(|| WorkspaceError::Io {
        path: destination.to_path_buf(),
        message: "entry limit exceeded while copying".to_owned(),
    })?;

    let metadata = fs::symlink_metadata(source).map_err(|error| io_error(source, error))?;
    if metadata.file_type().is_symlink() {
        return Err(WorkspaceError::Io {
            path: source.to_path_buf(),
            message: "symbolic links cannot be copied".to_owned(),
        });
    }
    if metadata.is_file() {
        let mut input = fs::File::open(source).map_err(|error| io_error(source, error))?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    WorkspaceError::AlreadyExists {
                        path: destination.to_path_buf(),
                    }
                } else {
                    io_error(destination, error)
                }
            })?;
        std::io::copy(&mut input, &mut output).map_err(|error| io_error(destination, error))?;
        fs::set_permissions(destination, metadata.permissions())
            .map_err(|error| io_error(destination, error))?;
        return Ok(());
    }
    if !metadata.is_dir() {
        return Err(WorkspaceError::NotFile {
            path: source.to_path_buf(),
        });
    }

    fs::create_dir(destination).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            WorkspaceError::AlreadyExists {
                path: destination.to_path_buf(),
            }
        } else {
            io_error(destination, error)
        }
    })?;
    let mut children = fs::read_dir(source)
        .map_err(|error| io_error(source, error))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| io_error(source, error))?;
    children.sort_by_key(|entry| entry.file_name());
    for child in children {
        let child_destination = destination.join(child.file_name());
        copy_entry_tree(&child.path(), &child_destination, depth + 1, budget)?;
    }
    Ok(())
}

fn collect_entries(root: &Path, directory: &Path, depth: usize, entries: &mut Vec<WorkspaceEntry>) {
    if depth > MAX_DEPTH || entries.len() >= MAX_ENTRIES {
        return;
    }
    let Ok(read_dir) = fs::read_dir(directory) else {
        return;
    };
    let mut children: Vec<_> = read_dir.flatten().collect();
    children.sort_by_key(|entry| {
        let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
        (!is_dir, entry.file_name())
    });

    for child in children {
        if entries.len() >= MAX_ENTRIES {
            break;
        }
        let Some(name) = child.file_name().to_str().map(ToOwned::to_owned) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let Ok(file_type) = child.file_type() else {
            continue;
        };
        let path = child.path();
        let Ok(relative_path) = path.strip_prefix(root) else {
            continue;
        };
        if file_type.is_dir() {
            if IGNORED_DIRECTORIES.contains(&name.as_str()) {
                continue;
            }
            entries.push(WorkspaceEntry {
                relative_path: relative_path.to_path_buf(),
                depth,
                kind: EntryKind::Directory,
                language: None,
            });
            collect_entries(root, &path, depth + 1, entries);
        } else if file_type.is_file() {
            let language = Language::from_path(&path);
            if is_editable_language(language)
                || (language == Language::Text && is_editable_text_file(&path))
            {
                entries.push(WorkspaceEntry {
                    relative_path: relative_path.to_path_buf(),
                    depth,
                    kind: EntryKind::File,
                    language: Some(language),
                });
            }
        }
    }
}

fn is_editable_language(language: Language) -> bool {
    !matches!(language, Language::Text)
}

/// Returns whether a relative path is visible in the project tree.
///
/// This is stricter than [`Workspace::read_text`] and is intended for agent
/// tools: hidden files, ignored build/dependency directories, absolute paths
/// and parent traversal are all excluded.
pub fn is_visible_relative_path(relative: &Path) -> bool {
    let mut components = relative.components().peekable();
    let mut has_name = false;
    while let Some(component) = components.next() {
        let Component::Normal(part) = component else {
            return false;
        };
        let Some(name) = part.to_str() else {
            return false;
        };
        if name.is_empty() || name.starts_with('.') {
            return false;
        }
        if components.peek().is_some() && IGNORED_DIRECTORIES.contains(&name) {
            return false;
        }
        has_name = true;
    }
    has_name
}

/// Returns whether a relative path points to a file the workspace can edit.
pub fn is_editable_relative_path(relative: &Path) -> bool {
    if !is_visible_relative_path(relative) {
        return false;
    }
    let language = Language::from_path(relative);
    is_editable_language(language)
        || (language == Language::Text && is_editable_text_file(relative))
}

fn is_editable_text_file(path: &Path) -> bool {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    matches!(
        extension.as_deref(),
        Some(
            "txt"
                | "log"
                | "xml"
                | "yaml"
                | "yml"
                | "html"
                | "css"
                | "scss"
                | "sh"
                | "zsh"
                | "bash"
                | "bat"
                | "ps1"
                | "c"
                | "h"
                | "cc"
                | "cpp"
                | "hpp"
                | "java"
                | "properties"
                | "env"
                | "py"
                | "pyw"
                | "go"
                | "kt"
                | "kts"
                | "swift"
        )
    )
}

fn detect_project_kind(root: &Path) -> ProjectKind {
    if root.join("Cargo.toml").is_file() {
        ProjectKind::Rust
    } else if root.join("package.json").is_file() {
        ProjectKind::Web
    } else {
        ProjectKind::Generic
    }
}

fn suggest_file(root: &Path, entries: &[WorkspaceEntry]) -> Option<PathBuf> {
    for preferred in [
        "src/main.rs",
        "src/lib.rs",
        "src/index.ts",
        "src/index.tsx",
        "src/App.tsx",
        "index.ts",
        "index.js",
    ] {
        let path = PathBuf::from(preferred);
        if root.join(&path).is_file() {
            return Some(path);
        }
    }
    for fallback in ["README.md", "Cargo.toml", "package.json"] {
        let path = PathBuf::from(fallback);
        if root.join(&path).is_file() {
            return Some(path);
        }
    }
    entries
        .iter()
        .find(|entry| entry.kind == EntryKind::File)
        .map(|entry| entry.relative_path.clone())
}

fn io_error(path: &Path, error: std::io::Error) -> WorkspaceError {
    if error.kind() == std::io::ErrorKind::NotFound {
        WorkspaceError::NotFound {
            path: path.to_path_buf(),
        }
    } else {
        WorkspaceError::Io {
            path: path.to_path_buf(),
            message: error.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    fn temporary_workspace(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = env::temp_dir().join(format!(
            "deveco-workspace-{name}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        fs::write(
            root.join("src/main.rs"),
            "fn main() { println!(\"hello\"); }\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("target/debug")).unwrap();
        fs::write(root.join("target/debug/ignored.txt"), "ignored").unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::write(root.join("node_modules/pkg/index.ts"), "ignored").unwrap();
        root
    }

    #[test]
    fn scans_a_rust_project_and_ignores_generated_directories() {
        let root = temporary_workspace("scan");
        let workspace = Workspace::open(&root).unwrap();
        let snapshot = workspace.snapshot();
        assert_eq!(snapshot.kind, ProjectKind::Rust);
        assert_eq!(snapshot.suggested_open, Some(PathBuf::from("src/main.rs")));
        assert!(snapshot.entries.iter().any(|entry| {
            entry.relative_path == Path::new("src/main.rs")
                && entry.language == Some(Language::Rust)
        }));
        assert!(!snapshot.entries.iter().any(|entry| {
            entry.relative_path.starts_with("target")
                || entry.relative_path.starts_with("node_modules")
        }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn indexes_debuggable_script_languages_even_when_they_use_plain_text_mode() {
        let root = temporary_workspace("debug-languages");
        fs::write(root.join("main.py"), "print('hello')\n").unwrap();
        fs::write(root.join("service.go"), "package main\n").unwrap();
        fs::write(root.join("App.kt"), "fun main() {}\n").unwrap();
        let workspace = Workspace::open(&root).unwrap();
        let snapshot = workspace.snapshot();
        for relative in ["main.py", "service.go", "App.kt"] {
            assert!(snapshot.entries.iter().any(|entry| {
                entry.relative_path == Path::new(relative) && entry.language == Some(Language::Text)
            }));
            assert!(workspace.read_text(Path::new(relative)).is_ok());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_traversal_and_round_trips_workspace_text() {
        let root = temporary_workspace("write");
        let workspace = Workspace::open(&root).unwrap();
        let relative = Path::new("src/main.rs");
        assert!(workspace.read_text(relative).unwrap().contains("fn main"));
        workspace.write_text(relative, "updated").unwrap();
        assert_eq!(workspace.read_text(relative).unwrap(), "updated");
        assert_eq!(workspace.text_file_bytes(relative).unwrap(), 7);

        let escaped = workspace.read_text(Path::new("../outside.txt"));
        assert!(matches!(escaped, Err(WorkspaceError::UnsafePath { .. })));
        assert!(matches!(
            workspace.text_file_bytes(Path::new("../outside.txt")),
            Err(WorkspaceError::UnsafePath { .. })
        ));
        assert!(matches!(
            workspace.text_file_bytes(Path::new("missing.rs")),
            Err(WorkspaceError::NotFound { .. })
        ));
        let absolute = workspace.read_text(&root.join("Cargo.toml"));
        assert!(matches!(absolute, Err(WorkspaceError::UnsafePath { .. })));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn maps_file_types_to_editor_languages() {
        assert_eq!(
            Language::from_path(Path::new("App.tsx")),
            Language::TypeScript
        );
        assert_eq!(
            Language::from_path(Path::new("package.json")),
            Language::Json
        );
        assert_eq!(Language::from_path(Path::new("native.c")), Language::C);
        assert_eq!(Language::from_path(Path::new("native.cpp")), Language::Cpp);
        assert_eq!(Language::from_path(Path::new("native.h")), Language::Cpp);
        assert_eq!(
            Language::from_path(Path::new("CMakeLists.txt")),
            Language::CMake
        );
        assert_eq!(
            Language::from_path(Path::new("toolchain.cmake")),
            Language::CMake
        );
        assert_eq!(Language::from_path(Path::new("Cargo.toml")), Language::Toml);
        assert_eq!(
            Language::from_path(Path::new("README.md")),
            Language::Markdown
        );
        assert_eq!(Language::C.editor_id(), "c");
        assert_eq!(Language::Cpp.editor_id(), "cpp");
        assert_eq!(Language::CMake.editor_id(), "cmake");
        assert_eq!(Language::TypeScript.line_comment(), Some("//"));
        assert_eq!(Language::Cpp.line_comment(), Some("//"));
        assert_eq!(Language::CMake.line_comment(), Some("#"));
        assert_eq!(Language::Toml.line_comment(), Some("#"));
        assert_eq!(Language::Markdown.line_comment(), None);
        assert_eq!(
            Language::TypeScript.block_comment(),
            Some(("/*", "*/", false))
        );
        assert_eq!(Language::Rust.block_comment(), Some(("/*", "*/", true)));
        assert_eq!(Language::CMake.block_comment(), Some(("#[[", "]]", false)));
        assert_eq!(
            Language::Markdown.block_comment(),
            Some(("<!--", "-->", false))
        );
        assert_eq!(Language::Toml.block_comment(), None);
        assert_eq!(Language::Json.block_comment(), None);
        assert!(is_editable_relative_path(Path::new("src/native.cpp")));
        assert!(is_editable_relative_path(Path::new("CMakeLists.txt")));
        assert_eq!(Language::ALL.len(), 11);
        assert!(Language::ALL.contains(&Language::TypeScript));
        assert!(Language::ALL.contains(&Language::Text));
    }

    #[test]
    fn creates_renames_and_deletes_workspace_entries_without_overwriting() {
        let root = temporary_workspace("mutations");
        let workspace = Workspace::open(&root).unwrap();
        let source = Path::new("src");
        let created = source.join("details.ts");
        let renamed = source.join("detail-page.ts");

        workspace
            .create_file(&created, "export const details = {};\n")
            .unwrap();
        assert!(
            matches!(
                workspace.create_file(&created, "replace"),
                Err(WorkspaceError::AlreadyExists { .. })
            ),
            "create_file must never overwrite"
        );
        workspace.rename_entry(&created, &renamed).unwrap();
        assert!(!root.join(&created).exists());
        assert!(root.join(&renamed).is_file());
        assert!(
            matches!(
                workspace.rename_entry(&renamed, Path::new("Cargo.toml")),
                Err(WorkspaceError::AlreadyExists { .. })
            ),
            "rename must never overwrite"
        );
        workspace.remove_file(&renamed).unwrap();
        assert!(!root.join(&renamed).exists());

        let empty = Path::new("src/components");
        workspace.create_directory(empty).unwrap();
        assert!(root.join(empty).is_dir());
        assert!(matches!(
            workspace.remove_directory(Path::new("src")),
            Err(WorkspaceError::DirectoryNotEmpty { .. })
        ));
        workspace.remove_directory(empty).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn copies_files_and_directories_without_overwriting() {
        let root = temporary_workspace("copy");
        let workspace = Workspace::open(&root).unwrap();
        let nested = Path::new("src/components/button.ts");
        workspace
            .create_directory(Path::new("src/components"))
            .unwrap();
        workspace
            .create_file(nested, "export const button = true;\n")
            .unwrap();

        let file_copy = Path::new("src/main copy.rs");
        workspace
            .copy_entry(Path::new("src/main.rs"), file_copy)
            .unwrap();
        assert_eq!(
            fs::read_to_string(root.join(file_copy)).unwrap(),
            "fn main() { println!(\"hello\"); }\n"
        );
        assert!(matches!(
            workspace.copy_entry(Path::new("src/main.rs"), file_copy),
            Err(WorkspaceError::AlreadyExists { .. })
        ));

        workspace
            .copy_entry(Path::new("src"), Path::new("src-copy"))
            .unwrap();
        assert_eq!(
            fs::read_to_string(root.join("src-copy/components/button.ts")).unwrap(),
            "export const button = true;\n"
        );
        assert!(root.join("src-copy/main.rs").is_file());
        assert!(matches!(
            workspace.copy_entry(Path::new("src"), Path::new("src/nested-copy")),
            Err(WorkspaceError::Io { .. })
        ));
        assert!(!root.join("src/nested-copy").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_members_and_cleans_up_partial_directory_copies() {
        use std::os::unix::fs::symlink;

        let root = temporary_workspace("copy-symlink");
        let outside = root.with_extension("copy-outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.txt"), "outside").unwrap();
        symlink(&outside, root.join("src/linked")).unwrap();

        let workspace = Workspace::open(&root).unwrap();
        assert!(matches!(
            workspace.copy_entry(Path::new("src"), Path::new("src-copy")),
            Err(WorkspaceError::Io { .. })
        ));
        assert!(!root.join("src-copy").exists());
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escapes_for_reads_writes_and_mutations() {
        use std::os::unix::fs::symlink;

        let root = temporary_workspace("symlink");
        let outside = root.with_extension("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.txt"), "outside").unwrap();
        symlink(&outside, root.join("linked")).unwrap();

        let workspace = Workspace::open(&root).unwrap();
        for relative in [
            Path::new("linked/secret.txt"),
            Path::new("linked/created.txt"),
            Path::new("linked/../linked/secret.txt"),
        ] {
            assert!(matches!(
                workspace.write_text(relative, "updated"),
                Err(WorkspaceError::UnsafePath { .. })
            ));
        }
        assert!(matches!(
            workspace.create_file(Path::new("linked/created.txt"), "new"),
            Err(WorkspaceError::UnsafePath { .. })
        ));
        assert!(matches!(
            workspace.rename_entry(Path::new("Cargo.toml"), Path::new("linked/moved.json5")),
            Err(WorkspaceError::UnsafePath { .. })
        ));
        assert_eq!(
            fs::read_to_string(outside.join("secret.txt")).unwrap(),
            "outside"
        );
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }
}
