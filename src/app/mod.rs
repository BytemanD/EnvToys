//! 应用外壳：GPUI 启动、主题装配与主窗口组装。
//!
//! 本层不承载业务逻辑；多模块工作台外壳见 [`workbench`]，各模块界面见
//! [`crate::plugins`]。

pub mod workbench;

use gpui_kit::component::theme::{Theme, ThemeColor, ThemeMode};
use gpui_kit::prelude::*;
use gpui_kit::{Bounds, Hsla, WindowBounds, WindowOptions, px, rgb, size};

use crate::app::workbench::Workbench;

/// 色板：Arke 式中性深色分层（取自本机 Arke 截图实测像素），Iris 保留为品牌强调色。
mod palette {
    use super::*;

    /// 品牌强调色（Iris）。
    pub fn iris() -> Hsla { rgb(0x7C6CFF).into() }
    pub fn iris_hover() -> Hsla { rgb(0x8D7EFF).into() }
    pub fn white() -> Hsla { rgb(0xFFFFFF).into() }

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

pub fn run() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);

            // 先切到暗色主题，再在第二次 update 中写自定义色板；
            // 同一闭包里改 mode 会重载主题覆盖颜色（见 Theme::update 文档）。
            Theme::change(ThemeMode::Dark, None, cx);
            Theme::update(cx, |theme| {
                let mut c: ThemeColor = (*ThemeColor::dark()).clone();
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
                c.accent = palette::iris();
                c.accent_foreground = palette::white();
                c.primary = palette::iris();
                c.primary_foreground = palette::white();
                c.button_primary = palette::iris();
                c.button_primary_foreground = palette::white();
                c.button_primary_hover = palette::iris_hover();
                c.button_primary_active = palette::iris_hover();
                c.button = palette::card();
                c.button_hover = palette::selected();
                c.button_foreground = palette::foreground();
                c.button_secondary = palette::card();
                c.button_secondary_foreground = palette::foreground();
                c.ring = palette::iris();
                c.link = palette::iris();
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
                theme.colors = c;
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
