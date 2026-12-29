//! DevEco Studio environment discovery for HarmonyOS tooling.
//!
//! Mirrors upstream `tool/lib/env.ts`: resolves `DEVECO_HOME`, its SDK path and
//! the `node` / `ohpm` / `hvigor` PATH entries so `devecocli`, `hvigorw` and
//! `hdc` work from the agent shell.

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn binary_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

fn toolchains_path(home: &Path) -> PathBuf {
    home.join("sdk")
        .join("default")
        .join("openharmony")
        .join("toolchains")
}

fn node_path(home: &Path) -> PathBuf {
    if cfg!(windows) {
        home.join("tools/node/node.exe")
    } else {
        home.join("tools/node/bin/node")
    }
}

fn product_info_path(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Resources/product-info.json")
    } else {
        home.join("product-info.json")
    }
}

fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let trimmed = text.trim().trim_start_matches('v');
    let mut parts = trimmed.split('.');
    let major = parts
        .next()?
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect::<String>();
    let minor = parts
        .next()
        .unwrap_or("0")
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect::<String>();
    let patch = parts
        .next()
        .unwrap_or("0")
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect::<String>();
    Some((
        major.parse().ok()?,
        minor.parse().unwrap_or(0),
        patch.parse().unwrap_or(0),
    ))
}

fn studio_version_ok(home: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(product_info_path(home)) else {
        // Some installations omit product-info.json; keep the directory usable.
        return true;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return true;
    };
    let Some(version) = value["version"].as_str().and_then(parse_version) else {
        return true;
    };
    version >= (6, 0, 0)
}

fn resolve_candidate(home: &Path) -> Option<PathBuf> {
    let trimmed = home.to_string_lossy().trim().to_owned();
    if trimmed.is_empty() {
        return None;
    }
    let mut candidates = vec![home.to_path_buf()];
    if !cfg!(windows) && home.file_name().and_then(|name| name.to_str()) != Some("Contents") {
        candidates.push(home.join("Contents"));
    }
    candidates.into_iter().find(|candidate| {
        candidate.is_dir() && node_path(candidate).exists() && studio_version_ok(candidate)
    })
}

fn default_candidates() -> Vec<PathBuf> {
    if cfg!(target_os = "macos") {
        return vec![
            PathBuf::from("/Applications/DevEco-Studio.app"),
            PathBuf::from("/Applications/DevEco Studio.app"),
        ];
    }
    if cfg!(windows) {
        let mut candidates = vec![
            PathBuf::from("D:\\DevEco Studio"),
            PathBuf::from("C:\\Program Files\\Huawei\\DevEco Studio"),
            PathBuf::from("C:\\Program Files\\DevEco Studio"),
            PathBuf::from("C:\\Program Files (x86)\\DevEco Studio"),
        ];
        if let Some(home) = env::var_os("USERPROFILE").filter(|value| !value.is_empty()) {
            candidates.push(PathBuf::from(home).join("DevEco Studio"));
        }
        return candidates;
    }
    let mut candidates = Vec::new();
    if let Some(home) = env::var_os("HOME").filter(|value| !value.is_empty()) {
        let home = PathBuf::from(home);
        candidates.push(home.join("devecostudio"));
        candidates.push(home.join("DevEco-Studio"));
    }
    candidates
}

fn saved_home(data_dir: Option<&Path>) -> Option<PathBuf> {
    let data_dir = data_dir?;
    let path = data_dir.join("deveco-home.json");
    let text = std::fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let raw = value["deveco_home"].as_str()?.trim();
    (!raw.is_empty()).then(|| PathBuf::from(raw))
}

/// Resolve DevEco Studio's `Contents` / install root, matching upstream search order.
pub fn resolve_home(data_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(explicit) = env::var_os("DEVECO_HOME").filter(|value| !value.is_empty())
        && let Some(resolved) = resolve_candidate(&PathBuf::from(explicit))
    {
        return Some(resolved);
    }
    if let Some(saved) = saved_home(data_dir)
        && let Some(resolved) = resolve_candidate(&saved)
    {
        return Some(resolved);
    }
    default_candidates()
        .into_iter()
        .find_map(|candidate| resolve_candidate(&candidate))
}

pub fn sdk_path(home: &Path) -> PathBuf {
    home.join("sdk")
}

fn path_extras(home: Option<&Path>, shims: Option<&Path>) -> Vec<PathBuf> {
    let mut extras: Vec<PathBuf> = Vec::new();
    if let Some(home) = home {
        if cfg!(windows) {
            extras.push(home.join("tools/node"));
        } else {
            extras.push(home.join("tools/node/bin"));
        }
        extras.push(home.join("tools/ohpm/bin"));
        extras.push(home.join("tools/hvigor/bin"));
        extras.push(toolchains_path(home));
    }
    if let Some(shims) = shims {
        extras.push(shims.to_path_buf());
    }
    extras
}

/// Environment variables injected into agent shell commands and checkers.
pub fn environment(data_dir: Option<&Path>) -> Vec<(String, String)> {
    let separator = if cfg!(windows) { ";" } else { ":" };
    let existing = env::var("PATH").unwrap_or_default();
    let home = resolve_home(data_dir);
    // `devecocli` / `hdc` shims written by DevEco Code live in the user cache.
    let shims = env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(|user_home| PathBuf::from(user_home).join(".cache/deveco/bin"))
        .filter(|path| path.is_dir());
    let extras = path_extras(home.as_deref(), shims.as_deref());
    if home.is_none() && extras.is_empty() {
        return Vec::new();
    }
    let mut parts: Vec<String> = extras
        .into_iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    if !existing.is_empty() {
        parts.push(existing);
    }
    let mut envs = Vec::new();
    if let Some(home) = home {
        envs.push((
            "DEVECO_HOME".to_owned(),
            home.to_string_lossy().into_owned(),
        ));
        envs.push((
            "DEVECO_SDK_HOME".to_owned(),
            sdk_path(&home).to_string_lossy().into_owned(),
        ));
    }
    envs.push(("PATH".to_owned(), parts.join(separator)));
    envs
}

/// Variables owned by another DevEco Code host (DevEco Studio's `deveco acp`
/// or its hdc guard). Inheriting them makes `devecocli` talk to a guard socket
/// that does not belong to this IDE, leaving `hdc list targets` empty while an
/// emulator boots.
const FOREIGN_ENV_KEYS: &[&str] = &[
    "DEVECO_CLIENT",
    "DEVECO_PID",
    "DEVECO_RUNTIME_MODE",
    "DEVECO_SOURCE_TYPE",
    "DEVECO_SOURCE_VERSION",
    "DEVECO_PLUGIN_VERSION",
    "DEVECO_SERVER_USERNAME",
    "DEVECO_SERVER_PASSWORD",
    "DEVECO_CODE_HDC_ENDPOINT",
    "DEVECO_CODE_HDC_TOKEN",
    "DEVECO_CODE_HDC_SESSION",
    "DEVECO_CODE_HDC_CALL",
    "DEVECO_CODE_CLI_EVENT_FILE",
    "DEVECO_CODE_AUTH_DIR",
    "DEVECO_STORAGE_ROOT",
    "DEVECO_HARNESS_NODE",
    "DEVECO_PRINT_LOGS",
    "DEVECO_ALWAYS_ACCEPT_AGREEMENT",
    "DEVECO_DISABLE_MEMORY",
];

fn strip_foreign_environment(command: &mut Command) {
    for key in FOREIGN_ENV_KEYS {
        command.env_remove(key);
    }
}

#[cfg(windows)]
fn hide_console_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x0800_0000);
}

#[cfg(not(windows))]
fn hide_console_window(_command: &mut Command) {}

/// Apply the DevEco environment to a command, returns the resolved home.
pub fn apply(command: &mut std::process::Command, data_dir: Option<&Path>) -> Option<PathBuf> {
    strip_foreign_environment(command);
    let home = resolve_home(data_dir);
    for (key, value) in environment(data_dir) {
        command.env(key, value);
    }
    home
}

/// Best-effort warm-up that starts the SDK `hdc` server before the emulator
/// boots. `hdc start` returns immediately once the daemon is listening; when
/// no server is running the emulator's own hdc client never becomes reachable.
pub fn ensure_hdc_server(data_dir: Option<&Path>) -> bool {
    let Some(hdc) = hdc_binary(data_dir) else {
        return false;
    };
    let mut command = Command::new(hdc);
    command
        .arg("start")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    hide_console_window(&mut command);
    apply(&mut command, data_dir);
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                if started.elapsed() > Duration::from_secs(5) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return false,
        }
    }
}

pub fn tool_binary(home: &Path, name: &str) -> PathBuf {
    home.join("tools")
        .join(name)
        .join("bin")
        .join(binary_name(name))
}

/// Node binary bundled with DevEco Studio, falling back to `node` on PATH.
pub fn node_binary(data_dir: Option<&Path>) -> PathBuf {
    resolve_home(data_dir)
        .map(|home| node_path(&home))
        .filter(|path| path.exists())
        .unwrap_or_else(|| PathBuf::from("node"))
}

/// hdc binary bundled with the HarmonyOS SDK, when DevEco Studio is found.
pub fn hdc_binary(data_dir: Option<&Path>) -> Option<PathBuf> {
    let home = resolve_home(data_dir)?;
    let path = toolchains_path(&home).join(binary_name("hdc"));
    path.exists().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_studio_versions() {
        assert_eq!(parse_version("6.1.0"), Some((6, 1, 0)));
        assert_eq!(parse_version("26.0.1.290"), Some((26, 0, 1)));
        assert_eq!(parse_version("v5.0.13"), Some((5, 0, 13)));
        assert!(parse_version("6.1.0") >= parse_version("6.0.0"));
    }

    #[test]
    fn path_extras_put_toolchains_before_cache_shims() {
        let home = Path::new("/studio");
        let shims = Path::new("/shims");
        let extras = path_extras(Some(home), Some(shims));
        let toolchains = toolchains_path(home);
        let toolchains_index = extras.iter().position(|path| path == &toolchains).unwrap();
        let shims_index = extras.iter().position(|path| path == shims).unwrap();
        assert!(toolchains_index < shims_index);
        assert_eq!(extras.last(), Some(&shims.to_path_buf()));
    }

    #[test]
    fn apply_strips_foreign_deveco_environment() {
        let mut command = Command::new("true");
        command.env("DEVECO_CLIENT", "acp");
        command.env("DEVECO_CODE_HDC_ENDPOINT", "/tmp/guard.sock");
        command.env("DEVECO_HOME", "/studio");
        strip_foreign_environment(&mut command);
        let present: Vec<String> = command
            .get_envs()
            .filter_map(|(key, value)| value.map(|_| key.to_string_lossy().into_owned()))
            .collect();
        assert!(!present.iter().any(|key| key == "DEVECO_CLIENT"));
        assert!(!present.iter().any(|key| key == "DEVECO_CODE_HDC_ENDPOINT"));
        assert!(present.iter().any(|key| key == "DEVECO_HOME"));
    }
}
