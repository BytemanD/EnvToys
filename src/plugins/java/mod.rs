//! Java 面板：保留 JDK / Maven 两个子面板的状态，由侧栏 Java 子菜单切换。

pub mod jdk;
pub mod maven;

use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Render, Window};

use crate::components::design::StatusTone;
use crate::core::task_center::TaskCenter;

use crate::plugins::java::jdk::view::JdkPanel;
use crate::plugins::java::maven::view::MavenPanel;

/// Java 开发环境父视图：保留 JDK / Maven 两个子面板的状态，切换子页不丢上下文。
pub struct JavaPanel {
    active_tab: usize,
    jdk: Entity<JdkPanel>,
    maven: Entity<MavenPanel>,
}

impl JavaPanel {
    pub fn new(
        tasks: Entity<TaskCenter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let jdk = cx.new(|cx| JdkPanel::new(tasks.clone(), window, cx));
        let maven = cx.new(|cx| MavenPanel::new(tasks, window, cx));
        // 子面板状态变化要透传到父视图，工作台才能刷新底部全局状态栏。
        cx.observe(&jdk, |_, _, cx| cx.notify()).detach();
        cx.observe(&maven, |_, _, cx| cx.notify()).detach();
        Self {
            active_tab: 0,
            jdk,
            maven,
        }
    }

    pub(crate) fn status_snapshot(&self, cx: &App) -> (String, StatusTone, bool) {
        match self.active_tab {
            0 => self.jdk.read(cx).status_snapshot(),
            _ => self.maven.read(cx).status_snapshot(),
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
