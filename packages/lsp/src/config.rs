use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

const CONFIG_RELATIVE_PATHS: [&str; 2] = [".deveco/lsp.json", ".rune/lsp.json"];

#[derive(Clone, Debug, PartialEq)]
pub struct LspServerSpec {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub extensions: BTreeMap<String, String>,
    pub initialization_options: Option<Value>,
}

impl LspServerSpec {
    pub fn language_id_for(&self, path: &Path) -> Option<&str> {
        let extension = path.extension()?.to_string_lossy().to_ascii_lowercase();
        self.extensions
            .get(&format!(".{extension}"))
            .map(String::as_str)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LspServerConfig {
    pub servers: Vec<LspServerSpec>,
    pub source: Option<PathBuf>,
    pub warnings: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawServerConfig {
    #[serde(default)]
    servers: Vec<RawServer>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawServer {
    #[serde(default)]
    name: String,
    #[serde(default)]
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    extensions: BTreeMap<String, String>,
    #[serde(default)]
    initialization_options: Option<Value>,
}

/// Reads `.deveco/lsp.json` (falling back to legacy `.rune/lsp.json`), or
/// discovers locally installed built-in servers when the workspace does not
/// define its own configuration.
pub fn discover_server_config(root: &Path) -> LspServerConfig {
    for relative in CONFIG_RELATIVE_PATHS {
        let path = root.join(relative);
        if !path.exists() {
            continue;
        }
        return match fs::read_to_string(&path) {
            Ok(text) => match parse_server_config(&text, &path) {
                Ok(config) => config,
                Err(error) => LspServerConfig {
                    source: Some(path),
                    warnings: vec![error],
                    ..LspServerConfig::default()
                },
            },
            Err(error) => LspServerConfig {
                source: Some(path.clone()),
                warnings: vec![format!("无法读取 LSP 配置 {}：{error}", path.display())],
                ..LspServerConfig::default()
            },
        };
    }
    let servers = builtin_server_specs()
        .into_iter()
        .filter(|server| executable_available(&server.command))
        .collect();
    LspServerConfig {
        servers,
        source: None,
        warnings: Vec::new(),
    }
}

pub fn parse_server_config(text: &str, source: &Path) -> Result<LspServerConfig, String> {
    let raw: RawServerConfig = serde_json::from_str(text)
        .map_err(|error| format!("无法解析 LSP 配置 {}：{error}", source.display()))?;
    let mut servers = Vec::new();
    let mut claimed = BTreeSet::new();
    let mut warnings = Vec::new();
    for (index, raw) in raw.servers.into_iter().enumerate() {
        let command = raw.command.trim().to_owned();
        if command.is_empty() {
            warnings.push(format!("第 {} 个语言服务器缺少 command，已跳过", index + 1));
            continue;
        }
        let name = if raw.name.trim().is_empty() {
            format!("Language Server {}", index + 1)
        } else {
            raw.name.trim().to_owned()
        };
        let mut extensions = BTreeMap::new();
        for (extension, language_id) in raw.extensions {
            let Some(extension) = normalize_extension(&extension) else {
                warnings.push(format!("{name} 的扩展名 `{extension}` 无效，已跳过"));
                continue;
            };
            let language_id = language_id.trim();
            if language_id.is_empty() {
                warnings.push(format!("{name} 的 {extension} 缺少 languageId，已跳过"));
                continue;
            }
            if !claimed.insert(extension.clone()) {
                warnings.push(format!("扩展名 {extension} 已由其他服务器处理"));
                continue;
            }
            extensions.insert(extension, language_id.to_owned());
        }
        if extensions.is_empty() {
            warnings.push(format!("{name} 没有可用的文件扩展名，已跳过"));
            continue;
        }
        servers.push(LspServerSpec {
            name,
            command,
            args: raw.args,
            env: raw.env,
            extensions,
            initialization_options: raw.initialization_options,
        });
    }
    Ok(LspServerConfig {
        servers,
        source: Some(source.to_path_buf()),
        warnings,
    })
}

fn normalize_extension(raw: &str) -> Option<String> {
    let value = raw.trim().trim_start_matches('*').to_ascii_lowercase();
    if value.is_empty() || value == "." {
        return None;
    }
    Some(if value.starts_with('.') {
        value
    } else {
        format!(".{value}")
    })
}

fn builtin_server_specs() -> Vec<LspServerSpec> {
    vec![
        builtin("Rust", "rust-analyzer", &[], &[(".rs", "rust")]),
        builtin(
            "TypeScript / JavaScript",
            "typescript-language-server",
            &["--stdio"],
            &[
                (".ts", "typescript"),
                (".tsx", "typescriptreact"),
                (".mts", "typescript"),
                (".cts", "typescript"),
                (".js", "javascript"),
                (".jsx", "javascriptreact"),
                (".mjs", "javascript"),
                (".cjs", "javascript"),
            ],
        ),
        builtin(
            "C / C++",
            "clangd",
            &[],
            &[
                (".c", "c"),
                (".h", "c"),
                (".cc", "cpp"),
                (".cpp", "cpp"),
                (".cxx", "cpp"),
                (".hpp", "cpp"),
                (".hh", "cpp"),
                (".hxx", "cpp"),
            ],
        ),
        builtin("Go", "gopls", &[], &[(".go", "go")]),
        builtin(
            "Python (Pyright)",
            "pyright-langserver",
            &["--stdio"],
            &[(".py", "python"), (".pyw", "python")],
        ),
        builtin(
            "Python (pylsp)",
            "pylsp",
            &[],
            &[(".py", "python"), (".pyw", "python")],
        ),
        builtin(
            "JSON",
            "vscode-json-language-server",
            &["--stdio"],
            &[(".json", "json"), (".json5", "json5")],
        ),
    ]
}

fn builtin(name: &str, command: &str, args: &[&str], extensions: &[(&str, &str)]) -> LspServerSpec {
    LspServerSpec {
        name: name.to_owned(),
        command: command.to_owned(),
        args: args.iter().map(|value| (*value).to_owned()).collect(),
        env: BTreeMap::new(),
        extensions: extensions
            .iter()
            .map(|(extension, language_id)| ((*extension).to_owned(), (*language_id).to_owned()))
            .collect(),
        initialization_options: None,
    }
}

fn executable_available(command: &str) -> bool {
    let path = Path::new(command);
    if path.components().count() > 1 {
        return path.is_file();
    }
    env::var_os("PATH").is_some_and(|paths| {
        env::split_paths(&paths).any(|directory| {
            let executable = directory.join(command);
            if executable.is_file() {
                return true;
            }
            cfg!(windows)
                && env::var_os("PATHEXT").is_some_and(|extensions| {
                    extensions.to_string_lossy().split(';').any(|extension| {
                        let extension = extension.trim();
                        !extension.is_empty()
                            && directory.join(format!("{command}{extension}")).is_file()
                    })
                })
        })
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parses_custom_server_languages_and_initialization_options() {
        let source = Path::new("/tmp/workspace/.rune/lsp.json");
        let config = parse_server_config(
            r#"{
                "servers": [{
                    "name": "Custom TypeScript",
                    "command": "typescript-language-server",
                    "args": ["--stdio"],
                    "extensions": {
                        "TSX": "typescriptreact",
                        "*.ts": "typescript"
                    },
                    "initializationOptions": {"strict": true}
                }]
            }"#,
            source,
        )
        .expect("parse config");

        assert_eq!(config.servers.len(), 1);
        let server = &config.servers[0];
        assert_eq!(
            server.language_id_for(Path::new("/tmp/Main.TSX")),
            Some("typescriptreact")
        );
        assert_eq!(
            server.language_id_for(Path::new("/tmp/main.ts")),
            Some("typescript")
        );
        assert_eq!(server.initialization_options, Some(json!({"strict": true})));
        assert_eq!(config.source.as_deref(), Some(source));
    }

    #[test]
    fn skips_invalid_entries_and_reports_duplicate_extensions() {
        let source = Path::new("/tmp/workspace/.rune/lsp.json");
        let config = parse_server_config(
            r#"{
                "servers": [
                    {"name": "Missing command", "extensions": {".rs": "rust"}},
                    {"name": "One", "command": "one", "extensions": {".rs": "rust"}},
                    {"name": "Two", "command": "two", "extensions": {".rs": "rust", ".go": "go"}}
                ]
            }"#,
            source,
        )
        .expect("parse config");

        assert_eq!(config.servers.len(), 2);
        assert_eq!(
            config.servers[0].extensions.get(".rs").map(String::as_str),
            Some("rust")
        );
        assert!(!config.servers[1].extensions.contains_key(".rs"));
        assert_eq!(
            config.servers[1].extensions.get(".go").map(String::as_str),
            Some("go")
        );
        assert!(
            config
                .warnings
                .iter()
                .any(|warning| warning.contains("command"))
        );
        assert!(
            config
                .warnings
                .iter()
                .any(|warning| warning.contains(".rs"))
        );
    }

    #[test]
    fn builtin_specs_cover_generic_desktop_languages() {
        let servers = builtin_server_specs();
        let language = |path: &str| {
            servers
                .iter()
                .find_map(|server| server.language_id_for(Path::new(path)))
        };
        assert_eq!(language("main.rs"), Some("rust"));
        assert_eq!(language("index.tsx"), Some("typescriptreact"));
        assert_eq!(language("main.go"), Some("go"));
        assert_eq!(language("script.py"), Some("python"));
        assert_eq!(language("CMakeLists.txt"), None);
    }

    #[test]
    fn prefers_deveco_config_and_keeps_legacy_rune_fallback() {
        let root = env::temp_dir().join(format!(
            "deveco-lsp-config-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join(".deveco")).expect("create deveco dir");
        std::fs::create_dir_all(root.join(".rune")).expect("create rune dir");
        std::fs::write(
            root.join(".deveco/lsp.json"),
            r#"{"servers":[{"name":"Desktop","command":"deveco-lsp","extensions":{".ts":"typescript"}}]}"#,
        )
        .expect("write deveco config");
        std::fs::write(
            root.join(".rune/lsp.json"),
            r#"{"servers":[{"name":"Legacy","command":"legacy-lsp","extensions":{".ts":"typescript"}}]}"#,
        )
        .expect("write legacy config");

        let preferred = discover_server_config(&root);
        assert_eq!(preferred.servers.len(), 1);
        assert_eq!(preferred.servers[0].command, "deveco-lsp");
        assert_eq!(
            preferred.source.as_deref(),
            Some(root.join(".deveco/lsp.json").as_path())
        );

        std::fs::remove_file(root.join(".deveco/lsp.json")).expect("remove deveco config");
        let legacy = discover_server_config(&root);
        assert_eq!(legacy.servers.len(), 1);
        assert_eq!(legacy.servers[0].command, "legacy-lsp");
        assert_eq!(
            legacy.source.as_deref(),
            Some(root.join(".rune/lsp.json").as_path())
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
