use super::AiInspectorTab;

impl AiInspectorTab {
    pub(super) const ALL: [Self; 8] = [
        Self::Editor,
        Self::Files,
        Self::Context,
        Self::Plan,
        Self::Changes,
        Self::Tasks,
        Self::Terminal,
        Self::Browser,
    ];

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Editor => "ai-tab-editor",
            Self::Files => "ai-tab-files",
            Self::Context => "ai-tab-context",
            Self::Plan => "ai-tab-plan",
            Self::Changes => "ai-tab-changes",
            Self::Tasks => "ai-tab-tasks",
            Self::Terminal => "ai-tab-terminal",
            Self::Browser => "ai-tab-browser",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Editor => "编辑",
            Self::Files => "文件",
            Self::Context => "上下文",
            Self::Plan => "计划",
            Self::Changes => "变更",
            Self::Tasks => "任务",
            Self::Terminal => "终端",
            Self::Browser => "浏览器",
        }
    }

    pub(super) fn shortcut(self) -> &'static str {
        match self {
            Self::Editor => "⌥⌘1",
            Self::Files => "⌥⌘2",
            Self::Context => "⌥⌘3",
            Self::Plan => "⌥⌘4",
            Self::Changes => "⌥⌘5",
            Self::Tasks => "⌥⌘6",
            Self::Terminal => "⌥⌘7",
            Self::Browser => "⌥⌘8",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct AiInspectorTabs {
    open: Vec<AiInspectorTab>,
    active: Option<AiInspectorTab>,
}

impl AiInspectorTabs {
    pub(super) fn tabs(&self) -> &[AiInspectorTab] {
        &self.open
    }

    pub(super) fn active(&self) -> Option<AiInspectorTab> {
        self.active
    }

    pub(super) fn is_empty(&self) -> bool {
        self.open.is_empty()
    }

    pub(super) fn contains(&self, tab: AiInspectorTab) -> bool {
        self.open.contains(&tab)
    }

    pub(super) fn open(&mut self, tab: AiInspectorTab) {
        if !self.open.contains(&tab) {
            self.open.push(tab);
        }
        self.active = Some(tab);
    }

    pub(super) fn select(&mut self, tab: AiInspectorTab) -> bool {
        if !self.open.contains(&tab) {
            return false;
        }
        self.active = Some(tab);
        true
    }

    pub(super) fn close(&mut self, tab: AiInspectorTab) -> Option<AiInspectorTab> {
        let index = self.open.iter().position(|open| *open == tab)?;
        self.open.remove(index);
        if self.active == Some(tab) {
            self.active = self
                .open
                .get(index)
                .copied()
                .or_else(|| self.open.last().copied());
        }
        self.active
    }

    pub(super) fn clear(&mut self) {
        self.open.clear();
        self.active = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_are_created_on_demand_and_deduplicated() {
        let mut tabs = AiInspectorTabs::default();
        assert!(tabs.is_empty());
        assert_eq!(tabs.active(), None);

        tabs.open(AiInspectorTab::Files);
        assert_eq!(tabs.tabs(), &[AiInspectorTab::Files]);
        assert_eq!(tabs.active(), Some(AiInspectorTab::Files));

        tabs.open(AiInspectorTab::Terminal);
        tabs.open(AiInspectorTab::Files);
        assert_eq!(
            tabs.tabs(),
            &[AiInspectorTab::Files, AiInspectorTab::Terminal]
        );
        assert_eq!(tabs.active(), Some(AiInspectorTab::Files));
    }

    #[test]
    fn closing_tabs_keeps_a_stable_neighbor_and_can_empty_the_strip() {
        let mut tabs = AiInspectorTabs::default();
        tabs.open(AiInspectorTab::Editor);
        tabs.open(AiInspectorTab::Context);
        tabs.open(AiInspectorTab::Browser);

        assert!(tabs.select(AiInspectorTab::Context));
        assert_eq!(
            tabs.close(AiInspectorTab::Context),
            Some(AiInspectorTab::Browser)
        );
        assert_eq!(
            tabs.tabs(),
            &[AiInspectorTab::Editor, AiInspectorTab::Browser]
        );

        assert_eq!(
            tabs.close(AiInspectorTab::Editor),
            Some(AiInspectorTab::Browser)
        );
        assert_eq!(tabs.close(AiInspectorTab::Browser), None);
        assert!(tabs.is_empty());
        assert!(!tabs.select(AiInspectorTab::Browser));
    }

    #[test]
    fn closing_an_inactive_tab_preserves_the_active_tab() {
        let mut tabs = AiInspectorTabs::default();
        tabs.open(AiInspectorTab::Files);
        tabs.open(AiInspectorTab::Plan);

        assert_eq!(
            tabs.close(AiInspectorTab::Files),
            Some(AiInspectorTab::Plan)
        );
        assert_eq!(tabs.tabs(), &[AiInspectorTab::Plan]);
    }
}
