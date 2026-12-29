use std::collections::VecDeque;
use std::env;
use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::AgentError;
use crate::AgentUpdate;
use crate::client::DevEcoClient;

type Emit = Arc<dyn Fn(AgentUpdate) + Send + Sync>;

#[cfg(unix)]
const SERVICE_WATCHDOG_SCRIPT: &str = r#"
parent=$1
service=$2
while kill -0 "$parent" 2>/dev/null && kill -0 -"$service" 2>/dev/null; do
    sleep 1
done
if ! kill -0 "$parent" 2>/dev/null; then
    kill -TERM -"$service" 2>/dev/null
    sleep 1
    kill -KILL -"$service" 2>/dev/null
fi
"#;

#[derive(Clone, Debug, Serialize)]
pub struct RuntimeInfo {
    pub executable: Option<String>,
    pub version: Option<String>,
    pub http_service: bool,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct ServiceProbe {
    pub endpoint: String,
    pub version: String,
    pub healthy: bool,
    pub session_api: bool,
    pub event_stream: bool,
}

pub struct ServiceConfig {
    pub executable: PathBuf,
    pub working_dir: PathBuf,
}

pub(crate) struct AttachedService {
    pub(crate) port: u16,
    pub(crate) username: String,
    pub(crate) password: String,
}

pub(crate) fn configured_attached_service() -> Result<Option<AttachedService>, AgentError> {
    let Some(url) = env::var_os("DEVECO_RUNE_AGENT_SERVICE_URL").filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    let url = url
        .into_string()
        .map_err(|_| AgentError::Protocol("Agent 服务 URL 不是有效 UTF-8".to_owned()))?;
    parse_attached_service(
        &url,
        env::var("DEVECO_SERVER_USERNAME").ok(),
        env::var("DEVECO_SERVER_PASSWORD").ok(),
    )
    .map(Some)
}

pub(crate) fn parse_attached_service(
    url: &str,
    username: Option<String>,
    password: Option<String>,
) -> Result<AttachedService, AgentError> {
    let port = url
        .trim()
        .strip_prefix("http://127.0.0.1:")
        .and_then(|port| port.strip_suffix('/').or(Some(port)))
        .filter(|port| !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|port| port.parse::<u16>().ok())
        .filter(|port| *port != 0)
        .ok_or_else(|| {
            AgentError::Protocol(
                "DEVECO_RUNE_AGENT_SERVICE_URL 必须形如 http://127.0.0.1:<port>".to_owned(),
            )
        })?;
    let username = username.filter(|value| !value.is_empty()).ok_or_else(|| {
        AgentError::Unavailable("附着 Agent 服务需要 DEVECO_SERVER_USERNAME".to_owned())
    })?;
    let password = password.filter(|value| !value.is_empty()).ok_or_else(|| {
        AgentError::Unavailable("附着 Agent 服务需要 DEVECO_SERVER_PASSWORD".to_owned())
    })?;
    Ok(AttachedService {
        port,
        username,
        password,
    })
}

pub fn discover_runtime() -> RuntimeInfo {
    discover_runtime_for(&env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

pub fn discover_runtime_for(_workspace: &Path) -> RuntimeInfo {
    let Some(executable) = find_executable() else {
        return RuntimeInfo {
            executable: None,
            version: None,
            http_service: false,
            detail: format!(
                "未找到内置 deveco-code 运行时；请执行 scripts/build-deveco-code.sh 生成 integrations/deveco-code/runtime/{}，或重新安装应用",
                runtime_platform_dir()
            ),
        };
    };

    let version = command_output(&executable, ["--version"]);
    let mut serve_help_command = Command::new(&executable);
    serve_help_command.args(["serve", "--help"]);
    hide_console_window(&mut serve_help_command);
    let serve_help = serve_help_command
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| {
            let mut help = String::from_utf8_lossy(&output.stdout).into_owned();
            help.push_str(&String::from_utf8_lossy(&output.stderr));
            help
        })
        .unwrap_or_default();
    let http_service = serve_help.contains("headless deveco server")
        || serve_help.to_ascii_lowercase().contains("service");
    let detail = if http_service {
        format!(
            "内置 {} · HTTP 服务 {}",
            version.as_deref().unwrap_or("版本未知"),
            executable.display()
        )
    } else {
        format!("{} 不支持 serve 子命令", executable.display())
    };

    RuntimeInfo {
        executable: Some(executable.to_string_lossy().into_owned()),
        version,
        http_service,
        detail,
    }
}

pub fn probe_service(working_dir: &Path) -> Result<ServiceProbe, AgentError> {
    let info = discover_runtime();
    let executable = info
        .executable
        .as_deref()
        .map(PathBuf::from)
        .ok_or_else(|| AgentError::Unavailable(info.detail.clone()))?;
    if !info.http_service {
        return Err(AgentError::Unavailable(info.detail));
    }
    let service = ManagedService::start(
        &ServiceConfig {
            executable,
            working_dir: working_dir.to_path_buf(),
        },
        Arc::new(|_| {}),
    )?;
    let mut events = service.client.subscribe()?;
    events.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut event_bytes = [0_u8; 2048];
    let mut event_buffer = Vec::new();
    let event_stream = loop {
        let count = events.read(&mut event_bytes)?;
        if count == 0 {
            break false;
        }
        event_buffer.extend_from_slice(&event_bytes[..count]);
        if String::from_utf8_lossy(&event_buffer).contains("server.connected") {
            break true;
        }
        if event_buffer.len() >= 8192 {
            break false;
        }
    };
    drop(events);
    if !event_stream {
        return Err(AgentError::Protocol(
            "event stream did not emit server.connected".to_owned(),
        ));
    }

    let session_id = service
        .client
        .create_session("DevEco Code Desktop service probe")?;
    service.client.delete_session(&session_id)?;
    Ok(ServiceProbe {
        endpoint: service.base_url(),
        version: info.version.unwrap_or_else(|| "unknown".to_owned()),
        healthy: service.client.health()?,
        session_api: true,
        event_stream,
    })
}

pub(crate) struct ManagedService {
    child: Option<Child>,
    watchdog: Option<Child>,
    pub(crate) client: DevEcoClient,
    port: u16,
    logs: Arc<Mutex<VecDeque<String>>>,
    event_stop: Arc<AtomicBool>,
}

impl ManagedService {
    pub(crate) fn start(config: &ServiceConfig, emit: Emit) -> Result<Self, AgentError> {
        cleanup_stale_services();
        let port = available_port()?;
        let username = format!("deveco_rune_{}", std::process::id());
        let password = random_secret(24);
        let logs = Arc::new(Mutex::new(VecDeque::with_capacity(48)));
        let config_content =
            managed_config_content(env::var("DEVECO_CONFIG_CONTENT").ok().as_deref());

        let mut command = Command::new(&config.executable);
        command
            .args([
                "serve",
                "--hostname",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "--print-logs",
            ])
            .current_dir(&config.working_dir)
            .env("DEVECO_SERVER_USERNAME", &username)
            .env("DEVECO_SERVER_PASSWORD", &password)
            .env("DEVECO_CONFIG_CONTENT", config_content)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        hide_console_window(&mut command);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command.spawn()?;

        let (stdout, stderr) = (
            child.stdout.take().expect("piped stdout"),
            child.stderr.take().expect("piped stderr"),
        );
        read_logs("stdout", stdout, Arc::clone(&logs), Arc::clone(&emit));
        read_logs("stderr", stderr, Arc::clone(&logs), emit);

        let client = DevEcoClient::new(port, &username, &password, config.working_dir.clone());
        let watchdog = spawn_service_watchdog(std::process::id(), child.id());
        let mut service = Self {
            child: Some(child),
            watchdog,
            client,
            port,
            logs,
            event_stop: Arc::new(AtomicBool::new(false)),
        };
        service.wait_ready()?;
        Ok(service)
    }

    pub(crate) fn attach(
        service: AttachedService,
        working_dir: PathBuf,
    ) -> Result<Self, AgentError> {
        let client = DevEcoClient::new(
            service.port,
            &service.username,
            &service.password,
            working_dir,
        );
        if !client.health()? {
            return Err(AgentError::Protocol(
                "附着的 Agent 服务未报告健康状态".to_owned(),
            ));
        }
        Ok(Self {
            child: None,
            watchdog: None,
            client,
            port: service.port,
            logs: Arc::new(Mutex::new(VecDeque::new())),
            event_stop: Arc::new(AtomicBool::new(false)),
        })
    }

    pub(crate) fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub(crate) fn event_stop_token(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.event_stop)
    }

    fn wait_ready(&mut self) -> Result<(), AgentError> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            match self.client.health() {
                Ok(true) => return Ok(()),
                Err(AgentError::HttpStatus { status: 401, .. }) => {
                    if let Some(child) = self.child.as_mut() {
                        terminate_process(child);
                    }
                    return Err(AgentError::Protocol(
                        "deveco service rejected the generated credentials".to_owned(),
                    ));
                }
                _ => {}
            }
            if let Some(status) = self
                .child
                .as_mut()
                .map(Child::try_wait)
                .transpose()?
                .flatten()
            {
                return Err(AgentError::ServiceExited(format!(
                    "启动后立即退出（{status}）{}",
                    self.log_tail()
                )));
            }
            if Instant::now() >= deadline {
                if let Some(child) = self.child.as_mut() {
                    terminate_process(child);
                }
                return Err(AgentError::Unavailable(format!(
                    "等待 deveco service 就绪超过 20 秒{}",
                    self.log_tail()
                )));
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn log_tail(&self) -> String {
        let Ok(logs) = self.logs.lock() else {
            return String::new();
        };
        if logs.is_empty() {
            return String::new();
        }
        let tail = logs
            .iter()
            .rev()
            .take(4)
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" | ");
        format!("：{tail}")
    }
}

impl Drop for ManagedService {
    fn drop(&mut self) {
        self.event_stop.store(true, Ordering::SeqCst);
        if let Some(child) = self.child.as_mut() {
            terminate_process(child);
        }
        if let Some(watchdog) = self.watchdog.as_mut() {
            stop_watchdog(watchdog);
        }
    }
}

fn terminate_process(child: &mut Child) {
    #[cfg(unix)]
    {
        let pgid = child.id() as i32;
        if pgid > 1 {
            unsafe {
                libc::kill(-pgid, libc::SIGTERM);
            }
            let deadline = Instant::now() + Duration::from_millis(500);
            while Instant::now() < deadline {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) => thread::sleep(Duration::from_millis(25)),
                    Err(_) => break,
                }
            }
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(unix)]
fn spawn_service_watchdog(parent_pid: u32, service_pid: u32) -> Option<Child> {
    use std::os::unix::process::CommandExt;

    let mut command = Command::new("/bin/sh");
    command
        .args([
            "-c",
            SERVICE_WATCHDOG_SCRIPT,
            "deveco-service-watchdog",
            &parent_pid.to_string(),
            &service_pid.to_string(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command.process_group(0);
    command.spawn().ok()
}

#[cfg(not(unix))]
fn spawn_service_watchdog(_parent_pid: u32, _service_pid: u32) -> Option<Child> {
    None
}

#[cfg(unix)]
fn stop_watchdog(watchdog: &mut Child) {
    let deadline = Instant::now() + Duration::from_millis(1800);
    while Instant::now() < deadline {
        match watchdog.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => thread::sleep(Duration::from_millis(25)),
            Err(_) => break,
        }
    }
    let _ = watchdog.kill();
    let _ = watchdog.wait();
}

#[cfg(not(unix))]
fn stop_watchdog(watchdog: &mut Child) {
    let _ = watchdog.kill();
    let _ = watchdog.wait();
}

#[cfg(unix)]
fn cleanup_stale_services() {
    let current = std::process::id();
    let Ok(listing) = Command::new("ps").args(["-axo", "pid=,command="]).output() else {
        return;
    };
    if !listing.status.success() {
        return;
    }
    let listing = String::from_utf8_lossy(&listing.stdout);
    let candidates = listing.lines().filter_map(|line| {
        let line = line.trim_start();
        let mut parts = line.splitn(2, char::is_whitespace);
        let pid = parts.next()?.parse::<u32>().ok()?;
        let command = parts.next()?;
        (pid > 1
            && pid != current
            && command.contains("deveco")
            && command.contains("serve")
            && command.contains("--hostname"))
        .then_some(pid)
    });
    for pid in candidates {
        let Ok(environment) = Command::new("ps")
            .args(["eww", "-p", &pid.to_string()])
            .output()
        else {
            continue;
        };
        if !environment.status.success() {
            continue;
        }
        let Some(owner) = managed_service_owner(&String::from_utf8_lossy(&environment.stdout))
        else {
            continue;
        };
        if owner == current || process_alive(owner) {
            continue;
        }
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }
}

#[cfg(not(unix))]
fn cleanup_stale_services() {}

#[cfg(unix)]
fn managed_service_owner(environment: &str) -> Option<u32> {
    let marker = "DEVECO_SERVER_USERNAME=deveco_rune_";
    environment
        .split(|ch: char| ch.is_whitespace() || ch == '\0')
        .find_map(|token| token.strip_prefix(marker))
        .and_then(|value| {
            let digits: String = value.chars().take_while(char::is_ascii_digit).collect();
            digits.parse().ok()
        })
}

#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    pid > 0 && unsafe { libc::kill(pid as i32, 0) } == 0
}

fn read_logs(
    stream_name: &'static str,
    reader: impl Read + Send + 'static,
    logs: Arc<Mutex<VecDeque<String>>>,
    emit: Emit,
) {
    let _ = thread::Builder::new()
        .name(format!("deveco-log-{stream_name}"))
        .spawn(move || {
            for line in BufReader::new(reader).lines().map_while(Result::ok) {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                if let Ok(mut logs) = logs.lock() {
                    if logs.len() == 48 {
                        logs.pop_front();
                    }
                    logs.push_back(format!("{stream_name}: {line}"));
                }
                emit(AgentUpdate::Log(line.to_owned()));
            }
        });
}

fn available_port() -> Result<u16, AgentError> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    Ok(listener.local_addr()?.port())
}

const GOAL_LOOP_COMMAND_DESCRIPTION: &str =
    "多轮推进目标：Goal 循环会持续推进并验证结果，直到调用 update_goal 标记完成";

fn managed_goal_command_config() -> serde_json::Value {
    serde_json::json!({
        "description": GOAL_LOOP_COMMAND_DESCRIPTION,
        "template": "$ARGUMENTS",
        "loop": true,
    })
}

/// 内置服务默认没有声明了 `loop` 的命令，而服务端的 Goal 循环只能由这种命令启动。
/// 这里通过 `DEVECO_CONFIG_CONTENT` 补一个 `command.goal`；用户已有的内容原样保留，
/// 只有能解析为 JSON 对象且尚未定义 `command.goal` 时才合并。
fn managed_config_content(existing: Option<&str>) -> String {
    let existing = existing.map(str::trim).filter(|value| !value.is_empty());
    let Some(existing) = existing else {
        return serde_json::json!({ "command": { "goal": managed_goal_command_config() } })
            .to_string();
    };
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(existing) else {
        return existing.to_owned();
    };
    let Some(root) = value.as_object_mut() else {
        return existing.to_owned();
    };
    match root.get_mut("command") {
        Some(serde_json::Value::Object(commands)) => {
            commands
                .entry("goal")
                .or_insert_with(managed_goal_command_config);
        }
        Some(serde_json::Value::Null) | None => {
            root.insert(
                "command".to_owned(),
                serde_json::json!({ "goal": managed_goal_command_config() }),
            );
        }
        Some(_) => return existing.to_owned(),
    }
    value.to_string()
}

/// Name of the directory that stores the embedded deveco-code runtime inside the
/// application bundle (`Contents/Resources/agent`) or next to a development build.
const EMBEDDED_RUNTIME_DIR: &str = "agent";

fn runtime_platform_dir() -> String {
    runtime_platform_dir_for(env::consts::OS, env::consts::ARCH)
}

fn runtime_platform_dir_for(os: &str, arch: &str) -> String {
    let os = match os {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let arch = match arch {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => other,
    };
    format!("{os}-{arch}")
}

fn runtime_binary_name() -> &'static str {
    if cfg!(windows) {
        "deveco.exe"
    } else {
        "deveco"
    }
}

/// Candidate roots of the embedded deveco-code runtime, most specific first.
fn embedded_runtime_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(executable) = env::current_exe()
        && let Some(directory) = executable.parent()
    {
        roots.push(directory.join(EMBEDDED_RUNTIME_DIR));
        roots.push(directory.join("resources").join(EMBEDDED_RUNTIME_DIR));
        if let Some(parent) = directory.parent() {
            roots.push(parent.join("Resources").join(EMBEDDED_RUNTIME_DIR));
            roots.push(
                parent
                    .join("share")
                    .join("deveco-code-desktop")
                    .join(EMBEDDED_RUNTIME_DIR),
            );
            roots.push(
                parent
                    .join("lib")
                    .join("deveco-code-desktop")
                    .join(EMBEDDED_RUNTIME_DIR),
            );
        }
    }
    if let Some(repository) = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2) {
        roots.push(
            repository
                .join("integrations/deveco-code/runtime")
                .join(runtime_platform_dir()),
        );
    }
    roots
}

fn embedded_runtime_executable() -> Option<PathBuf> {
    let name = runtime_binary_name();
    embedded_runtime_roots()
        .into_iter()
        .map(|root| root.join("bin").join(name))
        .find(|path| is_executable(path))
}

fn find_executable() -> Option<PathBuf> {
    if let Some(explicit) = env::var_os("DEVECO_CODE_BIN").filter(|value| !value.is_empty()) {
        let path = PathBuf::from(explicit);
        if is_executable(&path) {
            return Some(path);
        }
    }
    embedded_runtime_executable()
}

/// Console children spawned from a GUI process open a visible console window
/// on Windows unless `CREATE_NO_WINDOW` is requested (the embedded
/// `deveco serve` service is a console binary).
#[cfg(windows)]
fn hide_console_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x0800_0000);
}

#[cfg(not(windows))]
fn hide_console_window(_command: &mut Command) {}

fn command_output(
    executable: &Path,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> Option<String> {
    let mut command = Command::new(executable);
    command.args(args);
    hide_console_window(&mut command);
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(ToOwned::to_owned)
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    std::fs::metadata(path)
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

pub(crate) fn random_secret(length: usize) -> String {
    let mut bytes = vec![0_u8; length];
    if getrandom::fill(&mut bytes).is_err() {
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos())
            ^ u128::from(std::process::id());
        let mut state = seed;
        for byte in &mut bytes {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            *byte = state as u8;
        }
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(length * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_service_secrets_are_random_and_url_safe() {
        let first = random_secret(24);
        let second = random_secret(24);
        assert_eq!(first.len(), 48);
        assert_ne!(first, second);
        assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }

    #[test]
    fn runtime_platform_dirs_match_bundled_layout_names() {
        assert_eq!(runtime_platform_dir_for("macos", "aarch64"), "darwin-arm64");
        assert_eq!(runtime_platform_dir_for("macos", "x86_64"), "darwin-x64");
        assert_eq!(runtime_platform_dir_for("windows", "x86_64"), "win32-x64");
        assert_eq!(runtime_platform_dir_for("linux", "x86_64"), "linux-x64");
    }

    #[cfg(unix)]
    #[test]
    fn managed_service_owner_reads_the_spawner_pid_from_the_environment() {
        let environment =
            "PATH=/usr/bin DEVECO_SERVER_USERNAME=deveco_rune_53452 DEVECO_SERVER_PASSWORD=secret";
        assert_eq!(managed_service_owner(environment), Some(53452));
        assert_eq!(
            managed_service_owner("DEVECO_SERVER_USERNAME=someone_else"),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn terminate_process_kills_wrapped_grandchildren() {
        let mut command = Command::new("sh");
        command
            .args(["-c", "sleep 60 & echo $!; wait"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command.spawn().expect("spawn wrapper");
        let mut reader = BufReader::new(child.stdout.take().expect("piped stdout"));
        let mut line = String::new();
        reader.read_line(&mut line).expect("read grandchild pid");
        let grandchild = line.trim().parse::<u32>().expect("numeric grandchild pid");
        assert!(process_alive(grandchild));

        terminate_process(&mut child);

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && process_alive(grandchild) {
            thread::sleep(Duration::from_millis(25));
        }
        assert!(!process_alive(grandchild));
    }

    #[cfg(unix)]
    #[test]
    fn watchdog_terminates_orphaned_service_group_when_owner_exits() {
        let mut owner = Command::new("sh")
            .args(["-c", "sleep 60"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn owner");
        let owner_pid = owner.id();

        let mut service_command = Command::new("sh");
        service_command
            .args(["-c", "sleep 60 & echo $!; wait"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        {
            use std::os::unix::process::CommandExt;
            service_command.process_group(0);
        }
        let mut service = service_command.spawn().expect("spawn service");
        let service_pid = service.id();
        let mut reader = BufReader::new(service.stdout.take().expect("piped stdout"));
        let mut line = String::new();
        reader.read_line(&mut line).expect("read grandchild pid");
        let grandchild = line.trim().parse::<u32>().expect("numeric grandchild pid");
        assert!(process_alive(service_pid));
        assert!(process_alive(grandchild));

        let mut watchdog =
            spawn_service_watchdog(owner_pid, service_pid).expect("spawn service watchdog");
        let _ = owner.kill();
        let _ = owner.wait();

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut service_exited = false;
        let mut grandchild_exited = false;
        while Instant::now() < deadline && !(service_exited && grandchild_exited) {
            if !service_exited && matches!(service.try_wait(), Ok(Some(_))) {
                service_exited = true;
            }
            if !grandchild_exited && !process_alive(grandchild) {
                grandchild_exited = true;
            }
            thread::sleep(Duration::from_millis(50));
        }
        if !service_exited {
            let _ = service.kill();
        }
        let _ = service.wait();
        assert!(service_exited);
        assert!(grandchild_exited);

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut exited = false;
        while Instant::now() < deadline {
            if matches!(watchdog.try_wait(), Ok(Some(_))) {
                exited = true;
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        if !exited {
            let _ = watchdog.kill();
        }
        let _ = watchdog.wait();
    }

    #[test]
    fn local_runtime_discovers_installed_deveco_when_available() {
        let info = discover_runtime();
        if let Some(executable) = info.executable {
            assert!(Path::new(&executable).is_file());
            assert!(info.version.is_some());
        }
    }

    #[test]
    fn embedded_runtime_lives_inside_the_project() {
        let executable = embedded_runtime_executable().expect("built-in deveco-code runtime");
        let executable = std::fs::canonicalize(&executable).expect("canonical runtime path");
        let repository = std::fs::canonicalize(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join("integrations/deveco-code/runtime"),
        )
        .expect("project runtime directory");
        assert!(
            executable.starts_with(&repository),
            "expected embedded runtime under {}, got {}",
            repository.display(),
            executable.display()
        );
        assert_eq!(
            executable.file_name().and_then(OsStr::to_str),
            Some(runtime_binary_name())
        );
    }

    #[test]
    fn attached_service_requires_loopback_url_and_credentials() {
        let attached = parse_attached_service(
            "http://127.0.0.1:43123/",
            Some("rune".to_owned()),
            Some("secret".to_owned()),
        )
        .unwrap();
        assert_eq!(attached.port, 43123);
        assert_eq!(attached.username, "rune");

        assert!(
            parse_attached_service(
                "http://example.com:43123",
                Some("rune".to_owned()),
                Some("secret".to_owned()),
            )
            .is_err()
        );
        assert!(
            parse_attached_service(
                "http://127.0.0.1:43123/path",
                Some("rune".to_owned()),
                Some("secret".to_owned()),
            )
            .is_err()
        );
        assert!(
            parse_attached_service(
                "http://127.0.0.1:0",
                Some("rune".to_owned()),
                Some("secret".to_owned()),
            )
            .is_err()
        );
        assert!(
            parse_attached_service("http://127.0.0.1:43123", None, Some("secret".to_owned()))
                .is_err()
        );
        assert!(
            parse_attached_service("http://127.0.0.1:43123", Some("rune".to_owned()), None)
                .is_err()
        );
    }

    #[test]
    fn managed_config_content_registers_a_goal_loop_command_by_default() {
        let content = managed_config_content(None);
        let value: serde_json::Value = serde_json::from_str(&content).expect("managed config");
        let goal = &value["command"]["goal"];
        assert_eq!(goal["loop"], serde_json::json!(true));
        assert_eq!(goal["template"], serde_json::json!("$ARGUMENTS"));
        assert!(goal.get("agent").is_none());
        assert!(
            goal["description"]
                .as_str()
                .is_some_and(|description| description.contains("Goal"))
        );
    }

    #[test]
    fn managed_config_content_merges_with_existing_json_without_overriding_goal() {
        let existing = r#"{"theme":"dark","command":{"review":{"template":"review $ARGUMENTS"}}}"#;
        let content = managed_config_content(Some(existing));
        let value: serde_json::Value = serde_json::from_str(&content).expect("merged config");
        assert_eq!(value["theme"], serde_json::json!("dark"));
        assert_eq!(
            value["command"]["review"]["template"],
            serde_json::json!("review $ARGUMENTS")
        );
        assert_eq!(value["command"]["goal"]["loop"], serde_json::json!(true));

        let custom = r#"{"command":{"goal":{"template":"my goal $ARGUMENTS","loop":false}}}"#;
        let parsed: serde_json::Value =
            serde_json::from_str(&managed_config_content(Some(custom))).expect("custom config");
        assert_eq!(
            parsed["command"]["goal"]["template"],
            serde_json::json!("my goal $ARGUMENTS")
        );
        assert_eq!(parsed["command"]["goal"]["loop"], serde_json::json!(false));
    }

    #[test]
    fn managed_config_content_leaves_unparseable_content_untouched() {
        let raw = "{ not json";
        assert_eq!(managed_config_content(Some(raw)), raw);
        let array = "[1, 2, 3]";
        assert_eq!(managed_config_content(Some(array)), array);
        let scalar_command = r#"{"command":"goal"}"#;
        assert_eq!(managed_config_content(Some(scalar_command)), scalar_command);
        let without_command = r#"{"theme":"dark"}"#;
        let merged: serde_json::Value =
            serde_json::from_str(&managed_config_content(Some(without_command))).expect("merged");
        assert_eq!(merged["theme"], serde_json::json!("dark"));
        assert_eq!(merged["command"]["goal"]["loop"], serde_json::json!(true));
    }
}
