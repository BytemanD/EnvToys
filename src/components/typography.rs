//! 统一排版角色：把语义角色映射到 gpui-component 的 `Label`，不自绘文本元素。
//!
//! 每个角色对应一组固定的字号 / 字重 / 前景色；调用方只选语义角色，
//! 需要覆盖颜色、截断、等宽数字或行高时，可继续链式调用 `Styled` 方法。

use std::panic::Location;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui_kit::component::{ActiveTheme as _, StyledExt as _, label::Label};
use gpui_kit::{
    ElementId, FontWeight, Hsla, IntoElement, RenderOnce, SharedString, StyleRefinement, Styled,
    Window, px,
};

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
    fn resolve(self, cx: &gpui_kit::App) -> (f32, FontWeight, Hsla) {
        let theme = cx.theme();
        match self {
            Self::Title => (TEXT_LG, FontWeight::MEDIUM, theme.foreground),
            Self::Subtitle => (TEXT_SM, FontWeight::NORMAL, theme.muted_foreground),
            Self::Section => (TEXT_BASE, FontWeight::MEDIUM, theme.foreground),
            Self::Label => (TEXT_SM, FontWeight::NORMAL, theme.foreground),
            Self::Body => (TEXT_BASE, FontWeight::NORMAL, theme.foreground),
            Self::Muted => (TEXT_SM, FontWeight::NORMAL, theme.muted_foreground),
            Self::Caption => (TEXT_XS, FontWeight::NORMAL, theme.muted_foreground),

            Self::H1 => (28., FontWeight::NORMAL, theme.foreground),
            Self::H2 => (22., FontWeight::BOLD, theme.foreground),
            Self::H3 => (TEXT_LG, FontWeight::BOLD, theme.foreground),
            Self::H4 => (TEXT_MD, FontWeight::BOLD, theme.foreground),
        }
    }
}

/// 节点 id：调用点 + 进程内自增序号。
///
/// 不能只靠调用点或「调用点 + 文本」：同一处代码循环或并列生成的文本，文本可能完全相同
/// （例如详情里的「名称」与「目录名」），gpui 对同帧重复 id 直接 panic（debug），
/// release 则静默丢弃节点。自增序号保证每次构造的 id 唯一，调用点只用于定位问题。
fn unique_id(location: &Location) -> ElementId {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    ElementId::Name(SharedString::from(format!(
        "typography:{location}:{seq}"
    )))
}

/// 语义化文本标签，底层交给 gpui-component 的 `Label` 渲染。
#[derive(IntoElement)]
pub struct Typography {
    role: TextRole,
    text: SharedString,
    id: ElementId,
    style: StyleRefinement,
}

impl Typography {
    #[track_caller]
    pub fn new(role: TextRole, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        Self {
            role,
            id: unique_id(Location::caller()),
            text,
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

impl Styled for Typography {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Typography {
    fn render(self, _window: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        let (size, weight, color) = self.role.resolve(cx);
        Label::new(self.text)
            .id(self.id)
            .text_size(px(size))
            .font_weight(weight)
            .text_color(color)
            // Label 默认行高是 1.25rem，按字号缩放避免小字号把表格行撑高。
            .line_height(px(size * 1.35))
            .refine_style(&self.style)
    }
}

/// 按角色创建排版文本。
#[track_caller]
pub fn text(role: TextRole, content: impl Into<SharedString>) -> Typography {
    Typography::new(role, content)
}

/// 页面主标题。
#[track_caller]
pub fn title(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::Title, content)
}

/// 页面副标题 / 模块说明。
#[track_caller]
pub fn subtitle(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::Subtitle, content)
}

/// 分区卡片标题。
#[track_caller]
pub fn section_title(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::Section, content)
}

/// 字段标签与表单说明标签。
#[track_caller]
pub fn label(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::Label, content)
}

/// 正文与表格主单元格。
#[track_caller]
pub fn body(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::Body, content)
}

/// 次要说明文字。
#[track_caller]
pub fn muted(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::Muted, content)
}

/// 辅助提示、状态栏与附注。
#[track_caller]
pub fn caption(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::Caption, content)
}

/// 一级大标题。
#[track_caller]
pub fn h1(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::H1, content)
}

/// 二级大标题。
#[track_caller]
pub fn h2(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::H2, content)
}

/// 三级大标题。
#[track_caller]
pub fn h3(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::H3, content)
}

/// 四级大标题。
#[track_caller]
pub fn h4(content: impl Into<SharedString>) -> Typography {
    Typography::new(TextRole::H4, content)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 同一处调用生成的相同文本必须拿到不同 id，否则同帧会撞 a11y 节点。
    #[test]
    fn repeated_text_gets_unique_ids() {
        let location = Location::caller();
        assert_ne!(
            unique_id(&location).to_string(),
            unique_id(&location).to_string()
        );
    }
}
