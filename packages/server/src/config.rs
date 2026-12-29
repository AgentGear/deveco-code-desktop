use std::env;
use std::path::{Path, PathBuf};

/// Runtime configuration gathered from CLI flags and environment variables.
#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub hostname: String,
    pub port: u16,
    pub print_logs: bool,
    pub username: String,
    pub password: Option<String>,
    pub data_dir: PathBuf,
    pub default_directory: PathBuf,
    pub models_path: Option<PathBuf>,
    pub resources_dir: Option<PathBuf>,
    pub config_content: Option<String>,
}

impl ServerConfig {
    pub fn from_env() -> Self {
        let default_directory = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self {
            hostname: "127.0.0.1".to_owned(),
            port: 0,
            print_logs: false,
            username: env::var("DEVECO_SERVER_USERNAME")
                .ok()
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "deveco".to_owned()),
            password: env::var("DEVECO_SERVER_PASSWORD")
                .ok()
                .filter(|value| !value.is_empty()),
            data_dir: default_data_dir(),
            default_directory,
            models_path: default_models_path(),
            resources_dir: default_resources_dir(),
            config_content: env::var("DEVECO_CONFIG_CONTENT").ok(),
        }
    }

    pub fn auth_required(&self) -> bool {
        self.password
            .as_deref()
            .is_some_and(|value| !value.is_empty())
    }

    pub fn store_path(&self) -> PathBuf {
        self.data_dir.join("server").join("sessions.json")
    }

    pub fn auth_path(&self) -> PathBuf {
        self.data_dir.join("auth.json")
    }

    pub fn agreement_path(&self) -> PathBuf {
        self.data_dir.join("server").join("agreement.json")
    }

    pub fn directory_or_default(&self, requested: Option<&str>) -> PathBuf {
        match requested.map(str::trim).filter(|value| !value.is_empty()) {
            Some(directory) => PathBuf::from(directory),
            None => self.default_directory.clone(),
        }
    }
}

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .or_else(|| env::var_os("USERPROFILE").filter(|value| !value.is_empty()))
        .map(PathBuf::from)
}

pub fn default_data_dir() -> PathBuf {
    if let Some(explicit) = env::var_os("DEVECO_SERVER_DATA_DIR")
        .or_else(|| env::var_os("DEVECO_DATA_DIR"))
        .filter(|value| !value.is_empty())
    {
        return PathBuf::from(explicit);
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = home_dir() {
            return home.join("Library/Application Support/deveco-code");
        }
    }
    if let Some(xdg) = env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty()) {
        return PathBuf::from(xdg).join("deveco-code");
    }
    if let Some(home) = home_dir() {
        return home.join(".local/share/deveco-code");
    }
    env::temp_dir().join("deveco-code")
}

pub fn default_models_path() -> Option<PathBuf> {
    if let Some(explicit) = env::var_os("DEVECO_MODELS_PATH")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        && explicit.is_file()
    {
        return Some(explicit);
    }
    let mut candidates = Vec::new();
    if let Ok(executable) = env::current_exe()
        && let Some(directory) = executable.parent()
    {
        // Packaged layout: <agent>/bin/deveco-server + <agent>/resources/models.dev.json
        candidates.push(directory.join("../resources/models.dev.json"));
        candidates.push(directory.join("resources/models.dev.json"));
    }
    candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/models.dev.json"));
    candidates
        .into_iter()
        .find(|candidate| candidate.is_file())
        .map(|candidate| candidate.canonicalize().unwrap_or(candidate))
}

/// Directory holding bundled resources (skills, prompts, model catalogs).
///
/// Packaged layout: `<agent>/bin/deveco-server` + `<agent>/resources/...`.
pub fn default_resources_dir() -> Option<PathBuf> {
    if let Some(explicit) = env::var_os("DEVECO_SERVER_RESOURCES_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        && explicit.is_dir()
    {
        return Some(explicit);
    }
    let mut candidates = Vec::new();
    if let Ok(executable) = env::current_exe()
        && let Some(directory) = executable.parent()
    {
        candidates.push(directory.join("../resources"));
        candidates.push(directory.join("resources"));
    }
    candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("resources"));
    candidates
        .into_iter()
        .find(|candidate| candidate.is_dir())
        .map(|candidate| candidate.canonicalize().unwrap_or(candidate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_is_required_only_with_a_password() {
        let mut config = ServerConfig::from_env();
        config.password = Some("secret".to_owned());
        assert!(config.auth_required());
        config.password = Some(String::new());
        assert!(!config.auth_required());
        config.password = None;
        assert!(!config.auth_required());
    }

    #[test]
    fn directory_query_falls_back_to_default() {
        let mut config = ServerConfig::from_env();
        config.default_directory = PathBuf::from("/tmp/default");
        assert_eq!(
            config.directory_or_default(Some("/tmp/explicit")),
            PathBuf::from("/tmp/explicit")
        );
        assert_eq!(
            config.directory_or_default(Some("  ")),
            PathBuf::from("/tmp/default")
        );
        assert_eq!(
            config.directory_or_default(None),
            PathBuf::from("/tmp/default")
        );
    }
}
