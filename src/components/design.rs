//! 设计 token 与通用展示组件：统一间距、圆角、字号、阴影与状态展示口径。
//!
//! 各模块视图从这里取 token 与基础组件，避免散落的魔法数值导致节奏不一致。

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::empty::{
    Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle,
};
use gpui_kit::component::toolbar::Toolbar;
use gpui_kit::component::{
    ActiveTheme as _, Sizable, StyledExt as _, h_flex, skeleton::Skeleton, spinner::Spinner, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, BoxShadow, Div, ElementId, FontFeatures, Hsla,
    IntoElement, ParentElement, RenderOnce, SharedString, Stateful, StyleRefinement, Styled, Window,
    div, hsla, px, relative,
};

use crate::components::typography::{body, caption, muted};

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
            .child(caption(self.label).font_medium().color(self.color))
    }
}

/// 空态：图标 + 标题 + 说明 + 可选操作槽，居中展示。
///
/// 结构基于原生 `Empty`，默认撑满所在区域；需要在有兄弟元素的布局里收缩时，
/// 调用点直接链 `.flex_none()`（本类型实现了 `Styled`）。
#[derive(IntoElement)]
pub struct EmptyState {
    icon: Option<AnyElement>,
    title: SharedString,
    description: Option<SharedString>,
    action: Option<AnyElement>,
    compact: bool,
    style: StyleRefinement,
}

impl EmptyState {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            icon: None,
            title: title.into(),
            description: None,
            action: None,
            compact: false,
            style: StyleRefinement::default(),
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

impl Styled for EmptyState {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        // 结构交给原生 Empty（header 的 media/title/description 槽 + content 动作槽），
        // 字号与紧凑间距仍按本项目 token 覆写，调用点不受影响。
        // 原生默认只设了虚线样式和颜色、没设边框宽度，所以不加 `.border_1()` 就无边框。
        // 背景用 group_box、并保留原生根节点的 flex_1 撑满所在区域。
        let mut header = EmptyHeader::new();
        if let Some(icon) = self.icon {
            header = header.media(
                EmptyMedia::new().child(div().text_color(cx.theme().muted_foreground).child(icon)),
            );
        }
        header = header.title(EmptyTitle::new().child(body(self.title).font_medium()));
        if let Some(description) = self.description {
            header = header.description(EmptyDescription::new().child(muted(description)));
        }

        Empty::new()
            .bg(cx.theme().group_box)
            .p(px(if self.compact { SPACE_3 } else { SPACE_6 }))
            .gap(px(SPACE_2))
            .header(header)
            .when_some(self.action, |this, action| {
                this.content(EmptyContent::new().child(action))
            })
            // 调用点链上的样式最后覆盖，例如在带兄弟元素的布局里 `.flex_none()` 取消撑满。
            .refine_style(&self.style)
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

/// 选中行索引的共享单元：面板在 `TableEvent` 回调里写入，表格委托渲染行时读取。
///
/// 委托渲染行时只拿到 `Context<TableState<_>>`，无法回读表格自身的 `selected_row()`，
/// 因此用一块共享单元把选中行号透传给行渲染。
pub type SharedRowSelection = Rc<Cell<Option<usize>>>;

/// 新建共享选中单元，初始无选中行。
pub fn row_selection() -> SharedRowSelection {
    Rc::new(Cell::new(None))
}

/// 表格行外壳：选中时在行首画 2px 强调条，绝对定位不参与布局，避免选中瞬间内容位移。
pub fn table_row(id: impl Into<ElementId>, selected: bool, cx: &App) -> Stateful<Div> {
    div().id(id).relative().when(selected, |this| {
        this.child(
            div()
                .absolute()
                .left(px(0.))
                .top(px(0.))
                .bottom(px(0.))
                .w(px(2.))
                .bg(cx.theme().accent),
        )
    })
}

/// 数字等宽：给端口、版本、大小等数字列启用 `tnum`，刷新时数字不左右跳动。
pub fn tabular_nums() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".to_string(), 1)]))
}

/// 顶部细进度条（不确定态）：刷新时保留旧数据，用顶部 2px 扫光表示仍在加载。
#[derive(IntoElement)]
pub struct TopProgress;

impl RenderOnce for TopProgress {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let accent = cx.theme().accent;
        div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .right(px(0.))
            .h(px(2.))
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .top(px(0.))
                    .h(px(2.))
                    .w(relative(0.3))
                    .bg(accent)
                    .with_animation(
                        "top-progress",
                        Animation::new(Duration::from_millis(1100)).repeat(),
                        |bar, t| bar.left(relative(-0.3 + t * 1.3)),
                    ),
            )
    }
}

/// 各模块共用的状态栏语气。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusTone {
    #[default]
    Info,
    Working,
    Success,
    Warning,
    Error,
}

impl StatusTone {
    pub fn color(self, cx: &App) -> Hsla {
        match self {
            Self::Error => cx.theme().danger,
            Self::Success => cx.theme().success,
            Self::Working => cx.theme().accent,
            Self::Warning => cx.theme().warning,
            Self::Info => cx.theme().muted_foreground,
        }
    }
}

/// 面板操作栏：48px 高的无边框长卡片，用表面底色、轻投影与 1px 上亮下暗的
/// inset 边缘光模拟玻璃质感，避免内部按钮的描边与外层边框叠成两层线。
pub fn panel_toolbar(id: impl Into<SharedString>, cx: &mut App) -> Toolbar {
    let (bg, shadows) = if cx.theme().is_dark() {
        let mut shadows = vec![
            // 顶部 rim light：暗底上 1px 高光是“玻璃感”的主要来源。
            BoxShadow::new(px(0.), px(1.), hsla(0., 0., 1., 0.14)).inset(),
            // 底部收边：让下沿有倒角阴影，不糊成一块。
            BoxShadow::new(px(0.), px(-1.), hsla(0., 0., 0., 0.30)).inset(),
        ];
        shadows.extend(card_shadow(cx));
        (cx.theme().group_box, shadows)
    } else {
        // 浅色下页面背景是白、group_box 偏灰；工具栏用白底“抬起”，
        // 靠下沿暗边和稍实的柔阴影建立层次（白底上的顶高光对比太弱，不做主角）。
        let shadows = vec![
            BoxShadow::new(px(0.), px(-1.), hsla(0., 0., 0., 0.10)).inset(),
            BoxShadow::new(px(0.), px(1.), hsla(0., 0., 0., 0.06))
                .blur_radius(px(2.))
                .spread_radius(px(0.)),
            BoxShadow::new(px(0.), px(8.), hsla(0., 0., 0., 0.10))
                .blur_radius(px(18.))
                .spread_radius(px(-6.)),
        ];
        (cx.theme().background, shadows)
    };

    Toolbar::new(id.into())
        .large()
        .rounded(px(RADIUS_MD))
        .bg(bg)
        .shadow(shadows)
}