use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::client::DevEcoClient;
use crate::events::{EventFilter, parse_sse_line};
use crate::service::{
    ManagedService, RuntimeInfo, ServiceConfig, configured_attached_service, discover_runtime_for,
};
use crate::{
    AgentAuthAuthorization, AgentAuthKind, AgentCommandInfo, AgentCommandRequest,
    AgentCustomModelAction, AgentCustomModelRequest, AgentError, AgentGoal, AgentGoalAction,
    AgentGoalUpdate, AgentHistoryItem, AgentMcpAction, AgentMcpServer, AgentMcpTransport,
    AgentMode, AgentModel, AgentPermissionRule, AgentPrompt, AgentProviderAuth, AgentQuestion,
    AgentSessionSummary, AgentSkill, AgentSubagent, AgentSubtask, AgentTodo, AgentTokenUsage,
    DEFAULT_AGENT_MODE, ProductAgreement, normalize_agent_mode,
};

type Emit = Arc<dyn Fn(AgentUpdate) + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentUpdate {
    Starting {
        executable: String,
    },
    Ready {
        endpoint: String,
        version: Option<String>,
    },
    ModelsLoaded(Vec<AgentModel>),
    ModelsLoadFailed(String),
    ProviderAuthLoaded(Vec<AgentProviderAuth>),
    ProviderAuthLoadFailed(String),
    OAuthAuthorizationReady {
        provider_id: String,
        authorization: AgentAuthAuthorization,
    },
    ProviderAuthCompleted {
        provider_id: String,
        kind: AgentAuthKind,
    },
    ProviderAuthFailed {
        provider_id: String,
        message: String,
    },
    CustomModelSettled {
        action: AgentCustomModelAction,
        result: Result<(), String>,
    },
    SkillsLoaded(Vec<AgentSkill>),
    ModesLoaded(Vec<AgentMode>),
    SubagentsLoaded(Vec<AgentSubagent>),
    CommandsLoaded(Vec<AgentCommandInfo>),
    McpLoaded(Vec<AgentMcpServer>),
    McpLoadFailed(String),
    McpActionSettled {
        name: String,
        action: AgentMcpAction,
        result: Result<Vec<AgentMcpServer>, String>,
    },
    McpChanged {
        server: Option<String>,
    },
    SessionsLoaded(Vec<AgentSessionSummary>),
    Agreement(ProductAgreement),
    Log(String),
    Stopped,
    SessionCreated {
        session_id: String,
    },
    PromptAccepted {
        message_id: Option<String>,
    },
    PromptSendFailed {
        message_id: Option<String>,
        message: String,
    },
    QuickEditStarted {
        request_id: String,
        session_id: String,
    },
    QuickEditAccepted {
        request_id: String,
    },
    QuickEditFailed {
        request_id: String,
        message: String,
    },
    CommitMessageStarted {
        request_id: String,
        session_id: String,
    },
    CommitMessageAccepted {
        request_id: String,
    },
    CommitMessageFailed {
        request_id: String,
        message: String,
    },
    CommandAccepted {
        conversation_id: String,
        request_message_id: Option<String>,
        message_id: Option<String>,
        text: Option<String>,
    },
    CommandFailed {
        conversation_id: String,
        request_message_id: Option<String>,
        message: String,
    },
    SessionBusy {
        session_id: String,
    },
    SessionIdle {
        session_id: String,
    },
    TextDelta {
        session_id: String,
        part_id: String,
        delta: String,
    },
    TextPart {
        session_id: String,
        part_id: String,
        text: String,
    },
    ReasoningDelta {
        session_id: String,
        part_id: String,
        delta: String,
    },
    ReasoningPart {
        session_id: String,
        part_id: String,
        text: String,
    },
    Attention {
        session_id: String,
        message: String,
    },
    ToolUpdate {
        session_id: String,
        part_id: String,
        name: String,
        status: String,
        title: String,
        detail: Option<String>,
        command: Option<String>,
        subtask: Option<AgentSubtask>,
        duration_ms: Option<u64>,
    },
    TodoUpdated {
        session_id: String,
        part_id: String,
        todos: Vec<AgentTodo>,
    },
    SessionHistoryStarted {
        session_id: String,
    },
    SessionHistoryLoaded {
        session_id: String,
        items: Vec<AgentHistoryItem>,
        todos: Vec<AgentTodo>,
        revert_message_id: Option<String>,
        agent: Option<String>,
        usage: Option<AgentTokenUsage>,
        goal: Option<AgentGoal>,
    },
    SessionHistoryFailed {
        session_id: String,
        message: String,
    },
    SessionForked {
        source_session_id: String,
        message_id: String,
        session: AgentSessionSummary,
    },
    SessionForkFailed {
        source_session_id: String,
        message_id: String,
        message: String,
    },
    SessionArchiveChanged {
        conversation_id: String,
        remote_session_id: String,
        archived_at: Option<u64>,
    },
    SessionArchiveFailed {
        conversation_id: String,
        remote_session_id: String,
        message: String,
    },
    SessionUpdated {
        session_id: String,
        revert_message_id: Option<String>,
        agent: Option<String>,
        compacting_since: Option<u64>,
        goal: AgentGoalUpdate,
    },
    SessionPermissionSyncFailed {
        session_id: String,
        message: String,
    },
    UsageUpdated {
        session_id: String,
        usage: AgentTokenUsage,
    },
    CompactionStarted {
        session_id: String,
        id: Option<String>,
        manual: bool,
    },
    CompactionUpdated {
        session_id: String,
        id: Option<String>,
        text: String,
        append: bool,
    },
    CompactionSettled {
        session_id: String,
        id: Option<String>,
        completed: bool,
        manual: bool,
        summary: Option<String>,
        error: Option<String>,
    },
    SessionRevertChanged {
        conversation_id: String,
        remote_session_id: String,
        revert_message_id: Option<String>,
    },
    SessionRevertFailed {
        conversation_id: String,
        remote_session_id: String,
        message: String,
    },
    GoalChanged {
        conversation_id: String,
        remote_session_id: String,
        action: AgentGoalAction,
        goal: Option<AgentGoal>,
    },
    GoalFailed {
        conversation_id: String,
        remote_session_id: String,
        message: String,
    },
    PermissionAsked {
        session_id: String,
        request_id: String,
        permission: String,
        patterns: Vec<String>,
        preview: Option<String>,
    },
    QuestionAsked {
        session_id: String,
        request_id: String,
        questions: Vec<AgentQuestion>,
    },
    RequestResolved {
        session_id: String,
        request_id: String,
    },
    RequestReplyFailed {
        session_id: String,
        request_id: String,
        message: String,
    },
    SessionError {
        session_id: Option<String>,
        message: String,
        reference: Option<String>,
    },
    Error(String),
}

enum AgentCommand {
    Start,
    Reconnect,
    SendPrompt(AgentPrompt),
    CompactSession {
        session_id: String,
    },
    StartQuickEdit {
        request_id: String,
        prompt: AgentPrompt,
    },
    FinishQuickEdit {
        session_id: String,
    },
    StartCommitMessage {
        request_id: String,
        prompt: AgentPrompt,
    },
    FinishCommitMessage {
        session_id: String,
    },
    SendCommand {
        conversation_id: String,
        request: AgentCommandRequest,
    },
    RefreshMentions,
    NewSession,
    UseSession {
        session_id: Option<String>,
        permission_rules: Option<Vec<AgentPermissionRule>>,
    },
    SetPermissionRules(Vec<AgentPermissionRule>),
    LoadSessionHistory(String),
    ForkSession {
        source_session_id: String,
        message_id: String,
    },
    SetSessionArchive {
        conversation_id: String,
        remote_session_id: String,
        archived_at: Option<u64>,
    },
    SetSessionRevert {
        conversation_id: String,
        remote_session_id: String,
        revert_message_id: Option<String>,
    },
    GoalCommand {
        conversation_id: String,
        remote_session_id: String,
        action: AgentGoalAction,
    },
    Abort,
    AbortSession(String),
    DeleteSession(String),
    ReplyPermission {
        session_id: Option<String>,
        request_id: String,
        reply: String,
    },
    ReplyQuestion {
        session_id: Option<String>,
        request_id: String,
        answers: Vec<Vec<String>>,
    },
    SelectModel(Option<AgentModel>),
    SelectVariant(Option<String>),
    RefreshProviderAuth,
    RefreshModels,
    AddCustomModel(AgentCustomModelRequest),
    RemoveCustomModel {
        provider_id: String,
        model_id: String,
    },
    CustomModelSettled {
        action: AgentCustomModelAction,
        result: Result<(), String>,
    },
    StartProviderOAuth {
        provider_id: String,
        method: usize,
        inputs: Vec<(String, String)>,
    },
    CompleteProviderOAuth {
        provider_id: String,
        method: usize,
        code: Option<String>,
    },
    CancelProviderOAuth {
        provider_id: String,
    },
    SaveProviderApiKey {
        provider_id: String,
        key: String,
        metadata: Vec<(String, String)>,
    },
    ProviderAuthSettled {
        provider_id: String,
        result: Result<AgentAuthKind, String>,
    },
    RefreshMcp,
    SetMcpConnected {
        name: String,
        connected: bool,
    },
    AuthenticateMcp {
        name: String,
    },
    AddMcpServer {
        name: String,
        transport: AgentMcpTransport,
    },
    SelectMode(String),
    PreferModel {
        provider_id: String,
        model_id: String,
    },
    AcceptAgreement {
        version: String,
    },
    Stop,
    Shutdown,
}

pub struct AgentRuntime {
    info: RuntimeInfo,
    commands: Sender<AgentCommand>,
    updates: Receiver<AgentUpdate>,
    worker: Option<JoinHandle<()>>,
}

impl AgentRuntime {
    pub fn launch(directory: impl Into<PathBuf>, notify: Arc<dyn Fn() + Send + Sync>) -> Self {
        let directory = directory.into();
        let info = discover_runtime_for(&directory);
        Self::launch_with_info(directory, info, notify)
    }

    pub fn launch_workspace(
        directory: impl Into<PathBuf>,
        notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let directory = directory.into();
        let mut info = discover_runtime_for(&directory);
        if std::env::var_os("DEVECO_RUNE_AGENT_SERVICE_URL").is_some_and(|value| !value.is_empty())
        {
            info = RuntimeInfo {
                executable: None,
                version: Some("attached-http-service".to_owned()),
                http_service: true,
                detail: format!(
                    "已附着 deveco-code HTTP 服务 · {}",
                    std::env::var("DEVECO_RUNE_AGENT_SERVICE_URL").unwrap_or_default()
                ),
            };
        }
        Self::launch_with_info(directory, info, notify)
    }

    fn launch_with_info(
        directory: PathBuf,
        info: RuntimeInfo,
        notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let (commands, command_rx) = mpsc::channel();
        let (update_tx, updates) = mpsc::channel();
        let emit: Emit = Arc::new(move |update| {
            let _ = update_tx.send(update);
            notify();
        });
        let worker_info = info.clone();
        let worker_commands = commands.clone();
        let worker = thread::Builder::new()
            .name("deveco-code-runtime".to_owned())
            .spawn(move || worker_loop(directory, worker_info, command_rx, worker_commands, emit))
            .ok();
        Self {
            info,
            commands,
            updates,
            worker,
        }
    }

    pub fn info(&self) -> &RuntimeInfo {
        &self.info
    }

    pub fn start(&self) {
        let _ = self.commands.send(AgentCommand::Start);
    }

    pub fn reconnect(&self) {
        let _ = self.commands.send(AgentCommand::Reconnect);
    }

    pub fn send_prompt(&self, prompt: impl Into<AgentPrompt>) {
        let prompt = prompt.into();
        if !prompt.text.trim().is_empty() || !prompt.files.is_empty() {
            let _ = self.commands.send(AgentCommand::SendPrompt(prompt));
        }
    }

    pub fn compact_session(&self, session_id: impl Into<String>) {
        let session_id = session_id.into();
        if !session_id.trim().is_empty() {
            let _ = self
                .commands
                .send(AgentCommand::CompactSession { session_id });
        }
    }

    pub fn start_quick_edit(&self, request_id: impl Into<String>, prompt: impl Into<AgentPrompt>) {
        let request_id = request_id.into();
        let prompt = prompt.into();
        if request_id.trim().is_empty()
            || (prompt.text.trim().is_empty() && prompt.files.is_empty())
        {
            return;
        }
        let _ = self
            .commands
            .send(AgentCommand::StartQuickEdit { request_id, prompt });
    }

    pub fn finish_quick_edit(&self, session_id: impl Into<String>) {
        let session_id = session_id.into();
        if !session_id.trim().is_empty() {
            let _ = self
                .commands
                .send(AgentCommand::FinishQuickEdit { session_id });
        }
    }

    pub fn start_commit_message(
        &self,
        request_id: impl Into<String>,
        prompt: impl Into<AgentPrompt>,
    ) {
        let request_id = request_id.into();
        let prompt = prompt.into();
        if request_id.trim().is_empty()
            || (prompt.text.trim().is_empty() && prompt.files.is_empty())
        {
            return;
        }
        let _ = self
            .commands
            .send(AgentCommand::StartCommitMessage { request_id, prompt });
    }

    pub fn finish_commit_message(&self, session_id: impl Into<String>) {
        let session_id = session_id.into();
        if !session_id.trim().is_empty() {
            let _ = self
                .commands
                .send(AgentCommand::FinishCommitMessage { session_id });
        }
    }

    pub fn send_command(
        &self,
        conversation_id: impl Into<String>,
        mut request: AgentCommandRequest,
    ) {
        request.command = request.command.trim().to_owned();
        let conversation_id = conversation_id.into();
        if request.command.is_empty() || conversation_id.trim().is_empty() {
            return;
        }
        if request.message_id.is_none() {
            request.assign_fresh_message_id();
        }
        let _ = self.commands.send(AgentCommand::SendCommand {
            conversation_id,
            request,
        });
    }

    pub fn refresh_mentions(&self) {
        let _ = self.commands.send(AgentCommand::RefreshMentions);
    }

    pub fn refresh_mcp(&self) {
        let _ = self.commands.send(AgentCommand::RefreshMcp);
    }

    pub fn set_mcp_connected(&self, name: impl Into<String>, connected: bool) {
        let _ = self.commands.send(AgentCommand::SetMcpConnected {
            name: name.into(),
            connected,
        });
    }

    pub fn authenticate_mcp(&self, name: impl Into<String>) {
        let _ = self
            .commands
            .send(AgentCommand::AuthenticateMcp { name: name.into() });
    }

    pub fn add_mcp_server(&self, name: impl Into<String>, transport: AgentMcpTransport) {
        let _ = self.commands.send(AgentCommand::AddMcpServer {
            name: name.into(),
            transport,
        });
    }

    pub fn stop(&self) {
        let _ = self.commands.send(AgentCommand::Stop);
    }

    pub fn new_session(&self) {
        let _ = self.commands.send(AgentCommand::NewSession);
    }

    pub fn use_session(&self, session_id: Option<String>) {
        let _ = self.commands.send(AgentCommand::UseSession {
            session_id,
            permission_rules: None,
        });
    }

    pub fn use_session_with_permission(
        &self,
        session_id: Option<String>,
        permission_rules: Vec<AgentPermissionRule>,
    ) {
        let _ = self.commands.send(AgentCommand::UseSession {
            session_id,
            permission_rules: Some(permission_rules),
        });
    }

    pub fn set_permission_rules(&self, permission_rules: Vec<AgentPermissionRule>) {
        let _ = self
            .commands
            .send(AgentCommand::SetPermissionRules(permission_rules));
    }

    pub fn load_session_history(&self, session_id: impl Into<String>) {
        let session_id = session_id.into();
        if !session_id.trim().is_empty() {
            let _ = self
                .commands
                .send(AgentCommand::LoadSessionHistory(session_id));
        }
    }

    pub fn fork_session(
        &self,
        source_session_id: impl Into<String>,
        message_id: impl Into<String>,
    ) {
        let source_session_id = source_session_id.into();
        let message_id = message_id.into();
        if !source_session_id.trim().is_empty() && !message_id.trim().is_empty() {
            let _ = self.commands.send(AgentCommand::ForkSession {
                source_session_id,
                message_id,
            });
        }
    }

    pub fn set_session_archive(
        &self,
        conversation_id: impl Into<String>,
        remote_session_id: impl Into<String>,
        archived_at: Option<u64>,
    ) {
        let conversation_id = conversation_id.into();
        let remote_session_id = remote_session_id.into();
        if !conversation_id.trim().is_empty() && !remote_session_id.trim().is_empty() {
            let _ = self.commands.send(AgentCommand::SetSessionArchive {
                conversation_id,
                remote_session_id,
                archived_at: archived_at.filter(|timestamp| *timestamp > 0),
            });
        }
    }

    pub fn set_session_revert(
        &self,
        conversation_id: impl Into<String>,
        remote_session_id: impl Into<String>,
        revert_message_id: Option<String>,
    ) {
        let conversation_id = conversation_id.into();
        let remote_session_id = remote_session_id.into();
        if !conversation_id.trim().is_empty() && !remote_session_id.trim().is_empty() {
            let _ = self.commands.send(AgentCommand::SetSessionRevert {
                conversation_id,
                remote_session_id,
                revert_message_id: revert_message_id
                    .map(|message_id| message_id.trim().to_owned())
                    .filter(|message_id| message_id.starts_with("msg")),
            });
        }
    }

    pub fn abort(&self) {
        let _ = self.commands.send(AgentCommand::Abort);
    }

    pub fn goal_command(
        &self,
        conversation_id: impl Into<String>,
        remote_session_id: impl Into<String>,
        action: AgentGoalAction,
    ) {
        let conversation_id = conversation_id.into();
        let remote_session_id = remote_session_id.into();
        if !conversation_id.trim().is_empty() && !remote_session_id.trim().is_empty() {
            let _ = self.commands.send(AgentCommand::GoalCommand {
                conversation_id,
                remote_session_id,
                action,
            });
        }
    }

    pub fn abort_session(&self, session_id: impl Into<String>) {
        let session_id = session_id.into();
        if !session_id.trim().is_empty() {
            let _ = self.commands.send(AgentCommand::AbortSession(session_id));
        }
    }

    pub fn delete_session(&self, session_id: impl Into<String>) {
        let session_id = session_id.into();
        if !session_id.trim().is_empty() {
            let _ = self.commands.send(AgentCommand::DeleteSession(session_id));
        }
    }

    pub fn set_model(&self, model: Option<AgentModel>) {
        let _ = self.commands.send(AgentCommand::SelectModel(model));
    }

    pub fn set_model_variant(&self, variant: Option<String>) {
        let variant = variant
            .map(|variant| variant.trim().to_owned())
            .filter(|variant| !variant.is_empty() && variant != "default");
        let _ = self.commands.send(AgentCommand::SelectVariant(variant));
    }

    pub fn set_mode(&self, mode: impl Into<String>) {
        let _ = self
            .commands
            .send(AgentCommand::SelectMode(normalize_agent_mode(&mode.into())));
    }

    pub fn prefer_model(&self, provider_id: impl Into<String>, model_id: impl Into<String>) {
        let provider_id = provider_id.into();
        let model_id = model_id.into();
        if !provider_id.trim().is_empty() && !model_id.trim().is_empty() {
            let _ = self.commands.send(AgentCommand::PreferModel {
                provider_id,
                model_id,
            });
        }
    }

    pub fn accept_agreement(&self, version: impl Into<String>) {
        let _ = self.commands.send(AgentCommand::AcceptAgreement {
            version: version.into(),
        });
    }

    pub fn refresh_provider_auth(&self) {
        let _ = self.commands.send(AgentCommand::RefreshProviderAuth);
    }

    pub fn refresh_models(&self) {
        let _ = self.commands.send(AgentCommand::RefreshModels);
    }

    pub fn add_custom_model(&self, request: AgentCustomModelRequest) {
        let _ = self.commands.send(AgentCommand::AddCustomModel(request));
    }

    pub fn remove_custom_model(&self, provider_id: impl Into<String>, model_id: impl Into<String>) {
        let _ = self.commands.send(AgentCommand::RemoveCustomModel {
            provider_id: provider_id.into(),
            model_id: model_id.into(),
        });
    }

    pub fn start_provider_oauth(
        &self,
        provider_id: impl Into<String>,
        method: usize,
        inputs: Vec<(String, String)>,
    ) {
        let provider_id = provider_id.into();
        if !provider_id.trim().is_empty() {
            let _ = self.commands.send(AgentCommand::StartProviderOAuth {
                provider_id,
                method,
                inputs,
            });
        }
    }

    pub fn complete_provider_oauth(
        &self,
        provider_id: impl Into<String>,
        method: usize,
        code: Option<String>,
    ) {
        let provider_id = provider_id.into();
        if !provider_id.trim().is_empty() {
            let _ = self.commands.send(AgentCommand::CompleteProviderOAuth {
                provider_id,
                method,
                code,
            });
        }
    }

    pub fn cancel_provider_oauth(&self, provider_id: impl Into<String>) {
        let provider_id = provider_id.into();
        if !provider_id.trim().is_empty() {
            let _ = self
                .commands
                .send(AgentCommand::CancelProviderOAuth { provider_id });
        }
    }

    pub fn save_provider_api_key(
        &self,
        provider_id: impl Into<String>,
        key: String,
        metadata: Vec<(String, String)>,
    ) {
        let provider_id = provider_id.into();
        if !provider_id.trim().is_empty() && !key.trim().is_empty() {
            let _ = self.commands.send(AgentCommand::SaveProviderApiKey {
                provider_id,
                key,
                metadata,
            });
        }
    }

    pub fn reply_permission(&self, request_id: impl Into<String>, reply: &str) {
        self.reply_permission_in_session(None, request_id, reply);
    }

    pub fn reply_permission_in_session(
        &self,
        session_id: Option<String>,
        request_id: impl Into<String>,
        reply: &str,
    ) {
        if matches!(reply, "once" | "always" | "reject") {
            let _ = self.commands.send(AgentCommand::ReplyPermission {
                session_id,
                request_id: request_id.into(),
                reply: reply.to_owned(),
            });
        }
    }

    pub fn reply_question(&self, request_id: impl Into<String>, answers: Vec<Vec<String>>) {
        self.reply_question_in_session(None, request_id, answers);
    }

    pub fn reply_question_in_session(
        &self,
        session_id: Option<String>,
        request_id: impl Into<String>,
        answers: Vec<Vec<String>>,
    ) {
        if !answers.is_empty() && answers.iter().all(|answer| !answer.is_empty()) {
            let _ = self.commands.send(AgentCommand::ReplyQuestion {
                session_id,
                request_id: request_id.into(),
                answers,
            });
        }
    }

    pub fn try_update(&self) -> Option<AgentUpdate> {
        self.updates.try_recv().ok()
    }

    pub fn shutdown(&mut self) {
        let _ = self.commands.send(AgentCommand::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for AgentRuntime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn sync_session_permission(
    connected: &ManagedService,
    session_id: &str,
    rules: &[AgentPermissionRule],
    emit: &Emit,
) {
    if rules.is_empty() {
        return;
    }
    if let Err(error) = connected
        .client
        .update_session_permission(session_id, rules)
    {
        emit(AgentUpdate::SessionPermissionSyncFailed {
            session_id: session_id.to_owned(),
            message: error.to_string(),
        });
    }
}

fn worker_loop(
    directory: PathBuf,
    info: RuntimeInfo,
    commands: Receiver<AgentCommand>,
    command_tx: Sender<AgentCommand>,
    emit: Emit,
) {
    let mut service: Option<ManagedService> = None;
    let mut session_id: Option<String> = None;
    let mut selected_model: Option<AgentModel> = None;
    let mut selected_variant: Option<String> = None;
    let mut models: Vec<AgentModel> = Vec::new();
    let mut model_preference: Option<(String, String)> = None;
    let mut selected_mode = DEFAULT_AGENT_MODE.to_owned();
    let mut permission_rules: Vec<AgentPermissionRule> = Vec::new();

    while let Ok(command) = commands.recv() {
        match command {
            AgentCommand::Start => {
                if connect_if_needed(&directory, &info, &emit, &mut service)
                    && let Some(connected) = service.as_ref()
                {
                    load_models(
                        connected,
                        &emit,
                        &mut models,
                        &mut selected_model,
                        model_preference.as_ref(),
                    );
                    normalize_selected_variant(&selected_model, &mut selected_variant);
                    load_provider_auth(connected, &emit);
                    load_mention_catalog(connected, &emit);
                    emit_agreement(connected, &emit);
                    if let Some(active_session) = session_id.as_deref() {
                        sync_session_permission(
                            connected,
                            active_session,
                            &permission_rules,
                            &emit,
                        );
                    }
                }
            }
            AgentCommand::Reconnect => {
                service = None;
                if connect_if_needed(&directory, &info, &emit, &mut service)
                    && let Some(connected) = service.as_ref()
                {
                    load_models(
                        connected,
                        &emit,
                        &mut models,
                        &mut selected_model,
                        model_preference.as_ref(),
                    );
                    normalize_selected_variant(&selected_model, &mut selected_variant);
                    load_provider_auth(connected, &emit);
                    load_mention_catalog(connected, &emit);
                    emit_agreement(connected, &emit);
                    if let Some(active_session) = session_id.as_deref() {
                        sync_session_permission(
                            connected,
                            active_session,
                            &permission_rules,
                            &emit,
                        );
                    }
                }
            }
            AgentCommand::SendPrompt(prompt) => {
                let message_id = prompt.message_id.clone();
                let prepared = SessionPreparation {
                    directory: &directory,
                    info: &info,
                    emit: &emit,
                    service: &mut service,
                    session_id: &mut session_id,
                    models: &mut models,
                    selected_model: &mut selected_model,
                    model_preference: model_preference.as_ref(),
                    permission_rules: &permission_rules,
                }
                .prepare();
                let active_session = match prepared {
                    Ok(active_session) => active_session,
                    Err(message) => {
                        emit(AgentUpdate::PromptSendFailed {
                            message_id,
                            message,
                        });
                        continue;
                    }
                };
                let Some(connected) = service.as_ref() else {
                    emit(AgentUpdate::PromptSendFailed {
                        message_id,
                        message: "deveco-code 服务当前不可用".to_owned(),
                    });
                    continue;
                };
                match connected.client.prompt_async(
                    &active_session,
                    &prompt,
                    selected_model.as_ref(),
                    normalized_variant(selected_model.as_ref(), selected_variant.as_deref()),
                    Some(selected_mode.as_str()),
                ) {
                    Ok(()) => emit(AgentUpdate::PromptAccepted { message_id }),
                    Err(error) => {
                        let message = format!("发送消息失败: {error}");
                        emit(AgentUpdate::SessionError {
                            session_id: Some(active_session),
                            message: message.clone(),
                            reference: None,
                        });
                        emit(AgentUpdate::PromptSendFailed {
                            message_id,
                            message,
                        });
                    }
                }
            }
            AgentCommand::CompactSession {
                session_id: target_session,
            } => {
                if !connect_if_needed(&directory, &info, &emit, &mut service) {
                    emit(AgentUpdate::CompactionSettled {
                        session_id: target_session,
                        id: None,
                        completed: false,
                        manual: true,
                        summary: None,
                        error: Some("服务未连接，无法压缩会话上下文".to_owned()),
                    });
                    continue;
                }
                let Some(connected) = service.as_ref() else {
                    emit(AgentUpdate::CompactionSettled {
                        session_id: target_session,
                        id: None,
                        completed: false,
                        manual: true,
                        summary: None,
                        error: Some("服务当前不可用，无法压缩会话上下文".to_owned()),
                    });
                    continue;
                };
                if selected_model.is_none() {
                    load_models(
                        connected,
                        &emit,
                        &mut models,
                        &mut selected_model,
                        model_preference.as_ref(),
                    );
                }
                let Some(model) = selected_model.clone() else {
                    emit(AgentUpdate::CompactionSettled {
                        session_id: target_session,
                        id: None,
                        completed: false,
                        manual: true,
                        summary: None,
                        error: Some("请先选择可用模型，再压缩会话上下文".to_owned()),
                    });
                    continue;
                };
                emit(AgentUpdate::CompactionStarted {
                    session_id: target_session.clone(),
                    id: None,
                    manual: true,
                });
                let client = connected.client.clone();
                let result_emit = Arc::clone(&emit);
                let _ = thread::Builder::new()
                    .name("deveco-compaction".to_owned())
                    .spawn(move || {
                        let result = client.summarize_session(
                            &target_session,
                            &model.provider_id,
                            &model.model_id,
                            true,
                        );
                        match result {
                            Ok(()) => result_emit(AgentUpdate::CompactionSettled {
                                session_id: target_session,
                                id: None,
                                completed: true,
                                manual: true,
                                summary: None,
                                error: None,
                            }),
                            Err(error) => result_emit(AgentUpdate::CompactionSettled {
                                session_id: target_session,
                                id: None,
                                completed: false,
                                manual: true,
                                summary: None,
                                error: Some(format!("压缩会话上下文失败: {error}")),
                            }),
                        }
                    });
            }
            AgentCommand::StartQuickEdit { request_id, prompt } => {
                start_isolated_prompt(
                    IsolatedContext {
                        directory: &directory,
                        info: &info,
                        service: &mut service,
                        selected_model: selected_model.as_ref(),
                        emit: &emit,
                    },
                    IsolatedPromptKind::QuickEdit,
                    request_id,
                    prompt,
                );
            }
            AgentCommand::StartCommitMessage { request_id, prompt } => {
                start_isolated_prompt(
                    IsolatedContext {
                        directory: &directory,
                        info: &info,
                        service: &mut service,
                        selected_model: selected_model.as_ref(),
                        emit: &emit,
                    },
                    IsolatedPromptKind::CommitMessage,
                    request_id,
                    prompt,
                );
            }
            AgentCommand::FinishQuickEdit { session_id }
            | AgentCommand::FinishCommitMessage { session_id } => {
                finish_isolated_session(&service, &session_id);
            }
            AgentCommand::SendCommand {
                conversation_id,
                request,
            } => {
                let request_message_id = request.message_id.clone();
                let prepared = SessionPreparation {
                    directory: &directory,
                    info: &info,
                    emit: &emit,
                    service: &mut service,
                    session_id: &mut session_id,
                    models: &mut models,
                    selected_model: &mut selected_model,
                    model_preference: model_preference.as_ref(),
                    permission_rules: &permission_rules,
                }
                .prepare();
                let active_session = match prepared {
                    Ok(active_session) => active_session,
                    Err(_) => {
                        emit(AgentUpdate::CommandFailed {
                            conversation_id,
                            request_message_id,
                            message: "服务未连接，无法执行斜杠命令".to_owned(),
                        });
                        continue;
                    }
                };
                let Some(connected) = service.as_ref() else {
                    emit(AgentUpdate::CommandFailed {
                        conversation_id,
                        request_message_id,
                        message: "服务未连接，无法执行斜杠命令".to_owned(),
                    });
                    continue;
                };
                let client = connected.client.clone();
                let model = selected_model.clone();
                let variant = selected_variant.clone();
                let result_emit = Arc::clone(&emit);
                let _ = thread::Builder::new()
                    .name("deveco-command".to_owned())
                    .spawn(move || {
                        match client.send_command(
                            &active_session,
                            &request,
                            model.as_ref(),
                            normalized_variant(model.as_ref(), variant.as_deref()),
                        ) {
                            Ok(outcome) => result_emit(AgentUpdate::CommandAccepted {
                                conversation_id,
                                request_message_id,
                                message_id: outcome.message_id,
                                text: outcome.text,
                            }),
                            Err(error) => result_emit(AgentUpdate::CommandFailed {
                                conversation_id,
                                request_message_id,
                                message: format!("执行斜杠命令失败: {error}"),
                            }),
                        }
                    });
            }
            AgentCommand::RefreshMentions => {
                if let Some(connected) = service.as_ref() {
                    load_mention_catalog(connected, &emit);
                }
            }
            AgentCommand::NewSession => {
                session_id = None;
                emit(AgentUpdate::Log(
                    "已切换到新的对话上下文（历史会话保留）".to_owned(),
                ));
            }
            AgentCommand::UseSession {
                session_id: next_session,
                permission_rules: next_rules,
            } => {
                if let Some(rules) = next_rules {
                    permission_rules = rules;
                }
                session_id = next_session;
                if let (Some(connected), Some(active_session)) =
                    (service.as_ref(), session_id.as_deref())
                {
                    sync_session_permission(connected, active_session, &permission_rules, &emit);
                }
                emit(AgentUpdate::Log(if session_id.is_some() {
                    "已切换到历史对话".to_owned()
                } else {
                    "已切换到新的对话上下文".to_owned()
                }));
            }
            AgentCommand::SetPermissionRules(rules) => {
                permission_rules = rules;
                if let (Some(connected), Some(active_session)) =
                    (service.as_ref(), session_id.as_deref())
                {
                    sync_session_permission(connected, active_session, &permission_rules, &emit);
                }
            }
            AgentCommand::LoadSessionHistory(target_session) => {
                if service.is_none() && !connect_if_needed(&directory, &info, &emit, &mut service) {
                    continue;
                }
                let Some(connected) = service.as_ref() else {
                    continue;
                };
                emit(AgentUpdate::SessionHistoryStarted {
                    session_id: target_session.clone(),
                });
                match connected.client.session_history(&target_session) {
                    Ok(history) => emit(AgentUpdate::SessionHistoryLoaded {
                        session_id: target_session,
                        items: history.items,
                        todos: history.todos,
                        revert_message_id: history.revert_message_id,
                        agent: history.agent,
                        usage: history.usage,
                        goal: history.goal,
                    }),
                    Err(error) => emit(AgentUpdate::SessionHistoryFailed {
                        session_id: target_session,
                        message: format!("加载服务端会话失败: {error}"),
                    }),
                }
            }
            AgentCommand::ForkSession {
                source_session_id,
                message_id,
            } => {
                if service.is_none() && !connect_if_needed(&directory, &info, &emit, &mut service) {
                    emit(AgentUpdate::SessionForkFailed {
                        source_session_id,
                        message_id,
                        message: "服务未连接，无法创建会话分支".to_owned(),
                    });
                    continue;
                }
                let Some(connected) = service.as_ref() else {
                    continue;
                };
                match connected
                    .client
                    .fork_session(&source_session_id, &message_id)
                {
                    Ok(session) => emit(AgentUpdate::SessionForked {
                        source_session_id,
                        message_id,
                        session,
                    }),
                    Err(error) => emit(AgentUpdate::SessionForkFailed {
                        source_session_id,
                        message_id,
                        message: format!("创建会话分支失败: {error}"),
                    }),
                }
            }
            AgentCommand::SetSessionArchive {
                conversation_id,
                remote_session_id,
                archived_at,
            } => {
                if service.is_none() && !connect_if_needed(&directory, &info, &emit, &mut service) {
                    emit(AgentUpdate::SessionArchiveFailed {
                        conversation_id,
                        remote_session_id,
                        message: "服务未连接，无法更新会话归档状态".to_owned(),
                    });
                    continue;
                }
                let Some(connected) = service.as_ref() else {
                    continue;
                };
                match connected
                    .client
                    .update_session_archive(&remote_session_id, archived_at)
                {
                    Ok(archived_at) => emit(AgentUpdate::SessionArchiveChanged {
                        conversation_id,
                        remote_session_id,
                        archived_at,
                    }),
                    Err(error) => emit(AgentUpdate::SessionArchiveFailed {
                        conversation_id,
                        remote_session_id,
                        message: format!("更新会话归档状态失败: {error}"),
                    }),
                }
            }
            AgentCommand::SetSessionRevert {
                conversation_id,
                remote_session_id,
                revert_message_id,
            } => {
                if service.is_none() && !connect_if_needed(&directory, &info, &emit, &mut service) {
                    emit(AgentUpdate::SessionRevertFailed {
                        conversation_id,
                        remote_session_id,
                        message: "服务未连接，无法更新会话回退状态".to_owned(),
                    });
                    continue;
                }
                let Some(connected) = service.as_ref() else {
                    continue;
                };
                let result = match revert_message_id.as_deref() {
                    Some(message_id) => connected
                        .client
                        .revert_session(&remote_session_id, message_id)
                        .and_then(|boundary| {
                            boundary.map(Some).ok_or_else(|| {
                                AgentError::Protocol(
                                    "revert response did not contain a message boundary".to_owned(),
                                )
                            })
                        }),
                    None => connected.client.unrevert_session(&remote_session_id),
                };
                match result {
                    Ok(revert_message_id) => emit(AgentUpdate::SessionRevertChanged {
                        conversation_id,
                        remote_session_id,
                        revert_message_id,
                    }),
                    Err(error) => emit(AgentUpdate::SessionRevertFailed {
                        conversation_id,
                        remote_session_id,
                        message: format!("更新会话回退状态失败: {error}"),
                    }),
                }
            }
            AgentCommand::GoalCommand {
                conversation_id,
                remote_session_id,
                action,
            } => {
                if service.is_none() && !connect_if_needed(&directory, &info, &emit, &mut service) {
                    emit(AgentUpdate::GoalFailed {
                        conversation_id,
                        remote_session_id,
                        message: "服务未连接，无法更新目标状态".to_owned(),
                    });
                    continue;
                }
                let Some(connected) = service.as_ref() else {
                    continue;
                };
                match connected.client.goal_command(&remote_session_id, action) {
                    Ok(goal) => emit(AgentUpdate::GoalChanged {
                        conversation_id,
                        remote_session_id,
                        action,
                        goal,
                    }),
                    Err(error) => emit(AgentUpdate::GoalFailed {
                        conversation_id,
                        remote_session_id,
                        message: format!("更新目标状态失败: {error}"),
                    }),
                }
            }
            AgentCommand::Abort => {
                let Some(connected) = service.as_ref() else {
                    continue;
                };
                let Some(active_session) = session_id.as_deref() else {
                    continue;
                };
                if let Err(error) = connected.client.abort(active_session) {
                    emit(AgentUpdate::SessionError {
                        session_id: Some(active_session.to_owned()),
                        message: format!("中止任务失败: {error}"),
                        reference: None,
                    });
                }
            }
            AgentCommand::AbortSession(target_session) => {
                let Some(connected) = service.as_ref() else {
                    emit(AgentUpdate::SessionError {
                        session_id: Some(target_session),
                        message: "服务未连接，无法中止后台任务".to_owned(),
                        reference: None,
                    });
                    continue;
                };
                if let Err(error) = connected.client.abort(&target_session) {
                    emit(AgentUpdate::SessionError {
                        session_id: Some(target_session),
                        message: format!("中止后台任务失败: {error}"),
                        reference: None,
                    });
                }
            }
            AgentCommand::DeleteSession(remote_session) => {
                if session_id.as_deref() == Some(remote_session.as_str()) {
                    session_id = None;
                }
                let Some(connected) = service.as_ref() else {
                    continue;
                };
                if let Err(error) = connected.client.delete_session(&remote_session) {
                    emit(AgentUpdate::Log(format!("删除远端会话失败: {error}")));
                }
            }
            AgentCommand::ReplyPermission {
                session_id: target_session,
                request_id,
                reply,
            } => {
                let Some(connected) = service.as_ref() else {
                    let message = "服务未连接，无法提交权限决定".to_owned();
                    if let Some(target_session) = target_session {
                        emit(AgentUpdate::RequestReplyFailed {
                            session_id: target_session,
                            request_id,
                            message,
                        });
                    } else {
                        emit(AgentUpdate::Error(message));
                    }
                    continue;
                };
                let Some(target_session) =
                    resolve_request_session(target_session.clone(), session_id.as_deref())
                else {
                    emit(AgentUpdate::Error(
                        "当前没有活动会话，无法提交权限决定".to_owned(),
                    ));
                    continue;
                };
                match connected.client.reply_permission(&request_id, &reply) {
                    Ok(()) => {
                        emit(AgentUpdate::Log(format!("已提交权限决定: {reply}")));
                        emit(AgentUpdate::RequestResolved {
                            session_id: target_session,
                            request_id,
                        });
                    }
                    Err(error) => emit(AgentUpdate::RequestReplyFailed {
                        session_id: target_session,
                        request_id,
                        message: format!("提交权限决定失败: {error}"),
                    }),
                }
            }
            AgentCommand::ReplyQuestion {
                session_id: target_session,
                request_id,
                answers,
            } => {
                let Some(connected) = service.as_ref() else {
                    let message = "服务未连接，无法提交问题回答".to_owned();
                    if let Some(target_session) = target_session {
                        emit(AgentUpdate::RequestReplyFailed {
                            session_id: target_session,
                            request_id,
                            message,
                        });
                    } else {
                        emit(AgentUpdate::Error(message));
                    }
                    continue;
                };
                let Some(target_session) =
                    resolve_request_session(target_session.clone(), session_id.as_deref())
                else {
                    emit(AgentUpdate::Error(
                        "当前没有活动会话，无法提交问题回答".to_owned(),
                    ));
                    continue;
                };
                match connected.client.reply_question(&request_id, &answers) {
                    Ok(()) => {
                        emit(AgentUpdate::Log("已提交问题回答".to_owned()));
                        emit(AgentUpdate::RequestResolved {
                            session_id: target_session,
                            request_id,
                        });
                    }
                    Err(error) => emit(AgentUpdate::RequestReplyFailed {
                        session_id: target_session,
                        request_id,
                        message: format!("提交问题回答失败: {error}"),
                    }),
                }
            }
            AgentCommand::SelectModel(model) => {
                model_preference = model
                    .as_ref()
                    .map(|model| (model.provider_id.clone(), model.model_id.clone()));
                selected_model = model;
                selected_variant = None;
                emit(AgentUpdate::Log(selected_model.as_ref().map_or_else(
                    || "已切换为服务默认模型".to_owned(),
                    |model| format!("已选择模型: {}", model.label()),
                )));
            }
            AgentCommand::SelectVariant(variant) => {
                selected_variant = normalized_variant(selected_model.as_ref(), variant.as_deref())
                    .map(ToOwned::to_owned);
                emit(AgentUpdate::Log(selected_variant.as_deref().map_or_else(
                    || "已使用模型默认推理档位".to_owned(),
                    |variant| format!("已切换推理档位: {variant}"),
                )));
            }
            AgentCommand::SelectMode(mode) => {
                selected_mode = normalize_agent_mode(&mode);
                emit(AgentUpdate::Log(format!(
                    "已切换 Agent 模式: {}",
                    selected_mode
                )));
            }
            AgentCommand::PreferModel {
                provider_id,
                model_id,
            } => {
                let matched = models
                    .iter()
                    .find(|model| model.provider_id == provider_id && model.model_id == model_id)
                    .cloned();
                model_preference = Some((provider_id, model_id));
                if let Some(model) = matched {
                    emit(AgentUpdate::Log(format!("已选择模型: {}", model.label())));
                    selected_model = Some(model);
                }
            }
            AgentCommand::RefreshProviderAuth => {
                if service.is_none() && !connect_if_needed(&directory, &info, &emit, &mut service) {
                    emit(AgentUpdate::ProviderAuthLoadFailed(
                        "服务未连接，无法读取凭证配置".to_owned(),
                    ));
                    continue;
                }
                if let Some(connected) = service.as_ref() {
                    load_provider_auth(connected, &emit);
                }
            }
            AgentCommand::RefreshModels => {
                if service.is_none() && !connect_if_needed(&directory, &info, &emit, &mut service) {
                    emit(AgentUpdate::ModelsLoadFailed(
                        "服务未连接，无法刷新模型列表".to_owned(),
                    ));
                    continue;
                }
                if let Some(connected) = service.as_ref() {
                    load_provider_auth(connected, &emit);
                    load_models(
                        connected,
                        &emit,
                        &mut models,
                        &mut selected_model,
                        model_preference.as_ref(),
                    );
                    normalize_selected_variant(&selected_model, &mut selected_variant);
                }
            }
            AgentCommand::AddCustomModel(request) => {
                let Some(connected) = service.as_ref() else {
                    emit(AgentUpdate::CustomModelSettled {
                        action: AgentCustomModelAction::Add,
                        result: Err("服务未连接，无法添加模型".to_owned()),
                    });
                    continue;
                };
                let secrets = request
                    .api_key
                    .as_deref()
                    .map(|key| auth_secret_values(key, &[]))
                    .unwrap_or_default();
                let client = connected.client.clone();
                let settle_tx = command_tx.clone();
                let _ = thread::Builder::new()
                    .name("deveco-model-add".to_owned())
                    .spawn(move || {
                        let result = client
                            .add_custom_model(&request)
                            .map(|_| ())
                            .map_err(|error| redact_auth_secrets(&error.to_string(), &secrets));
                        let _ = settle_tx.send(AgentCommand::CustomModelSettled {
                            action: AgentCustomModelAction::Add,
                            result,
                        });
                    });
            }
            AgentCommand::RemoveCustomModel {
                provider_id,
                model_id,
            } => {
                let Some(connected) = service.as_ref() else {
                    emit(AgentUpdate::CustomModelSettled {
                        action: AgentCustomModelAction::Remove,
                        result: Err("服务未连接，无法移除模型".to_owned()),
                    });
                    continue;
                };
                let client = connected.client.clone();
                let settle_tx = command_tx.clone();
                let _ = thread::Builder::new()
                    .name("deveco-model-remove".to_owned())
                    .spawn(move || {
                        let result = client
                            .remove_custom_model(&provider_id, &model_id)
                            .map(|_| ())
                            .map_err(|error| error.to_string());
                        let _ = settle_tx.send(AgentCommand::CustomModelSettled {
                            action: AgentCustomModelAction::Remove,
                            result,
                        });
                    });
            }
            AgentCommand::CustomModelSettled { action, result } => {
                if result.is_ok()
                    && let Some(connected) = service.as_ref()
                {
                    load_provider_auth(connected, &emit);
                    load_models(
                        connected,
                        &emit,
                        &mut models,
                        &mut selected_model,
                        model_preference.as_ref(),
                    );
                    normalize_selected_variant(&selected_model, &mut selected_variant);
                }
                emit(AgentUpdate::CustomModelSettled { action, result });
            }
            AgentCommand::StartProviderOAuth {
                provider_id,
                method,
                inputs,
            } => {
                let Some(connected) = service.as_ref() else {
                    emit(AgentUpdate::ProviderAuthFailed {
                        provider_id,
                        message: "服务未连接，无法启动 OAuth 授权".to_owned(),
                    });
                    continue;
                };
                let secrets = auth_secret_values("", &inputs);
                let client = connected.client.clone();
                let result_emit = Arc::clone(&emit);
                let _ = thread::Builder::new()
                    .name("deveco-oauth-start".to_owned())
                    .spawn(move || {
                        match client.start_provider_oauth(&provider_id, method, &inputs) {
                            Ok(authorization) => {
                                result_emit(AgentUpdate::OAuthAuthorizationReady {
                                    provider_id,
                                    authorization,
                                });
                            }
                            Err(error) => result_emit(AgentUpdate::ProviderAuthFailed {
                                provider_id,
                                message: format!(
                                    "启动 OAuth 授权失败: {}",
                                    redact_auth_secrets(&error.to_string(), &secrets)
                                ),
                            }),
                        }
                    });
            }
            AgentCommand::CompleteProviderOAuth {
                provider_id,
                method,
                code,
            } => {
                let Some(connected) = service.as_ref() else {
                    emit(AgentUpdate::ProviderAuthFailed {
                        provider_id,
                        message: "服务未连接，无法完成 OAuth 授权".to_owned(),
                    });
                    continue;
                };
                let secrets = code
                    .as_deref()
                    .filter(|code| !code.trim().is_empty())
                    .map(|code| vec![code.trim().to_owned()])
                    .unwrap_or_default();
                let client = connected.client.clone();
                let result_emit = Arc::clone(&emit);
                let settle_tx = command_tx.clone();
                let _ = thread::Builder::new()
                    .name("deveco-oauth-complete".to_owned())
                    .spawn(move || {
                        match client.complete_provider_oauth(&provider_id, method, code.as_deref())
                        {
                            Ok(true) => {
                                let _ = settle_tx.send(AgentCommand::ProviderAuthSettled {
                                    provider_id,
                                    result: Ok(AgentAuthKind::OAuth),
                                });
                            }
                            Ok(false) => result_emit(AgentUpdate::ProviderAuthFailed {
                                provider_id,
                                message: "服务未确认 OAuth 授权已完成，请重新检查授权页面"
                                    .to_owned(),
                            }),
                            Err(error) => result_emit(AgentUpdate::ProviderAuthFailed {
                                provider_id,
                                message: format!(
                                    "完成 OAuth 授权失败: {}",
                                    redact_auth_secrets(&error.to_string(), &secrets)
                                ),
                            }),
                        }
                    });
            }
            AgentCommand::CancelProviderOAuth { provider_id } => {
                let Some(connected) = service.as_ref() else {
                    continue;
                };
                let client = connected.client.clone();
                let _ = thread::Builder::new()
                    .name("deveco-oauth-cancel".to_owned())
                    .spawn(move || {
                        let _ = client.cancel_provider_oauth(&provider_id);
                    });
            }
            AgentCommand::SaveProviderApiKey {
                provider_id,
                key,
                metadata,
            } => {
                let Some(connected) = service.as_ref() else {
                    emit(AgentUpdate::ProviderAuthFailed {
                        provider_id,
                        message: "服务未连接，无法保存 API Key".to_owned(),
                    });
                    continue;
                };
                let secrets = auth_secret_values(&key, &metadata);
                let client = connected.client.clone();
                let result_emit = Arc::clone(&emit);
                let settle_tx = command_tx.clone();
                let _ = thread::Builder::new()
                    .name("deveco-auth-save".to_owned())
                    .spawn(move || {
                        match client.save_provider_api_key(&provider_id, &key, &metadata) {
                            Ok(true) => {
                                let _ = settle_tx.send(AgentCommand::ProviderAuthSettled {
                                    provider_id,
                                    result: Ok(AgentAuthKind::Api),
                                });
                            }
                            Ok(false) => result_emit(AgentUpdate::ProviderAuthFailed {
                                provider_id,
                                message: "服务未确认 API Key 已保存".to_owned(),
                            }),
                            Err(error) => result_emit(AgentUpdate::ProviderAuthFailed {
                                provider_id,
                                message: format!(
                                    "保存 API Key 失败: {}",
                                    redact_auth_secrets(&error.to_string(), &secrets)
                                ),
                            }),
                        }
                    });
            }
            AgentCommand::ProviderAuthSettled {
                provider_id,
                result,
            } => match result {
                Ok(kind) => {
                    emit(AgentUpdate::ProviderAuthCompleted { provider_id, kind });
                    if let Some(connected) = service.as_ref() {
                        load_provider_auth(connected, &emit);
                        load_models(
                            connected,
                            &emit,
                            &mut models,
                            &mut selected_model,
                            model_preference.as_ref(),
                        );
                        normalize_selected_variant(&selected_model, &mut selected_variant);
                    }
                }
                Err(message) => emit(AgentUpdate::ProviderAuthFailed {
                    provider_id,
                    message,
                }),
            },
            AgentCommand::RefreshMcp => {
                if service.is_none() && !connect_if_needed(&directory, &info, &emit, &mut service) {
                    emit(AgentUpdate::McpLoadFailed(
                        "服务未连接，无法读取 MCP 服务状态".to_owned(),
                    ));
                    continue;
                }
                if let Some(connected) = service.as_ref() {
                    load_mcp_catalog(connected, &emit);
                }
            }
            AgentCommand::SetMcpConnected { name, connected } => {
                let action = AgentMcpAction::Toggle { connected };
                let Some(connected_service) = service.as_ref() else {
                    emit(AgentUpdate::McpActionSettled {
                        name,
                        action,
                        result: Err("服务未连接，无法操作 MCP 服务".to_owned()),
                    });
                    continue;
                };
                let client = connected_service.client.clone();
                let result_emit = Arc::clone(&emit);
                let _ = thread::Builder::new()
                    .name("deveco-mcp-toggle".to_owned())
                    .spawn(move || {
                        let verb = if connected { "连接" } else { "断开" };
                        let result = client
                            .set_mcp_connected(&name, connected)
                            .map_err(|error| format!("{verb} MCP 服务失败: {error}"));
                        result_emit(AgentUpdate::McpActionSettled {
                            name,
                            action,
                            result,
                        });
                    });
            }
            AgentCommand::AuthenticateMcp { name } => {
                let action = AgentMcpAction::Authenticate;
                let Some(connected_service) = service.as_ref() else {
                    emit(AgentUpdate::McpActionSettled {
                        name,
                        action,
                        result: Err("服务未连接，无法认证 MCP 服务".to_owned()),
                    });
                    continue;
                };
                let client = connected_service.client.clone();
                let result_emit = Arc::clone(&emit);
                let _ = thread::Builder::new()
                    .name("deveco-mcp-auth".to_owned())
                    .spawn(move || {
                        let result = client
                            .authenticate_mcp_server(&name)
                            .map_err(|error| format!("认证 MCP 服务失败: {error}"));
                        result_emit(AgentUpdate::McpActionSettled {
                            name,
                            action,
                            result,
                        });
                    });
            }
            AgentCommand::AddMcpServer { name, transport } => {
                let action = AgentMcpAction::Add;
                let Some(connected_service) = service.as_ref() else {
                    emit(AgentUpdate::McpActionSettled {
                        name,
                        action,
                        result: Err("服务未连接，无法添加 MCP 服务".to_owned()),
                    });
                    continue;
                };
                let client = connected_service.client.clone();
                let result_emit = Arc::clone(&emit);
                let _ = thread::Builder::new()
                    .name("deveco-mcp-add".to_owned())
                    .spawn(move || {
                        let result = client
                            .add_mcp_server(&name, &transport)
                            .map_err(|error| format!("添加 MCP 服务失败: {error}"));
                        result_emit(AgentUpdate::McpActionSettled {
                            name,
                            action,
                            result,
                        });
                    });
            }
            AgentCommand::AcceptAgreement { version } => {
                let Some(connected) = service.as_ref() else {
                    emit(AgentUpdate::Error(
                        "服务尚未连接，无法提交协议确认".to_owned(),
                    ));
                    continue;
                };
                match connected.client.accept_product_agreement(&version) {
                    Ok(agreement) => {
                        emit(AgentUpdate::Log(
                            "已提交 deveco-code 服务协议确认".to_owned(),
                        ));
                        emit(AgentUpdate::Agreement(agreement));
                    }
                    Err(error) => {
                        emit(AgentUpdate::Error(format!("提交服务协议确认失败: {error}")));
                    }
                }
            }
            AgentCommand::Stop => {
                service = None;
                session_id = None;
                emit(AgentUpdate::Stopped);
            }
            AgentCommand::Shutdown => {
                emit(AgentUpdate::Stopped);
                break;
            }
        }
    }
}

struct SessionPreparation<'a> {
    directory: &'a Path,
    info: &'a RuntimeInfo,
    emit: &'a Emit,
    service: &'a mut Option<ManagedService>,
    session_id: &'a mut Option<String>,
    models: &'a mut Vec<AgentModel>,
    selected_model: &'a mut Option<AgentModel>,
    model_preference: Option<&'a (String, String)>,
    permission_rules: &'a [AgentPermissionRule],
}

impl SessionPreparation<'_> {
    fn prepare(&mut self) -> Result<String, String> {
        let freshly_connected = self.service.is_none();
        connect_with_error(self.directory, self.info, self.emit, self.service)?;
        if freshly_connected {
            let connected = self
                .service
                .as_ref()
                .ok_or_else(|| "deveco-code 服务当前不可用".to_owned())?;
            load_models(
                connected,
                self.emit,
                self.models,
                self.selected_model,
                self.model_preference,
            );
            load_provider_auth(connected, self.emit);
            load_mention_catalog(connected, self.emit);
            emit_agreement(connected, self.emit);
        }
        let session = if let Some(existing) = self
            .session_id
            .as_deref()
            .map(str::trim)
            .filter(|session_id| !session_id.is_empty())
        {
            existing.to_owned()
        } else {
            match self
                .service
                .as_ref()
                .ok_or_else(|| "deveco-code 服务当前不可用".to_owned())?
                .client
                .create_session("新会话")
                .map_err(|error| format!("创建会话失败: {error}"))
            {
                Ok(created) => {
                    (self.emit)(AgentUpdate::SessionCreated {
                        session_id: created.clone(),
                    });
                    *self.session_id = Some(created.clone());
                    created
                }
                Err(message) => {
                    (self.emit)(AgentUpdate::Error(message.clone()));
                    return Err(message);
                }
            }
        };
        if !self.permission_rules.is_empty() {
            self.service
                .as_ref()
                .ok_or_else(|| "deveco-code 服务当前不可用".to_owned())?
                .client
                .update_session_permission(&session, self.permission_rules)
                .map_err(|error| format!("同步会话权限失败: {error}"))?;
        }
        Ok(session)
    }
}

fn connect_if_needed(
    directory: &Path,
    info: &RuntimeInfo,
    emit: &Emit,
    service: &mut Option<ManagedService>,
) -> bool {
    connect_with_error(directory, info, emit, service).is_ok()
}

fn connect_with_error(
    directory: &Path,
    info: &RuntimeInfo,
    emit: &Emit,
    service: &mut Option<ManagedService>,
) -> Result<(), String> {
    if service.is_some() {
        return Ok(());
    }
    match connect_service(directory, info, emit) {
        Ok(connected) => {
            emit(AgentUpdate::Ready {
                endpoint: connected.base_url(),
                version: info.version.clone(),
            });
            *service = Some(connected);
            Ok(())
        }
        Err(error) => {
            let message = error.to_string();
            emit(AgentUpdate::Error(message.clone()));
            Err(message)
        }
    }
}

#[derive(Clone, Copy)]
enum IsolatedPromptKind {
    QuickEdit,
    CommitMessage,
}

impl IsolatedPromptKind {
    fn session_title(self) -> &'static str {
        match self {
            Self::QuickEdit => "编辑器快速修改",
            Self::CommitMessage => "生成提交信息",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::QuickEdit => "快速修改",
            Self::CommitMessage => "提交信息生成",
        }
    }

    fn started(self, request_id: String, session_id: String) -> AgentUpdate {
        match self {
            Self::QuickEdit => AgentUpdate::QuickEditStarted {
                request_id,
                session_id,
            },
            Self::CommitMessage => AgentUpdate::CommitMessageStarted {
                request_id,
                session_id,
            },
        }
    }

    fn accepted(self, request_id: String) -> AgentUpdate {
        match self {
            Self::QuickEdit => AgentUpdate::QuickEditAccepted { request_id },
            Self::CommitMessage => AgentUpdate::CommitMessageAccepted { request_id },
        }
    }

    fn failed(self, request_id: String, message: String) -> AgentUpdate {
        match self {
            Self::QuickEdit => AgentUpdate::QuickEditFailed {
                request_id,
                message,
            },
            Self::CommitMessage => AgentUpdate::CommitMessageFailed {
                request_id,
                message,
            },
        }
    }
}

struct IsolatedContext<'a> {
    directory: &'a Path,
    info: &'a RuntimeInfo,
    service: &'a mut Option<ManagedService>,
    selected_model: Option<&'a AgentModel>,
    emit: &'a Emit,
}

fn start_isolated_prompt(
    context: IsolatedContext<'_>,
    kind: IsolatedPromptKind,
    request_id: String,
    prompt: AgentPrompt,
) {
    let IsolatedContext {
        directory,
        info,
        service,
        selected_model,
        emit,
    } = context;
    if !connect_if_needed(directory, info, emit, service) {
        emit(kind.failed(request_id, "连接到 deveco-code 服务失败".to_owned()));
        return;
    }
    let Some(connected) = service.as_ref() else {
        emit(kind.failed(request_id, "deveco-code 服务当前不可用".to_owned()));
        return;
    };
    let isolated_session = match connected.client.create_session(kind.session_title()) {
        Ok(session_id) => session_id,
        Err(error) => {
            emit(kind.failed(request_id, format!("创建{}会话失败: {error}", kind.label())));
            return;
        }
    };
    emit(kind.started(request_id.clone(), isolated_session.clone()));
    match connected
        .client
        .prompt_async(&isolated_session, &prompt, selected_model, None, None)
    {
        Ok(()) => emit(kind.accepted(request_id)),
        Err(error) => {
            let _ = connected.client.delete_session(&isolated_session);
            emit(kind.failed(request_id, format!("发送{}请求失败: {error}", kind.label())));
        }
    }
}

fn finish_isolated_session(service: &Option<ManagedService>, session_id: &str) {
    if let Some(connected) = service.as_ref() {
        let _ = connected.client.abort(session_id);
        let _ = connected.client.delete_session(session_id);
    }
}

fn load_models(
    service: &ManagedService,
    emit: &Emit,
    models: &mut Vec<AgentModel>,
    selected_model: &mut Option<AgentModel>,
    preference: Option<&(String, String)>,
) {
    match service.client.list_models() {
        Ok(loaded) => {
            let current = (*selected_model).clone();
            *selected_model = resolve_model_selection(&loaded, preference, current.as_ref());
            *models = loaded.clone();
            emit(AgentUpdate::ModelsLoaded(loaded));
        }
        Err(error) => {
            emit(AgentUpdate::Log(format!(
                "读取模型列表失败（将使用服务默认模型）: {error}"
            )));
            emit(AgentUpdate::ModelsLoadFailed(error.to_string()));
        }
    }
}

fn normalized_variant<'a>(
    selected_model: Option<&AgentModel>,
    variant: Option<&'a str>,
) -> Option<&'a str> {
    let variant = variant?.trim();
    if variant.is_empty() || variant == "default" {
        return None;
    }
    selected_model
        .is_some_and(|model| model.supports_variant(variant))
        .then_some(variant)
}

fn normalize_selected_variant(
    selected_model: &Option<AgentModel>,
    selected_variant: &mut Option<String>,
) {
    if normalized_variant(selected_model.as_ref(), selected_variant.as_deref()).is_none() {
        *selected_variant = None;
    }
}

fn load_provider_auth(service: &ManagedService, emit: &Emit) {
    match service.client.list_provider_auth() {
        Ok(providers) => emit(AgentUpdate::ProviderAuthLoaded(providers)),
        Err(error) => emit(AgentUpdate::ProviderAuthLoadFailed(format!(
            "读取凭证配置失败: {}",
            redact_auth_secrets(&error.to_string(), &[])
        ))),
    }
}

fn auth_secret_values(api_key: &str, inputs: &[(String, String)]) -> Vec<String> {
    let mut secrets = Vec::new();
    if !api_key.trim().is_empty() {
        secrets.push(api_key.trim().to_owned());
    }
    for (key, value) in inputs {
        if auth_key_is_sensitive(key) && !value.trim().is_empty() {
            let value = value.trim().to_owned();
            if !secrets.contains(&value) {
                secrets.push(value);
            }
        }
    }
    secrets
}

fn auth_key_is_sensitive(key: &str) -> bool {
    let normalized = key
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect::<String>();
    [
        "key",
        "token",
        "secret",
        "password",
        "passwd",
        "credential",
        "cookie",
        "authorization",
    ]
    .iter()
    .any(|needle| normalized.contains(needle))
}

fn redact_auth_secrets(message: &str, secrets: &[String]) -> String {
    let mut redacted = message.to_owned();
    for secret in secrets.iter().filter(|secret| secret.chars().count() >= 4) {
        redacted = redacted.replace(secret, "[REDACTED]");
    }
    redacted
}

fn load_mention_catalog(service: &ManagedService, emit: &Emit) {
    match service.client.list_skills() {
        Ok(skills) => emit(AgentUpdate::SkillsLoaded(skills)),
        Err(error) => emit(AgentUpdate::Log(format!(
            "读取技能列表失败（@ 技能引用暂不可用）: {error}"
        ))),
    }
    match service.client.list_agents() {
        Ok((modes, subagents)) => {
            emit(AgentUpdate::ModesLoaded(modes));
            emit(AgentUpdate::SubagentsLoaded(subagents));
        }
        Err(error) => emit(AgentUpdate::Log(format!(
            "读取 Agent 列表失败（模式选择与 @ 子 Agent 引用暂不可用）: {error}"
        ))),
    }
    match service.client.list_commands() {
        Ok(commands) => emit(AgentUpdate::CommandsLoaded(commands)),
        Err(error) => emit(AgentUpdate::Log(format!(
            "读取命令列表失败（/ 命令暂不可用）: {error}"
        ))),
    }
    load_sessions(service, emit);
    load_mcp_catalog(service, emit);
}

fn load_mcp_catalog(service: &ManagedService, emit: &Emit) {
    match service.client.list_mcp_servers() {
        Ok(servers) => emit(AgentUpdate::McpLoaded(servers)),
        Err(error) => emit(AgentUpdate::McpLoadFailed(format!(
            "读取 MCP 服务状态失败: {error}"
        ))),
    }
}

fn load_sessions(service: &ManagedService, emit: &Emit) {
    match service.client.list_sessions() {
        Ok(sessions) => emit(AgentUpdate::SessionsLoaded(sessions)),
        Err(error) => emit(AgentUpdate::Log(format!(
            "读取远端会话列表失败（@ 会话引用暂不可用）: {error}"
        ))),
    }
}

fn resolve_model_selection(
    models: &[AgentModel],
    preference: Option<&(String, String)>,
    current: Option<&AgentModel>,
) -> Option<AgentModel> {
    current
        .and_then(|selected| {
            models
                .iter()
                .find(|model| model.same_model(selected))
                .cloned()
        })
        .or_else(|| {
            preference.and_then(|(provider_id, model_id)| {
                models
                    .iter()
                    .find(|model| {
                        model.provider_id == provider_id.as_str()
                            && model.model_id == model_id.as_str()
                    })
                    .cloned()
            })
        })
        .or_else(|| AgentModel::preferred_initial(models))
}

fn emit_agreement(service: &ManagedService, emit: &Emit) {
    match service.client.product_agreement() {
        Ok(agreement) => emit(AgentUpdate::Agreement(agreement)),
        Err(error) => emit(AgentUpdate::Log(format!("读取服务协议状态失败: {error}"))),
    }
}

fn connect_service(
    directory: &Path,
    info: &RuntimeInfo,
    emit: &Emit,
) -> Result<ManagedService, AgentError> {
    let attached = configured_attached_service()?;
    if !info.http_service && attached.is_none() {
        return Err(AgentError::Unavailable(info.detail.clone()));
    }
    let service = if let Some(attached) = attached {
        emit(AgentUpdate::Starting {
            executable: format!("deveco-code HTTP · http://127.0.0.1:{}", attached.port),
        });
        ManagedService::attach(attached, directory.to_path_buf())?
    } else {
        let executable = info
            .executable
            .as_deref()
            .map(PathBuf::from)
            .ok_or_else(|| AgentError::Unavailable(info.detail.clone()))?;
        emit(AgentUpdate::Starting {
            executable: executable.to_string_lossy().into_owned(),
        });
        ManagedService::start(
            &ServiceConfig {
                executable,
                working_dir: directory.to_path_buf(),
            },
            Arc::clone(emit),
        )?
    };
    let client = service.client.clone();
    let event_stop = service.event_stop_token();
    let event_emit = Arc::clone(emit);
    let _ = thread::Builder::new()
        .name("deveco-code-events".to_owned())
        .spawn(move || listen_events(client, event_emit, event_stop));
    Ok(service)
}

const EVENT_RECONNECT_MIN: Duration = Duration::from_secs(1);
const EVENT_RECONNECT_MAX: Duration = Duration::from_secs(16);

fn listen_events(client: DevEcoClient, emit: Emit, stopped: Arc<AtomicBool>) {
    let mut delay = EVENT_RECONNECT_MIN;
    let mut filter = EventFilter::default();
    while !stopped.load(Ordering::SeqCst) {
        match client.subscribe() {
            Ok(mut body) => {
                let _ = body.set_read_timeout(Some(Duration::from_millis(400)));
                match consume_event_stream(&mut body, &emit, &stopped, &mut filter) {
                    Ok(received) => {
                        if received > 0 {
                            delay = EVENT_RECONNECT_MIN;
                        }
                        if !stopped.load(Ordering::SeqCst) {
                            emit(AgentUpdate::Log(format!(
                                "HTTP 事件流已断开，{} 秒后重连",
                                delay.as_secs()
                            )));
                        }
                    }
                    Err(error) => {
                        if stopped.load(Ordering::SeqCst) {
                            break;
                        }
                        emit(AgentUpdate::Log(format!(
                            "HTTP 事件流中断（{error}），{} 秒后重连",
                            delay.as_secs()
                        )));
                    }
                }
                if stopped.load(Ordering::SeqCst) {
                    break;
                }
            }
            Err(error) => {
                if stopped.load(Ordering::SeqCst) {
                    break;
                }
                emit(AgentUpdate::Log(format!(
                    "订阅 HTTP 事件流失败（{} 秒后重试）: {error}",
                    delay.as_secs()
                )));
            }
        }
        sleep_unless_stopped(delay, &stopped);
        delay = (delay * 2).min(EVENT_RECONNECT_MAX);
    }
}

fn consume_event_stream(
    body: &mut impl Read,
    emit: &Emit,
    stopped: &AtomicBool,
    filter: &mut EventFilter,
) -> std::io::Result<usize> {
    let mut received = 0_usize;
    let mut bytes = [0_u8; 4096];
    let mut pending = Vec::new();
    let mut data_lines: Vec<String> = Vec::new();
    while !stopped.load(Ordering::SeqCst) {
        let count = match body.read(&mut bytes) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::Interrupted
                        | std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        received += count;
        pending.extend_from_slice(&bytes[..count]);
        while let Some(position) = pending.iter().position(|byte| *byte == b'\n') {
            let raw_line: Vec<u8> = pending.drain(..=position).collect();
            let line = String::from_utf8_lossy(&raw_line);
            let line = line.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                if !data_lines.is_empty() {
                    let data = data_lines.join("\n");
                    data_lines.clear();
                    if !stopped.load(Ordering::SeqCst)
                        && let Some(update) = filter.project(&data)
                    {
                        emit(update);
                    }
                }
            } else if let Some(data) = parse_sse_line(line) {
                data_lines.push(data.to_owned());
            }
        }
    }
    Ok(received)
}

fn resolve_request_session(explicit: Option<String>, active: Option<&str>) -> Option<String> {
    explicit
        .filter(|session_id| !session_id.trim().is_empty())
        .or_else(|| {
            active
                .map(str::trim)
                .filter(|session_id| !session_id.is_empty())
                .map(ToOwned::to_owned)
        })
}

fn sleep_unless_stopped(delay: Duration, stopped: &AtomicBool) {
    let deadline = std::time::Instant::now() + delay;
    while !stopped.load(Ordering::SeqCst) {
        let now = std::time::Instant::now();
        if now >= deadline {
            break;
        }
        thread::sleep((deadline - now).min(Duration::from_millis(100)));
    }
}

pub(crate) fn extract_error_message(properties: &serde_json::Value) -> String {
    let error = &properties["error"];
    for candidate in [&error["data"]["message"], &error["message"], &error["data"]] {
        if let Some(message) = candidate.as_str() {
            return message.to_owned();
        }
    }
    let fallback = error.to_string();
    if fallback.is_empty() || fallback == "null" {
        "Agent 会话发生错误".to_owned()
    } else if fallback.chars().count() > 240 {
        format!("{}…", fallback.chars().take(240).collect::<String>())
    } else {
        fallback
    }
}

pub(crate) fn extract_error_reference(properties: &serde_json::Value) -> Option<String> {
    let error = &properties["error"];
    [&error["data"]["ref"], &error["ref"]]
        .into_iter()
        .find_map(|candidate| candidate.as_str())
        .map(str::trim)
        .filter(|reference| !reference.is_empty())
        .map(ToOwned::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(
        provider_id: &str,
        provider_source: &str,
        model_id: &str,
        preferred: bool,
    ) -> AgentModel {
        AgentModel {
            provider_id: provider_id.to_owned(),
            provider_name: provider_id.to_owned(),
            provider_source: provider_source.to_owned(),
            model_id: model_id.to_owned(),
            model_name: model_id.to_owned(),
            tool_call: true,
            preferred,
            custom: false,
            context_limit: None,
            variants: Vec::new(),
        }
    }

    fn sample_models() -> Vec<AgentModel> {
        vec![
            model("deveco", "config", "GLM-5.3", true),
            model("deveco", "config", "DeepSeek", false),
            model("alibaba-cn", "api", "qwen", true),
        ]
    }

    #[test]
    fn resolves_official_preferred_model_without_saved_preference() {
        let models = sample_models();
        let selected = resolve_model_selection(&models, None, None).unwrap();
        assert_eq!(selected.provider_id, "deveco");
        assert_eq!(selected.model_id, "GLM-5.3");
    }

    #[test]
    fn honors_saved_model_preference_when_available() {
        let models = sample_models();
        let preference = ("alibaba-cn".to_owned(), "qwen".to_owned());
        let selected = resolve_model_selection(&models, Some(&preference), None).unwrap();
        assert_eq!(selected.provider_id, "alibaba-cn");
        assert_eq!(selected.model_id, "qwen");
    }

    #[test]
    fn falls_back_to_official_model_when_saved_preference_disappears() {
        let models = sample_models();
        let preference = ("removed-provider".to_owned(), "gone".to_owned());
        let selected = resolve_model_selection(&models, Some(&preference), None).unwrap();
        assert_eq!(selected.provider_id, "deveco");
        assert_eq!(selected.model_id, "GLM-5.3");
    }

    #[test]
    fn keeps_current_model_when_catalog_refreshes() {
        let models = sample_models();
        let current = model("deveco", "config", "DeepSeek", false);
        let preference = ("deveco".to_owned(), "GLM-5.3".to_owned());
        let selected = resolve_model_selection(&models, Some(&preference), Some(&current)).unwrap();
        assert_eq!(selected.model_id, "DeepSeek");
    }

    #[test]
    fn only_sends_variants_supported_by_the_selected_model() {
        let mut selected = model("deveco", "config", "DeepSeek", false);
        selected.variants = vec!["low".to_owned(), "high".to_owned()];
        assert_eq!(
            normalized_variant(Some(&selected), Some(" high ")),
            Some("high")
        );
        assert_eq!(normalized_variant(Some(&selected), Some("default")), None);
        assert_eq!(normalized_variant(Some(&selected), Some("xhigh")), None);
        assert_eq!(normalized_variant(None, Some("high")), None);
    }

    #[test]
    fn replies_keep_the_explicit_child_session_and_fall_back_only_when_missing() {
        assert_eq!(
            resolve_request_session(Some("ses_child".to_owned()), Some("ses_parent")),
            Some("ses_child".to_owned())
        );
        assert_eq!(
            resolve_request_session(None, Some("ses_parent")),
            Some("ses_parent".to_owned())
        );
        assert_eq!(
            resolve_request_session(Some("  ".to_owned()), Some("ses_parent")),
            Some("ses_parent".to_owned())
        );
        assert_eq!(resolve_request_session(None, None), None);
    }

    #[test]
    fn redacts_auth_secrets_from_runtime_errors() {
        let inputs = vec![
            ("apiKey".to_owned(), "sk-live-secret-value".to_owned()),
            ("instanceUrl".to_owned(), "https://example.test".to_owned()),
        ];
        let secrets = auth_secret_values("", &inputs);
        let message = redact_auth_secrets(
            "HTTP 401: Invalid key sk-live-secret-value at https://example.test",
            &secrets,
        );
        assert!(!message.contains("sk-live-secret-value"));
        assert!(message.contains("[REDACTED]"));
        assert!(message.contains("https://example.test"));
        assert_eq!(
            redact_auth_secrets("HTTP 401: token-123", &["token-123".to_owned()]),
            "HTTP 401: [REDACTED]"
        );
    }
}
