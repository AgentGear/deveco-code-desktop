use deveco_agent::{AgentAuthKind, AgentCustomModelAction, AgentCustomModelRequest, AgentModel};
use rune::{Color, El, ScrollFade, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, TextInput};
use rune_theme_opencode::icons as ic;

use super::ai_mode::provider_brand_el;
use super::{App, blue, blue_soft, green, line, mono, pages, red, text_hi, text_low, text_mid, ui};

pub(super) const MAX_CUSTOM_PROVIDER_ID_CHARS: usize = 64;
pub(super) const MAX_CUSTOM_MODEL_ID_CHARS: usize = 200;
pub(super) const MAX_CUSTOM_CONTEXT_LIMIT: u64 = 1_000_000_000;
pub(super) const OFFICIAL_PROVIDER_ID: &str = "deveco";
const OFFICIAL_PROVIDER_NAME: &str = "DevEco Code";
const OFFICIAL_PROVIDER_SOURCE: &str = "oauth";
const PROVIDER_LIST_MAX_HEIGHT: f32 = 560.0;
const MODEL_LIST_MAX_HEIGHT: f32 = 520.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ModelSettingsFilter {
    #[default]
    All,
    Configured,
    Custom,
}

impl ModelSettingsFilter {
    fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Configured => "configured",
            Self::Custom => "custom",
        }
    }
}

#[derive(Default)]
pub(super) struct ModelSettingsState {
    pub(super) search: rune::TextEdit,
    pub(super) filter: ModelSettingsFilter,
    pub(super) selected_provider: Option<String>,
    pub(super) loading: bool,
    pub(super) load_error: Option<String>,
    pub(super) add_open: bool,
    pub(super) add_pending: bool,
    pub(super) add_error: Option<String>,
    pub(super) provider: rune::TextEdit,
    pub(super) provider_name: rune::TextEdit,
    pub(super) base_url: rune::TextEdit,
    pub(super) api_key: rune::TextEdit,
    pub(super) model_id: rune::TextEdit,
    pub(super) model_name: rune::TextEdit,
    pub(super) context_limit: rune::TextEdit,
    pub(super) removing: Option<(String, String)>,
    pub(super) action_error: Option<String>,
}

pub(super) struct CustomModelDraft<'a> {
    pub(super) provider_id: &'a str,
    pub(super) provider_name: &'a str,
    pub(super) base_url: &'a str,
    pub(super) api_key: &'a str,
    pub(super) model_id: &'a str,
    pub(super) model_name: &'a str,
    pub(super) context_limit: &'a str,
}

fn draft_option(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

pub(super) fn build_custom_model_request(
    draft: CustomModelDraft<'_>,
) -> Result<AgentCustomModelRequest, String> {
    let provider_id = draft.provider_id.trim().to_ascii_lowercase();
    if provider_id.is_empty() {
        return Err("请填写服务商 ID".to_owned());
    }
    if provider_id == OFFICIAL_PROVIDER_ID {
        return Err("DevEco Code 官方服务商由内置账号管理，不能作为自定义服务商".to_owned());
    }
    if provider_id.chars().count() > MAX_CUSTOM_PROVIDER_ID_CHARS {
        return Err(format!(
            "服务商 ID 不能超过 {MAX_CUSTOM_PROVIDER_ID_CHARS} 个字符"
        ));
    }
    if !provider_id
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return Err("服务商 ID 只能包含字母、数字、-、_ 和 .".to_owned());
    }
    let model_id = draft.model_id.trim();
    if model_id.is_empty() {
        return Err("请填写模型 ID".to_owned());
    }
    if model_id.chars().count() > MAX_CUSTOM_MODEL_ID_CHARS {
        return Err(format!(
            "模型 ID 不能超过 {MAX_CUSTOM_MODEL_ID_CHARS} 个字符"
        ));
    }
    if model_id
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err("模型 ID 不能包含空白或控制字符".to_owned());
    }
    let base_url = draft.base_url.trim().trim_end_matches('/');
    if !base_url.is_empty() {
        if base_url
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return Err("API 地址不能包含空白或控制字符".to_owned());
        }
        let Some(host) = base_url
            .strip_prefix("https://")
            .or_else(|| base_url.strip_prefix("http://"))
        else {
            return Err("API 地址必须以 http:// 或 https:// 开头".to_owned());
        };
        if host.trim_matches('/').is_empty() {
            return Err("API 地址缺少主机名".to_owned());
        }
    }
    let context_limit = match draft.context_limit.trim() {
        "" => None,
        raw => {
            let parsed = raw
                .parse::<u64>()
                .map_err(|_| "上下文长度需要是正整数（tokens）".to_owned())?;
            if parsed == 0 {
                return Err("上下文长度需要大于 0".to_owned());
            }
            if parsed > MAX_CUSTOM_CONTEXT_LIMIT {
                return Err(format!(
                    "上下文长度不能超过 {MAX_CUSTOM_CONTEXT_LIMIT} tokens"
                ));
            }
            Some(parsed)
        }
    };
    Ok(AgentCustomModelRequest {
        provider_id,
        provider_name: draft_option(draft.provider_name),
        base_url: draft_option(base_url),
        api_key: draft_option(draft.api_key),
        model_id: model_id.to_owned(),
        model_name: draft_option(draft.model_name),
        context_limit,
    })
}

struct ProviderGroup<'a> {
    provider_id: &'a str,
    provider_name: &'a str,
    provider_source: &'a str,
    models: Vec<&'a AgentModel>,
}

fn provider_groups(models: &[AgentModel]) -> Vec<ProviderGroup<'_>> {
    let mut groups: Vec<ProviderGroup<'_>> = Vec::new();
    for model in models {
        if let Some(group) = groups
            .iter_mut()
            .find(|group| group.provider_id == model.provider_id)
        {
            group.models.push(model);
        } else {
            groups.push(ProviderGroup {
                provider_id: model.provider_id.as_str(),
                provider_name: model.provider_name.as_str(),
                provider_source: model.provider_source.as_str(),
                models: vec![model],
            });
        }
    }
    groups
}

fn provider_configured(s: &App, provider_id: &str, source: &str) -> bool {
    if source == "env" {
        return true;
    }
    s.agent_provider_auth
        .iter()
        .any(|provider| provider.provider_id == provider_id && provider.configured().is_some())
}

fn provider_has_custom_models(group: &ProviderGroup<'_>) -> bool {
    group.provider_source == "custom" || group.models.iter().any(|model| model.custom)
}

fn ensure_official_provider_group(groups: &mut Vec<ProviderGroup<'_>>) {
    if groups
        .iter()
        .any(|group| group.provider_id == OFFICIAL_PROVIDER_ID)
    {
        return;
    }
    groups.insert(
        0,
        ProviderGroup {
            provider_id: OFFICIAL_PROVIDER_ID,
            provider_name: OFFICIAL_PROVIDER_NAME,
            provider_source: OFFICIAL_PROVIDER_SOURCE,
            models: Vec::new(),
        },
    );
}

fn resolve_selected_provider<'a>(
    selected: Option<&str>,
    preferred: Option<&str>,
    visible: &[&'a ProviderGroup<'a>],
) -> Option<&'a ProviderGroup<'a>> {
    let find = |id: &str| {
        visible
            .iter()
            .find(|group| group.provider_id == id)
            .copied()
    };
    selected
        .and_then(find)
        .or_else(|| preferred.and_then(find))
        .or_else(|| visible.first().copied())
}

fn provider_credential_label(s: &App, provider_id: &str, source: &str) -> String {
    if let Some(kind) = s
        .agent_provider_auth
        .iter()
        .find(|provider| provider.provider_id == provider_id)
        .and_then(|provider| provider.configured())
    {
        return match kind {
            AgentAuthKind::OAuth => "已配置 · OAuth".to_owned(),
            AgentAuthKind::Api => "已配置 · API Key".to_owned(),
        };
    }
    if source == "env" {
        return "已配置 · 环境变量".to_owned();
    }
    if provider_id == OFFICIAL_PROVIDER_ID {
        return "未登录".to_owned();
    }
    "未配置凭证".to_owned()
}

fn provider_can_configure(s: &App, provider_id: &str) -> bool {
    if provider_id == OFFICIAL_PROVIDER_ID {
        return s
            .agent_provider_auth
            .iter()
            .any(|provider| provider.provider_id == provider_id && !provider.methods.is_empty());
    }
    true
}

fn context_label(limit: Option<u64>) -> Option<String> {
    let limit = limit.filter(|limit| *limit > 0)?;
    if limit >= 1_000_000 && limit % 1_000_000 == 0 {
        Some(format!("{}M 上下文", limit / 1_000_000))
    } else if limit >= 1_000 && limit % 1_000 == 0 {
        Some(format!("{}K 上下文", limit / 1_000))
    } else {
        Some(format!("{limit} 上下文"))
    }
}

impl App {
    pub(super) fn reset_model_settings_page(&mut self) {
        self.model_settings.search.replace_text("");
        self.model_settings.filter = ModelSettingsFilter::All;
        self.model_settings.selected_provider = None;
        self.model_settings.action_error = None;
        self.close_model_settings_add_form();
    }

    pub(super) fn close_model_settings_add_form(&mut self) {
        let state = &mut self.model_settings;
        state.add_open = false;
        state.add_pending = false;
        state.add_error = None;
        state.provider.replace_text("");
        state.provider_name.replace_text("");
        state.base_url.replace_text("");
        state.api_key.replace_text("");
        state.model_id.replace_text("");
        state.model_name.replace_text("");
        state.context_limit.replace_text("");
    }

    pub(super) fn refresh_model_settings(&mut self) {
        if self.model_settings.loading {
            return;
        }
        self.model_settings.loading = true;
        self.model_settings.load_error = None;
        self.agent.refresh_models();
    }

    pub(super) fn select_model_settings_provider(&mut self, provider_id: &str, tx: &mut Tx) {
        if self.model_settings.selected_provider.as_deref() == Some(provider_id) {
            return;
        }
        self.model_settings.selected_provider = Some(provider_id.to_owned());
        tx.animated();
    }

    pub(super) fn toggle_model_settings_add_form(&mut self, tx: &mut Tx) {
        if self.model_settings.add_open {
            self.close_model_settings_add_form();
        } else {
            self.model_settings.add_open = true;
            self.model_settings.add_error = None;
            tx.focus("ai-model-provider-input", true);
        }
        tx.animated();
    }

    pub(super) fn submit_model_settings_add_form(&mut self, tx: &mut Tx) {
        if self.model_settings.add_pending {
            return;
        }
        let request = match build_custom_model_request(CustomModelDraft {
            provider_id: &self.model_settings.provider.text,
            provider_name: &self.model_settings.provider_name.text,
            base_url: &self.model_settings.base_url.text,
            api_key: &self.model_settings.api_key.text,
            model_id: &self.model_settings.model_id.text,
            model_name: &self.model_settings.model_name.text,
            context_limit: &self.model_settings.context_limit.text,
        }) {
            Ok(request) => request,
            Err(message) => {
                self.model_settings.add_error = Some(message);
                tx.animated();
                return;
            }
        };
        self.model_settings.add_error = None;
        self.model_settings.add_pending = true;
        self.agent.add_custom_model(request);
        tx.animated();
    }

    pub(super) fn remove_custom_model_from_settings(&mut self, provider_id: &str, model_id: &str) {
        if self.model_settings.removing.is_some() {
            return;
        }
        self.model_settings.action_error = None;
        self.model_settings.removing = Some((provider_id.to_owned(), model_id.to_owned()));
        self.agent.remove_custom_model(provider_id, model_id);
    }

    pub(super) fn mark_model_settings_loaded(&mut self) {
        self.model_settings.loading = false;
        self.model_settings.load_error = None;
    }

    pub(super) fn mark_model_settings_load_failed(&mut self, message: String) {
        self.model_settings.loading = false;
        self.model_settings.load_error = Some(message);
    }

    pub(super) fn apply_custom_model_settled(
        &mut self,
        action: AgentCustomModelAction,
        result: Result<(), String>,
    ) {
        match action {
            AgentCustomModelAction::Add => {
                self.model_settings.add_pending = false;
                match result {
                    Ok(()) => {
                        let provider = self
                            .model_settings
                            .provider
                            .text
                            .trim()
                            .to_ascii_lowercase();
                        let model = self.model_settings.model_id.text.trim().to_owned();
                        self.model_settings.add_error = None;
                        self.model_settings.selected_provider = Some(provider.clone());
                        self.close_model_settings_add_form();
                        let message = format!("已添加模型 {provider} / {model}");
                        self.notice = Some(message.clone());
                        self.push_output(format!("[agent] {message}"));
                    }
                    Err(message) => {
                        self.model_settings.add_error = Some(message.clone());
                        self.notice = Some(format!("添加模型失败：{message}"));
                    }
                }
            }
            AgentCustomModelAction::Remove => {
                let removed = self.model_settings.removing.take();
                match result {
                    Ok(()) => {
                        self.model_settings.action_error = None;
                        let message = removed
                            .map(|(provider, model)| {
                                format!("已移除自定义模型 {provider} / {model}")
                            })
                            .unwrap_or_else(|| "已移除自定义模型".to_owned());
                        self.notice = Some(message.clone());
                        self.push_output(format!("[agent] {message}"));
                    }
                    Err(message) => {
                        self.model_settings.action_error = Some(match &removed {
                            Some((provider, model)) => {
                                format!("移除 {provider} / {model} 失败：{message}")
                            }
                            None => format!("移除模型失败：{message}"),
                        });
                    }
                }
            }
        }
    }
}

pub(super) fn page_actions(s: &App, k: &Kit) -> Vec<El> {
    vec![
        Button::new(if s.model_settings.loading {
            "刷新中…"
        } else {
            "刷新"
        })
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .disabled(s.model_settings.loading)
        .on_press(|s: &mut App, tx: &mut Tx| {
            s.refresh_model_settings();
            tx.animated();
        })
        .build(k)
        .key("ai-model-refresh"),
        Button::new(if s.model_settings.add_open {
            "收起表单"
        } else {
            "添加模型"
        })
        .variant(ButtonVariant::Submit)
        .control_size(ControlSize::Small)
        .on_press(|s: &mut App, tx: &mut Tx| s.toggle_model_settings_add_form(tx))
        .build(k)
        .key("ai-model-add"),
    ]
}

pub(super) fn page_content(s: &App, k: &Kit) -> El {
    let mut column = col().key("ai-model-column").w_full().min_w(0.0).gap(12.0);
    if s.model_settings.add_open {
        column = column.child(add_form(s, k));
    }
    if let Some(error) = s.model_settings.action_error.clone() {
        column = column.child(error_banner("ai-model-action-error", error));
    }
    if let Some(error) = s.model_settings.load_error.clone() {
        column = column.child(error_banner("ai-model-load-error", error));
    }
    column = column.child(
        row().key("ai-model-search-row").w_full().min_w(0.0).child(
            TextInput::new(&s.model_settings.search)
                .label("搜索模型")
                .placeholder("按服务商或模型名称搜索，例如 deepseek、qwen、gateway…")
                .leading_icon(&ic::MAGNIFYING_GLASS)
                .leading_icon_size(13.0)
                .width(None)
                .clear_button()
                .clear_button_label("清除模型搜索")
                .on_action(|s: &mut App, tx: &mut Tx| {
                    s.model_settings.search.replace_text("");
                    tx.focus("ai-model-search-input", true);
                    tx.animated();
                })
                .on_edit(|s: &mut App| &mut s.model_settings.search)
                .on_change(|_s: &mut App, tx: &mut Tx| tx.animated())
                .build(k)
                .key("ai-model-search-input"),
        ),
    );
    let mut groups = provider_groups(&s.agent_models);
    ensure_official_provider_group(&mut groups);
    let total_providers = groups.len();
    let configured = groups
        .iter()
        .filter(|group| provider_configured(s, group.provider_id, group.provider_source))
        .count();
    let custom = groups
        .iter()
        .filter(|group| provider_has_custom_models(group))
        .count();
    column = column.child(filter_row(s, total_providers, configured, custom));
    let query = s.model_settings.search.text.as_str();
    let visible: Vec<&ProviderGroup<'_>> = groups
        .iter()
        .filter(|group| group_matches(group, query))
        .filter(|group| filter_matches(s, group, s.model_settings.filter))
        .collect();
    let has_query = !query.trim().is_empty() || s.model_settings.filter != ModelSettingsFilter::All;
    if s.model_settings.loading && s.agent_models.is_empty() {
        column = column.child(
            pages::content_card().key("ai-model-loading").child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(icon(&ic::MODELS, 16.0).color(text_low()))
                    .child(
                        text("正在读取模型服务与可用模型…")
                            .font(ui(9.2, 470.0))
                            .color(text_low())
                            .grow(1.0),
                    ),
            ),
        );
    } else if visible.is_empty() && has_query {
        column = column.child(
            pages::content_card()
                .key("ai-model-no-match")
                .child(no_match_state()),
        );
    } else {
        column = column.child(provider_browser(s, k, &visible));
    }
    column = column.child(
        text("模型配置保存在本机数据目录，由内置 deveco-code 服务读取 · 自定义模型会出现在模型选择器中")
            .key("ai-model-footnote")
            .font(ui(8.8, 430.0))
            .color(text_low()),
    );
    column
}

fn error_banner(key: &'static str, message: String) -> El {
    row()
        .key(key)
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .center_y()
        .padding(10.0)
        .radius(8.0)
        .fill(red().alpha(0.10))
        .border(0.75, red().alpha(0.32))
        .child(icon(&ic::WARNING, 13.0).color(red()))
        .child(
            text(message)
                .font(ui(8.8, 480.0))
                .color(text_hi())
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        )
}

fn filter_matches(s: &App, group: &ProviderGroup<'_>, filter: ModelSettingsFilter) -> bool {
    match filter {
        ModelSettingsFilter::All => true,
        ModelSettingsFilter::Configured => {
            provider_configured(s, group.provider_id, group.provider_source)
        }
        ModelSettingsFilter::Custom => provider_has_custom_models(group),
    }
}

fn group_matches(group: &ProviderGroup<'_>, query: &str) -> bool {
    let query = query.trim().to_ascii_lowercase();
    if query.is_empty() {
        return true;
    }
    let provider_id = group.provider_id.to_ascii_lowercase();
    let provider_name = group.provider_name.to_ascii_lowercase();
    query.split_whitespace().all(|word| {
        provider_id.contains(word)
            || provider_name.contains(word)
            || group.models.iter().any(|model| {
                model.model_id.to_ascii_lowercase().contains(word)
                    || model.model_name.to_ascii_lowercase().contains(word)
            })
    })
}

fn filter_row(s: &App, total: usize, configured: usize, custom: usize) -> El {
    row()
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .center_y()
        .flex_wrap()
        .child(filter_chip(
            format!("全部 {total}"),
            s.model_settings.filter == ModelSettingsFilter::All,
            ModelSettingsFilter::All,
        ))
        .child(filter_chip(
            format!("已配置 {configured}"),
            s.model_settings.filter == ModelSettingsFilter::Configured,
            ModelSettingsFilter::Configured,
        ))
        .child(filter_chip(
            format!("自定义 {custom}"),
            s.model_settings.filter == ModelSettingsFilter::Custom,
            ModelSettingsFilter::Custom,
        ))
}

fn filter_chip(label: String, active: bool, filter: ModelSettingsFilter) -> El {
    row()
        .key(format!("ai-model-filter-{}", filter.key()))
        .h(24.0)
        .px(9.0)
        .center_y()
        .radius(12.0)
        .fill(if active {
            blue().alpha(0.18)
        } else {
            Color::WHITE.alpha(0.04)
        })
        .hover_fill(Color::WHITE.alpha(0.07))
        .press_fill(Color::WHITE.alpha(0.10))
        .press_scale(0.96)
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.06))
        .no_focus_ring()
        .role("button")
        .label(format!("筛选模型服务商：{label}"))
        .help("按配置状态筛选模型服务商")
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.model_settings.filter = filter;
            tx.animated();
        })
        .child(
            text(label)
                .font(ui(8.2, if active { 620.0 } else { 500.0 }))
                .color(if active { blue_soft() } else { text_mid() }),
        )
}

fn no_match_state() -> El {
    row()
        .w_full()
        .gap(8.0)
        .center_y()
        .padding(12.0)
        .child(icon(&ic::MAGNIFYING_GLASS, 14.0).color(text_low()))
        .child(
            text("没有匹配的模型服务商，试试换个关键词或筛选条件")
                .font(ui(9.2, 470.0))
                .color(text_low())
                .grow(1.0),
        )
}

fn provider_browser(s: &App, k: &Kit, visible: &[&ProviderGroup<'_>]) -> El {
    let preferred = s
        .selected_model
        .as_ref()
        .map(|model| model.provider_id.as_str());
    let selected = resolve_selected_provider(
        s.model_settings.selected_provider.as_deref(),
        preferred,
        visible,
    );
    let mut list_column = col()
        .key("ai-model-providers-column")
        .grow(1.0)
        .min_w(0.0)
        .gap(10.0)
        .child(
            pages::column_heading("服务商", Some(format!("{} 个", visible.len())))
                .key("ai-model-providers-heading"),
        );
    let mut list = col()
        .key("ai-model-provider-list")
        .w_full()
        .min_w(0.0)
        .max_h(PROVIDER_LIST_MAX_HEIGHT)
        .padding(6.0)
        .gap(2.0)
        .radius(10.0)
        .fill(Color::WHITE.alpha(0.028))
        .border(0.75, line().alpha(0.8))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_fade(ScrollFade::strength(12.0))
        .scroll_margin(8.0);
    for group in visible {
        let active = selected.is_some_and(|current| current.provider_id == group.provider_id);
        list = list.child(provider_list_row(s, group, active));
    }
    list_column = list_column.child(list);

    let mut detail_column = col()
        .key("ai-model-detail-column")
        .grow(1.0)
        .min_w(0.0)
        .gap(10.0);
    if let Some(group) = selected {
        let detail_detail = if group.provider_id == OFFICIAL_PROVIDER_ID
            && group.models.is_empty()
            && !provider_configured(s, group.provider_id, group.provider_source)
        {
            "未登录".to_owned()
        } else {
            format!("{} 个可用模型", group.models.len())
        };
        detail_column = detail_column
            .child(
                pages::column_heading("模型", Some(detail_detail)).key("ai-model-detail-heading"),
            )
            .child(provider_detail(s, group, k));
    }
    pages::responsive_columns(list_column, detail_column, 260.0, 480.0)
}

fn provider_list_row(s: &App, group: &ProviderGroup<'_>, selected: bool) -> El {
    let configured = provider_configured(s, group.provider_id, group.provider_source);
    let provider_id = group.provider_id.to_owned();
    let press_id = provider_id.clone();
    let name = group.provider_name.to_owned();
    let model_count = group.models.len();
    let signed_out = model_count == 0 && !configured;
    let mut tail = row().gap(5.0).center_y();
    if configured {
        tail = tail.child(el().size(5.0, 5.0).radius(2.5).fill(green()));
    }
    tail = tail.child(if signed_out {
        text("未登录").font(ui(8.0, 500.0)).color(text_low())
    } else {
        text(model_count.to_string())
            .font(mono(7.8))
            .color(text_low())
    });
    row()
        .key(format!("ai-model-provider-choice-{provider_id}"))
        .w_full()
        .min_w(0.0)
        .min_h(40.0)
        .px(8.0)
        .py(5.0)
        .gap(8.0)
        .center_y()
        .radius(8.0)
        .fill(if selected {
            super::theme::accent().alpha(0.12)
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(Color::WHITE.alpha(0.05))
        .press_fill(Color::WHITE.alpha(0.09))
        .press_scale(0.995)
        .focusable(true)
        .focus_fill(if selected {
            super::theme::accent().alpha(0.16)
        } else {
            Color::WHITE.alpha(0.06)
        })
        .no_focus_ring()
        .role("button")
        .label(if signed_out {
            format!("{name}，未登录")
        } else {
            format!(
                "{name}，{model_count} 个模型{}",
                if selected { "，正在查看" } else { "" }
            )
        })
        .help(provider_credential_label(
            s,
            group.provider_id,
            group.provider_source,
        ))
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.select_model_settings_provider(&press_id, tx);
        })
        .child(provider_brand_el(
            s,
            group.provider_id,
            group.provider_name,
            15.0,
            if selected { text_mid() } else { text_low() },
        ))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(name.clone())
                        .font(ui(9.4, if selected { 600.0 } else { 500.0 }))
                        .color(if selected { text_hi() } else { text_mid() })
                        .truncate()
                        .help(name),
                )
                .child(
                    text(provider_id.clone())
                        .font(mono(7.6))
                        .color(text_low())
                        .truncate(),
                ),
        )
        .child(tail)
}

fn provider_detail(s: &App, group: &ProviderGroup<'_>, k: &Kit) -> El {
    let configured = provider_configured(s, group.provider_id, group.provider_source);
    let credential = provider_credential_label(s, group.provider_id, group.provider_source);
    let credential_color = if configured { green() } else { text_low() };
    let kind_label = if group.provider_id == OFFICIAL_PROVIDER_ID {
        Some(("官方", green()))
    } else if group.provider_source == "custom" {
        Some(("自定义", blue_soft()))
    } else {
        (group.provider_source == "config" && !provider_has_custom_models(group))
            .then_some(("配置文件", text_low()))
    };
    let mut header = row()
        .w_full()
        .min_w(0.0)
        .gap(7.0)
        .center_y()
        .child(provider_brand_el(
            s,
            group.provider_id,
            group.provider_name,
            15.0,
            text_mid(),
        ))
        .child(
            text(group.provider_name.to_owned())
                .font(ui(10.4, 620.0))
                .color(text_hi())
                .truncate()
                .help(group.provider_name.to_owned()),
        )
        .child(
            text(group.provider_id.to_owned())
                .font(mono(8.2))
                .color(text_low())
                .truncate(),
        );
    if let Some((label, color)) = kind_label {
        header = header.child(super::badge(label, color));
    }
    header = header
        .child(super::badge(credential, credential_color))
        .child(el().grow(1.0));
    if provider_can_configure(s, group.provider_id) {
        let provider_id = group.provider_id.to_owned();
        let label = if provider_id == OFFICIAL_PROVIDER_ID && !configured {
            "登录 DevEco Code"
        } else {
            "配置凭证"
        };
        header = header.child(
            Button::new(label)
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    s.open_provider_auth(&provider_id, tx);
                })
                .build(k)
                .key(format!("ai-model-provider-auth-{}", group.provider_id)),
        );
    }
    let mut models = col().w_full().min_w(0.0).gap(2.0);
    for (model_index, model) in group.models.iter().enumerate() {
        models = models.child(model_row(s, model_index, model, k));
    }
    let body = if group.models.is_empty() {
        official_models_hint(s, k, configured)
    } else {
        col()
            .key("ai-model-detail-models")
            .w_full()
            .min_w(0.0)
            .max_h(MODEL_LIST_MAX_HEIGHT)
            .px(8.0)
            .pt(2.0)
            .pb(8.0)
            .gap(2.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .scroll_fade(ScrollFade::strength(12.0))
            .scroll_margin(8.0)
            .child(models)
    };
    col()
        .key("ai-model-detail")
        .w_full()
        .min_w(0.0)
        .gap(0.0)
        .radius(10.0)
        .fill(Color::WHITE.alpha(0.028))
        .border(0.75, line().alpha(0.8))
        .child(
            col()
                .w_full()
                .min_w(0.0)
                .padding(12.0)
                .gap(6.0)
                .child(header)
                .child(
                    el().key("ai-model-detail-divider")
                        .w_full()
                        .h(1.0)
                        .fill(line().alpha(0.55)),
                ),
        )
        .child(body)
}

fn official_models_hint(s: &App, k: &Kit, configured: bool) -> El {
    let can_sign_in = provider_can_configure(s, OFFICIAL_PROVIDER_ID);
    let detail = if configured {
        "DevEco Code 登录凭据已保存，但服务暂未返回官方模型；点击右上角「刷新」重试，或重新登录。"
    } else if can_sign_in {
        "使用 HUAWEI ID 登录 DevEco Code 后会自动载入官方模型，登录凭据只保存在本机。"
    } else {
        "尚未连接内置 deveco-code 服务；连接后即可登录 DevEco Code 并载入官方模型。"
    };
    let mut block = col()
        .key("ai-model-official-hint")
        .w_full()
        .min_w(0.0)
        .items_center()
        .gap(8.0)
        .padding(24.0)
        .child(
            row()
                .size(34.0, 34.0)
                .center()
                .radius(10.0)
                .fill(Color::WHITE.alpha(0.04))
                .child(icon(&ic::PROVIDERS, 17.0).color(text_low())),
        )
        .child(text(detail).font(ui(9.2, 450.0)).color(text_low()).wrap());
    if can_sign_in {
        block = block.child(
            Button::new(if configured {
                "重新登录 DevEco Code"
            } else {
                "登录 DevEco Code"
            })
            .variant(if configured {
                ButtonVariant::Ghost
            } else {
                ButtonVariant::Submit
            })
            .control_size(ControlSize::Small)
            .on_press(|s: &mut App, tx: &mut Tx| {
                s.open_provider_auth(OFFICIAL_PROVIDER_ID, tx);
            })
            .build(k)
            .key("ai-model-deveco-sign-in"),
        );
    }
    block
}

fn model_row(s: &App, model_index: usize, model: &AgentModel, k: &Kit) -> El {
    let selected = s
        .selected_model
        .as_ref()
        .is_some_and(|current| current.same_model(model));
    let removing = s
        .model_settings
        .removing
        .as_ref()
        .is_some_and(|(provider, id)| provider == &model.provider_id && id == &model.model_id);
    let mut tags = row().gap(5.0).center_y();
    if selected {
        tags = tags.child(super::badge("当前", green()));
    }
    if model.custom {
        tags = tags.child(super::badge("自定义", blue_soft()));
    }
    let details = row()
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .center_y()
        .child(
            text(model.model_name.clone())
                .font(ui(9.8, if selected { 600.0 } else { 480.0 }))
                .color(if selected { text_hi() } else { text_mid() })
                .truncate()
                .help(model.model_name.clone()),
        )
        .child(tags);
    let mut subtitle = format!("{} · 支持工具调用", model.model_id);
    if let Some(context) = context_label(model.context_limit) {
        subtitle = format!("{} · {}", model.model_id, context);
    }
    if !model.variants.is_empty() {
        subtitle = format!("{subtitle} · {} 档推理", model.variants.len());
    }
    let mut entry = row()
        .key(format!("ai-model-row-{}-{model_index}", model.provider_id))
        .w_full()
        .min_w(0.0)
        .px(8.0)
        .py(5.0)
        .gap(8.0)
        .center_y()
        .radius(8.0)
        .fill(if selected {
            super::theme::accent().alpha(0.10)
        } else {
            Color::TRANSPARENT
        })
        .child(
            col().grow(1.0).min_w(0.0).gap(1.0).child(details).child(
                text(subtitle)
                    .font(ui(8.2, 430.0))
                    .color(text_low())
                    .truncate(),
            ),
        );
    if model.custom {
        let provider_id = model.provider_id.clone();
        let model_id = model.model_id.clone();
        entry = entry.child(
            Button::new(if removing { "移除中…" } else { "移除" })
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .disabled(removing)
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    s.remove_custom_model_from_settings(&provider_id, &model_id);
                    tx.animated();
                })
                .build(k)
                .key(format!(
                    "ai-model-remove-{}-{model_index}",
                    model.provider_id
                )),
        );
    }
    entry
}

fn form_field(label: &'static str, input: El) -> El {
    col()
        .w_full()
        .min_w(0.0)
        .gap(3.0)
        .child(text(label).font(ui(8.4, 560.0)).color(text_mid()))
        .child(input)
}

fn add_form(s: &App, k: &Kit) -> El {
    let pending = s.model_settings.add_pending;
    let mut form = col()
        .key("ai-model-add-form")
        .w_full()
        .min_w(0.0)
        .gap(10.0)
        .padding(14.0)
        .radius(10.0)
        .fill(Color::WHITE.alpha(0.028))
        .border(0.75, line());
    form = form.child(
        row()
            .w_full()
            .min_w(0.0)
            .gap(7.0)
            .center_y()
            .child(icon(&ic::MODELS, 14.0).color(blue_soft()))
            .child(
                text("添加模型")
                    .font(ui(9.8, 600.0))
                    .color(text_hi())
                    .grow(1.0),
            )
            .child(
                row()
                    .key("ai-model-add-close")
                    .size(22.0, 22.0)
                    .center()
                    .radius(4.0)
                    .hover_fill(Color::WHITE.alpha(0.08))
                    .press_scale(0.92)
                    .focusable(!pending)
                    .disabled(pending)
                    .role("button")
                    .label("关闭添加模型表单")
                    .help("收起添加表单（Esc）")
                    .on_press(|s: &mut App, tx: &mut Tx| {
                        s.close_model_settings_add_form();
                        tx.focus("ai-model-add", true);
                        tx.animated();
                    })
                    .child(icon(&ic::XMARK_SMALL, 10.0).color(text_low())),
            ),
    );
    form = form.child(
        row()
            .w_full()
            .min_w(0.0)
            .gap(8.0)
            .child(
                col().grow(1.0).min_w(0.0).child(form_field(
                    "服务商 ID（必填）",
                    TextInput::new(&s.model_settings.provider)
                        .label("服务商 ID（必填）")
                        .placeholder("例如 deepseek、openrouter、my-gateway")
                        .width(None)
                        .on_edit(|s: &mut App| &mut s.model_settings.provider)
                        .on_change(|s: &mut App, _tx: &mut Tx| {
                            if s.model_settings.add_error.is_some() {
                                s.model_settings.add_error = None;
                            }
                        })
                        .on_submit(|_s: &mut App, tx: &mut Tx| {
                            tx.focus("ai-model-provider-name-input", true)
                        })
                        .build(k)
                        .key("ai-model-provider-input"),
                )),
            )
            .child(
                col().grow(1.0).min_w(0.0).child(form_field(
                    "服务商名称（可选）",
                    TextInput::new(&s.model_settings.provider_name)
                        .label("服务商名称（可选）")
                        .placeholder("例如 My Gateway")
                        .width(None)
                        .on_edit(|s: &mut App| &mut s.model_settings.provider_name)
                        .on_submit(|_s: &mut App, tx: &mut Tx| {
                            tx.focus("ai-model-base-url-input", true)
                        })
                        .build(k)
                        .key("ai-model-provider-name-input"),
                )),
            ),
    );
    form = form.child(
        row()
            .w_full()
            .min_w(0.0)
            .gap(8.0)
            .child(
                col().grow(1.0).min_w(0.0).child(form_field(
                    "API 地址（新服务商必填）",
                    TextInput::new(&s.model_settings.base_url)
                        .label("API 地址（新服务商必填）")
                        .placeholder("https://api.example.com/v1")
                        .width(None)
                        .on_edit(|s: &mut App| &mut s.model_settings.base_url)
                        .on_change(|s: &mut App, _tx: &mut Tx| {
                            if s.model_settings.add_error.is_some() {
                                s.model_settings.add_error = None;
                            }
                        })
                        .on_submit(|_s: &mut App, tx: &mut Tx| {
                            tx.focus("ai-model-api-key-input", true)
                        })
                        .build(k)
                        .key("ai-model-base-url-input"),
                )),
            )
            .child(
                col().grow(1.0).min_w(0.0).child(form_field(
                    "API Key（可选）",
                    TextInput::new(&s.model_settings.api_key)
                        .label("API Key（可选）")
                        .placeholder("sk-…（仅保存在本机凭证库）")
                        .width(None)
                        .secure()
                        .on_edit(|s: &mut App| &mut s.model_settings.api_key)
                        .on_submit(|_s: &mut App, tx: &mut Tx| tx.focus("ai-model-id-input", true))
                        .build(k)
                        .key("ai-model-api-key-input"),
                )),
            ),
    );
    form = form.child(
        row()
            .w_full()
            .min_w(0.0)
            .gap(8.0)
            .child(
                col().grow(1.0).min_w(0.0).child(form_field(
                    "模型 ID（必填）",
                    TextInput::new(&s.model_settings.model_id)
                        .label("模型 ID（必填）")
                        .placeholder("例如 gpt-4o-mini、deepseek-chat")
                        .width(None)
                        .on_edit(|s: &mut App| &mut s.model_settings.model_id)
                        .on_change(|s: &mut App, _tx: &mut Tx| {
                            if s.model_settings.add_error.is_some() {
                                s.model_settings.add_error = None;
                            }
                        })
                        .on_submit(|_s: &mut App, tx: &mut Tx| {
                            tx.focus("ai-model-name-input", true)
                        })
                        .build(k)
                        .key("ai-model-id-input"),
                )),
            )
            .child(
                col().grow(1.0).min_w(0.0).child(form_field(
                    "模型名称（可选）",
                    TextInput::new(&s.model_settings.model_name)
                        .label("模型名称（可选）")
                        .placeholder("例如 GPT-4o mini")
                        .width(None)
                        .on_edit(|s: &mut App| &mut s.model_settings.model_name)
                        .on_submit(|_s: &mut App, tx: &mut Tx| {
                            tx.focus("ai-model-context-input", true)
                        })
                        .build(k)
                        .key("ai-model-name-input"),
                )),
            ),
    );
    form = form.child(
        col().w_full().min_w(0.0).max_w(360.0).child(form_field(
            "上下文长度（可选，tokens）",
            TextInput::new(&s.model_settings.context_limit)
                .label("上下文长度（可选，tokens）")
                .placeholder("例如 128000")
                .width(None)
                .on_edit(|s: &mut App| &mut s.model_settings.context_limit)
                .on_change(|s: &mut App, _tx: &mut Tx| {
                    if s.model_settings.add_error.is_some() {
                        s.model_settings.add_error = None;
                    }
                })
                .on_submit(|s: &mut App, tx: &mut Tx| s.submit_model_settings_add_form(tx))
                .build(k)
                .key("ai-model-context-input"),
        )),
    );
    if let Some(error) = &s.model_settings.add_error {
        form = form.child(
            row()
                .key("ai-model-add-error")
                .w_full()
                .min_w(0.0)
                .gap(6.0)
                .center_y()
                .padding(8.0)
                .radius(6.0)
                .fill(red().alpha(0.10))
                .border(0.5, red().alpha(0.30))
                .child(icon(&ic::WARNING, 12.0).color(red()))
                .child(
                    text(error.clone())
                        .font(ui(8.6, 480.0))
                        .color(text_hi())
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                ),
        );
    }
    let mut actions = row().w_full().min_w(0.0).gap(6.0).center_y().child(
        text("已有服务商会把模型加入该服务商；新服务商需要 API 地址 · API Key 保存在本机凭证库")
            .font(ui(8.2, 430.0))
            .color(text_low())
            .grow(1.0)
            .min_w(0.0)
            .truncate(),
    );
    actions = actions.child(
        Button::new("取消")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .disabled(pending)
            .on_press(|s: &mut App, tx: &mut Tx| {
                s.close_model_settings_add_form();
                tx.focus("ai-model-add", true);
                tx.animated();
            })
            .build(k)
            .key("ai-model-add-cancel"),
    );
    actions = actions.child(
        Button::new(if pending {
            "保存中…"
        } else {
            "保存模型"
        })
        .variant(ButtonVariant::Submit)
        .control_size(ControlSize::Small)
        .disabled(pending)
        .on_press(|s: &mut App, tx: &mut Tx| s.submit_model_settings_add_form(tx))
        .build(k)
        .key("ai-model-add-submit"),
    );
    form.child(actions)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(provider_id: &str, provider_name: &str, model_id: &str) -> AgentModel {
        AgentModel {
            provider_id: provider_id.to_owned(),
            provider_name: provider_name.to_owned(),
            provider_source: "api".to_owned(),
            model_id: model_id.to_owned(),
            model_name: model_id.to_owned(),
            tool_call: true,
            preferred: false,
            custom: false,
            context_limit: None,
            variants: Vec::new(),
        }
    }

    #[test]
    fn selected_provider_falls_back_to_preferred_or_first_visible() {
        fn ids<'a>(group: Option<&ProviderGroup<'a>>) -> Option<&'a str> {
            group.map(|group| group.provider_id)
        }
        let models = vec![
            model("deveco", "DevEco Code", "m1"),
            model("deepseek", "DeepSeek", "m2"),
            model("qwen", "Qwen", "m3"),
        ];
        let groups = provider_groups(&models);
        let visible: Vec<&ProviderGroup<'_>> = groups.iter().collect();

        assert_eq!(
            ids(resolve_selected_provider(
                Some("qwen"),
                Some("deepseek"),
                &visible
            )),
            Some("qwen")
        );
        assert_eq!(
            ids(resolve_selected_provider(None, Some("deepseek"), &visible)),
            Some("deepseek")
        );
        assert_eq!(
            ids(resolve_selected_provider(None, None, &visible)),
            Some("deveco")
        );
        assert_eq!(
            ids(resolve_selected_provider(
                Some("removed"),
                Some("hidden"),
                &visible
            )),
            Some("deveco")
        );
        let filtered: Vec<&ProviderGroup<'_>> = groups
            .iter()
            .filter(|group| group.provider_id != "qwen")
            .collect();
        assert_eq!(
            ids(resolve_selected_provider(Some("qwen"), None, &filtered)),
            Some("deveco")
        );
        assert_eq!(
            ids(resolve_selected_provider(Some("qwen"), None, &[])),
            None
        );
    }

    #[test]
    fn official_provider_group_is_always_listed_once() {
        let catalog = vec![model("qwen", "Qwen", "m1")];
        let mut groups = provider_groups(&catalog);
        ensure_official_provider_group(&mut groups);
        assert_eq!(groups[0].provider_id, OFFICIAL_PROVIDER_ID);
        assert_eq!(groups[0].provider_name, OFFICIAL_PROVIDER_NAME);
        assert_eq!(groups[0].provider_source, OFFICIAL_PROVIDER_SOURCE);
        assert!(groups[0].models.is_empty());
        assert_eq!(groups.len(), 2);

        let models = vec![
            model("deveco", "DevEco Code", "glm-5"),
            model("qwen", "Qwen", "qwen3-coder"),
        ];
        let mut signed_in = provider_groups(&models);
        ensure_official_provider_group(&mut signed_in);
        assert_eq!(
            signed_in
                .iter()
                .filter(|group| group.provider_id == OFFICIAL_PROVIDER_ID)
                .count(),
            1
        );
        assert_eq!(signed_in[0].models.len(), 1);
        assert_eq!(signed_in[0].provider_source, "api");
    }

    fn draft<'a>(provider_id: &'a str, model_id: &'a str) -> CustomModelDraft<'a> {
        CustomModelDraft {
            provider_id,
            provider_name: "",
            base_url: "",
            api_key: "",
            model_id,
            model_name: "",
            context_limit: "",
        }
    }

    #[test]
    fn builds_a_normalized_custom_model_request() {
        let request = build_custom_model_request(CustomModelDraft {
            provider_id: "  My-Gateway ",
            provider_name: " My Gateway ",
            base_url: " https://gateway.example/v1/ ",
            api_key: " sk-test ",
            model_id: " gateway-model ",
            model_name: " Gateway Model ",
            context_limit: " 128000 ",
        })
        .unwrap();
        assert_eq!(request.provider_id, "my-gateway");
        assert_eq!(request.provider_name.as_deref(), Some("My Gateway"));
        assert_eq!(
            request.base_url.as_deref(),
            Some("https://gateway.example/v1")
        );
        assert_eq!(request.api_key.as_deref(), Some("sk-test"));
        assert_eq!(request.model_id, "gateway-model");
        assert_eq!(request.model_name.as_deref(), Some("Gateway Model"));
        assert_eq!(request.context_limit, Some(128_000));
    }

    #[test]
    fn rejects_invalid_custom_model_drafts() {
        assert!(build_custom_model_request(draft("", "m1")).is_err());
        assert!(build_custom_model_request(draft("bad id", "m1")).is_err());
        assert!(build_custom_model_request(draft("deveco", "m1")).is_err());
        assert!(build_custom_model_request(draft("fresh", "")).is_err());
        assert!(build_custom_model_request(draft("fresh", "m 1")).is_err());
        let mut bad_url = draft("fresh", "m1");
        bad_url.base_url = "ftp://example.com";
        assert!(build_custom_model_request(bad_url).is_err());
        let mut empty_host = draft("fresh", "m1");
        empty_host.base_url = "https://";
        assert!(build_custom_model_request(empty_host).is_err());
        let mut zero = draft("fresh", "m1");
        zero.context_limit = "0";
        assert!(build_custom_model_request(zero).is_err());
        let mut text = draft("fresh", "m1");
        text.context_limit = "many";
        assert!(build_custom_model_request(text).is_err());
    }
}
