//! HarmonyOS UI verification tools backed by the bundled
//! `ui-verification-mcp` runtime (`verify_ui` / `get_ui_verification_record`).
//!
//! The runtime is a Node MCP server spawned from
//! `<resources>/ui-verification/uiVerification.mjs` with the same model
//! environment as upstream DevEco Code (`UI_VERIFY_BASE_URL`,
//! `UI_VERIFY_API_KEY`, `UI_VERIFY_MODEL_NAME`). One process is kept alive per
//! service instance so `verify_ui` records can be exported afterwards.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use regex::Regex;
use serde_json::{Value, json};

use super::design::{UiModelConfig, resolve_ui_model};
use super::{ToolContext, ToolOutcome, is_within_workspace, normalize_path};
use crate::mcp::{ExternalMcp, connect_external_mcp};

const UI_VERIFY_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const MISSING_MODEL_MESSAGE: &str = "工具调用失败。请将以下内容原文告知用户，不要修改或补充：「UI 意图校验功能不可用：未配置多模态模型。请在配置文件中为 ui_verification agent 配置一个支持多模态的模型，或登录账号以使用内置多模态模型。」";

struct Runtime {
    worktree: PathBuf,
    base_url: String,
    api_key: String,
    model: String,
    mcp: ExternalMcp,
}

static RUNTIME: OnceLock<Mutex<Option<Runtime>>> = OnceLock::new();

fn runtime_slot() -> MutexGuard<'static, Option<Runtime>> {
    RUNTIME
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn resources_dir(context: &ToolContext) -> Option<PathBuf> {
    context
        .state
        .and_then(|state| state.config().resources_dir.clone())
        .or_else(crate::config::default_resources_dir)
}

fn data_dir(context: &ToolContext) -> Option<PathBuf> {
    context.state.map(|state| state.config().data_dir.clone())
}

fn unavailable() -> ToolOutcome {
    ToolOutcome {
        title: "UI verification unavailable".to_owned(),
        output: MISSING_MODEL_MESSAGE.to_owned(),
        metadata: json!({ "uiVerificationModel": null }),
    }
}

fn ensure_runtime(
    slot: &mut Option<Runtime>,
    context: &ToolContext,
    worktree: &Path,
    params: &UiModelConfig,
) -> Result<(), String> {
    let reuse = slot.as_ref().is_some_and(|runtime| {
        runtime.worktree == worktree
            && runtime.base_url == params.base_url
            && runtime.api_key == params.api_key
            && runtime.model == params.model
    });
    if reuse {
        return Ok(());
    }
    *slot = None;

    let resources = resources_dir(context).ok_or_else(|| "缺少内置 UI 校验资源目录".to_owned())?;
    let script = resources.join("ui-verification").join("uiVerification.mjs");
    if !script.is_file() {
        return Err(format!("缺少内置 UI 校验脚本：{}", script.display()));
    }
    let data = data_dir(context);
    let node = crate::dev_env::node_binary(data.as_deref());
    let log_dir = data
        .clone()
        .unwrap_or_else(|| std::env::temp_dir().join("deveco-code"))
        .join("log")
        .join("deveco-mcp")
        .join("uiVerificationLog");
    fs::create_dir_all(&log_dir).map_err(|error| format!("无法创建 UI 校验日志目录：{error}"))?;

    let mut environment = vec![
        (
            "LOG_PATH".to_owned(),
            log_dir.to_string_lossy().into_owned(),
        ),
        ("UI_VERIFY_BASE_URL".to_owned(), params.base_url.clone()),
        ("UI_VERIFY_API_KEY".to_owned(), params.api_key.clone()),
        ("UI_VERIFY_MODEL_NAME".to_owned(), params.model.clone()),
    ];
    environment.extend(crate::dev_env::environment(data.as_deref()));
    if let Some(hdc) = crate::dev_env::hdc_binary(data.as_deref()) {
        environment.push((
            "UI_VERIFY_HDC_PATH".to_owned(),
            hdc.to_string_lossy().into_owned(),
        ));
    }
    let mcp = connect_external_mcp(
        "deveco-ui-verification",
        vec![
            node.to_string_lossy().into_owned(),
            script.to_string_lossy().into_owned(),
            log_dir.to_string_lossy().into_owned(),
        ],
        environment,
        worktree,
        UI_VERIFY_TIMEOUT,
    )?;
    *slot = Some(Runtime {
        worktree: worktree.to_path_buf(),
        base_url: params.base_url.clone(),
        api_key: params.api_key.clone(),
        model: params.model.clone(),
        mcp,
    });
    Ok(())
}

fn is_harmony_project(directory: &Path) -> bool {
    directory.join("build-profile.json5").is_file()
        && (directory.join("hvigorfile.ts").is_file() || directory.join("hvigorfile.js").is_file())
}

fn find_harmony_project(start: &Path) -> Option<PathBuf> {
    if is_harmony_project(start) {
        return Some(start.to_path_buf());
    }
    let mut frontier = vec![start.to_path_buf()];
    for _ in 0..3 {
        let mut next = Vec::new();
        for current in frontier {
            let Ok(entries) = fs::read_dir(&current) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name == "node_modules" || name == "oh_modules" || name.starts_with('.') {
                    continue;
                }
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                if is_harmony_project(&path) {
                    return Some(path);
                }
                next.push(path);
            }
        }
        frontier = next;
        if frontier.is_empty() {
            break;
        }
    }
    None
}

fn read_bundle_name(directory: &Path) -> Result<String, String> {
    let project = find_harmony_project(directory).ok_or_else(|| {
        "bundleName 未填写，自动从 AppScope/app.json5 获取失败: HarmonyOS project not found"
            .to_owned()
    })?;
    let app_json = project.join("AppScope").join("app.json5");
    let content = fs::read_to_string(&app_json).map_err(|error| {
        format!("bundleName 未填写，自动从 AppScope/app.json5 获取失败: {error}")
    })?;
    let pattern = Regex::new(r#""bundleName"\s*:\s*"([^"]+)""#)
        .unwrap_or_else(|_| Regex::new(r#""bundleName""#).unwrap());
    pattern
        .captures(&content)
        .and_then(|captures| captures.get(1))
        .map(|matched| matched.as_str().to_owned())
        .filter(|bundle| !bundle.trim().is_empty())
        .ok_or_else(|| {
            "bundleName 未填写，自动从 AppScope/app.json5 获取失败: bundleName not found".to_owned()
        })
}

fn parse_verification_id(output: &str) -> Option<String> {
    let value: Value = serde_json::from_str(output).ok()?;
    value["id"]
        .as_str()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(ToOwned::to_owned)
}

pub(super) fn verify_ui(
    input: &Value,
    context: &ToolContext,
    directory: &Path,
) -> Result<ToolOutcome, String> {
    let test_plan = input["testPlan"]
        .as_str()
        .map(str::trim)
        .filter(|plan| !plan.is_empty())
        .ok_or_else(|| "testPlan is required".to_owned())?;
    let params = match resolve_ui_model(context) {
        Ok(params) => params,
        Err(_) => return Ok(unavailable()),
    };
    let bundle_name = match input["bundleName"]
        .as_str()
        .map(str::trim)
        .filter(|bundle| !bundle.is_empty())
    {
        Some(bundle) => bundle.to_owned(),
        None => match read_bundle_name(directory) {
            Ok(bundle) => bundle,
            Err(error) => {
                return Ok(ToolOutcome {
                    title: "UI verification".to_owned(),
                    output: error,
                    metadata: json!({}),
                });
            }
        },
    };
    let mut payload = json!({
        "bundleName": bundle_name,
        "testPlan": test_plan,
        "freshStart": input["freshStart"].as_bool().unwrap_or(false),
        "sessionId": context.session_id,
    });
    if let Some(device) = input["device"]
        .as_str()
        .map(str::trim)
        .filter(|device| !device.is_empty())
    {
        payload["device"] = json!(device);
    }
    let mut slot = runtime_slot();
    if let Err(error) = ensure_runtime(&mut slot, context, directory, &params) {
        return Err(format!("无法启动 UI 校验运行时：{error}"));
    }
    let runtime = slot
        .as_ref()
        .ok_or_else(|| "UI 校验运行时未初始化".to_owned())?;
    let output = runtime.mcp.call_tool("verifyUI", &payload)?;
    let id = parse_verification_id(&output);
    let mut metadata = json!({ "uiVerificationModel": params.model });
    if let Some(id) = id.as_ref() {
        metadata["id"] = json!(id);
    }
    if input.get("goalReport").is_some_and(Value::is_object) {
        metadata["goalReportRecorded"] = json!(false);
        return Ok(ToolOutcome {
            title: "UI verification".to_owned(),
            output: format!(
                "{output}\n\n[GOAL_UI_RECORD_ERROR] 当前内置服务未启用 Goal 报告自动归档；请继续以本次 verify_ui 返回结果为依据。"
            ),
            metadata,
        });
    }
    Ok(ToolOutcome {
        title: "UI verification".to_owned(),
        output,
        metadata,
    })
}

pub(super) fn get_ui_verification_record(
    input: &Value,
    context: &ToolContext,
    directory: &Path,
) -> Result<ToolOutcome, String> {
    let id = input["id"]
        .as_str()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "id is required".to_owned())?;
    let dirname = input["dirname"]
        .as_str()
        .map(str::trim)
        .filter(|dirname| !dirname.is_empty())
        .ok_or_else(|| "dirname is required".to_owned())?;
    let target = normalize_path(directory, dirname);
    if !is_within_workspace(directory, &target) {
        return Err(format!(
            "Path traversal detected: {dirname} resolves outside worktree {}",
            directory.display()
        ));
    }
    let params = match resolve_ui_model(context) {
        Ok(params) => params,
        Err(_) => return Ok(unavailable()),
    };
    let mut slot = runtime_slot();
    if let Err(error) = ensure_runtime(&mut slot, context, directory, &params) {
        return Err(format!("无法启动 UI 校验运行时：{error}"));
    }
    let runtime = slot
        .as_ref()
        .ok_or_else(|| "UI 校验运行时未初始化".to_owned())?;
    let output = runtime.mcp.call_tool(
        "getVerificationRecord",
        &json!({
            "id": id,
            "dirname": target.to_string_lossy(),
        }),
    )?;
    Ok(ToolOutcome {
        title: "UI verification record".to_owned(),
        output,
        metadata: json!({}),
    })
}
