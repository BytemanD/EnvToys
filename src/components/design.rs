//! 设计 token 与通用展示组件：统一间距、圆角、字号、阴影与状态展示口径。
//!
//! 各模块视图从这里取 token 与基础组件，避免散落的魔法数值导致节奏不一致。

use std::time::Duration;

use gpui_kit::component::{
    ActiveTheme as _, Sizable, StyledExt as _, h_flex, skeleton::Skeleton, spinner::Spinner, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, BoxShadow, Hsla, IntoElement, ParentElement, RenderOnce, SharedString,
    Styled, Window, div, hsla, px,
};

// ---- 间距（4px 基准） ----
pub const SPACE_1: f32 = 4.;
pub const SPACE_2: f32 = 8.;
pub const SPACE_3: f32 = 12.;
pub const SPACE_4: f32 = 16.;
pub const SPACE_5: f32 = 20.;
pub const SPACE_6: f32 = 24.;

// ---- 字号 ----
pub const TEXT_XS: f32 = 11.;
pub const TEXT_SM: f32 = 12.;
pub const TEXT_BASE: f32 = 13.;
pub const TEXT_MD: f32 = 15.;
pub const TEXT_LG: f32 = 18.;

// ---- 圆角 ----
pub const RADIUS_SM: f32 = 6.;
pub const RADIUS_MD: f32 = 10.;
pub const RADIUS_LG: f32 = 14.;

// ---- 动效时长 ----
pub const DUR_FAST: Duration = Duration::from_millis(120);
pub const DUR_BASE: Duration = Duration::from_millis(180);
pub const DUR_SLOW: Duration = Duration::from_millis(280);

/// 卡片描边：深色下用前景低透明叠出顶部高光感，浅色保持冷灰细边。
pub fn card_border(cx: &App) -> Hsla {
    if cx.theme().is_dark() {
        cx.theme().foreground.alpha(0.09)
    } else {
        cx.theme().border
    }
}

/// 卡片阴影：深色用多层柔影托起层次，浅色用轻投影避免发灰。
pub fn card_shadow(cx: &App) -> Vec<BoxShadow> {
    if cx.theme().is_dark() {
        vec![
            BoxShadow::new(px(0.), px(1.), hsla(0., 0., 0., 0.32))
                .blur_radius(px(2.))
                .spread_radius(px(0.)),
            BoxShadow::new(px(0.), px(8.), hsla(0., 0., 0., 0.26))
                .blur_radius(px(20.))
                .spread_radius(px(-8.)),
        ]
    } else {
        vec![
            BoxShadow::new(px(0.), px(1.), hsla(0., 0., 0., 0.05))
                .blur_radius(px(2.))
                .spread_radius(px(0.)),
            BoxShadow::new(px(0.), px(6.), hsla(0., 0., 0., 0.07))
                .blur_radius(px(16.))
                .spread_radius(px(-6.)),
        ]
    }
}

/// 状态徽标：圆点（或加载圈）+ 文案 + 语义底色，替代各模块自拼的 Tag / 裸图标。
#[derive(IntoElement)]
pub struct StatusBadge {
    label: SharedString,
    color: Hsla,
    spinner: bool,
}

impl StatusBadge {
    pub fn new(label: impl Into<SharedString>, color: Hsla) -> Self {
        Self {
            label: label.into(),
            color,
            spinner: false,
        }
    }

    /// 启停过渡态：用旋转加载圈替代静态圆点。
    pub fn spinner(mut self, spinner: bool) -> Self {
        self.spinner = spinner;
        self
    }
}

impl RenderOnce for StatusBadge {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        h_flex()
            .items_center()
            .gap(px(6.))
            .px(px(SPACE_2))
            .py(px(2.))
            .rounded_full()
            .bg(self.color.opacity(0.12))
            .border_1()
            .border_color(self.color.opacity(0.22))
            .when(self.spinner, |this| {
                this.child(Spinner::new().xsmall().color(self.color))
            })
            .when(!self.spinner, |this| {
                this.child(div().w(px(6.)).h(px(6.)).rounded_full().bg(self.color))
            })
            .child(
                div()
                    .text_size(px(TEXT_XS))
                    .font_medium()
                    .text_color(self.color)
                    .child(self.label),
            )
    }
}

/// 空态：图标 + 标题 + 说明 + 可选操作槽，居中展示。
#[derive(IntoElement)]
pub struct EmptyState {
    icon: Option<AnyElement>,
    title: SharedString,
    description: Option<SharedString>,
    action: Option<AnyElement>,
    compact: bool,
}

impl EmptyState {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            icon: None,
            title: title.into(),
            description: None,
            action: None,
            compact: false,
        }
    }

    pub fn icon(mut self, icon: impl IntoElement) -> Self {
        self.icon = Some(icon.into_any_element());
        self
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }

    /// 紧凑模式：用于卡片内的小区域空态。
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        v_flex()
            .w_full()
            .items_center()
            .justify_center()
            .gap(px(SPACE_2))
            .p(px(if self.compact { SPACE_3 } else { SPACE_6 }))
            .when_some(self.icon, |this, icon| {
                this.child(div().text_color(cx.theme().muted_foreground).child(icon))
            })
            .child(
                div()
                    .text_size(px(TEXT_BASE))
                    .font_medium()
                    .text_color(cx.theme().foreground)
                    .child(self.title),
            )
            .when_some(self.description, |this, desc| {
                this.child(
                    div()
                        .text_size(px(TEXT_SM))
                        .text_color(cx.theme().muted_foreground)
                        .child(desc),
                )
            })
            .when_some(self.action, |this, action| this.child(action))
    }
}

/// 列表骨架屏：加载时占位，避免整块内容闪烁。
#[derive(IntoElement)]
pub struct ListSkeleton {
    rows: usize,
}

impl ListSkeleton {
    pub fn new(rows: usize) -> Self {
        Self { rows }
    }
}

impl RenderOnce for ListSkeleton {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        v_flex().w_full().gap(px(SPACE_3)).children(
            (0..self.rows).map(|_| {
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(SPACE_3))
                    .h(px(24.))
                    .child(Skeleton::new().w(px(120.)).h(px(10.)))
                    .child(Skeleton::new().flex_1().h(px(10.)))
                    .child(Skeleton::new().w(px(56.)).h(px(10.)))
            }),
        )
    }
}
