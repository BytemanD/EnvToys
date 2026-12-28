//! 通用三态分段开关：在「全部 / 在线 / 已安装」之间切换列表视图。
//!
//! 底层使用 `ToggleGroup::segmented().single()`，即 gpui-component 的
//! SegmentedControl；在线数据按需懒加载，默认只展示本地已安装项。

use gpui::{Hsla, Styled, prelude::FluentBuilder};
use gpui_kit::component::{
    ActiveTheme, button::{Toggle, ToggleGroup, ToggleVariants}, theme,
};
use gpui_kit::{App, AnyElement, IntoElement};

/// 列表视图模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ListViewMode {
    /// 同时显示本机已安装与在线版本。
    All,
    /// 仅显示在线可安装版本。
    Online,
    /// 仅显示本机已安装 / 已导入（默认，首屏零网络）。
    #[default]
    Installed,
}

impl ListViewMode {
    /// 当前模式是否需要展示在线目录。
    pub fn includes_online(self) -> bool {
        matches!(self, Self::Online | Self::All)
    }

    /// 当前模式是否需要展示本机安装列表。
    pub fn includes_installed(self) -> bool {
        matches!(self, Self::Installed | Self::All)
    }

    fn index(self) -> usize {
        match self {
            Self::All => 0,
            Self::Online => 1,
            Self::Installed => 2,
        }
    }

    fn from_index(ix: usize) -> Option<Self> {
        match ix {
            0 => Some(Self::All),
            1 => Some(Self::Online),
            2 => Some(Self::Installed),
            _ => None,
        }
    }
}

/// 渲染三态 SegmentedControl 开关；点击当前已选中的分段时保持原状态。
/// Render segmented view switch: All / Online / Installed.
pub fn list_view_switch(
    id: &'static str,
    cx: &mut App,
    mode: ListViewMode,
    online_count: Option<usize>,
    on_select: impl Fn(ListViewMode, &mut App) + 'static,
) -> AnyElement {
    let active = mode.index();
    let online_label = match online_count {
        Some(count) => format!("在线 ({count})"),
        None => "在线".to_string(),
    };

    ToggleGroup::new(id)
        .segmented()
        .single()
        .outline()
        .accessibility_label("列表视图")
        .on_click(move |states, _, cx| {
            // single 模式下再次点击当前项会全部置空，此时保持原选择不回退。
            if let Some(next) = states.iter().position(|&checked| checked) {
                if let Some(mode) = ListViewMode::from_index(next) {
                    on_select(mode, cx);
                }
            }
        })
        .child(
            Toggle::new(format!("{id}-all"))
                .label("全部")
                .checked(active == 0),
        )
        .child(
            Toggle::new(format!("{id}-online"))
                .label(online_label)
                .checked(active == 1),
        )
        .child(
            Toggle::new(format!("{id}-installed"))
                .label("已安装")
                .checked(active == 2),
        )
        .into_any_element()
}
