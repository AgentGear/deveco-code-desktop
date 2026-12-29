use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use rune::Tx;

use super::{App, WorkspaceMode};

const HELPER_SOURCE: &str = include_str!("../../../../packaging/voice-helper.swift");
const VOICE_INFO_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>zh_CN</string>
    <key>CFBundleDisplayName</key>
    <string>DevEco Code Desktop 语音</string>
    <key>CFBundleExecutable</key>
    <string>deveco-voice-helper</string>
    <key>CFBundleIdentifier</key>
    <string>com.deveco.code.desktop.voice</string>
    <key>CFBundleName</key>
    <string>DevEco Code Desktop Voice</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>0.0.1</string>
    <key>CFBundleVersion</key>
    <string>1</string>
    <key>LSBackgroundOnly</key>
    <true/>
    <key>NSMicrophoneUsageDescription</key>
    <string>DevEco Code Desktop 使用麦克风将你的语音转换为输入框文字。</string>
    <key>NSSpeechRecognitionUsageDescription</key>
    <string>DevEco Code Desktop 使用语音识别把你的语音转换为输入框文字。</string>
</dict>
</plist>
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VoicePhase {
    Idle,
    Starting,
    Listening,
    Finishing,
}

impl VoicePhase {
    pub(super) fn is_active(self) -> bool {
        !matches!(self, Self::Idle)
    }
}

enum VoiceOutput {
    Line(String),
    Closed,
}

pub(super) struct VoiceInput {
    phase: VoicePhase,
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    lines: Option<Receiver<VoiceOutput>>,
    prefix: String,
    suffix: String,
    separator: &'static str,
    transcript: String,
    composed: String,
    replace_start: usize,
    replace_end: usize,
    detached: bool,
    stop_deadline: Option<Instant>,
}

impl Default for VoiceInput {
    fn default() -> Self {
        Self {
            phase: VoicePhase::Idle,
            child: None,
            stdin: None,
            lines: None,
            prefix: String::new(),
            suffix: String::new(),
            separator: "",
            transcript: String::new(),
            composed: String::new(),
            replace_start: 0,
            replace_end: 0,
            detached: false,
            stop_deadline: None,
        }
    }
}

impl VoiceInput {
    pub(super) fn phase(&self) -> VoicePhase {
        self.phase
    }

    pub(super) fn is_active(&self) -> bool {
        self.phase.is_active()
    }

    #[cfg(debug_assertions)]
    pub(super) fn debug_set_phase(&mut self, phase: VoicePhase) {
        self.phase = phase;
    }

    fn begin(&mut self, text: &str, caret: usize) {
        self.reset();
        self.prefix = text[..caret].to_owned();
        self.suffix = text[caret..].to_owned();
        self.separator = if self.prefix.is_empty()
            || self
                .prefix
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace)
        {
            ""
        } else {
            " "
        };
        self.composed = text.to_owned();
        self.replace_start = caret;
        self.replace_end = caret;
        self.phase = VoicePhase::Starting;
    }

    fn reset(&mut self) {
        self.phase = VoicePhase::Idle;
        self.prefix.clear();
        self.suffix.clear();
        self.separator = "";
        self.transcript.clear();
        self.composed.clear();
        self.replace_start = 0;
        self.replace_end = 0;
        self.detached = false;
        self.stop_deadline = None;
    }

    fn apply_transcript(&mut self, text: &str) -> Option<(String, usize)> {
        if self.detached {
            return None;
        }
        let transcript = text.trim().to_owned();
        if transcript == self.transcript {
            return None;
        }
        let inserted = format!("{}{}", self.separator, transcript);
        let mut next = String::with_capacity(
            self.composed.len() - (self.replace_end - self.replace_start) + inserted.len(),
        );
        next.push_str(&self.composed[..self.replace_start]);
        next.push_str(&inserted);
        next.push_str(&self.composed[self.replace_end..]);
        let caret = self.replace_start + inserted.len();
        self.replace_end = caret;
        self.transcript = transcript;
        self.composed = next.clone();
        Some((next, caret))
    }

    fn request_stop(&mut self) {
        if !self.is_active() {
            return;
        }
        if let Some(stdin) = self.stdin.as_mut() {
            let _ = stdin.write_all(b"stop\n");
            let _ = stdin.flush();
        }
        self.stdin = None;
        self.phase = VoicePhase::Finishing;
        self.stop_deadline = Some(Instant::now() + Duration::from_secs(3));
    }

    fn cancel(&mut self) {
        if let Some(stdin) = self.stdin.as_mut() {
            let _ = stdin.write_all(b"cancel\n");
            let _ = stdin.flush();
        }
        self.stdin = None;
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.child = None;
        self.lines = None;
        self.reset();
    }

    fn cleanup(&mut self) -> Option<std::process::ExitStatus> {
        let mut status = None;
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(Some(exit)) => status = Some(exit),
                Ok(None) => {
                    let _ = child.kill();
                    status = child.wait().ok();
                }
                Err(_) => status = child.wait().ok(),
            }
        }
        self.child = None;
        self.stdin = None;
        self.lines = None;
        self.reset();
        status
    }

    fn next_output(&mut self) -> Option<VoiceOutput> {
        self.lines.as_ref()?.try_recv().ok()
    }
}

fn clamp_char_boundary(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn source_hash(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn voice_cache_dir() -> Result<PathBuf, String> {
    if let Some(home) = std::env::var_os("HOME") {
        let path = PathBuf::from(home)
            .join("Library")
            .join("Caches")
            .join("com.deveco.code.desktop")
            .join("voice");
        if fs::create_dir_all(&path).is_ok() {
            return Ok(path);
        }
    }
    let path = std::env::temp_dir().join("deveco-code-desktop-voice");
    fs::create_dir_all(&path).map_err(|error| format!("无法创建语音组件缓存目录：{error}"))?;
    Ok(path)
}

fn compile_voice_helper() -> Result<PathBuf, String> {
    let mut hasher_input = HELPER_SOURCE.as_bytes().to_vec();
    hasher_input.extend_from_slice(VOICE_INFO_PLIST.as_bytes());
    let hash = source_hash(&hasher_input);
    let cache = voice_cache_dir()?;
    let bundle = cache.join(format!("DevEcoVoice-{hash:016x}.app"));
    let macos_dir = bundle.join("Contents").join("MacOS");
    let info_plist = bundle.join("Contents").join("Info.plist");
    let helper = macos_dir.join("deveco-voice-helper");
    if helper.is_file() && info_plist.is_file() {
        return Ok(helper);
    }
    fs::create_dir_all(&macos_dir).map_err(|error| format!("无法创建语音组件目录：{error}"))?;
    fs::write(&info_plist, VOICE_INFO_PLIST)
        .map_err(|error| format!("无法写入语音组件 Info.plist：{error}"))?;
    let source_path = cache.join(format!("voice-helper-{hash:016x}.swift"));
    fs::write(&source_path, HELPER_SOURCE)
        .map_err(|error| format!("无法写入语音组件源码：{error}"))?;
    let output = Command::new("swiftc")
        .args([
            "-O",
            "-swift-version",
            "5",
            "-framework",
            "Speech",
            "-framework",
            "AVFoundation",
            "-framework",
            "Foundation",
        ])
        .arg(&source_path)
        .arg("-o")
        .arg(&helper)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| {
            format!("无法调用 Swift 编译器（需要 Xcode Command Line Tools）来构建语音组件：{error}")
        })?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "语音组件编译失败：{}",
            detail.trim().lines().take(2).collect::<Vec<_>>().join(" ")
        ));
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("codesign")
            .args(["--force", "--deep", "--sign", "-"])
            .arg(&bundle)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    Ok(helper)
}

fn voice_helper_path() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("DEVECO_RUNE_VOICE_HELPER") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Ok(path);
        }
        return Err(format!(
            "DEVECO_RUNE_VOICE_HELPER 指向的文件不存在：{}",
            path.display()
        ));
    }
    if let Ok(executable) = std::env::current_exe()
        && let Some(directory) = executable.parent()
    {
        let candidates = [
            directory
                .join("..")
                .join("Resources")
                .join("DevEcoVoice.app")
                .join("Contents")
                .join("MacOS")
                .join("deveco-voice-helper"),
            directory
                .join("..")
                .join("Resources")
                .join("deveco-voice-helper"),
            directory
                .join("DevEcoVoice.app")
                .join("Contents")
                .join("MacOS")
                .join("deveco-voice-helper"),
        ];
        for candidate in candidates {
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    compile_voice_helper()
}

impl App {
    pub(super) fn voice_supported() -> bool {
        cfg!(target_os = "macos")
    }

    pub(super) fn voice_phase(&self) -> VoicePhase {
        self.voice.phase()
    }

    pub(super) fn toggle_voice_input(&mut self, tx: &mut Tx) {
        if self.voice.is_active() {
            self.stop_voice_input(tx);
        } else {
            self.start_voice_input(tx);
        }
    }

    pub(super) fn start_voice_input(&mut self, tx: &mut Tx) {
        if !Self::voice_supported() {
            self.notice = Some("语音输入目前仅支持 macOS".to_owned());
            return;
        }
        if self.voice.is_active() {
            return;
        }
        let helper = match voice_helper_path() {
            Ok(path) => path,
            Err(message) => {
                self.notice = Some(message);
                return;
            }
        };
        let mut command = Command::new(&helper);
        if let Ok(locale) = std::env::var("DEVECO_RUNE_VOICE_LOCALE")
            && !locale.trim().is_empty()
        {
            command.arg("--locale").arg(locale.trim());
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                self.notice = Some(format!("无法启动语音输入：{error}"));
                return;
            }
        };
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let (sender, receiver) = mpsc::channel();
        if let Some(stdout) = stdout {
            thread::spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines() {
                    let Ok(line) = line else {
                        break;
                    };
                    if sender.send(VoiceOutput::Line(line)).is_err() {
                        break;
                    }
                }
                let _ = sender.send(VoiceOutput::Closed);
            });
        }
        let text = self.agent_prompt.text.clone();
        let caret = clamp_char_boundary(&text, self.agent_prompt.focus);
        self.voice.begin(&text, caret);
        self.voice.child = Some(child);
        self.voice.stdin = stdin;
        self.voice.lines = Some(receiver);
        self.notice = Some("正在启动语音输入…".to_owned());
        tx.wake_after(Duration::from_millis(40));
    }

    pub(super) fn stop_voice_input(&mut self, tx: &mut Tx) {
        if !self.voice.is_active() {
            return;
        }
        self.voice.request_stop();
        self.notice = Some("正在结束语音输入…".to_owned());
        tx.wake_after(Duration::from_millis(40));
    }

    pub(super) fn cancel_voice_input(&mut self) {
        if self.voice.is_active() {
            self.voice.cancel();
        }
    }

    fn finish_voice_input(&mut self, tx: &mut Tx) {
        let error_notice = self
            .notice
            .as_deref()
            .is_some_and(|notice| notice.starts_with("语音输入失败"));
        let had_transcript = !self.voice.transcript.is_empty();
        let status = self.voice.cleanup();
        if !error_notice {
            self.notice = Some(if had_transcript {
                "语音输入完成".to_owned()
            } else if status.is_some_and(|status| !status.success()) {
                "语音输入组件异常退出，请检查麦克风与语音识别权限".to_owned()
            } else {
                "没有识别到语音内容".to_owned()
            });
        }
        if had_transcript && self.workspace_mode == WorkspaceMode::Ai {
            tx.focus("ai-prompt", true);
        }
        tx.animated();
    }

    pub(super) fn poll_voice(&mut self, tx: &mut Tx) -> bool {
        if !self.voice.is_active() {
            return false;
        }
        if !self.voice.detached && self.agent_prompt.text != self.voice.composed {
            self.voice.cancel();
            self.notice = Some("输入内容已修改，已停止语音输入".to_owned());
            return true;
        }
        let mut changed = false;
        let mut closed = false;
        while let Some(output) = self.voice.next_output() {
            match output {
                VoiceOutput::Line(line) => {
                    let (line_changed, finished) = self.apply_voice_line(&line, tx);
                    changed |= line_changed;
                    if finished {
                        return true;
                    }
                }
                VoiceOutput::Closed => {
                    closed = true;
                    break;
                }
            }
        }
        if closed {
            self.finish_voice_input(tx);
            return true;
        }
        if self.voice.is_active() {
            let timed_out = self
                .voice
                .stop_deadline
                .is_some_and(|deadline| Instant::now() >= deadline);
            if timed_out {
                self.finish_voice_input(tx);
                return true;
            }
            tx.wake_after(Duration::from_millis(40));
        }
        changed
    }

    fn apply_voice_line(&mut self, line: &str, tx: &mut Tx) -> (bool, bool) {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            return (false, false);
        };
        match value.get("event").and_then(serde_json::Value::as_str) {
            Some("status") => {
                if value.get("state").and_then(serde_json::Value::as_str) == Some("listening")
                    && self.voice.phase != VoicePhase::Listening
                {
                    self.voice.phase = VoicePhase::Listening;
                    self.notice = Some("正在聆听，点击麦克风或按 Esc 结束语音输入".to_owned());
                    return (true, false);
                }
                (false, false)
            }
            Some("partial") | Some("final") => {
                let is_final =
                    value.get("event").and_then(serde_json::Value::as_str) == Some("final");
                let mut changed = false;
                if let Some(text) = value.get("text").and_then(serde_json::Value::as_str)
                    && let Some((next, caret)) = self.voice.apply_transcript(text)
                {
                    self.agent_prompt.replace_text(next);
                    self.agent_prompt.set_caret(caret);
                    self.reset_ai_prompt_history();
                    self.sync_ai_commands();
                    self.sync_ai_mentions();
                    changed = true;
                }
                if is_final {
                    self.finish_voice_input(tx);
                    return (true, true);
                }
                (changed, false)
            }
            Some("error") => {
                let message = value
                    .get("message")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("未知错误");
                self.notice = Some(if message == "没有识别到语音内容" {
                    message.to_owned()
                } else {
                    format!("语音输入失败：{message}")
                });
                self.finish_voice_input(tx);
                (true, true)
            }
            _ => (false, false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_appends_at_caret_and_replaces_partial_revisions() {
        let mut voice = VoiceInput::default();
        voice.begin("解释这段", "解释这段".len());
        let (next, caret) = voice.apply_transcript("补充").expect("first partial");
        assert_eq!(next, "解释这段 补充");
        assert_eq!(caret, "解释这段 补充".len());
        let (next, caret) = voice.apply_transcript("补充一下").expect("revised partial");
        assert_eq!(next, "解释这段 补充一下");
        assert_eq!(caret, "解释这段 补充一下".len());
        assert!(voice.apply_transcript("补充一下").is_none());
    }

    #[test]
    fn transcript_reuses_whitespace_and_preserves_following_text() {
        let mut spaced = VoiceInput::default();
        spaced.begin("你好 ", "你好 ".len());
        let (next, _) = spaced.apply_transcript("世界").expect("append after space");
        assert_eq!(next, "你好 世界");

        let mut empty = VoiceInput::default();
        empty.begin("", 0);
        let (next, _) = empty.apply_transcript("开始").expect("append to empty");
        assert_eq!(next, "开始");

        let mut middle = VoiceInput::default();
        middle.begin("前X", "前".len());
        let (next, caret) = middle.apply_transcript("中间").expect("insert in middle");
        assert_eq!(next, "前 中间X");
        assert_eq!(caret, "前 中间".len());
    }

    #[test]
    fn stop_moves_to_finishing_and_cancel_resets_state() {
        let mut voice = VoiceInput::default();
        voice.begin("abc", 3);
        assert_eq!(voice.phase(), VoicePhase::Starting);
        voice.request_stop();
        assert_eq!(voice.phase(), VoicePhase::Finishing);
        assert!(voice.is_active());
        voice.cancel();
        assert_eq!(voice.phase(), VoicePhase::Idle);
        assert!(!voice.is_active());
        assert!(voice.transcript.is_empty());
    }
}
