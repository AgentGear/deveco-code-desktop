//! Locating resources bundled next to the desktop executable.

use std::path::{Path, PathBuf};

const MACOS_RESOURCES_DIR: &str = "Resources";
const PORTABLE_RESOURCES_DIR: &str = "resources";
const LINUX_APP_DIR: &str = "deveco-code-desktop";

/// Returns the resource root for `executable`.
///
/// Supported layouts:
/// - macOS app bundle: `Contents/MacOS/<exe>` → `Contents/Resources`
/// - portable Windows/Linux package: `<dir>/<exe>` → `<dir>/resources`
/// - Linux system install: `bin/<exe>` → `../share/deveco-code-desktop` or
///   `../lib/deveco-code-desktop`
pub fn resource_directory_for(executable: &Path) -> Option<PathBuf> {
    let directory = executable.parent()?;
    let portable = directory.join(PORTABLE_RESOURCES_DIR);
    if portable.is_dir() {
        return Some(portable);
    }
    if let Some(parent) = directory.parent() {
        let macos = parent.join(MACOS_RESOURCES_DIR);
        if macos.is_dir() {
            return Some(macos);
        }
        for candidate in [
            parent.join("share").join(LINUX_APP_DIR),
            parent.join("lib").join(LINUX_APP_DIR),
        ] {
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temporary_root(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        std::env::temp_dir().join(format!(
            "deveco-bundle-{label}-{}-{nonce}",
            std::process::id()
        ))
    }

    #[test]
    fn resource_directory_supports_macos_bundle_layout() {
        let root = temporary_root("macos");
        let executable = root.join("Contents/MacOS/deveco-code-desktop");
        let resources = root.join("Contents/Resources");
        std::fs::create_dir_all(&resources).unwrap();
        assert_eq!(resource_directory_for(&executable), Some(resources.clone()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resource_directory_supports_portable_win_linux_layout() {
        let root = temporary_root("portable");
        let executable = root.join("DevEco Code Desktop/deveco-code-desktop.exe");
        let resources = root.join("DevEco Code Desktop/resources");
        std::fs::create_dir_all(&resources).unwrap();
        assert_eq!(resource_directory_for(&executable), Some(resources));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resource_directory_supports_linux_share_layout() {
        let root = temporary_root("linux-share");
        let executable = root.join("bin/deveco-code-desktop");
        let resources = root.join("share/deveco-code-desktop");
        std::fs::create_dir_all(&resources).unwrap();
        assert_eq!(resource_directory_for(&executable), Some(resources));
        let _ = std::fs::remove_dir_all(&root);
    }
}
