use rune::{Color, Curve, Easing, El, Icon, Tx, col, el, icon, row, text};
use rune_kit::{Kit, TextInput};
use rune_theme_opencode::icons as ic;

use crate::icons as own;

use super::ai_context::AiContextKind;
#[cfg(debug_assertions)]
use super::ai_discover_store::AiDiscoverState;
use super::ai_discover_store::{
    clear_recent_ai_discover_searches, record_recent_ai_discover_search,
    record_recent_ai_discover_template, toggle_ai_discover_favorite,
};
use super::pages::{self, PageHeader};
use super::{
    App, WorkspaceMode, amber, blue_soft, green, line, red, text_hi, text_low, text_mid, theme, ui,
};

const DISCOVER_CARD_PADDING: f32 = 11.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum AiDiscoverCategory {
    #[default]
    All,
    Build,
    Review,
    Debug,
    Docs,
    Workflow,
}

impl AiDiscoverCategory {
    pub(super) const ALL: [Self; 6] = [
        Self::All,
        Self::Build,
        Self::Review,
        Self::Debug,
        Self::Docs,
        Self::Workflow,
    ];

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Build => "build",
            Self::Review => "review",
            Self::Debug => "debug",
            Self::Docs => "docs",
            Self::Workflow => "workflow",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Build => "实现",
            Self::Review => "审查",
            Self::Debug => "排障",
            Self::Docs => "文档",
            Self::Workflow => "工作流",
        }
    }

    pub(super) fn help(self) -> &'static str {
        match self {
            Self::All => "显示全部 Agent 工作流模板",
            Self::Build => "实现功能与重构模块的工作流模板",
            Self::Review => "代码审查与补全测试的工作流模板",
            Self::Debug => "定位诊断与性能问题的工作流模板",
            Self::Docs => "API 文档、发布说明与架构决策模板",
            Self::Workflow => "项目规则、长期目标与依赖审计模板",
        }
    }

    pub(super) fn matches(self, template: &AiDiscoverTemplate) -> bool {
        self == Self::All || template.category == self
    }

    fn color(self) -> Color {
        match self {
            Self::All | Self::Review => blue_soft(),
            Self::Build | Self::Workflow => theme::brand_violet(),
            Self::Debug => amber(),
            Self::Docs => green(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum AiDiscoverTemplateId {
    Feature,
    FixDiagnostics,
    Refactor,
    ReviewChanges,
    AddTests,
    Performance,
    ApiDocs,
    ReleaseNotes,
    DecisionRecord,
    InitRules,
    LongGoal,
    DependencyAudit,
}

impl AiDiscoverTemplateId {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Feature => "feature",
            Self::FixDiagnostics => "fix-diagnostics",
            Self::Refactor => "refactor",
            Self::ReviewChanges => "review-changes",
            Self::AddTests => "add-tests",
            Self::Performance => "performance",
            Self::ApiDocs => "api-docs",
            Self::ReleaseNotes => "release-notes",
            Self::DecisionRecord => "decision-record",
            Self::InitRules => "init-rules",
            Self::LongGoal => "long-goal",
            Self::DependencyAudit => "dependency-audit",
        }
    }

    pub(super) fn from_key(key: &str) -> Option<Self> {
        [
            Self::Feature,
            Self::FixDiagnostics,
            Self::Refactor,
            Self::ReviewChanges,
            Self::AddTests,
            Self::Performance,
            Self::ApiDocs,
            Self::ReleaseNotes,
            Self::DecisionRecord,
            Self::InitRules,
            Self::LongGoal,
            Self::DependencyAudit,
        ]
        .into_iter()
        .find(|id| id.key() == key)
    }

    fn icon(self) -> &'static Icon {
        match self {
            Self::Feature => &ic::CODE,
            Self::FixDiagnostics => &ic::CIRCLE_EXCLAMATION,
            Self::Refactor => &ic::OUTLINE_CODE_BRACKETS,
            Self::ReviewChanges => &ic::REVIEW,
            Self::AddTests => &ic::FLASK,
            Self::Performance => &ic::WINDOW_ANALYTICS,
            Self::ApiDocs => &ic::FILE_DOCUMENT,
            Self::ReleaseNotes => &ic::OUTLINE_LIST_CHANGELOG,
            Self::DecisionRecord => &ic::OUTLINE_BRAIN,
            Self::InitRules => &ic::WORKSPACE,
            Self::LongGoal => &ic::TASK,
            Self::DependencyAudit => &ic::CUBE,
        }
    }

    fn color(self) -> Color {
        match self {
            Self::Feature | Self::ReleaseNotes | Self::LongGoal => theme::brand_violet(),
            Self::FixDiagnostics => red(),
            Self::Refactor | Self::ReviewChanges | Self::InitRules => blue_soft(),
            Self::AddTests => green(),
            Self::Performance | Self::DecisionRecord => theme::brand_cyan(),
            Self::ApiDocs | Self::DependencyAudit => amber(),
        }
    }
}

pub(super) fn template_by_id(id: AiDiscoverTemplateId) -> &'static AiDiscoverTemplate {
    AI_DISCOVER_TEMPLATES
        .iter()
        .find(|template| template.id == id)
        .expect("every discover template id belongs to the catalog")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct AiDiscoverTemplate {
    pub(super) id: AiDiscoverTemplateId,
    pub(super) category: AiDiscoverCategory,
    pub(super) title: &'static str,
    pub(super) summary: &'static str,
    pub(super) prompt: &'static str,
    pub(super) keywords: &'static str,
}

pub(super) const AI_DISCOVER_TEMPLATES: [AiDiscoverTemplate; 12] = [
    AiDiscoverTemplate {
        id: AiDiscoverTemplateId::Feature,
        category: AiDiscoverCategory::Build,
        title: "实现一个新功能",
        summary: "先梳理架构与调用链，再以最小改动实现并补齐验证。",
        prompt: "请帮我实现一个新功能。开始前先检查现有架构、相关模块与调用链，明确约束后再动手：\n\n1. 先用简短清单列出实现计划与关键取舍\n2. 以最小改动完成实现，保持现有代码风格\n3. 补充或更新测试，并运行最相关的验证命令\n4. 汇总修改文件、验证结果与仍需注意的风险",
        keywords: "功能 实现 feature 开发 需求",
    },
    AiDiscoverTemplate {
        id: AiDiscoverTemplateId::FixDiagnostics,
        category: AiDiscoverCategory::Debug,
        title: "修复当前诊断",
        summary: "结合问题和源码复现根因，修复后执行针对性回归验证。",
        prompt: "请检查当前工作区的编译错误、Lint 与运行诊断，优先修复能够确定根因的问题：\n\n1. 先复现或定位错误，说明根因与影响范围\n2. 修复实现而不是只压制告警\n3. 检查相邻边界条件，补充对应测试\n4. 重新运行构建或测试，确认错误已消失",
        keywords: "修复 诊断 错误 编译 lint diagnostic bug",
    },
    AiDiscoverTemplate {
        id: AiDiscoverTemplateId::Refactor,
        category: AiDiscoverCategory::Build,
        title: "重构一个模块",
        summary: "在不改变外部行为的前提下降低复杂度并保持可验证性。",
        prompt: "请重构当前任务提到的模块，目标是提升可读性、职责边界与可维护性，同时保持外部行为不变：\n\n1. 先说明现状、痛点与重构边界\n2. 分小步完成修改，避免无意义的大范围改写\n3. 保留或补充回归测试来证明行为一致\n4. 运行格式化和测试，并总结结构变化",
        keywords: "重构 模块 refactor 架构 可维护性",
    },
    AiDiscoverTemplate {
        id: AiDiscoverTemplateId::ReviewChanges,
        category: AiDiscoverCategory::Review,
        title: "审查未提交变更",
        summary: "从正确性、边界条件、并发和回归风险审视当前改动。",
        prompt: "请审查当前工作区的未提交变更，优先寻找会造成真实风险的缺陷：\n\n1. 按严重程度列出问题，并给出文件、位置与触发条件\n2. 重点关注正确性、边界条件、并发、错误处理与回归风险\n3. 检查测试是否覆盖关键路径，以及是否存在遗漏的调用点\n4. 如果不需要修改文件，只输出审查结论；提出修改前先说明理由",
        keywords: "审查 review code review git 改动 风险",
    },
    AiDiscoverTemplate {
        id: AiDiscoverTemplateId::AddTests,
        category: AiDiscoverCategory::Review,
        title: "补全关键测试",
        summary: "围绕核心路径、异常分支和回归点设计并运行测试。",
        prompt: "请分析当前任务的测试缺口，并补全最有价值、最稳定的自动化测试：\n\n1. 先列出需要覆盖的正常路径、边界条件与错误分支\n2. 遵循项目已有测试框架、命名与目录约定\n3. 测试应验证行为而不是实现细节，避免依赖不稳定的时间或环境\n4. 运行新增测试并汇总通过情况",
        keywords: "测试 test 单元测试 回归 覆盖 pytest cargo",
    },
    AiDiscoverTemplate {
        id: AiDiscoverTemplateId::Performance,
        category: AiDiscoverCategory::Debug,
        title: "排查性能瓶颈",
        summary: "先测量再优化，定位热点并验证优化前后的真实收益。",
        prompt: "请排查当前任务的性能瓶颈，并基于证据完成优化：\n\n1. 先明确性能目标、输入规模与可复现的测量方式\n2. 定位热点、重复计算、阻塞 IO 或不必要的内存分配\n3. 优先实施低风险、收益明确的优化，不牺牲正确性\n4. 提供优化前后的对比结果与剩余瓶颈",
        keywords: "性能 优化 慢 卡顿 profile benchmark 内存",
    },
    AiDiscoverTemplate {
        id: AiDiscoverTemplateId::ApiDocs,
        category: AiDiscoverCategory::Docs,
        title: "生成 API 文档",
        summary: "从真实公开接口提取签名、行为、示例与错误语义。",
        prompt: "请为当前任务涉及的公开 API 编写或更新文档：\n\n1. 以源码为准，列出模块职责、公开类型、函数签名与参数约束\n2. 说明返回值、错误语义、副作用与最小可运行示例\n3. 修正文档中已经过时的描述，不编造不存在的接口\n4. 保持项目现有文档风格与目录结构",
        keywords: "api 文档 documentation docs 接口 注释",
    },
    AiDiscoverTemplate {
        id: AiDiscoverTemplateId::ReleaseNotes,
        category: AiDiscoverCategory::Docs,
        title: "整理发布说明",
        summary: "根据真实提交与变更差异归纳新增、修复和破坏性变更。",
        prompt: "请根据当前仓库最近的 Git 提交与工作区变更整理一份发布说明：\n\n1. 按新增功能、问题修复、体验改进和破坏性变更分类\n2. 每条说明都来自真实代码或提交，不夸大、不编造\n3. 标明升级注意事项、迁移步骤与已知限制\n4. 输出简洁、可直接粘贴到发布页面的 Markdown",
        keywords: "发布 说明 release notes changelog 版本 更新",
    },
    AiDiscoverTemplate {
        id: AiDiscoverTemplateId::DecisionRecord,
        category: AiDiscoverCategory::Docs,
        title: "编写架构决策记录",
        summary: "沉淀背景、备选方案、取舍与后续影响，便于团队复用。",
        prompt: "请为当前讨论的技术选择编写一份架构决策记录（ADR）：\n\n1. 说明背景、要解决的问题与约束条件\n2. 对比至少两个可行方案及其成本、收益与风险\n3. 写明最终决策、选择理由与明确不采用的方案\n4. 补充迁移路径、验证方式与未来重新评估的条件",
        keywords: "架构 决策 adr 设计 方案 取舍",
    },
    AiDiscoverTemplate {
        id: AiDiscoverTemplateId::InitRules,
        category: AiDiscoverCategory::Workflow,
        title: "初始化项目规则",
        summary: "扫描项目结构、真实命令与代码约定，生成 AGENTS.md。",
        prompt: "/init",
        keywords: "初始化 规则 agents.md init 项目 约定",
    },
    AiDiscoverTemplate {
        id: AiDiscoverTemplateId::LongGoal,
        category: AiDiscoverCategory::Workflow,
        title: "梳理并推进长期目标",
        summary: "把大目标拆成可验证阶段，持续执行、记录进度并收敛结果。",
        prompt: "请把我的目标拆解为可持续推进、可验证的阶段计划，并开始执行第一阶段：\n\n1. 先确认目标、范围、约束与完成标准\n2. 拆成 3–6 个可独立验证的里程碑，标明依赖与风险\n3. 优先完成当前最有价值的步骤，并记录验证证据\n4. 每个阶段结束后更新计划，说明下一步与阻塞点",
        keywords: "目标 goal 长期 计划 plan 里程碑 推进",
    },
    AiDiscoverTemplate {
        id: AiDiscoverTemplateId::DependencyAudit,
        category: AiDiscoverCategory::Workflow,
        title: "审计依赖与配置",
        summary: "检查过期依赖、重复版本、风险配置与本机工具链假设。",
        prompt: "请审计当前项目的依赖与工程配置：\n\n1. 检查依赖清单、锁文件、重复版本与明显过期的包\n2. 检查脚本、构建配置和环境假设是否存在风险或不可复现之处\n3. 区分可以安全升级、需要迁移和暂不建议改动的内容\n4. 如果执行修改，运行构建与测试并汇总影响",
        keywords: "依赖 审计 安全 dependency audit lock 配置",
    },
];

fn template_query_matches(template: &AiDiscoverTemplate, query: &str) -> bool {
    let terms = query
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    if terms.is_empty() {
        return true;
    }
    let haystack = format!(
        "{} {} {} {}",
        template.title,
        template.summary,
        template.keywords,
        template.category.label(),
    )
    .to_lowercase();
    terms.iter().all(|term| haystack.contains(term))
}

pub(super) fn filtered_discover_templates(
    category: AiDiscoverCategory,
    query: &str,
) -> Vec<AiDiscoverTemplate> {
    AI_DISCOVER_TEMPLATES
        .iter()
        .copied()
        .filter(|template| category.matches(template) && template_query_matches(template, query))
        .collect()
}

pub(super) fn filtered_discover_templates_for(
    category: AiDiscoverCategory,
    query: &str,
    favorites_only: bool,
    favorites: &[AiDiscoverTemplateId],
) -> Vec<AiDiscoverTemplate> {
    let matches = filtered_discover_templates(category, query);
    let mut ordered = Vec::with_capacity(matches.len());
    if favorites_only {
        for id in favorites {
            if let Some(template) = matches.iter().find(|template| template.id == *id)
                && !ordered
                    .iter()
                    .any(|item: &AiDiscoverTemplate| item.id == *id)
            {
                ordered.push(*template);
            }
        }
        return ordered;
    }
    for id in favorites {
        if let Some(template) = matches.iter().find(|template| template.id == *id)
            && !ordered
                .iter()
                .any(|item: &AiDiscoverTemplate| item.id == *id)
        {
            ordered.push(*template);
        }
    }
    for template in matches {
        if !ordered.iter().any(|item| item.id == template.id) {
            ordered.push(template);
        }
    }
    ordered
}

impl App {
    pub(super) fn open_ai_discover_page(&mut self, tx: &mut Tx) {
        self.close_ai_prompt_reference_popovers();
        self.close_feature_pages();
        self.settings_open = false;
        let pending_search = self.ai_discover_search.text.clone();
        self.record_ai_discover_search(&pending_search);
        self.ai_discover_search.replace_text("");
        self.ai_discover_category = AiDiscoverCategory::All;
        self.ai_discover_favorites_only = false;
        self.ai_discover_open = true;
        tx.animated();
    }

    pub(super) fn close_ai_discover_page_state(&mut self) {
        let pending_search = self.ai_discover_search.text.clone();
        self.record_ai_discover_search(&pending_search);
        self.ai_discover_open = false;
        self.ai_discover_search.replace_text("");
        self.ai_discover_category = AiDiscoverCategory::All;
        self.ai_discover_favorites_only = false;
    }

    pub(super) fn set_ai_discover_category(&mut self, category: AiDiscoverCategory) {
        self.ai_discover_category = category;
        self.ai_discover_favorites_only = false;
    }

    pub(super) fn set_ai_discover_favorites_only(&mut self, favorites_only: bool) {
        self.ai_discover_favorites_only = favorites_only;
        if favorites_only {
            self.ai_discover_category = AiDiscoverCategory::All;
        }
    }

    pub(super) fn toggle_ai_discover_favorite(&mut self, template_id: AiDiscoverTemplateId) {
        let title = template_by_id(template_id).title;
        let favorited = toggle_ai_discover_favorite(&mut self.ai_discover_state, template_id);
        self.notice = Some(if favorited {
            format!("已收藏“{title}”")
        } else {
            format!("已取消收藏“{title}”")
        });
        self.persist_ai_discover_state();
    }

    fn record_ai_discover_recent(&mut self, template_id: AiDiscoverTemplateId) {
        if record_recent_ai_discover_template(&mut self.ai_discover_state, template_id) {
            self.persist_ai_discover_state();
        }
    }

    fn record_ai_discover_search(&mut self, query: &str) {
        if record_recent_ai_discover_search(&mut self.ai_discover_state, query) {
            self.persist_ai_discover_state();
        }
    }

    fn clear_ai_discover_recent_searches(&mut self) {
        if clear_recent_ai_discover_searches(&mut self.ai_discover_state) {
            self.persist_ai_discover_state();
            self.notice = Some("已清除最近搜索记录".to_owned());
        }
    }

    fn apply_ai_discover_recent_search(&mut self, query: String, tx: &mut Tx) {
        self.ai_discover_search.replace_text(&query);
        self.record_ai_discover_search(&query);
        tx.focus("ai-discover-search-input", true);
        tx.animated();
    }

    fn persist_ai_discover_state(&mut self) {
        let Some(path) = self.ai_discover_state_path.clone() else {
            return;
        };
        if let Err(error) =
            super::ai_discover_store::save_ai_discover_state(&path, &self.ai_discover_state)
        {
            self.notice = Some(error);
        }
    }

    pub(super) fn apply_ai_discover_template(
        &mut self,
        template_id: AiDiscoverTemplateId,
        tx: &mut Tx,
    ) {
        let Some(template) = AI_DISCOVER_TEMPLATES
            .iter()
            .find(|template| template.id == template_id)
            .copied()
        else {
            return;
        };
        self.record_ai_discover_recent(template_id);
        self.close_ai_discover_page_state();
        if self.workspace_mode != WorkspaceMode::Ai {
            self.enter_ai_mode(tx);
        } else {
            self.close_feature_pages();
            self.settings_open = false;
            self.workspace_mode = WorkspaceMode::Ai;
        }
        let current = self.agent_prompt.text.trim();
        let appended = !current.is_empty() && current != template.prompt;
        if current.is_empty() || current == template.prompt {
            self.agent_prompt.replace_text(template.prompt);
            self.composer_undo = None;
        } else {
            let mut next = self.agent_prompt.text.trim_end().to_owned();
            next.push_str("\n\n");
            next.push_str(template.prompt);
            self.agent_prompt.replace_text(next);
            self.composer_undo = None;
        }
        let end = self.agent_prompt.text.len();
        self.agent_prompt.set_selection(end, end);
        let attached_diff = if template_id == AiDiscoverTemplateId::ReviewChanges {
            match self.attach_active_diff_to_ai_context() {
                Ok(Some(label)) => Some(label),
                Ok(None) => self
                    .ai_context
                    .attachments()
                    .iter()
                    .find(|attachment| attachment.kind == AiContextKind::Diff)
                    .map(|attachment| attachment.label(None)),
                Err(_) => None,
            }
        } else {
            None
        };
        self.notice = Some(match (appended, attached_diff) {
            (true, Some(label)) => {
                format!(
                    "已将“{}”追加到当前输入草稿，并附带上下文「{label}」",
                    template.title
                )
            }
            (true, None) => format!("已将“{}”追加到当前输入草稿", template.title),
            (false, Some(label)) => {
                format!(
                    "已填入“{}”，并附带上下文「{label}」，可继续补充后发送",
                    template.title
                )
            }
            (false, None) => format!("已填入“{}”，可继续补充后发送", template.title),
        });
        tx.focus("ai-prompt", true);
        tx.animated();
    }

    #[cfg(debug_assertions)]
    pub(super) fn install_debug_discover(&mut self, tx: &mut Tx) {
        self.ai_discover_state = AiDiscoverState {
            favorites: vec![
                AiDiscoverTemplateId::ReleaseNotes,
                AiDiscoverTemplateId::AddTests,
            ],
            recent: vec![
                AiDiscoverTemplateId::Performance,
                AiDiscoverTemplateId::AddTests,
                AiDiscoverTemplateId::ApiDocs,
            ],
            recent_searches: vec!["测试".to_owned(), "发布 说明".to_owned(), "重构".to_owned()],
        };
        self.workspace_mode = WorkspaceMode::Ai;
        self.sidebar_visible = true;
        self.open_ai_discover_page(tx);
    }
}

fn discover_filter_chip(label: String, active: bool, category: AiDiscoverCategory) -> El {
    row()
        .key(format!("ai-discover-filter-{}", category.key()))
        .h(24.0)
        .px(7.0)
        .center_y()
        .radius(6.0)
        .fill(if active {
            blue_soft().alpha(0.16)
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(Color::WHITE.alpha(0.06))
        .press_fill(Color::WHITE.alpha(0.09))
        .press_scale(0.96)
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.06))
        .no_focus_ring()
        .role("button")
        .label(label.clone())
        .help(category.help())
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.set_ai_discover_category(category);
            tx.animated();
        })
        .child(
            text(label)
                .font(ui(8.0, if active { 620.0 } else { 480.0 }))
                .color(if active { blue_soft() } else { text_mid() }),
        )
}

fn discover_favorite_button(template: &AiDiscoverTemplate, favorited: bool) -> El {
    let accent = amber();
    let id = template.id;
    let title = template.title;
    row()
        .key(format!("ai-discover-favorite-{}", template.id.key()))
        .size(24.0, 24.0)
        .center()
        .radius(7.0)
        .fill(if favorited {
            accent.alpha(0.15)
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(accent.alpha(0.14))
        .press_fill(accent.alpha(0.20))
        .press_scale(0.92)
        .press_motion(
            Curve::tween(0.09, Easing::EASE_OUT),
            Curve::tween(0.16, Easing::EASE_OUT),
        )
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.06))
        .no_focus_ring()
        .role("button")
        .label(if favorited {
            format!("取消收藏模板：{title}")
        } else {
            format!("收藏模板：{title}")
        })
        .help(if favorited {
            "从收藏中移除该工作流模板"
        } else {
            "收藏后可在“收藏”筛选中快速找到"
        })
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.toggle_ai_discover_favorite(id);
            tx.animated();
        })
        .child(
            icon(
                if favorited {
                    &own::STAR_FILLED
                } else {
                    &own::STAR
                },
                12.0,
            )
            .color(if favorited { accent } else { text_low() }),
        )
}

fn discover_template_card(template: &AiDiscoverTemplate, favorited: bool) -> El {
    let accent = template.id.color();
    let category_color = template.category.color();
    let id = template.id;
    let title = template.title;
    col()
        .key(format!("ai-discover-template-{}", template.id.key()))
        .grow(1.0)
        .flex_basis(0.0)
        .min_w(0.0)
        .min_h(128.0)
        .padding(DISCOVER_CARD_PADDING)
        .gap(8.0)
        .radius(14.0)
        .fill(Color::srgb(0x202226))
        .shadow(0.0, 8.0, Color::BLACK.alpha(0.18))
        .hover_fill(Color::srgb(0x252830))
        .press_fill(Color::srgb(0x282b34))
        .press_scale(0.995)
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.04))
        .no_focus_ring()
        .role("button")
        .label(format!("使用模板：{title}"))
        .help(format!(
            "{}；点击后只填入输入框，不会自动发送",
            template.summary
        ))
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.apply_ai_discover_template(id, tx);
        })
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(9.0)
                .center_y()
                .child(
                    el().size(32.0, 32.0)
                        .center()
                        .radius(9.0)
                        .fill(accent.alpha(0.14))
                        .linear_gradient(
                            0.75,
                            [(0.0, accent.alpha(0.28)), (1.0, category_color.alpha(0.08))],
                        )
                        .shadow(0.0, 5.0, accent.alpha(0.18))
                        .child(icon(id.icon(), 15.0).color(accent)),
                )
                .child(
                    text(template.title)
                        .font(ui(10.0, 600.0))
                        .color(text_hi())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(
                    text(template.category.label())
                        .font(ui(7.8, 560.0))
                        .color(category_color)
                        .px(5.0)
                        .py(1.5)
                        .radius(4.0)
                        .fill(category_color.alpha(0.12)),
                )
                .child(discover_favorite_button(template, favorited)),
        )
        .child(
            text(template.summary)
                .font(ui(8.8, 440.0))
                .color(text_mid())
                .wrap(),
        )
        .child(el().grow(1.0))
        .child(
            row()
                .w_full()
                .gap(5.0)
                .center_y()
                .child(
                    text("使用模板")
                        .font(ui(8.2, 560.0))
                        .color(accent)
                        .grow(1.0),
                )
                .child(text("仅填入输入框").font(ui(7.6, 430.0)).color(text_low()))
                .child(icon(&ic::ARROW_RIGHT, 11.0).color(accent)),
        )
}

fn discover_favorite_filter_chip(label: String, active: bool) -> El {
    let accent = amber();
    row()
        .key("ai-discover-filter-favorites")
        .h(24.0)
        .px(7.0)
        .gap(4.0)
        .center_y()
        .radius(6.0)
        .fill(if active {
            accent.alpha(0.15)
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(accent.alpha(0.10))
        .press_fill(accent.alpha(0.18))
        .press_scale(0.96)
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.06))
        .no_focus_ring()
        .role("button")
        .label(label.clone())
        .help(if active {
            "退出收藏筛选，显示全部工作流"
        } else {
            "只显示已收藏的 Agent 工作流模板"
        })
        .on_press(move |s: &mut App, tx: &mut Tx| {
            let next = !s.ai_discover_favorites_only;
            s.set_ai_discover_favorites_only(next);
            tx.animated();
        })
        .child(
            icon(
                if active {
                    &own::STAR_FILLED
                } else {
                    &own::STAR
                },
                10.0,
            )
            .color(if active { accent } else { text_low() }),
        )
        .child(
            text(label)
                .font(ui(8.0, if active { 620.0 } else { 480.0 }))
                .color(if active { accent } else { text_mid() }),
        )
}

fn recent_discover_card(template: &AiDiscoverTemplate) -> El {
    let accent = template.id.color();
    let id = template.id;
    let title = template.title;
    row()
        .key(format!("ai-discover-recent-{}", template.id.key()))
        .h(31.0)
        .px(7.0)
        .gap(6.0)
        .center_y()
        .radius(9.0)
        .fill(Color::WHITE.alpha(0.035))
        .hover_fill(accent.alpha(0.10))
        .press_fill(accent.alpha(0.15))
        .press_scale(0.98)
        .press_motion(
            Curve::tween(0.09, Easing::EASE_OUT),
            Curve::tween(0.16, Easing::EASE_OUT),
        )
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.06))
        .no_focus_ring()
        .role("button")
        .label(format!("最近使用：{title}"))
        .help(format!(
            "{}；点击后只填入输入框，不会自动发送",
            template.summary
        ))
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.apply_ai_discover_template(id, tx);
        })
        .child(
            el().size(20.0, 20.0)
                .center()
                .radius(6.0)
                .fill(accent.alpha(0.14))
                .child(icon(template.id.icon(), 10.5).color(accent)),
        )
        .child(
            text(title)
                .font(ui(8.4, 540.0))
                .color(text_hi())
                .max_w(168.0)
                .truncate(),
        )
        .child(icon(&ic::ARROW_RIGHT, 9.5).color(accent.alpha(0.82)))
}

fn recent_search_chip(query: String, index: usize) -> El {
    let accent = theme::brand_cyan();
    let label = query.clone();
    let fill = query.clone();
    row()
        .key(format!("ai-discover-recent-search-{index}"))
        .h(25.0)
        .px(8.0)
        .gap(5.0)
        .center_y()
        .radius(12.5)
        .fill(Color::WHITE.alpha(0.04))
        .border(0.7, line().alpha(0.95))
        .hover_fill(accent.alpha(0.10))
        .press_fill(accent.alpha(0.16))
        .press_scale(0.96)
        .press_motion(
            Curve::tween(0.09, Easing::EASE_OUT),
            Curve::tween(0.16, Easing::EASE_OUT),
        )
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.06))
        .no_focus_ring()
        .role("button")
        .label(format!("再次搜索：{label}"))
        .help(format!("把“{label}”填入搜索框"))
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.apply_ai_discover_recent_search(fill.clone(), tx);
        })
        .child(icon(&ic::MAGNIFYING_GLASS, 10.5).color(accent))
        .child(
            text(label)
                .font(ui(8.2, 500.0))
                .color(text_mid())
                .max_w(180.0)
                .truncate(),
        )
}

fn discover_recent_searches_section(s: &App) -> Option<El> {
    if s.ai_discover_state.recent_searches.is_empty() {
        return None;
    }
    let mut chips = row().w_full().min_w(0.0).gap(6.0).flex_wrap().center_y();
    for (index, query) in s.ai_discover_state.recent_searches.iter().enumerate() {
        chips = chips.child(recent_search_chip(query.clone(), index));
    }
    Some(
        col()
            .key("ai-discover-recent-searches-section")
            .w_full()
            .gap(7.0)
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(icon(&ic::OUTLINE_ROTATE_CLOCKWISE, 11.0).color(theme::brand_cyan()))
                    .child(text("最近搜索").font(ui(8.8, 600.0)).color(text_mid()))
                    .child(
                        text("点击即可回填，继续组合分类与收藏筛选")
                            .font(ui(8.0, 430.0))
                            .color(text_low())
                            .truncate(),
                    )
                    .child(el().grow(1.0))
                    .child(
                        row()
                            .key("ai-discover-recent-searches-clear")
                            .h(22.0)
                            .px(6.0)
                            .gap(3.0)
                            .center_y()
                            .radius(6.0)
                            .hover_fill(Color::WHITE.alpha(0.06))
                            .press_fill(Color::WHITE.alpha(0.10))
                            .press_scale(0.96)
                            .focusable(true)
                            .focus_fill(Color::WHITE.alpha(0.06))
                            .no_focus_ring()
                            .role("button")
                            .label("清除最近搜索")
                            .help("清除已保存的 Agent 工作流搜索记录")
                            .on_press(|s: &mut App, tx: &mut Tx| {
                                s.clear_ai_discover_recent_searches();
                                tx.animated();
                            })
                            .child(icon(&ic::TRASH, 10.0).color(text_low()))
                            .child(text("清除").font(ui(7.8, 500.0)).color(text_low())),
                    ),
            )
            .child(chips),
    )
}

fn discover_recent_section(s: &App) -> Option<El> {
    if !s.ai_discover_state.recent.is_empty() {
        let mut chips = row().w_full().min_w(0.0).gap(6.0).flex_wrap();
        for id in &s.ai_discover_state.recent {
            chips = chips.child(recent_discover_card(template_by_id(*id)));
        }
        Some(
            col()
                .key("ai-discover-recent-section")
                .w_full()
                .gap(7.0)
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .center_y()
                        .child(icon(&ic::OUTLINE_ROTATE_CLOCKWISE, 11.0).color(theme::brand_cyan()))
                        .child(text("最近使用").font(ui(8.8, 600.0)).color(text_mid()))
                        .child(
                            text("按使用顺序排列，点击即可再次填入")
                                .font(ui(8.0, 430.0))
                                .color(text_low()),
                        ),
                )
                .child(chips),
        )
    } else {
        None
    }
}

pub(super) fn discover_page(s: &App, k: &Kit) -> El {
    let query = s.ai_discover_search.text.trim();
    let favorite_count = s.ai_discover_state.favorites.len();
    let filtered = filtered_discover_templates_for(
        s.ai_discover_category,
        query,
        s.ai_discover_favorites_only,
        &s.ai_discover_state.favorites,
    );
    let total = AI_DISCOVER_TEMPLATES.len();
    let searching = !query.is_empty()
        || s.ai_discover_category != AiDiscoverCategory::All
        || s.ai_discover_favorites_only;
    let favorite_order_hint = if favorite_count > 0 && !s.ai_discover_favorites_only {
        " · 收藏优先"
    } else {
        ""
    };
    let count_for = |category: AiDiscoverCategory| {
        AI_DISCOVER_TEMPLATES
            .iter()
            .filter(|template| category.matches(template))
            .count()
    };
    let workspace_name = s.workspace.as_ref().map_or_else(
        || "未打开工作区".to_owned(),
        |workspace| workspace.snapshot().name.clone(),
    );
    let header = PageHeader {
        key: "discover",
        icon: &ic::OUTLINE_BRAIN,
        accent: theme::brand_violet(),
        title: "发现".to_owned(),
        subtitle: format!("{workspace_name} · 选择适合当前任务的 Agent 工作流，填入后可继续补充"),
        badge: Some((format!("{total} 个工作流"), theme::brand_cyan())),
        back_key: "ai-discover-back",
        back_help: "返回对话（Esc）",
        on_back: |s: &mut App, tx: &mut Tx| {
            s.close_ai_discover_page_state();
            tx.focus("ai-prompt", true);
            tx.animated();
        },
        actions: Vec::new(),
    };
    let search_bar = row().w_full().child(
        TextInput::new(&s.ai_discover_search)
            .label("搜索 Agent 工作流")
            .placeholder("搜索场景或任务，例如：测试、重构、发布、性能…")
            .leading_icon(&ic::MAGNIFYING_GLASS)
            .leading_icon_size(13.0)
            .width(None)
            .clear_button()
            .clear_button_label("清除工作流搜索")
            .on_action(|s: &mut App, tx: &mut Tx| {
                s.ai_discover_search.replace_text("");
                tx.focus("ai-discover-search-input", true);
                tx.animated();
            })
            .on_edit(|s: &mut App| &mut s.ai_discover_search)
            .on_change(|_s: &mut App, tx: &mut Tx| {
                tx.animated();
            })
            .on_submit(|s: &mut App, _tx: &mut Tx| {
                let query = s.ai_discover_search.text.clone();
                s.record_ai_discover_search(&query);
            })
            .build(k)
            .key("ai-discover-search-input"),
    );
    let filter_bar = row()
        .w_full()
        .gap(4.0)
        .center_y()
        .children(AiDiscoverCategory::ALL.iter().map(|&category| {
            discover_filter_chip(
                format!("{} {}", category.label(), count_for(category)),
                s.ai_discover_category == category,
                category,
            )
        }))
        .child(discover_favorite_filter_chip(
            format!("收藏 {favorite_count}"),
            s.ai_discover_favorites_only,
        ))
        .child(el().grow(1.0))
        .child(
            text(if searching {
                format!(
                    "显示 {} / {} 个工作流{favorite_order_hint}",
                    filtered.len(),
                    total
                )
            } else {
                format!("{total} 个即用工作流{favorite_order_hint} · 不会自动发送")
            })
            .font(ui(8.8, 500.0))
            .color(text_low()),
        );
    let mut content = col()
        .key("ai-discover-content-column")
        .w_full()
        .min_w(0.0)
        .gap(10.0)
        .child(search_bar);
    if query.is_empty()
        && let Some(recent_searches) = discover_recent_searches_section(s)
    {
        content = content.child(recent_searches);
    }
    content = content.child(filter_bar);
    if query.is_empty()
        && s.ai_discover_category == AiDiscoverCategory::All
        && !s.ai_discover_favorites_only
        && let Some(recent) = discover_recent_section(s)
    {
        content = content.child(recent);
    }
    if filtered.is_empty() {
        let (empty_title, empty_hint) = if s.ai_discover_favorites_only {
            (
                "还没有收藏匹配的工作流",
                "点击模板卡片右上角的星标，收藏常用工作流。",
            )
        } else {
            (
                "没有匹配的工作流模板",
                "试试更短的关键词，或切换到“全部”分类。",
            )
        };
        content = content.child(
            pages::content_card().key("ai-discover-empty-card").child(
                col()
                    .key("ai-discover-empty")
                    .w_full()
                    .py(34.0)
                    .gap(8.0)
                    .items_center()
                    .child(icon(&ic::OUTLINE_BRAIN, 22.0).color(text_low()))
                    .child(text(empty_title).font(ui(10.2, 580.0)).color(text_hi()))
                    .child(text(empty_hint).font(ui(8.8, 440.0)).color(text_low())),
            ),
        );
    } else {
        let mut grid = col().key("ai-discover-grid").w_full().min_w(0.0).gap(10.0);
        for chunk in filtered.chunks(2) {
            let mut grid_row = row().w_full().min_w(0.0).gap(10.0).items_stretch();
            for template in chunk {
                grid_row = grid_row.child(discover_template_card(
                    template,
                    s.ai_discover_state.favorites.contains(&template.id),
                ));
            }
            if chunk.len() == 1 {
                grid_row = grid_row.child(
                    el().grow(1.0)
                        .flex_basis(0.0)
                        .min_w(0.0)
                        .padding(DISCOVER_CARD_PADDING),
                );
            }
            grid = grid.child(grid_row);
        }
        content = content.child(grid);
    }
    pages::page_frame(header, content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn template_catalog_is_complete_and_unique() {
        assert_eq!(AI_DISCOVER_TEMPLATES.len(), 12);
        let mut ids = HashSet::new();
        let mut titles = HashSet::new();
        let mut prompts = HashSet::new();
        for template in AI_DISCOVER_TEMPLATES {
            assert!(ids.insert(template.id));
            assert!(titles.insert(template.title));
            assert!(prompts.insert(template.prompt));
            assert!(!template.summary.trim().is_empty());
            assert!(!template.prompt.trim().is_empty());
            assert!(!template.keywords.trim().is_empty());
        }
        for category in AiDiscoverCategory::ALL {
            assert!(!filtered_discover_templates(category, "").is_empty());
        }
    }

    #[test]
    fn discover_filter_and_search_use_category_and_all_tokens() {
        let build = filtered_discover_templates(AiDiscoverCategory::Build, "");
        assert_eq!(build.len(), 2);
        assert!(
            build
                .iter()
                .all(|template| template.category == AiDiscoverCategory::Build)
        );

        let tests = filtered_discover_templates(AiDiscoverCategory::Review, "测试");
        assert_eq!(tests.len(), 1);
        assert_eq!(tests[0].id, AiDiscoverTemplateId::AddTests);

        let release = filtered_discover_templates(AiDiscoverCategory::All, "发布 说明");
        assert_eq!(release.len(), 1);
        assert_eq!(release[0].id, AiDiscoverTemplateId::ReleaseNotes);

        let mixed = filtered_discover_templates(AiDiscoverCategory::All, "测试 发布");
        assert!(mixed.is_empty());
    }

    #[test]
    fn search_matches_summaries_and_keywords_case_insensitively() {
        let audit = filtered_discover_templates(AiDiscoverCategory::All, "AUDIT 配置");
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].id, AiDiscoverTemplateId::DependencyAudit);
        let tests = filtered_discover_templates(AiDiscoverCategory::All, "测试");
        assert_eq!(tests.len(), 1);
        assert_eq!(tests[0].id, AiDiscoverTemplateId::AddTests);
    }

    #[test]
    fn favorite_filter_combines_with_category_and_search() {
        let favorites = [
            AiDiscoverTemplateId::ReviewChanges,
            AiDiscoverTemplateId::AddTests,
        ];
        let all_favorites =
            filtered_discover_templates_for(AiDiscoverCategory::All, "", true, &favorites);
        assert_eq!(all_favorites.len(), 2);
        assert!(
            all_favorites
                .iter()
                .all(|template| favorites.contains(&template.id))
        );

        let review_favorites =
            filtered_discover_templates_for(AiDiscoverCategory::Review, "未提交", true, &favorites);
        assert_eq!(review_favorites.len(), 1);
        assert_eq!(review_favorites[0].id, AiDiscoverTemplateId::ReviewChanges);
        assert!(
            filtered_discover_templates_for(AiDiscoverCategory::Review, "性能", true, &favorites,)
                .is_empty()
        );
    }

    #[test]
    fn favorite_templates_pin_to_front_and_respect_filters() {
        let favorites = [
            AiDiscoverTemplateId::ReleaseNotes,
            AiDiscoverTemplateId::AddTests,
            AiDiscoverTemplateId::ReleaseNotes,
        ];
        let all = filtered_discover_templates_for(AiDiscoverCategory::All, "", false, &favorites);
        assert_eq!(all.len(), AI_DISCOVER_TEMPLATES.len());
        assert_eq!(all[0].id, AiDiscoverTemplateId::ReleaseNotes);
        assert_eq!(all[1].id, AiDiscoverTemplateId::AddTests);
        let mut ids = all
            .iter()
            .map(|template| template.id.key())
            .collect::<Vec<_>>();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), AI_DISCOVER_TEMPLATES.len());

        let review = filtered_discover_templates_for(
            AiDiscoverCategory::Review,
            "",
            false,
            &[
                AiDiscoverTemplateId::ReleaseNotes,
                AiDiscoverTemplateId::AddTests,
            ],
        );
        assert_eq!(review[0].id, AiDiscoverTemplateId::AddTests);
        assert!(
            review
                .iter()
                .all(|template| template.category == AiDiscoverCategory::Review)
        );

        let favorites_only = filtered_discover_templates_for(
            AiDiscoverCategory::All,
            "",
            true,
            &[
                AiDiscoverTemplateId::ReleaseNotes,
                AiDiscoverTemplateId::AddTests,
            ],
        );
        assert_eq!(
            favorites_only
                .iter()
                .map(|template| template.id)
                .collect::<Vec<_>>(),
            vec![
                AiDiscoverTemplateId::ReleaseNotes,
                AiDiscoverTemplateId::AddTests
            ]
        );
    }

    #[test]
    fn every_serialized_template_key_round_trips() {
        for template in AI_DISCOVER_TEMPLATES {
            assert_eq!(
                AiDiscoverTemplateId::from_key(template.id.key()),
                Some(template.id)
            );
        }
        assert_eq!(AiDiscoverTemplateId::from_key("unknown"), None);
    }
}
