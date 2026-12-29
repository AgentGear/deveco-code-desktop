use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::now_ms;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StoredMessage {
    pub info: Value,
    #[serde(default)]
    pub parts: Vec<Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StoredSession {
    pub info: Value,
    #[serde(default)]
    pub messages: Vec<StoredMessage>,
}

impl StoredSession {
    pub fn id(&self) -> &str {
        self.info["id"].as_str().unwrap_or_default()
    }

    pub fn directory(&self) -> &str {
        self.info["directory"].as_str().unwrap_or_default()
    }

    pub fn is_busy(&self) -> bool {
        self.info["time"]["compacting"].as_u64().is_some()
    }

    pub fn message(&self, message_id: &str) -> Option<&StoredMessage> {
        self.messages
            .iter()
            .find(|message| message.info["id"].as_str() == Some(message_id))
    }

    pub fn message_mut(&mut self, message_id: &str) -> Option<&mut StoredMessage> {
        self.messages
            .iter_mut()
            .find(|message| message.info["id"].as_str() == Some(message_id))
    }
}

/// Durable session store backed by a single JSON document.
pub struct Store {
    path: PathBuf,
    sessions: BTreeMap<String, StoredSession>,
}

impl Store {
    pub fn open(path: PathBuf) -> Self {
        let sessions = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<BTreeMap<String, StoredSession>>(&text).ok())
            .unwrap_or_default();
        Self { path, sessions }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn persist(&self) -> io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_vec(&self.sessions).map_err(io::Error::other)?;
        let temporary = self.path.with_extension("json.tmp");
        fs::write(&temporary, body)?;
        fs::rename(&temporary, &self.path)?;
        Ok(())
    }

    pub fn persist_quietly(&self) {
        if let Err(error) = self.persist() {
            eprintln!(
                "deveco-server: failed to persist session store {}: {error}",
                self.path.display()
            );
        }
    }

    pub fn insert_session(&mut self, info: Value) {
        let id = info["id"].as_str().unwrap_or_default().to_owned();
        self.sessions.insert(
            id,
            StoredSession {
                info,
                messages: Vec::new(),
            },
        );
    }

    pub fn get(&self, session_id: &str) -> Option<&StoredSession> {
        self.sessions.get(session_id)
    }

    pub fn get_mut(&mut self, session_id: &str) -> Option<&mut StoredSession> {
        self.sessions.get_mut(session_id)
    }

    pub fn remove(&mut self, session_id: &str) -> Option<StoredSession> {
        self.sessions.remove(session_id)
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    pub fn list(&self, directory: Option<&str>) -> Vec<Value> {
        let mut sessions: Vec<&Value> = self
            .sessions
            .values()
            .map(|session| &session.info)
            // Subagent child sessions (`task` tool) stay addressable by id but
            // never show up as top-level conversations.
            .filter(|info| !info["metadata"]["deveco_subtask"].is_object())
            .filter(|info| match directory {
                Some(directory) => info["directory"].as_str() == Some(directory),
                None => true,
            })
            .collect();
        sessions.sort_by(|left, right| {
            let left_time = left["time"]["updated"].as_u64().unwrap_or_default();
            let right_time = right["time"]["updated"].as_u64().unwrap_or_default();
            right_time
                .cmp(&left_time)
                .then_with(|| left["id"].as_str().cmp(&right["id"].as_str()))
        });
        sessions.into_iter().cloned().collect()
    }

    pub fn messages_json(&self, session_id: &str) -> Option<Vec<Value>> {
        let session = self.sessions.get(session_id)?;
        Some(
            session
                .messages
                .iter()
                .map(|message| {
                    serde_json::json!({
                        "info": message.info,
                        "parts": message.parts,
                    })
                })
                .collect(),
        )
    }

    pub fn add_message(&mut self, session_id: &str, info: Value, parts: Vec<Value>) -> bool {
        let Some(session) = self.sessions.get_mut(session_id) else {
            return false;
        };
        session.messages.push(StoredMessage { info, parts });
        Self::touch_session(session);
        true
    }

    pub fn find_part_mut(
        &mut self,
        session_id: &str,
        message_id: &str,
        part_id: &str,
    ) -> Option<&mut Value> {
        let session = self.sessions.get_mut(session_id)?;
        let message = session.message_mut(message_id)?;
        message
            .parts
            .iter_mut()
            .find(|part| part["id"].as_str() == Some(part_id))
    }

    pub fn append_part(&mut self, session_id: &str, message_id: &str, part: Value) -> bool {
        let Some(session) = self.sessions.get_mut(session_id) else {
            return false;
        };
        let Some(message) = session.message_mut(message_id) else {
            return false;
        };
        message.parts.push(part);
        Self::touch_session(session);
        true
    }

    pub fn touch(&mut self, session_id: &str) {
        if let Some(session) = self.sessions.get_mut(session_id) {
            Self::touch_session(session);
        }
    }

    fn touch_session(session: &mut StoredSession) {
        let now = now_ms();
        if let Some(time) = session.info["time"].as_object_mut() {
            time.insert("updated".to_owned(), Value::from(now));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol;

    fn temp_store(label: &str) -> Store {
        let path = std::env::temp_dir().join(format!(
            "deveco-server-store-{label}-{}-{}.json",
            std::process::id(),
            now_ms()
        ));
        Store::open(path)
    }

    #[test]
    fn persists_sessions_and_messages_across_reopen() {
        let mut store = temp_store("roundtrip");
        let info = protocol::new_session("/tmp/demo", "Persisted", "build");
        let session_id = info["id"].as_str().unwrap().to_owned();
        store.insert_session(info);
        let message = protocol::new_user_message(&session_id, "build", "deepseek", "v4", None);
        let message_id = message["id"].as_str().unwrap().to_owned();
        assert!(store.add_message(
            &session_id,
            message,
            vec![protocol::text_part(&session_id, &message_id, "hello")]
        ));
        store.persist().unwrap();

        let reopened = Store::open(store.path().to_path_buf());
        let session = reopened.get(&session_id).expect("session persisted");
        assert_eq!(session.info["title"], "Persisted");
        assert_eq!(session.messages.len(), 1);
        assert_eq!(session.messages[0].parts[0]["text"], "hello");
        let _ = fs::remove_file(store.path());
    }

    #[test]
    fn list_filters_by_directory_and_sorts_by_update_time() {
        let mut store = temp_store("list");
        let older = protocol::new_session("/work/a", "Older", "build");
        let newer = protocol::new_session("/work/a", "Newer", "build");
        let other = protocol::new_session("/work/b", "Other", "build");
        let older_id = older["id"].as_str().unwrap().to_owned();
        let newer_id = newer["id"].as_str().unwrap().to_owned();
        store.insert_session(older);
        store.insert_session(newer);
        store.insert_session(other);
        if let Some(session) = store.get_mut(&older_id) {
            session.info["time"]["updated"] = Value::from(9_999_999_999_999_u64);
        }
        let listed = store.list(Some("/work/a"));
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0]["id"], older_id);
        assert_eq!(listed[1]["id"], newer_id);
        assert_eq!(store.list(None).len(), 3);
    }

    #[test]
    fn removes_sessions() {
        let mut store = temp_store("remove");
        let info = protocol::new_session("/tmp/demo", "Gone", "build");
        let id = info["id"].as_str().unwrap().to_owned();
        store.insert_session(info);
        assert!(store.remove(&id).is_some());
        assert!(store.get(&id).is_none());
        assert!(store.is_empty());
    }

    #[test]
    fn list_hides_subtask_child_sessions_but_keeps_them_addressable() {
        let mut store = temp_store("subtask");
        let parent = protocol::new_session("/work/a", "Parent", "build");
        let parent_id = parent["id"].as_str().unwrap().to_owned();
        let mut child = protocol::new_session("/work/a", "扫描入口", "explore");
        child["metadata"] = serde_json::json!({
            "deveco_subtask": { "parent": parent_id, "agent": "explore" }
        });
        let child_id = child["id"].as_str().unwrap().to_owned();
        store.insert_session(parent);
        store.insert_session(child);
        let listed = store.list(Some("/work/a"));
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["id"], parent_id);
        assert_eq!(store.list(None).len(), 1);
        assert!(store.get(&child_id).is_some());
        assert_eq!(store.messages_json(&child_id).map(|m| m.len()), Some(0));
    }
}
