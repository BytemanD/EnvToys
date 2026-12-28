//! Java 面板：保留 JDK / Maven 两个子面板的状态，由侧栏 Java 子菜单切换。

pub mod jdk;
pub mod maven;

use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Render, Window};

use crate::plugins::java::jdk::view::JdkPanel;
use crate::plugins::java::maven::view::MavenPanel;

/// Java 开发环境父视图：保留 JDK / Maven 两个子面板的状态，切换子页不丢上下文。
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

    /// 当前显示的子页：0 = JDK，1 = Maven。
    pub fn active_tab(&self) -> usize {
        self.active_tab
    }

    pub fn set_active_tab(&mut self, tab: usize, cx: &mut Context<Self>) {
        if self.active_tab != tab {
            self.active_tab = tab;
            cx.notify();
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
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        match self.active_tab {
            0 => self.jdk.clone().into_any_element(),
            _ => self.maven.clone().into_any_element(),
        }
    }
}
