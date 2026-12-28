//! 统一面板外壳：固定页头（图标 / 标题 / 副标题 / 统计卡）+ 可选操作栏 + 内容区 + 贴底状态栏。
//!
//! 页头与内容区共享内边距，状态栏不带内边距、贴底通栏；状态文案由各模块通过
//! [`Panel::status`] 传入，模块不再各自拼装外层布局与状态栏。

use gpui_kit::component::separator::Separator;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ElementId, IntoElement, RenderOnce, SharedString, Styled, Window, div, px,
};

use crate::components::StatisticCard;
use crate::components::design::{SPACE_2, SPACE_3, SPACE_4, StatusTone, panel_status_bar};
use crate::components::typography::{subtitle, title};

/// 三段式面板：固定页头与内容区内缩，底部状态栏通栏贴底。
#[derive(IntoElement)]
pub struct Panel {
    id: ElementId,
    title: SharedString,
    subtitle: SharedString,
    icon: Option<AnyElement>,
    stats: Vec<StatisticCard>,
    toolbar: Option<AnyElement>,
    content: AnyElement,
    status: SharedString,
    tone: StatusTone,
    busy: bool,
}

impl Panel {
    /// 创建面板，标题与副标题由页头固定排版。
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            subtitle: subtitle.into(),
            icon: None,
            stats: Vec::new(),
            toolbar: None,
            content: div().into_any_element(),
            status: SharedString::default(),
            tone: StatusTone::Info,
            busy: false,
        }
    }

    /// 页头左侧可选图标，支持 40px 大图标。
    pub fn icon(mut self, icon: impl IntoElement) -> Self {
        self.icon = Some(icon.into_any_element());
        self
    }

    /// 追加一个紧凑统计卡（建议使用 `StatisticCard::compact()`）。
    pub fn stat(mut self, stat: StatisticCard) -> Self {
        self.stats.push(stat);
        self
    }

    /// 批量追加统计卡。
    pub fn stats(mut self, stats: impl IntoIterator<Item = StatisticCard>) -> Self {
        self.stats.extend(stats);
        self
    }

    /// 页头下方可选操作栏。
    pub fn toolbar(mut self, toolbar: impl IntoElement) -> Self {
        self.toolbar = Some(toolbar.into_any_element());
        self
    }

    /// 面板主体内容，自动占满剩余高度。
    pub fn content(mut self, content: impl IntoElement) -> Self {
        self.content = content.into_any_element();
        self
    }

    /// 底部状态栏文案、色调与忙碌状态。
    pub fn status(mut self, status: impl Into<SharedString>, tone: StatusTone, busy: bool) -> Self {
        self.status = status.into();
        self.tone = tone;
        self.busy = busy;
        self
    }
}

impl RenderOnce for Panel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let header = h_flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_3))
            .min_w_0()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(SPACE_3))
                    .min_w_0()
                    .when_some(self.icon, |this, icon| this.flex_shrink_0().child(icon))
                    .child(
                        v_flex()
                            .gap_1()
                            .min_w_0()
                            .child(title(self.title))
                            .child(subtitle(self.subtitle)),
                    ),
            )
            .when(!self.stats.is_empty(), |this| {
                this.child(
                    h_flex()
                        .items_center()
                        .gap(px(SPACE_2))
                        .flex_shrink_0()
                        .children(self.stats),
                )
            });

        v_flex()
            .id(self.id)
            .size_full()
            .overflow_hidden()
            .gap(px(SPACE_2))
            .child(div().p(px(SPACE_3)).child(header))
            // .child(Separator::horizontal())
            .when_some(self.toolbar, |this, toolbar| {
                this.child(div().p(px(SPACE_2)).child(toolbar))
            })
            .child(v_flex().flex_1().min_h_0().p(px(SPACE_2)).child(self.content))
            .child(panel_status_bar(
                self.status,
                self.tone,
                self.busy,
                div(),
                cx,
            ))
    }
}
