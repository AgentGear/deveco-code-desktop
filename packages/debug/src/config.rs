use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterSpec {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugConfiguration {
    #[serde(default)]
    pub name: String,
    #[serde(rename = "type", default)]
    pub adapter_type: String,
    #[serde(default = "default_request")]
    pub request: String,
    #[serde(default)]
    pub program: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub stop_on_entry: bool,
    #[serde(default)]
    pub adapter: Option<AdapterSpec>,
    #[serde(default)]
    pub adapter_command: Option<String>,
    #[serde(default)]
    pub adapter_args: Vec<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

fn default_request() -> String {
    "launch".to_owned()
}

impl DebugConfiguration {
    pub fn display_name(&self, index: usize) -> String {
        let name = self.name.trim();
        if name.is_empty() {
            format!("未命名调试配置 {}", index + 1)
        } else {
            name.to_owned()
        }
    }

    pub fn adapter_spec(&self) -> Result<AdapterSpec, String> {
        if let Some(adapter) = self.adapter.as_ref()
            && !adapter.command.trim().is_empty()
        {
            return Ok(adapter.clone());
        }
        if let Some(command) = self.adapter_command.as_ref()
            && !command.trim().is_empty()
        {
            return Ok(AdapterSpec {
                command: command.clone(),
                args: self.adapter_args.clone(),
            });
        }
        match self.adapter_type.trim().to_ascii_lowercase().as_str() {
            "python" | "debugpy" => Ok(AdapterSpec {
                command: env::var("DEVECO_RUNE_PYTHON")
                    .ok()
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| "python3".to_owned()),
                args: vec!["-m".to_owned(), "debugpy.adapter".to_owned()],
            }),
            "lldb" | "cppdbg" | "rust" => Ok(AdapterSpec {
                command: env::var("DEVECO_RUNE_LLDB_DAP")
                    .ok()
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| "lldb-dap".to_owned()),
                args: Vec::new(),
            }),
            "go" | "delve" => Ok(AdapterSpec {
                command: "dlv".to_owned(),
                args: vec!["dap".to_owned()],
            }),
            _ => Err(format!(
                "调试配置“{}”没有指定 DAP 适配器。请在 .deveco/launch.json 或其配置中添加 \
                 \"adapter\": {{\"command\":\"适配器命令\",\"args\":[]}}。",
                self.display_name(0)
            )),
        }
    }

    pub fn resolve(
        &self,
        workspace: &Path,
        active_file: Option<&Path>,
    ) -> Result<DebugLaunch, String> {
        let adapter = self.adapter_spec()?;
        if adapter.command.trim().is_empty() {
            return Err("DAP 适配器命令不能为空".to_owned());
        }
        if !matches!(self.request.as_str(), "launch" | "attach") {
            return Err(format!(
                "不支持的调试请求类型“{}”，应为 launch 或 attach",
                self.request
            ));
        }
        let mut arguments = self
            .extra
            .iter()
            .map(|(key, value)| (key.clone(), resolve_value(value, workspace, active_file)))
            .collect::<Map<String, Value>>();
        arguments.insert("name".to_owned(), Value::String(self.display_name(0)));
        arguments.insert("type".to_owned(), Value::String(self.adapter_type.clone()));
        arguments.insert("request".to_owned(), Value::String(self.request.clone()));
        if let Some(program) = self.program.as_deref() {
            let program = expand_placeholders(program, workspace, active_file);
            arguments.insert(
                "program".to_owned(),
                Value::String(path_from_workspace(workspace, &program)),
            );
        }
        let args = self
            .args
            .iter()
            .map(|argument| Value::String(expand_placeholders(argument, workspace, active_file)))
            .collect::<Vec<_>>();
        if !args.is_empty() {
            arguments.insert("args".to_owned(), Value::Array(args));
        }
        let cwd = self
            .cwd
            .as_deref()
            .map(|path| expand_placeholders(path, workspace, active_file))
            .map(|path| path_from_workspace(workspace, &path));
        let resolved_cwd = cwd.unwrap_or_else(|| workspace.display().to_string());
        arguments.insert("cwd".to_owned(), Value::String(resolved_cwd.clone()));
        if !self.env.is_empty() {
            let env = self
                .env
                .iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        Value::String(expand_placeholders(value, workspace, active_file)),
                    )
                })
                .collect::<Map<String, Value>>();
            arguments.insert("env".to_owned(), Value::Object(env));
        }
        if self.stop_on_entry {
            arguments.insert("stopOnEntry".to_owned(), Value::Bool(true));
        }
        let adapter = AdapterSpec {
            command: expand_placeholders(&adapter.command, workspace, active_file),
            args: adapter
                .args
                .iter()
                .map(|argument| expand_placeholders(argument, workspace, active_file))
                .collect(),
        };
        Ok(DebugLaunch {
            adapter,
            configuration_type: self.adapter_type.clone(),
            request: self.request.clone(),
            arguments: Value::Object(arguments),
            cwd: PathBuf::from(resolved_cwd),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DebugLaunch {
    pub adapter: AdapterSpec,
    pub configuration_type: String,
    pub request: String,
    pub arguments: Value,
    pub cwd: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiscoveredConfigurations {
    pub configurations: Vec<DebugConfiguration>,
    pub source: Option<PathBuf>,
    pub warnings: Vec<String>,
}

pub fn discover_configurations(workspace: &Path) -> DiscoveredConfigurations {
    let mut result = DiscoveredConfigurations::default();
    for relative in [
        ".deveco/launch.json",
        ".rune/launch.json",
        ".vscode/launch.json",
    ] {
        let path = workspace.join(relative);
        if !path.is_file() {
            continue;
        }
        match fs::read_to_string(&path)
            .map_err(|error| format!("无法读取 {}: {error}", path.display()))
            .and_then(|text| parse_configurations(&text))
        {
            Ok(mut configurations) => {
                for configuration in configurations.drain(..) {
                    let duplicate = !configuration.name.trim().is_empty()
                        && result
                            .configurations
                            .iter()
                            .any(|existing| existing.name == configuration.name);
                    if !duplicate {
                        result.configurations.push(configuration);
                    }
                }
                if result.source.is_none() {
                    result.source = Some(path);
                }
            }
            Err(error) => result.warnings.push(format!("{}: {error}", path.display())),
        }
    }
    result
}

pub fn parse_configurations(text: &str) -> Result<Vec<DebugConfiguration>, String> {
    let json = strip_jsonc(text)?;
    let value = serde_json::from_str::<Value>(&json)
        .map_err(|error| format!("无法解析调试配置 JSON：{error}"))?;
    let entries = match &value {
        Value::Object(object) => object
            .get("configurations")
            .and_then(Value::as_array)
            .ok_or_else(|| "调试配置缺少 configurations 数组".to_owned())?,
        Value::Array(entries) => entries,
        _ => return Err("调试配置必须是对象或配置数组".to_owned()),
    };
    let mut configurations = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let configuration = serde_json::from_value::<DebugConfiguration>(entry.clone())
            .map_err(|error| format!("第 {} 个调试配置无效：{error}", index + 1))?;
        configurations.push(configuration);
    }
    Ok(configurations)
}

fn strip_jsonc(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut output = bytes.to_vec();
    let mut index = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if byte == b'"' {
            in_string = true;
            index += 1;
            continue;
        }
        if byte == b'/' && bytes.get(index + 1) == Some(&b'/') {
            output[index] = b' ';
            output[index + 1] = b' ';
            index += 2;
            while index < bytes.len() && bytes[index] != b'\n' {
                output[index] = b' ';
                index += 1;
            }
            continue;
        }
        if byte == b'/' && bytes.get(index + 1) == Some(&b'*') {
            output[index] = b' ';
            output[index + 1] = b' ';
            index += 2;
            let mut closed = false;
            while index < bytes.len() {
                if bytes[index] == b'*' && bytes.get(index + 1) == Some(&b'/') {
                    output[index] = b' ';
                    output[index + 1] = b' ';
                    index += 2;
                    closed = true;
                    break;
                }
                if bytes[index] != b'\n' && bytes[index] != b'\r' {
                    output[index] = b' ';
                }
                index += 1;
            }
            if !closed {
                return Err("JSONC 块注释没有闭合".to_owned());
            }
            continue;
        }
        index += 1;
    }
    let mut cleaned = output;
    let mut index = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    while index < cleaned.len() {
        let byte = cleaned[index];
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if byte == b'"' {
            in_string = true;
            index += 1;
            continue;
        }
        if byte == b',' {
            let mut lookahead = index + 1;
            while lookahead < cleaned.len() && cleaned[lookahead].is_ascii_whitespace() {
                lookahead += 1;
            }
            if matches!(cleaned.get(lookahead), Some(b'}' | b']')) {
                cleaned[index] = b' ';
            }
        }
        index += 1;
    }
    String::from_utf8(cleaned).map_err(|error| format!("调试配置不是有效 UTF-8：{error}"))
}

fn resolve_value(value: &Value, workspace: &Path, active_file: Option<&Path>) -> Value {
    match value {
        Value::String(text) => Value::String(expand_placeholders(text, workspace, active_file)),
        Value::Array(values) => Value::Array(
            values
                .iter()
                .map(|value| resolve_value(value, workspace, active_file))
                .collect(),
        ),
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(key, value)| (key.clone(), resolve_value(value, workspace, active_file)))
                .collect(),
        ),
        _ => value.clone(),
    }
}

pub fn expand_placeholders(input: &str, workspace: &Path, active_file: Option<&Path>) -> String {
    let workspace_text = workspace.display().to_string();
    let file_text = active_file
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let workspace_name = workspace
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| workspace_text.clone());
    let basename = active_file
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dirname = active_file
        .and_then(Path::parent)
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let stem = active_file
        .and_then(Path::file_stem)
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let relative = active_file
        .and_then(|path| path.strip_prefix(workspace).ok())
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let extension = active_file
        .and_then(Path::extension)
        .and_then(|ext| ext.to_str())
        .map(|ext| format!(".{ext}"))
        .unwrap_or_default();
    let relative_dirname = active_file
        .and_then(|path| path.strip_prefix(workspace).ok())
        .and_then(Path::parent)
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let mut expanded = input.to_owned();
    for (needle, replacement) in [
        ("${workspaceFolder}", workspace_text.as_str()),
        ("${workspaceFolderBasename}", workspace_name.as_str()),
        ("${file}", file_text.as_str()),
        ("${fileBasename}", basename.as_str()),
        ("${fileBasenameNoExtension}", stem.as_str()),
        ("${fileDirname}", dirname.as_str()),
        ("${fileExtname}", extension.as_str()),
        ("${relativeFile}", relative.as_str()),
        ("${relativeFileDirname}", relative_dirname.as_str()),
    ] {
        expanded = expanded.replace(needle, replacement);
    }
    while let Some(start) = expanded.find("${env:") {
        let Some(relative_end) = expanded[start..].find('}') else {
            break;
        };
        let end = start + relative_end;
        let name = &expanded[start + 6..end];
        let replacement = env::var(name).unwrap_or_default();
        expanded.replace_range(start..=end, &replacement);
    }
    expanded
}

fn path_from_workspace(workspace: &Path, value: &str) -> String {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        path.display().to_string()
    } else {
        workspace.join(path).display().to_string()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    use serde_json::json;

    use super::*;

    static SEQUENCE: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn parses_jsonc_comments_and_trailing_commas_without_touching_strings() {
        let configurations = parse_configurations(
            r#"{
                // launch configuration
                "version": "0.2.0",
                "configurations": [
                    {
                        "name": "Demo // still a string",
                        "type": "python",
                        "request": "launch",
                        "program": "${workspaceFolder}/main.py",
                        /* block comment */
                        "args": ["--flag", "/* text */",],
                    },
                ],
            }"#,
        )
        .expect("parse jsonc");
        assert_eq!(configurations.len(), 1);
        assert_eq!(configurations[0].name, "Demo // still a string");
        assert_eq!(configurations[0].args, ["--flag", "/* text */"]);
    }

    #[test]
    fn resolves_workspace_file_and_environment_placeholders() {
        let workspace = Path::new("/tmp/demo");
        let file = Path::new("/tmp/demo/src/main.ts");
        let expanded = expand_placeholders(
            "${workspaceFolder}|${workspaceFolderBasename}|${file}|${fileBasename}|${fileBasenameNoExtension}|${fileDirname}|${fileExtname}|${relativeFile}",
            workspace,
            Some(file),
        );
        assert_eq!(
            expanded,
            "/tmp/demo|demo|/tmp/demo/src/main.ts|main.ts|main|/tmp/demo/src|.ts|src/main.ts"
        );
    }

    #[test]
    fn resolves_launch_arguments_and_clears_ide_only_fields() {
        let configuration = DebugConfiguration {
            name: "Python demo".to_owned(),
            adapter_type: "python".to_owned(),
            request: "launch".to_owned(),
            program: Some("${workspaceFolder}/main.py".to_owned()),
            args: vec!["--mode".to_owned(), "${fileBasename}".to_owned()],
            cwd: None,
            env: BTreeMap::from([("APP".to_owned(), "${workspaceFolderBasename}".to_owned())]),
            stop_on_entry: true,
            adapter: Some(AdapterSpec {
                command: "custom-adapter".to_owned(),
                args: vec!["--stdio".to_owned()],
            }),
            adapter_command: None,
            adapter_args: Vec::new(),
            extra: BTreeMap::from([("justMyCode".to_owned(), Value::Bool(false))]),
        };
        let launch = configuration
            .resolve(
                Path::new("/tmp/demo"),
                Some(Path::new("/tmp/demo/src/main.py")),
            )
            .expect("resolve");
        assert_eq!(launch.adapter.command, "custom-adapter");
        assert_eq!(launch.adapter.args, ["--stdio"]);
        assert_eq!(launch.arguments["program"], json!("/tmp/demo/main.py"));
        assert_eq!(launch.arguments["args"], json!(["--mode", "main.py"]));
        assert_eq!(launch.arguments["cwd"], json!("/tmp/demo"));
        assert_eq!(launch.arguments["env"]["APP"], json!("demo"));
        assert_eq!(launch.arguments["justMyCode"], json!(false));
        assert!(launch.arguments.get("adapter").is_none());
        assert!(launch.arguments.get("adapterCommand").is_none());
        assert_eq!(launch.arguments["stopOnEntry"], json!(true));
    }

    #[test]
    fn unknown_adapter_types_report_actionable_error() {
        let configuration = DebugConfiguration {
            name: "Custom".to_owned(),
            adapter_type: "custom".to_owned(),
            request: "launch".to_owned(),
            program: None,
            args: Vec::new(),
            cwd: None,
            env: BTreeMap::new(),
            stop_on_entry: false,
            adapter: None,
            adapter_command: None,
            adapter_args: Vec::new(),
            extra: BTreeMap::new(),
        };
        let error = configuration
            .resolve(Path::new("/tmp"), None)
            .expect_err("missing adapter");
        assert!(error.contains("adapter"));
        assert!(error.contains("Custom"));
    }

    #[test]
    fn discovers_deveco_config_before_legacy_rune_and_vscode() {
        let root = env::temp_dir().join(format!(
            "deveco-rune-debug-config-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join(".deveco")).expect("deveco dir");
        fs::create_dir_all(root.join(".rune")).expect("rune dir");
        fs::create_dir_all(root.join(".vscode")).expect("vscode dir");
        fs::write(
            root.join(".deveco/launch.json"),
            r#"{"configurations":[{"name":"Local","type":"rust","request":"launch"}]}"#,
        )
        .expect("deveco launch");
        fs::write(
            root.join(".rune/launch.json"),
            r#"{"configurations":[{"name":"Local","type":"lldb","request":"launch"}]}"#,
        )
        .expect("rune launch");
        fs::write(
            root.join(".vscode/launch.json"),
            r#"{"configurations":[{"name":"Local","type":"python","request":"launch"},{"name":"Attach","type":"python","request":"attach"}]}"#,
        )
        .expect("vscode launch");
        let discovered = discover_configurations(&root);
        assert_eq!(discovered.configurations.len(), 2);
        assert_eq!(discovered.configurations[0].adapter_type, "rust");
        assert_eq!(discovered.configurations[1].name, "Attach");
        assert_eq!(
            discovered.source.as_deref(),
            Some(root.join(".deveco/launch.json").as_path())
        );
        assert!(discovered.warnings.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn legacy_rune_config_still_loads_without_deveco_file() {
        let root = env::temp_dir().join(format!(
            "deveco-rune-debug-legacy-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join(".rune")).expect("rune dir");
        fs::write(
            root.join(".rune/launch.json"),
            r#"{"configurations":[{"name":"Legacy","type":"lldb","request":"launch"}]}"#,
        )
        .expect("rune launch");
        let discovered = discover_configurations(&root);
        assert_eq!(discovered.configurations.len(), 1);
        assert_eq!(discovered.configurations[0].name, "Legacy");
        assert_eq!(discovered.configurations[0].adapter_type, "lldb");
        let _ = fs::remove_dir_all(root);
    }
}
