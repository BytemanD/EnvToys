//! Agent Skill 面板渲染：页头统计卡 + 工具栏 + 已安装单表。
//!
//! 在线搜索不占面板表格：点「在线安装」在弹窗里完成搜索与安装。

use gpui_kit::component::{
    ActiveTheme as _, Disableable, button::{Button, ButtonVariants as _}, h_flex,
    table::DataTable, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, div, px};

use crate::components::StatisticCard;
use crate::components::design::{
    EmptyState, RADIUS_SM, SPACE_2, SPACE_3, panel_toolbar,
};
use crate::components::statistic::StatisticTone;
use crate::components::typography::muted;
use crate::components::{Panel, icons};
use crate::plugins::agent_skill::service::AgentSkillService;

use super::*;

impl AgentSkillPanel {
    pub(super) fn render_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let source_count = self
            .installed
            .iter()
            .filter_map(|skill| skill.source.as_ref())
            .filter(|source| !source.is_empty())
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        let (status, tone) = self.status_text();

        Panel::new(
            "agent-skill-panel",
            "Agent Skill",
            "全局 .agents/skills · 在线搜索与安装走弹窗 · 不执行仓库脚本",
        )
        .icon(icons::icon_agent_skill().size(px(40.)))
        .stat(
            StatisticCard::new("已安装", self.installed.len().to_string())
                .unit("个")
                .compact()
                .primary(),
        )
        .stat(
            StatisticCard::new("来源仓库", source_count.to_string())
                .unit("个")
                .compact(),
        )
        .stat(
            StatisticCard::new("异常", if self.has_error() { "1" } else { "0" })
                .unit("项")
                .compact()
                .tone(if self.has_error() {
                    StatisticTone::Error
                } else {
                    StatisticTone::Default
                }),
        )
        .toolbar(self.render_tool(cx))
        .content(self.render_list_card(cx))
        .status(
            status.to_string(),
            tone,
            self.pending.is_some(),
        )
        .into_any_element()
    }

    fn render_tool(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.pending.is_some();
        let trailing = h_flex()
            .items_center()
            .gap(px(SPACE_2))
            .child(
                Button::new("skill-open-root")
                    .outline()
                    .icon(icons::icon_folder())
                    .label("打开目录")
                    .on_click(cx.listener(|this, _, _, cx| this.open_root(cx))),
            )
            .child(
                Button::new("skill-refresh")
                    .ghost()
                    .icon(icons::icon_refresh())
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_manual(cx))),
            );

        panel_toolbar("agent-skill-toolbar", cx)
            .content(
                Button::new("skill-open-search")
                    .primary()
                    .icon(icons::icon_search())
                    .label("在线安装")
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_search_dialog(window, cx)
                    })),
            )
            .content(
                muted("面板只展示本机已安装的 Skill；搜索与安装结果在弹窗内操作。")
                    .truncate(),
            )
            .content(div().flex_1())
            .content(trailing)
            .into_any_element()
    }

    fn render_list_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let error_banner = self.error.as_ref().map(|err| {
            div()
                .px(px(SPACE_3))
                .py(px(SPACE_2))
                .rounded(px(RADIUS_SM))
                .bg(cx.theme().warning.opacity(0.10))
                .border_1()
                .border_color(cx.theme().warning.opacity(0.25))
                .child(muted(err.clone()).color(cx.theme().warning))
                .into_any_element()
        });

        let content: AnyElement = if self.installed.is_empty() {
            self.render_empty()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .child(DataTable::new(&self.table_state).stripe(true).bordered(true))
                .into_any_element()
        };

        v_flex()
            .flex_1()
            .min_h_0()
            .gap(px(SPACE_2))
            .when_some(error_banner, |this, banner| this.child(banner))
            .child(content)
            .into_any_element()
    }

    fn render_empty(&self) -> AnyElement {
        match AgentSkillService::skills_root() {
            Ok(root) => EmptyState::new("尚未发现已安装 Skill")
                .description(format!(
                    "点上方「在线安装」搜索安装，或把 SKILL.md 放入 {}。",
                    root.display()
                ))
                .compact()
                .into_any_element(),
            Err(err) => EmptyState::new("无法确定全局 Skill 目录")
                .description(err)
                .compact()
                .into_any_element(),
        }
    }
}
