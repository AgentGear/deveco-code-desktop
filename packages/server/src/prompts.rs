//! Prompts restored from the upstream `deveco-code` `deveco-studio` profile
//! plus the `deveco-harness` package (`0.4.0-test.rc2`, develop).
//!
//! Agent prompts (ask/debug/explore/compaction/summary/title) come from
//! `packages/opencode/src/agent/prompt/deveco-studio/`, the model-family
//! base prompts and mode reminders come from
//! `packages/opencode/src/session/prompt/deveco-studio/`, and the HarmonyOS
//! build/plan/dfx prompts, ArkTS rules, codebase routing section and plan
//! tool descriptions come from `@deveco-test/deveco-harness` `prompts/`.

pub const ASK: &str = include_str!("../resources/prompts/agent/ask.txt");
pub const BUILD: &str = include_str!("../resources/prompts/agent/build.txt");
pub const PLAN: &str = include_str!("../resources/prompts/agent/plan.txt");
pub const DEBUG: &str = include_str!("../resources/prompts/agent/debug.txt");
pub const DFX: &str = include_str!("../resources/prompts/agent/dfx.txt");
pub const EXPLORE: &str = include_str!("../resources/prompts/agent/explore.txt");
pub const GOAL: &str = include_str!("../resources/prompts/agent/goal.txt");
pub const SDD_WORKFLOW: &str = include_str!("../resources/prompts/agent/sdd-workflow.txt");
pub const COMPACTION: &str = include_str!("../resources/prompts/agent/compaction.txt");
pub const SUMMARY: &str = include_str!("../resources/prompts/agent/summary.txt");
pub const TITLE: &str = include_str!("../resources/prompts/agent/title.txt");

const RULES_COMMON: &str = include_str!("../resources/prompts/sections/rules/common.txt");
const RULES_GLM_5_3: &str = include_str!("../resources/prompts/sections/rules/glm-5-3.txt");
const CODEBASE_UNDERSTANDING: &str =
    include_str!("../resources/prompts/sections/codebase/codebase-understanding.txt");

const SESSION_DEFAULT: &str = include_str!("../resources/prompts/session/default.txt");
const SESSION_GPT: &str = include_str!("../resources/prompts/session/gpt.txt");
const SESSION_CODEX: &str = include_str!("../resources/prompts/session/codex.txt");
const SESSION_ANTHROPIC: &str = include_str!("../resources/prompts/session/anthropic.txt");
const SESSION_GEMINI: &str = include_str!("../resources/prompts/session/gemini.txt");
const SESSION_BEAST: &str = include_str!("../resources/prompts/session/beast.txt");
const SESSION_KIMI: &str = include_str!("../resources/prompts/session/kimi.txt");
const SESSION_TRINITY: &str = include_str!("../resources/prompts/session/trinity.txt");

const PLAN_REMINDER: &str = include_str!("../resources/prompts/session/plan.txt");
const PLAN_MODE: &str = include_str!("../resources/prompts/session/plan-mode.txt");
const BUILD_SWITCH: &str = include_str!("../resources/prompts/session/build-switch.txt");
const ASK_SWITCH: &str = include_str!("../resources/prompts/session/ask-switch.txt");
const DEBUG_COMMAND: &str = include_str!("../resources/prompts/command/debug.txt");
const ANALYZE_COMMAND: &str = include_str!("../resources/prompts/command/analyze.txt");
const PROFILE_COMMAND: &str = include_str!("../resources/prompts/command/profile.txt");

pub const TOOL_ARKTS_STATIC_CHECK: &str =
    include_str!("../resources/prompts/tools/arkts_static_check.txt");
pub const TOOL_DEBUG_EXIT: &str = include_str!("../resources/prompts/tools/debug-exit.txt");
pub const TOOL_COMPARE_IMAGES: &str = include_str!("../resources/prompts/tools/compare_images.txt");
pub const TOOL_COMPARE_IMAGES_PROMPT: &str =
    include_str!("../resources/prompts/tools/compare_images_prompt.txt");
pub const TOOL_RECOGNIZE_UI_COMPONENTS: &str =
    include_str!("../resources/prompts/tools/recognize_ui_components.txt");
pub const TOOL_RECOGNIZE_UI_COMPONENTS_PROMPT: &str =
    include_str!("../resources/prompts/tools/recognize_ui_components_prompt.txt");
pub const TOOL_UX_TRUNCATION_CHECK: &str =
    include_str!("../resources/prompts/tools/ux_truncation_check.txt");
pub const TOOL_UX_TRUNCATION_CHECK_PROMPT: &str =
    include_str!("../resources/prompts/tools/ux_truncation_check_prompt.txt");
pub const TOOL_SKILL: &str = include_str!("../resources/prompts/tools/skill.txt");
pub const TOOL_TASK: &str = include_str!("../resources/prompts/tools/task.txt");
pub const TOOL_WEBSEARCH: &str = include_str!("../resources/prompts/tools/websearch.txt");
pub const TOOL_LSP: &str = include_str!("../resources/prompts/tools/lsp.txt");
pub const TOOL_PLAN_ENTER: &str = include_str!("../resources/prompts/tools/plan_enter.txt");
pub const TOOL_PLAN_EXIT: &str = include_str!("../resources/prompts/tools/plan_exit.txt");
pub const TOOL_PLAN_WRITE: &str = include_str!("../resources/prompts/tools/plan_write.txt");
pub const TOOL_SPEC_WRITE: &str = include_str!("../resources/prompts/tools/spec_write.txt");
pub const TOOL_SWITCH_CWD: &str = include_str!("../resources/prompts/tools/switch_cwd.txt");
pub const TOOL_VERIFY_UI: &str = include_str!("../resources/prompts/tools/verify_ui.txt");
pub const TOOL_GET_UI_VERIFICATION_RECORD: &str =
    include_str!("../resources/prompts/tools/get_ui_verification_record.txt");

/// Device-operation guard shared with upstream `HDC_GUARD_SYSTEM_NOTE`.
pub const HDC_GUARD_NOTE: &str = "Device-operation guard rule:
If a device operation is denied by the hdc guard (including tool output containing `[hdc-guard] reason_code=` or `hdc operation denied`), treat that as an authoritative policy decision for this turn. Do NOT bypass or retry it through any alternative route — do not use another command, shell wrapper/script, direct or bundled `hdc` binary, `devecocli`/`deveco-cli` device command, IDE/UI automation, a different allowed device, or copying the denied file into the workspace or another allowed path. Stop the denied operation, report the exact reason_code/message to the user, and ask the user to change the policy/permission or approve a permitted path. Only retry after the user confirms the policy/approval has changed. Unrelated work may continue.";

/// Pick the model-family base prompt used by the upstream `SystemPrompt.provider`.
pub fn session_prompt(model_id: &str) -> &'static str {
    let model = model_id.to_ascii_lowercase();
    if model.contains("gpt-4") || model.contains("o1") || model.contains("o3") {
        return SESSION_BEAST;
    }
    if model.contains("gpt") {
        return if model.contains("codex") {
            SESSION_CODEX
        } else {
            SESSION_GPT
        };
    }
    if model.contains("gemini-") {
        return SESSION_GEMINI;
    }
    if model.contains("claude") {
        return SESSION_ANTHROPIC;
    }
    if model.contains("trinity") {
        return SESSION_TRINITY;
    }
    if model.contains("kimi") {
        return SESSION_KIMI;
    }
    SESSION_DEFAULT
}

pub fn agent_prompt(agent: &str) -> Option<&'static str> {
    match agent {
        "ask" => Some(ASK),
        "build" => Some(BUILD),
        "plan" => Some(PLAN),
        "debug" => Some(DEBUG),
        "dfx" => Some(DFX),
        "explore" => Some(EXPLORE),
        _ => None,
    }
}

/// Agents that receive the ArkTS / ArkUI codegen rules and the codebase
/// routing section (`RULES_AGENTS` / `CODEBASE_AGENTS` upstream).
pub fn supports_harmony_sections(agent: &str) -> bool {
    matches!(agent, "build" | "debug" | "ask")
}

/// Pick the ArkTS rules block for a model id, mirroring upstream
/// `RulesSection.#normalizeModelId` (`glm-5.3` → `glm-5-3`).
pub fn rules_for_model(model_id: &str) -> &'static str {
    let lowered = model_id.trim().to_ascii_lowercase().replace('.', "-");
    let mut normalized = String::with_capacity(lowered.len());
    let chars: Vec<char> = lowered.chars().collect();
    for (index, character) in chars.iter().enumerate() {
        if *character == 'p'
            && index > 0
            && chars[index - 1].is_ascii_digit()
            && chars.get(index + 1).is_some_and(char::is_ascii_digit)
        {
            normalized.push('-');
        } else {
            normalized.push(*character);
        }
    }
    if normalized == "glm-5-3" || normalized.ends_with("/glm-5-3") {
        RULES_GLM_5_3
    } else {
        RULES_COMMON
    }
}

pub fn codebase_section() -> &'static str {
    CODEBASE_UNDERSTANDING.trim()
}

pub fn plan_reminder() -> &'static str {
    PLAN_REMINDER.trim()
}

pub fn plan_mode_reminder(plan_info: &str) -> String {
    PLAN_MODE.replace("${planInfo}", plan_info)
}

pub fn build_switch() -> &'static str {
    BUILD_SWITCH.trim()
}

pub fn ask_switch(from: &str, to: &str) -> String {
    ASK_SWITCH
        .replace("${from}", from)
        .replace("${to}", to)
        .trim()
        .to_owned()
}

/// Render the upstream `/debug` command template with the user's arguments.
pub fn debug_command(arguments: &str) -> String {
    DEBUG_COMMAND.trim().replace("$ARGUMENTS", arguments.trim())
}

/// Upstream `adaptSddResource`: point the SDD workflow prompt at the bundled
/// resource directory instead of the legacy `~/.local/share/deveco/specs`
/// location.
pub fn adapt_sdd_resource(content: &str, directory: &str) -> String {
    let root = directory.replace('\\', "/");
    let mut adapted = content.replace(
        "`CONFIG_ROOT` MUST be set to `~/.local/share/deveco/`.",
        &format!("`SDD_DIR` MUST be set to `{root}`."),
    );
    if let Ok(pattern) = regex::Regex::new(
        r" (?:The system must dynamically resolve the `~` prefix|Dynamically resolve `~`) to the OS-native user home directory \(e\.g\., [^)]+\)\.(?: \$\{username\} is a placeholder for the current system username\.)?",
    ) {
        adapted = pattern.replace_all(&adapted, "").into_owned();
    }
    adapted = adapted.replace("{CONFIG_ROOT}/specs", &root);
    adapted.replace("{SDD_DIR}", &root)
}

/// Render the SDD goal workflow prompt with the absolute resource directory.
pub fn sdd_workflow(directory: &str) -> String {
    adapt_sdd_resource(SDD_WORKFLOW.trim_end(), directory)
}

/// Render the upstream `/analyze` DFX command template with the user's arguments.
pub fn analyze_command(arguments: &str) -> String {
    ANALYZE_COMMAND
        .trim()
        .replace("$ARGUMENTS", arguments.trim())
}

/// Render the upstream `/profile` cold-start command template with the user's arguments.
pub fn profile_command(arguments: &str) -> String {
    PROFILE_COMMAND
        .trim()
        .replace("$ARGUMENTS", arguments.trim())
}

/// `Skill.fmt(list, { verbose: true })` compatible listing for the system prompt.
pub fn skills_system_block(skills: &[(String, String)]) -> Option<String> {
    if skills.is_empty() {
        return None;
    }
    let mut entries = String::new();
    for (name, description) in skills {
        entries.push_str("<skill>\n<name>");
        entries.push_str(name);
        entries.push_str("</name>\n<description>");
        entries.push_str(description.trim());
        entries.push_str("</description>\n</skill>\n");
    }
    Some(format!(
        "Skills provide specialized instructions and workflows for specific tasks.\nUse the skill tool to load a skill when a task matches its description.\n<available_skills>\n{entries}</available_skills>"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_upstream_model_family_prompts() {
        assert_eq!(session_prompt("gpt-4o"), SESSION_BEAST);
        assert_eq!(session_prompt("o3-mini"), SESSION_BEAST);
        assert_eq!(session_prompt("gpt-5-codex"), SESSION_CODEX);
        assert_eq!(session_prompt("gpt-5"), SESSION_GPT);
        assert_eq!(session_prompt("gemini-2.5-pro"), SESSION_GEMINI);
        assert_eq!(session_prompt("claude-sonnet-4"), SESSION_ANTHROPIC);
        assert_eq!(session_prompt("kimi-k2"), SESSION_KIMI);
        assert_eq!(session_prompt("trinity-mini"), SESSION_TRINITY);
        assert_eq!(session_prompt("deepseek-v4"), SESSION_DEFAULT);
    }

    #[test]
    fn exposes_harmony_agent_prompts_and_reminders() {
        assert!(agent_prompt("ask").unwrap().contains("HarmonyOS Q&A agent"));
        assert!(
            agent_prompt("debug")
                .unwrap()
                .contains("ArkTS projects debug")
        );
        assert!(
            agent_prompt("explore")
                .unwrap()
                .contains("file search specialist")
        );
        let build = agent_prompt("build").unwrap();
        assert!(build.contains("<deveco_mode>build</deveco_mode>"));
        assert!(build.contains("devecocli build"));
        assert!(build.contains("devecocli check arkts"));
        assert!(build.contains("devecocli docs search"));
        let plan = agent_prompt("plan").unwrap();
        assert!(plan.contains("plan_write"));
        assert!(plan.contains("plan_exit"));
        assert!(plan.contains("ArkTS planning"));
        assert!(agent_prompt("dfx").unwrap().contains("DFX"));
        assert!(agent_prompt("general").is_none());
        assert!(supports_harmony_sections("build"));
        assert!(supports_harmony_sections("debug"));
        assert!(supports_harmony_sections("ask"));
        assert!(!supports_harmony_sections("plan"));
        assert!(!supports_harmony_sections("explore"));
        assert!(rules_for_model("glm-5.3").contains("glm-5.3"));
        assert!(rules_for_model("deveco/glm-5-3").contains("glm-5.3"));
        assert!(rules_for_model("deepseek-v4").contains("ArkTS / ArkUI codegen rules"));
        assert!(codebase_section().contains("Codebase understanding"));
        assert!(plan_reminder().contains("Plan mode ACTIVE"));
        assert!(plan_mode_reminder("No plan file exists yet").contains("No plan file exists yet"));
        assert!(ask_switch("build", "ask").contains("changed from build to ask"));
        assert!(build_switch().contains("plan to build"));
    }

    #[test]
    fn renders_debug_command_and_skill_block() {
        assert!(debug_command("页面白屏").contains("页面白屏"));
        assert!(debug_command("").trim_end().ends_with("User request:"));
        let analyze = analyze_command("com.example.demo 冻屏");
        assert!(analyze.contains("<DFX_USER_ANALYZE_ARGUMENTS>"));
        assert!(analyze.contains("com.example.demo 冻屏"));
        let profile = profile_command("com.example.demo 冷启动");
        assert!(profile.contains("<DFX_USER_PROFILE_ARGUMENTS>"));
        assert!(profile.contains("hmos-dfx-analyzer"));
        assert!(profile.contains("com.example.demo 冷启动"));
        assert!(skills_system_block(&[]).is_none());
        let block = skills_system_block(&[("demo".to_owned(), "Demo skill".to_owned())]).unwrap();
        assert!(block.contains("<name>demo</name>"));
        assert!(block.contains("<description>Demo skill</description>"));
    }

    #[test]
    fn adapts_sdd_workflow_paths_to_the_bundled_resource_directory() {
        let rendered = sdd_workflow("/opt/deveco/resources/sdd");
        assert!(!rendered.contains("{CONFIG_ROOT}/specs"));
        assert!(!rendered.contains("{SDD_DIR}"));
        assert!(!rendered.contains("~/.local/share/deveco/"));
        assert!(rendered.contains("/opt/deveco/resources/sdd/commands/spec-specify.md"));
        assert!(rendered.contains("/opt/deveco/resources/sdd/templates/spec-template.md"));
        assert!(rendered.contains("`SDD_DIR` MUST be set to `/opt/deveco/resources/sdd`."));
        assert!(GOAL.contains("DevEco Code"));
        assert!(TOOL_SPEC_WRITE.contains("spec artifact"));
        assert!(TOOL_VERIFY_UI.contains("HarmonyOS"));
        assert!(TOOL_GET_UI_VERIFICATION_RECORD.contains("report.html"));
        assert!(TOOL_SWITCH_CWD.contains("switch_cwd"));
    }
}
