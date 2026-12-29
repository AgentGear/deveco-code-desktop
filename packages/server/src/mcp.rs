//! Minimal MCP (Model Context Protocol) client for the built-in service.
//!
//! Supports local stdio servers and Streamable HTTP servers. Tools exposed by
//! connected servers are injected into the agent tool list using the same
//! `<server>_<tool>` naming scheme as upstream deveco-code.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::config::ServerConfig;
use crate::providers;

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MAX_TOOL_PAGES: usize = 50;
const PROTOCOL_VERSION: &str = "2025-06-18";
const CLIENT_NAME: &str = "deveco-code";

#[derive(Clone, Debug, PartialEq, Eq)]
enum Transport {
    Local {
        command: Vec<String>,
        environment: Vec<(String, String)>,
        cwd: Option<String>,
    },
    Remote {
        url: String,
        headers: Vec<(String, String)>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ServerSpec {
    transport: Transport,
    timeout: Duration,
    enabled: bool,
}

impl ServerSpec {
    fn parse(value: &Value) -> Result<Self, String> {
        if !value.is_object() {
            return Err("MCP 配置必须是对象".to_owned());
        }
        let timeout_ms = value["timeout"]
            .as_u64()
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .clamp(1_000, 600_000);
        let enabled = value["enabled"].as_bool().unwrap_or(true);
        let kind = value["type"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();

        let transport = match kind.as_str() {
            "local" | "stdio" => parse_local(value)?,
            "remote" | "http" | "streamable-http" | "sse" => parse_remote(value)?,
            "" => {
                if value.get("command").is_some() {
                    parse_local(value)?
                } else if value.get("url").is_some() {
                    parse_remote(value)?
                } else {
                    return Err("MCP 配置缺少 type（local 或 remote）".to_owned());
                }
            }
            other => return Err(format!("不支持的 MCP 类型：{other}")),
        };
        Ok(Self {
            transport,
            timeout: Duration::from_millis(timeout_ms),
            enabled,
        })
    }
}

fn parse_local(value: &Value) -> Result<Transport, String> {
    let command = match value.get("command") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>(),
        Some(Value::String(command)) => command
            .split_whitespace()
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    if command.is_empty() {
        return Err("本地 MCP 服务缺少 command".to_owned());
    }
    Ok(Transport::Local {
        command,
        environment: string_pairs(value.get("environment")),
        cwd: value["cwd"]
            .as_str()
            .map(str::trim)
            .filter(|cwd| !cwd.is_empty())
            .map(ToOwned::to_owned),
    })
}

fn parse_remote(value: &Value) -> Result<Transport, String> {
    let url = value["url"].as_str().unwrap_or_default().trim().to_owned();
    if url.is_empty() {
        return Err("远程 MCP 服务缺少 url".to_owned());
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(format!("MCP url 必须是 http(s) 地址：{url}"));
    }
    Ok(Transport::Remote {
        url,
        headers: string_pairs(value.get("headers")),
    })
}

fn string_pairs(value: Option<&Value>) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    if let Some(map) = value.and_then(Value::as_object) {
        for (key, item) in map {
            let rendered = match item {
                Value::String(text) => text.clone(),
                Value::Null => continue,
                other => other.to_string(),
            };
            pairs.push((key.clone(), rendered));
        }
    }
    pairs
}

#[derive(Clone, Debug)]
struct McpTool {
    name: String,
    key: String,
    description: String,
    input_schema: Value,
}

fn sanitize(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn tool_key(server: &str, tool: &str) -> String {
    let prefix = format!("{}_", sanitize(server));
    let name = sanitize(tool);
    if sanitize(server) == "homegraph" && name.starts_with(&prefix) {
        name
    } else {
        format!("{prefix}{name}")
    }
}

#[derive(Debug)]
enum RpcError {
    Unauthorized(String),
    Other(String),
}

impl RpcError {
    fn message(&self) -> &str {
        match self {
            Self::Unauthorized(message) | Self::Other(message) => message,
        }
    }
}

enum McpClient {
    Stdio(StdioClient),
    Http(HttpClient),
}

impl McpClient {
    fn request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        match self {
            Self::Stdio(client) => client.request(method, params),
            Self::Http(client) => client.request(method, params),
        }
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), RpcError> {
        match self {
            Self::Stdio(client) => client.notify(method, params),
            Self::Http(client) => client.notify(method, params),
        }
    }
}

struct StdioClient {
    child: Mutex<Child>,
    stdin: Mutex<ChildStdin>,
    rx: Mutex<Receiver<Value>>,
    next_id: AtomicU64,
    directory: PathBuf,
    timeout: Duration,
}

impl Drop for StdioClient {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl StdioClient {
    fn new(spec: &ServerSpec, directory: &Path) -> Result<Self, RpcError> {
        let Transport::Local {
            command,
            environment,
            cwd,
        } = &spec.transport
        else {
            return Err(RpcError::Other("MCP 传输类型不匹配".to_owned()));
        };
        let program = &command[0];
        let working_dir = match cwd {
            Some(cwd) => directory.join(cwd),
            None => directory.to_path_buf(),
        };
        let mut process = Command::new(program);
        process
            .args(&command[1..])
            .current_dir(&working_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (key, value) in environment {
            process.env(key, value);
        }
        let mut child = process
            .spawn()
            .map_err(|error| RpcError::Other(format!("无法启动 MCP 进程 {program}：{error}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| RpcError::Other("无法连接 MCP 进程输入".to_owned()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| RpcError::Other("无法连接 MCP 进程输出".to_owned()))?;
        let (tx, rx) = mpsc::channel::<Value>();
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                let Ok(line) = line else {
                    break;
                };
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                if let Ok(value) = serde_json::from_str::<Value>(line)
                    && tx.send(value).is_err()
                {
                    break;
                }
            }
        });
        Ok(Self {
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            rx: Mutex::new(rx),
            next_id: AtomicU64::new(1),
            directory: working_dir,
            timeout: spec.timeout,
        })
    }

    fn write_message(&self, message: &Value) -> Result<(), RpcError> {
        let mut stdin = self
            .stdin
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        writeln!(stdin, "{}", message)
            .and_then(|()| stdin.flush())
            .map_err(|error| RpcError::Other(format!("写入 MCP 进程失败：{error}")))
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), RpcError> {
        self.write_message(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
    }

    fn request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        self.write_message(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))?;
        let deadline = Instant::now() + self.timeout;
        let rx = self
            .rx
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(RpcError::Other(format!("MCP 请求超时：{method}")));
            }
            match rx.recv_timeout(remaining) {
                Ok(message) => {
                    if message.get("id") == Some(&Value::from(id)) {
                        return rpc_result(&message);
                    }
                    if message.get("method").is_some() && message.get("id").is_some() {
                        self.answer_server_request(&message);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    return Err(RpcError::Other(format!("MCP 请求超时：{method}")));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(RpcError::Other("MCP 进程已退出".to_owned()));
                }
            }
        }
    }

    fn answer_server_request(&self, message: &Value) {
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        let method = message["method"].as_str().unwrap_or_default();
        let response = match method {
            "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
            "roots/list" => {
                let uri = format!(
                    "file:///{}",
                    self.directory
                        .to_string_lossy()
                        .replace('\\', "/")
                        .trim_start_matches('/')
                );
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "roots": [{ "uri": uri }] },
                })
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("Method not found: {method}") },
            }),
        };
        let _ = self.write_message(&response);
    }
}

struct HttpClient {
    url: String,
    headers: Vec<(String, String)>,
    session: Mutex<Option<String>>,
    next_id: AtomicU64,
    agent: ureq::Agent,
}

impl HttpClient {
    fn new(url: &str, headers: &[(String, String)], timeout: Duration) -> Self {
        let agent = ureq::AgentBuilder::new().timeout(timeout).build();
        Self {
            url: url.to_owned(),
            headers: headers.to_vec(),
            session: Mutex::new(None),
            next_id: AtomicU64::new(1),
            agent,
        }
    }

    fn post(&self, body: &Value, expect_id: Option<u64>) -> Result<Value, RpcError> {
        let mut request = self.agent.post(&self.url);
        request = request.set("Content-Type", "application/json");
        request = request.set("Accept", "application/json, text/event-stream");
        for (key, value) in &self.headers {
            request = request.set(key, value);
        }
        if let Some(session) = self
            .session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        {
            request = request.set("Mcp-Session-Id", &session);
        }
        match request.send_string(&body.to_string()) {
            Ok(response) => {
                if let Some(session) = response.header("Mcp-Session-Id") {
                    *self
                        .session
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                        Some(session.to_owned());
                }
                let content_type = response
                    .header("Content-Type")
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if content_type.contains("text/event-stream") {
                    return read_sse_response(response, expect_id);
                }
                let text = response
                    .into_string()
                    .map_err(|error| RpcError::Other(format!("读取 MCP 响应失败：{error}")))?;
                if text.trim().is_empty() {
                    return Ok(Value::Null);
                }
                let value: Value = serde_json::from_str(&text)
                    .map_err(|error| RpcError::Other(format!("MCP 响应不是有效 JSON：{error}")))?;
                match expect_id {
                    Some(id) => {
                        if value.get("id").and_then(Value::as_u64) == Some(id)
                            || value.get("id").is_none()
                        {
                            rpc_result(&value)
                        } else {
                            Ok(value)
                        }
                    }
                    None => Ok(value),
                }
            }
            Err(ureq::Error::Status(code, response)) => {
                let text = response.into_string().unwrap_or_default();
                let message = serde_json::from_str::<Value>(&text)
                    .ok()
                    .and_then(|value| {
                        value["error"]["message"]
                            .as_str()
                            .or_else(|| value["message"].as_str())
                            .map(ToOwned::to_owned)
                    })
                    .filter(|message| !message.trim().is_empty())
                    .unwrap_or_else(|| {
                        if text.trim().is_empty() {
                            format!("HTTP {code}")
                        } else {
                            text.trim().chars().take(200).collect()
                        }
                    });
                if code == 401 || code == 403 {
                    Err(RpcError::Unauthorized(message))
                } else {
                    Err(RpcError::Other(format!("MCP HTTP {code}：{message}")))
                }
            }
            Err(error) => Err(RpcError::Other(format!("MCP 请求失败：{error}"))),
        }
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), RpcError> {
        let body = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        self.post(&body, None).map(|_| ())
    }

    fn request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let body = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        self.post(&body, Some(id))
    }
}

fn read_sse_response(response: ureq::Response, expect_id: Option<u64>) -> Result<Value, RpcError> {
    let reader = BufReader::new(response.into_reader());
    let mut data_lines: Vec<String> = Vec::new();
    let mut messages: Vec<Value> = Vec::new();
    for line in reader.lines() {
        let line = line.map_err(|error| RpcError::Other(format!("读取 MCP SSE 失败：{error}")))?;
        let line = line.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix("data:") {
            data_lines.push(rest.trim_start().to_owned());
            continue;
        }
        if line.is_empty() && !data_lines.is_empty() {
            let payload = data_lines.join("\n");
            data_lines.clear();
            if let Ok(value) = serde_json::from_str::<Value>(&payload) {
                messages.push(value);
            }
        }
    }
    if !data_lines.is_empty()
        && let Ok(value) = serde_json::from_str::<Value>(&data_lines.join("\n"))
    {
        messages.push(value);
    }
    if messages.is_empty() {
        return Ok(Value::Null);
    }
    if let Some(id) = expect_id
        && let Some(message) = messages
            .iter()
            .find(|message| message.get("id").and_then(Value::as_u64) == Some(id))
    {
        return rpc_result(message);
    }
    if let Some(message) = messages
        .iter()
        .find(|message| message.get("id").is_some() || message.get("error").is_some())
    {
        return rpc_result(message);
    }
    Ok(messages.pop().unwrap_or(Value::Null))
}

fn rpc_result(message: &Value) -> Result<Value, RpcError> {
    if let Some(error) = message.get("error").filter(|error| !error.is_null()) {
        let text = error["message"]
            .as_str()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| error.to_string());
        return Err(RpcError::Other(format!("MCP 错误：{text}")));
    }
    Ok(message.get("result").cloned().unwrap_or(Value::Null))
}

fn initialize_client(client: &McpClient) -> Result<(), RpcError> {
    client.request(
        "initialize",
        json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": { "roots": { "listChanged": false } },
            "clientInfo": { "name": CLIENT_NAME, "version": env!("CARGO_PKG_VERSION") }
        }),
    )?;
    client.notify("notifications/initialized", json!({}))
}

fn list_tools(client: &McpClient, server: &str) -> Result<Vec<McpTool>, RpcError> {
    let mut tools = Vec::new();
    let mut cursor: Option<String> = None;
    let mut seen: HashSet<String> = HashSet::new();
    for _ in 0..MAX_TOOL_PAGES {
        let params = match &cursor {
            Some(cursor) => json!({ "cursor": cursor }),
            None => json!({}),
        };
        let result = client.request("tools/list", params)?;
        if let Some(items) = result["tools"].as_array() {
            for item in items {
                let name = item["name"].as_str().unwrap_or_default().trim();
                if name.is_empty() {
                    continue;
                }
                let mut schema = item.get("inputSchema").cloned().unwrap_or(Value::Null);
                if !schema.is_object() {
                    schema = json!({ "type": "object", "properties": {} });
                } else {
                    if !schema["type"].is_string() {
                        schema["type"] = json!("object");
                    }
                    if schema.get("properties").is_none_or(Value::is_null) {
                        schema["properties"] = json!({});
                    }
                }
                tools.push(McpTool {
                    name: name.to_owned(),
                    key: tool_key(server, name),
                    description: item["description"].as_str().unwrap_or_default().to_owned(),
                    input_schema: schema,
                });
            }
        }
        match result["nextCursor"]
            .as_str()
            .filter(|cursor| !cursor.is_empty())
        {
            Some(next) if seen.insert(next.to_owned()) => cursor = Some(next.to_owned()),
            _ => break,
        }
    }
    Ok(tools)
}

fn call_tool(client: &McpClient, tool: &McpTool, arguments: &Value) -> Result<String, RpcError> {
    let result = client.request(
        "tools/call",
        json!({ "name": tool.name, "arguments": arguments }),
    )?;
    let is_error = result["isError"].as_bool().unwrap_or(false);
    let mut texts: Vec<String> = Vec::new();
    if let Some(content) = result["content"].as_array() {
        for item in content {
            match item["type"].as_str() {
                Some("text") => {
                    if let Some(text) = item["text"].as_str() {
                        texts.push(text.to_owned());
                    }
                }
                Some("image") => {
                    let mime = item["mimeType"].as_str().unwrap_or("image");
                    texts.push(format!("[MCP 图片已省略：{mime}]"));
                }
                Some("resource") => {
                    if let Some(text) = item["resource"]["text"].as_str() {
                        texts.push(text.to_owned());
                    } else if let Some(blob) = item["resource"]["blob"].as_str() {
                        let mime = item["resource"]["mimeType"]
                            .as_str()
                            .unwrap_or("application/octet-stream");
                        texts.push(format!("[MCP 资源已省略：{mime}, {} bytes]", blob.len()));
                    }
                }
                _ => {}
            }
        }
    }
    let output = if texts.is_empty() {
        serde_json::to_string_pretty(&result).unwrap_or_default()
    } else {
        texts.join("\n\n")
    };
    if is_error {
        Err(RpcError::Other(if output.trim().is_empty() {
            "MCP 工具返回错误".to_owned()
        } else {
            output
        }))
    } else {
        Ok(output)
    }
}

fn connect_client(
    name: &str,
    spec: &ServerSpec,
    directory: &Path,
) -> Result<(Arc<McpClient>, Vec<McpTool>), RpcError> {
    let client = match &spec.transport {
        Transport::Local { .. } => Arc::new(McpClient::Stdio(StdioClient::new(spec, directory)?)),
        Transport::Remote { url, headers } => {
            Arc::new(McpClient::Http(HttpClient::new(url, headers, spec.timeout)))
        }
    };
    initialize_client(&client)?;
    let tools = list_tools(&client, name).unwrap_or_default();
    Ok((client, tools))
}

/// A dedicated MCP connection owned by an in-process service integration
/// (for example the bundled UI-verification runtime). Tools keep their
/// original MCP names instead of the `<server>_<tool>` agent prefix.
pub(crate) struct ExternalMcp {
    client: Arc<McpClient>,
    tools: Vec<McpTool>,
}

impl ExternalMcp {
    pub(crate) fn call_tool(&self, name: &str, arguments: &Value) -> Result<String, String> {
        let Some(tool) = self
            .tools
            .iter()
            .find(|tool| tool.name.eq_ignore_ascii_case(name))
        else {
            return Err(format!("MCP 工具不可用：{name}"));
        };
        call_tool(&self.client, tool, arguments).map_err(|error| error.message().to_owned())
    }
}

pub(crate) fn connect_external_mcp(
    name: &str,
    command: Vec<String>,
    environment: Vec<(String, String)>,
    cwd: &Path,
    timeout: Duration,
) -> Result<ExternalMcp, String> {
    if command.is_empty() || command[0].trim().is_empty() {
        return Err("MCP 命令不能为空".to_owned());
    }
    let spec = ServerSpec {
        transport: Transport::Local {
            command,
            environment,
            cwd: None,
        },
        timeout,
        enabled: true,
    };
    let (client, tools) =
        connect_client(name, &spec, cwd).map_err(|error| error.message().to_owned())?;
    Ok(ExternalMcp { client, tools })
}

#[derive(Clone, Debug)]
enum Status {
    Disabled,
    Connected,
    Failed(String),
    NeedsAuth(String),
    NeedsClientRegistration(String),
}

impl Status {
    fn to_json(&self) -> Value {
        match self {
            Self::Disabled => json!({ "status": "disabled" }),
            Self::Connected => json!({ "status": "connected" }),
            Self::Failed(error) => json!({ "status": "failed", "error": error }),
            Self::NeedsAuth(error) => {
                if error.trim().is_empty() {
                    json!({ "status": "needs_auth" })
                } else {
                    json!({ "status": "needs_auth", "error": error })
                }
            }
            Self::NeedsClientRegistration(error) => {
                json!({ "status": "needs_client_registration", "error": error })
            }
        }
    }
}

struct Entry {
    raw: Value,
    spec: Option<ServerSpec>,
    status: Status,
    client: Option<Arc<McpClient>>,
    tools: Vec<McpTool>,
    attempted: bool,
}

impl Entry {
    fn new(spec: ServerSpec, raw: Value) -> Self {
        Self {
            raw,
            spec: Some(spec),
            status: Status::Disabled,
            client: None,
            tools: Vec::new(),
            attempted: false,
        }
    }

    fn invalid(raw: Value, error: String) -> Self {
        Self {
            raw,
            spec: None,
            status: Status::Failed(error),
            client: None,
            tools: Vec::new(),
            attempted: true,
        }
    }
}

struct Inner {
    entries: HashMap<String, Entry>,
    persisted: Map<String, Value>,
}

pub struct McpManager {
    data_dir: PathBuf,
    inner: Mutex<Inner>,
}

impl McpManager {
    pub fn new(data_dir: PathBuf) -> Self {
        let persisted = load_persisted(&data_dir);
        Self {
            data_dir,
            inner: Mutex::new(Inner {
                entries: HashMap::new(),
                persisted,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn store_path(&self) -> PathBuf {
        self.data_dir.join("mcp.json")
    }

    fn persist(&self, persisted: &Map<String, Value>) {
        let path = self.store_path();
        if let Some(parent) = path.parent()
            && let Err(error) = fs::create_dir_all(parent)
        {
            eprintln!("deveco-server: failed to create MCP config dir: {error}");
            return;
        }
        let body = Value::Object(persisted.clone());
        if let Err(error) = fs::write(
            &path,
            serde_json::to_string_pretty(&body).unwrap_or_default(),
        ) {
            eprintln!("deveco-server: failed to persist MCP config: {error}");
        }
    }

    fn sync(&self, config: &ServerConfig, directory: &Path, inner: &mut Inner) {
        let merged = providers::load_config(config, directory);
        let mut configured: Map<String, Value> = Map::new();
        for (name, raw) in &inner.persisted {
            configured.insert(name.clone(), raw.clone());
        }
        if let Some(map) = merged["mcp"].as_object() {
            for (name, raw) in map {
                configured.insert(name.clone(), raw.clone());
            }
        }
        let names: HashSet<&String> = configured.keys().collect();
        let stale: Vec<String> = inner
            .entries
            .keys()
            .filter(|name| !names.contains(name))
            .cloned()
            .collect();
        for name in stale {
            inner.entries.remove(&name);
        }
        for (name, raw) in configured {
            let unchanged = inner
                .entries
                .get(&name)
                .is_some_and(|entry| entry.raw == raw);
            if unchanged {
                continue;
            }
            match ServerSpec::parse(&raw) {
                Ok(spec) => {
                    inner.entries.insert(name, Entry::new(spec, raw));
                }
                Err(error) => {
                    inner.entries.insert(name, Entry::invalid(raw, error));
                }
            }
        }
    }

    fn status_map(&self, inner: &Inner) -> Value {
        let mut map = Map::new();
        let mut names: Vec<&String> = inner.entries.keys().collect();
        names.sort();
        for name in names {
            map.insert(name.clone(), inner.entries[name].status.to_json());
        }
        Value::Object(map)
    }

    fn connect_entry(&self, inner: &mut Inner, name: &str, directory: &Path) {
        let Some(entry) = inner.entries.get_mut(name) else {
            return;
        };
        entry.attempted = true;
        entry.client = None;
        entry.tools.clear();
        let Some(spec) = entry.spec.clone() else {
            return;
        };
        match connect_client(name, &spec, directory) {
            Ok((client, tools)) => {
                entry.client = Some(client);
                entry.tools = tools;
                entry.status = Status::Connected;
            }
            Err(RpcError::Unauthorized(message)) => {
                let lowered = message.to_ascii_lowercase();
                entry.status = if lowered.contains("registration") || lowered.contains("client_id")
                {
                    Status::NeedsClientRegistration(message)
                } else {
                    Status::NeedsAuth(message)
                };
            }
            Err(RpcError::Other(message)) => {
                entry.status = Status::Failed(message);
            }
        }
    }

    fn bootstrap(&self, inner: &mut Inner, directory: &Path) {
        let pending: Vec<String> = inner
            .entries
            .iter()
            .filter(|(_, entry)| {
                !entry.attempted && entry.spec.as_ref().is_some_and(|spec| spec.enabled)
            })
            .map(|(name, _)| name.clone())
            .collect();
        for name in pending {
            self.connect_entry(inner, &name, directory);
        }
        for entry in inner.entries.values_mut() {
            if !entry.attempted {
                entry.attempted = true;
                if entry.status.is_disabled() {
                    continue;
                }
                entry.status = Status::Disabled;
            }
        }
    }

    pub fn list(&self, config: &ServerConfig, directory: &Path) -> Value {
        let mut inner = self.lock();
        self.sync(config, directory, &mut inner);
        self.bootstrap(&mut inner, directory);
        self.status_map(&inner)
    }

    pub fn add(
        &self,
        config: &ServerConfig,
        directory: &Path,
        name: &str,
        raw: Value,
    ) -> Result<Value, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("缺少 name".to_owned());
        }
        let spec = ServerSpec::parse(&raw)?;
        let mut inner = self.lock();
        self.sync(config, directory, &mut inner);
        inner.persisted.insert(name.to_owned(), raw.clone());
        self.persist(&inner.persisted);
        inner.entries.insert(name.to_owned(), Entry::new(spec, raw));
        self.connect_entry(&mut inner, name, directory);
        Ok(self.status_map(&inner))
    }

    pub fn connect(
        &self,
        config: &ServerConfig,
        directory: &Path,
        name: &str,
    ) -> Result<Value, String> {
        let mut inner = self.lock();
        self.sync(config, directory, &mut inner);
        if !inner.entries.contains_key(name) {
            return Err(format!("MCP 服务不存在：{name}"));
        }
        self.connect_entry(&mut inner, name, directory);
        Ok(self.status_map(&inner))
    }

    pub fn disconnect(
        &self,
        config: &ServerConfig,
        directory: &Path,
        name: &str,
    ) -> Result<Value, String> {
        let mut inner = self.lock();
        self.sync(config, directory, &mut inner);
        let Some(entry) = inner.entries.get_mut(name) else {
            return Err(format!("MCP 服务不存在：{name}"));
        };
        entry.client = None;
        entry.tools.clear();
        entry.attempted = true;
        entry.status = Status::Disabled;
        Ok(self.status_map(&inner))
    }

    pub fn authenticate(
        &self,
        config: &ServerConfig,
        directory: &Path,
        name: &str,
    ) -> Result<Value, String> {
        self.connect(config, directory, name)
    }

    pub fn tool_definitions(&self, config: &ServerConfig, directory: &Path) -> Vec<Value> {
        let mut inner = self.lock();
        self.sync(config, directory, &mut inner);
        self.bootstrap(&mut inner, directory);
        let mut definitions = Vec::new();
        for entry in inner.entries.values() {
            if !matches!(entry.status, Status::Connected) {
                continue;
            }
            for tool in &entry.tools {
                definitions.push(json!({
                    "type": "function",
                    "function": {
                        "name": tool.key,
                        "description": tool.description,
                        "parameters": tool.input_schema,
                    }
                }));
            }
        }
        definitions
    }

    pub fn has_tool(&self, config: &ServerConfig, directory: &Path, name: &str) -> bool {
        let mut inner = self.lock();
        self.sync(config, directory, &mut inner);
        inner.entries.values().any(|entry| {
            matches!(entry.status, Status::Connected)
                && entry.tools.iter().any(|tool| tool.key == name)
        })
    }

    pub fn call_tool(
        &self,
        config: &ServerConfig,
        directory: &Path,
        name: &str,
        arguments: &Value,
    ) -> Result<String, String> {
        let (client, tool) = {
            let mut inner = self.lock();
            self.sync(config, directory, &mut inner);
            let mut found = None;
            for entry in inner.entries.values() {
                if !matches!(entry.status, Status::Connected) {
                    continue;
                }
                if let Some(tool) = entry.tools.iter().find(|tool| tool.key == name)
                    && let Some(client) = entry.client.clone()
                {
                    found = Some((client, tool.clone()));
                    break;
                }
            }
            found.ok_or_else(|| format!("MCP 工具不可用：{name}"))?
        };
        call_tool(client.as_ref(), &tool, arguments).map_err(|error| error.message().to_owned())
    }
}

impl Status {
    fn is_disabled(&self) -> bool {
        matches!(self, Self::Disabled)
    }
}

fn load_persisted(data_dir: &Path) -> Map<String, Value> {
    let path = data_dir.join("mcp.json");
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn parses_local_and_remote_configs() {
        let local = ServerSpec::parse(&json!({
            "type": "local",
            "command": ["npx", "-y", "@modelcontextprotocol/server-filesystem", "/tmp"],
            "environment": { "TOKEN": "abc" }
        }))
        .unwrap();
        assert!(local.enabled);
        match local.transport {
            Transport::Local {
                command,
                environment,
                ..
            } => {
                assert_eq!(command[0], "npx");
                assert_eq!(environment, vec![("TOKEN".to_owned(), "abc".to_owned())]);
            }
            _ => panic!("expected local transport"),
        }

        let remote = ServerSpec::parse(&json!({
            "type": "remote",
            "url": "https://example.com/mcp",
            "headers": { "Authorization": "Bearer token" }
        }))
        .unwrap();
        match remote.transport {
            Transport::Remote { url, headers } => {
                assert_eq!(url, "https://example.com/mcp");
                assert_eq!(headers.len(), 1);
            }
            _ => panic!("expected remote transport"),
        }

        assert!(ServerSpec::parse(&json!({ "type": "local", "command": [] })).is_err());
        assert!(
            ServerSpec::parse(&json!({ "type": "remote", "url": "ftp://example.com" })).is_err()
        );
        assert!(ServerSpec::parse(&json!({ "foo": 1 })).is_err());
    }

    #[test]
    fn tool_key_prefixes_server_and_sanitizes() {
        assert_eq!(tool_key("docs", "search"), "docs_search");
        assert_eq!(tool_key("my server", "read.file"), "my_server_read_file");
        assert_eq!(
            tool_key("homegraph", "homegraph_project"),
            "homegraph_project"
        );
    }

    fn http_response(body: &Value) -> Vec<u8> {
        let body = body.to_string();
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
        .into_bytes()
    }

    fn read_http_body(stream: &mut TcpStream) -> Option<Value> {
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 512];
        let header_end = loop {
            let read = stream.read(&mut chunk).ok()?;
            if read == 0 {
                return None;
            }
            buffer.extend_from_slice(&chunk[..read]);
            if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                break position + 4;
            }
        };
        let headers = String::from_utf8_lossy(&buffer[..header_end]).to_ascii_lowercase();
        let content_length = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(0);
        while buffer.len() < header_end + content_length {
            let read = stream.read(&mut chunk).ok()?;
            if read == 0 {
                break;
            }
            buffer.extend_from_slice(&chunk[..read]);
        }
        serde_json::from_slice(&buffer[header_end..header_end + content_length]).ok()
    }

    #[test]
    fn http_client_initializes_lists_and_calls_tools() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            for stream in listener.incoming().take(4) {
                let Ok(mut stream) = stream else {
                    continue;
                };
                let Some(body) = read_http_body(&mut stream) else {
                    continue;
                };
                let id = body.get("id").cloned();
                let method = body["method"].as_str().unwrap_or_default().to_owned();
                let reply = match method.as_str() {
                    "initialize" => Some(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": PROTOCOL_VERSION,
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "mock", "version": "0.1" }
                        }
                    })),
                    "tools/list" => Some(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "tools": [{
                                "name": "echo",
                                "description": "Echo text",
                                "inputSchema": {
                                    "type": "object",
                                    "properties": { "text": { "type": "string" } }
                                }
                            }]
                        }
                    })),
                    "tools/call" => Some(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{
                                "type": "text",
                                "text": body["params"]["arguments"]["text"].as_str().unwrap_or_default()
                            }]
                        }
                    })),
                    _ => None,
                };
                let bytes = match reply {
                    Some(reply) => http_response(&reply),
                    None => {
                        b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_vec()
                    }
                };
                let _ = stream.write_all(&bytes);
            }
        });

        let client = McpClient::Http(HttpClient::new(
            &format!("http://{address}/mcp"),
            &[],
            Duration::from_secs(5),
        ));
        initialize_client(&client).unwrap();
        let tools = list_tools(&client, "mock").unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].key, "mock_echo");
        let output = call_tool(&client, &tools[0], &json!({ "text": "hello" })).unwrap();
        assert_eq!(output, "hello");
        server.join().unwrap();
    }

    fn temp_data_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        let dir =
            std::env::temp_dir().join(format!("deveco-mcp-{label}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn manager_persists_configuration_and_reports_connect_failure() {
        let data_dir = temp_data_dir("manager");
        let config = ServerConfig {
            hostname: "127.0.0.1".to_owned(),
            port: 0,
            print_logs: false,
            username: "test".to_owned(),
            password: None,
            data_dir: data_dir.clone(),
            default_directory: data_dir.clone(),
            models_path: None,
            resources_dir: None,
            config_content: None,
        };
        let manager = McpManager::new(data_dir.clone());
        let status = manager
            .add(
                &config,
                &data_dir,
                "broken",
                json!({
                    "type": "local",
                    "command": ["/definitely/not/a/real/deveco-mcp-binary"],
                    "timeout": 1000
                }),
            )
            .unwrap();
        assert_eq!(status["broken"]["status"], "failed");
        assert!(status["broken"]["error"].as_str().is_some());

        let persisted = fs::read_to_string(data_dir.join("mcp.json")).unwrap();
        assert!(persisted.contains("broken"));

        let reloaded = McpManager::new(data_dir.clone());
        let listed = reloaded.list(&config, &data_dir);
        assert_eq!(listed["broken"]["status"], "failed");
        let _ = fs::remove_dir_all(&data_dir);
    }
}
