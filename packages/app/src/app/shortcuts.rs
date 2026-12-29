use rune::{Beat, Color, Easing, El, Sequence, col, el, row, text};

use super::{App, blue, line, mono, text_hi, text_low, text_mid, ui};

const REVEAL_ENTRY: &[Beat] = &[
    Beat::new(0.0).opacity(0.45).scale(0.985),
    Beat::new(0.32)
        .opacity(1.0)
        .scale(1.0)
        .easing(Easing::EASE_OUT),
];

struct ShortcutGroup {
    title: &'static str,
    items: &'static [ShortcutItem],
}

struct ShortcutItem {
    key: &'static str,
    keys: &'static [&'static str],
    title: &'static str,
    detail: &'static str,
}

const GROUPS: &[ShortcutGroup] = &[
    ShortcutGroup {
        title: "全局与导航",
        items: &[
            ShortcutItem {
                key: "palette",
                keys: &["⇧", "⌘", "P"],
                title: "命令面板",
                detail: "搜索并执行全部命令、工作区文件与符号",
            },
            ShortcutItem {
                key: "quick-open",
                keys: &["⌘", "P"],
                title: "快速打开",
                detail: "按文件名、路径或 :行:列 定位文件",
            },
            ShortcutItem {
                key: "workspace-search",
                keys: &["⇧", "⌘", "F"],
                title: "工作区搜索",
                detail: "在整个工作区中搜索并替换文本",
            },
            ShortcutItem {
                key: "session-search",
                keys: &["⌘", "E"],
                title: "搜索会话",
                detail: "跨工作区搜索历史对话的标题与正文",
            },
            ShortcutItem {
                key: "switch-view",
                keys: &["⌘", "1", "/", "⌘", "2"],
                title: "切换主视图",
                detail: "在编辑器与对话工作台之间切换",
            },
            ShortcutItem {
                key: "settings",
                keys: &["⌘", ","],
                title: "打开设置",
                detail: "搜索并修改 DevEco Code 的全部设置",
            },
        ],
    },
    ShortcutGroup {
        title: "AI 对话",
        items: &[
            ShortcutItem {
                key: "ai-context",
                keys: &["⌘", "U"],
                title: "添加对话上下文",
                detail: "选择文件、选区或终端输出附加到当前消息",
            },
            ShortcutItem {
                key: "ai-model",
                keys: &["⌘", "'"],
                title: "选择模型",
                detail: "搜索并切换模型与 Provider",
            },
            ShortcutItem {
                key: "ai-inspector",
                keys: &["⌥", "⌘", "I"],
                title: "打开 / 关闭检查器",
                detail: "按需查看上下文、计划、变更、任务、终端与浏览器",
            },
            ShortcutItem {
                key: "ai-stop",
                keys: &["Esc"],
                title: "停止当前任务",
                detail: "任务运行中且输入框聚焦时中止生成；排队消息会一起清空，10 秒内可撤销",
            },
            ShortcutItem {
                key: "ai-quick-edit",
                keys: &["⌘", "I"],
                title: "使用 AI 修改选区",
                detail: "在编辑器或检查器中就地生成并审阅修改",
            },
            ShortcutItem {
                key: "ai-find",
                keys: &["⌘", "F"],
                title: "在当前会话中查找",
                detail: "搜索消息、思考过程、工具输出与任务计划",
            },
        ],
    },
    ShortcutGroup {
        title: "编辑器",
        items: &[
            ShortcutItem {
                key: "save-file",
                keys: &["⌘", "S"],
                title: "保存文件",
                detail: "保存当前文件；⇧⌘S 保存全部文件",
            },
            ShortcutItem {
                key: "find",
                keys: &["⌘", "F"],
                title: "文件内查找",
                detail: "查找并按 ⌘G 跳转到下一个匹配",
            },
            ShortcutItem {
                key: "replace",
                keys: &["⌘", "H"],
                title: "文件内替换",
                detail: "在当前文件或选区内替换文本",
            },
            ShortcutItem {
                key: "multicursor-next",
                keys: &["⌘", "D"],
                title: "选择下一个匹配项",
                detail: "逐次添加匹配光标；⇧⌘L 一次选择所有出现项",
            },
            ShortcutItem {
                key: "multicursor-line",
                keys: &["⌥", "⌘", "↑", "/", "↓"],
                title: "在相邻行添加光标",
                detail: "向上或向下扩展多光标编辑",
            },
            ShortcutItem {
                key: "goto-line",
                keys: &["⌘", "G"],
                title: "跳转到行",
                detail: "输入 120 或 120:8 精确定位行列",
            },
            ShortcutItem {
                key: "split-editor",
                keys: &["⌘", "\\"],
                title: "拆分编辑器",
                detail: "在当前标签栏右侧打开第二个编辑组",
            },
            ShortcutItem {
                key: "reopen-tab",
                keys: &["⇧", "⌘", "T"],
                title: "重新打开关闭的标签",
                detail: "恢复关闭前的文件、选区与光标位置",
            },
            ShortcutItem {
                key: "markdown-preview",
                keys: &["⇧", "⌘", "V"],
                title: "Markdown 实时预览",
                detail: "在右侧打开实时预览并同步未保存修改",
            },
        ],
    },
    ShortcutGroup {
        title: "调试",
        items: &[
            ShortcutItem {
                key: "debug-start",
                keys: &["F5"],
                title: "启动 / 继续调试",
                detail: "使用所选调试配置启动，或在暂停后继续",
            },
            ShortcutItem {
                key: "debug-breakpoint",
                keys: &["F9"],
                title: "切换当前行断点",
                detail: "为光标所在行添加或移除断点",
            },
            ShortcutItem {
                key: "debug-step-over",
                keys: &["F10"],
                title: "单步跳过",
                detail: "执行当前行并停在下一行",
            },
            ShortcutItem {
                key: "debug-step-into",
                keys: &["F11"],
                title: "单步进入",
                detail: "进入当前行调用的函数；⇧F11 单步跳出",
            },
            ShortcutItem {
                key: "debug-stop",
                keys: &["⇧", "F5"],
                title: "停止调试",
                detail: "结束当前调试会话并释放被调试进程",
            },
        ],
    },
];

pub(super) fn settings_content(s: &App) -> El {
    let mut content = col().key("shortcut-groups").w_full().min_w(0.0);
    for (index, group) in GROUPS.iter().enumerate() {
        if index > 0 {
            content = content.child(el().w_full().h(8.0).fill(Color::TRANSPARENT));
        }
        content = content.child(section_label(group.title));
        for item in group.items {
            content = content.child(shortcut_row(s, item));
        }
    }
    content
}

fn section_label(title: &'static str) -> El {
    row()
        .w_full()
        .h(32.0)
        .px(18.0)
        .center_y()
        .fill(Color::WHITE.alpha(0.018))
        .border_sides([0.0, 0.0, 1.0, 0.0], line().alpha(0.5))
        .child(text(title).font(ui(8.8, 620.0)).color(text_low()))
}

fn shortcut_row(s: &App, item: &'static ShortcutItem) -> El {
    let target = format!("shortcut-row-{}", item.key);
    let reveal = s
        .settings_find
        .reveal
        .as_ref()
        .filter(|reveal| reveal.target == target);
    let content = row()
        .key(target)
        .w_full()
        .min_w(0.0)
        .min_h(46.0)
        .px(18.0)
        .py(7.0)
        .gap(14.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], line().alpha(0.55))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(item.title).font(ui(10.2, 540.0)).color(text_hi()))
                .child(
                    text(item.detail)
                        .font(ui(8.8, 430.0))
                        .color(text_low())
                        .wrap(),
                ),
        )
        .child(keys_row(item.keys));
    match reveal {
        Some(reveal) => row()
            .key(format!(
                "shortcut-row-{}-reveal-{}",
                item.key, reveal.sequence
            ))
            .w_full()
            .fill(blue().alpha(0.085))
            .border_sides([0.0, 0.0, 1.0, 0.0], blue().alpha(0.45))
            .sequence(Sequence::new(REVEAL_ENTRY))
            .child(content),
        None => content,
    }
}

fn keys_row(keys: &'static [&'static str]) -> El {
    let mut shortcuts = row().gap(4.0).center_y();
    for key in keys {
        if *key == "/" {
            shortcuts = shortcuts.child(
                text("/")
                    .font(ui(8.8, 450.0))
                    .color(text_low().alpha(0.8))
                    .px(2.0),
            );
        } else {
            shortcuts = shortcuts.child(
                row()
                    .h(22.0)
                    .min_w(22.0)
                    .px(6.0)
                    .center()
                    .radius(5.0)
                    .fill(Color::WHITE.alpha(0.055))
                    .border(0.75, line().alpha(0.8))
                    .child(text(*key).font(mono(8.2)).color(text_mid())),
            );
        }
    }
    shortcuts
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn shortcut_groups_have_unique_keys_and_non_empty_content() {
        let mut keys = HashSet::new();
        let mut titles = HashSet::new();
        for group in GROUPS {
            assert!(
                titles.insert(group.title),
                "duplicate group {}",
                group.title
            );
            assert!(!group.items.is_empty(), "empty group {}", group.title);
            for item in group.items {
                assert!(keys.insert(item.key), "duplicate shortcut key {}", item.key);
                assert!(!item.keys.is_empty());
                assert!(!item.title.is_empty());
                assert!(!item.detail.is_empty());
            }
        }
    }

    #[test]
    fn shortcut_reference_covers_agent_and_editor_workflows() {
        let lookup = |key: &str| {
            GROUPS
                .iter()
                .flat_map(|group| group.items.iter())
                .find(|item| item.key == key)
                .expect("shortcut entry")
        };
        assert_eq!(lookup("palette").keys, ["⇧", "⌘", "P"]);
        assert_eq!(lookup("ai-context").keys, ["⌘", "U"]);
        assert_eq!(lookup("ai-stop").keys, ["Esc"]);
        assert_eq!(lookup("ai-quick-edit").keys, ["⌘", "I"]);
        assert_eq!(lookup("multicursor-next").keys, ["⌘", "D"]);
        assert_eq!(lookup("debug-start").keys, ["F5"]);
    }
}
