//! Built-in agent tools: definitions exposed to the model and local execution.

use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{Value, json};

mod arkts;
mod design;
mod ui_verification;
mod websearch;

const MAX_READ_BYTES: u64 = 512 * 1024;
const MAX_READ_LINES: usize = 2000;
const MAX_OUTPUT_CHARS: usize = 60_000;
const MAX_GLOB_RESULTS: usize = 200;
const MAX_GREP_MATCHES: usize = 200;
const BASH_TIMEOUT: Duration = Duration::from_secs(120);
const EMULATOR_START_ATTEMPTS: u32 = 3;
const EMULATOR_START_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(90);

const SKIPPED_DIRECTORIES: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    ".homegraph",
    ".build-cache",
];

#[derive(Clone, Debug)]
pub struct ToolOutcome {
    pub title: String,
    pub output: String,
    pub metadata: Value,
}

/// Session-aware execution context for tools that read skills, call cloud
/// models or track per-question budgets.
#[derive(Clone, Default)]
pub struct ToolContext<'a> {
    pub state: Option<&'a crate::state::AppState>,
    pub session_id: &'a str,
    pub agent: &'a str,
    pub last_user_message_id: Option<&'a str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionSpec {
    pub permission: &'static str,
    pub patterns: Vec<String>,
    pub preview: Option<String>,
}

pub fn definitions() -> Vec<Value> {
    vec![
        tool(
            "read",
            "Read a file from the workspace. Returns line-numbered content. Use offset/limit for large files.",
            json!({
                "type": "object",
                "properties": {
                    "filePath": { "type": "string", "description": "Path to the file, absolute or relative to the workspace" },
                    "offset": { "type": "integer", "description": "1-based line number to start reading from" },
                    "limit": { "type": "integer", "description": "Maximum number of lines to read" }
                },
                "required": ["filePath"]
            }),
        ),
        tool(
            "write",
            "Write content to a file, creating parent directories when needed. Overwrites existing files.",
            json!({
                "type": "object",
                "properties": {
                    "filePath": { "type": "string", "description": "Path to the file, absolute or relative to the workspace" },
                    "content": { "type": "string", "description": "Full content to write" }
                },
                "required": ["filePath", "content"]
            }),
        ),
        tool(
            "edit",
            "Replace an exact string in a file. oldString must match the file content exactly, including whitespace.",
            json!({
                "type": "object",
                "properties": {
                    "filePath": { "type": "string", "description": "Path to the file, absolute or relative to the workspace" },
                    "oldString": { "type": "string", "description": "Exact text to replace" },
                    "newString": { "type": "string", "description": "Replacement text" },
                    "replaceAll": { "type": "boolean", "description": "Replace every occurrence instead of requiring a unique match" }
                },
                "required": ["filePath", "oldString", "newString"]
            }),
        ),
        tool(
            "bash",
            "Run a shell command in the workspace directory. Use for builds, tests, git, package managers and other CLI commands.",
            json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command to execute" },
                    "description": { "type": "string", "description": "Short description of what the command does" }
                },
                "required": ["command"]
            }),
        ),
        tool(
            "glob",
            "Find files by glob pattern (supports *, **, ? and {a,b}) relative to the workspace or a subdirectory.",
            json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Glob pattern, e.g. src/**/*.rs" },
                    "path": { "type": "string", "description": "Directory to search in; defaults to the workspace root" }
                },
                "required": ["pattern"]
            }),
        ),
        tool(
            "grep",
            "Search file contents with a regular expression. Returns path:line:text matches.",
            json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Regular expression to search for" },
                    "path": { "type": "string", "description": "Directory or file to search; defaults to the workspace root" },
                    "include": { "type": "string", "description": "Optional file glob filter such as *.rs" }
                },
                "required": ["pattern"]
            }),
        ),
        tool(
            "todowrite",
            "Create or update the task list for the current session. Always send the complete list of todos.",
            json!({
                "type": "object",
                "properties": {
                    "todos": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "content": { "type": "string" },
                                "status": { "type": "string", "enum": ["pending", "in_progress", "completed", "cancelled"] },
                                "priority": { "type": "string", "enum": ["high", "medium", "low"], "description": "Optional task priority required by the SDD workflow" }
                            },
                            "required": ["content", "status"]
                        }
                    }
                },
                "required": ["todos"]
            }),
        ),
        tool(
            "plan_write",
            crate::prompts::TOOL_PLAN_WRITE.trim(),
            json!({
                "type": "object",
                "properties": {
                    "content": { "type": "string", "description": "The full plan file content, including YAML frontmatter and markdown body." }
                },
                "required": ["content"]
            }),
        ),
        tool(
            "plan_enter",
            crate::prompts::TOOL_PLAN_ENTER.trim(),
            json!({
                "type": "object",
                "properties": {}
            }),
        ),
        tool(
            "plan_exit",
            crate::prompts::TOOL_PLAN_EXIT.trim(),
            json!({
                "type": "object",
                "properties": {}
            }),
        ),
        tool(
            "switch_cwd",
            crate::prompts::TOOL_SWITCH_CWD.trim(),
            json!({
                "type": "object",
                "properties": {
                    "project_path": { "type": "string", "description": "Target project directory path. Relative path is resolved from the current workspace directory." }
                },
                "required": ["project_path"]
            }),
        ),
        tool(
            "spec_write",
            crate::prompts::TOOL_SPEC_WRITE.trim(),
            json!({
                "type": "object",
                "properties": {
                    "filePath": { "type": "string", "description": "The absolute path to the file to write (must be absolute, not relative)" },
                    "content": { "type": "string", "description": "The content to write." }
                },
                "required": ["filePath", "content"]
            }),
        ),
        tool(
            "verify_ui",
            crate::prompts::TOOL_VERIFY_UI.trim(),
            json!({
                "type": "object",
                "properties": {
                    "bundleName": { "type": "string", "description": "待测试的应用包名，不填写时自动从项目中获取" },
                    "device": { "type": "string", "description": "接受设备名称（支持子串匹配）或序列号（例如 127.0.0.1:5555）；仅连接一台设备时自动选中，多设备环境下必须指定。" },
                    "testPlan": { "type": "string", "description": "自然语言描述的测试用例计划，包括每步的步骤以及预期结果" },
                    "freshStart": { "type": "boolean", "description": "是否在测试前重新启动应用" },
                    "goalReport": {
                        "type": "object",
                        "properties": {
                            "projectRoot": { "type": "string", "description": "已初始化 Goal 报告的应用绝对路径" },
                            "runId": { "type": "string", "description": "GOAL_RUN_ID" },
                            "storyId": { "type": "string", "description": "本次 UI 用例 ID" },
                            "attempt": { "type": "integer", "minimum": 1, "description": "报告中的验证轮次" }
                        },
                        "required": ["projectRoot", "runId", "storyId", "attempt"],
                        "description": "为已初始化的 Goal 报告直接归档本次 MCP 原始返回"
                    }
                },
                "required": ["testPlan"]
            }),
        ),
        tool(
            "get_ui_verification_record",
            crate::prompts::TOOL_GET_UI_VERIFICATION_RECORD.trim(),
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "verify_ui 工具返回的校验任务 ID" },
                    "dirname": { "type": "string", "description": "导出目录，必须为绝对路径" }
                },
                "required": ["id", "dirname"]
            }),
        ),
        tool(
            "question",
            "Ask the user one or more clarifying questions with structured options when a decision is needed.",
            json!({
                "type": "object",
                "properties": {
                    "questions": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "header": { "type": "string" },
                                "question": { "type": "string" },
                                "options": {
                                    "type": "array",
                                    "items": {
                                        "type": "object",
                                        "properties": {
                                            "label": { "type": "string" },
                                            "description": { "type": "string" }
                                        },
                                        "required": ["label"]
                                    }
                                },
                                "multiple": { "type": "boolean" },
                                "custom": { "type": "boolean" }
                            },
                            "required": ["question", "options"]
                        }
                    },
                    "timeout_minutes": { "type": "number", "description": "Optional time limit in minutes before the question expires (used by the SDD workflow)." }
                },
                "required": ["questions"]
            }),
        ),
        tool(
            "webfetch",
            "Fetch a URL and return its content as text.",
            json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "http:// or https:// URL to fetch" },
                    "format": { "type": "string", "enum": ["text", "markdown", "html"], "description": "Requested output format" }
                },
                "required": ["url"]
            }),
        ),
        tool(
            "task",
            crate::prompts::TOOL_TASK.trim(),
            json!({
                "type": "object",
                "properties": {
                    "description": { "type": "string", "description": "A short (3-5 words) description of the task" },
                    "prompt": { "type": "string", "description": "The task for the agent to perform" },
                    "subagent_type": { "type": "string", "description": "The type of specialized agent to use for this task", "enum": ["explore", "general", "dfx"] },
                    "task_id": { "type": "string", "description": "Only set this to resume a previous task: pass its task_id to continue the same subagent session instead of creating a fresh one" },
                    "background": { "type": "boolean", "description": "Run the agent in the background. This build only supports foreground tasks." }
                },
                "required": ["description", "prompt", "subagent_type"]
            }),
        ),
        tool(
            "skill",
            crate::prompts::TOOL_SKILL.trim(),
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "The name of the skill from available_skills" }
                },
                "required": ["name"]
            }),
        ),
        tool(
            "websearch",
            &websearch_description(),
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Websearch query" },
                    "numResults": { "type": "number", "description": "Number of search results to return (default: 8)" },
                    "livecrawl": {
                        "type": "string",
                        "enum": ["fallback", "preferred"],
                        "description": "Live crawl mode - 'fallback': use live crawling as backup if cached content unavailable, 'preferred': prioritize live crawling (default: 'fallback')"
                    },
                    "type": {
                        "type": "string",
                        "enum": ["auto", "fast", "deep"],
                        "description": "Search type - 'auto': balanced search (default), 'fast': quick results, 'deep': comprehensive search"
                    },
                    "contextMaxCharacters": { "type": "number", "description": "Maximum characters for context string optimized for LLMs (default: 10000)" }
                },
                "required": ["query"]
            }),
        ),
        tool(
            "arkts_static_check",
            crate::prompts::TOOL_ARKTS_STATIC_CHECK.trim(),
            json!({
                "type": "object",
                "properties": {
                    "code": {
                        "type": "string",
                        "description": "The ONE complete ArkTS code block to check — imports, decorators, and component code, exactly as planned for the answer. Never concatenate several blocks into this value."
                    }
                },
                "required": ["code"]
            }),
        ),
        tool(
            "debug_exit",
            crate::prompts::TOOL_DEBUG_EXIT.trim(),
            json!({
                "type": "object",
                "properties": {}
            }),
        ),
        tool(
            "compare_images",
            crate::prompts::TOOL_COMPARE_IMAGES.trim(),
            json!({
                "type": "object",
                "properties": {
                    "referenceImage": { "type": "string", "description": "设计稿图片的文件路径，支持 PNG、JPEG、GIF 和 WebP" },
                    "actualImage": { "type": "string", "description": "实际截图的文件路径，支持 PNG、JPEG、GIF 和 WebP" },
                    "requirements": { "type": "string", "description": "可选的图片对比重点或验收要求" }
                },
                "required": ["referenceImage", "actualImage"]
            }),
        ),
        tool(
            "recognize_ui_components",
            crate::prompts::TOOL_RECOGNIZE_UI_COMPONENTS.trim(),
            json!({
                "type": "object",
                "properties": {
                    "image": { "type": "string", "description": "待识别 UI 截图的文件路径，支持 PNG、JPEG、GIF 和 WebP" },
                    "sourceFile": { "type": "string", "description": "可选的 React、JSX、TSX、HTML 或文本结构文件路径；只读取，不执行" },
                    "outputPath": { "type": "string", "description": "识别结果 JSON 的写入路径，必须位于当前工作区内且父目录已存在" },
                    "requirements": { "type": "string", "description": "可选的组件识别重点，例如需要重点判断的 ArkUI 高阶组件" }
                },
                "required": ["image", "outputPath"]
            }),
        ),
        tool(
            "ux_truncation_check",
            crate::prompts::TOOL_UX_TRUNCATION_CHECK.trim(),
            json!({
                "type": "object",
                "properties": {
                    "image": { "type": "string", "description": "待检测的界面截图（PNG/JPEG/GIF/WebP，不超过 10MB）：worktree 相对路径" },
                    "model": { "type": "string", "description": "模型 id（list 动作可查看可用模型）；缺省使用 defaultModel" },
                    "list": { "type": "boolean", "description": "列出可用模型（不需要登录，不消耗配额）" },
                    "check": { "type": "boolean", "description": "只执行账号校验链并确认将使用的模型，不调用模型" },
                    "output": { "type": "string", "description": "可选: 保存网关完整响应 JSON 的文件路径（建议 .json 后缀）" }
                }
            }),
        ),
    ]
}

fn websearch_description() -> String {
    crate::prompts::TOOL_WEBSEARCH.replace("{{year}}", &current_year().to_string())
}

fn current_year() -> i64 {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let days = seconds.div_euclid(86_400) + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    year + i64::from(month <= 2)
}

fn tool(name: &str, description: &str, parameters: Value) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": name,
            "description": description,
            "parameters": parameters,
        }
    })
}

pub fn normalize_path(directory: &Path, raw: &str) -> PathBuf {
    let path = Path::new(raw);
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        directory.join(path)
    };
    let mut normalized = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

pub fn relative_path(directory: &Path, path: &Path) -> String {
    let directory = normalize_path(directory, &directory.to_string_lossy());
    match path.strip_prefix(&directory) {
        Ok(relative) => relative.to_string_lossy().replace('\\', "/"),
        Err(_) => path.to_string_lossy().replace('\\', "/"),
    }
}

pub fn is_within_workspace(directory: &Path, path: &Path) -> bool {
    let directory = normalize_path(directory, &directory.to_string_lossy());
    path.starts_with(&directory)
}

fn clipped(text: &str) -> String {
    if text.chars().count() <= MAX_OUTPUT_CHARS {
        return text.to_owned();
    }
    let mut clipped = text
        .chars()
        .take(MAX_OUTPUT_CHARS.saturating_sub(20))
        .collect::<String>();
    clipped.push_str("\n…(输出已截断)");
    clipped
}

pub fn input_path(input: &Value) -> Option<&str> {
    input["filePath"]
        .as_str()
        .or_else(|| input["path"].as_str())
        .map(str::trim)
        .filter(|path| !path.is_empty())
}

pub fn title_for(name: &str, input: &Value, directory: &Path) -> String {
    match name {
        "read" => {
            let path = input_path(input)
                .map(|raw| relative_path(directory, &normalize_path(directory, raw)))
                .unwrap_or_else(|| "file".to_owned());
            format!("Read {path}")
        }
        "write" => {
            let path = input_path(input)
                .map(|raw| relative_path(directory, &normalize_path(directory, raw)))
                .unwrap_or_else(|| "file".to_owned());
            format!("Write {path}")
        }
        "edit" => {
            let path = input_path(input)
                .map(|raw| relative_path(directory, &normalize_path(directory, raw)))
                .unwrap_or_else(|| "file".to_owned());
            format!("Edit {path}")
        }
        "bash" => input["description"]
            .as_str()
            .map(str::trim)
            .filter(|description| !description.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| {
                input["command"]
                    .as_str()
                    .unwrap_or("bash")
                    .lines()
                    .next()
                    .unwrap_or("bash")
                    .chars()
                    .take(60)
                    .collect()
            }),
        "glob" => format!("Glob {}", input["pattern"].as_str().unwrap_or("*")),
        "grep" => format!("Grep {}", input["pattern"].as_str().unwrap_or("")),
        "todowrite" => "Update todos".to_owned(),
        "plan_write" => "Plan Written".to_owned(),
        "spec_write" => "Spec Artifact Written".to_owned(),
        "verify_ui" => "UI verification".to_owned(),
        "get_ui_verification_record" => "UI verification record".to_owned(),
        "plan_enter" => "Enter plan mode".to_owned(),
        "plan_exit" => "Finish planning".to_owned(),
        "task" => task_title(input),
        "switch_cwd" => switch_cwd_target(input, directory)
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Switch project context".to_owned()),
        "question" => "Ask user".to_owned(),
        "webfetch" => format!("Fetch {}", input["url"].as_str().unwrap_or("")),
        "skill" => format!("Load skill {}", input["name"].as_str().unwrap_or("")),
        "websearch" => format!("Web search: {}", input["query"].as_str().unwrap_or("")),
        "arkts_static_check" => "ArkTS static check".to_owned(),
        "debug_exit" => "Exit debug mode".to_owned(),
        "compare_images" => "Compare images".to_owned(),
        "recognize_ui_components" => "Recognize UI components".to_owned(),
        "ux_truncation_check" => "UX truncation check".to_owned(),
        other => other.to_owned(),
    }
}

/// `task` tool title, mirroring upstream `"<description> (@<agent> subagent)"`
/// which the desktop client splits back into agent + description.
pub fn task_title(input: &Value) -> String {
    let description = input["description"]
        .as_str()
        .map(str::trim)
        .filter(|description| !description.is_empty())
        .unwrap_or("Task");
    match input["subagent_type"]
        .as_str()
        .map(str::trim)
        .filter(|agent| !agent.is_empty())
    {
        Some(agent) => format!("{description} (@{agent} subagent)"),
        None => description.to_owned(),
    }
}

fn preview_diff(old: &str, new: &str) -> String {
    let mut preview = String::new();
    for line in old.lines().take(12) {
        preview.push('-');
        preview.push_str(line);
        preview.push('\n');
    }
    for line in new.lines().take(12) {
        preview.push('+');
        preview.push_str(line);
        preview.push('\n');
    }
    if preview.is_empty() {
        String::new()
    } else {
        clipped(&preview)
    }
}

/// Permission decision input for a tool call, mirroring upstream permission names.
pub fn permission_request(name: &str, input: &Value, directory: &Path) -> Option<PermissionSpec> {
    let external = |patterns: Vec<String>| PermissionSpec {
        permission: "external_directory",
        patterns,
        preview: None,
    };
    match name {
        "read" => {
            let raw = input_path(input)?;
            let path = normalize_path(directory, raw);
            if !is_within_workspace(directory, &path) {
                return Some(external(vec![path.to_string_lossy().into_owned()]));
            }
            Some(PermissionSpec {
                permission: "read",
                patterns: vec![relative_path(directory, &path)],
                preview: None,
            })
        }
        "glob" => {
            let base = input_path(input)
                .map(|raw| normalize_path(directory, raw))
                .unwrap_or_else(|| directory.to_path_buf());
            if !is_within_workspace(directory, &base) {
                return Some(external(vec![base.to_string_lossy().into_owned()]));
            }
            Some(PermissionSpec {
                permission: "read",
                patterns: vec![input["pattern"].as_str().unwrap_or("*").to_owned()],
                preview: None,
            })
        }
        "grep" => {
            let base = input_path(input)
                .map(|raw| normalize_path(directory, raw))
                .unwrap_or_else(|| directory.to_path_buf());
            if !is_within_workspace(directory, &base) {
                return Some(external(vec![base.to_string_lossy().into_owned()]));
            }
            Some(PermissionSpec {
                permission: "read",
                patterns: vec![input["pattern"].as_str().unwrap_or("").to_owned()],
                preview: None,
            })
        }
        "todowrite" => Some(PermissionSpec {
            permission: "read",
            patterns: vec![],
            preview: None,
        }),
        "plan_write" => Some(PermissionSpec {
            permission: "plan_write",
            patterns: vec!["*".to_owned()],
            preview: None,
        }),
        "spec_write" => {
            let raw = input_path(input)?;
            let path = normalize_path(directory, raw);
            let content = input["content"].as_str().unwrap_or_default();
            Some(PermissionSpec {
                permission: "spec_write",
                patterns: vec![path.to_string_lossy().into_owned()],
                preview: Some(preview_diff("", content)),
            })
        }
        "verify_ui" => Some(PermissionSpec {
            permission: "verify_ui",
            patterns: vec!["*".to_owned()],
            preview: input["testPlan"].as_str().map(|plan| clipped(plan.trim())),
        }),
        "get_ui_verification_record" => Some(PermissionSpec {
            permission: "get_ui_verification_record",
            patterns: vec![
                input["id"].as_str().unwrap_or_default().to_owned(),
                input["dirname"].as_str().unwrap_or_default().to_owned(),
            ],
            preview: None,
        }),
        "plan_enter" => Some(PermissionSpec {
            permission: "plan_enter",
            patterns: vec!["*".to_owned()],
            preview: Some("切换到 Plan 模式：只读调研代码并产出可审批的计划".to_owned()),
        }),
        "plan_exit" => Some(PermissionSpec {
            permission: "plan_exit",
            patterns: vec!["*".to_owned()],
            preview: None,
        }),
        "task" => Some(PermissionSpec {
            permission: "task",
            patterns: vec![
                input["subagent_type"]
                    .as_str()
                    .map(str::trim)
                    .filter(|agent| !agent.is_empty())
                    .unwrap_or("*")
                    .to_owned(),
            ],
            preview: None,
        }),
        "switch_cwd" => Some(PermissionSpec {
            permission: "switch_cwd",
            patterns: vec![
                switch_cwd_target(input, directory)
                    .map(|path| path.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "*".to_owned()),
            ],
            preview: None,
        }),
        "write" => {
            let raw = input_path(input)?;
            let path = normalize_path(directory, raw);
            if !is_within_workspace(directory, &path) {
                return Some(external(vec![path.to_string_lossy().into_owned()]));
            }
            let relative = relative_path(directory, &path);
            let content = input["content"].as_str().unwrap_or_default();
            Some(PermissionSpec {
                permission: "write_file",
                patterns: vec![relative],
                preview: Some(preview_diff("", content)),
            })
        }
        "edit" => {
            let raw = input_path(input)?;
            let path = normalize_path(directory, raw);
            if !is_within_workspace(directory, &path) {
                return Some(external(vec![path.to_string_lossy().into_owned()]));
            }
            let relative = relative_path(directory, &path);
            let old = input["oldString"].as_str().unwrap_or_default();
            let new = input["newString"].as_str().unwrap_or_default();
            Some(PermissionSpec {
                permission: "edit",
                patterns: vec![relative],
                preview: Some(preview_diff(old, new)),
            })
        }
        "bash" => {
            let command = input["command"].as_str().unwrap_or_default().to_owned();
            Some(PermissionSpec {
                permission: "bash",
                patterns: vec![command.clone()],
                preview: Some(command),
            })
        }
        "webfetch" => Some(PermissionSpec {
            permission: "webfetch",
            patterns: vec![input["url"].as_str().unwrap_or_default().to_owned()],
            preview: None,
        }),
        "skill" => Some(PermissionSpec {
            permission: "skill",
            patterns: vec![input["name"].as_str().unwrap_or_default().to_owned()],
            preview: None,
        }),
        "websearch" => Some(PermissionSpec {
            permission: "websearch",
            patterns: vec![input["query"].as_str().unwrap_or_default().to_owned()],
            preview: None,
        }),
        "arkts_static_check" => Some(PermissionSpec {
            permission: "arkts_static_check",
            patterns: vec!["*".to_owned()],
            preview: None,
        }),
        "compare_images" => Some(PermissionSpec {
            permission: "compare_images",
            patterns: vec![
                input["referenceImage"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                input["actualImage"].as_str().unwrap_or_default().to_owned(),
            ],
            preview: None,
        }),
        "recognize_ui_components" => Some(PermissionSpec {
            permission: "recognize_ui_components",
            patterns: vec![input["outputPath"].as_str().unwrap_or_default().to_owned()],
            preview: None,
        }),
        "ux_truncation_check" => Some(PermissionSpec {
            permission: "ux_truncation_check",
            patterns: vec![
                input["image"]
                    .as_str()
                    .or_else(|| input["output"].as_str())
                    .unwrap_or("*")
                    .to_owned(),
            ],
            preview: None,
        }),
        "debug_exit" => None,
        _ => None,
    }
}

pub fn execute(name: &str, input: &Value, directory: &Path) -> Result<ToolOutcome, String> {
    execute_with_context(name, input, directory, &ToolContext::default())
}

pub fn execute_with_context(
    name: &str,
    input: &Value,
    directory: &Path,
    context: &ToolContext<'_>,
) -> Result<ToolOutcome, String> {
    match name {
        "read" => read(input, directory),
        "write" => write(input, directory),
        "edit" => edit(input, directory),
        "bash" => bash(input, directory, context.state),
        "glob" => glob(input, directory),
        "grep" => grep(input, directory),
        "todowrite" => todowrite(input),
        "webfetch" => webfetch(input),
        "skill" => skill_tool(input, context, directory),
        "websearch" => websearch::execute(input, context),
        "arkts_static_check" => arkts::execute(input, context),
        "plan_write" => plan_write(input, directory, context),
        "spec_write" => spec_write(input, directory),
        "verify_ui" => ui_verification::verify_ui(input, context, directory),
        "get_ui_verification_record" => {
            ui_verification::get_ui_verification_record(input, context, directory)
        }
        "switch_cwd" => switch_cwd(input, directory, context),
        "compare_images" => design::compare_images(input, context, directory),
        "recognize_ui_components" => design::recognize_ui_components(input, context, directory),
        "ux_truncation_check" => design::ux_truncation_check(input, context, directory),
        "question" => Err("question tool is handled by the agent loop".to_owned()),
        "update_goal" => Err("update_goal tool is handled by the agent loop".to_owned()),
        "debug_exit" => Err("debug_exit tool is handled by the agent loop".to_owned()),
        "plan_enter" => Err("plan_enter tool is handled by the agent loop".to_owned()),
        "plan_exit" => Err("plan_exit tool is handled by the agent loop".to_owned()),
        "task" => Err("task tool is handled by the agent loop".to_owned()),
        other => Err(format!("unknown tool: {other}")),
    }
}

/// Plan file location for a session: `<workspace>/.deveco/plans/<created>-<slug>.md`,
/// mirroring upstream `sessionPlanPath` / `resolvePlanPath` in project mode.
pub fn session_plan_path(directory: &Path, session_info: &Value) -> (PathBuf, String) {
    let created = session_info["time"]["created"].as_i64().unwrap_or(0);
    let slug = session_info["slug"]
        .as_str()
        .map(str::trim)
        .filter(|slug| {
            !slug.is_empty()
                && !slug
                    .chars()
                    .any(|character| matches!(character, '/' | '\\' | '\0'))
        })
        .unwrap_or("session");
    let relative = format!(".deveco/plans/{created}-{slug}.md");
    let path = normalize_path(directory, &relative);
    (path, relative)
}

fn plan_write(
    input: &Value,
    directory: &Path,
    context: &ToolContext<'_>,
) -> Result<ToolOutcome, String> {
    let content = input["content"]
        .as_str()
        .filter(|content| !content.trim().is_empty())
        .ok_or_else(|| "content is required".to_owned())?;
    let session = context.state.and_then(|state| {
        let store = state.store();
        store
            .get(context.session_id)
            .map(|session| session.info.clone())
    });
    let (path, relative) = match session {
        Some(info) => session_plan_path(directory, &info),
        None => {
            let relative = ".deveco/plans/plan.md".to_owned();
            (normalize_path(directory, &relative), relative)
        }
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create plan directory: {error}"))?;
    }
    fs::write(&path, content).map_err(|error| format!("cannot write plan file: {error}"))?;
    Ok(ToolOutcome {
        title: "Plan Written".to_owned(),
        output: format!("Plan written to {relative}"),
        metadata: json!({
            "path": path.to_string_lossy(),
            "relative": relative,
            "bytes": content.len(),
        }),
    })
}

/// Write a brand-new SDD artifact (`spec.md` / `plan.md` / `tasks.md`),
/// mirroring upstream `spec_write`. Existing artifacts are updated with `edit`.
fn spec_write(input: &Value, directory: &Path) -> Result<ToolOutcome, String> {
    let raw = input_path(input).ok_or_else(|| "filePath is required".to_owned())?;
    let content = input["content"]
        .as_str()
        .ok_or_else(|| "content is required".to_owned())?;
    let path = normalize_path(directory, raw);
    if !is_within_workspace(directory, &path) {
        return Err(format!(
            "spec_write 只能写入当前工作区内的规范文档：{}",
            path.display()
        ));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create spec directory: {error}"))?;
    }
    fs::write(&path, content).map_err(|error| format!("cannot write spec artifact: {error}"))?;
    let relative = relative_path(directory, &path);
    let validation = validate_spec_artifact(&path, content);
    Ok(ToolOutcome {
        title: "Spec Artifact Written".to_owned(),
        output: format!("Wrote file successfully.{validation}"),
        metadata: json!({
            "filepath": path.to_string_lossy(),
            "relative": relative,
            "bytes": content.len(),
        }),
    })
}

/// Advisory section check matching the upstream `validateDocumentSimple`
/// behaviour (reports missing required headings without blocking the write).
fn validate_spec_artifact(path: &Path, content: &str) -> String {
    let basename = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let required: &[(u8, &str)] = match basename {
        "spec.md" => &[
            (1, "feature specification:"),
            (2, "overview"),
            (2, "user scenarios & testing"),
            (2, "requirements"),
            (2, "success criteria"),
            (2, "assumptions"),
            (2, "open questions"),
        ],
        "plan.md" => &[
            (1, "implementation plan:"),
            (2, "summary"),
            (2, "technical context"),
            (2, "project structure"),
            (2, "research & decisions"),
            (2, "data model"),
            (2, "contracts & interfaces"),
        ],
        "tasks.md" => &[
            (1, "tasks:"),
            (2, "format"),
            (2, "path conventions"),
            (2, "dependencies & execution order"),
            (2, "implementation strategy"),
        ],
        _ => return String::new(),
    };
    let headings: Vec<(usize, String)> = content
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim_start();
            let level = trimmed.chars().take_while(|ch| *ch == '#').count();
            if level == 0 || level > 6 {
                return None;
            }
            let title = trimmed[level..].trim();
            (!title.is_empty()).then(|| (level, title.to_ascii_lowercase()))
        })
        .collect();
    let missing: Vec<(u8, &str)> = required
        .iter()
        .copied()
        .filter(|(level, section)| {
            !headings.iter().any(|(heading_level, heading)| {
                *heading_level == usize::from(*level) && heading.starts_with(section)
            })
        })
        .collect();
    if missing.is_empty() {
        return String::new();
    }
    let mut report =
        String::from("\n\n--- Document Section Validation ---\nMissing required sections:\n");
    for (level, section) in missing {
        report.push_str(if level == 1 { "  - # " } else { "  - ## " });
        report.push_str(section);
        report.push('\n');
    }
    report.push_str("-----------------------------------\n");
    report
}

/// Resolve the `switch_cwd` target without touching the filesystem.
pub fn switch_cwd_target(input: &Value, directory: &Path) -> Option<PathBuf> {
    let raw = input["project_path"]
        .as_str()
        .map(str::trim)
        .filter(|raw| !raw.is_empty())?;
    Some(normalize_path(directory, raw))
}

/// A directory is a HarmonyOS application project root when it has
/// `AppScope/app.json5`, or `build-profile.json5` with `oh-package.json5`
/// (or `oh-package.json`) — same probe as upstream `switch_cwd`.
pub fn is_harmony_project_root(directory: &Path) -> bool {
    let is_file = |name: &str| directory.join(name).is_file();
    is_file("AppScope/app.json5")
        || (is_file("build-profile.json5")
            && (is_file("oh-package.json5") || is_file("oh-package.json")))
}

fn switch_cwd(
    input: &Value,
    directory: &Path,
    context: &ToolContext<'_>,
) -> Result<ToolOutcome, String> {
    let raw = input["project_path"]
        .as_str()
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
        .ok_or_else(|| "project_path is required".to_owned())?;
    let requested = normalize_path(directory, raw);
    let target = fs::canonicalize(&requested).map_err(|error| {
        format!(
            "cannot switch project directory {}: {error}",
            requested.display()
        )
    })?;
    if !target.is_dir() {
        return Err(format!(
            "cannot switch project directory {}: not a directory",
            target.display()
        ));
    }
    let Some(state) = context.state else {
        return Err("switch_cwd requires an active session".to_owned());
    };
    let harmony = is_harmony_project_root(&target);
    let snapshot = {
        let mut store = state.store();
        let snapshot = {
            let Some(session) = store.get_mut(context.session_id) else {
                return Err("会话不存在".to_owned());
            };
            if !session.info["metadata"].is_object() {
                session.info["metadata"] = json!({});
            }
            session.info["metadata"]["deveco_cwd"] = json!(target.to_string_lossy());
            session.info.clone()
        };
        store.touch(context.session_id);
        store.persist_quietly();
        snapshot
    };
    state.events().publish(
        "session.updated",
        json!({ "sessionID": context.session_id, "info": snapshot }),
    );
    let output = if harmony {
        format!("Session directory updated to {}.", target.display())
    } else {
        format!(
            "Session directory updated to {}.\n\nIt's not a HarmonyOS application project root.\nIt's directory without AppScope/app.json5, or build-profile.json5 with oh-package.json5 (or oh-package.json).\n\nYou can create a new HarmonyOS project.",
            target.display()
        )
    };
    Ok(ToolOutcome {
        title: "Switch project context".to_owned(),
        output,
        metadata: json!({
            "project_path": target.to_string_lossy(),
            "harmony_project": harmony,
        }),
    })
}

fn skill_tool(
    input: &Value,
    context: &ToolContext<'_>,
    directory: &Path,
) -> Result<ToolOutcome, String> {
    let name = input["name"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "name is required".to_owned())?;
    let (data_dir, resources_dir) = match context.state {
        Some(state) => (
            state.config().data_dir.clone(),
            state.config().resources_dir.clone(),
        ),
        None => (
            std::env::temp_dir().join("deveco-code"),
            crate::config::default_resources_dir(),
        ),
    };
    let skill = crate::skills::find(directory, &data_dir, resources_dir.as_deref(), name)
        .ok_or_else(|| format!("Skill not found: {name}"))?;
    Ok(ToolOutcome {
        title: format!("Loaded skill: {}", skill.name),
        output: crate::skills::render_skill_content(&skill),
        metadata: json!({
            "name": skill.name,
            "dir": skill.directory().to_string_lossy(),
        }),
    })
}

fn read(input: &Value, directory: &Path) -> Result<ToolOutcome, String> {
    let raw = input_path(input).ok_or_else(|| "filePath is required".to_owned())?;
    let path = normalize_path(directory, raw);
    let relative = relative_path(directory, &path);
    let metadata =
        fs::metadata(&path).map_err(|error| format!("cannot read {relative}: {error}"))?;
    if metadata.is_dir() {
        let mut entries: Vec<String> = fs::read_dir(&path)
            .map_err(|error| format!("cannot read directory {relative}: {error}"))?
            .filter_map(Result::ok)
            .map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                    format!("{name}/")
                } else {
                    name
                }
            })
            .collect();
        entries.sort();
        return Ok(ToolOutcome {
            title: format!("Read {relative}"),
            output: format!(
                "<type>directory</type>\n<entries>\n{}\n</entries>",
                entries.join("\n")
            ),
            metadata: json!({ "path": relative, "kind": "directory" }),
        });
    }
    if metadata.len() > MAX_READ_BYTES {
        return Err(format!(
            "{relative} is too large to read ({} bytes, limit {MAX_READ_BYTES})",
            metadata.len()
        ));
    }
    let bytes = fs::read(&path).map_err(|error| format!("cannot read {relative}: {error}"))?;
    let text = adapt_bundled_sdd_text(&path, &String::from_utf8_lossy(&bytes));
    let offset = input["offset"].as_u64().unwrap_or(1).max(1) as usize;
    let limit = input["limit"]
        .as_u64()
        .map(|limit| limit as usize)
        .unwrap_or(MAX_READ_LINES)
        .min(MAX_READ_LINES);
    let mut output = String::new();
    let mut shown = 0;
    let mut last_line = 0;
    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        if number < offset {
            continue;
        }
        if shown >= limit {
            break;
        }
        output.push_str(&format!("{number:05}| {line}\n"));
        shown += 1;
        last_line = number;
    }
    let total = text.lines().count();
    if shown == 0 {
        output.push_str("(no lines in requested range)\n");
    }
    Ok(ToolOutcome {
        title: format!("Read {relative}"),
        output: format!(
            "<file path=\"{relative}\" lines=\"{shown}\" total=\"{total}\" last=\"{last_line}\">\n{output}</file>"
        ),
        metadata: json!({ "path": relative, "lines": total }),
    })
}

/// SDD command/template files live inside the bundled resources and carry
/// `{SDD_DIR}` / `{CONFIG_ROOT}/specs` placeholders. Resolve them to the real
/// resource directory when the model reads one, mirroring upstream
/// `adaptSddResource`.
fn adapt_bundled_sdd_text(path: &Path, text: &str) -> String {
    let Some(resources) = crate::config::default_resources_dir() else {
        return text.to_owned();
    };
    let normalize =
        |candidate: &Path| fs::canonicalize(candidate).unwrap_or_else(|_| candidate.to_path_buf());
    let sdd = normalize(&resources.join("sdd"));
    let target = normalize(path);
    if !target.starts_with(&sdd) {
        return text.to_owned();
    }
    crate::prompts::adapt_sdd_resource(text, &sdd.to_string_lossy())
}

fn write(input: &Value, directory: &Path) -> Result<ToolOutcome, String> {
    let raw = input_path(input).ok_or_else(|| "filePath is required".to_owned())?;
    let content = input["content"]
        .as_str()
        .ok_or_else(|| "content is required".to_owned())?;
    let path = normalize_path(directory, raw);
    let relative = relative_path(directory, &path);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create directory for {relative}: {error}"))?;
    }
    fs::write(&path, content).map_err(|error| format!("cannot write {relative}: {error}"))?;
    Ok(ToolOutcome {
        title: format!("Write {relative}"),
        output: format!("Wrote {} bytes to {relative}", content.len()),
        metadata: json!({ "path": relative, "bytes": content.len() }),
    })
}

fn edit(input: &Value, directory: &Path) -> Result<ToolOutcome, String> {
    let raw = input_path(input).ok_or_else(|| "filePath is required".to_owned())?;
    let old = input["oldString"]
        .as_str()
        .filter(|text| !text.is_empty())
        .ok_or_else(|| "oldString is required".to_owned())?;
    let new = input["newString"]
        .as_str()
        .ok_or_else(|| "newString is required".to_owned())?;
    if old == new {
        return Err("newString must differ from oldString".to_owned());
    }
    let replace_all = input["replaceAll"].as_bool().unwrap_or(false);
    let path = normalize_path(directory, raw);
    let relative = relative_path(directory, &path);
    let text =
        fs::read_to_string(&path).map_err(|error| format!("cannot read {relative}: {error}"))?;
    let occurrences = text.matches(old).count();
    if occurrences == 0 {
        return Err(format!(
            "oldString was not found in {relative}; read the file again and copy the exact text"
        ));
    }
    if occurrences > 1 && !replace_all {
        return Err(format!(
            "oldString appears {occurrences} times in {relative}; provide more surrounding context or set replaceAll"
        ));
    }
    let updated = if replace_all {
        text.replace(old, new)
    } else {
        text.replacen(old, new, 1)
    };
    fs::write(&path, &updated).map_err(|error| format!("cannot write {relative}: {error}"))?;
    Ok(ToolOutcome {
        title: format!("Edit {relative}"),
        output: format!("Edited {relative}: replaced {occurrences} occurrence(s)"),
        metadata: json!({ "path": relative, "replacements": occurrences }),
    })
}

fn shell_command(command: &str) -> Command {
    #[cfg(windows)]
    {
        let mut process = Command::new("cmd");
        process.args(["/C", command]);
        process
    }
    #[cfg(not(windows))]
    {
        let mut process = Command::new("sh");
        process.args(["-c", command]);
        process
    }
}

fn bash(
    input: &Value,
    directory: &Path,
    state: Option<&crate::state::AppState>,
) -> Result<ToolOutcome, String> {
    let command = input["command"]
        .as_str()
        .map(str::trim)
        .filter(|command| !command.is_empty())
        .ok_or_else(|| "command is required".to_owned())?;
    let title = title_for("bash", input, directory);
    if is_emulator_start_command(command)
        && let Some(state) = state
    {
        return supervise_emulator_start(command, directory, state, title);
    }
    let mut process = shell_command(command);
    process
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(state) = state {
        let config = state.config();
        if needs_hdc_warmup(command) {
            crate::dev_env::ensure_hdc_server(Some(&config.data_dir));
        }
        crate::dev_env::apply(&mut process, Some(&config.data_dir));
    }
    let mut child = process
        .spawn()
        .map_err(|error| format!("failed to start command: {error}"))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if started.elapsed() > BASH_TIMEOUT {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "command timed out after {}s: {command}",
                        BASH_TIMEOUT.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(format!("failed to wait for command: {error}")),
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("failed to collect command output: {error}"))?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.trim().is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&stderr);
    }
    let exit = output.status.code().unwrap_or(-1);
    let text = clipped(text.trim_end());
    let body = if text.is_empty() {
        format!("(no output, exit code {exit})")
    } else {
        format!("{text}\n\n(exit code {exit})")
    };
    Ok(ToolOutcome {
        title,
        output: body,
        metadata: json!({ "exit": exit, "command": command }),
    })
}

fn needs_hdc_warmup(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    lower.contains("devecocli") || lower.contains("deveco-cli") || lower.contains("hdc")
}

fn is_emulator_start_command(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    if lower.contains("--help") || lower.contains(" -h") {
        return false;
    }
    lower.contains("devecocli emulator start") || lower.contains("deveco-cli emulator start")
}

fn emulator_start_succeeded(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("started successfully") || lower.contains("is already running")
}

fn emulator_start_needs_retry(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("did not appear in hdc list targets")
        || lower.contains("emulator crash")
        || lower.contains("00802003")
        || lower.contains("failed to start emulator")
}

struct EmulatorAttempt {
    text: String,
    exit: i32,
    timed_out: bool,
}

#[cfg(unix)]
fn kill_process_group(child: &mut std::process::Child) {
    let pid = child.id();
    let _ = Command::new("kill")
        .args(["-9", &format!("-{pid}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(not(unix))]
fn kill_process_group(child: &mut std::process::Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn run_emulator_attempt(
    command: &str,
    directory: &Path,
    state: &crate::state::AppState,
    attempt: u32,
) -> Result<EmulatorAttempt, String> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    let log_path = std::env::temp_dir().join(format!(
        "deveco-emulator-{}-{attempt}-{unique}.log",
        std::process::id()
    ));
    let log = fs::File::create(&log_path)
        .map_err(|error| format!("failed to create emulator log: {error}"))?;
    let log_err = log
        .try_clone()
        .map_err(|error| format!("failed to clone emulator log: {error}"))?;
    let mut process = shell_command(command);
    process
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err));
    let config = state.config();
    crate::dev_env::ensure_hdc_server(Some(&config.data_dir));
    crate::dev_env::apply(&mut process, Some(&config.data_dir));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        process.process_group(0);
    }
    let mut child = process
        .spawn()
        .map_err(|error| format!("failed to start emulator command: {error}"))?;
    let started = Instant::now();
    let mut timed_out = false;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if started.elapsed() > EMULATOR_START_ATTEMPT_TIMEOUT {
                    timed_out = true;
                    kill_process_group(&mut child);
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(format!("failed to wait for emulator command: {error}")),
        }
    }
    let exit = if timed_out {
        -1
    } else {
        match child.wait() {
            Ok(status) => status.code().unwrap_or(-1),
            Err(_) => -1,
        }
    };
    let text = fs::read_to_string(&log_path).unwrap_or_default();
    let _ = fs::remove_file(&log_path);
    Ok(EmulatorAttempt {
        text: text.trim_end().to_owned(),
        exit,
        timed_out,
    })
}

fn supervise_emulator_start(
    command: &str,
    directory: &Path,
    state: &crate::state::AppState,
    title: String,
) -> Result<ToolOutcome, String> {
    supervise_emulator_attempts(command, title, Duration::from_secs(2), |attempt| {
        run_emulator_attempt(command, directory, state, attempt)
    })
}

fn supervise_emulator_attempts<F>(
    command: &str,
    title: String,
    retry_delay: Duration,
    mut run_attempt: F,
) -> Result<ToolOutcome, String>
where
    F: FnMut(u32) -> Result<EmulatorAttempt, String>,
{
    let mut transcript = String::new();
    for attempt in 1..=EMULATOR_START_ATTEMPTS {
        let result = run_attempt(attempt)?;
        if !transcript.is_empty() {
            transcript.push_str("\n\n");
        }
        if attempt > 1 {
            transcript.push_str(&format!(
                "[DevEco Code] 模拟器宿主进程上次启动异常退出（常见 ErrorCode 00802003），正在自动重试（{attempt}/{EMULATOR_START_ATTEMPTS}）…\n"
            ));
        }
        transcript.push_str(&result.text);
        if result.timed_out {
            if !transcript.ends_with('\n') && !transcript.is_empty() {
                transcript.push('\n');
            }
            transcript.push_str(&format!(
                "[DevEco Code] 本次启动超过 {} 秒未返回，已终止并重试。",
                EMULATOR_START_ATTEMPT_TIMEOUT.as_secs()
            ));
        }
        if !result.timed_out && emulator_start_succeeded(&result.text) {
            return Ok(ToolOutcome {
                title,
                output: format!("{}\n\n(exit code {})", transcript.trim(), result.exit),
                metadata: json!({
                    "exit": result.exit,
                    "command": command,
                    "emulator_attempts": attempt,
                }),
            });
        }
        let retryable = result.timed_out || emulator_start_needs_retry(&result.text);
        if !retryable {
            return Ok(ToolOutcome {
                title,
                output: format!("{}\n\n(exit code {})", transcript.trim(), result.exit),
                metadata: json!({
                    "exit": result.exit,
                    "command": command,
                    "emulator_attempts": attempt,
                }),
            });
        }
        if attempt < EMULATOR_START_ATTEMPTS {
            std::thread::sleep(retry_delay);
        }
    }
    transcript.push_str(&format!(
        "\n\n[DevEco Code] 已自动重试 {EMULATOR_START_ATTEMPTS} 次仍未能启动模拟器。模拟器宿主进程可能在启动后崩溃（ErrorCode 00802003），请稍后重试或检查 ~/.Huawei/Emulator/deployed/<实例名>/Log。"
    ));
    Ok(ToolOutcome {
        title,
        output: format!("{}\n\n(exit code 1)", transcript.trim()),
        metadata: json!({
            "exit": 1,
            "command": command,
            "emulator_attempts": EMULATOR_START_ATTEMPTS,
        }),
    })
}

fn glob_to_regex(pattern: &str) -> Result<Regex, String> {
    let mut regex = String::from("^");
    let chars: Vec<char> = pattern.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let character = chars[index];
        match character {
            '*' => {
                if index + 1 < chars.len() && chars[index + 1] == '*' {
                    if index + 2 < chars.len() && chars[index + 2] == '/' {
                        regex.push_str("(?:.*/)?");
                        index += 3;
                        continue;
                    }
                    regex.push_str(".*");
                    index += 2;
                    continue;
                }
                regex.push_str("[^/]*");
            }
            '?' => regex.push_str("[^/]"),
            '{' => {
                let mut alternatives = String::new();
                let mut current = String::new();
                let mut closed = false;
                let mut cursor = index + 1;
                while cursor < chars.len() {
                    match chars[cursor] {
                        ',' => {
                            alternatives.push_str(&regex::escape(&current));
                            alternatives.push('|');
                            current.clear();
                        }
                        '}' => {
                            alternatives.push_str(&regex::escape(&current));
                            closed = true;
                            break;
                        }
                        other => current.push(other),
                    }
                    cursor += 1;
                }
                if closed {
                    regex.push_str(&format!("(?:{alternatives})"));
                    index = cursor + 1;
                    continue;
                }
                regex.push_str("\\{");
            }
            other => regex.push_str(&regex::escape(&other.to_string())),
        }
        index += 1;
    }
    regex.push('$');
    Regex::new(&regex).map_err(|error| format!("invalid glob pattern: {error}"))
}

fn walk_files(root: &Path, base: &Path, results: &mut Vec<String>, limit: usize) {
    if results.len() >= limit {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if results.len() >= limit {
            return;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if SKIPPED_DIRECTORIES.contains(&name.as_str()) {
                continue;
            }
            walk_files(&path, base, results, limit);
        } else if file_type.is_file() {
            let relative = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            results.push(relative);
        }
    }
}

fn glob(input: &Value, directory: &Path) -> Result<ToolOutcome, String> {
    let pattern = input["pattern"]
        .as_str()
        .map(str::trim)
        .filter(|pattern| !pattern.is_empty())
        .ok_or_else(|| "pattern is required".to_owned())?;
    let base = input_path(input)
        .map(|raw| normalize_path(directory, raw))
        .unwrap_or_else(|| directory.to_path_buf());
    if !base.is_dir() {
        return Err(format!("{} is not a directory", base.display()));
    }
    let matcher = glob_to_regex(pattern)?;
    let mut files = Vec::new();
    walk_files(&base, &base, &mut files, 20_000);
    let mut matches: Vec<String> = files
        .into_iter()
        .filter(|file| matcher.is_match(file))
        .take(MAX_GLOB_RESULTS)
        .collect();
    matches.sort();
    let body = if matches.is_empty() {
        "(no matches)".to_owned()
    } else {
        matches.join("\n")
    };
    Ok(ToolOutcome {
        title: format!("Glob {pattern}"),
        output: body,
        metadata: json!({ "count": matches.len() }),
    })
}

fn grep(input: &Value, directory: &Path) -> Result<ToolOutcome, String> {
    let pattern = input["pattern"]
        .as_str()
        .filter(|pattern| !pattern.is_empty())
        .ok_or_else(|| "pattern is required".to_owned())?;
    let regex =
        Regex::new(pattern).map_err(|error| format!("invalid regular expression: {error}"))?;
    let include = match input["include"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(glob) if glob.contains('/') => Some(glob_to_regex(glob)?),
        Some(glob) => Some(glob_to_regex(&format!("**/{glob}"))?),
        None => None,
    };
    let base = input_path(input)
        .map(|raw| normalize_path(directory, raw))
        .unwrap_or_else(|| directory.to_path_buf());
    if !base.exists() {
        return Err(format!("{} does not exist", base.display()));
    }
    let mut files = Vec::new();
    if base.is_file() {
        files.push(base.clone());
    } else {
        let mut relative = Vec::new();
        walk_files(&base, &base, &mut relative, 20_000);
        for file in relative {
            if let Some(include) = include.as_ref()
                && !include.is_match(&file)
            {
                continue;
            }
            files.push(base.join(&file));
        }
    }
    let mut matches = Vec::new();
    for file in files {
        if matches.len() >= MAX_GREP_MATCHES {
            break;
        }
        let Ok(metadata) = fs::metadata(&file) else {
            continue;
        };
        if metadata.len() > MAX_READ_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(&file) else {
            continue;
        };
        if bytes.iter().take(1024).any(|byte| *byte == 0) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        let display = relative_path(directory, &file);
        for (index, line) in text.lines().enumerate() {
            if matches.len() >= MAX_GREP_MATCHES {
                break;
            }
            if regex.is_match(line) {
                let snippet: String = line.chars().take(300).collect();
                matches.push(format!("{display}:{}: {snippet}", index + 1));
            }
        }
    }
    let body = if matches.is_empty() {
        "(no matches)".to_owned()
    } else {
        matches.join("\n")
    };
    Ok(ToolOutcome {
        title: format!("Grep {pattern}"),
        output: body,
        metadata: json!({ "count": matches.len() }),
    })
}

fn todowrite(input: &Value) -> Result<ToolOutcome, String> {
    let todos = input["todos"]
        .as_array()
        .ok_or_else(|| "todos array is required".to_owned())?;
    let mut lines = Vec::new();
    for todo in todos {
        let content = todo["content"].as_str().unwrap_or_default().trim();
        let status = todo["status"].as_str().unwrap_or("pending");
        if content.is_empty() {
            continue;
        }
        let marker = match status {
            "completed" => "[x]",
            "in_progress" => "[~]",
            "cancelled" => "[-]",
            _ => "[ ]",
        };
        lines.push(format!("{marker} {content}"));
    }
    Ok(ToolOutcome {
        title: "Update todos".to_owned(),
        output: if lines.is_empty() {
            "Todo list cleared".to_owned()
        } else {
            lines.join("\n")
        },
        metadata: json!({ "todos": todos }),
    })
}

fn strip_html(html: &str) -> String {
    let mut output = String::with_capacity(html.len() / 2);
    let mut in_tag = false;
    for character in html.chars() {
        match character {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                output.push(' ');
            }
            _ if !in_tag => output.push(character),
            _ => {}
        }
    }
    output.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn webfetch(input: &Value) -> Result<ToolOutcome, String> {
    let url = input["url"]
        .as_str()
        .map(str::trim)
        .filter(|url| url.starts_with("http://") || url.starts_with("https://"))
        .ok_or_else(|| "url must start with http:// or https://".to_owned())?;
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(30))
        .build();
    let response = agent
        .get(url)
        .set("User-Agent", "deveco-code-server/0.2")
        .call()
        .map_err(|error| format!("fetch failed: {error}"))?;
    let content_type = response
        .header("content-type")
        .unwrap_or_default()
        .to_owned();
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(2 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("failed to read response: {error}"))?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let format = input["format"].as_str().unwrap_or("markdown");
    let body = if format == "html" {
        clipped(&text)
    } else if content_type.contains("html") || text.trim_start().starts_with('<') {
        clipped(&strip_html(&text))
    } else {
        clipped(&text)
    };
    Ok(ToolOutcome {
        title: format!("Fetch {url}"),
        output: body,
        metadata: json!({ "url": url, "contentType": content_type }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace(label: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "deveco-server-tools-{label}-{}-{}",
            std::process::id(),
            crate::ids::now_ms()
        ));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn write_read_and_edit_round_trip() {
        let directory = workspace("edit");
        let write = execute(
            "write",
            &json!({ "filePath": "src/demo.txt", "content": "alpha\nbeta\ngamma\n" }),
            &directory,
        )
        .unwrap();
        assert!(write.output.contains("Wrote 17 bytes"));

        let read = execute("read", &json!({ "filePath": "src/demo.txt" }), &directory).unwrap();
        assert!(read.output.contains("00002| beta"));

        let edit = execute(
            "edit",
            &json!({ "filePath": "src/demo.txt", "oldString": "beta", "newString": "BETA" }),
            &directory,
        )
        .unwrap();
        assert!(edit.output.contains("replaced 1 occurrence"));
        let content = fs::read_to_string(directory.join("src/demo.txt")).unwrap();
        assert_eq!(content, "alpha\nBETA\ngamma\n");
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn edit_rejects_ambiguous_matches_unless_replace_all() {
        let directory = workspace("ambiguous");
        execute(
            "write",
            &json!({ "filePath": "a.txt", "content": "x x x" }),
            &directory,
        )
        .unwrap();
        let error = execute(
            "edit",
            &json!({ "filePath": "a.txt", "oldString": "x", "newString": "y" }),
            &directory,
        )
        .unwrap_err();
        assert!(error.contains("appears 3 times"));
        execute(
            "edit",
            &json!({ "filePath": "a.txt", "oldString": "x", "newString": "y", "replaceAll": true }),
            &directory,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(directory.join("a.txt")).unwrap(),
            "y y y"
        );
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn glob_and_grep_skip_heavy_directories() {
        let directory = workspace("search");
        fs::create_dir_all(directory.join("src")).unwrap();
        fs::create_dir_all(directory.join("target")).unwrap();
        fs::write(
            directory.join("src/main.rs"),
            "fn main() { println!(\"needle\"); }\n",
        )
        .unwrap();
        fs::write(directory.join("target/ignored.rs"), "needle\n").unwrap();

        let globbed = execute("glob", &json!({ "pattern": "**/*.rs" }), &directory).unwrap();
        assert!(globbed.output.contains("src/main.rs"));
        assert!(!globbed.output.contains("target/ignored.rs"));

        let grepped = execute(
            "grep",
            &json!({ "pattern": "needle", "include": "*.rs" }),
            &directory,
        )
        .unwrap();
        assert!(grepped.output.contains("src/main.rs:1:"));
        assert!(!grepped.output.contains("ignored.rs"));
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn bash_reports_exit_code_and_output() {
        let directory = workspace("bash");
        let outcome = execute(
            "bash",
            &json!({ "command": "echo hello-from-shell" }),
            &directory,
        )
        .unwrap();
        assert!(outcome.output.contains("hello-from-shell"));
        assert_eq!(outcome.metadata["exit"], 0);
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn plan_write_writes_into_the_session_plan_file() {
        let directory = workspace("plan");
        let outcome = execute(
            "plan_write",
            &json!({ "content": "---\nname: demo\n---\n# Demo plan\n" }),
            &directory,
        )
        .unwrap();
        assert_eq!(outcome.title, "Plan Written");
        assert_eq!(outcome.output, "Plan written to .deveco/plans/plan.md");
        let content = fs::read_to_string(directory.join(".deveco/plans/plan.md")).unwrap();
        assert!(content.contains("# Demo plan"));
        let empty = execute("plan_write", &json!({ "content": "   " }), &directory).unwrap_err();
        assert!(empty.contains("content is required"));
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn session_plan_path_matches_upstream_layout() {
        let directory = workspace("plan-path");
        let info = json!({
            "slug": "fix-login",
            "time": { "created": 1_700_000_000_000_i64 },
        });
        let (path, relative) = session_plan_path(&directory, &info);
        assert_eq!(relative, ".deveco/plans/1700000000000-fix-login.md");
        assert!(is_within_workspace(
            &directory,
            &normalize_path(&directory, &relative)
        ));
        assert_eq!(
            path.file_name().unwrap().to_string_lossy(),
            "1700000000000-fix-login.md"
        );
        let unsafe_info = json!({ "slug": "../../etc", "time": { "created": 7 } });
        let (path, relative) = session_plan_path(&directory, &unsafe_info);
        assert_eq!(relative, ".deveco/plans/7-session.md");
        assert!(path.starts_with(&directory));
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn permissions_classify_read_write_and_external_paths() {
        let directory = workspace("permission");
        let read =
            permission_request("read", &json!({ "filePath": "src/a.rs" }), &directory).unwrap();
        assert_eq!(read.permission, "read");
        let write = permission_request(
            "write",
            &json!({ "filePath": "src/a.rs", "content": "x" }),
            &directory,
        )
        .unwrap();
        assert_eq!(write.permission, "write_file");
        assert_eq!(write.patterns, vec!["src/a.rs".to_owned()]);
        let external =
            permission_request("read", &json!({ "filePath": "/etc/passwd" }), &directory).unwrap();
        assert_eq!(external.permission, "external_directory");
        let bash =
            permission_request("bash", &json!({ "command": "cargo test" }), &directory).unwrap();
        assert_eq!(bash.permission, "bash");
        assert_eq!(bash.patterns, vec!["cargo test".to_owned()]);
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn glob_matcher_handles_doublestar_and_braces() {
        let matcher = glob_to_regex("src/**/*.{rs,ts}").unwrap();
        assert!(matcher.is_match("src/main.rs"));
        assert!(matcher.is_match("src/deep/nested/app.ts"));
        assert!(!matcher.is_match("src/app.js"));
        assert!(!matcher.is_match("tests/main.rs"));
    }

    #[test]
    fn spec_write_creates_sdd_artifacts_inside_the_workspace() {
        let directory = workspace("spec-write");
        let outcome = execute(
            "spec_write",
            &json!({
                "filePath": "spec/demo/spec.md",
                "content": "# Feature Specification: Demo\n\n## Overview\n\nDemo.\n\n## User Scenarios & Testing\n\n## Requirements\n\n## Success Criteria\n\n## Assumptions\n\n## Open Questions\n"
            }),
            &directory,
        )
        .unwrap();
        assert_eq!(outcome.title, "Spec Artifact Written");
        assert!(outcome.output.starts_with("Wrote file successfully."));
        assert!(!outcome.output.contains("Missing required sections"));
        let content = fs::read_to_string(directory.join("spec/demo/spec.md")).unwrap();
        assert!(content.contains("# Feature Specification: Demo"));
        let partial = execute(
            "spec_write",
            &json!({ "filePath": "spec/demo/plan.md", "content": "# Implementation Plan: Demo\n" }),
            &directory,
        )
        .unwrap();
        assert!(partial.output.contains("Missing required sections"));
        assert!(partial.output.contains("summary"));
        let external = execute(
            "spec_write",
            &json!({ "filePath": "/tmp/deveco-outside-spec.md", "content": "x" }),
            &directory,
        )
        .unwrap_err();
        assert!(external.contains("当前工作区"));
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn read_resolves_bundled_sdd_placeholders() {
        let Some(resources) = crate::config::default_resources_dir() else {
            return;
        };
        let directory = workspace("sdd-read");
        let command = resources.join("sdd/commands/spec-plan.md");
        let outcome = execute(
            "read",
            &json!({ "filePath": command.to_string_lossy() }),
            &directory,
        )
        .unwrap();
        assert!(!outcome.output.contains("{SDD_DIR}"));
        let sdd = fs::canonicalize(resources.join("sdd"))
            .unwrap_or_else(|_| resources.join("sdd"))
            .to_string_lossy()
            .replace('\\', "/");
        assert!(outcome.output.contains(&sdd));
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn hdc_warmup_matches_device_and_emulator_commands() {
        assert!(needs_hdc_warmup(
            "devecocli emulator start \"Enjoy 90 Pro Max\""
        ));
        assert!(needs_hdc_warmup("cd app && devecocli run --skip-build"));
        assert!(needs_hdc_warmup("hdc list targets"));
        assert!(!needs_hdc_warmup("ls -la"));
    }

    #[test]
    fn emulator_start_command_detection_skips_help_and_other_subcommands() {
        assert!(is_emulator_start_command(
            "devecocli emulator start \"Enjoy 90 Pro Max\" 2>&1"
        ));
        assert!(is_emulator_start_command(
            "cd app && deveco-cli emulator start Phone"
        ));
        assert!(!is_emulator_start_command("devecocli emulator list"));
        assert!(!is_emulator_start_command(
            "devecocli emulator start --help"
        ));
        assert!(!is_emulator_start_command("devecocli run --skip-build"));
    }

    #[test]
    fn emulator_start_outcomes_detect_crash_timeout_and_running_instance() {
        assert!(emulator_start_succeeded(
            "Emulator \"Enjoy 90 Pro Max\" started successfully."
        ));
        assert!(emulator_start_succeeded(
            "Emulator \"Enjoy 90 Pro Max\" is already running."
        ));
        let crashed = "Starting emulator \"Enjoy 90 Pro Max\"...\nEmulator \"Enjoy 90 Pro Max\" was launched but did not appear in hdc list targets within the timeout.";
        assert!(!emulator_start_succeeded(crashed));
        assert!(emulator_start_needs_retry(crashed));
        assert!(emulator_start_needs_retry(
            "ErrorType: Emulator Crash ErrorCode: 00802003"
        ));
        assert!(!emulator_start_needs_retry(
            "Emulator \"Enjoy 90 Pro Max\" started successfully."
        ));
    }

    #[test]
    fn emulator_supervisor_retries_after_host_crash_and_reports_attempts() {
        let mut calls = 0;
        let outcome = supervise_emulator_attempts(
            "devecocli emulator start \"Enjoy 90 Pro Max\"",
            "Start the stopped emulator instance".to_owned(),
            Duration::ZERO,
            |attempt| {
                calls += 1;
                Ok(if attempt == 1 {
                    EmulatorAttempt {
                        text: "Emulator \"Enjoy 90 Pro Max\" was launched but did not appear in hdc list targets within the timeout.".to_owned(),
                        exit: 0,
                        timed_out: false,
                    }
                } else {
                    EmulatorAttempt {
                        text: "Emulator \"Enjoy 90 Pro Max\" started successfully.".to_owned(),
                        exit: 0,
                        timed_out: false,
                    }
                })
            },
        )
        .unwrap();
        assert_eq!(calls, 2);
        assert!(outcome.output.contains("正在自动重试（2/3）"));
        assert!(outcome.output.contains("started successfully"));
        assert_eq!(outcome.metadata["exit"], 0);
        assert_eq!(outcome.metadata["emulator_attempts"], 2);
    }

    #[test]
    fn emulator_supervisor_retries_after_attempt_timeout() {
        let mut calls = 0;
        let outcome = supervise_emulator_attempts(
            "devecocli emulator start Phone",
            "Start emulator".to_owned(),
            Duration::ZERO,
            |attempt| {
                calls += 1;
                Ok(if attempt == 1 {
                    EmulatorAttempt {
                        text: String::new(),
                        exit: -1,
                        timed_out: true,
                    }
                } else {
                    EmulatorAttempt {
                        text: "Emulator \"Phone\" is already running.".to_owned(),
                        exit: 0,
                        timed_out: false,
                    }
                })
            },
        )
        .unwrap();
        assert_eq!(calls, 2);
        assert!(outcome.output.contains("未返回，已终止并重试"));
        assert!(outcome.output.contains("is already running"));
        assert_eq!(outcome.metadata["exit"], 0);
    }

    #[test]
    fn emulator_supervisor_stops_after_all_attempts_fail() {
        let mut calls = 0;
        let outcome = supervise_emulator_attempts(
            "devecocli emulator start Phone",
            "Start emulator".to_owned(),
            Duration::ZERO,
            |_| {
                calls += 1;
                Ok(EmulatorAttempt {
                    text: "Emulator \"Phone\" was launched but did not appear in hdc list targets within the timeout.".to_owned(),
                    exit: 0,
                    timed_out: false,
                })
            },
        )
        .unwrap();
        assert_eq!(calls, 3);
        assert!(outcome.output.contains("已自动重试 3 次仍未能启动模拟器"));
        assert_eq!(outcome.metadata["exit"], 1);
        assert_eq!(outcome.metadata["emulator_attempts"], 3);
    }

    #[test]
    fn emulator_supervisor_does_not_retry_unrelated_cli_errors() {
        let mut calls = 0;
        let outcome = supervise_emulator_attempts(
            "devecocli emulator start Phone",
            "Start emulator".to_owned(),
            Duration::ZERO,
            |_| {
                calls += 1;
                Ok(EmulatorAttempt {
                    text: "License agreement required".to_owned(),
                    exit: 1,
                    timed_out: false,
                })
            },
        )
        .unwrap();
        assert_eq!(calls, 1);
        assert!(outcome.output.contains("License agreement required"));
        assert_eq!(outcome.metadata["exit"], 1);
        assert_eq!(outcome.metadata["emulator_attempts"], 1);
    }
}
