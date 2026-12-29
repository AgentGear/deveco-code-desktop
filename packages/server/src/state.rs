use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::auth::AuthStore;
use crate::config::ServerConfig;
use crate::deveco::PendingLogin;
use crate::events::EventBus;
use crate::mcp::McpManager;
use crate::providers::{Catalog, ResolvedModel};
use crate::store::Store;

const PERMISSION_TIMEOUT: Duration = Duration::from_secs(15 * 60);

pub enum PendingKind {
    Permission { reply: Sender<String> },
    Question { reply: Sender<Vec<Vec<String>>> },
}

pub struct PendingRequest {
    pub session_id: String,
    pub kind: PendingKind,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AgreementState {
    pub accepted: bool,
    pub accepted_at: Option<u64>,
}

/// Shared state for the HTTP handlers and the per-session agent threads.
pub struct AppState {
    config: ServerConfig,
    store: Mutex<Store>,
    auth: Mutex<AuthStore>,
    catalog: Arc<Catalog>,
    events: EventBus,
    runs: Mutex<HashMap<String, Arc<AtomicBool>>>,
    pending: Mutex<HashMap<String, PendingRequest>>,
    mcp: McpManager,
    deveco_login: Mutex<Option<Arc<PendingLogin>>>,
    deveco_provider: Mutex<Option<Value>>,
    agreement: Mutex<AgreementState>,
}

impl AppState {
    pub fn new(config: ServerConfig) -> Arc<Self> {
        let store = Store::open(config.store_path());
        let auth = AuthStore::open(config.auth_path());
        let catalog = Arc::new(Catalog::load(config.models_path.as_deref()));
        let agreement = load_agreement(&config);
        let data_dir = config.data_dir.clone();
        Arc::new(Self {
            config,
            store: Mutex::new(store),
            auth: Mutex::new(auth),
            catalog,
            events: EventBus::new(),
            runs: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            mcp: McpManager::new(data_dir),
            deveco_login: Mutex::new(None),
            deveco_provider: Mutex::new(None),
            agreement: Mutex::new(agreement),
        })
    }

    pub fn config(&self) -> &ServerConfig {
        &self.config
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub fn providers_response(&self, directory: &Path) -> Value {
        let mut response = crate::providers::providers_response(
            self.config(),
            &self.catalog,
            &self.auth(),
            directory,
        );
        crate::deveco::augment_providers_response(self, &mut response);
        response
    }

    pub fn resolve_model(
        &self,
        directory: &Path,
        session_id: &str,
        provider_id: &str,
        model_id: &str,
    ) -> Result<ResolvedModel, String> {
        if provider_id == crate::deveco::PROVIDER_ID {
            crate::deveco::resolve_model(self, session_id, model_id)
        } else {
            crate::providers::resolve_model(
                self.config(),
                &self.catalog,
                &self.auth(),
                directory,
                provider_id,
                model_id,
            )
        }
    }

    pub fn events(&self) -> &EventBus {
        &self.events
    }

    pub fn store(&self) -> MutexGuard<'_, Store> {
        self.store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn auth(&self) -> MutexGuard<'_, AuthStore> {
        self.auth
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn agreement(&self) -> AgreementState {
        *self
            .agreement
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn set_agreement(&self, accepted_at: u64) {
        {
            let mut agreement = self
                .agreement
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            agreement.accepted = true;
            agreement.accepted_at = Some(accepted_at);
        }
        let path = self.config.agreement_path();
        if let Some(parent) = path.parent()
            && let Err(error) = fs::create_dir_all(parent)
        {
            eprintln!("deveco-server: failed to create agreement dir: {error}");
            return;
        }
        let body = json!({ "version": "1", "acceptedAt": accepted_at });
        if let Err(error) = fs::write(&path, body.to_string()) {
            eprintln!("deveco-server: failed to persist agreement: {error}");
        }
    }

    pub fn mcp_servers(&self, directory: &Path) -> Value {
        self.mcp.list(self.config(), directory)
    }

    pub fn mcp_add(&self, directory: &Path, name: &str, config: Value) -> Result<Value, String> {
        self.mcp.add(self.config(), directory, name, config)
    }

    pub fn mcp_connect(&self, directory: &Path, name: &str) -> Result<Value, String> {
        self.mcp.connect(self.config(), directory, name)
    }

    pub fn mcp_disconnect(&self, directory: &Path, name: &str) -> Result<Value, String> {
        self.mcp.disconnect(self.config(), directory, name)
    }

    pub fn mcp_authenticate(&self, directory: &Path, name: &str) -> Result<Value, String> {
        self.mcp.authenticate(self.config(), directory, name)
    }

    pub fn mcp_tool_definitions(&self, directory: &Path) -> Vec<Value> {
        self.mcp.tool_definitions(self.config(), directory)
    }

    pub fn mcp_has_tool(&self, directory: &Path, name: &str) -> bool {
        self.mcp.has_tool(self.config(), directory, name)
    }

    pub fn mcp_call_tool(
        &self,
        directory: &Path,
        name: &str,
        arguments: &Value,
    ) -> Result<String, String> {
        self.mcp
            .call_tool(self.config(), directory, name, arguments)
    }

    pub fn set_deveco_login(&self, pending: Arc<PendingLogin>) {
        let mut slot = self
            .deveco_login
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(previous) = slot.take() {
            previous.cancel();
        }
        *slot = Some(pending);
    }

    pub fn deveco_login(&self) -> Option<Arc<PendingLogin>> {
        self.deveco_login
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn clear_deveco_login(&self, state: &str) {
        let mut slot = self
            .deveco_login
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot
            .as_ref()
            .is_some_and(|pending| pending.state() == state)
        {
            *slot = None;
        }
    }

    pub fn cancel_deveco_login(&self) {
        if let Some(pending) = self
            .deveco_login
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            pending.cancel();
        }
    }

    pub fn deveco_provider_cache(&self) -> Option<Value> {
        self.deveco_provider
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn set_deveco_provider_cache(&self, provider: Option<Value>) {
        *self
            .deveco_provider
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = provider;
    }

    /// Register a run for a session, cancelling any previous run first.
    pub fn begin_run(&self, session_id: &str) -> Arc<AtomicBool> {
        let cancel = Arc::new(AtomicBool::new(false));
        let mut runs = self
            .runs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(previous) = runs.insert(session_id.to_owned(), Arc::clone(&cancel)) {
            previous.store(true, Ordering::SeqCst);
        }
        cancel
    }

    pub fn finish_run(&self, session_id: &str, cancel: &Arc<AtomicBool>) {
        let mut runs = self
            .runs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if runs
            .get(session_id)
            .is_some_and(|current| Arc::ptr_eq(current, cancel))
        {
            runs.remove(session_id);
        }
    }

    pub fn is_session_running(&self, session_id: &str) -> bool {
        self.runs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains_key(session_id)
    }

    /// Abort the active run and reject every pending interaction for a session.
    /// Returns the pending request ids together with whether they were questions.
    pub fn cancel_session(&self, session_id: &str) -> Vec<(String, bool)> {
        {
            let runs = self
                .runs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(cancel) = runs.get(session_id) {
                cancel.store(true, Ordering::SeqCst);
            }
        }
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let ids: Vec<String> = pending
            .iter()
            .filter(|(_, request)| request.session_id == session_id)
            .map(|(id, _)| id.clone())
            .collect();
        let mut resolved = Vec::new();
        for id in ids {
            if let Some(request) = pending.remove(&id) {
                let is_question = matches!(request.kind, PendingKind::Question { .. });
                match request.kind {
                    PendingKind::Permission { reply } => {
                        let _ = reply.send("reject".to_owned());
                    }
                    PendingKind::Question { reply } => {
                        let _ = reply.send(Vec::new());
                    }
                }
                resolved.push((id, is_question));
            }
        }
        resolved
    }

    pub fn ask_permission(
        &self,
        session_id: &str,
        request_id: &str,
        permission: &str,
        patterns: &[String],
        preview: Option<&str>,
        cancel: &AtomicBool,
    ) -> String {
        let (sender, receiver) = mpsc::channel();
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                request_id.to_owned(),
                PendingRequest {
                    session_id: session_id.to_owned(),
                    kind: PendingKind::Permission { reply: sender },
                },
            );
        let mut properties = json!({
            "id": request_id,
            "sessionID": session_id,
            "permission": permission,
            "patterns": patterns,
        });
        if let Some(preview) = preview.filter(|preview| !preview.trim().is_empty()) {
            properties["preview"] = json!(preview);
        }
        self.events.publish("permission.asked", properties);
        let deadline = Instant::now() + PERMISSION_TIMEOUT;
        loop {
            if cancel.load(Ordering::SeqCst) {
                self.pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(request_id);
                return "reject".to_owned();
            }
            if Instant::now() >= deadline {
                self.pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(request_id);
                return "reject".to_owned();
            }
            match receiver.recv_timeout(Duration::from_millis(120)) {
                Ok(reply) => return reply,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return "reject".to_owned(),
            }
        }
    }

    pub fn ask_question(
        &self,
        session_id: &str,
        request_id: &str,
        questions: &[Value],
        cancel: &AtomicBool,
    ) -> Result<Vec<Vec<String>>, String> {
        let (sender, receiver) = mpsc::channel();
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                request_id.to_owned(),
                PendingRequest {
                    session_id: session_id.to_owned(),
                    kind: PendingKind::Question { reply: sender },
                },
            );
        self.events.publish(
            "question.asked",
            json!({
                "id": request_id,
                "sessionID": session_id,
                "questions": questions,
            }),
        );
        let deadline = Instant::now() + PERMISSION_TIMEOUT;
        loop {
            if cancel.load(Ordering::SeqCst) {
                self.pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(request_id);
                return Err("已取消".to_owned());
            }
            if Instant::now() >= deadline {
                self.pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(request_id);
                return Err("等待用户回答超时".to_owned());
            }
            match receiver.recv_timeout(Duration::from_millis(120)) {
                Ok(answers) if answers.is_empty() => return Err("用户取消了问题".to_owned()),
                Ok(answers) => return Ok(answers),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("用户取消了问题".to_owned());
                }
            }
        }
    }

    pub fn reply_permission(
        &self,
        request_id: &str,
        reply: &str,
    ) -> Result<Option<String>, String> {
        let request = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(request_id);
        let Some(request) = request else {
            return Ok(None);
        };
        match request.kind {
            PendingKind::Permission { reply: sender } => {
                let _ = sender.send(reply.to_owned());
                Ok(Some(request.session_id))
            }
            PendingKind::Question { reply: sender } => {
                self.pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .insert(
                        request_id.to_owned(),
                        PendingRequest {
                            session_id: request.session_id,
                            kind: PendingKind::Question { reply: sender },
                        },
                    );
                Err("该请求不是权限请求".to_owned())
            }
        }
    }

    pub fn reply_question(
        &self,
        request_id: &str,
        answers: &[Vec<String>],
    ) -> Result<Option<String>, String> {
        let request = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(request_id);
        let Some(request) = request else {
            return Ok(None);
        };
        match request.kind {
            PendingKind::Question { reply: sender } => {
                let _ = sender.send(answers.to_vec());
                Ok(Some(request.session_id))
            }
            PendingKind::Permission { reply: sender } => {
                self.pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .insert(
                        request_id.to_owned(),
                        PendingRequest {
                            session_id: request.session_id,
                            kind: PendingKind::Permission { reply: sender },
                        },
                    );
                Err("该请求不是问答请求".to_owned())
            }
        }
    }
}

fn load_agreement(config: &ServerConfig) -> AgreementState {
    let path = config.agreement_path();
    if let Ok(text) = fs::read_to_string(&path)
        && let Ok(value) = serde_json::from_str::<Value>(&text)
        && value["version"].as_str() == Some("1")
    {
        return AgreementState {
            accepted: true,
            accepted_at: value["acceptedAt"].as_u64(),
        };
    }
    // Legacy locations used by the upstream Bun server.
    let legacy = [
        config.data_dir.join("product-agreement.json"),
        config
            .data_dir
            .join("server")
            .join("product-agreement.json"),
    ];
    for candidate in legacy {
        if let Ok(text) = fs::read_to_string(&candidate)
            && let Ok(value) = serde_json::from_str::<Value>(&text)
            && value["version"].as_str() == Some("1")
        {
            return AgreementState {
                accepted: true,
                accepted_at: value["acceptedAt"].as_u64(),
            };
        }
    }
    AgreementState::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> Arc<AppState> {
        let mut config = ServerConfig::from_env();
        let dir = std::env::temp_dir().join(format!(
            "deveco-server-state-{}-{}",
            std::process::id(),
            crate::ids::now_ms()
        ));
        config.data_dir = dir;
        config.password = None;
        AppState::new(config)
    }

    #[test]
    fn permission_reply_wakes_the_waiter() {
        let state = state();
        let session = "ses_test";
        let cancel = AtomicBool::new(false);
        let responder = Arc::clone(&state);
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            responder.reply_permission("per_test", "once").unwrap();
        });
        let reply = state.ask_permission(
            session,
            "per_test",
            "bash",
            &["ls".to_owned()],
            None,
            &cancel,
        );
        thread.join().unwrap();
        assert_eq!(reply, "once");
    }

    #[test]
    fn cancelling_a_session_rejects_pending_requests() {
        let state = state();
        let session = "ses_cancel";
        let cancel = state.begin_run(session);
        let responder = Arc::clone(&state);
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            responder.cancel_session(session);
        });
        let reply = state.ask_permission(session, "per_cancel", "bash", &[], None, &cancel);
        thread.join().unwrap();
        assert_eq!(reply, "reject");
        assert!(cancel.load(Ordering::SeqCst));
    }
}
