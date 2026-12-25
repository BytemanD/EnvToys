use gpui::{FontWeight, div};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, px,
};

use crate::components::design::{RADIUS_MD, SPACE_1, SPACE_2, SPACE_3, card_border};
use crate::components::typography::{caption, muted};

/// 轻量统计卡片（类似 TDesign Statistic）：标签 + 数值，可选图标/说明。
#[derive(IntoElement)]
pub struct StatisticCard {
    label: SharedString,
    value: SharedString,
    description: Option<SharedString>,
    icon: Option<AnyElement>,
    unit: Option<SharedString>,
}

impl StatisticCard {
    pub fn new(label: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            description: None,
            icon: None,
            unit: None,
        }
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn icon(mut self, icon: impl IntoElement) -> Self {
        self.icon = Some(icon.into_any_element());
        self
    }
    pub fn unit(mut self, unit: impl Into<SharedString>) -> Self {
        self.unit = Some(unit.into());
        self
    }

    /// 数值与单位区域，直接读取自身字段。
    /// 返回 `AnyElement`（不捕获 `&self` 生命周期），这样 `render` 里调用后仍可移动其他字段。
    pub fn render_body(&self, cx: &mut App) -> AnyElement {
        h_flex()
            .gap_2()
            .items_end()
            .child(div().text_3xl().font_weight(FontWeight::BOLD).child(self.value.clone()))
            .when_some(self.unit.clone(), |this, u| {
                this.child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .text_sm()
                        .my(px(8.))
                        .child(u),
                )
            })
            .into_any_element()
    }
}

impl RenderOnce for StatisticCard {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        // 必须在移动 icon / label / description 之前调用，此时 self 仍完整。
        let border = card_border(cx);
        let body = self.render_body(cx);

        h_flex()
            .items_center()
            .min_w_20()
            .gap(px(SPACE_2))
            .px(px(SPACE_3))
            .py(px(SPACE_1))
            .rounded(px(RADIUS_MD))
            .border_1()
            .border_color(border)
            .bg(cx.theme().group_box)
            .when_some(self.icon, |this, icon| this.child(icon))
            .child(
                v_flex()
                    .child(caption(self.label))
                    .child(body)
                    .when_some(self.description, |this, desc| this.child(muted(desc))),
            )
    }
}
