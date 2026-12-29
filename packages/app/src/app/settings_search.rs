use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rune::{Key, KeyEvent, TextEdit, Tx};

use super::find::{FindOptions, find_ranges};
use super::settings_panel::SettingsCategory;

const SETTINGS_REVEAL_DURATION: f64 = 1.6;

static SETTINGS_REVEAL_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SettingsSearchEntry {
    pub(super) id: &'static str,
    pub(super) category: SettingsCategory,
    pub(super) title: &'static str,
    pub(super) detail: &'static str,
    pub(super) keywords: &'static str,
    pub(super) target: Option<&'static str>,
}

pub(super) struct SettingsSearchGroup {
    pub(super) category: SettingsCategory,
    pub(super) items: Vec<(usize, &'static SettingsSearchEntry)>,
}

pub(super) struct SettingsReveal {
    pub(super) target: &'static str,
    pub(super) sequence: u64,
    pub(super) until: f64,
}

pub(super) struct SettingsFind {
    pub(super) query: TextEdit,
    pub(super) selected: usize,
    pub(super) reveal: Option<SettingsReveal>,
}

impl Default for SettingsFind {
    fn default() -> Self {
        Self {
            query: TextEdit::new(""),
            selected: 0,
            reveal: None,
        }
    }
}

const ENTRIES: &[SettingsSearchEntry] = &[
    SettingsSearchEntry {
        id: "page-ai",
        category: SettingsCategory::Ai,
        title: "AI 对话",
        detail: "配置工具展示、回复发送、新对话默认审批、通知与电源偏好",
        keywords: "ai chat assistant 对话 助手 工具 消息 排队 立即发送 审批 权限 通知 电源 休眠 设置 分类",
        target: None,
    },
    SettingsSearchEntry {
        id: "page-models",
        category: SettingsCategory::Models,
        title: "模型",
        detail: "管理模型服务与 API Key；添加的自定义模型会出现在模型选择器中",
        keywords: "model models provider api key base url 模型 服务商 添加模型 移除模型 添加 自定义 移除 api 密钥 凭证 上下文 设置 分类",
        target: None,
    },
    SettingsSearchEntry {
        id: "page-skills",
        category: SettingsCategory::Skills,
        title: "技能",
        detail: "管理当前工作区与全局可用的本地技能；启用的技能会随消息提供给 AI",
        keywords: "skill skills local 技能 本地技能 导入 导出 新建 启用 停用 自动附带 设置 分类",
        target: None,
    },
    SettingsSearchEntry {
        id: "page-mcp",
        category: SettingsCategory::Mcp,
        title: "MCP 服务",
        detail: "管理 MCP 服务连接与工具访问，供 AI 在会话中调用",
        keywords: "mcp model context protocol 服务 工具 连接 断开 认证 添加 远程 本地 设置 分类",
        target: None,
    },
    SettingsSearchEntry {
        id: "page-shortcuts",
        category: SettingsCategory::Shortcuts,
        title: "快捷键",
        detail: "查看 DevEco Code Desktop 的常用键盘快捷键与输入提示",
        keywords: "shortcut shortcuts keyboard keybinding hotkey 快捷键 键盘 按键 参考 设置 分类",
        target: None,
    },
    SettingsSearchEntry {
        id: "page-editor",
        category: SettingsCategory::Editor,
        title: "文本编辑器",
        detail: "调整编辑器字号、缩进、换行与高亮辅助",
        keywords: "editor text 编辑器 字号 字体 缩进 换行 行号 高亮 设置 分类",
        target: None,
    },
    SettingsSearchEntry {
        id: "page-editing",
        category: SettingsCategory::Editing,
        title: "编辑",
        detail: "设置输入时的自动缩进与括号补全行为",
        keywords: "editing 编辑 自动缩进 括号 引号 补全 设置 分类",
        target: None,
    },
    SettingsSearchEntry {
        id: "page-save",
        category: SettingsCategory::Save,
        title: "保存",
        detail: "控制文件写入磁盘的时机以及保存时的格式化行为",
        keywords: "save 保存 自动保存 格式化 延迟 磁盘 设置 分类",
        target: None,
    },
    SettingsSearchEntry {
        id: "tool-display",
        category: SettingsCategory::Ai,
        title: "工具显示方式",
        detail: "选择 AI 工具调用以详细列表还是精简摘要展示",
        keywords: "ai tool display compact detailed 工具 调用 展示 精简 详细 时间线 输出",
        target: Some("settings-row-tool-display"),
    },
    SettingsSearchEntry {
        id: "busy-send",
        category: SettingsCategory::Ai,
        title: "回复中发送消息",
        detail: "决定回复生成期间发送的消息排队还是立即发出",
        keywords: "ai busy send queue immediate steer 回复 生成 排队 立即发送 中断 消息",
        target: Some("settings-row-busy-send"),
    },
    SettingsSearchEntry {
        id: "keep-awake",
        category: SettingsCategory::Ai,
        title: "运行时防止系统休眠",
        detail: "Agent 运行时阻止系统进入空闲休眠，任务结束后自动恢复",
        keywords: "keep awake sleep idle power 电源 休眠 睡眠 防休眠 屏幕 唤醒 运行时 agent",
        target: Some("settings-row-keep-awake"),
    },
    SettingsSearchEntry {
        id: "default-permission",
        category: SettingsCategory::Ai,
        title: "新对话默认权限",
        detail: "设置之后新建对话初始使用的工具审批策略",
        keywords: "permission approval policy 权限 审批 默认 新对话 请求批准 帮我批准 完全访问 自动批准",
        target: Some("settings-row-default-permission"),
    },
    SettingsSearchEntry {
        id: "desktop-notifications",
        category: SettingsCategory::Ai,
        title: "桌面通知",
        detail: "应用在后台时通过系统通知中心提醒",
        keywords: "notification desktop system 通知 系统 桌面 后台 提醒",
        target: Some("settings-row-desktop-notifications"),
    },
    SettingsSearchEntry {
        id: "completed-notifications",
        category: SettingsCategory::Ai,
        title: "回复完成通知",
        detail: "AI 完成一轮回复时记录通知",
        keywords: "notification completed finish 通知 回复完成 完成 提醒",
        target: Some("settings-row-completed-notifications"),
    },
    SettingsSearchEntry {
        id: "failed-notifications",
        category: SettingsCategory::Ai,
        title: "运行失败通知",
        detail: "请求失败或服务报错时记录通知",
        keywords: "notification failed error 通知 运行失败 错误 提醒",
        target: Some("settings-row-failed-notifications"),
    },
    SettingsSearchEntry {
        id: "permission-notifications",
        category: SettingsCategory::Ai,
        title: "授权请求通知",
        detail: "AI 等待工具执行授权时提醒",
        keywords: "notification permission approval 通知 授权 审批 提醒",
        target: Some("settings-row-permission-notifications"),
    },
    SettingsSearchEntry {
        id: "question-notifications",
        category: SettingsCategory::Ai,
        title: "等待回答通知",
        detail: "AI 等待你回答问题或补充信息时提醒",
        keywords: "notification question answer 通知 提问 回答 等待 提醒",
        target: Some("settings-row-question-notifications"),
    },
    SettingsSearchEntry {
        id: "font-size",
        category: SettingsCategory::Editor,
        title: "字号",
        detail: "控制编辑器代码文字大小",
        keywords: "font size zoom 字体 大小 字号 缩放",
        target: Some("settings-row-font-size"),
    },
    SettingsSearchEntry {
        id: "tab-width",
        category: SettingsCategory::Editor,
        title: "Tab 宽度",
        detail: "制表符与缩进占用的列数",
        keywords: "tab width indent spaces 制表符 缩进 列数 宽度 空格",
        target: Some("settings-row-tab-width"),
    },
    SettingsSearchEntry {
        id: "use-tabs",
        category: SettingsCategory::Editor,
        title: "使用制表符缩进",
        detail: "关闭时使用空格插入缩进",
        keywords: "tabs spaces indent 制表符 空格 缩进",
        target: Some("settings-row-use-tabs"),
    },
    SettingsSearchEntry {
        id: "word-wrap",
        category: SettingsCategory::Editor,
        title: "自动换行",
        detail: "将超出视口的代码行折到下一行显示",
        keywords: "word wrap 换行 折行 视图 视口",
        target: Some("settings-row-word-wrap"),
    },
    SettingsSearchEntry {
        id: "line-numbers",
        category: SettingsCategory::Editor,
        title: "显示行号",
        detail: "在编辑器左侧显示行号栏",
        keywords: "line numbers gutter 行号 行号栏 左侧",
        target: Some("settings-row-line-numbers"),
    },
    SettingsSearchEntry {
        id: "active-line",
        category: SettingsCategory::Editor,
        title: "高亮当前行",
        detail: "突出显示光标所在的编辑行",
        keywords: "active line highlight cursor 当前行 光标 高亮",
        target: Some("settings-row-active-line"),
    },
    SettingsSearchEntry {
        id: "matching-brackets",
        category: SettingsCategory::Editor,
        title: "高亮匹配括号",
        detail: "光标位于括号旁时标记配对位置",
        keywords: "matching brackets pairs 括号 匹配 配对 高亮",
        target: Some("settings-row-matching-brackets"),
    },
    SettingsSearchEntry {
        id: "occurrences",
        category: SettingsCategory::Editor,
        title: "高亮匹配项",
        detail: "选择文本或将光标放在单词上时，标出文档中的其他相同匹配",
        keywords: "occurrences highlight word 匹配项 单词 高亮 选择 相同",
        target: Some("settings-row-occurrences"),
    },
    SettingsSearchEntry {
        id: "auto-indent",
        category: SettingsCategory::Editing,
        title: "自动缩进",
        detail: "换行时延续当前代码块的缩进层级",
        keywords: "auto indent 自动缩进 换行 层级",
        target: Some("settings-row-auto-indent"),
    },
    SettingsSearchEntry {
        id: "auto-close-pairs",
        category: SettingsCategory::Editing,
        title: "自动闭合括号与引号",
        detail: "输入左括号或引号时补全右侧字符",
        keywords: "auto close pairs quotes brackets 自动闭合 括号 引号 补全",
        target: Some("settings-row-auto-close-pairs"),
    },
    SettingsSearchEntry {
        id: "auto-save",
        category: SettingsCategory::Save,
        title: "自动保存",
        detail: "停止输入一段时间后写入磁盘",
        keywords: "auto save 自动保存 写入 磁盘",
        target: Some("settings-row-auto-save"),
    },
    SettingsSearchEntry {
        id: "format-on-save",
        category: SettingsCategory::Save,
        title: "保存时格式化",
        detail: "保存 TypeScript 或 JavaScript 时使用内置格式化器",
        keywords: "format on save 格式化 保存 typescript javascript 内置",
        target: Some("settings-row-format-on-save"),
    },
    SettingsSearchEntry {
        id: "auto-save-delay",
        category: SettingsCategory::Save,
        title: "自动保存延迟",
        detail: "最后一次编辑到写入磁盘之间的等待时间",
        keywords: "auto save delay ms 自动保存 延迟 等待 时间 毫秒",
        target: Some("settings-row-auto-save-delay"),
    },
    SettingsSearchEntry {
        id: "shortcut-palette",
        category: SettingsCategory::Shortcuts,
        title: "命令面板",
        detail: "⇧⌘P 搜索并执行全部命令、工作区文件与符号",
        keywords: "shortcut palette command 命令面板 快捷键 搜索 执行",
        target: Some("shortcut-row-palette"),
    },
    SettingsSearchEntry {
        id: "shortcut-ai-context",
        category: SettingsCategory::Shortcuts,
        title: "AI 添加上下文",
        detail: "⌘U 选择文件、选区或终端输出附加到当前消息",
        keywords: "shortcut context attach 上下文 附件 快捷键 ai",
        target: Some("shortcut-row-ai-context"),
    },
    SettingsSearchEntry {
        id: "shortcut-ai-model",
        category: SettingsCategory::Shortcuts,
        title: "选择模型",
        detail: "⌘' 搜索并切换模型与 Provider",
        keywords: "shortcut model provider 模型 切换 快捷键 ai",
        target: Some("shortcut-row-ai-model"),
    },
    SettingsSearchEntry {
        id: "shortcut-ai-stop",
        category: SettingsCategory::Shortcuts,
        title: "停止当前任务",
        detail: "Esc 在输入框聚焦时中止当前任务；排队消息会一起清空，10 秒内可撤销",
        keywords: "shortcut stop esc abort 停止 中止 快捷键 ai",
        target: Some("shortcut-row-ai-stop"),
    },
    SettingsSearchEntry {
        id: "shortcut-ai-inspector",
        category: SettingsCategory::Shortcuts,
        title: "打开 / 关闭检查器",
        detail: "⌥⌘I 按需查看上下文、计划、变更、任务、终端与浏览器",
        keywords: "shortcut inspector 检查器 面板 快捷键 ai",
        target: Some("shortcut-row-ai-inspector"),
    },
    SettingsSearchEntry {
        id: "shortcut-ai-quick-edit",
        category: SettingsCategory::Shortcuts,
        title: "使用 AI 修改选区",
        detail: "⌘I 在编辑器或检查器中就地生成并审阅修改",
        keywords: "shortcut quick edit ai 修改 选区 快捷键",
        target: Some("shortcut-row-ai-quick-edit"),
    },
    SettingsSearchEntry {
        id: "shortcut-multicursor",
        category: SettingsCategory::Shortcuts,
        title: "多光标编辑",
        detail: "⌘D 选择下一个匹配项，⇧⌘L 选择所有出现项",
        keywords: "shortcut multicursor cursor 多光标 选择 匹配 快捷键",
        target: Some("shortcut-row-multicursor-next"),
    },
    SettingsSearchEntry {
        id: "shortcut-debug",
        category: SettingsCategory::Shortcuts,
        title: "调试快捷键",
        detail: "F5 启动或继续，F9 断点，F10 / F11 单步调试",
        keywords: "shortcut debug breakpoint step 调试 断点 单步 快捷键",
        target: Some("shortcut-row-debug-start"),
    },
];

pub(super) fn entries() -> &'static [SettingsSearchEntry] {
    ENTRIES
}

pub(super) fn find_entry(id: &str) -> Option<&'static SettingsSearchEntry> {
    entries().iter().find(|entry| entry.id == id)
}

fn normalize(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for word in value.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        if word.is_ascii() {
            out.push_str(&word.to_ascii_lowercase());
        } else {
            out.push_str(word);
        }
    }
    out
}

pub(super) fn rank(query: &str) -> Vec<&'static SettingsSearchEntry> {
    let value = normalize(query);
    if value.is_empty() {
        return Vec::new();
    }
    let tokens: Vec<&str> = value.split(' ').collect();
    let mut scored: Vec<(&'static SettingsSearchEntry, u8)> = ENTRIES
        .iter()
        .filter_map(|item| {
            let title = normalize(item.title);
            let mut primary = title.clone();
            if !item.keywords.is_empty() {
                primary.push(' ');
                primary.push_str(&normalize(item.keywords));
            }
            let detail = normalize(item.detail);
            let all_in = |hay: &str| tokens.iter().all(|token| hay.contains(token));
            let score = if title == value {
                6
            } else if title.starts_with(&value) {
                5
            } else if all_in(&title) {
                4
            } else if all_in(&primary) {
                3
            } else {
                let combined = format!("{primary} {detail}");
                if all_in(&combined) {
                    2
                } else {
                    return None;
                }
            };
            Some((item, score))
        })
        .collect();
    scored.sort_by(|(a, sa), (b, sb)| {
        sb.cmp(sa)
            .then_with(|| b.target.is_none().cmp(&a.target.is_none()))
    });
    scored.into_iter().map(|(item, _)| item).collect()
}

pub(super) fn grouped(query: &str) -> Vec<SettingsSearchGroup> {
    let mut groups: Vec<SettingsSearchGroup> = Vec::new();
    for (index, entry) in rank(query).into_iter().enumerate() {
        if let Some(group) = groups
            .iter_mut()
            .find(|group| group.category == entry.category)
        {
            group.items.push((index, entry));
        } else {
            groups.push(SettingsSearchGroup {
                category: entry.category,
                items: vec![(index, entry)],
            });
        }
    }
    groups
}

pub(super) fn highlight_ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let options = FindOptions {
        case_sensitive: false,
        whole_word: false,
        regex: false,
    };
    for token in query.split_whitespace() {
        for range in find_ranges(text, token, options) {
            if ranges
                .iter()
                .any(|existing| existing.start < range.end && range.start < existing.end)
            {
                continue;
            }
            ranges.push(range);
        }
    }
    ranges.sort_by_key(|range| range.start);
    ranges
}

impl super::App {
    pub(super) fn reset_settings_search(&mut self) {
        self.settings_find.query.replace_text("");
        self.settings_find.selected = 0;
        self.settings_find.reveal = None;
    }

    pub(super) fn focus_settings_search(&mut self, tx: &mut Tx) {
        let end = self.settings_find.query.text.len();
        if end > 0 {
            self.settings_find.query.set_selection(0, end);
        }
        tx.focus("settings-search-input", true);
        tx.animated();
    }

    pub(super) fn clear_settings_search(&mut self, tx: &mut Tx) {
        self.settings_find.query.replace_text("");
        self.settings_find.selected = 0;
        tx.animated();
    }

    pub(super) fn settings_search_query_changed(&mut self, tx: &mut Tx) {
        self.settings_find.selected = 0;
        tx.animated();
    }

    pub(super) fn handle_settings_search_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        let plain = !event.mods.cmd && !event.mods.ctrl && !event.mods.alt && !event.mods.shift;
        if !plain {
            return false;
        }
        match event.key {
            Key::Up => self.move_settings_search_selection(false, tx),
            Key::Down => self.move_settings_search_selection(true, tx),
            Key::Enter => {
                self.activate_settings_search_selection(tx);
                true
            }
            Key::Escape if !self.settings_find.query.text.trim().is_empty() => {
                self.clear_settings_search(tx);
                true
            }
            Key::Escape => {
                self.close_settings(tx);
                true
            }
            _ => false,
        }
    }

    fn move_settings_search_selection(&mut self, forward: bool, tx: &mut Tx) -> bool {
        let results = rank(&self.settings_find.query.text);
        if results.is_empty() {
            return true;
        }
        let current = self.settings_find.selected.min(results.len() - 1);
        let next = if forward {
            (current + 1) % results.len()
        } else {
            (current + results.len() - 1) % results.len()
        };
        self.settings_find.selected = next;
        tx.scroll_into_view_in(
            "settings-search-results",
            format!("settings-search-result-{}", results[next].id),
        );
        tx.animated();
        true
    }

    fn activate_settings_search_selection(&mut self, tx: &mut Tx) -> bool {
        let results = rank(&self.settings_find.query.text);
        let Some(entry) = results
            .get(self.settings_find.selected)
            .or_else(|| results.first())
            .copied()
        else {
            return false;
        };
        self.reveal_settings_search_entry(entry, tx);
        true
    }

    pub(super) fn activate_settings_search_result(&mut self, id: &str, tx: &mut Tx) -> bool {
        let Some(entry) = find_entry(id) else {
            return false;
        };
        let results = rank(&self.settings_find.query.text);
        if let Some(index) = results.iter().position(|candidate| candidate.id == id) {
            self.settings_find.selected = index;
        }
        self.reveal_settings_search_entry(entry, tx);
        true
    }

    fn reveal_settings_search_entry(&mut self, entry: &'static SettingsSearchEntry, tx: &mut Tx) {
        self.set_settings_category(entry.category);
        if let Some(target) = entry.target {
            let sequence = SETTINGS_REVEAL_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let until = tx.clock() + SETTINGS_REVEAL_DURATION;
            self.settings_find.reveal = Some(SettingsReveal {
                target,
                sequence,
                until,
            });
            tx.scroll_center_in("settings-scroll", target);
        } else {
            self.settings_find.reveal = None;
            tx.scroll_to_y("settings-scroll", 0.0);
        }
        tx.animated();
    }

    pub(super) fn poll_settings_reveal(&mut self, tx: &mut Tx) -> bool {
        let Some(reveal) = self.settings_find.reveal.as_ref() else {
            return false;
        };
        if !self.settings_open {
            self.settings_find.reveal = None;
            return true;
        }
        let now = tx.clock();
        if now >= reveal.until {
            self.settings_find.reveal = None;
            true
        } else {
            tx.wake_after(Duration::from_secs_f64(reveal.until - now));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_pages_match_category_labels() {
        for category in SettingsCategory::ALL {
            let page = entries()
                .iter()
                .find(|entry| entry.category == category && entry.target.is_none())
                .expect("category page entry");
            assert_eq!(page.title, category.label());
            assert_eq!(page.detail, category.description());
        }
    }

    #[test]
    fn shortcuts_are_searchable_and_point_to_reference_rows() {
        let page = find_entry("page-shortcuts").expect("shortcuts page entry");
        assert_eq!(page.category, SettingsCategory::Shortcuts);
        assert_eq!(rank("快捷键")[0].id, "page-shortcuts");
        for (query, expected) in [
            ("命令面板", "shortcut-palette"),
            ("上下文", "shortcut-ai-context"),
            ("停止", "shortcut-ai-stop"),
            ("多光标", "shortcut-multicursor"),
            ("断点", "shortcut-debug"),
        ] {
            let results = rank(query);
            assert!(
                results.iter().any(|entry| entry.id == expected),
                "{query} should find {expected}"
            );
        }
        for entry in entries()
            .iter()
            .filter(|entry| entry.category == SettingsCategory::Shortcuts && entry.target.is_some())
        {
            assert!(
                entry
                    .target
                    .is_some_and(|target| target.starts_with("shortcut-row-"))
            );
        }
    }

    #[test]
    fn exact_title_ranks_first() {
        let results = rank("字号");
        assert_eq!(results[0].id, "font-size");
        assert_eq!(results[0].category, SettingsCategory::Editor);
    }

    #[test]
    fn model_management_page_is_searchable() {
        let page = find_entry("page-models").expect("models page entry");
        assert_eq!(page.category, SettingsCategory::Models);
        for query in ["模型", "服务商", "API Key", "添加模型"] {
            let results = rank(query);
            assert!(
                results.iter().any(|entry| entry.id == "page-models"),
                "{query} should find the models settings page"
            );
        }
    }

    #[test]
    fn matches_keywords_and_details() {
        let results = rank("缩进");
        let ids: Vec<&str> = results.iter().map(|entry| entry.id).collect();
        assert!(ids.contains(&"tab-width"));
        assert!(ids.contains(&"use-tabs"));
        assert!(ids.contains(&"auto-indent"));

        let indent = results
            .iter()
            .find(|entry| entry.id == "auto-indent")
            .expect("auto indent match");
        assert_eq!(indent.category, SettingsCategory::Editing);
    }

    #[test]
    fn ai_permissions_and_notifications_are_searchable() {
        for query in ["默认权限", "完全访问", "approval"] {
            let results = rank(query);
            assert!(
                results.iter().any(|entry| entry.id == "default-permission"),
                "{query} should find default permission"
            );
        }
        for (query, expected) in [
            ("桌面通知", "desktop-notifications"),
            ("回复完成", "completed-notifications"),
            ("运行失败", "failed-notifications"),
            ("授权请求", "permission-notifications"),
            ("等待回答", "question-notifications"),
        ] {
            let results = rank(query);
            assert!(
                results.iter().any(|entry| entry.id == expected),
                "{query} should find {expected}"
            );
        }
        for query in ["防止系统休眠", "休眠", "keep awake"] {
            let results = rank(query);
            assert!(
                results.iter().any(|entry| entry.id == "keep-awake"),
                "{query} should find keep-awake"
            );
        }
    }

    #[test]
    fn prefix_match_ranks_ahead_of_body_match() {
        let results = rank("自动保存");
        let ids: Vec<&str> = results.iter().map(|entry| entry.id).collect();
        let save = ids.iter().position(|id| *id == "auto-save").unwrap();
        let delay = ids.iter().position(|id| *id == "auto-save-delay").unwrap();
        let page = ids.iter().position(|id| *id == "page-save").unwrap();
        assert!(save < delay);
        assert!(delay < page);
    }

    #[test]
    fn ascii_matching_is_case_insensitive() {
        let results = rank("TAB");
        let ids: Vec<&str> = results.iter().map(|entry| entry.id).collect();
        assert!(ids.contains(&"tab-width"));
        assert!(ids.contains(&"use-tabs"));
    }

    #[test]
    fn multi_token_queries_require_all_words() {
        let results = rank("自动 保存");
        let ids: Vec<&str> = results.iter().map(|entry| entry.id).collect();
        assert!(ids.contains(&"auto-save"));
        assert!(ids.contains(&"auto-save-delay"));
        assert!(!ids.contains(&"auto-indent"));
        assert!(!ids.contains(&"format-on-save"));
    }

    #[test]
    fn category_page_ranks_before_rows_on_equal_score() {
        let results = rank("保存");
        assert_eq!(results[0].id, "page-save");
    }

    #[test]
    fn empty_and_unknown_queries_return_nothing() {
        assert!(rank("").is_empty());
        assert!(rank("   ").is_empty());
        assert!(rank("绝对不存在的设置").is_empty());
        assert!(grouped("").is_empty());
    }

    #[test]
    fn category_context_does_not_pull_in_every_row() {
        let results = rank("编辑");
        let ids: Vec<&str> = results.iter().map(|entry| entry.id).collect();
        assert_eq!(ids.first().copied(), Some("page-editing"));
        assert!(ids.contains(&"page-editor"));
        assert!(ids.contains(&"font-size"));
        assert!(!ids.contains(&"tab-width"));
        assert!(!ids.contains(&"word-wrap"));
    }

    #[test]
    fn groups_preserve_flat_rank_indices() {
        let ranked = rank("保存");
        let groups = grouped("保存");
        let flat: Vec<(usize, &str)> = groups
            .iter()
            .flat_map(|group| group.items.iter().map(|(index, entry)| (*index, entry.id)))
            .collect();
        assert_eq!(flat.len(), ranked.len());
        for (position, (index, id)) in flat.iter().enumerate() {
            assert!(*index < ranked.len());
            assert_eq!(ranked[*index].id, *id);
            assert!(position < ranked.len());
        }
        let mut indices: Vec<usize> = flat.iter().map(|(index, _)| *index).collect();
        indices.sort_unstable();
        assert_eq!(indices, (0..ranked.len()).collect::<Vec<_>>());
    }

    #[test]
    fn highlights_each_query_token_in_order() {
        let ranges = highlight_ranges("自动保存延迟", "延迟 自动");
        assert_eq!(ranges.len(), 2);
        assert_eq!(&"自动保存延迟"[ranges[0].clone()], "自动");
        assert_eq!(&"自动保存延迟"[ranges[1].clone()], "延迟");
        assert!(highlight_ranges("字号", "保存").is_empty());
    }

    #[test]
    fn entries_have_unique_ids_and_targets() {
        let mut ids: Vec<&str> = entries().iter().map(|entry| entry.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), entries().len());

        let mut targets: Vec<&str> = entries().iter().filter_map(|entry| entry.target).collect();
        targets.sort_unstable();
        targets.dedup();
        assert_eq!(
            targets.len(),
            entries()
                .iter()
                .filter(|entry| entry.target.is_some())
                .count()
        );
    }
}
