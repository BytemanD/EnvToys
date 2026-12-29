use gpui::{FontWeight, Hsla, div};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ElementId, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window,
    px,
};
// use gpui_kit::overlay::Frost;

use crate::components::design::{RADIUS_MD, SPACE_1, SPACE_2, SPACE_3, card_border};
use crate::components::typography::{caption, muted};

/// 统计卡片语义色调：控制数值与卡片表面的强调色。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatisticTone {
    /// 默认中性样式。
    #[default]
    Default,
    /// 主色强调。
    Primary,
    /// 警告强调。
    Warning,
    /// 错误/危险强调。
    Error,
}

impl StatisticTone {
    fn color(self, cx: &App) -> Option<Hsla> {
        match self {
            Self::Default => None,
            Self::Primary => Some(cx.theme().primary),
            Self::Warning => Some(cx.theme().warning),
            Self::Error => Some(cx.theme().danger),
        }
    }
}

/// 轻量统计卡片（类似 TDesign Statistic）：标签 + 数值，可选图标/说明。
#[derive(IntoElement)]
pub struct StatisticCard {
    label: SharedString,
    value: SharedString,
    description: Option<SharedString>,
    icon: Option<AnyElement>,
    unit: Option<SharedString>,
    compact: bool,
    tone: StatisticTone,
}

impl StatisticCard {
    pub fn new(label: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            description: None,
            icon: None,
            unit: None,
            compact: false,
            tone: StatisticTone::Default,
        }
    }

    /// 页头用的紧凑形态：更小的数值与内边距，方便多个卡片并排。
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// 语义色调：主色 / 警告 / 错误。
    pub fn tone(mut self, tone: StatisticTone) -> Self {
        self.tone = tone;
        self
    }

    /// 主色强调。
    pub fn primary(self) -> Self {
        self.tone(StatisticTone::Primary)
    }

    /// 警告强调。
    pub fn warning(self) -> Self {
        self.tone(StatisticTone::Warning)
    }

    /// 错误/危险强调。
    pub fn error(self) -> Self {
        self.tone(StatisticTone::Error)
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
        let color = self.tone.color(cx);
        let value = if self.compact {
            div().text_lg().font_weight(FontWeight::BOLD)
        } else {
            div().text_3xl().font_weight(FontWeight::BOLD)
        };
        let value = match color {
            Some(color) => value.text_color(color),
            None => value,
        }
        .child(self.value.clone());

        h_flex()
            .gap_2()
            .items_end()
            .child(value)
            .when_some(self.unit.clone(), |this, u| {
                let unit = div()
                    .text_xs()
                    .when(!self.compact, |this| this.my(px(8.)))
                    .child(u);
                this.child(match color {
                    Some(color) => unit.text_color(color.opacity(0.8)),
                    None => unit.text_color(cx.theme().muted_foreground),
                })
            })
            .into_any_element()
    }
}

impl RenderOnce for StatisticCard {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        // 多张统计卡共享同一处 `caption(...)` 调用点，若根节点没有 id，
        // 内部 Label 的默认 CodeLocation id 会在同一帧重复，debug 构建会因
        // 无障碍树重复节点直接 panic。这里用标签文本给根节点一个稳定 id。
        let card_id = ElementId::Name(SharedString::from(format!("stat-card:{}", self.label)));
        // 必须在移动 icon / label / description 之前调用，此时 self 仍完整。
        let color = self.tone.color(cx);
        let border = color
            .map(|c| c.opacity(if cx.theme().is_dark() { 0.35 } else { 0.28 }))
            .unwrap_or_else(|| card_border(cx));
        let bg = color
            .map(|c| c.opacity(if cx.theme().is_dark() { 0.10 } else { 0.06 }))
            .unwrap_or_else(|| cx.theme().group_box);
        let body = self.render_body(cx);
        let label = caption(self.label);
        let label = match color {
            Some(color) => label.color(color.opacity(0.9)),
            None => label,
        };

        h_flex()
            .id(card_id)
            .items_center()
            .when(self.compact, |this| {
                this.min_w(px(64.)).px(px(SPACE_2)).py(px(SPACE_1))
            })
            .when(!self.compact, |this| {
                this.min_w_20().px(px(SPACE_3)).py(px(SPACE_1))
            })
            .gap(px(SPACE_2))
            .rounded(px(RADIUS_MD))
            .border_1()
            .border_color(border)
            .bg(bg)
            .when_some(self.icon, |this, icon| this.child(icon))
            .child(
                v_flex()
                    .child(label)
                    .child(body)
                    .when_some(self.description, |this, desc| this.child(muted(desc))),
            )
    }
}
