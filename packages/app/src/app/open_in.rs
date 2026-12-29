use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExternalApp {
    FileManager,
    Terminal,
    DefaultApp,
    VsCode,
    Cursor,
    Zed,
    Iterm2,
    Ghostty,
    Warp,
    Xcode,
    AndroidStudio,
    SublimeText,
}

const OPENABLE_APPS: [ExternalApp; 10] = [
    ExternalApp::Terminal,
    ExternalApp::VsCode,
    ExternalApp::Cursor,
    ExternalApp::Zed,
    ExternalApp::Iterm2,
    ExternalApp::Ghostty,
    ExternalApp::Warp,
    ExternalApp::Xcode,
    ExternalApp::AndroidStudio,
    ExternalApp::SublimeText,
];

impl ExternalApp {
    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::FileManager => "file-manager",
            Self::Terminal => "terminal",
            Self::DefaultApp => "default",
            Self::VsCode => "vscode",
            Self::Cursor => "cursor",
            Self::Zed => "zed",
            Self::Iterm2 => "iterm2",
            Self::Ghostty => "ghostty",
            Self::Warp => "warp",
            Self::Xcode => "xcode",
            Self::AndroidStudio => "android-studio",
            Self::SublimeText => "sublime-text",
        }
    }

    pub(super) fn from_id(id: &str) -> Option<Self> {
        match id {
            "file-manager" => Some(Self::FileManager),
            "terminal" => Some(Self::Terminal),
            "default" => Some(Self::DefaultApp),
            "vscode" => Some(Self::VsCode),
            "cursor" => Some(Self::Cursor),
            "zed" => Some(Self::Zed),
            "iterm2" => Some(Self::Iterm2),
            "ghostty" => Some(Self::Ghostty),
            "warp" => Some(Self::Warp),
            "xcode" => Some(Self::Xcode),
            "android-studio" => Some(Self::AndroidStudio),
            "sublime-text" => Some(Self::SublimeText),
            _ => None,
        }
    }

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::FileManager => file_manager_name(),
            Self::Terminal => "终端",
            Self::DefaultApp => "默认应用",
            Self::VsCode => "Visual Studio Code",
            Self::Cursor => "Cursor",
            Self::Zed => "Zed",
            Self::Iterm2 => "iTerm2",
            Self::Ghostty => "Ghostty",
            Self::Warp => "Warp",
            Self::Xcode => "Xcode",
            Self::AndroidStudio => "Android Studio",
            Self::SublimeText => "Sublime Text",
        }
    }

    pub(super) fn menu_label(self) -> String {
        match self {
            Self::FileManager => format!("在 {} 中显示", self.label()),
            Self::Terminal => "在终端中打开".to_owned(),
            Self::DefaultApp => "用默认应用打开".to_owned(),
            _ => format!("用 {} 打开", self.label()),
        }
    }

    const fn mac_bundle(self) -> Option<&'static str> {
        match self {
            Self::Terminal => Some("com.apple.Terminal"),
            Self::VsCode => Some("com.microsoft.VSCode"),
            Self::Cursor => Some("com.todesktop.230313mzl4w4u92"),
            Self::Zed => Some("dev.zed.Zed"),
            Self::Iterm2 => Some("com.googlecode.iterm2"),
            Self::Ghostty => Some("com.mitchellh.ghostty"),
            Self::Warp => Some("dev.warp.Warp-Stable"),
            Self::Xcode => Some("com.apple.dt.Xcode"),
            Self::AndroidStudio => Some("com.google.android.studio"),
            Self::SublimeText => Some("com.sublimetext.4"),
            Self::FileManager | Self::DefaultApp => None,
        }
    }

    const fn linux_command(self) -> Option<&'static str> {
        match self {
            Self::Terminal => Some("x-terminal-emulator"),
            Self::VsCode => Some("code"),
            Self::Cursor => Some("cursor"),
            Self::Zed => Some("zed"),
            Self::Ghostty => Some("ghostty"),
            Self::AndroidStudio => Some("studio"),
            Self::SublimeText => Some("subl"),
            _ => None,
        }
    }

    const fn windows_command(self) -> Option<&'static str> {
        match self {
            Self::Terminal => Some("wt"),
            Self::VsCode => Some("code"),
            Self::Cursor => Some("cursor"),
            Self::Zed => Some("zed"),
            Self::AndroidStudio => Some("studio64.exe"),
            Self::SublimeText => Some("subl"),
            _ => None,
        }
    }

    pub(super) const fn opens_directory(self) -> bool {
        matches!(
            self,
            Self::Terminal | Self::Iterm2 | Self::Ghostty | Self::Warp
        )
    }

    const fn opens_project(self) -> bool {
        matches!(self, Self::VsCode | Self::Cursor | Self::Zed)
    }
}

const fn file_manager_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "Finder"
    } else if cfg!(target_os = "windows") {
        "文件资源管理器"
    } else {
        "文件管理器"
    }
}

pub(super) fn installed_apps() -> Vec<ExternalApp> {
    #[cfg(target_os = "macos")]
    let installed = |app| mac_app_installed(app);
    #[cfg(not(target_os = "macos"))]
    let installed = |app| non_mac_app_installed(app);
    installed_apps_with(installed)
}

fn installed_apps_with(mut installed: impl FnMut(ExternalApp) -> bool) -> Vec<ExternalApp> {
    let mut apps = vec![ExternalApp::FileManager];
    for app in OPENABLE_APPS {
        if installed(app) {
            apps.push(app);
        }
    }
    apps
}

#[cfg(target_os = "macos")]
fn mac_app_installed(app: ExternalApp) -> bool {
    let bundles: &[&str] = match app {
        ExternalApp::Terminal => &["Terminal.app"],
        ExternalApp::VsCode => &[
            "Visual Studio Code.app",
            "Visual Studio Code - Insiders.app",
        ],
        ExternalApp::Cursor => &["Cursor.app"],
        ExternalApp::Zed => &["Zed.app"],
        ExternalApp::Iterm2 => &["iTerm.app"],
        ExternalApp::Ghostty => &["Ghostty.app"],
        ExternalApp::Warp => &["Warp.app"],
        ExternalApp::Xcode => &["Xcode.app"],
        ExternalApp::AndroidStudio => &["Android Studio.app"],
        ExternalApp::SublimeText => &["Sublime Text.app"],
        ExternalApp::FileManager | ExternalApp::DefaultApp => return false,
    };
    let mut roots = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
        PathBuf::from("/System/Applications/Utilities"),
    ];
    if let Some(home) = env::var_os("HOME") {
        roots.push(PathBuf::from(home).join("Applications"));
    }
    roots
        .iter()
        .any(|root| bundles.iter().any(|bundle| root.join(bundle).exists()))
}

#[cfg(not(target_os = "macos"))]
fn non_mac_app_installed(app: ExternalApp) -> bool {
    let candidates: &[&str] = match app {
        ExternalApp::Terminal if cfg!(target_os = "windows") => &["wt.exe", "wt"],
        ExternalApp::Terminal => &[
            "x-terminal-emulator",
            "gnome-terminal",
            "konsole",
            "kitty",
            "alacritty",
            "foot",
        ],
        ExternalApp::VsCode => &["code"],
        ExternalApp::Cursor => &["cursor"],
        ExternalApp::Zed => &["zed"],
        ExternalApp::Ghostty => &["ghostty"],
        ExternalApp::AndroidStudio if cfg!(target_os = "windows") => &["studio64.exe"],
        ExternalApp::AndroidStudio => &["studio"],
        ExternalApp::SublimeText if cfg!(target_os = "windows") => &["subl.exe", "subl"],
        ExternalApp::SublimeText => &["subl"],
        _ => return false,
    };
    executable_in_path(candidates)
}

#[cfg(not(target_os = "macos"))]
fn executable_in_path(candidates: &[&str]) -> bool {
    let Some(path) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&path).any(|directory| {
        candidates.iter().any(|candidate| {
            let path = directory.join(candidate);
            if path.is_file() {
                return true;
            }
            cfg!(target_os = "windows")
                && ["exe", "cmd", "bat"]
                    .iter()
                    .any(|extension| directory.join(format!("{candidate}.{extension}")).is_file())
        })
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpenPlatform {
    MacOs,
    Windows,
    Linux,
}

fn current_platform() -> OpenPlatform {
    if cfg!(target_os = "macos") {
        OpenPlatform::MacOs
    } else if cfg!(target_os = "windows") {
        OpenPlatform::Windows
    } else {
        OpenPlatform::Linux
    }
}

#[derive(Debug, PartialEq, Eq)]
struct TargetLayout {
    path: PathBuf,
    directory: PathBuf,
    is_dir: bool,
    project_root: Option<PathBuf>,
}

fn target_layout(
    target: &Path,
    is_dir: bool,
    workspace_root: Option<&Path>,
    workspace_is_dir: bool,
) -> Result<TargetLayout, String> {
    if !target.is_absolute() {
        return Err(format!("外部打开需要绝对路径：{}", target.display()));
    }
    let directory = if is_dir {
        target.to_path_buf()
    } else {
        target
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| format!("无法确定 {} 所在目录", target.display()))?
    };
    let project_root = workspace_root
        .filter(|root| workspace_is_dir && *root != target && target.starts_with(root))
        .map(Path::to_path_buf);
    Ok(TargetLayout {
        path: target.to_path_buf(),
        directory,
        is_dir,
        project_root,
    })
}

#[derive(Debug, PartialEq, Eq)]
struct LaunchSpec {
    program: OsString,
    args: Vec<OsString>,
    current_dir: Option<PathBuf>,
    wait: bool,
}

fn launch_spec(
    platform: OpenPlatform,
    app: ExternalApp,
    layout: &TargetLayout,
) -> Result<LaunchSpec, String> {
    match platform {
        OpenPlatform::MacOs => mac_launch_spec(app, layout),
        OpenPlatform::Windows => windows_launch_spec(app, layout),
        OpenPlatform::Linux => linux_launch_spec(app, layout),
    }
}

fn mac_launch_spec(app: ExternalApp, layout: &TargetLayout) -> Result<LaunchSpec, String> {
    let mut args = Vec::new();
    let program = OsString::from("/usr/bin/open");
    match app {
        ExternalApp::FileManager => {
            args.extend([OsString::from("-R"), OsString::from("--")]);
            args.push(layout.path.clone().into_os_string());
        }
        ExternalApp::DefaultApp => {
            args.extend([OsString::from("--")]);
            args.push(layout.path.clone().into_os_string());
        }
        _ => {
            let bundle = app
                .mac_bundle()
                .ok_or_else(|| format!("{} 不支持 macOS 外部打开", app.label()))?;
            args.extend([
                OsString::from("-b"),
                OsString::from(bundle),
                OsString::from("--"),
            ]);
            if app.opens_directory() {
                args.push(layout.directory.clone().into_os_string());
            } else {
                if !layout.is_dir
                    && app.opens_project()
                    && let Some(root) = layout.project_root.as_ref()
                {
                    args.push(root.as_os_str().to_owned());
                }
                args.push(layout.path.clone().into_os_string());
            }
        }
    }
    Ok(LaunchSpec {
        program,
        args,
        current_dir: None,
        wait: true,
    })
}

fn windows_launch_spec(app: ExternalApp, layout: &TargetLayout) -> Result<LaunchSpec, String> {
    let (program, args, current_dir) = match app {
        ExternalApp::FileManager => (
            "explorer.exe",
            vec![OsString::from(format!(
                "/select,{}",
                layout.path.to_string_lossy()
            ))],
            None,
        ),
        ExternalApp::DefaultApp => (
            "explorer.exe",
            vec![layout.path.clone().into_os_string()],
            None,
        ),
        ExternalApp::Terminal => (
            "wt",
            vec![
                OsString::from("-d"),
                layout.directory.clone().into_os_string(),
            ],
            None,
        ),
        _ => {
            let program = app
                .windows_command()
                .ok_or_else(|| format!("{} 不支持 Windows 外部打开", app.label()))?;
            let mut args = Vec::new();
            if !layout.is_dir
                && app.opens_project()
                && let Some(root) = layout.project_root.as_ref()
            {
                args.push(root.as_os_str().to_owned());
            }
            args.push(if app.opens_directory() {
                layout.directory.clone().into_os_string()
            } else {
                layout.path.clone().into_os_string()
            });
            (program, args, None)
        }
    };
    Ok(LaunchSpec {
        program: program.into(),
        args,
        current_dir,
        wait: true,
    })
}

fn linux_launch_spec(app: ExternalApp, layout: &TargetLayout) -> Result<LaunchSpec, String> {
    let mut args = Vec::new();
    let (program, current_dir) = match app {
        ExternalApp::FileManager => ("xdg-open", None),
        ExternalApp::DefaultApp => ("xdg-open", None),
        ExternalApp::Terminal => (
            app.linux_command()
                .ok_or_else(|| format!("{} 不支持 Linux 外部打开", app.label()))?,
            Some(layout.directory.clone()),
        ),
        _ => (
            app.linux_command()
                .ok_or_else(|| format!("{} 不支持 Linux 外部打开", app.label()))?,
            None,
        ),
    };
    match app {
        ExternalApp::FileManager => args.push(layout.directory.clone().into_os_string()),
        ExternalApp::Terminal => {}
        _ => {
            if !layout.is_dir
                && app.opens_project()
                && let Some(root) = layout.project_root.as_ref()
            {
                args.push(root.as_os_str().to_owned());
            }
            args.push(layout.path.clone().into_os_string());
        }
    }
    Ok(LaunchSpec {
        program: program.into(),
        args,
        current_dir,
        wait: false,
    })
}

pub(super) fn open(
    target: &Path,
    workspace_root: Option<&Path>,
    app: ExternalApp,
) -> Result<(), String> {
    let metadata = fs::symlink_metadata(target)
        .map_err(|error| format!("无法访问 {}：{error}", target.display()))?;
    let workspace_is_dir = workspace_root
        .is_some_and(|root| fs::metadata(root).is_ok_and(|metadata| metadata.is_dir()));
    let layout = target_layout(target, metadata.is_dir(), workspace_root, workspace_is_dir)?;
    let spec = launch_spec(current_platform(), app, &layout)?;
    if rune::is_headless() {
        return Ok(());
    }
    run_launch(spec)
}

fn run_launch(spec: LaunchSpec) -> Result<(), String> {
    let mut command = Command::new(&spec.program);
    command.args(&spec.args);
    if let Some(directory) = spec.current_dir.as_ref() {
        command.current_dir(directory);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    hide_console_window(&mut command);
    if !spec.wait {
        command
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())?;
        return Ok(());
    }
    let output = command
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if detail.is_empty() {
        Err(format!("进程退出状态：{}", output.status))
    } else {
        Err(detail.chars().take(240).collect())
    }
}

/// Console shims (`code`, `cursor`, `subl`, `cmd`) launched from a GUI process
/// open a visible console window on Windows unless `CREATE_NO_WINDOW` is set.
#[cfg(windows)]
fn hide_console_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x0800_0000);
}

#[cfg(not(windows))]
fn hide_console_window(_command: &mut Command) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn absolute_test_path(relative: &str) -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(r"C:\").join(relative)
        } else {
            PathBuf::from("/").join(relative)
        }
    }

    #[test]
    fn app_ids_round_trip() {
        for app in [
            ExternalApp::FileManager,
            ExternalApp::Terminal,
            ExternalApp::DefaultApp,
            ExternalApp::VsCode,
            ExternalApp::Cursor,
            ExternalApp::Zed,
            ExternalApp::Iterm2,
            ExternalApp::Ghostty,
            ExternalApp::Warp,
            ExternalApp::Xcode,
            ExternalApp::AndroidStudio,
            ExternalApp::SublimeText,
        ] {
            assert_eq!(ExternalApp::from_id(app.id()), Some(app));
        }
        assert_eq!(ExternalApp::from_id("unknown"), None);
    }

    #[test]
    fn installed_apps_keep_the_file_manager_and_filter_other_entries() {
        let apps =
            installed_apps_with(|app| matches!(app, ExternalApp::Terminal | ExternalApp::Zed));
        assert_eq!(
            apps,
            vec![
                ExternalApp::FileManager,
                ExternalApp::Terminal,
                ExternalApp::Zed
            ]
        );
        assert_eq!(
            installed_apps_with(|_| false),
            vec![ExternalApp::FileManager]
        );
    }

    #[test]
    fn file_target_uses_its_parent_and_workspace_as_project_context() {
        let root = absolute_test_path("workspace");
        let target = root.join("src/main.ts");
        let layout = target_layout(&target, false, Some(&root), true).unwrap();
        assert_eq!(layout.directory, root.join("src"));
        assert_eq!(layout.project_root.as_deref(), Some(root.as_path()));

        let folder = root.join("src");
        let layout = target_layout(&folder, true, Some(&root), true).unwrap();
        assert_eq!(layout.directory, folder);
        assert_eq!(layout.project_root.as_deref(), Some(root.as_path()));

        let outside = absolute_test_path("elsewhere/file.ts");
        let layout = target_layout(&outside, false, Some(&root), true).unwrap();
        assert_eq!(layout.directory, absolute_test_path("elsewhere"));
        assert_eq!(layout.project_root, None);
    }

    #[test]
    fn relative_targets_are_rejected() {
        let error = target_layout(Path::new("src/main.ts"), false, None, false).unwrap_err();
        assert!(error.contains("绝对路径"));
    }

    #[test]
    fn mac_launch_specs_reveal_open_in_terminal_and_preserve_project_context() {
        let root = absolute_test_path("workspace");
        let target = root.join("src/main.ts");
        let layout = target_layout(&target, false, Some(&root), true).unwrap();

        let reveal = launch_spec(OpenPlatform::MacOs, ExternalApp::FileManager, &layout).unwrap();
        assert_eq!(reveal.program, "/usr/bin/open");
        assert_eq!(
            reveal.args,
            vec![
                OsString::from("-R"),
                OsString::from("--"),
                target.as_os_str().to_owned()
            ]
        );

        let terminal = launch_spec(OpenPlatform::MacOs, ExternalApp::Terminal, &layout).unwrap();
        assert_eq!(
            terminal.args,
            vec![
                OsString::from("-b"),
                OsString::from("com.apple.Terminal"),
                OsString::from("--"),
                root.join("src").into_os_string()
            ]
        );

        let editor = launch_spec(OpenPlatform::MacOs, ExternalApp::VsCode, &layout).unwrap();
        assert_eq!(
            editor.args,
            vec![
                OsString::from("-b"),
                OsString::from("com.microsoft.VSCode"),
                OsString::from("--"),
                root.as_os_str().to_owned(),
                target.as_os_str().to_owned()
            ]
        );
    }

    #[test]
    fn opening_a_directory_in_an_editor_does_not_duplicate_the_project_root() {
        let root = absolute_test_path("workspace");
        let layout = target_layout(&root, true, None, false).unwrap();
        let editor = launch_spec(OpenPlatform::MacOs, ExternalApp::Zed, &layout).unwrap();
        assert_eq!(
            editor.args,
            vec![
                OsString::from("-b"),
                OsString::from("dev.zed.Zed"),
                OsString::from("--"),
                root.as_os_str().to_owned()
            ]
        );
    }
}
