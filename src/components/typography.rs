//! 统一排版组件：把各视图里零散的字号、字重、颜色口径收敛到一处。
//!
//! 每个角色对应一组固定的字号 / 字重 / 前景色；调用方只选语义角色，
//! 需要覆盖颜色、截断、等宽数字或宽度时，可继续链式调用 `Styled` 方法。

use gpui_kit::{
    AnyElement, App, FontWeight, Hsla, IntoElement, ParentElement, RenderOnce, SharedString,
    Styled, StyleRefinement, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _};

use crate::components::design::{TEXT_BASE, TEXT_LG, TEXT_MD, TEXT_SM, TEXT_XS, tabular_nums};

/// 排版角色：语义决定字号、字重与默认颜色。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextRole {
    /// 页面主标题（18px / Medium / foreground）。
    Title,
    /// 页面副标题（12px / Normal / muted）。
    Subtitle,
    /// 分区标题（13px / Medium / foreground）。
    Section,
    /// 字段与表单标签（12px / Medium / foreground）。
    #[default]
    Label,
    /// 正文与表格主单元格（13px / Normal / foreground）。
    Body,
    /// 次要说明文字（12px / Normal / muted）。
    Muted,
    /// 辅助提示、状态栏与附注（11px / Normal / muted）。
    Caption,
    /// 大标题层级 h1 .. h4（Bold / foreground）。
    H1,
    H2,
    H3,
    H4,
}

impl TextRole {
    fn resolve(self, cx: &App) -> (f32, FontWeight, Hsla) {
        let theme = cx.theme();
        match self {
            Self::Title => (TEXT_LG, FontWeight::MEDIUM, theme.foreground),
            Self::Subtitle => (TEXT_SM, FontWeight::NORMAL, theme.muted_foreground),
            Self::Section => (TEXT_BASE, FontWeight::MEDIUM, theme.foreground),
            Self::Label => (TEXT_SM, FontWeight::MEDIUM, theme.foreground),
            Self::Body => (TEXT_BASE, FontWeight::NORMAL, theme.foreground),
            Self::Muted => (TEXT_SM, FontWeight::NORMAL, theme.muted_foreground),
            Self::Caption => (TEXT_XS, FontWeight::NORMAL, theme.muted_foreground),
            Self::H1 => (28., FontWeight::BOLD, theme.foreground),
            Self::H2 => (22., FontWeight::BOLD, theme.foreground),
            Self::H3 => (TEXT_LG, FontWeight::BOLD, theme.foreground),
            Self::H4 => (TEXT_MD, FontWeight::BOLD, theme.foreground),
        }
    }
}

/// 一段带语义排版的文本，支持 `Styled` 链式覆盖。
#[derive(IntoElement)]
pub struct Typography {
    role: TextRole,
    text: Option<SharedString>,
    children: Vec<AnyElement>,
    style: StyleRefinement,
}

impl Typography {
    /// 创建只有样式、没有文本内容角色容器，供 `ParentElement::child` 追加自定义元素。
    pub fn role(role: TextRole) -> Self {
        Self {
            role,
            text: None,
            children: Vec::new(),
            style: StyleRefinement::default(),
        }
    }

    pub fn new(role: TextRole, text: impl Into<SharedString>) -> Self {
        Self {
            role,
            text: Some(text.into()),
            children: Vec::new(),
            style: StyleRefinement::default(),
        }
    }

    /// 覆盖默认颜色（用于状态色、强调色等语义提示）。
    pub fn color(mut self, color: Hsla) -> Self {
        self = self.text_color(color);
        self
    }

    /// 单行省略，适合长路径与 URL。
    pub fn truncate(self) -> Self {
        self.text_ellipsis()
    }

    /// 等宽数字，适合版本、端口、大小等会随刷新变化的数字。
    pub fn tabular(self) -> Self {
        self.font_features(tabular_nums())
    }
}

impl ParentElement for Typography {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl Styled for Typography {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Typography {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (size, weight, color) = self.role.resolve(cx);
        let mut element = div()
            .text_size(px(size))
            .font_weight(weight)
            .text_color(color)
            .refine_style(&self.style);
        if let Some(text) = self.text {
            element = element.child(text);
        }
        element.children(self.children)
    }
}

/// 按角色创建排版文本。
pub fn text(role: TextRole, content: impl Into<SharedString>) -> Typography {
    Typography::new(role, content)
}

/// 页面主标题。
pub fn title(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::Title, content)
}

/// 页面副标题 / 模块说明。
pub fn subtitle(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::Subtitle, content)
}

/// 分区卡片标题。
pub fn section_title(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::Section, content)
}

/// 字段标签与表单说明标签。
pub fn label(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::Label, content)
}

/// 正文与表格主单元格。
pub fn body(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::Body, content)
}

/// 次要说明文字。
pub fn muted(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::Muted, content)
}

/// 辅助提示、状态栏与附注。
pub fn caption(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::Caption, content)
}

/// 一级大标题。
pub fn h1(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::H1, content)
}

/// 二级大标题。
pub fn h2(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::H2, content)
}

/// 三级大标题。
pub fn h3(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::H3, content)
}

/// 四级大标题。
pub fn h4(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::H4, content)
}
