//! 应用外壳：GPUI 启动、主题装配与主窗口组装。
//!
//! 本层不承载业务逻辑；多模块工作台外壳见 [`workbench`]，各模块界面见
//! [`crate::plugins`]。

pub mod operation_history;
mod operation_history_table;
pub mod preferences;
pub mod service_log_dialog;
pub mod settings;
mod tasks_view;
pub mod workbench;

use gpui_kit::component::TitleBar;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::prelude::*;
use gpui_kit::{App, Bounds, Hsla, WindowBounds, px, rgb, size};

use crate::app::workbench::Workbench;
use crate::core::log;
use crate::core::paths::AppPaths;
use crate::core::preferences::{
    PreferencesStore, PrefThemeMode, accent_palette, apply_accent,
};

/// 色板：Arke 式中性分层（深色取自本机 Arke 截图实测像素，浅色为对应反相分层）；强调色由偏好配置决定。
mod palette {
    use super::*;

    // ---- 深色 ----
    /// 内容区底色（Arke 内容背景 #151516）。
    pub fn background_dark() -> Hsla { rgb(0x151516).into() }
    /// 侧栏 / 顶栏 / 状态栏（Arke 面板 #19191A）。
    pub fn chrome_dark() -> Hsla { rgb(0x19191A).into() }
    /// 次级面板（Arke 行底 #1F1F21）。
    pub fn panel_dark() -> Hsla { rgb(0x1F1F21).into() }
    /// 卡片 / 输入框（Arke 卡片 #28282A）。
    pub fn card_dark() -> Hsla { rgb(0x28282A).into() }
    /// 悬停行（Arke #26262A）。
    pub fn hover_dark() -> Hsla { rgb(0x26262A).into() }
    /// 选中行（Arke #333435）。
    pub fn selected_dark() -> Hsla { rgb(0x333435).into() }
    /// 分隔线 / 边框（Arke #2A2A2C）。
    pub fn border_dark() -> Hsla { rgb(0x2A2A2C).into() }
    /// 正文与次要文字。
    pub fn foreground_dark() -> Hsla { rgb(0xEBEBED).into() }
    pub fn muted_text_dark() -> Hsla { rgb(0x9A9AA0).into() }

    // ---- 浅色 ----
    /// 内容区底色（浅色 #FFFFFF）。
    pub fn background_light() -> Hsla { rgb(0xFFFFFF).into() }
    /// 侧栏 / 顶栏 / 状态栏（浅色 #F2F4F7）。
    pub fn chrome_light() -> Hsla { rgb(0xF2F4F7).into() }
    /// 次级面板（浅色 #FFFFFF）。
    pub fn panel_light() -> Hsla { rgb(0xFFFFFF).into() }
    /// 卡片 / 输入框（浅色 #F4F6F9）。
    pub fn card_light() -> Hsla { rgb(0xF4F6F9).into() }
    /// 悬停行（浅色 #EBEFF3）。
    pub fn hover_light() -> Hsla { rgb(0xEBEFF3).into() }
    /// 选中行（浅色 #DDE3EB）。
    pub fn selected_light() -> Hsla { rgb(0xDDE3EB).into() }
    /// 分隔线 / 边框（浅色 #E1E5EC）。
    pub fn border_light() -> Hsla { rgb(0xE1E5EC).into() }
    /// 正文与次要文字（浅色墨色 #1E1B26 / #606573）。
    pub fn foreground_light() -> Hsla { rgb(0x1E1B26).into() }
    pub fn muted_text_light() -> Hsla { rgb(0x606573).into() }

    pub fn danger() -> Hsla { rgb(0xE5484D).into() }
    pub fn warning() -> Hsla { rgb(0xF5A623).into() }
    pub fn success() -> Hsla { rgb(0x30A46C).into() }
}

/// 写入与强调色无关的中性分层色板；按当前主题模式选择深 / 浅色板。
pub(crate) fn apply_neutral_palette(theme: &mut Theme) {
    let dark = theme.is_dark();
    let c = &mut theme.colors;
    let (background, chrome, panel, card, hover, selected, border, foreground, muted) =
        if dark {
            (
                palette::background_dark(),
                palette::chrome_dark(),
                palette::panel_dark(),
                palette::card_dark(),
                palette::hover_dark(),
                palette::selected_dark(),
                palette::border_dark(),
                palette::foreground_dark(),
                palette::muted_text_dark(),
            )
        } else {
            (
                palette::background_light(),
                palette::chrome_light(),
                palette::panel_light(),
                palette::card_light(),
                palette::hover_light(),
                palette::selected_light(),
                palette::border_light(),
                palette::foreground_light(),
                palette::muted_text_light(),
            )
        };

    c.background = background;
    c.foreground = foreground;
    c.popover = panel;
    c.sidebar = chrome;
    c.sidebar_border = border;
    c.secondary = panel;
    c.list = panel;
    c.list_head = panel;
    c.list_hover = hover;
    c.list_active = selected;
    c.table = panel;
    c.table_head = panel;
    c.muted = card;
    c.muted_foreground = muted;
    c.border = border;
    c.input = card;
    c.button = card;
    c.button_hover = selected;
    c.button_foreground = foreground;
    c.button_secondary = card;
    c.button_secondary_foreground = foreground;
    c.title_bar = chrome;
    c.status_bar = chrome;
    c.tab = chrome;
    c.tab_active = panel;
    c.tab_bar = chrome;
    c.scrollbar = panel;
    c.scrollbar_thumb = border;
    c.danger = palette::danger();
    c.warning = palette::warning();
    c.success = palette::success();
    // 分区卡片底色：深色取次级面板，浅色取卡片层，保证与页面背景都有分层。
    c.group_box = if dark { panel } else { card };
    c.group_box_foreground = foreground;
}

/// 统一字体栈：优先 Inter / Segoe UI，中文回落到 Microsoft YaHei UI；都缺失时保持系统 UI 字体。
///
/// 主题的 `font_family` 由组件库 Root 下发到整棵界面树，改这里即可统一全局排版。
fn apply_typography(cx: &mut App) {
    const CANDIDATES: [&str; 4] = [
        "Inter",
        "Segoe UI Variable Text",
        "Segoe UI",
        "Microsoft YaHei UI",
    ];
    let installed = cx.text_system().all_font_names();
    let Some(family) = CANDIDATES
        .into_iter()
        .find(|name| installed.iter().any(|font| font.eq_ignore_ascii_case(name)))
    else {
        return;
    };
    cx.global_mut::<Theme>().font_family = family.into();
}

pub fn run() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx| {
            // 日志先于 GPUI 初始化；文件落盘到配置的存储目录/logs，重复初始化静默忽略。
            log::init();
            // 崩溃可观测：GUI 无 stderr，panic hook 必须早于任何业务代码安装。
            log::install_panic_hook();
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
            // 排版放在色板之后：字体走主题，避免各视图各写一份字体名。
            apply_typography(cx);

            let bounds = Bounds::centered(None, size(px(1120.), px(700.)), cx);
            let mut options = TitleBar::window_options();
            options.window_bounds = Some(WindowBounds::Windowed(bounds));
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| Workbench::new(window, cx))
            })
            .detach_and_log_err(cx);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_palette_follows_theme_mode() {
        let mut dark = Theme::default();
        dark.mode = ThemeMode::Dark;
        apply_neutral_palette(&mut dark);
        assert_eq!(dark.colors.background, palette::background_dark());
        assert_eq!(dark.colors.foreground, palette::foreground_dark());

        let mut light = Theme::default();
        light.mode = ThemeMode::Light;
        apply_neutral_palette(&mut light);
        assert_eq!(light.colors.background, palette::background_light());
        assert_eq!(light.colors.foreground, palette::foreground_light());
        // 浅色板不得残留深色背景。
        assert_ne!(light.colors.background, palette::background_dark());
    }
}
