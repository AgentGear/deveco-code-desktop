use std::path::{Component, Path, PathBuf};

use deveco_agent::{AgentPermissionRule, normalize_agent_mode};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub(super) enum PermissionPolicy {
    #[default]
    RequestApproval,
    SmartApproval,
    FullAccess,
}

impl PermissionPolicy {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::RequestApproval => "请求批准",
            Self::SmartApproval => "帮我批准",
            Self::FullAccess => "完全访问",
        }
    }

    pub(super) fn description(self) -> &'static str {
        match self {
            Self::RequestApproval => "执行命令、编辑文件或访问网络时始终询问",
            Self::SmartApproval => "仅对检测到的风险操作请求批准",
            Self::FullAccess => "可不受限制地访问互联网和你电脑上的任何文件",
        }
    }

    pub(super) fn key_suffix(self) -> &'static str {
        match self {
            Self::RequestApproval => "request",
            Self::SmartApproval => "smart",
            Self::FullAccess => "full",
        }
    }
}

impl From<String> for PermissionPolicy {
    fn from(value: String) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "smart_approval" | "smart" | "auto" => Self::SmartApproval,
            "full_access" | "full" | "unrestricted" => Self::FullAccess,
            _ => Self::RequestApproval,
        }
    }
}

impl From<PermissionPolicy> for String {
    fn from(policy: PermissionPolicy) -> Self {
        match policy {
            PermissionPolicy::RequestApproval => "request_approval",
            PermissionPolicy::SmartApproval => "smart_approval",
            PermissionPolicy::FullAccess => "full_access",
        }
        .to_owned()
    }
}

pub(super) fn permission_policy_from_command_arg(value: &str) -> Option<PermissionPolicy> {
    match value.trim().to_ascii_lowercase().as_str() {
        "request" | "ask" | "request_approval" | "请求批准" | "每次询问" => {
            Some(PermissionPolicy::RequestApproval)
        }
        "smart" | "auto" | "smart_approval" | "帮我批准" | "智能批准" => {
            Some(PermissionPolicy::SmartApproval)
        }
        "full" | "unrestricted" | "full_access" | "完全访问" | "完全访问权限" => {
            Some(PermissionPolicy::FullAccess)
        }
        _ => None,
    }
}

pub(super) fn permission_policy_rules(
    policy: PermissionPolicy,
    agent_mode: &str,
) -> Vec<AgentPermissionRule> {
    let mode = normalize_agent_mode(agent_mode);
    let plan_mode = mode.eq_ignore_ascii_case("plan");
    let ask_mode = mode.eq_ignore_ascii_case("ask");
    let mut rules = Vec::new();
    match policy {
        PermissionPolicy::RequestApproval | PermissionPolicy::SmartApproval => {
            let permissions: &[&str] = if ask_mode {
                &["external_directory", "websearch"]
            } else {
                &["bash", "external_directory", "webfetch", "websearch"]
            };
            for permission in permissions {
                rules.push(AgentPermissionRule::ask(permission, "*"));
            }
            if !plan_mode && !ask_mode {
                rules.push(AgentPermissionRule::ask("edit", "*"));
            }
        }
        PermissionPolicy::FullAccess => {
            let permissions: &[&str] = if ask_mode {
                &["external_directory", "websearch"]
            } else {
                &[
                    "bash",
                    "external_directory",
                    "webfetch",
                    "websearch",
                    "read",
                    "glob",
                    "grep",
                    "list",
                    "skill",
                    "lsp",
                    "todowrite",
                    "mcp",
                    "doom_loop",
                    "compare_images",
                    "recognize_ui_components",
                    "ux_truncation_check",
                    "arkts_static_check",
                    "task",
                    "switch_cwd",
                    "debug_exit",
                ]
            };
            for permission in permissions {
                rules.push(AgentPermissionRule::allow(permission, "*"));
            }
            if !plan_mode && !ask_mode {
                rules.push(AgentPermissionRule::allow("edit", "*"));
            }
        }
    }
    rules
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PermissionDecision {
    Ask,
    AutoApprove,
}

pub(super) fn permission_policy_decision(
    policy: PermissionPolicy,
    permission: &str,
    patterns: &[String],
    preview: Option<&str>,
    workspace_root: Option<&str>,
) -> PermissionDecision {
    match policy {
        PermissionPolicy::RequestApproval => PermissionDecision::Ask,
        PermissionPolicy::FullAccess => PermissionDecision::AutoApprove,
        PermissionPolicy::SmartApproval => {
            if permission_request_is_risky(permission, patterns, preview, workspace_root) {
                PermissionDecision::Ask
            } else {
                PermissionDecision::AutoApprove
            }
        }
    }
}

/// Mode-aware permission decision used before auto-approving a service request.
///
/// Ask answers questions read-only and Plan only writes its own plan document,
/// so even a permissive approval policy must not auto-approve edits, shell
/// commands or page fetches raised inside those modes.
pub(super) fn permission_policy_decision_for_mode(
    policy: PermissionPolicy,
    agent_mode: &str,
    permission: &str,
    patterns: &[String],
    preview: Option<&str>,
    workspace_root: Option<&str>,
) -> PermissionDecision {
    let decision =
        permission_policy_decision(policy, permission, patterns, preview, workspace_root);
    if decision == PermissionDecision::AutoApprove
        && permission_blocked_by_read_only_mode(agent_mode, permission)
    {
        return PermissionDecision::Ask;
    }
    decision
}

fn permission_blocked_by_read_only_mode(agent_mode: &str, permission: &str) -> bool {
    let mode = normalize_agent_mode(agent_mode);
    let name = normalize_name(permission);
    if mode.eq_ignore_ascii_case("ask") {
        return is_workspace_edit_permission(&name)
            || is_command_permission(&name)
            || is_fetch_permission(&name);
    }
    if mode.eq_ignore_ascii_case("plan") {
        return is_workspace_edit_permission(&name);
    }
    false
}

pub(super) fn permission_request_is_risky(
    permission: &str,
    patterns: &[String],
    preview: Option<&str>,
    workspace_root: Option<&str>,
) -> bool {
    let name = normalize_name(permission);
    let resources = patterns
        .iter()
        .map(|pattern| pattern.trim())
        .filter(|pattern| !pattern.is_empty())
        .collect::<Vec<_>>();
    if is_always_risky_permission(&name) {
        return true;
    }
    if is_command_permission(&name) {
        let commands = if resources.is_empty() {
            preview
                .into_iter()
                .map(str::trim)
                .filter(|command| !command.is_empty())
                .collect::<Vec<_>>()
        } else {
            resources
        };
        return commands.is_empty()
            || commands
                .iter()
                .any(|command| command_is_risky(command, workspace_root));
    }
    if is_read_only_permission(&name) {
        return resources.iter().any(|resource| {
            resource_is_external(resource, workspace_root) || resource_is_sensitive_env(resource)
        });
    }
    if is_workspace_edit_permission(&name) {
        return resources.is_empty()
            || resources
                .iter()
                .any(|resource| resource_is_external(resource, workspace_root));
    }
    true
}

fn normalize_name(value: &str) -> String {
    value.trim().to_ascii_lowercase().replace('-', "_")
}

fn is_command_permission(name: &str) -> bool {
    matches!(
        name,
        "bash" | "shell" | "exec" | "execute" | "command" | "run_command" | "terminal"
    ) || name.contains("shell")
        || name.contains("command")
}

fn is_always_risky_permission(name: &str) -> bool {
    [
        "web",
        "fetch",
        "http",
        "network",
        "browser",
        "download",
        "upload",
        "external",
        "mcp",
        "delete",
        "remove",
        "destroy",
        "chmod",
        "chown",
        "privilege",
        "sudo",
        "publish",
        "deploy",
        "install",
    ]
    .iter()
    .any(|keyword| name.contains(keyword))
}

fn is_read_only_permission(name: &str) -> bool {
    matches!(
        name,
        "read"
            | "read_file"
            | "read_files"
            | "view"
            | "view_file"
            | "list"
            | "list_files"
            | "ls"
            | "glob"
            | "grep"
            | "search"
            | "find"
            | "find_files"
            | "stat"
            | "inspect"
            | "code_search"
            | "skill"
            | "arkts_static_check"
    )
}

fn is_workspace_edit_permission(name: &str) -> bool {
    matches!(
        name,
        "edit"
            | "edit_file"
            | "write"
            | "write_file"
            | "patch"
            | "apply_patch"
            | "create"
            | "create_file"
            | "modify_file"
            | "file_edit"
            | "replace_file"
    )
}

fn is_fetch_permission(name: &str) -> bool {
    matches!(
        name,
        "webfetch" | "web_fetch" | "fetch" | "http" | "http_request" | "browser" | "download"
    )
}

fn resource_is_external(resource: &str, workspace_root: Option<&str>) -> bool {
    let resource = resource
        .trim()
        .trim_matches(|character| matches!(character, '"' | '\'' | '`'));
    if resource.is_empty() || matches!(resource, "*" | "**") {
        return false;
    }
    if resource.starts_with('~') || resource.starts_with('$') || resource.contains("://") {
        return true;
    }
    let path = comparable_absolute_path(Path::new(resource));
    if path.is_absolute() {
        let Some(root) = workspace_root
            .map(str::trim)
            .filter(|root| !root.is_empty())
            .map(Path::new)
            .map(comparable_absolute_path)
        else {
            return true;
        };
        return !path.starts_with(&root);
    }
    if resource.starts_with("\\\\") || looks_like_windows_absolute_path(resource) {
        return true;
    }
    relative_path_escapes_workspace(&path)
}

fn comparable_absolute_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(text) = path.to_str() {
            if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
                return PathBuf::from(format!(r"\\{rest}"));
            }
            if let Some(rest) = text.strip_prefix(r"\\?\") {
                return PathBuf::from(rest);
            }
        }
    }
    path.to_path_buf()
}

fn resource_is_sensitive_env(resource: &str) -> bool {
    let resource = resource
        .trim()
        .trim_matches(|character| matches!(character, '"' | '\'' | '`'));
    let file = resource
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(resource)
        .to_ascii_lowercase();
    file != ".env.example" && (file == ".env" || file.ends_with(".env") || file.contains(".env."))
}

fn looks_like_windows_absolute_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

fn relative_path_escapes_workspace(path: &Path) -> bool {
    let mut depth = 0i32;
    for component in path.components() {
        match component {
            Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    return true;
                }
            }
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return true,
        }
    }
    false
}

fn command_is_risky(command: &str, workspace_root: Option<&str>) -> bool {
    let command = command.trim();
    if command.is_empty() {
        return true;
    }
    let lower = command.to_ascii_lowercase();
    if lower.contains('`')
        || lower.contains("$(")
        || lower.contains("${")
        || lower.contains('>')
        || lower.contains('<')
        || has_background_ampersand(&lower)
    {
        return true;
    }
    let normalized = lower.replace("&&", ";").replace("||", ";");
    normalized
        .split([';', '|', '\n', '\r'])
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .any(|segment| command_segment_is_risky(segment, workspace_root))
}

fn has_background_ampersand(command: &str) -> bool {
    let bytes = command.as_bytes();
    bytes.iter().enumerate().any(|(index, byte)| {
        *byte == b'&'
            && bytes.get(index.wrapping_sub(1)) != Some(&b'&')
            && bytes.get(index + 1) != Some(&b'&')
    })
}

fn command_segment_is_risky(segment: &str, workspace_root: Option<&str>) -> bool {
    let words = segment.split_whitespace().collect::<Vec<_>>();
    let Some(first) = words.first() else {
        return false;
    };
    if words
        .iter()
        .any(|word| word_is_external_or_network(word, workspace_root))
    {
        return true;
    }
    let base = command_basename(clean_word(first));
    match base {
        "ls" | "pwd" | "cat" | "head" | "tail" | "wc" | "stat" | "file" | "du" | "which"
        | "type" | "echo" | "printf" | "true" | "false" | "rg" | "fd" | "grep" | "diff" | "cmp"
        | "sort" | "uniq" | "cut" | "tr" | "date" | "uname" | "whoami" => false,
        "find" => words.iter().any(|word| {
            matches!(
                *word,
                "-delete"
                    | "-exec"
                    | "-execdir"
                    | "-ok"
                    | "-okdir"
                    | "-fprint"
                    | "-fprint0"
                    | "-fprintf"
                    | "-fls"
            )
        }),
        "git" => !git_command_is_safe(&words[1..]),
        "cargo" => !cargo_command_is_safe(&words[1..]),
        "npm" | "pnpm" | "yarn" | "bun" => !package_manager_command_is_safe(&words[1..]),
        _ => true,
    }
}

fn clean_word(word: &str) -> &str {
    word.trim_matches(|character| matches!(character, '"' | '\'' | '`'))
}

fn command_basename(command: &str) -> &str {
    command
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(command)
        .trim_end_matches(".exe")
}

fn word_is_external_or_network(word: &str, workspace_root: Option<&str>) -> bool {
    let word = clean_word(word);
    if word.is_empty() {
        return false;
    }
    if word.starts_with("http://")
        || word.starts_with("https://")
        || word.starts_with("ftp://")
        || word.starts_with("ssh://")
        || word.starts_with("file://")
        || word.starts_with("ws://")
        || word.starts_with("wss://")
    {
        return true;
    }
    let value = word
        .split_once('=')
        .map_or(word, |(_, value)| clean_word(value));
    if value.is_empty() {
        return false;
    }
    if value.starts_with("http://")
        || value.starts_with("https://")
        || value.starts_with("ftp://")
        || value.starts_with("ssh://")
        || value.starts_with("file://")
        || value.starts_with("ws://")
        || value.starts_with("wss://")
    {
        return true;
    }
    let looks_like_path = value.contains('/')
        || value.contains('\\')
        || value.starts_with('.')
        || value.starts_with('~')
        || value.starts_with('$')
        || looks_like_windows_absolute_path(value)
        || Path::new(value).is_absolute();
    looks_like_path && resource_is_external(value, workspace_root)
}

fn git_command_is_safe(args: &[&str]) -> bool {
    let Some(subcommand) = args.first().map(|argument| clean_word(argument)) else {
        return true;
    };
    match subcommand {
        "status" | "diff" | "log" | "show" | "blame" | "grep" | "ls-files" | "rev-parse"
        | "describe" | "shortlog" | "whatchanged" | "merge-base" | "name-rev" | "check-ignore" => {
            true
        }
        "branch" => !args[1..].iter().any(|argument| {
            matches!(
                *argument,
                "-d" | "-D"
                    | "-m"
                    | "-M"
                    | "-c"
                    | "-C"
                    | "--delete"
                    | "--move"
                    | "--copy"
                    | "--edit-description"
                    | "--set-upstream-to"
                    | "--unset-upstream"
            ) || argument.starts_with("--set-upstream-to=")
        }),
        "tag" => {
            args.len() == 1
                || args[1..].iter().all(|argument| {
                    matches!(
                        *argument,
                        "-l" | "--list"
                            | "-n"
                            | "--contains"
                            | "--points-at"
                            | "--merged"
                            | "--no-merged"
                    ) || argument.starts_with("--format")
                        || argument.starts_with("-n")
                })
        }
        "remote" => {
            args.len() == 1
                || args[1..]
                    .iter()
                    .all(|argument| matches!(*argument, "-v" | "--verbose" | "get-url" | "show"))
        }
        "stash" => args
            .get(1)
            .is_some_and(|argument| matches!(*argument, "list" | "show")),
        "config" => {
            args[1..].iter().any(|argument| {
                matches!(
                    *argument,
                    "--get" | "--get-all" | "--list" | "-l" | "--show-origin" | "--get-regexp"
                )
            }) && !args[1..].iter().any(|argument| {
                matches!(
                    *argument,
                    "--unset" | "--unset-all" | "--add" | "--replace-all" | "-e" | "--edit"
                )
            })
        }
        _ => false,
    }
}

fn cargo_command_is_safe(args: &[&str]) -> bool {
    let Some(subcommand) = args.first().map(|argument| clean_word(argument)) else {
        return false;
    };
    if subcommand.starts_with('+')
        || args
            .iter()
            .any(|argument| *argument == "--config" || argument.starts_with("--config="))
    {
        return false;
    }
    match subcommand {
        "check" | "test" | "build" | "clippy" | "doc" | "bench" | "metadata" | "tree"
        | "version" => true,
        "fmt" => args
            .iter()
            .any(|argument| matches!(*argument, "--check" | "--checkstyle")),
        _ => false,
    }
}

fn package_manager_command_is_safe(args: &[&str]) -> bool {
    let Some(subcommand) = args.first().map(|argument| clean_word(argument)) else {
        return false;
    };
    match subcommand {
        "test" => true,
        "run" | "run-script" => {
            let Some(script) = args.get(1).map(|argument| clean_word(argument)) else {
                return false;
            };
            args.len() == 2
                && matches!(
                    script,
                    "test" | "build" | "lint" | "typecheck" | "type-check" | "check"
                )
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deveco_agent::AgentPermissionAction;

    #[cfg(windows)]
    const ROOT: Option<&str> = Some(r"C:\workspace");
    #[cfg(not(windows))]
    const ROOT: Option<&str> = Some("/workspace");

    #[cfg(windows)]
    const WORKSPACE_FILE: &str = r"C:\workspace\src\main.rs";
    #[cfg(not(windows))]
    const WORKSPACE_FILE: &str = "/workspace/src/main.rs";

    #[cfg(windows)]
    const EXTERNAL_FILE: &str = r"C:\Windows\System32\drivers\etc\hosts";
    #[cfg(not(windows))]
    const EXTERNAL_FILE: &str = "/etc/hosts";

    #[cfg(windows)]
    const EXTERNAL_DIR: &str = r"C:\Windows\Temp";
    #[cfg(not(windows))]
    const EXTERNAL_DIR: &str = "/tmp";

    #[test]
    fn policies_distinguish_request_smart_and_full_access() {
        let patterns = vec!["src/main.rs".to_owned()];
        assert_eq!(
            permission_policy_decision(
                PermissionPolicy::RequestApproval,
                "read",
                &patterns,
                None,
                ROOT
            ),
            PermissionDecision::Ask
        );
        assert_eq!(
            permission_policy_decision(
                PermissionPolicy::SmartApproval,
                "read",
                &patterns,
                None,
                ROOT
            ),
            PermissionDecision::AutoApprove
        );
        assert_eq!(
            permission_policy_decision(
                PermissionPolicy::FullAccess,
                "webfetch",
                &["https://example.com".to_owned()],
                None,
                ROOT
            ),
            PermissionDecision::AutoApprove
        );
    }

    #[test]
    fn smart_approval_allows_workspace_reads_and_edits_but_blocks_external_paths() {
        assert!(!permission_request_is_risky(
            "read",
            &["src/main.rs".to_owned()],
            None,
            ROOT
        ));
        assert!(!permission_request_is_risky(
            "write_file",
            &[WORKSPACE_FILE.to_owned()],
            None,
            ROOT
        ));
        assert!(permission_request_is_risky(
            "write_file",
            &[EXTERNAL_FILE.to_owned()],
            None,
            ROOT
        ));
        assert!(permission_request_is_risky(
            "read",
            &["../../etc/passwd".to_owned()],
            None,
            ROOT
        ));
        assert!(permission_request_is_risky(
            "external_directory",
            &[EXTERNAL_DIR.to_owned()],
            None,
            ROOT
        ));
        assert!(permission_request_is_risky(
            "webfetch",
            &["https://example.com".to_owned()],
            None,
            ROOT
        ));
        assert!(permission_request_is_risky(
            "custom_tool",
            &["src/main.rs".to_owned()],
            None,
            ROOT
        ));
    }

    #[cfg(windows)]
    #[test]
    fn smart_approval_compares_verbatim_workspace_roots_with_plain_absolute_paths() {
        let verbatim_root = Some(r"\\?\C:\workspace");
        assert!(!permission_request_is_risky(
            "write_file",
            &[r"C:\workspace\src\main.rs".to_owned()],
            None,
            verbatim_root
        ));
        assert!(!permission_request_is_risky(
            "write_file",
            &[r"C:\workspace\src\main.rs".to_owned()],
            None,
            Some(r"C:\workspace")
        ));
        assert!(permission_request_is_risky(
            "write_file",
            &[r"C:\elsewhere\main.rs".to_owned()],
            None,
            verbatim_root
        ));
    }

    #[test]
    fn smart_approval_detects_risky_commands_and_keeps_safe_checks_available() {
        for risky in [
            "rm -rf dist",
            "sudo ls",
            "curl https://example.com",
            "git push origin main",
            "git reset --hard",
            "echo hi > /tmp/out",
            "cat ../../.ssh/id_rsa",
            "chmod 777 .",
            "osascript -e 'display dialog'",
            "cargo publish",
            "npm install left-pad",
            "ssh host",
            "find . -delete",
        ] {
            assert!(
                command_is_risky(risky, ROOT),
                "expected risky command: {risky}"
            );
        }
        for safe in [
            "cargo test --workspace",
            "cargo check -p deveco-rune --locked --offline",
            "cargo fmt --check",
            "git status --short",
            "git diff",
            "rg permission packages",
            "ls -la src",
            "find src -name '*.rs'",
            "npm test",
            "npm run build",
        ] {
            assert!(
                !command_is_risky(safe, ROOT),
                "expected safe command: {safe}"
            );
        }
        assert!(permission_request_is_risky(
            "bash",
            &["rm -rf dist".to_owned()],
            None,
            ROOT
        ));
        assert!(permission_request_is_risky(
            "bash",
            &[],
            Some("rm -rf /"),
            ROOT
        ));
        assert!(!permission_request_is_risky(
            "bash",
            &[],
            Some("cargo test"),
            ROOT
        ));
        assert!(permission_request_is_risky(
            "read",
            &[".env".to_owned()],
            None,
            ROOT
        ));
        assert!(!permission_request_is_risky(
            "read",
            &[".env.example".to_owned()],
            None,
            ROOT
        ));
    }

    #[test]
    fn permission_rules_make_approval_policies_effective_on_the_service() {
        for policy in [
            PermissionPolicy::RequestApproval,
            PermissionPolicy::SmartApproval,
        ] {
            let rules = permission_policy_rules(policy, "build");
            for permission in [
                "bash",
                "edit",
                "external_directory",
                "webfetch",
                "websearch",
            ] {
                assert!(
                    rules.iter().any(|rule| {
                        rule.permission == permission
                            && rule.pattern == "*"
                            && rule.action == AgentPermissionAction::Ask
                    }),
                    "missing ask rule for {permission} under {policy:?}"
                );
            }
        }
        let blocks_edit = |rules: &[AgentPermissionRule]| {
            rules.iter().any(|rule| {
                rule.permission == "edit" && rule.action == AgentPermissionAction::Allow
            })
        };
        for policy in [
            PermissionPolicy::RequestApproval,
            PermissionPolicy::SmartApproval,
        ] {
            let rules = permission_policy_rules(policy, "plan");
            assert!(!blocks_edit(&rules));
            assert!(
                rules
                    .iter()
                    .any(|rule| rule.permission == "bash"
                        && rule.action == AgentPermissionAction::Ask)
            );
        }
        let full = permission_policy_rules(PermissionPolicy::FullAccess, "build");
        for permission in [
            "bash",
            "edit",
            "external_directory",
            "webfetch",
            "websearch",
            "read",
        ] {
            assert!(
                full.iter().any(|rule| {
                    rule.permission == permission && rule.action == AgentPermissionAction::Allow
                }),
                "missing allow rule for {permission}"
            );
        }
        let full_plan = permission_policy_rules(PermissionPolicy::FullAccess, "plan");
        assert!(!blocks_edit(&full_plan));
    }

    #[test]
    fn permission_rules_keep_ask_mode_read_only_under_every_policy() {
        for policy in [
            PermissionPolicy::RequestApproval,
            PermissionPolicy::SmartApproval,
            PermissionPolicy::FullAccess,
        ] {
            let rules = permission_policy_rules(policy, "ask");
            assert!(
                !rules
                    .iter()
                    .any(|rule| qualifies_as_mutating(&rule.permission)),
                "Ask mode must not override its edit/bash/webfetch sandbox under {policy:?}"
            );
            assert_eq!(rules.len(), 2);
            for permission in ["external_directory", "websearch"] {
                assert!(rules.iter().any(|rule| {
                    rule.permission == permission
                        && rule.pattern == "*"
                        && rule.action
                            == if policy == PermissionPolicy::FullAccess {
                                AgentPermissionAction::Allow
                            } else {
                                AgentPermissionAction::Ask
                            }
                }));
            }
        }
    }

    fn qualifies_as_mutating(permission: &str) -> bool {
        matches!(permission, "edit" | "bash" | "webfetch")
    }

    #[test]
    fn auto_approval_never_grants_mutations_inside_read_only_modes() {
        let patterns = vec!["src/main.rs".to_owned()];
        for policy in [
            PermissionPolicy::RequestApproval,
            PermissionPolicy::SmartApproval,
            PermissionPolicy::FullAccess,
        ] {
            for permission in ["edit", "write_file", "apply_patch", "bash", "webfetch"] {
                assert_eq!(
                    permission_policy_decision_for_mode(
                        policy, "ask", permission, &patterns, None, ROOT
                    ),
                    PermissionDecision::Ask,
                    "Ask auto-approved {permission} under {policy:?}"
                );
            }
            for permission in ["edit", "write_file", "apply_patch"] {
                assert_eq!(
                    permission_policy_decision_for_mode(
                        policy, "plan", permission, &patterns, None, ROOT
                    ),
                    PermissionDecision::Ask,
                    "Plan auto-approved {permission} under {policy:?}"
                );
            }
        }
        // Ask keeps its built-in web search allowlist; only page fetches stay manual.
        let url = vec!["https://example.com".to_owned()];
        assert_eq!(
            permission_policy_decision_for_mode(
                PermissionPolicy::RequestApproval,
                "ask",
                "websearch",
                &url,
                None,
                ROOT
            ),
            PermissionDecision::Ask
        );
        assert_eq!(
            permission_policy_decision_for_mode(
                PermissionPolicy::FullAccess,
                "ask",
                "websearch",
                &url,
                None,
                ROOT
            ),
            PermissionDecision::AutoApprove
        );
        assert_eq!(
            permission_policy_decision_for_mode(
                PermissionPolicy::FullAccess,
                "plan",
                "plan_write",
                &["plans/design.md".to_owned()],
                None,
                ROOT
            ),
            PermissionDecision::AutoApprove
        );
        // Build keeps the plain policy behaviour.
        assert_eq!(
            permission_policy_decision_for_mode(
                PermissionPolicy::FullAccess,
                "build",
                "edit",
                &patterns,
                None,
                ROOT
            ),
            PermissionDecision::AutoApprove
        );
    }

    #[test]
    fn permission_command_arguments_accept_short_english_and_chinese_forms() {
        assert_eq!(
            permission_policy_from_command_arg("request"),
            Some(PermissionPolicy::RequestApproval)
        );
        assert_eq!(
            permission_policy_from_command_arg("帮我批准"),
            Some(PermissionPolicy::SmartApproval)
        );
        assert_eq!(
            permission_policy_from_command_arg(" FULL "),
            Some(PermissionPolicy::FullAccess)
        );
        assert_eq!(
            permission_policy_from_command_arg("完全访问权限"),
            Some(PermissionPolicy::FullAccess)
        );
        assert_eq!(permission_policy_from_command_arg("unknown"), None);
        assert_eq!(permission_policy_from_command_arg(""), None);
    }
}
