use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;

use serde_json::{Value, json};

/// Provider credentials persisted as `auth.json` (`{ provider: { type, key } }`).
#[derive(Default)]
pub struct AuthStore {
    path: PathBuf,
    entries: BTreeMap<String, Value>,
}

impl AuthStore {
    pub fn open(path: PathBuf) -> Self {
        let entries = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<BTreeMap<String, Value>>(&text).ok())
            .unwrap_or_default();
        Self { path, entries }
    }

    pub fn save(&self) -> io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_vec_pretty(&self.entries).map_err(io::Error::other)?;
        fs::write(&self.path, body)
    }

    pub fn set_api_key(&mut self, provider: &str, key: &str, metadata: Option<&Value>) {
        let mut entry = json!({ "type": "api", "key": key });
        if let Some(metadata) = metadata {
            entry["metadata"] = metadata.clone();
        }
        self.entries.insert(provider.to_owned(), entry);
    }

    pub fn set(&mut self, provider: &str, value: Value) {
        self.entries.insert(provider.to_owned(), value);
    }

    pub fn remove(&mut self, provider: &str) -> bool {
        self.entries.remove(provider).is_some()
    }

    pub fn get(&self, provider: &str) -> Option<&Value> {
        self.entries.get(provider)
    }

    pub fn api_key(&self, provider: &str) -> Option<String> {
        let entry = self.entries.get(provider)?;
        entry["key"]
            .as_str()
            .filter(|key| !key.trim().is_empty())
            .map(ToOwned::to_owned)
    }

    pub fn has_credentials(&self, provider: &str) -> bool {
        self.entries
            .get(provider)
            .is_some_and(|entry| match entry["type"].as_str() {
                Some("oauth") => entry["access"]
                    .as_str()
                    .is_some_and(|access| !access.trim().is_empty()),
                _ => entry["key"]
                    .as_str()
                    .is_some_and(|key| !key.trim().is_empty()),
            })
    }

    pub fn list_json(&self) -> Value {
        Value::Array(
            self.entries
                .iter()
                .map(|(provider, entry)| {
                    json!({
                        "providerID": provider,
                        "type": entry["type"].as_str().unwrap_or("api"),
                    })
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_keys_round_trip() {
        let path = std::env::temp_dir().join(format!(
            "deveco-server-auth-{}-{}.json",
            std::process::id(),
            crate::ids::now_ms()
        ));
        let mut store = AuthStore::open(path.clone());
        store.set_api_key("deepseek", "sk-test", None);
        assert_eq!(store.api_key("deepseek").as_deref(), Some("sk-test"));
        assert_eq!(store.list_json()[0]["providerID"], "deepseek");
        assert_eq!(store.list_json()[0]["type"], "api");
        store.save().unwrap();
        let reopened = AuthStore::open(path.clone());
        assert_eq!(reopened.api_key("deepseek").as_deref(), Some("sk-test"));
        let _ = fs::remove_file(path);
    }
}
