//! 通用分区卡片：统一的标题行 + 右侧操作槽 + 内容区容器。
//!
//! 各模块用它包成独立分区；圆角、底色、细边框、轻投影与内边距都集中在这一处，
//! 避免每个视图各自写一套相近的容器样式，后续改造其他模块时风格保持一致。

use gpui_kit::{
    AnyElement, App, ElementId, IntoElement, ParentElement, RenderOnce, Styled, StyleRefinement,
    Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;

use crate::components::design::{self, RADIUS_LG, SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BASE};

/// 一张分区卡片。
///
/// - 标题行：左侧标题，右侧可选操作槽（[`SectionCard::trailing`]）；
/// - 内容区：`children` 纵向排列，间距与内边距由组件统一控制。
#[derive(IntoElement)]
pub struct SectionCard {
    id: Option<ElementId>,
    title: Option<AnyElement>,
    trailing: Option<AnyElement>,
    children: Vec<AnyElement>,
    style: StyleRefinement,
    body_style: StyleRefinement,
}

impl SectionCard {
    /// 新建卡片，`id` 用于稳定标识（多个同型卡片或列表场景下避免重复）。
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: Some(id.into()),
            title: None,
            trailing: None,
            children: Vec::new(),
            style: StyleRefinement::default(),
            body_style: StyleRefinement::default(),
        }
    }

    /// 设置卡片标题。标题文字由组件统一排版，调用方也可传入整行元素。
    pub fn title(mut self, title: impl IntoElement) -> Self {
        self.title = Some(title.into_any_element());
        self
    }

    /// 设置标题行右侧的操作槽（按钮、芯片组等）。
    pub fn trailing(mut self, trailing: impl IntoElement) -> Self {
        self.trailing = Some(trailing.into_any_element());
        self
    }

    /// 覆盖内容区样式（高度、弹性、间距等），用于让列表区撑满或固定高度。
    pub fn body_style(mut self, style: StyleRefinement) -> Self {
        self.body_style = style;
        self
    }
}

impl ParentElement for SectionCard {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl Styled for SectionCard {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for SectionCard {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let header = match (&self.title, &self.trailing) {
            (None, None) => None,
            _ => Some(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_2))
                    .px(px(SPACE_4))
                    .pt(px(SPACE_3))
                    .pb(px(SPACE_1))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .when_some(self.title, |this, title| {
                                this.child(
                                    div()
                                        .text_size(px(TEXT_BASE))
                                        .font_medium()
                                        .text_color(cx.theme().foreground)
                                        .child(title),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .when_some(self.trailing, |this, trailing| this.child(trailing)),
                    ),
            ),
        };

        v_flex()
            .id(self.id.unwrap_or("section-card".into()))
            .w_full()
            .gap(px(SPACE_1))
            .bg(cx.theme().group_box)
            .border_1()
            .border_color(design::card_border(cx))
            .rounded(px(RADIUS_LG))
            .shadow(design::card_shadow(cx))
            .overflow_hidden()
            .refine_style(&self.style)
            .when_some(header, |this, header| this.child(header))
            .child(
                // 内容区按卡片剩余高度伸缩：固定高度卡片里的滚动列表才能拿到有界高度，
                // 否则 flex_1 列表会按内容撑高并溢出卡片覆盖下方区域。
                v_flex()
                    .gap(px(SPACE_3))
                    .px(px(SPACE_4))
                    .pb(px(SPACE_4))
                    .pt(px(SPACE_1))
                    .flex_grow(1.)
                    .flex_shrink(1.)
                    .min_h_0()
                    .refine_style(&self.body_style)
                    .children(self.children),
            )
    }
}
