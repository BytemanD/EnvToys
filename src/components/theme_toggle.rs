//! 主题模式快捷切换：一个只有图标的按钮，轮流切换「跟随系统 → 浅色 → 深色」。
//!
//! 组件只负责展示当前模式与转发点击；切换后的持久化与主题应用仍由
//! [`PreferencesPanel`] 完成，保证底部快捷入口与设置页读写同一处偏好。
//!
//! [`PreferencesPanel`]: crate::app::preferences::PreferencesPanel

use gpui_kit::component::Sizable;
use gpui_kit::{App, ClickEvent, Window};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::*;

use crate::components::icons;
use crate::core::preferences::PrefThemeMode;

/// 按当前模式渲染图标按钮，悬停提示当前模式与下一次切换目标。
pub fn theme_toggle(
    mode: PrefThemeMode,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let icon = match mode {
        PrefThemeMode::System => icons::icon_theme_system(),
        PrefThemeMode::Light => icons::icon_theme_light(),
        PrefThemeMode::Dark => icons::icon_theme_dark(),
    };
    let next = PrefThemeMode::next(mode);

    Button::new("theme-toggle")
        .ghost()
        .small()
        .icon(icon)
        .tooltip(format!("切换到{}", next.label()))
        .accessibility_label(format!("主题：{}", mode.label()))
        .on_click(on_click)
}
