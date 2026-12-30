//! JDK 视图渲染：页头、合并后的单表（全部 / 在线 / 已安装）与状态栏。
//!
//! 在线目录与本机归档共用一个 `DataTable`，行代理见 [`super::table`]；
//! 主版本筛选只在包含在线内容的视图下出现。

use gpui_kit::component::{Sizable, table::DataTable};

use crate::components::design::{EmptyState, ListSkeleton, SPACE_2, SPACE_3, TopProgress, panel_toolbar};
use crate::components::typography::muted;
use crate::components::view_switch::{ListViewMode, list_view_switch};
use crate::components::{Panel, StatisticCard, icons};

use super::*;

impl JdkPanel {
    fn render_view(&self, cx: &mut Context<Self>) -> AnyElement {
        Panel::new(
            "jdk-panel",
            "JDK 管理",
            "多版本归档安装 · 默认 JDK 写入用户环境变量 · 重写系统级注册表",
        )
        .icon(
            icons::icon_openjdk()
                .size(px(40.))
                .text_color(cx.theme().foreground),
        )
        .stat(
            StatisticCard::new("已安装", self.installs.len().to_string())
                .unit("个")
                .compact(),
        )
        .toolbar(self.render_tool(cx))
        .content(self.render_list_card(cx))
        .into_any_element()
    }

    /// 操作栏：视图筛选与离线安装、引用本机、应用与刷新入口。
    fn render_tool(&self, cx: &mut Context<Self>) -> AnyElement {
        let mode = self.view_mode;
        let busy = self.pending.is_some();
        let show_installed = mode.includes_installed();
        let weak = cx.weak_entity();
        let online_count = if self.catalog_loaded {
            Some(self.releases.len())
        } else {
            None
        };
        let switch = list_view_switch(
            "jdk-view-switch", cx,
             mode, online_count,
              move |next, cx| {
                if let Some(panel) = weak.upgrade() {
                    panel.update(cx, |this, cx| this.set_view_mode(next, cx)
            
            );
                }
        });
        let installing_zip = self
            .pending
            .as_deref()
            .is_some_and(|key| key.starts_with("local-"));
        let importing = self.pending.as_deref() == Some("__import__");

        let mut trailing = h_flex().items_center().gap(px(SPACE_2));
        trailing = trailing
            .child(
                Button::new("jdk-open-zip-dialog")
                    .outline()
                    .icon(icons::icon_archive())
                    .label(if installing_zip { "安装中" } else { "离线安装" })
                    .disabled(busy)
                    .when(installing_zip, |button| {
                        button.child(Spinner::new().xsmall())
                    })
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open_install_zip_dialog(window, cx)),
                    ),
            )
            .child(
                Button::new("jdk-import-local-btn")
                    .outline()
                    .icon(icons::icon_folder())
                    .label(if importing { "识别中" } else { "引用本机 JDK" })
                    .disabled(busy)
                    .when(importing, |button| button.child(Spinner::new().xsmall()))
                    .on_click(cx.listener(|this, _, window, cx| this.import_local(window, cx))),
            );
        if show_installed {
            trailing = trailing.child(
                Button::new("jdk-apply-nacos")
                    .outline()
                    .label("默认JDK应用到系统")
                    .disabled(self.installs.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.apply_to_nacos(cx))),
            );
        }
        trailing = trailing.child(
            Button::new("jdk-refresh")
                .ghost()
                .icon(icons::icon_refresh())
                .disabled(busy || self.catalog_loading)
                .on_click(cx.listener(|this, _, _, cx| this.refresh_current_force(cx))),
        );

        panel_toolbar("jdk-toolbar", cx)
            .content(switch)
            .content(div().flex_1())
            .content(trailing)
            .into_any_element()
    }

    /// 合并列表卡片：三段开关 + 在线主版本筛选 + 单张 DataTable。
    fn render_list_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let mode = self.view_mode;
        let show_installed = mode.includes_installed();
        let show_online = mode.includes_online();

        let has_installed = show_installed && !self.installs.is_empty();
        let has_online = show_online && !self.releases.is_empty();
        let has_rows = has_installed || has_online;
        let initial_loading =
            show_online && self.catalog_loading && self.releases.is_empty() && !has_installed;

        let error_banner = if show_online
            && self.catalog_error.is_some()
            && self.releases.is_empty()
        {
            let err = self.catalog_error.clone().unwrap_or_default();
            Some(
                div()
                    // .px(px(SPACE_3))
                    // .py(px(SPACE_2))
                    // .rounded(px(RADIUS_SM))
                    // .bg(cx.theme().warning.opacity(0.10))
                    // .border_1()
                    // .border_color(cx.theme().warning.opacity(0.25))
                    .child(muted(format!("{err}（仍可从本地 zip 安装）")).color(cx.theme().warning))
                    .into_any_element(),
            )
        } else {
            None
        };

        let content: AnyElement = if initial_loading {
            div()
                .py(px(SPACE_3))
                .child(ListSkeleton::new(6))
                .into_any_element()
        } else if !has_rows {
            self.render_empty(mode, cx)
        } else {
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .child(
                    DataTable::new(&self.table_state)
                        .stripe(true)
                        .bordered(true),
                )
                // 已有旧数据时不清空表格，只在顶部扫一条细进度条。
                .when(self.catalog_loading && !self.releases.is_empty(), |this| {
                    this.child(TopProgress)
                })
                .into_any_element()
        };

        v_flex()
            .flex_1()
            .min_h_0()
            .gap(px(SPACE_2))
            .when_some(error_banner, |this, banner| this.child(banner))
            .child(content)
            .into_any_element()
    }

    /// 无数据时按当前视图给出对应空态。
    fn render_empty(&self, mode: ListViewMode, cx: &mut Context<Self>) -> AnyElement {
        match mode {
            ListViewMode::Installed => EmptyState::new("尚未安装 JDK")
                .description("下载官方 Temurin 归档，或引用本机已有的 JDK。")
                .action(
                    Button::new("jdk-empty-online")
                        .primary()
                        .icon(icons::icon_plus())
                        .label("浏览在线版本")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_view_mode(ListViewMode::Online, cx)
                        })),
                )
                .compact()
                .into_any_element(),
            ListViewMode::Online => EmptyState::new("暂无可安装版本")
                .description("刷新目录重试，或从本地 zip 安装。")
                .compact()
                .into_any_element(),
            ListViewMode::All => EmptyState::new("没有可显示的 JDK")
                .description("下载在线版本，或引用本机 JDK。")
                .action(
                    Button::new("jdk-empty-online-all")
                        .primary()
                        .icon(icons::icon_plus())
                        .label("浏览在线版本")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_view_mode(ListViewMode::Online, cx)
                        })),
                )
                .compact()
                .into_any_element(),
        }
    }

}

impl Render for JdkPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_view(cx)
    }
}
