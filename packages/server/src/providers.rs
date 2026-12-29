//! Provider catalog, credentials and model resolution.
//!
//! The catalog follows the `models.dev` layout vendored from deveco-code;
//! configuration and stored credentials layer on top of it.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::auth::AuthStore;
use crate::config::ServerConfig;

pub const MAX_CUSTOM_PROVIDER_ID_CHARS: usize = 64;
pub const MAX_CUSTOM_MODEL_ID_CHARS: usize = 200;

#[derive(Clone, Debug, Default)]
pub struct Catalog {
    providers: Map<String, Value>,
}

impl Catalog {
    pub fn load(path: Option<&Path>) -> Self {
        let Some(path) = path else {
            return Self::default();
        };
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            return Self::default();
        };
        Self {
            providers: value.as_object().cloned().unwrap_or_default(),
        }
    }

    pub fn provider(&self, id: &str) -> Option<&Value> {
        self.providers.get(id)
    }

    pub fn is_empty(&self) -> bool {
        self.providers.is_empty()
    }

    pub fn len(&self) -> usize {
        self.providers.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Value)> {
        self.providers.iter()
    }
}

fn strip_jsonc(text: &str) -> String {
    // Tolerate // and /* */ comments plus trailing commas in config files.
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;
    while let Some(character) = chars.next() {
        if in_string {
            output.push(character);
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                in_string = false;
            }
            continue;
        }
        match character {
            '"' => {
                in_string = true;
                output.push(character);
            }
            '/' if chars.peek() == Some(&'/') => {
                for next in chars.by_ref() {
                    if next == '\n' {
                        output.push('\n');
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut previous = '\0';
                for next in chars.by_ref() {
                    if previous == '*' && next == '/' {
                        break;
                    }
                    previous = next;
                }
            }
            _ => output.push(character),
        }
    }
    output
}

fn parse_jsonc(text: &str) -> Option<Value> {
    serde_json::from_str::<Value>(text)
        .ok()
        .or_else(|| serde_json::from_str::<Value>(&strip_jsonc(text)).ok())
}

fn read_config_file(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    parse_jsonc(&text)
}

fn merge_json(base: &mut Value, overlay: &Value) {
    match (base, overlay) {
        (Value::Object(base), Value::Object(overlay)) => {
            for (key, value) in overlay {
                match base.get_mut(key) {
                    Some(existing) => merge_json(existing, value),
                    None => {
                        base.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (base, overlay) => *base = overlay.clone(),
    }
}

fn home_config_dir() -> Option<std::path::PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        return Some(std::path::PathBuf::from(xdg).join("deveco"));
    }
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(|home| std::path::PathBuf::from(home).join(".config/deveco"))
}

/// Merge global config, project config and `DEVECO_CONFIG_CONTENT`.
pub fn load_config(config: &ServerConfig, directory: &Path) -> Value {
    let mut merged = Value::Object(Map::new());
    if let Some(home) = home_config_dir() {
        for name in ["config.json", "deveco.json", "deveco.jsonc"] {
            if let Some(value) = read_config_file(&home.join(name)) {
                merge_json(&mut merged, &value);
            }
        }
    }
    for name in ["deveco.json", "deveco.jsonc", ".deveco/deveco.json"] {
        if let Some(value) = read_config_file(&directory.join(name)) {
            merge_json(&mut merged, &value);
        }
    }
    if let Some(content) = config.config_content.as_deref()
        && let Some(value) = parse_jsonc(content)
    {
        merge_json(&mut merged, &value);
    }
    merged
}

fn provider_npm(provider: &Value) -> &str {
    provider["npm"]
        .as_str()
        .unwrap_or("@ai-sdk/openai-compatible")
}

fn default_base_url(npm: &str) -> Option<&'static str> {
    match npm {
        "@ai-sdk/openai" | "@ai-sdk/azure" => Some("https://api.openai.com/v1"),
        "@ai-sdk/anthropic" => Some("https://api.anthropic.com/v1"),
        "@ai-sdk/google" => Some("https://generativelanguage.googleapis.com/v1beta"),
        _ => None,
    }
}

fn provider_base_url(id: &str, provider: &Value) -> String {
    if let Some(url) = provider["api"].as_str().filter(|url| !url.is_empty()) {
        return url.to_owned();
    }
    if let Some(url) = provider["options"]["baseURL"]
        .as_str()
        .or_else(|| provider["options"]["baseUrl"].as_str())
        .filter(|url| !url.is_empty())
    {
        return url.to_owned();
    }
    default_base_url(provider_npm(provider))
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("https://api.{id}.com/v1"))
}

fn modalities(value: Option<&Value>) -> Value {
    let input = value.and_then(|modalities| modalities.get("input"));
    let named = |list: Option<&Value>, name: &str, fallback: bool| {
        list.and_then(Value::as_array)
            .map(|items| items.iter().any(|item| item.as_str() == Some(name)))
            .unwrap_or(fallback)
    };
    json!({
        "text": named(input, "text", true),
        "audio": named(input, "audio", false),
        "image": named(input, "image", false),
        "video": named(input, "video", false),
        "pdf": named(input, "pdf", false),
    })
}

fn output_modalities(value: Option<&Value>) -> Value {
    let named = |name: &str, fallback: bool| {
        value
            .and_then(Value::as_array)
            .map(|items| items.iter().any(|item| item.as_str() == Some(name)))
            .unwrap_or(fallback)
    };
    json!({
        "text": named("text", true),
        "audio": named("audio", false),
        "image": named("image", false),
        "video": named("video", false),
        "pdf": named("pdf", false),
    })
}

fn model_variants(model: &Value) -> Option<Value> {
    let mut variants = Map::new();
    if let Some(options) = model["reasoning_options"].as_array() {
        for option in options {
            if option["type"].as_str() == Some("effort")
                && let Some(values) = option["values"].as_array()
            {
                for value in values.iter().filter_map(Value::as_str) {
                    variants.insert(value.to_owned(), json!({ "reasoningEffort": value }));
                }
            }
        }
    }
    (!variants.is_empty()).then_some(Value::Object(variants))
}

fn number_field(value: &Value, key: &str) -> f64 {
    value[key].as_f64().unwrap_or(0.0)
}

pub(crate) fn project_model(
    provider_id: &str,
    model_id: &str,
    model: &Value,
    api: &Value,
) -> Value {
    let limit = &model["limit"];
    let cost = &model["cost"];
    let mut projected = json!({
        "id": model["id"].as_str().unwrap_or(model_id),
        "providerID": provider_id,
        "api": api,
        "name": model["name"].as_str().unwrap_or(model_id),
        "capabilities": {
            "temperature": model["temperature"].as_bool().unwrap_or(false),
            "reasoning": model["reasoning"].as_bool().unwrap_or(false),
            "attachment": model["attachment"].as_bool().unwrap_or(false),
            "toolcall": model["tool_call"].as_bool().unwrap_or(true),
            "input": modalities(model.get("modalities")),
            "output": output_modalities(model["modalities"].get("output")),
            "interleaved": model.get("interleaved").cloned().unwrap_or(Value::Bool(false)),
        },
        "cost": {
            "input": number_field(cost, "input"),
            "output": number_field(cost, "output"),
            "cache": {
                "read": number_field(cost, "cache_read"),
                "write": number_field(cost, "cache_write"),
            },
        },
        "limit": {
            "context": limit["context"].as_u64().unwrap_or(0),
            "output": limit["output"].as_u64().unwrap_or(0),
        },
        "status": "active",
        "options": {},
        "headers": {},
        "release_date": model["release_date"].as_str().unwrap_or_default(),
    });
    if let Some(family) = model["family"].as_str() {
        projected["family"] = json!(family);
    }
    if let Some(variants) = model_variants(model) {
        projected["variants"] = variants;
    }
    projected
}

fn model_is_listed(model: &Value) -> bool {
    !matches!(
        model["status"].as_str(),
        Some("deprecated" | "alpha" | "beta")
    )
}

fn config_provider<'a>(config: &'a Value, id: &str) -> Option<&'a Value> {
    config["provider"].get(id).filter(|value| value.is_object())
}

fn custom_providers_path(config: &ServerConfig) -> PathBuf {
    config.data_dir.join("custom-providers.json")
}

/// Custom providers and models added from the settings page, persisted in the service data dir.
pub(crate) fn load_custom_providers(config: &ServerConfig) -> Map<String, Value> {
    let Ok(text) = fs::read_to_string(custom_providers_path(config)) else {
        return Map::new();
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => map
            .into_iter()
            .filter(|(_, value)| value.is_object())
            .collect(),
        _ => Map::new(),
    }
}

fn save_custom_providers(
    config: &ServerConfig,
    providers: &Map<String, Value>,
) -> Result<(), String> {
    let path = custom_providers_path(config);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("无法创建模型配置目录：{error}"))?;
    }
    let body = serde_json::to_vec_pretty(&Value::Object(providers.clone()))
        .map_err(|error| format!("无法序列化模型配置：{error}"))?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, body).map_err(|error| format!("无法写入模型配置：{error}"))?;
    fs::rename(&temporary, &path).map_err(|error| format!("无法保存模型配置：{error}"))?;
    Ok(())
}

pub(crate) fn merge_custom_providers(local: &mut Value, custom: &Map<String, Value>) {
    if custom.is_empty() {
        return;
    }
    if !local.get("provider").is_some_and(Value::is_object) {
        local["provider"] = json!({});
    }
    if let Some(providers) = local["provider"].as_object_mut() {
        for (id, entry) in custom {
            match providers.get_mut(id) {
                Some(existing) => merge_json(existing, entry),
                None => {
                    providers.insert(id.clone(), entry.clone());
                }
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct CustomModelRequest {
    pub provider_id: String,
    pub provider_name: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub model_id: String,
    pub model_name: Option<String>,
    pub context_limit: Option<u64>,
}

fn normalized_provider_id(raw: &str) -> Result<String, String> {
    let id = raw.trim().to_ascii_lowercase();
    if id.is_empty() {
        return Err("请填写服务商 ID".to_owned());
    }
    if id == crate::deveco::PROVIDER_ID {
        return Err("DevEco Code 官方服务商由内置账号管理，不能作为自定义服务商".to_owned());
    }
    if id.chars().count() > MAX_CUSTOM_PROVIDER_ID_CHARS {
        return Err(format!(
            "服务商 ID 不能超过 {MAX_CUSTOM_PROVIDER_ID_CHARS} 个字符"
        ));
    }
    if !id
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return Err("服务商 ID 只能包含字母、数字、-、_ 和 .".to_owned());
    }
    Ok(id)
}

fn normalized_model_id(raw: &str) -> Result<String, String> {
    let id = raw.trim();
    if id.is_empty() {
        return Err("请填写模型 ID".to_owned());
    }
    if id.chars().count() > MAX_CUSTOM_MODEL_ID_CHARS {
        return Err(format!(
            "模型 ID 不能超过 {MAX_CUSTOM_MODEL_ID_CHARS} 个字符"
        ));
    }
    if id.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err("模型 ID 不能包含空白或控制字符".to_owned());
    }
    Ok(id.to_owned())
}

fn normalized_base_url(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(url) = raw.map(str::trim).filter(|url| !url.is_empty()) else {
        return Ok(None);
    };
    if url.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err("API 地址不能包含空白或控制字符".to_owned());
    }
    let Some(host) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return Err("API 地址必须以 http:// 或 https:// 开头".to_owned());
    };
    if host.trim_matches('/').is_empty() {
        return Err("API 地址缺少主机名".to_owned());
    }
    Ok(Some(url.trim_end_matches('/').to_owned()))
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

/// Add a model to a catalog provider or create/update a custom provider.
pub fn add_custom_model(
    config: &ServerConfig,
    catalog: &Catalog,
    auth: &mut AuthStore,
    request: CustomModelRequest,
) -> Result<(), String> {
    let provider_id = normalized_provider_id(&request.provider_id)?;
    let model_id = normalized_model_id(&request.model_id)?;
    let base_url = normalized_base_url(request.base_url.as_deref())?;
    let provider_name = non_empty(request.provider_name.as_deref());
    let model_name = non_empty(request.model_name.as_deref());
    let mut store = load_custom_providers(config);
    let existing = store.get(&provider_id).cloned();
    let catalog_provider = catalog.provider(&provider_id);
    let has_existing_base_url = existing
        .as_ref()
        .and_then(|provider| provider["options"]["baseURL"].as_str())
        .is_some_and(|url| !url.trim().is_empty());
    if catalog_provider.is_none() && base_url.is_none() && !has_existing_base_url {
        return Err("新服务商需要填写 API 地址（https://…）".to_owned());
    }
    let builtin_model =
        catalog_provider.is_some_and(|provider| provider["models"].get(&model_id).is_some());
    let custom_model = existing
        .as_ref()
        .is_some_and(|provider| provider["models"].get(&model_id).is_some());
    if builtin_model || custom_model {
        return Err(format!("服务商 {provider_id} 已经包含模型 {model_id}"));
    }
    let mut provider = match existing {
        Some(Value::Object(map)) => Value::Object(map),
        _ => json!({ "models": {} }),
    };
    if let Some(name) = provider_name {
        provider["name"] = json!(name);
    }
    if provider
        .get("npm")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        provider["npm"] = json!("@ai-sdk/openai-compatible");
    }
    if let Some(base_url) = base_url {
        if !provider.get("options").is_some_and(Value::is_object) {
            provider["options"] = json!({});
        }
        provider["options"]["baseURL"] = json!(base_url);
    }
    if !provider.get("models").is_some_and(Value::is_object) {
        provider["models"] = json!({});
    }
    let mut model = json!({
        "id": model_id,
        "name": model_name.unwrap_or_else(|| model_id.clone()),
        "tool_call": true,
    });
    if let Some(limit) = request.context_limit.filter(|limit| *limit > 0) {
        model["limit"] = json!({ "context": limit });
    }
    provider["models"][model_id.as_str()] = model;
    store.insert(provider_id.clone(), provider);
    save_custom_providers(config, &store)?;
    if let Some(key) = non_empty(request.api_key.as_deref()) {
        auth.set_api_key(&provider_id, &key, None);
        auth.save()
            .map_err(|error| format!("保存 API Key 失败：{error}"))?;
    }
    Ok(())
}

/// Remove one model that was added from the settings page.
pub fn remove_custom_model(
    config: &ServerConfig,
    catalog: &Catalog,
    auth: &mut AuthStore,
    provider_id: &str,
    model_id: &str,
) -> Result<(), String> {
    let provider_id = provider_id.trim().to_ascii_lowercase();
    let model_id = model_id.trim();
    let mut store = load_custom_providers(config);
    let Some(Value::Object(mut provider)) = store.remove(&provider_id) else {
        return Err("该模型不是通过设置添加的自定义模型".to_owned());
    };
    let mut models = provider
        .remove("models")
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    if models.remove(model_id).is_none() {
        return Err("该模型不是通过设置添加的自定义模型".to_owned());
    }
    if !models.is_empty() {
        provider.insert("models".to_owned(), Value::Object(models));
        store.insert(provider_id.clone(), Value::Object(provider));
    }
    save_custom_providers(config, &store)?;
    if catalog.provider(&provider_id).is_none()
        && !store.contains_key(&provider_id)
        && auth.remove(&provider_id)
    {
        auth.save()
            .map_err(|error| format!("保存凭据失败：{error}"))?;
    }
    Ok(())
}

fn provider_source(id: &str, provider: &Value, config: &Value, auth: &AuthStore) -> &'static str {
    if config_provider(config, id).is_some() {
        return "config";
    }
    if let Some(env) = provider["env"].as_array()
        && env.iter().filter_map(Value::as_str).any(|name| {
            std::env::var(name)
                .map(|value| !value.trim().is_empty())
                .unwrap_or(false)
        })
    {
        return "env";
    }
    if let Some(entry) = auth.get(id) {
        return if entry["type"].as_str() == Some("oauth") {
            "oauth"
        } else {
            "api"
        };
    }
    "api"
}

/// Build the `GET /config/providers` payload.
pub fn providers_response(
    config: &ServerConfig,
    catalog: &Catalog,
    auth: &AuthStore,
    directory: &Path,
) -> Value {
    let mut local = load_config(config, directory);
    let custom = load_custom_providers(config);
    merge_custom_providers(&mut local, &custom);
    let mut providers = Vec::new();
    let mut defaults = Map::new();

    for (id, raw) in catalog.iter() {
        let model_overrides = config_provider(&local, id);
        let Some(models) = raw["models"].as_object() else {
            continue;
        };
        let api_url = provider_base_url(id, raw);
        let npm = provider_npm(raw);
        let api = json!({ "id": id, "url": api_url, "npm": npm });
        let mut projected_models = Map::new();
        let mut first_model: Option<String> = None;
        for (model_id, model) in models {
            if !model_is_listed(model) {
                continue;
            }
            if model_overrides
                .and_then(|overrides| overrides["models"].get(model_id))
                .and_then(|model_override| model_override["disabled"].as_bool())
                == Some(true)
            {
                continue;
            }
            let projected = project_model(id, model_id, model, &api);
            if first_model.is_none() {
                first_model = Some(projected["id"].as_str().unwrap_or(model_id).to_owned());
            }
            projected_models.insert(model_id.clone(), projected);
        }
        if let Some(custom_models) = custom
            .get(id)
            .and_then(|provider| provider["models"].as_object())
        {
            for (model_id, model) in custom_models {
                if models.contains_key(model_id) || projected_models.contains_key(model_id) {
                    continue;
                }
                let mut copy = model.clone();
                if copy.get("id").is_none() {
                    copy["id"] = json!(model_id);
                }
                if copy.get("name").is_none() {
                    copy["name"] = json!(model_id);
                }
                if copy.get("tool_call").is_none() {
                    copy["tool_call"] = json!(true);
                }
                let mut projected = project_model(id, model_id, &copy, &api);
                projected["custom"] = json!(true);
                if first_model.is_none() {
                    first_model = Some(projected["id"].as_str().unwrap_or(model_id).to_owned());
                }
                projected_models.insert(model_id.clone(), projected);
            }
        }
        if projected_models.is_empty() {
            continue;
        }
        if let Some(first) = first_model {
            defaults.insert(id.clone(), json!(first));
        }
        let mut provider = json!({
            "id": id,
            "name": raw["name"].as_str().unwrap_or(id),
            "source": if custom.contains_key(id) {
                "custom"
            } else {
                provider_source(id, raw, &local, auth)
            },
            "env": raw["env"].as_array().cloned().unwrap_or_default(),
            "options": {},
            "models": projected_models,
        });
        if let Some(overrides) = model_overrides {
            if let Some(options) = overrides["options"].as_object() {
                provider["options"] = Value::Object(options.clone());
            }
            if let Some(name) = overrides["name"].as_str() {
                provider["name"] = json!(name);
            }
        }
        providers.push(provider);
    }

    if let Some(configured) = local["provider"].as_object() {
        for (id, overrides) in configured {
            if catalog.provider(id).is_some() {
                continue;
            }
            let Some(models) = overrides["models"].as_object() else {
                continue;
            };
            let api_url = provider_base_url(id, overrides);
            let npm = provider_npm(overrides);
            let api = json!({ "id": id, "url": api_url, "npm": npm });
            let mut projected_models = Map::new();
            let mut first_model: Option<String> = None;
            let custom_models = custom
                .get(id)
                .and_then(|provider| provider["models"].as_object())
                .map(|models| models.keys().cloned().collect::<Vec<_>>())
                .unwrap_or_default();
            for (model_id, model) in models {
                let mut copy = model.clone();
                if copy.get("id").is_none() {
                    copy["id"] = json!(model_id);
                }
                if copy.get("name").is_none() {
                    copy["name"] = json!(model_id);
                }
                if copy.get("tool_call").is_none() {
                    copy["tool_call"] = json!(true);
                }
                let mut projected = project_model(id, model_id, &copy, &api);
                if custom_models.iter().any(|custom| custom == model_id) {
                    projected["custom"] = json!(true);
                }
                if first_model.is_none() {
                    first_model = Some(projected["id"].as_str().unwrap_or(model_id).to_owned());
                }
                projected_models.insert(model_id.clone(), projected);
            }
            if projected_models.is_empty() {
                continue;
            }
            if let Some(first) = first_model {
                defaults.insert(id.clone(), json!(first));
            }
            providers.push(json!({
                "id": id,
                "name": overrides["name"].as_str().unwrap_or(id),
                "source": if custom.contains_key(id) { "custom" } else { "config" },
                "env": overrides["env"].as_array().cloned().unwrap_or_default(),
                "options": overrides["options"].as_object().cloned().unwrap_or_default(),
                "models": projected_models,
            }));
        }
    }

    json!({ "providers": providers, "default": Value::Object(defaults) })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    OpenAiCompatible,
    Anthropic,
}

#[derive(Clone, Debug)]
pub struct ResolvedModel {
    pub provider_id: String,
    pub model_id: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub dialect: Dialect,
    pub headers: Vec<(String, String)>,
    pub context_limit: u64,
}

fn read_api_key(provider_id: &str, provider: &Value, auth: &AuthStore) -> Option<String> {
    if let Some(key) = auth.api_key(provider_id) {
        return Some(key);
    }
    if let Some(access) = auth
        .get(provider_id)
        .filter(|entry| entry["type"].as_str() == Some("oauth"))
        .and_then(|entry| entry["access"].as_str())
        .filter(|access| !access.trim().is_empty())
    {
        return Some(access.to_owned());
    }
    if let Some(options) = provider["options"].as_object() {
        for key in ["apiKey", "api_key", "key"] {
            if let Some(value) = options.get(key).and_then(Value::as_str)
                && !value.trim().is_empty()
            {
                return Some(value.to_owned());
            }
        }
    }
    if let Some(env) = provider["env"].as_array() {
        for name in env.iter().filter_map(Value::as_str) {
            if let Ok(value) = std::env::var(name)
                && !value.trim().is_empty()
            {
                return Some(value);
            }
        }
    }
    None
}

/// Resolve the transport details for one `provider/model` pair.
pub fn resolve_model(
    config: &ServerConfig,
    catalog: &Catalog,
    auth: &AuthStore,
    directory: &Path,
    provider_id: &str,
    model_id: &str,
) -> Result<ResolvedModel, String> {
    let mut local = load_config(config, directory);
    merge_custom_providers(&mut local, &load_custom_providers(config));
    let catalog_provider = catalog.provider(provider_id).cloned();
    let config_override = config_provider(&local, provider_id).cloned();
    let Some(provider) = catalog_provider.clone().or(config_override.clone()) else {
        return Err(format!("unknown provider: {provider_id}"));
    };
    let mut merged = provider.clone();
    if let Some(overrides) = config_override.as_ref() {
        if let Some(options) = overrides["options"].clone().as_object() {
            let mut combined = merged["options"].as_object().cloned().unwrap_or_default();
            for (key, value) in options {
                combined.insert(key.clone(), value.clone());
            }
            merged["options"] = Value::Object(combined);
        }
        if let Some(api) = overrides["api"].as_str() {
            merged["api"] = json!(api);
        }
    }
    let npm = provider_npm(&merged).to_owned();
    let dialect = if npm.contains("anthropic") {
        Dialect::Anthropic
    } else {
        Dialect::OpenAiCompatible
    };
    let base_url = provider_base_url(provider_id, &merged);
    let api_key = read_api_key(provider_id, &merged, auth);
    let context_limit = catalog_provider
        .as_ref()
        .and_then(|provider| provider["models"].get(model_id))
        .and_then(|model| model["limit"]["context"].as_u64())
        .or_else(|| {
            config_override
                .as_ref()
                .and_then(|provider| provider["models"].get(model_id))
                .and_then(|model| model["limit"]["context"].as_u64())
        })
        .unwrap_or(0);
    Ok(ResolvedModel {
        provider_id: provider_id.to_owned(),
        model_id: model_id.to_owned(),
        base_url,
        api_key,
        dialect,
        headers: Vec::new(),
        context_limit,
    })
}

/// Provider authentication methods for `GET /provider/auth`.
pub fn provider_auth_methods(catalog: &Catalog) -> Value {
    let mut map = Map::new();
    for (id, provider) in catalog.iter() {
        let has_env = provider["env"]
            .as_array()
            .is_some_and(|items| !items.is_empty());
        if !has_env && default_base_url(provider_npm(provider)).is_none() {
            continue;
        }
        let env = provider["env"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" / ");
        let message = if env.is_empty() {
            format!(
                "Enter your {} API key",
                provider["name"].as_str().unwrap_or(id)
            )
        } else {
            format!(
                "Enter your {} API key (or set {env})",
                provider["name"].as_str().unwrap_or(id)
            )
        };
        map.insert(
            id.clone(),
            json!([{
                "type": "api",
                "label": "API Key",
                "prompts": [{
                    "type": "text",
                    "key": "key",
                    "message": message,
                    "placeholder": "sk-...",
                }],
            }]),
        );
    }
    Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_catalog() -> Catalog {
        let mut catalog = Catalog::default();
        catalog.providers.insert(
            "deepseek".to_owned(),
            json!({
                "id": "deepseek",
                "name": "DeepSeek",
                "env": ["DEEPSEEK_API_KEY"],
                "npm": "@ai-sdk/openai-compatible",
                "api": "https://api.deepseek.com",
                "models": {
                    "deepseek-v4-flash": {
                        "id": "deepseek-v4-flash",
                        "name": "DeepSeek V4 Flash",
                        "tool_call": true,
                        "reasoning": true,
                        "reasoning_options": [{ "type": "effort", "values": ["low", "high", "max"] }],
                        "limit": { "context": 1048576, "output": 65536 },
                        "cost": { "input": 0.15, "output": 0.6, "cache_read": 0.003 },
                        "modalities": { "input": ["text", "image"], "output": ["text"] }
                    },
                    "retired-model": { "id": "retired-model", "name": "Retired", "status": "deprecated" }
                }
            }),
        );
        catalog
    }

    fn sample_config() -> ServerConfig {
        let mut config = ServerConfig::from_env();
        config.config_content = None;
        config.data_dir = std::env::temp_dir().join(format!(
            "deveco-provider-tests-missing-{}",
            std::process::id()
        ));
        config
    }

    fn temp_provider_config(label: &str) -> (ServerConfig, PathBuf) {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "deveco-provider-tests-{label}-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let mut config = ServerConfig::from_env();
        config.config_content = None;
        config.data_dir = dir.clone();
        (config, dir)
    }

    #[test]
    fn projects_active_models_with_app_expected_fields() {
        let catalog = sample_catalog();
        let auth = AuthStore::default();
        let value = providers_response(
            &sample_config(),
            &catalog,
            &auth,
            Path::new("/nonexistent-directory"),
        );
        let providers = value["providers"].as_array().unwrap();
        assert_eq!(providers.len(), 1);
        let provider = &providers[0];
        assert_eq!(provider["id"], "deepseek");
        assert_eq!(provider["name"], "DeepSeek");
        let models = provider["models"].as_object().unwrap();
        assert!(models.contains_key("deepseek-v4-flash"));
        assert!(!models.contains_key("retired-model"));
        let model = &models["deepseek-v4-flash"];
        assert_eq!(model["capabilities"]["toolcall"], true);
        assert_eq!(model["limit"]["context"], 1048576);
        assert_eq!(model["variants"]["max"]["reasoningEffort"], "max");
        assert_eq!(value["default"]["deepseek"], "deepseek-v4-flash");
    }

    #[test]
    fn config_provider_override_marks_source_config() {
        let catalog = sample_catalog();
        let auth = AuthStore::default();
        let mut config = sample_config();
        config.config_content = Some(
            r#"{"provider":{"deepseek":{"options":{"baseURL":"https://proxy.example/v1"}}}}"#
                .to_owned(),
        );
        let value = providers_response(&config, &catalog, &auth, Path::new("/nonexistent"));
        let provider = &value["providers"][0];
        assert_eq!(provider["source"], "config");
        assert_eq!(provider["options"]["baseURL"], "https://proxy.example/v1");
    }

    #[test]
    fn resolves_transport_from_auth_store() {
        let catalog = sample_catalog();
        let mut auth = AuthStore::default();
        auth.set_api_key("deepseek", "sk-live", None);
        let config = sample_config();
        let resolved = resolve_model(
            &config,
            &catalog,
            &auth,
            Path::new("/nonexistent"),
            "deepseek",
            "deepseek-v4-flash",
        )
        .unwrap();
        assert_eq!(resolved.base_url, "https://api.deepseek.com");
        assert_eq!(resolved.api_key.as_deref(), Some("sk-live"));
        assert_eq!(resolved.dialect, Dialect::OpenAiCompatible);
        assert_eq!(resolved.context_limit, 1048576);
    }

    #[test]
    fn strips_jsonc_comments() {
        let value = parse_jsonc(
            r#"{
                // line comment
                "provider": { "demo": { "options": { "baseURL": "https://x" /* inline */ } } }
            }"#,
        );
        assert!(value.is_some());
        assert_eq!(
            value.unwrap()["provider"]["demo"]["options"]["baseURL"],
            "https://x"
        );
    }

    #[test]
    fn adds_and_removes_a_custom_provider_with_credentials() {
        let catalog = sample_catalog();
        let (config, dir) = temp_provider_config("custom-provider");
        let mut auth = AuthStore::open(dir.join("auth.json"));
        add_custom_model(
            &config,
            &catalog,
            &mut auth,
            CustomModelRequest {
                provider_id: "My-Gateway".to_owned(),
                provider_name: Some("My Gateway".to_owned()),
                base_url: Some("https://gateway.example/v1/".to_owned()),
                api_key: Some("sk-custom".to_owned()),
                model_id: "gateway-model".to_owned(),
                model_name: Some("Gateway Model".to_owned()),
                context_limit: Some(128_000),
            },
        )
        .unwrap();
        let value = providers_response(&config, &catalog, &auth, Path::new("/nonexistent"));
        let custom = value["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|provider| provider["id"] == "my-gateway")
            .expect("custom provider should be listed");
        assert_eq!(custom["name"], "My Gateway");
        assert_eq!(custom["source"], "custom");
        let model = &custom["models"]["gateway-model"];
        assert_eq!(model["name"], "Gateway Model");
        assert_eq!(model["custom"], true);
        assert_eq!(model["limit"]["context"], 128_000);
        let resolved = resolve_model(
            &config,
            &catalog,
            &auth,
            Path::new("/nonexistent"),
            "my-gateway",
            "gateway-model",
        )
        .unwrap();
        assert_eq!(resolved.base_url, "https://gateway.example/v1");
        assert_eq!(resolved.api_key.as_deref(), Some("sk-custom"));
        assert_eq!(resolved.context_limit, 128_000);
        assert_eq!(auth.api_key("my-gateway").as_deref(), Some("sk-custom"));

        remove_custom_model(&config, &catalog, &mut auth, "my-gateway", "gateway-model").unwrap();
        let value = providers_response(&config, &catalog, &auth, Path::new("/nonexistent"));
        assert!(
            value["providers"]
                .as_array()
                .unwrap()
                .iter()
                .all(|provider| provider["id"] != "my-gateway")
        );
        assert!(
            resolve_model(
                &config,
                &catalog,
                &auth,
                Path::new("/nonexistent"),
                "my-gateway",
                "gateway-model"
            )
            .is_err()
        );
        assert!(auth.api_key("my-gateway").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adds_custom_models_to_a_catalog_provider_without_hiding_builtins() {
        let catalog = sample_catalog();
        let (config, dir) = temp_provider_config("catalog-provider");
        let mut auth = AuthStore::open(dir.join("auth.json"));
        add_custom_model(
            &config,
            &catalog,
            &mut auth,
            CustomModelRequest {
                provider_id: "DeepSeek".to_owned(),
                provider_name: None,
                base_url: None,
                api_key: Some("sk-deepseek".to_owned()),
                model_id: "deepseek-preview".to_owned(),
                model_name: Some("DeepSeek Preview".to_owned()),
                context_limit: None,
            },
        )
        .unwrap();
        let value = providers_response(&config, &catalog, &auth, Path::new("/nonexistent"));
        let provider = value["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|provider| provider["id"] == "deepseek")
            .unwrap();
        assert_eq!(provider["source"], "custom");
        assert!(provider["models"].get("deepseek-v4-flash").is_some());
        assert_eq!(provider["models"]["deepseek-preview"]["custom"], true);
        assert!(
            provider["models"]["deepseek-v4-flash"]
                .get("custom")
                .is_none()
        );
        let resolved = resolve_model(
            &config,
            &catalog,
            &auth,
            Path::new("/nonexistent"),
            "deepseek",
            "deepseek-preview",
        )
        .unwrap();
        assert_eq!(resolved.base_url, "https://api.deepseek.com");
        assert_eq!(resolved.api_key.as_deref(), Some("sk-deepseek"));

        remove_custom_model(&config, &catalog, &mut auth, "deepseek", "deepseek-preview").unwrap();
        let value = providers_response(&config, &catalog, &auth, Path::new("/nonexistent"));
        let provider = &value["providers"][0];
        assert_ne!(provider["source"], "custom");
        assert!(provider["models"].get("deepseek-preview").is_none());
        assert!(provider["models"].get("deepseek-v4-flash").is_some());
        assert_eq!(auth.api_key("deepseek").as_deref(), Some("sk-deepseek"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_invalid_and_duplicate_custom_models() {
        let catalog = sample_catalog();
        let (config, dir) = temp_provider_config("invalid-custom-model");
        let mut auth = AuthStore::open(dir.join("auth.json"));
        let request =
            |provider_id: &str, model_id: &str, base_url: Option<&str>| CustomModelRequest {
                provider_id: provider_id.to_owned(),
                provider_name: None,
                base_url: base_url.map(ToOwned::to_owned),
                api_key: None,
                model_id: model_id.to_owned(),
                model_name: None,
                context_limit: None,
            };
        assert!(
            add_custom_model(
                &config,
                &catalog,
                &mut auth,
                request("", "m1", Some("https://x"))
            )
            .is_err()
        );
        assert!(
            add_custom_model(
                &config,
                &catalog,
                &mut auth,
                request("bad id", "m1", Some("https://x"))
            )
            .is_err()
        );
        assert!(
            add_custom_model(&config, &catalog, &mut auth, request("deveco", "m1", None)).is_err()
        );
        assert!(
            add_custom_model(&config, &catalog, &mut auth, request("fresh", "m1", None)).is_err()
        );
        assert!(
            add_custom_model(
                &config,
                &catalog,
                &mut auth,
                request("fresh", "m 1", Some("https://x"))
            )
            .is_err()
        );
        assert!(
            add_custom_model(
                &config,
                &catalog,
                &mut auth,
                request("fresh", "m1", Some("ftp://x"))
            )
            .is_err()
        );
        assert!(
            add_custom_model(
                &config,
                &catalog,
                &mut auth,
                request("fresh", "m1", Some("https://"))
            )
            .is_err()
        );
        assert!(
            add_custom_model(
                &config,
                &catalog,
                &mut auth,
                request("deepseek", "deepseek-v4-flash", None)
            )
            .is_err()
        );
        add_custom_model(
            &config,
            &catalog,
            &mut auth,
            request("fresh", "m1", Some("https://x")),
        )
        .unwrap();
        assert!(
            add_custom_model(
                &config,
                &catalog,
                &mut auth,
                request("fresh", "m1", Some("https://x"))
            )
            .is_err()
        );
        assert!(remove_custom_model(&config, &catalog, &mut auth, "fresh", "missing").is_err());
        assert!(remove_custom_model(&config, &catalog, &mut auth, "unknown", "m1").is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
