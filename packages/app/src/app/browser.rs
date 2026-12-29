use std::io::Read;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

use regex::Regex;
use rune::TextEdit;
use url::Url;

#[cfg(target_os = "macos")]
mod native;

const MAX_PAGE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_HISTORY: usize = 80;
const MAX_READER_CHARS: usize = 400_000;
const LOCAL_FILE_EXTENSIONS: &[&str] = &[
    "html", "htm", "md", "markdown", "txt", "json", "jsonc", "json5", "js", "mjs", "cjs", "ts",
    "tsx", "jsx", "css", "scss", "less", "svg", "png", "jpg", "jpeg", "gif", "webp", "ico", "pdf",
    "xml", "yml", "yaml", "toml", "rs", "py", "go", "java", "c", "h", "cc", "cpp", "hpp", "sh",
    "zsh", "bash", "zip", "tar", "gz", "log", "csv", "lock",
];

pub(super) struct BrowserState {
    pub(super) address: TextEdit,
    pub(super) url: Option<String>,
    pub(super) title: Option<String>,
    pub(super) markdown: String,
    pub(super) loading: bool,
    pub(super) error: Option<String>,
    history: Vec<String>,
    history_index: Option<usize>,
    pending_address: Option<String>,
    receiver: Option<Receiver<BrowserResult>>,
    request_sequence: u64,
    #[cfg(target_os = "macos")]
    native: Option<native::NativeWebView>,
    #[cfg(target_os = "macos")]
    native_started: bool,
    #[cfg(target_os = "macos")]
    native_can_back: bool,
    #[cfg(target_os = "macos")]
    native_can_forward: bool,
    #[cfg(target_os = "macos")]
    native_pending_polls: u8,
    address_follows_url: bool,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    synced_address: Option<String>,
}

struct BrowserResult {
    sequence: u64,
    url: String,
    title: Option<String>,
    markdown: String,
    error: Option<String>,
}

impl BrowserState {
    pub(super) fn new() -> Self {
        Self {
            address: TextEdit::new(""),
            url: None,
            title: None,
            markdown: String::new(),
            loading: false,
            error: None,
            history: Vec::new(),
            history_index: None,
            pending_address: None,
            receiver: None,
            request_sequence: 0,
            #[cfg(target_os = "macos")]
            native: Some(native::NativeWebView::new()),
            #[cfg(target_os = "macos")]
            native_started: false,
            #[cfg(target_os = "macos")]
            native_can_back: false,
            #[cfg(target_os = "macos")]
            native_can_forward: false,
            #[cfg(target_os = "macos")]
            native_pending_polls: 0,
            address_follows_url: false,
            synced_address: None,
        }
    }

    pub(super) fn navigate(
        &mut self,
        input: &str,
        workspace: Option<&Path>,
        notify: Arc<dyn Fn() + Send + Sync>,
    ) {
        let Some(destination) = self.resolve_address(input, workspace) else {
            self.fail("请输入 http(s) 地址、localhost 地址或工作区 HTML 文件");
            return;
        };
        self.go(destination, workspace, notify, true);
    }

    pub(super) fn navigate_link(
        &mut self,
        input: &str,
        workspace: Option<&Path>,
        notify: Arc<dyn Fn() + Send + Sync>,
    ) {
        let link = input.trim();
        if link.is_empty() || link.starts_with('#') {
            return;
        }
        let Some(destination) = self.resolve_link(link, workspace) else {
            self.fail("无法解析该链接地址");
            return;
        };
        self.go(destination, workspace, notify, true);
    }

    fn fail(&mut self, message: &str) {
        self.receiver = None;
        self.request_sequence = self.request_sequence.wrapping_add(1);
        self.pending_address = None;
        self.loading = false;
        self.error = Some(message.to_owned());
        self.url = None;
        self.title = None;
        self.markdown.clear();
        self.address_follows_url = false;
        self.synced_address = None;
        #[cfg(target_os = "macos")]
        {
            self.native_started = false;
            self.native_can_back = false;
            self.native_can_forward = false;
            self.native_pending_polls = 0;
        }
    }

    pub(super) fn reload(&mut self, workspace: Option<&Path>, notify: Arc<dyn Fn() + Send + Sync>) {
        #[cfg(target_os = "macos")]
        if self.native_started
            && self
                .native
                .as_ref()
                .is_some_and(native::NativeWebView::reload)
        {
            self.loading = true;
            self.error = None;
            self.address_follows_url = true;
            return;
        }
        let Some(url) = self.url.clone() else {
            self.navigate(
                self.address.text.trim().to_owned().as_str(),
                workspace,
                notify,
            );
            return;
        };
        self.go(url, workspace, notify, false);
    }

    pub(super) fn back(&mut self, workspace: Option<&Path>, notify: Arc<dyn Fn() + Send + Sync>) {
        #[cfg(target_os = "macos")]
        if self.native_started {
            if self
                .native
                .as_ref()
                .is_some_and(native::NativeWebView::back)
            {
                self.loading = true;
                self.error = None;
                self.address_follows_url = true;
            }
            return;
        }
        let Some(index) = self.history_index else {
            return;
        };
        if index == 0 {
            return;
        }
        let index = index - 1;
        self.history_index = Some(index);
        if let Some(url) = self.history.get(index).cloned() {
            self.go(url, workspace, notify, false);
        }
    }

    pub(super) fn forward(
        &mut self,
        workspace: Option<&Path>,
        notify: Arc<dyn Fn() + Send + Sync>,
    ) {
        #[cfg(target_os = "macos")]
        if self.native_started {
            if self
                .native
                .as_ref()
                .is_some_and(native::NativeWebView::forward)
            {
                self.loading = true;
                self.error = None;
                self.address_follows_url = true;
            }
            return;
        }
        let Some(index) = self.history_index else {
            return;
        };
        let index = index + 1;
        if index >= self.history.len() {
            return;
        }
        self.history_index = Some(index);
        if let Some(url) = self.history.get(index).cloned() {
            self.go(url, workspace, notify, false);
        }
    }

    pub(super) fn can_back(&self) -> bool {
        #[cfg(target_os = "macos")]
        if self.native_started {
            return self.native_can_back;
        }
        self.history_index.is_some_and(|index| index > 0)
    }

    pub(super) fn can_forward(&self) -> bool {
        #[cfg(target_os = "macos")]
        if self.native_started {
            return self.native_can_forward;
        }
        self.history_index
            .is_some_and(|index| index + 1 < self.history.len())
    }

    pub(super) fn native_surface(&self) -> Option<&rune::NativeView> {
        #[cfg(target_os = "macos")]
        {
            if !self.native_started {
                return None;
            }
            self.native.as_ref().map(native::NativeWebView::slot)
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    pub(super) fn has_native_view(&self) -> bool {
        self.native_surface().is_some()
    }

    pub(super) fn has_navigation(&self) -> bool {
        self.url.is_some() || self.pending_address.is_some() || !self.address.text.trim().is_empty()
    }

    pub(super) fn clear_address(&mut self) {
        self.address.replace_text("");
        self.address.set_selection(0, 0);
        self.address_follows_url = false;
        self.synced_address = None;
    }

    pub(super) fn select_all_address(&mut self) {
        let end = self.address.text.len();
        self.address.set_selection(0, end);
    }

    pub(super) fn address_is_focused(&self) -> bool {
        self.address.focused
    }

    pub(super) fn external_target(&self) -> Option<&str> {
        self.url
            .as_deref()
            .or(self.pending_address.as_deref())
            .or_else(|| {
                let address = self.address.text.trim();
                (!address.is_empty() && (self.loading || self.error.is_some())).then_some(address)
            })
    }

    pub(super) fn poll(&mut self) -> bool {
        #[cfg(target_os = "macos")]
        if self.native_started {
            let snapshot = self
                .native
                .as_ref()
                .map(native::NativeWebView::snapshot)
                .unwrap_or_default();
            return self.apply_native_snapshot(snapshot);
        }
        let Some(receiver) = self.receiver.as_ref() else {
            return false;
        };
        match receiver.try_recv() {
            Ok(result) => {
                self.receiver = None;
                if result.sequence != self.request_sequence {
                    return false;
                }
                apply_result(self, result);
                true
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                if !self.loading {
                    self.receiver = None;
                    return false;
                }
                self.fail("页面加载意外中断，请重试");
                true
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn apply_native_snapshot(&mut self, snapshot: native::Snapshot) -> bool {
        const NATIVE_START_POLL_LIMIT: u8 = 20;

        let mut changed = false;
        if self.native_can_back != snapshot.can_back {
            self.native_can_back = snapshot.can_back;
            changed = true;
        }
        if self.native_can_forward != snapshot.can_forward {
            self.native_can_forward = snapshot.can_forward;
            changed = true;
        }
        if !self.native_started {
            return changed;
        }

        let pending = self.pending_address.clone();
        if self.address_follows_url
            && self
                .synced_address
                .as_deref()
                .is_none_or(|synced| synced != self.address.text)
        {
            self.address_follows_url = false;
        }

        let mut ready = pending.is_none() || snapshot.loading || snapshot.url.is_some();
        if !ready {
            self.native_pending_polls = self.native_pending_polls.saturating_add(1);
            if self.native_pending_polls >= NATIVE_START_POLL_LIMIT
                && snapshot.url.as_deref() != pending.as_deref()
            {
                self.native_pending_polls = 0;
                self.pending_address = None;
                self.loading = false;
                self.address_follows_url = false;
                self.error = Some("页面加载失败，可使用系统浏览器打开或重新输入地址".to_owned());
                return true;
            }
            ready = false;
        } else {
            self.native_pending_polls = 0;
        }

        if ready {
            if let Some(url) = snapshot.url.as_ref().filter(|url| !url.trim().is_empty()) {
                if self.address_follows_url && self.address.text != *url {
                    self.address.replace_text(url.clone());
                    self.synced_address = Some(url.clone());
                    changed = true;
                }
                if self.url.as_deref() != Some(url.as_str()) {
                    self.url = Some(url.clone());
                    changed = true;
                }
            }
            if self.title != snapshot.title {
                self.title = snapshot.title;
                changed = true;
            }
            if self.loading != snapshot.loading {
                self.loading = snapshot.loading;
                changed = true;
            }
            if !snapshot.loading && self.pending_address.take().is_some() {
                changed = true;
            }
            if changed && self.error.is_some() {
                self.error = None;
            }
        }
        changed
    }

    fn go(
        &mut self,
        destination: String,
        workspace: Option<&Path>,
        notify: Arc<dyn Fn() + Send + Sync>,
        record_history: bool,
    ) {
        #[cfg(not(target_os = "macos"))]
        let _ = workspace;
        #[cfg(target_os = "macos")]
        {
            let prefer_reader = local_path_for_url(&destination)
                .is_some_and(|path| prefer_reader_local_file(&path));
            if !prefer_reader && self.go_native(&destination, workspace, record_history) {
                return;
            }
            self.native_started = false;
            self.native_can_back = false;
            self.native_can_forward = false;
            self.native_pending_polls = 0;
        }
        if record_history {
            self.record_history(&destination);
        }
        self.address_follows_url = false;
        self.address.replace_text(destination.clone());
        self.synced_address = Some(destination.clone());
        self.pending_address = Some(destination.clone());
        self.loading = true;
        self.error = None;
        self.request_sequence = self.request_sequence.wrapping_add(1);
        let sequence = self.request_sequence;

        if let Some(path) = local_path_for_url(&destination) {
            self.receiver = None;
            let result = match load_local_page(&path) {
                Ok((title, markdown)) => BrowserResult {
                    sequence,
                    url: file_url(&path),
                    title,
                    markdown,
                    error: None,
                },
                Err(error) => BrowserResult {
                    sequence,
                    url: file_url(&path),
                    title: None,
                    markdown: String::new(),
                    error: Some(error),
                },
            };
            apply_result(self, result);
            return;
        }

        let (sender, receiver) = mpsc::channel();
        self.receiver = Some(receiver);
        thread::spawn(move || {
            let result = fetch_page(sequence, &destination);
            let _ = sender.send(result);
            notify();
        });
    }

    #[cfg(target_os = "macos")]
    fn go_native(
        &mut self,
        destination: &str,
        workspace: Option<&Path>,
        record_history: bool,
    ) -> bool {
        let Some(native) = self.native.as_mut() else {
            self.native_started = false;
            return false;
        };
        if native.load(destination, workspace).is_err() {
            self.native_started = false;
            self.native_can_back = false;
            self.native_can_forward = false;
            self.native_pending_polls = 0;
            return false;
        }
        if record_history {
            self.record_history(destination);
        }
        self.address.replace_text(destination);
        self.synced_address = Some(destination.to_owned());
        self.pending_address = Some(destination.to_owned());
        self.loading = true;
        self.error = None;
        self.title = None;
        self.markdown.clear();
        self.request_sequence = self.request_sequence.wrapping_add(1);
        self.address_follows_url = true;
        self.native_started = true;
        self.native_pending_polls = 0;
        true
    }

    fn record_history(&mut self, destination: &str) {
        if self
            .history_index
            .and_then(|index| self.history.get(index))
            .is_some_and(|current| current == destination)
        {
            return;
        }
        let keep = self.history_index.map_or(self.history.len(), |index| {
            (index + 1).min(self.history.len())
        });
        self.history.truncate(keep);
        self.history.push(destination.to_owned());
        if self.history.len() > MAX_HISTORY {
            self.history.remove(0);
        }
        self.history_index = Some(self.history.len() - 1);
    }

    fn resolve_address(&self, input: &str, workspace: Option<&Path>) -> Option<String> {
        let input = input.trim();
        if input.is_empty() {
            return None;
        }
        if has_explicit_scheme(input) {
            return Some(input.to_owned());
        }
        if has_unsupported_scheme(input) {
            return None;
        }
        if let Some(path) = resolve_local_input(input, workspace) {
            return Some(file_url(&path));
        }
        if let Some(url) = local_dev_url(input) {
            return Some(url);
        }
        if looks_like_web_host(input) {
            return Some(format!("https://{input}"));
        }
        if let Some(joined) = self.join_with_current(input) {
            return Some(joined);
        }
        if looks_like_single_label_host(input) {
            return Some(format!("http://{input}"));
        }
        None
    }

    fn resolve_link(&self, input: &str, workspace: Option<&Path>) -> Option<String> {
        let input = input.trim();
        if input.is_empty() || input.starts_with('#') {
            return None;
        }
        if has_explicit_scheme(input) {
            return Some(input.to_owned());
        }
        if let Some(base) = self.url.as_deref().and_then(|url| Url::parse(url).ok()) {
            if base.scheme() == "file" {
                if let Some(relative) = input.strip_prefix('/')
                    && let Some(root) = workspace
                {
                    return Some(file_url(&root.join(relative)));
                }
                return base.join(input).ok().map(|url| url.to_string());
            }
            return base.join(input).ok().map(|url| url.to_string());
        }
        self.resolve_address(input, workspace)
    }

    fn join_with_current(&self, input: &str) -> Option<String> {
        let base = Url::parse(self.url.as_deref()?).ok()?;
        base.join(input).ok().map(|url| url.to_string())
    }
}

fn apply_result(state: &mut BrowserState, result: BrowserResult) {
    state.loading = false;
    let keep_address = state
        .pending_address
        .as_deref()
        .is_some_and(|pending| state.address.text != pending);
    state.pending_address = None;
    state.url = Some(result.url.clone());
    if !keep_address {
        state.address.replace_text(result.url.clone());
        state.synced_address = Some(result.url);
    }
    state.title = result.title;
    state.error = result.error;
    state.markdown = if state.error.is_some() {
        String::new()
    } else {
        truncate_chars(&result.markdown, MAX_READER_CHARS)
    };
}

fn fetch_page(sequence: u64, destination: &str) -> BrowserResult {
    let agent = ureq::AgentBuilder::new()
        .user_agent(concat!(
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 ",
            "(KHTML, like Gecko) DevEcoCodeDesktop/",
            env!("CARGO_PKG_VERSION")
        ))
        .timeout_connect(Duration::from_secs(6))
        .timeout_read(Duration::from_secs(15))
        .timeout_write(Duration::from_secs(10))
        .build();
    let response = match agent
        .get(destination)
        .set(
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,text/markdown,text/plain;q=0.8,*/*;q=0.5",
        )
        .set("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8")
        .call()
    {
        Ok(response) => response,
        Err(error) => {
            return BrowserResult {
                sequence,
                url: destination.to_owned(),
                title: None,
                markdown: String::new(),
                error: Some(format!("加载网页失败：{error}")),
            };
        }
    };
    let final_url = response.get_url().to_owned();
    let content_type = response
        .header("content-type")
        .unwrap_or_default()
        .to_owned();
    let mut bytes = Vec::new();
    if let Err(error) = response
        .into_reader()
        .take(MAX_PAGE_BYTES + 1)
        .read_to_end(&mut bytes)
    {
        return BrowserResult {
            sequence,
            url: final_url,
            title: None,
            markdown: String::new(),
            error: Some(format!("读取网页内容失败：{error}")),
        };
    }
    let truncated = bytes.len() as u64 > MAX_PAGE_BYTES;
    if truncated {
        bytes.truncate(MAX_PAGE_BYTES as usize);
    }
    let source = String::from_utf8_lossy(&bytes);
    let lower_type = content_type.to_ascii_lowercase();
    let (title, mut markdown) = if lower_type.contains("html") || looks_like_html(&source) {
        html_to_reader(&source)
    } else if lower_type.contains("markdown") || final_url.ends_with(".md") {
        (None, source.into_owned())
    } else {
        (None, format!("```text\n{}\n```", source.trim_end()))
    };
    if truncated {
        markdown.push_str("\n\n> 页面超过 2 MiB，仅显示前面的内容。");
    }
    BrowserResult {
        sequence,
        url: final_url,
        title,
        markdown,
        error: None,
    }
}

fn resolve_local_input(input: &str, workspace: Option<&Path>) -> Option<PathBuf> {
    if input.to_ascii_lowercase().starts_with("file://") {
        return local_path_for_url(input);
    }
    let path = PathBuf::from(input);
    if path.is_absolute() && path.is_file() {
        return Some(path);
    }
    let workspace = workspace?;
    let candidate = workspace.join(path);
    candidate.is_file().then_some(candidate)
}

fn local_path_for_url(destination: &str) -> Option<PathBuf> {
    let path = local_path_from_file_url(destination)?;
    path.is_file().then_some(path)
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn prefer_reader_local_file(path: &Path) -> bool {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        extension.as_str(),
        "md" | "markdown"
            | "txt"
            | "json"
            | "jsonc"
            | "json5"
            | "js"
            | "mjs"
            | "cjs"
            | "ts"
            | "tsx"
            | "jsx"
            | "css"
            | "scss"
            | "less"
            | "xml"
            | "yml"
            | "yaml"
            | "toml"
            | "rs"
            | "py"
            | "go"
            | "java"
            | "c"
            | "h"
            | "cc"
            | "cpp"
            | "hpp"
            | "sh"
            | "zsh"
            | "bash"
            | "log"
            | "csv"
            | "lock"
    )
}

pub(super) fn local_path_from_file_url(destination: &str) -> Option<PathBuf> {
    let url = Url::parse(destination).ok()?;
    if url.scheme() != "file" {
        return None;
    }
    url.to_file_path().ok()
}

pub(super) fn file_url(path: &Path) -> String {
    Url::from_file_path(path)
        .map(|url| url.to_string())
        .unwrap_or_else(|_| format!("file://{}", path.display()))
}

fn has_explicit_scheme(input: &str) -> bool {
    let lower = input.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("file://")
}

fn has_unsupported_scheme(input: &str) -> bool {
    let Some((scheme, rest)) = input.split_once(':') else {
        return false;
    };
    if scheme.is_empty()
        || input.contains(char::is_whitespace)
        || !scheme.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.')
        })
    {
        return false;
    }
    let port_like = rest
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .count()
        > 0
        && scheme
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '.'));
    !port_like
}

fn split_host_and_rest(input: &str) -> (&str, &str) {
    let end = input.find(['/', '?', '#']).unwrap_or(input.len());
    (&input[..end], &input[end..])
}

fn strip_port(host_port: &str) -> &str {
    if host_port.starts_with('[')
        && let Some(end) = host_port.find(']')
    {
        return &host_port[..=end];
    }
    match host_port.rsplit_once(':') {
        Some((host, port))
            if !port.is_empty() && port.chars().all(|character| character.is_ascii_digit()) =>
        {
            host
        }
        _ => host_port,
    }
}

fn has_port(host_port: &str) -> bool {
    if host_port.starts_with('[') {
        return host_port
            .find(']')
            .is_some_and(|end| host_port[end + 1..].starts_with(':'));
    }
    match host_port.rsplit_once(':') {
        Some((_, port)) => {
            !port.is_empty() && port.chars().all(|character| character.is_ascii_digit())
        }
        None => false,
    }
}

fn local_dev_url(input: &str) -> Option<String> {
    let (host_port, _) = split_host_and_rest(input);
    let host = strip_port(host_port).to_ascii_lowercase();
    if matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1" | "[::1]") {
        return Some(format!("http://{input}"));
    }
    if host.parse::<Ipv4Addr>().is_ok() {
        return Some(format!("http://{input}"));
    }
    if has_port(host_port) && !host.contains('.') && is_valid_hostname(&host) {
        return Some(format!("http://{input}"));
    }
    None
}

fn is_valid_hostname(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .chars()
                    .all(|character| character.is_alphanumeric() || character == '-')
        })
}

fn looks_like_web_host(input: &str) -> bool {
    if input.chars().any(char::is_whitespace)
        || input.starts_with(['/', '.', '#', '?', '~', '\\'])
        || has_unsupported_scheme(input)
    {
        return false;
    }
    let (host_port, _) = split_host_and_rest(input);
    let host = strip_port(host_port);
    if host.parse::<Ipv4Addr>().is_ok() {
        return true;
    }
    let labels = host.split('.').collect::<Vec<_>>();
    if labels.len() < 2 || !is_valid_hostname(host) {
        return false;
    }
    let tld = labels[labels.len() - 1].to_ascii_lowercase();
    if LOCAL_FILE_EXTENSIONS.contains(&tld.as_str()) {
        return false;
    }
    tld.chars().count() >= 2 && tld.chars().all(|character| character.is_alphabetic())
}

fn looks_like_single_label_host(input: &str) -> bool {
    if input.is_empty()
        || input.starts_with(['/', '.', '#', '?', '~', '\\'])
        || input.chars().any(char::is_whitespace)
        || has_unsupported_scheme(input)
    {
        return false;
    }
    let (host_port, rest) = split_host_and_rest(input);
    if !rest.is_empty() && !rest.starts_with('/') {
        return false;
    }
    let host = strip_port(host_port);
    !host.contains('.') && is_valid_hostname(host)
}

fn load_local_page(path: &Path) -> Result<(Option<String>, String), String> {
    let metadata = std::fs::metadata(path).map_err(|error| format!("无法读取文件：{error}"))?;
    if metadata.len() > MAX_PAGE_BYTES {
        return Err("文件超过 2 MiB，浏览器预览已拒绝加载".to_owned());
    }
    let source = std::fs::read(path).map_err(|error| format!("无法读取文件：{error}"))?;
    let source = String::from_utf8_lossy(&source);
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extension == "md" || extension == "markdown" {
        return Ok((None, source.into_owned()));
    }
    if extension == "html" || extension == "htm" {
        return Ok(html_to_reader(&source));
    }
    Ok((
        path.file_name()
            .and_then(|name| name.to_str())
            .map(ToOwned::to_owned),
        format!("```{}\n{}\n```", extension, source.trim_end()),
    ))
}

fn looks_like_html(source: &str) -> bool {
    let start = source.trim_start().to_ascii_lowercase();
    start.starts_with("<!doctype html")
        || start.starts_with("<html")
        || start.contains("<body")
        || start.contains("<article")
}

fn html_to_reader(source: &str) -> (Option<String>, String) {
    let title = Regex::new(r"(?is)<title\b[^>]*>(.*?)</title>")
        .ok()
        .and_then(|regex| regex.captures(source))
        .and_then(|captures| captures.get(1))
        .map(|title| decode_entities(&strip_tags(title.as_str())))
        .map(|title| collapse_spaces(&title))
        .filter(|title| !title.is_empty());

    let mut html = source.to_owned();
    for pattern in [
        r"(?is)<!--.*?-->",
        r"(?is)<(script|style|noscript|template|svg)\b[^>]*>.*?</\1>",
    ] {
        if pattern.contains(r"\1") {
            for tag in ["script", "style", "noscript", "template", "svg"] {
                let tagged = format!(r"(?is)<{tag}\b[^>]*>.*?</{tag}>");
                if let Ok(regex) = Regex::new(&tagged) {
                    html = regex.replace_all(&html, " ").into_owned();
                }
            }
        } else if let Ok(regex) = Regex::new(pattern) {
            html = regex.replace_all(&html, " ").into_owned();
        }
    }
    for pattern in [
        r"(?is)<head\b[^>]*>.*?</head>",
        r"(?is)<title\b[^>]*>.*?</title>",
    ] {
        if let Ok(regex) = Regex::new(pattern) {
            html = regex.replace_all(&html, " ").into_owned();
        }
    }

    let mut code_blocks = Vec::new();
    for pattern in [
        r"(?is)<pre\b[^>]*>\s*<code\b[^>]*>(.*?)</code>\s*</pre>",
        r"(?is)<pre\b[^>]*>(.*?)</pre>",
    ] {
        if let Ok(regex) = Regex::new(pattern) {
            html = regex
                .replace_all(&html, |captures: &regex::Captures<'_>| {
                    let code = decode_entities(&strip_tags(&captures[1]));
                    let index = code_blocks.len();
                    code_blocks.push(code.trim_matches('\n').to_owned());
                    format!("\n\nREADERCODE{index}ENDREADERCODE\n\n")
                })
                .into_owned();
        }
    }

    let mut tables = Vec::new();
    if let Ok(regex) = Regex::new(r"(?is)<table\b[^>]*>(.*?)</table>") {
        html = regex
            .replace_all(&html, |captures: &regex::Captures<'_>| {
                let table = html_table_to_markdown(&captures[1]);
                if table.is_empty() {
                    return " ".to_owned();
                }
                let index = tables.len();
                tables.push(table);
                format!("\n\nREADERTABLE{index}ENDREADERTABLE\n\n")
            })
            .into_owned();
    }

    if let Ok(regex) = Regex::new(r#"(?is)<a\b[^>]*?href\s*=\s*["']([^"']+)["'][^>]*>(.*?)</a>"#) {
        html = regex.replace_all(&html, "[$2]($1)").into_owned();
    }
    for level in 1..=6 {
        let pattern = format!(r"(?is)<h{level}\b[^>]*>(.*?)</h{level}>");
        if let Ok(regex) = Regex::new(&pattern) {
            let prefix = "#".repeat(level);
            html = regex
                .replace_all(&html, format!("\n\n{prefix} $1\n\n").as_str())
                .into_owned();
        }
    }
    for tag in ["strong", "b"] {
        let pattern = format!(r"(?is)<{tag}\b[^>]*>(.*?)</{tag}>");
        if let Ok(regex) = Regex::new(&pattern) {
            html = regex.replace_all(&html, "**$1**").into_owned();
        }
    }
    for tag in ["em", "i"] {
        let pattern = format!(r"(?is)<{tag}\b[^>]*>(.*?)</{tag}>");
        if let Ok(regex) = Regex::new(&pattern) {
            html = regex.replace_all(&html, "*$1*").into_owned();
        }
    }
    for tag in ["code", "kbd", "samp"] {
        let pattern = format!(r"(?is)<{tag}\b[^>]*>(.*?)</{tag}>");
        if let Ok(regex) = Regex::new(&pattern) {
            html = regex.replace_all(&html, "`$1`").into_owned();
        }
    }
    for (pattern, replacement) in [
        (r"(?is)<br\b[^>]*>", "\n"),
        (r"(?is)<hr\b[^>]*>", "\n\n---\n\n"),
        (r"(?is)<li\b[^>]*>", "\n- "),
        (r"(?is)</li\s*>", "\n"),
        (
            r"(?is)</(p|div|section|article|main|header|footer|aside|nav|ul|ol)\s*>",
            "\n\n",
        ),
    ] {
        if let Ok(regex) = Regex::new(pattern) {
            html = regex.replace_all(&html, replacement).into_owned();
        }
    }
    html = strip_tags(&html);
    html = decode_entities(&html);
    html = collapse_spaces(&html);
    for (index, code) in code_blocks.into_iter().enumerate() {
        let marker = format!("READERCODE{index}ENDREADERCODE");
        html = html.replace(&marker, &format!("```\n{code}\n```"));
    }
    for (index, table) in tables.into_iter().enumerate() {
        let marker = format!("READERTABLE{index}ENDREADERTABLE");
        html = html.replace(&marker, &table);
    }
    (title, collapse_blank_lines(&html))
}

fn html_table_to_markdown(table: &str) -> String {
    let Ok(row_regex) = Regex::new(r"(?is)<tr\b[^>]*>(.*?)</tr>") else {
        return String::new();
    };
    let Ok(cell_regex) = Regex::new(r"(?is)<t[hd]\b[^>]*>(.*?)</t[hd]>") else {
        return String::new();
    };
    let rows = row_regex
        .captures_iter(table)
        .map(|row| {
            cell_regex
                .captures_iter(&row[1])
                .map(|cell| html_inline_fragment(&cell[1]))
                .collect::<Vec<_>>()
        })
        .filter(|row: &Vec<String>| !row.is_empty())
        .collect::<Vec<_>>();
    let Some(first) = rows.first() else {
        return String::new();
    };
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    if columns == 0 {
        return String::new();
    }
    let pad = |row: &[String]| {
        let mut cells = row.to_vec();
        cells.resize(columns, String::new());
        cells
    };
    let mut output = String::new();
    output.push_str(&format!("| {} |\n", pad(first).join(" | ")));
    output.push_str(&format!("| {} |\n", vec!["---"; columns].join(" | ")));
    for row in rows.iter().skip(1) {
        output.push_str(&format!("| {} |\n", pad(row).join(" | ")));
    }
    output
}

fn html_inline_fragment(fragment: &str) -> String {
    let mut text = fragment.to_owned();
    if let Ok(regex) = Regex::new(r#"(?is)<a\b[^>]*?href\s*=\s*["']([^"']+)["'][^>]*>(.*?)</a>"#) {
        text = regex.replace_all(&text, "[$2]($1)").into_owned();
    }
    for tag in ["strong", "b"] {
        let pattern = format!(r"(?is)<{tag}\b[^>]*>(.*?)</{tag}>");
        if let Ok(regex) = Regex::new(&pattern) {
            text = regex.replace_all(&text, "**$1**").into_owned();
        }
    }
    for tag in ["em", "i"] {
        let pattern = format!(r"(?is)<{tag}\b[^>]*>(.*?)</{tag}>");
        if let Ok(regex) = Regex::new(&pattern) {
            text = regex.replace_all(&text, "*$1*").into_owned();
        }
    }
    for tag in ["code", "kbd", "samp"] {
        let pattern = format!(r"(?is)<{tag}\b[^>]*>(.*?)</{tag}>");
        if let Ok(regex) = Regex::new(&pattern) {
            text = regex.replace_all(&text, "`$1`").into_owned();
        }
    }
    let text = strip_tags(&text);
    let text = decode_entities(&text);
    let text = collapse_spaces(&text);
    text.replace('\n', " ")
        .replace('|', "\\|")
        .trim()
        .to_owned()
}

fn strip_tags(source: &str) -> String {
    Regex::new(r"(?s)<[^>]+>")
        .map(|regex| regex.replace_all(source, " ").into_owned())
        .unwrap_or_else(|_| source.to_owned())
}

fn collapse_spaces(source: &str) -> String {
    let Ok(spaces) = Regex::new(r"[ \t\f\v]+") else {
        return source.to_owned();
    };
    source
        .lines()
        .map(|line| spaces.replace_all(line.trim(), " ").into_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

fn collapse_blank_lines(source: &str) -> String {
    let mut output = String::with_capacity(source.len());
    let mut blank = 0usize;
    for line in source.lines() {
        let line = line.trim_end();
        if line.trim().is_empty() {
            blank += 1;
            if blank > 2 {
                continue;
            }
        } else {
            blank = 0;
        }
        if !output.is_empty() {
            output.push('\n');
        }
        output.push_str(line);
    }
    output.trim().to_owned()
}

fn decode_entities(source: &str) -> String {
    let numeric = Regex::new(r"&#(x[0-9a-fA-F]+|[0-9]+);").expect("valid numeric entity regex");
    let decoded = numeric.replace_all(source, |captures: &regex::Captures<'_>| {
        let raw = &captures[1];
        let value = if let Some(hex) = raw.strip_prefix('x') {
            u32::from_str_radix(hex, 16).ok()
        } else {
            raw.parse::<u32>().ok()
        };
        value
            .and_then(char::from_u32)
            .map(|character| character.to_string())
            .unwrap_or_else(|| captures[0].to_owned())
    });
    decoded
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&hellip;", "…")
        .replace("&mdash;", "—")
        .replace("&ndash;", "–")
        .replace("&copy;", "©")
        .replace("&reg;", "®")
}

fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    text.chars()
        .take(limit.saturating_sub(1))
        .collect::<String>()
        + "…"
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temporary_page_dir(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time after UNIX_EPOCH")
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "deveco-browser-{name}-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).expect("create temporary browser directory");
        directory
    }

    #[test]
    fn converts_html_to_renderable_markdown_and_drops_active_content() {
        let (title, markdown) = html_to_reader(
            r#"<html><head><title>Rune &amp; Docs</title><style>body{display:none}</style></head><body><script>alert(1)</script><h1>Hello &lt;Rune&gt;</h1><p>Read <strong>this</strong> <a href="/guide">guide</a>.</p><ul><li>One</li><li>Two</li></ul><pre><code>fn main() {}</code></pre></body></html>"#,
        );
        assert_eq!(title.as_deref(), Some("Rune & Docs"));
        assert!(markdown.contains("# Hello <Rune>"));
        assert!(!markdown.contains("Rune & Docs"));
        assert!(markdown.contains("[guide](/guide)"));
        assert!(markdown.contains("- One"));
        assert!(markdown.contains("```\nfn main() {}"));
        assert!(!markdown.contains("alert"));
        assert!(!markdown.contains("display:none"));
    }

    #[test]
    fn normalizes_localhost_and_remote_hosts() {
        let state = BrowserState::new();
        assert_eq!(
            state.resolve_address("localhost:5173", None).as_deref(),
            Some("http://localhost:5173")
        );
        assert_eq!(
            state.resolve_address("example.com/docs", None).as_deref(),
            Some("https://example.com/docs")
        );
    }

    #[test]
    fn resolves_relative_links_against_the_remote_page() {
        let mut state = BrowserState::new();
        state.url = Some("https://example.com/docs/intro.html".to_owned());
        assert_eq!(
            state.resolve_link("../api.html", None).as_deref(),
            Some("https://example.com/api.html")
        );
        assert_eq!(state.resolve_link("#section", None), None);
    }

    #[test]
    fn typed_bare_hosts_are_not_joined_to_the_current_page() {
        let mut state = BrowserState::new();
        state.url = Some("https://example.com".to_owned());
        assert_eq!(
            state.resolve_address("baidu.com", None).as_deref(),
            Some("https://baidu.com")
        );
        assert_eq!(
            state
                .resolve_address("baidu.com/s?wd=rust", None)
                .as_deref(),
            Some("https://baidu.com/s?wd=rust")
        );
        assert_eq!(
            state
                .resolve_address("docs.example.org:8443/api", None)
                .as_deref(),
            Some("https://docs.example.org:8443/api")
        );
        assert_eq!(
            state.resolve_address("devbox:3000", None).as_deref(),
            Some("http://devbox:3000")
        );
        assert_eq!(
            state.resolve_address("192.168.1.8:3000", None).as_deref(),
            Some("http://192.168.1.8:3000")
        );
        assert_eq!(
            state.resolve_address("guide.html", None).as_deref(),
            Some("https://example.com/guide.html")
        );
        assert_eq!(
            state.resolve_address("docs/api", None).as_deref(),
            Some("https://example.com/docs/api")
        );
        assert_eq!(state.resolve_address("mailto:a@b.com", None), None);
    }

    #[test]
    fn resolves_escaped_file_urls_and_anchor_links() {
        let directory = temporary_page_dir("file-url");
        let page = directory.join("My Page.html");
        std::fs::write(&page, "<!doctype html><title>Escaped</title><h1>ok</h1>")
            .expect("write local browser page");
        let url = file_url(&page);
        assert!(url.contains("My%20Page.html"));
        assert_eq!(local_path_for_url(&url).as_deref(), Some(page.as_path()));
        assert_eq!(
            local_path_for_url(&format!("{url}#section")).as_deref(),
            Some(page.as_path())
        );

        let mut state = BrowserState::new();
        let notify: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        state.navigate(&url, Some(&directory), notify);
        assert_eq!(state.title.as_deref(), Some("Escaped"));
        assert_eq!(
            state
                .resolve_link("guide.html", Some(&directory))
                .as_deref(),
            Some(file_url(&directory.join("guide.html")).as_str())
        );
        assert_eq!(
            state
                .resolve_link("/guide.html", Some(&directory))
                .as_deref(),
            Some(file_url(&directory.join("guide.html")).as_str())
        );
        assert_eq!(state.resolve_link("#section", Some(&directory)), None);

        std::fs::remove_dir_all(directory).expect("remove temporary browser directory");
    }

    #[test]
    fn late_results_do_not_overwrite_address_text_the_user_changed() {
        let mut state = BrowserState::new();
        state.address.replace_text("https://slow.example");
        state.pending_address = Some("https://slow.example".to_owned());
        state.loading = true;
        state.address.replace_text("https://example.org/typing");
        apply_result(
            &mut state,
            BrowserResult {
                sequence: 1,
                url: "https://slow.example/".to_owned(),
                title: Some("Slow".to_owned()),
                markdown: "ok".to_owned(),
                error: None,
            },
        );
        assert_eq!(state.address.text, "https://example.org/typing");
        assert_eq!(state.title.as_deref(), Some("Slow"));

        let mut state = BrowserState::new();
        state.address.replace_text("https://slow.example");
        state.pending_address = Some("https://slow.example".to_owned());
        state.loading = true;
        apply_result(
            &mut state,
            BrowserResult {
                sequence: 1,
                url: "https://slow.example/".to_owned(),
                title: None,
                markdown: String::new(),
                error: None,
            },
        );
        assert_eq!(state.address.text, "https://slow.example/");
    }

    #[test]
    fn selecting_and_clearing_the_address_replaces_the_previous_destination() {
        let mut state = BrowserState::new();
        state.url = Some("file:///tmp/README.md".to_owned());
        state.address.replace_text("file:///tmp/README.md");
        state.address.set_caret(4);
        state.address_follows_url = true;
        state.synced_address = Some("file:///tmp/README.md".to_owned());

        state.select_all_address();
        assert_eq!(state.address.range(), (0, state.address.text.len()));
        state.address.insert("http://localhost:8765/index.html");
        assert_eq!(state.address.text, "http://localhost:8765/index.html");

        state.clear_address();
        assert!(state.address.text.is_empty());
        assert_eq!(state.address.range(), (0, 0));
        assert!(!state.address_follows_url);
        assert_eq!(state.url.as_deref(), Some("file:///tmp/README.md"));
        assert_eq!(state.external_target(), Some("file:///tmp/README.md"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn native_snapshot_keeps_following_redirects_until_the_user_edits_the_address() {
        let mut state = BrowserState::new();
        state.native_started = true;
        state.address_follows_url = true;
        state.address.replace_text("https://short.example/");
        state.synced_address = Some("https://short.example/".to_owned());
        state.pending_address = Some("https://short.example/".to_owned());
        state.loading = true;

        let changed = state.apply_native_snapshot(native::Snapshot {
            url: Some("https://final.example/landing".to_owned()),
            title: Some("Landing".to_owned()),
            loading: true,
            can_back: false,
            can_forward: false,
        });
        assert!(changed);
        assert_eq!(state.address.text, "https://final.example/landing");
        assert_eq!(state.url.as_deref(), Some("https://final.example/landing"));
        assert!(state.address_follows_url);

        let changed = state.apply_native_snapshot(native::Snapshot {
            url: Some("https://final.example/landing".to_owned()),
            title: Some("Landing".to_owned()),
            loading: false,
            can_back: false,
            can_forward: false,
        });
        assert!(changed);
        assert!(state.pending_address.is_none());
        assert!(!state.loading);
        assert!(state.address_follows_url);
        assert_eq!(state.address.text, "https://final.example/landing");

        let changed = state.apply_native_snapshot(native::Snapshot {
            url: Some("https://final.example/next".to_owned()),
            title: Some("Next".to_owned()),
            loading: false,
            can_back: true,
            can_forward: false,
        });
        assert!(changed);
        assert_eq!(state.address.text, "https://final.example/next");
        assert_eq!(state.url.as_deref(), Some("https://final.example/next"));
        assert!(state.can_back());

        state.address.replace_text("https://typed.example/");
        let changed = state.apply_native_snapshot(native::Snapshot {
            url: Some("https://final.example/other".to_owned()),
            title: Some("Other".to_owned()),
            loading: false,
            can_back: true,
            can_forward: false,
        });
        assert!(changed);
        assert_eq!(state.address.text, "https://typed.example/");
        assert!(!state.address_follows_url);
        assert_eq!(state.url.as_deref(), Some("https://final.example/other"));
    }

    #[test]
    fn html_tables_become_markdown_tables() {
        let (_, markdown) = html_to_reader(
            "<html><body><table><tr><th>功能</th><th>状态</th></tr><tr><td>渲染 | 测试</td><td><strong>OK</strong></td></tr></table></body></html>",
        );
        assert!(markdown.contains("| 功能 | 状态 |"));
        assert!(markdown.contains("| --- | --- |"));
        assert!(markdown.contains("| 渲染 \\| 测试 | **OK** |"));
    }

    #[test]
    fn fetches_pages_over_http_with_browser_headers() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local test server");
        let address = listener.local_addr().expect("local test address");
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept test request");
            let mut reader = BufReader::new(stream.try_clone().expect("clone test stream"));
            let mut request = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                request.push_str(&line);
            }
            let body = "<!doctype html><html><head><title>Local Page</title></head><body><h1>Hello</h1><p>Body</p></body></html>";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let mut stream = stream;
            let _ = stream.write_all(response.as_bytes());
            request
        });

        let result = fetch_page(1, &format!("http://{address}/page"));
        let request = server.join().expect("test server thread");
        let request = request.to_ascii_lowercase();
        assert!(request.contains("user-agent:"));
        assert!(request.contains("accept:"));
        assert!(result.error.is_none());
        assert_eq!(result.title.as_deref(), Some("Local Page"));
        assert!(result.markdown.contains("# Hello"));
        assert!(result.markdown.contains("Body"));
    }

    #[test]
    fn local_navigation_tracks_back_forward_and_drops_the_forward_branch() {
        let directory = temporary_page_dir("history");
        for name in ["one.html", "two.html", "three.html"] {
            std::fs::write(
                directory.join(name),
                format!("<!doctype html><title>{name}</title><h1>{name}</h1>"),
            )
            .expect("write local browser page");
        }
        let notify: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        let mut state = BrowserState::new();

        state.navigate("one.html", Some(&directory), notify.clone());
        assert_eq!(state.title.as_deref(), Some("one.html"));
        assert!(!state.can_back());

        state.navigate("two.html", Some(&directory), notify.clone());
        assert!(state.can_back());
        state.back(Some(&directory), notify.clone());
        assert_eq!(state.title.as_deref(), Some("one.html"));
        assert!(state.can_forward());

        state.forward(Some(&directory), notify.clone());
        assert_eq!(state.title.as_deref(), Some("two.html"));
        state.back(Some(&directory), notify.clone());
        state.navigate("three.html", Some(&directory), notify);
        assert_eq!(state.title.as_deref(), Some("three.html"));
        assert!(state.can_back());
        assert!(!state.can_forward());

        std::fs::remove_dir_all(directory).expect("remove temporary browser directory");
    }

    #[test]
    fn local_markdown_and_source_files_use_the_reader_instead_of_web_kit() {
        assert!(prefer_reader_local_file(Path::new("README.md")));
        assert!(prefer_reader_local_file(Path::new("src/main.rs")));
        assert!(prefer_reader_local_file(Path::new("page.txt")));
        assert!(!prefer_reader_local_file(Path::new("preview.html")));
        assert!(!prefer_reader_local_file(Path::new("image.png")));
        assert!(!prefer_reader_local_file(Path::new("manual.pdf")));
    }
}
