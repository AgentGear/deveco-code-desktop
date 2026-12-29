//! `arkts_static_check` — the one-shot ArkTS static checker used by the `ask`
//! agent, ported from upstream `tool/arkts_static_check.ts`.
//!
//! The check runs in a throwaway scratch project so the user's project is
//! never touched. Each question gets a single check; a second call in the
//! same question is refused.

use std::collections::VecDeque;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{Value, json};

use super::{ToolContext, ToolOutcome};

const BUILD_PROFILE: &str = r#"{"app":{"signingConfigs":[],"products":[{"name":"default","compatibleSdkVersion":"5.0.0(12)","runtimeOS":"HarmonyOS"}]},"modules":[{"name":"entry","srcPath":"./"}]}"#;
const CHECK_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_TRACKED_QUESTIONS: usize = 512;
const DRAIN_TIMEOUT: Duration = Duration::from_millis(800);

#[derive(Debug, PartialEq, Eq)]
pub enum CheckResult {
    Ok,
    Errors(Vec<String>),
    Failed(String),
}

struct CheckOutput {
    stdout: String,
    stderr: String,
    exit_code: Option<i32>,
    signal: Option<i32>,
    timed_out: bool,
}

fn used_questions() -> &'static Mutex<VecDeque<String>> {
    static USED: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();
    USED.get_or_init(|| Mutex::new(VecDeque::new()))
}

/// Returns false when this question already used its single check.
fn claim_question_budget(key: &str) -> bool {
    let Ok(mut used) = used_questions().lock() else {
        return true;
    };
    if used.iter().any(|existing| existing == key) {
        return false;
    }
    while used.len() >= MAX_TRACKED_QUESTIONS {
        used.pop_front();
    }
    used.push_back(key.to_owned());
    true
}

fn strip_ansi(text: &str) -> String {
    static ANSI: OnceLock<Regex> = OnceLock::new();
    let pattern = ANSI.get_or_init(|| Regex::new(r"\x1b\[[0-9;]*m").expect("ansi regex"));
    pattern.replace_all(text, "").into_owned()
}

fn diagnostic_pattern() -> &'static Regex {
    static DIAGNOSTIC: OnceLock<Regex> = OnceLock::new();
    DIAGNOSTIC.get_or_init(|| {
        Regex::new(r"(?m)^.*?\.ets:\d+:\d+\s+-\s+(?:error|warning):\s+.+$")
            .expect("diagnostic regex")
    })
}

pub fn parse_check_output(
    stdout: &str,
    stderr: &str,
    exit_code: Option<i32>,
    signal: Option<i32>,
    timed_out: bool,
    timeout: Duration,
) -> CheckResult {
    let stdout = stdout.trim();
    let stderr_clean = strip_ansi(stderr);
    let stderr_clean = stderr_clean.trim();
    let combined = format!("{stdout}\n{stderr_clean}").replace("\r\n", "\n");
    if timed_out {
        return CheckResult::Failed(format!("checker timed out after {}s", timeout.as_secs()));
    }
    if let Some(signal) = signal {
        return CheckResult::Failed(format!("checker terminated by signal {signal}"));
    }
    let Some(exit_code) = exit_code else {
        return CheckResult::Failed(format!("checker timed out after {}s", timeout.as_secs()));
    };
    if exit_code == 0 || combined.contains("No errors found") {
        return CheckResult::Ok;
    }
    let diagnostics: Vec<String> = diagnostic_pattern()
        .find_iter(&combined)
        .map(|matched| matched.as_str().to_owned())
        .collect();
    if diagnostics.is_empty() {
        let message = if !stderr_clean.is_empty() {
            stderr_clean.to_owned()
        } else if !stdout.is_empty() {
            stdout.to_owned()
        } else {
            format!("checker exited with code {exit_code}")
        };
        return CheckResult::Failed(message);
    }
    CheckResult::Errors(diagnostics)
}

fn binary_name() -> String {
    if cfg!(windows) {
        "devecocli.cmd".to_owned()
    } else {
        "devecocli".to_owned()
    }
}

fn stop_checker(child: &mut Child) {
    #[cfg(unix)]
    {
        let pid = child.id();
        let group = format!("-{pid}");
        let _ = Command::new("kill")
            .args(["-TERM", &group])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        std::thread::sleep(Duration::from_millis(200));
        let _ = Command::new("kill")
            .args(["-KILL", &group])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn run_checker(snippet: &Path, scratch: &Path, data_dir: Option<&Path>) -> CheckOutput {
    let mut command = Command::new(binary_name());
    command
        .arg("check")
        .arg("arkts")
        .arg(snippet)
        .arg("--project")
        .arg(scratch)
        .current_dir(scratch)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::dev_env::apply(&mut command, data_dir);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return CheckOutput {
                stdout: String::new(),
                stderr: format!("cannot spawn devecocli: {error}"),
                exit_code: None,
                signal: None,
                timed_out: false,
            };
        }
    };
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let stderr = Arc::new(Mutex::new(Vec::new()));
    let out_buffer = Arc::clone(&stdout);
    let out_handle = child.stdout.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut data = Vec::new();
            let _ = pipe.read_to_end(&mut data);
            if let Ok(mut guard) = out_buffer.lock() {
                *guard = data;
            }
        })
    });
    let err_buffer = Arc::clone(&stderr);
    let err_handle = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut data = Vec::new();
            let _ = pipe.read_to_end(&mut data);
            if let Ok(mut guard) = err_buffer.lock() {
                *guard = data;
            }
        })
    });

    let start = Instant::now();
    let mut timed_out = false;
    let mut exit_code = None;
    #[cfg(unix)]
    let mut signal = None;
    #[cfg(not(unix))]
    let signal = None;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_code = status.code();
                #[cfg(unix)]
                {
                    use std::os::unix::process::ExitStatusExt;
                    signal = status.signal();
                }
                #[cfg(not(unix))]
                {
                    let _ = &status;
                }
                break;
            }
            Ok(None) => {
                if start.elapsed() >= CHECK_TIMEOUT {
                    timed_out = true;
                    stop_checker(&mut child);
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                stop_checker(&mut child);
                break;
            }
        }
    }

    let deadline = Instant::now() + DRAIN_TIMEOUT;
    while Instant::now() < deadline {
        let out_done = out_handle
            .as_ref()
            .is_none_or(|handle| handle.is_finished());
        let err_done = err_handle
            .as_ref()
            .is_none_or(|handle| handle.is_finished());
        if out_done && err_done {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    let stdout_text = stdout
        .lock()
        .map(|guard| String::from_utf8_lossy(&guard).into_owned())
        .unwrap_or_default();
    let stderr_text = stderr
        .lock()
        .map(|guard| String::from_utf8_lossy(&guard).into_owned())
        .unwrap_or_default();
    CheckOutput {
        stdout: stdout_text,
        stderr: stderr_text,
        exit_code,
        signal,
        timed_out,
    }
}

fn safe_segment(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > 64 {
        return None;
    }
    raw.chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
        .then(|| raw.to_owned())
}

fn scratch_dir_for(root: &Path, session_id: &str, call_id: &str) -> PathBuf {
    let session = safe_segment(session_id).unwrap_or_else(|| "session".to_owned());
    let call = safe_segment(call_id).unwrap_or_else(|| "call".to_owned());
    root.join(session).join(call)
}

fn write_scratch(scratch: &Path, code: &str) -> Result<PathBuf, String> {
    fs::create_dir_all(scratch).map_err(|error| format!("cannot create scratch dir: {error}"))?;
    fs::write(scratch.join("build-profile.json5"), BUILD_PROFILE)
        .map_err(|error| format!("cannot write build-profile.json5: {error}"))?;
    let snippet = scratch.join("snippet.ets");
    fs::write(&snippet, code).map_err(|error| format!("cannot write snippet.ets: {error}"))?;
    Ok(snippet)
}

fn outcome(title: &str, output: String, metadata: Value) -> ToolOutcome {
    ToolOutcome {
        title: title.to_owned(),
        output,
        metadata,
    }
}

pub fn execute(input: &Value, context: &ToolContext<'_>) -> Result<ToolOutcome, String> {
    let code = input["code"]
        .as_str()
        .filter(|code| !code.trim().is_empty())
        .ok_or_else(|| "code is required".to_owned())?;

    let last_user = context
        .last_user_message_id
        .filter(|id| !id.is_empty())
        .unwrap_or("unknown");
    let question_key = format!("{}:{last_user}", context.session_id);
    if !claim_question_budget(&question_key) {
        return Ok(outcome(
            "ArkTS check already used for this question",
            "arkts_static_check was already called for this question. Emit the fixed code block as planned; do not call this tool again.".to_owned(),
            json!({ "ok": false, "errorCount": 0, "failed": false, "skipped": true }),
        ));
    }

    let data_dir = context
        .state
        .map(|state| state.config().data_dir.clone())
        .unwrap_or_else(|| std::env::temp_dir().join("deveco-code"));
    let root = data_dir.join("tmp").join("ask-check");
    let call_id = crate::ids::next_id("call");
    let scratch = scratch_dir_for(&root, context.session_id, &call_id);

    let result = match write_scratch(&scratch, code) {
        Ok(snippet) => {
            let output = run_checker(&snippet, &scratch, Some(&data_dir));
            parse_check_output(
                &output.stdout,
                &output.stderr,
                output.exit_code,
                output.signal,
                output.timed_out,
                CHECK_TIMEOUT,
            )
        }
        Err(error) => CheckResult::Failed(error),
    };
    let _ = fs::remove_dir_all(&scratch);

    match result {
        CheckResult::Ok => Ok(outcome(
            "ArkTS check passed",
            "ArkTS check passed: no static errors in the code block. Emit it as planned."
                .to_owned(),
            json!({ "ok": true, "errorCount": 0, "failed": false, "skipped": false }),
        )),
        CheckResult::Errors(diagnostics) => Ok(outcome(
            "ArkTS check found errors",
            format!(
                "ArkTS check found {} error(s):\n{}\nFix these in the code block you emit. Do not call arkts_static_check again.",
                diagnostics.len(),
                diagnostics.join("\n")
            ),
            json!({
                "ok": false,
                "errorCount": diagnostics.len(),
                "failed": false,
                "skipped": false,
            }),
        )),
        CheckResult::Failed(stderr) => {
            let reason = if stderr.trim().is_empty() {
                "unknown error"
            } else {
                stderr.trim()
            };
            Ok(outcome(
                "ArkTS check failed to run",
                format!("The ArkTS checker failed to run ({reason}). Proceed without the check."),
                json!({ "ok": false, "errorCount": 0, "failed": true, "skipped": false }),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_checker_output_like_upstream() {
        assert_eq!(
            parse_check_output("", "", Some(0), None, false, CHECK_TIMEOUT),
            CheckResult::Ok
        );
        assert_eq!(
            parse_check_output("No errors found\n", "", Some(1), None, false, CHECK_TIMEOUT),
            CheckResult::Ok
        );
        let stderr = "\x1b[31msnippet.ets:3:7 - error: Cannot find name 'Foo'.\x1b[0m\nsnippet.ets:9:1 - warning: unused import\n";
        match parse_check_output("", stderr, Some(2), None, false, CHECK_TIMEOUT) {
            CheckResult::Errors(diagnostics) => {
                assert_eq!(diagnostics.len(), 2);
                assert!(diagnostics[0].contains("snippet.ets:3:7 - error"));
                assert!(diagnostics[1].contains("warning"));
            }
            other => panic!("expected diagnostics, got {other:?}"),
        }
        match parse_check_output("", "", Some(1), None, false, CHECK_TIMEOUT) {
            CheckResult::Failed(message) => assert!(message.contains("exited with code 1")),
            other => panic!("expected failure, got {other:?}"),
        }
        match parse_check_output("No errors found", "", None, None, true, CHECK_TIMEOUT) {
            CheckResult::Failed(message) => assert!(message.contains("timed out")),
            other => panic!("expected timeout failure, got {other:?}"),
        }
    }

    #[test]
    fn one_shot_budget_allows_single_check_per_question() {
        let key = format!("budget-test-{}", crate::ids::now_ms());
        assert!(claim_question_budget(&key));
        assert!(!claim_question_budget(&key));
        assert!(claim_question_budget(&format!("{key}-other")));
    }

    #[test]
    fn scratch_paths_stay_inside_root() {
        let root = Path::new("/tmp/ask-check");
        let safe = scratch_dir_for(root, "ses_1", "call_2");
        assert!(safe.starts_with(root));
        let unsafe_path = scratch_dir_for(root, "../../etc", "a/b");
        assert!(unsafe_path.starts_with(root));
        assert!(!unsafe_path.to_string_lossy().contains(".."));
    }
}
