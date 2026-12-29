//! DevEco Code account login and cloud model catalog.
//!
//! The desktop app signs in with a HUAWEI ID through the same local callback
//! flow used by the upstream CLI. Tokens are stored in `auth.json`; the model
//! catalog is fetched from the DevEco gateway and cached on disk.

use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{Map, Value, json};

use crate::config::ServerConfig;
use crate::ids::now_ms;
use crate::providers::{self, Dialect, ResolvedModel};
use crate::state::AppState;

pub const PROVIDER_ID: &str = "deveco";
const DEFAULT_STUDIO_URL: &str = "https://cn.devecostudio.huawei.com";
const DEFAULT_API_URL: &str = "https://cn.devecostudio.huawei.com/sse/codeGenie/maas/v2";
const DEFAULT_PORTS: [u16; 5] = [10101, 34567, 34568, 34569, 34570];
const LOGIN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const ACCESS_TOKEN_TTL_MS: u64 = 30 * 60 * 1000;
const JWT_CHECK_PATH: &str = "authrouter/auth/api/jwToken/check";

#[derive(Clone, Debug)]
pub struct LoginConfig {
    pub studio_url: String,
    pub ports: Vec<u16>,
    pub timeout: Duration,
}

impl LoginConfig {
    pub fn from_env() -> Self {
        let studio_url = std::env::var("DEVECO_CODE_STUDIO_URL")
            .ok()
            .map(|value| value.trim().trim_end_matches('/').to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| DEFAULT_STUDIO_URL.to_owned());
        Self {
            studio_url,
            ports: DEFAULT_PORTS.to_vec(),
            timeout: LOGIN_TIMEOUT,
        }
    }
}

pub struct PendingLogin {
    state: String,
    port: u16,
    cancel: Arc<AtomicBool>,
    receiver: Mutex<Option<Receiver<Result<Value, String>>>>,
    timeout: Duration,
}

impl PendingLogin {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub fn state(&self) -> &str {
        &self.state
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub(crate) fn wait(&self) -> Result<Value, String> {
        let receiver = self
            .receiver
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
            .ok_or_else(|| "该登录请求已经被处理".to_owned())?;
        match receiver.recv_timeout(self.timeout) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => Err("登录超时，请重新发起登录".to_owned()),
            Err(RecvTimeoutError::Disconnected) => Err("登录流程已中断".to_owned()),
        }
    }
}

/// Start the browser login flow. The returned response matches the provider
/// OAuth authorization payload consumed by the desktop app.
pub fn begin_login(config: &LoginConfig) -> Result<(Value, Arc<PendingLogin>), String> {
    let listener = bind_callback_listener(config)?;
    let port = listener
        .local_addr()
        .map_err(|error| format!("无法读取登录回调端口：{error}"))?
        .port();
    let state = random_state();
    let cancel = Arc::new(AtomicBool::new(false));
    let (sender, receiver) = mpsc::channel();
    let login_url = format!(
        "{}/console/DevEcoIDE/apply?port={port}&appid=1008&code={state}",
        config.studio_url.trim_end_matches('/')
    );
    let worker_config = config.clone();
    let worker_state = state.clone();
    let worker_cancel = Arc::clone(&cancel);
    thread::Builder::new()
        .name("deveco-oauth".to_owned())
        .spawn(move || {
            let result = run_login(listener, &worker_state, &worker_config, &worker_cancel);
            let _ = sender.send(result);
        })
        .map_err(|error| format!("无法启动登录线程：{error}"))?;
    let pending = Arc::new(PendingLogin {
        state,
        port,
        cancel,
        receiver: Mutex::new(Some(receiver)),
        timeout: config.timeout,
    });
    Ok((
        json!({
            "url": login_url,
            "method": "auto",
            "instructions": "请在新打开的浏览器页面中登录 HUAWEI ID，完成后会自动返回 IDE。",
        }),
        pending,
    ))
}

pub fn provider_auth_methods() -> Value {
    json!([{
        "type": "oauth",
        "label": "Sign in with HUAWEI ID",
    }])
}

pub fn augment_providers_response(state: &AppState, response: &mut Value) {
    let provider = cached_or_fetched_provider(state).unwrap_or_else(empty_official_provider);
    let first_model = provider["models"]
        .as_object()
        .and_then(|models| models.values().next())
        .and_then(|model| model["id"].as_str())
        .map(ToOwned::to_owned);
    if let Some(providers) = response["providers"].as_array_mut() {
        if let Some(existing) = providers
            .iter_mut()
            .find(|candidate| candidate["id"].as_str() == Some(PROVIDER_ID))
        {
            *existing = provider;
        } else {
            providers.insert(0, provider);
        }
    }
    if let Some(first_model) = first_model
        && let Some(defaults) = response["default"].as_object_mut()
    {
        defaults.insert(PROVIDER_ID.to_owned(), json!(first_model));
    }
}

fn empty_official_provider() -> Value {
    json!({
        "id": PROVIDER_ID,
        "name": "DevEco Code",
        "source": "oauth",
        "env": [],
        "options": {},
        "models": {},
    })
}

pub fn resolve_model(
    state: &AppState,
    session_id: &str,
    model_id: &str,
) -> Result<ResolvedModel, String> {
    let access = ensure_valid_access(state)?;
    let context_limit = cached_or_fetched_provider(state)
        .and_then(|provider| {
            provider["models"]
                .get(model_id)
                .and_then(|model| model["limit"]["context"].as_u64())
        })
        .unwrap_or(0);
    Ok(ResolvedModel {
        provider_id: PROVIDER_ID.to_owned(),
        model_id: model_id.to_owned(),
        base_url: api_url(),
        api_key: Some(access),
        dialect: Dialect::OpenAiCompatible,
        headers: session_headers(session_id),
        context_limit,
    })
}

fn session_headers(session_id: &str) -> Vec<(String, String)> {
    vec![
        ("lang".to_owned(), "zh-CN".to_owned()),
        ("Chat-Id".to_owned(), session_chat_id(session_id)),
        ("Session-Id".to_owned(), session_id.to_owned()),
    ]
}

fn session_chat_id(session_id: &str) -> String {
    let mut first = 0xcbf2_9ce4_8422_2325_u64;
    let mut second = 0x8422_2325_cbf2_9ce4_u64;
    for byte in session_id.bytes() {
        first = (first ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
        second = (second ^ u64::from(byte.rotate_left(3))).wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{first:016x}{second:016x}")
}

pub fn clear_model_cache(state: &AppState) {
    state.set_deveco_provider_cache(None);
    let path = model_cache_path(state.config());
    let _ = fs::remove_file(path);
}

pub(crate) fn api_url() -> String {
    std::env::var("DEVECO_CODE_API_URL")
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_API_URL.to_owned())
}

fn model_cache_path(config: &ServerConfig) -> PathBuf {
    config.data_dir.join("cache").join("deveco-models.json")
}

fn cached_or_fetched_provider(state: &AppState) -> Option<Value> {
    if let Some(provider) = state.deveco_provider_cache() {
        return Some(provider);
    }
    let cache_path = model_cache_path(state.config());
    if let Ok(text) = fs::read_to_string(&cache_path)
        && let Ok(raw) = serde_json::from_str::<Value>(&text)
        && let Some(provider) = project_provider(&raw)
    {
        state.set_deveco_provider_cache(Some(provider.clone()));
        return Some(provider);
    }
    let entry = state.auth().get(PROVIDER_ID).cloned()?;
    if entry["type"].as_str() != Some("oauth") {
        return None;
    }
    let access = if access_is_fresh(&entry) {
        entry["access"].as_str()?.to_owned()
    } else {
        refresh_access(state, &entry).ok()?
    };
    let config = LoginConfig::from_env();
    let raw = fetch_model_config(&config.studio_url, &access).ok()?;
    if let Some(parent) = cache_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(body) = serde_json::to_vec_pretty(&raw) {
        let _ = fs::write(&cache_path, body);
    }
    let provider = project_provider(&raw)?;
    state.set_deveco_provider_cache(Some(provider.clone()));
    Some(provider)
}

fn access_is_fresh(entry: &Value) -> bool {
    entry["access"]
        .as_str()
        .is_some_and(|access| !access.trim().is_empty())
        && entry["expires"]
            .as_u64()
            .is_some_and(|expires| expires > now_ms().saturating_add(5_000))
}

pub(crate) fn ensure_valid_access(state: &AppState) -> Result<String, String> {
    let entry = state
        .auth()
        .get(PROVIDER_ID)
        .cloned()
        .ok_or_else(|| "请先登录 DevEco Code".to_owned())?;
    if entry["type"].as_str() != Some("oauth") {
        return Err("DevEco Code 需要使用 HUAWEI ID 登录".to_owned());
    }
    if access_is_fresh(&entry) {
        return entry["access"]
            .as_str()
            .map(ToOwned::to_owned)
            .ok_or_else(|| "登录凭证缺少访问令牌".to_owned());
    }
    refresh_access(state, &entry)
}

fn refresh_access(state: &AppState, entry: &Value) -> Result<String, String> {
    let jwt = entry["jwt"]
        .as_str()
        .filter(|jwt| !jwt.trim().is_empty())
        .ok_or_else(|| "登录已过期，请重新登录 DevEco Code".to_owned())?;
    if jwt_expired(jwt) {
        return Err("登录已过期，请重新登录 DevEco Code".to_owned());
    }
    let config = LoginConfig::from_env();
    let token = check_jwt(&config.studio_url, jwt, true)?;
    let mut updated = entry.clone();
    updated["type"] = json!("oauth");
    updated["access"] = json!(token.access);
    updated["refresh"] = json!(token.refresh);
    updated["expires"] = json!(now_ms().saturating_add(ACCESS_TOKEN_TTL_MS));
    updated["isRealName"] = json!(token.is_real_name);
    {
        let mut auth = state.auth();
        auth.set(PROVIDER_ID, updated.clone());
        auth.save()
            .map_err(|error| format!("保存刷新后的登录凭证失败：{error}"))?;
    }
    Ok(token.access)
}

fn jwt_expired(jwt: &str) -> bool {
    parse_jwt(jwt)
        .ok()
        .and_then(|payload| payload["exp"].as_u64())
        .is_some_and(|expires| now_ms() / 1000 >= expires)
}

fn bind_callback_listener(config: &LoginConfig) -> Result<TcpListener, String> {
    for port in &config.ports {
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", *port)) {
            listener
                .set_nonblocking(true)
                .map_err(|error| format!("无法配置登录回调端口：{error}"))?;
            return Ok(listener);
        }
    }
    Err("登录回调端口均被占用，请关闭其他 DevEco Code 登录实例后重试".to_owned())
}

fn run_login(
    listener: TcpListener,
    expected_state: &str,
    config: &LoginConfig,
    cancel: &AtomicBool,
) -> Result<Value, String> {
    let deadline = Instant::now() + config.timeout;
    let mut callback: Option<String> = None;
    while Instant::now() < deadline {
        if cancel.load(Ordering::SeqCst) {
            return Err("登录已取消".to_owned());
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let Some(request) = read_http_request(&mut stream) else {
                    let _ = write_redirect(&mut stream, &failed_redirect(config));
                    continue;
                };
                let Some(parsed) = parse_callback(&request) else {
                    let _ = write_response(&mut stream, 404, "Not Found", "");
                    continue;
                };
                if parsed.code.as_deref() != Some(expected_state) {
                    let _ = write_response(&mut stream, 400, "Bad Request", "invalid state");
                    continue;
                }
                if matches!(parsed.quit.as_deref(), Some("true" | "access_denied")) {
                    let _ = write_redirect(&mut stream, &failed_redirect(config));
                    return Err("登录已取消".to_owned());
                }
                let temp_token = parsed
                    .temp_token
                    .filter(|token| !token.trim().is_empty())
                    .ok_or_else(|| "登录回调缺少临时令牌".to_owned())?;
                if parsed.site_id.as_deref() != Some("1") {
                    let _ = write_redirect(&mut stream, &failed_redirect(config));
                    return Err("DevEco Code 当前仅支持中国大陆地区账号".to_owned());
                }
                let _ = write_redirect(&mut stream, &success_redirect(config));
                callback = Some(temp_token);
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(format!("登录回调服务异常：{error}")),
        }
    }
    let Some(temp_token) = callback else {
        return Err("登录超时，请重新发起登录".to_owned());
    };
    exchange_temp_token(config, &temp_token)
}

#[derive(Default)]
struct CallbackParams {
    code: Option<String>,
    temp_token: Option<String>,
    site_id: Option<String>,
    quit: Option<String>,
}

fn parse_callback(request: &HttpRequest) -> Option<CallbackParams> {
    let (path, query) = request.path.split_once('?').unwrap_or((&request.path, ""));
    if path != "/callback" {
        return None;
    }
    let form = if !request.body.trim().is_empty() {
        request.body.as_str()
    } else {
        query
    };
    let params = parse_form(form);
    Some(CallbackParams {
        code: params.get("code").cloned(),
        temp_token: params.get("tempToken").cloned(),
        site_id: params.get("siteId").cloned(),
        quit: params.get("quit").cloned(),
    })
}

struct HttpRequest {
    path: String,
    body: String,
}

fn read_http_request(stream: &mut TcpStream) -> Option<HttpRequest> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let mut data = Vec::new();
    let mut buffer = [0_u8; 4096];
    let header_end;
    loop {
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            return None;
        }
        data.extend_from_slice(&buffer[..read]);
        if data.len() > 64 * 1024 {
            return None;
        }
        if let Some(position) = find_header_end(&data) {
            header_end = position;
            break;
        }
    }
    let header_text = String::from_utf8_lossy(&data[..header_end]);
    let mut lines = header_text.split("\r\n");
    let first = lines.next()?;
    let path = first.split_whitespace().nth(1)?.to_owned();
    let content_length = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        .unwrap_or(0)
        .min(64 * 1024);
    let body_start = header_end + 4;
    while data.len() < body_start + content_length {
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        data.extend_from_slice(&buffer[..read]);
        if data.len() > 128 * 1024 {
            break;
        }
    }
    let body = data
        .get(body_start..data.len().min(body_start + content_length))
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
        .unwrap_or_default();
    Some(HttpRequest { path, body })
}

fn find_header_end(data: &[u8]) -> Option<usize> {
    data.windows(4).position(|window| window == b"\r\n\r\n")
}

fn parse_form(input: &str) -> std::collections::HashMap<String, String> {
    input
        .split('&')
        .filter(|pair| !pair.is_empty())
        .filter_map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            Some((percent_decode(key)?, percent_decode(value)?))
        })
        .collect()
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                output.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let high = hex_digit(bytes[index + 1])?;
                let low = hex_digit(bytes[index + 2])?;
                output.push((high << 4) | low);
                index += 3;
            }
            byte => {
                output.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(output).ok()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn success_redirect(config: &LoginConfig) -> String {
    format!(
        "{}/console/DevEcoCode/loginSuccess",
        config.studio_url.trim_end_matches('/')
    )
}

fn failed_redirect(config: &LoginConfig) -> String {
    format!(
        "{}/console/DevEcoCode/loginFailed",
        config.studio_url.trim_end_matches('/')
    )
}

fn write_redirect(stream: &mut TcpStream, location: &str) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )?;
    stream.flush()
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    body: &str,
) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    stream.flush()
}

fn exchange_temp_token(config: &LoginConfig, temp_token: &str) -> Result<Value, String> {
    let temp_token = temp_token.split('&').next().unwrap_or(temp_token);
    let url = format!(
        "{}/authrouter/auth/api/temptoken/check?tempToken={}&site=CN&version=1.0.0&appid=1008",
        config.studio_url.trim_end_matches('/'),
        encode_component(temp_token)
    );
    let agent = ureq::agent();
    let response = agent
        .get(&url)
        .set("User-Agent", BROWSER_USER_AGENT)
        .set("accept-language", "zh-CN")
        .call()
        .map_err(|error| format!("获取 DevEco Code 登录令牌失败：{error}"))?;
    let jwt = response
        .into_string()
        .map_err(|error| format!("读取 DevEco Code 登录令牌失败：{error}"))?
        .trim()
        .to_owned();
    if jwt.split('.').count() != 3 {
        return Err("DevEco Code 登录服务返回了无效令牌".to_owned());
    }
    let payload = parse_jwt(&jwt)?;
    let token = check_jwt(&config.studio_url, &jwt, false)?;
    if !token.country_code.eq_ignore_ascii_case("CN") {
        return Err("DevEco Code 当前仅支持中国大陆地区账号".to_owned());
    }
    Ok(json!({
        "type": "oauth",
        "access": token.access,
        "refresh": token.refresh,
        "expires": now_ms().saturating_add(ACCESS_TOKEN_TTL_MS),
        "isRealName": token.is_real_name,
        "jwt": jwt,
        "userId": payload["userId"].as_str().unwrap_or_default(),
        "userName": payload["userName"].as_str().unwrap_or_default(),
    }))
}

struct CheckedToken {
    access: String,
    refresh: String,
    is_real_name: bool,
    country_code: String,
}

fn check_jwt(studio_url: &str, jwt: &str, refresh: bool) -> Result<CheckedToken, String> {
    let url = format!("{}/{JWT_CHECK_PATH}", studio_url.trim_end_matches('/'));
    let agent = ureq::agent();
    let response = agent
        .get(&url)
        .set("User-Agent", BROWSER_USER_AGENT)
        .set("accept-language", "zh-CN")
        .set("refresh", if refresh { "true" } else { "false" })
        .set("jwtToken", jwt)
        .call()
        .map_err(|error| format!("校验 DevEco Code 登录状态失败：{error}"))?;
    let text = response
        .into_string()
        .map_err(|error| format!("读取 DevEco Code 登录状态失败：{error}"))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|error| format!("DevEco Code 登录状态不是有效 JSON：{error}"))?;
    if value["status"].as_bool() != Some(true) {
        return Err("DevEco Code 登录状态已失效，请重新登录".to_owned());
    }
    let info = &value["userInfo"];
    let access = info["accessToken"]
        .as_str()
        .filter(|token| !token.trim().is_empty())
        .ok_or_else(|| "DevEco Code 登录响应缺少访问令牌".to_owned())?
        .to_owned();
    let refresh_token = info["refreshToken"].as_str().unwrap_or_default().to_owned();
    let country_code = info["nationalCode"].as_str().unwrap_or_default().to_owned();
    let is_real_name = info["realName"]
        .as_bool()
        .or_else(|| info["realName"].as_str().map(|value| value == "true"))
        .unwrap_or(false);
    Ok(CheckedToken {
        access,
        refresh: refresh_token,
        is_real_name,
        country_code,
    })
}

fn parse_jwt(jwt: &str) -> Result<Value, String> {
    let mut parts = jwt.split('.');
    let _header = parts.next();
    let payload = parts
        .next()
        .ok_or_else(|| "DevEco Code 登录令牌格式无效".to_owned())?;
    if parts.next().is_none() {
        return Err("DevEco Code 登录令牌格式无效".to_owned());
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .map_err(|error| format!("无法解析 DevEco Code 登录令牌：{error}"))?;
    serde_json::from_slice(&bytes)
        .map_err(|error| format!("DevEco Code 登录令牌不是有效 JSON：{error}"))
}

fn fetch_model_config(studio_url: &str, access: &str) -> Result<Value, String> {
    let url = format!(
        "{}/codeGenie/modelConfig?localVersion=0&pluginVersion=CLI.{}",
        studio_url.trim_end_matches('/'),
        env!("CARGO_PKG_VERSION")
    );
    let agent = ureq::agent();
    let response = match agent
        .get(&url)
        .set("Authorization", &format!("Bearer {access}"))
        .set("Content-Type", "application/json")
        .call()
    {
        Ok(response) => response,
        Err(ureq::Error::Status(status, _)) => {
            return Err(format!("获取 DevEco Code 模型目录失败：HTTP {status}"));
        }
        Err(error) => return Err(format!("获取 DevEco Code 模型目录失败：{error}")),
    };
    let text = response
        .into_string()
        .map_err(|error| format!("读取 DevEco Code 模型目录失败：{error}"))?;
    serde_json::from_str(&text)
        .map_err(|error| format!("DevEco Code 模型目录不是有效 JSON：{error}"))
}

fn project_provider(raw: &Value) -> Option<Value> {
    if raw["code"].as_u64() != Some(200) {
        return None;
    }
    let groups = raw["body"]["inner_models"].as_array()?;
    let excluded: HashSet<String> = groups
        .iter()
        .rev()
        .find_map(|group| group["task_default_model_map"].as_object())
        .and_then(|map| map.get("blacklist"))
        .and_then(Value::as_str)
        .map(|value| {
            value
                .split(',')
                .map(|item| item.trim().to_owned())
                .filter(|item| !item.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let api = json!({
        "id": PROVIDER_ID,
        "url": api_url(),
        "npm": "@ai-sdk/openai-compatible",
    });
    let mut models = Map::new();
    for group in groups {
        let family = group["group_name_cn"]
            .as_str()
            .or_else(|| group["group_name"].as_str());
        let configs = group["model_configs"].as_array().into_iter().flatten();
        for config in configs {
            let Some(model_id) = config["model_id"].as_str().filter(|id| !id.is_empty()) else {
                continue;
            };
            if excluded.contains(model_id) {
                continue;
            }
            let reasoning = config["thinking_mode"].as_str() == Some("on");
            let tool_call = config["tool_call_mode"].as_str() == Some("tool_calls");
            let efforts = parse_efforts(config["reasoning_effort"].as_str());
            let mut source = json!({
                "id": model_id,
                "name": model_id,
                "family": family,
                "reasoning": reasoning,
                "tool_call": tool_call,
                "attachment": false,
                "temperature": false,
                "limit": {
                    "context": config["context_window"].as_u64().unwrap_or(32768),
                    "output": parse_output_limit(&config["output"]),
                },
                "cost": {
                    "input": 0,
                    "output": 0,
                    "cache_read": 0,
                    "cache_write": 0,
                },
                "modalities": {
                    "input": input_modalities(config["input_modalities"].as_array()),
                    "output": ["text"],
                },
                "release_date": "",
            });
            if !efforts.levels.is_empty() {
                source["reasoning_options"] = json!([{
                    "type": "effort",
                    "values": efforts.levels,
                }]);
            }
            let mut projected = providers::project_model(PROVIDER_ID, model_id, &source, &api);
            if let Some(default) = efforts.default {
                projected["options"] = json!({ "reasoningEffort": default });
            }
            models.insert(model_id.to_owned(), projected);
        }
    }
    if models.is_empty() {
        return None;
    }
    Some(json!({
        "id": PROVIDER_ID,
        "name": "DevEco Code",
        "source": "oauth",
        "env": [],
        "options": {},
        "models": models,
    }))
}

fn parse_output_limit(value: &Value) -> u64 {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|text| text.parse::<u64>().ok()))
        .unwrap_or(8192)
}

fn input_modalities(values: Option<&Vec<Value>>) -> Vec<String> {
    let allowed = ["text", "audio", "image", "video", "pdf"];
    let mut found = values
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|value| allowed.contains(value))
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();
    if found.is_empty() {
        found.push("text".to_owned());
    }
    found
}

#[derive(Default)]
struct Efforts {
    levels: Vec<String>,
    default: Option<String>,
}

fn parse_efforts(raw: Option<&str>) -> Efforts {
    let Some(raw) = raw else {
        return Efforts::default();
    };
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return Efforts::default();
    };
    let levels = if let Some(items) = value.as_array() {
        string_items(items)
    } else if let Some(items) = value.get("level").and_then(Value::as_array) {
        string_items(items)
    } else {
        Vec::new()
    };
    let default = value
        .get("default")
        .and_then(Value::as_str)
        .filter(|value| levels.iter().any(|level| level == value))
        .map(ToOwned::to_owned);
    Efforts { levels, default }
}

fn string_items(items: &[Value]) -> Vec<String> {
    items
        .iter()
        .filter_map(Value::as_str)
        .filter(|item| !item.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn random_state() -> String {
    let mut bytes = [0_u8; 16];
    if fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .is_ok()
    {
        return bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    }
    crate::ids::next_id("oauth").replace('_', "")
}

fn encode_component(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            output.push(byte as char);
        } else {
            output.push_str(&format!("%{byte:02X}"));
        }
    }
    output
}

const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    fn sample_models_response() -> Value {
        json!({
            "code": 200,
            "body": {
                "version": 1,
                "inner_models": [{
                    "protocol": "openai",
                    "group_name": "main",
                    "group_name_cn": "主力模型",
                    "model_configs": [{
                        "id": 1,
                        "model_id": "glm-5",
                        "thinking_mode": "on",
                        "tool_call_mode": "tool_calls",
                        "context_window": 202752,
                        "output": "131072",
                        "input_modalities": ["text", "image"],
                        "reasoning_effort": "{\"level\":[\"low\",\"high\"],\"default\":\"high\"}"
                    }, {
                        "id": 2,
                        "model_id": "hidden-model",
                        "thinking_mode": "off",
                        "tool_call_mode": "tool_calls"
                    }],
                    "task_default_model_map": { "blacklist": "hidden-model" }
                }]
            }
        })
    }

    #[test]
    fn projects_cloud_catalog_and_drops_blacklisted_models() {
        let provider = project_provider(&sample_models_response()).unwrap();
        assert_eq!(provider["id"], "deveco");
        assert_eq!(provider["source"], "oauth");
        let models = provider["models"].as_object().unwrap();
        assert!(models.contains_key("glm-5"));
        assert!(!models.contains_key("hidden-model"));
        let model = &models["glm-5"];
        assert_eq!(model["capabilities"]["toolcall"], true);
        assert_eq!(model["capabilities"]["reasoning"], true);
        assert_eq!(model["capabilities"]["input"]["image"], true);
        assert_eq!(model["limit"]["context"], 202752);
        assert_eq!(model["limit"]["output"], 131072);
        assert_eq!(model["options"]["reasoningEffort"], "high");
        assert_eq!(model["variants"]["low"]["reasoningEffort"], "low");
    }

    #[test]
    fn cloud_session_headers_bind_session_and_keep_chat_id_gateway_safe() {
        let headers = session_headers("ses_01a2bbafd0d5000001");
        let chat_id = headers
            .iter()
            .find(|(name, _)| name == "Chat-Id")
            .map(|(_, value)| value.as_str())
            .unwrap();
        assert_eq!(chat_id.len(), 32);
        assert!(
            chat_id
                .chars()
                .all(|character| character.is_ascii_hexdigit())
        );
        assert!(headers.contains(&("Session-Id".to_owned(), "ses_01a2bbafd0d5000001".to_owned())));
        assert_eq!(headers, session_headers("ses_01a2bbafd0d5000001"));
        assert_ne!(headers, session_headers("ses_01a2bbafd0d5000002"));
    }

    #[test]
    fn exposes_official_provider_placeholder_before_sign_in() {
        let mut config = ServerConfig::from_env();
        config.data_dir = std::env::temp_dir().join(format!(
            "deveco-official-provider-tests-{}-{}",
            std::process::id(),
            now_ms()
        ));
        config.password = None;
        let state = AppState::new(config);
        let mut response = json!({
            "providers": [{
                "id": "deepseek",
                "name": "DeepSeek",
                "source": "api",
                "models": {},
            }],
            "default": { "deepseek": "deepseek-chat" },
        });
        augment_providers_response(&state, &mut response);
        let providers = response["providers"].as_array().unwrap();
        assert_eq!(providers.len(), 2);
        assert_eq!(providers[0]["id"], "deveco");
        assert_eq!(providers[0]["name"], "DevEco Code");
        assert_eq!(providers[0]["source"], "oauth");
        assert!(providers[0]["models"].as_object().unwrap().is_empty());
        assert!(response["default"].get("deveco").is_none());
        assert_eq!(response["default"]["deepseek"], "deepseek-chat");
    }

    #[test]
    fn parses_login_callback_query_and_form() {
        let request = HttpRequest {
            path: "/callback?code=abc&tempToken=token&siteId=1".to_owned(),
            body: String::new(),
        };
        let parsed = parse_callback(&request).unwrap();
        assert_eq!(parsed.code.as_deref(), Some("abc"));
        assert_eq!(parsed.temp_token.as_deref(), Some("token"));
        assert_eq!(parsed.site_id.as_deref(), Some("1"));

        let request = HttpRequest {
            path: "/callback".to_owned(),
            body: "code=abc&tempToken=a%2Bb&siteId=1".to_owned(),
        };
        let parsed = parse_callback(&request).unwrap();
        assert_eq!(parsed.temp_token.as_deref(), Some("a+b"));
    }

    #[test]
    fn oauth_callback_exchanges_temp_token() {
        let auth_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let auth_port = auth_listener.local_addr().unwrap().port();
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(br#"{"userId":"u1","userName":"tester","exp":4102444800}"#);
        let jwt = format!("e30.{payload}.sig");
        let jwt_clone = jwt.clone();
        let auth_server = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = auth_listener.accept().unwrap();
                let mut buffer = [0_u8; 8192];
                let read = stream.read(&mut buffer).unwrap();
                let request = String::from_utf8_lossy(&buffer[..read]);
                if request.starts_with("GET /authrouter/auth/api/temptoken/check") {
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        jwt_clone.len(),
                        jwt_clone
                    );
                    stream.write_all(response.as_bytes()).unwrap();
                } else {
                    let body = json!({
                        "status": true,
                        "userInfo": {
                            "accessToken": "access-1",
                            "refreshToken": "refresh-1",
                            "nationalCode": "CN",
                            "realName": true,
                        }
                    })
                    .to_string();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    stream.write_all(response.as_bytes()).unwrap();
                }
            }
        });

        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let callback_port = probe.local_addr().unwrap().port();
        drop(probe);
        let config = LoginConfig {
            studio_url: format!("http://127.0.0.1:{auth_port}"),
            ports: vec![callback_port],
            timeout: Duration::from_secs(5),
        };
        let (response, pending) = begin_login(&config).unwrap();
        assert!(response["url"].as_str().unwrap().contains("code="));
        let address = format!("127.0.0.1:{}", pending.port());
        let state = pending.state.clone();
        let client = thread::spawn(move || {
            let mut stream = TcpStream::connect(address).unwrap();
            write!(
                stream,
                "GET /callback?code={state}&tempToken=temp-token&siteId=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            response
        });
        let value = pending.wait().unwrap();
        let response = client.join().unwrap();
        auth_server.join().unwrap();
        assert!(response.starts_with("HTTP/1.1 302"));
        assert!(response.contains("loginSuccess"));
        assert_eq!(value["type"], "oauth");
        assert_eq!(value["access"], "access-1");
        assert_eq!(value["refresh"], "refresh-1");
        assert_eq!(value["isRealName"], true);
        assert_eq!(value["userId"], "u1");
    }
}
