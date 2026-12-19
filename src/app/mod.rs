//! 应用外壳：GPUI 启动、主题装配与主窗口组装。
//!
//! 本层不承载业务逻辑；多模块工作台外壳见 [`workbench`]，各模块界面见
//! [`crate::plugins`]。

pub mod preferences;
pub mod workbench;

use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::prelude::*;
use gpui_kit::{Bounds, Hsla, WindowBounds, WindowOptions, px, rgb, size};

use crate::app::workbench::Workbench;
use crate::core::paths::AppPaths;
use crate::core::preferences::{
    PreferencesStore, PrefThemeMode, accent_palette, apply_accent,
};

/// 色板：Arke 式中性深色分层（取自本机 Arke 截图实测像素），强调色由偏好配置决定。
mod palette {
    use super::*;

    /// 内容区底色（Arke 内容背景 #151516）。
    pub fn background() -> Hsla { rgb(0x151516).into() }
    /// 侧栏 / 顶栏 / 状态栏（Arke 面板 #19191A）。
    pub fn chrome() -> Hsla { rgb(0x19191A).into() }
    /// 次级面板（Arke 行底 #1F1F21）。
    pub fn panel() -> Hsla { rgb(0x1F1F21).into() }
    /// 卡片 / 输入框（Arke 卡片 #28282A）。
    pub fn card() -> Hsla { rgb(0x28282A).into() }
    /// 悬停行（Arke #26262A）。
    pub fn hover() -> Hsla { rgb(0x26262A).into() }
    /// 选中行（Arke #333435）。
    pub fn selected() -> Hsla { rgb(0x333435).into() }
    /// 分隔线 / 边框（Arke #2A2A2C）。
    pub fn border() -> Hsla { rgb(0x2A2A2C).into() }
    /// 正文与次要文字。
    pub fn foreground() -> Hsla { rgb(0xEBEBED).into() }
    pub fn muted_text() -> Hsla { rgb(0x9A9AA0).into() }

    pub fn danger() -> Hsla { rgb(0xE5484D).into() }
    pub fn warning() -> Hsla { rgb(0xF5A623).into() }
    pub fn success() -> Hsla { rgb(0x30A46C).into() }
}

/// 写入与强调色无关的中性分层色板。
fn apply_neutral_palette(theme: &mut Theme) {
    let c = &mut theme.colors;
    c.background = palette::background();
    c.foreground = palette::foreground();
    c.popover = palette::panel();
    c.sidebar = palette::chrome();
    c.sidebar_border = palette::border();
    c.secondary = palette::panel();
    c.list = palette::panel();
    c.list_head = palette::panel();
    c.list_hover = palette::hover();
    c.list_active = palette::selected();
    c.table = palette::panel();
    c.table_head = palette::panel();
    c.muted = palette::card();
    c.muted_foreground = palette::muted_text();
    c.border = palette::border();
    c.input = palette::card();
    c.button = palette::card();
    c.button_hover = palette::selected();
    c.button_foreground = palette::foreground();
    c.button_secondary = palette::card();
    c.button_secondary_foreground = palette::foreground();
    c.title_bar = palette::chrome();
    c.status_bar = palette::chrome();
    c.tab = palette::chrome();
    c.tab_active = palette::panel();
    c.tab_bar = palette::chrome();
    c.scrollbar = palette::panel();
    c.scrollbar_thumb = palette::border();
    c.danger = palette::danger();
    c.warning = palette::warning();
    c.success = palette::success();
}

pub fn run() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);

            let prefs = PreferencesStore::new(AppPaths::discover().db_file());
            let saved_mode = prefs.theme_mode();
            let accent = accent_palette(&prefs.accent_id());

            // 先按偏好切换模式；跟随系统时由 sync_system_appearance 解析深浅色。
            match saved_mode {
                PrefThemeMode::System => Theme::sync_system_appearance(None, cx),
                PrefThemeMode::Light => Theme::change(ThemeMode::Light, None, cx),
                PrefThemeMode::Dark => Theme::change(ThemeMode::Dark, None, cx),
            }

            // 第二次 update 写自定义中性色板与强调色；同一闭包里切模式会重载主题覆盖颜色。
            Theme::update(cx, |theme| {
                apply_neutral_palette(theme);
                apply_accent(theme, accent);
            });

            let bounds = Bounds::centered(None, size(px(1120.), px(700.)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                cx,
                |window, cx| cx.new(|cx| Workbench::new(window, cx)),
            )
            .detach_and_log_err(cx);
        });
}
