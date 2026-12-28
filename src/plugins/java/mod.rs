//! Java 面板：以分段 Tabs（JDK / Maven，图标 + 文字）组织两个配套工具，
//! 不额外占用侧边栏入口。

pub mod jdk;
pub mod maven;

use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, StyledExt as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Render, Window, div, px};

use crate::components::design::{SPACE_1, SPACE_2, SPACE_3, card_border};
use crate::plugins::java::jdk::view::JdkPanel;
use crate::plugins::java::maven::view::MavenPanel;

/// Java 开发环境父视图：保留 JDK / Maven 两个子面板的状态，切换 tab 不丢上下文。
pub struct JavaPanel {
    active_tab: usize,
    jdk: Entity<JdkPanel>,
    maven: Entity<MavenPanel>,
}

impl JavaPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            active_tab: 0,
            jdk: cx.new(|cx| JdkPanel::new(window, cx)),
            maven: cx.new(|cx| MavenPanel::new(window, cx)),
        }
    }

    /// 后台自动对账：只刷新当前可见子面板。
    pub(crate) fn refresh_current(&mut self, cx: &mut Context<Self>) {
        match self.active_tab {
            0 => self.jdk.update(cx, |panel, cx| panel.refresh_current(cx)),
            _ => self.maven.update(cx, |panel, cx| panel.refresh_current(cx)),
        }
    }
}

impl Render for JavaPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.active_tab;
        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(SPACE_3))
                    .pt(px(SPACE_2))
                    .pb(px(SPACE_2))
                    .child(
                        // Segmented / Folder 的选中态只靠 tokens.background 与 tab_bar 的微小亮度差，
                        // 深色下几乎看不出来；Pill 选中态用 primary 实心底色 + 白色文字，
                        // 外层再加一条分段容器，兼顾分段控件形态与明暗主题下的明确对比。
                        h_flex()
                            .items_center()
                            .gap(px(SPACE_1))
                            .p(px(SPACE_1))
                            .rounded_full()
                            .bg(cx.theme().group_box)
                            .border_1()
                            .border_color(card_border(cx))
                            .child(
                                TabBar::new("java-tabs")
                                    .pill()
                                    .selected_index(selected)
                                    .on_click(cx.listener(|this, ix, _, cx| {
                                        this.active_tab = *ix;
                                        cx.notify();
                                    }))
                                    .child(
                                        Tab::new()
                                            // .prefix(icons::icon_openjdk().ml_2().size(px(15.)))
                                            .label("JDK")
                                            .when(selected == 0, |tab| tab.font_medium()),
                                    )
                                    .child(
                                        Tab::new()
                                            // .prefix(icons::icon_maven().ml_2().size(px(15.)))
                                            .label("Maven")
                                            .when(selected == 1, |tab| tab.font_medium()),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(match self.active_tab {
                        0 => self.jdk.clone().into_any_element(),
                        _ => self.maven.clone().into_any_element(),
                    }),
            )
    }
}

