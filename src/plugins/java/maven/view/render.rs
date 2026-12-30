//! Maven 视图渲染：合并后的单表（全部 / 在线 / 已安装）与操作栏。
//!
//! 在线目录与本机归档共用一个 `DataTable`，行代理见 [`super::table`]；
//! 系列筛选只在包含在线内容的视图下出现。

use gpui_kit::component::{Sizable, table::DataTable};

use crate::components::design::{
    EmptyState, ListSkeleton, RADIUS_SM, SPACE_1, SPACE_2, SPACE_3, TopProgress, panel_toolbar,
};
use crate::components::typography::{caption, muted};
use crate::components::view_switch::{ListViewMode, list_view_switch};
use crate::components::{Panel, StatisticCard, icons};

use super::*;

impl MavenPanel {
    pub(super) fn render_view(&self, cx: &mut Context<Self>) -> AnyElement {
        Panel::new(
            "maven-panel",
            "Maven 管理",
            "国内镜像优先 · Apache 官方 .sha512 校验 · 默认 MAVEN_HOME 与 settings.xml 管理",
        )
        .icon(icons::img_maven().size(px(40.)))
        .stat(
            StatisticCard::new("已安装", self.installs.len().to_string())
                .unit("个")
                .compact(),
        )
        .toolbar(self.render_tool(cx))
        .content(self.render_list_card(cx))
        .into_any_element()
    }

    /// 操作栏：视图筛选、系列筛选与离线安装、引用本机、settings.xml 与刷新入口。
    fn render_tool(&self, cx: &mut Context<Self>) -> AnyElement {
        let mode = self.view_mode;
        let busy = self.pending.is_some();
        let show_online = mode.includes_online();
        let installing_zip = self
            .pending
            .as_deref()
            .is_some_and(|key| key.starts_with("local-"));
        let importing = self.pending.as_deref() == Some("__import__");

        let weak = cx.weak_entity();
        let online_count = if self.catalog_loaded {
            Some(self.releases.len())
        } else {
            None
        };
        let switch = list_view_switch(
            "maven-view-switch",
            cx,
            mode,
            online_count,
            move |next, cx| {
                if let Some(panel) = weak.upgrade() {
                    panel.update(cx, |this, cx| this.set_view_mode(next, cx));
                }
            },
        );
        let trailing = h_flex()
            .items_center()
            .gap(px(SPACE_2))
            .child(
                Button::new("maven-open-zip-dialog")
                    .outline()
                    .icon(icons::icon_archive())
                    .label(if installing_zip {
                        "安装中"
                    } else {
                        "离线安装"
                    })
                    .disabled(busy)
                    .when(installing_zip, |button| {
                        button.child(Spinner::new().xsmall())
                    })
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open_install_zip_dialog(window, cx)),
                    ),
            )
            .child(
                Button::new("maven-import-local-btn")
                    .outline()
                    .icon(icons::icon_folder())
                    .label(if importing {
                        "识别中"
                    } else {
                        "引用本机 Maven"
                    })
                    .disabled(busy)
                    .when(importing, |button| button.child(Spinner::new().xsmall()))
                    .on_click(cx.listener(|this, _, window, cx| this.import_local(window, cx))),
            )
            .child(
                Button::new("maven-open-settings-dialog")
                    .outline()
                    .icon(icons::icon_settings())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open_settings_dialog(window, cx)),
                    ),
            )
            .child(
                Button::new("maven-refresh")
                    .ghost()
                    .icon(icons::icon_refresh())
                    .disabled(busy || self.catalog_loading)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_current_force(cx))),
            );

        panel_toolbar("maven-toolbar", cx)
            .content(switch)
            .when(show_online, |this| {
                this.content(self.render_family_chips(cx))
            })
            .content(div().flex_1())
            .content(trailing)
            .into_any_element()
    }

    /// 合并列表卡片：三段开关 + 在线系列筛选 + 单张 DataTable。
    fn render_list_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let mode = self.view_mode;
        let show_installed = mode.includes_installed();
        let show_online = mode.includes_online();

        let has_installed = show_installed && !self.installs.is_empty();
        let has_online = show_online && !self.visible_releases().is_empty();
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
                    .px(px(SPACE_3))
                    .py(px(SPACE_2))
                    .rounded(px(RADIUS_SM))
                    .bg(cx.theme().warning.opacity(0.10))
                    .border_1()
                    .border_color(cx.theme().warning.opacity(0.25))
                    .child(muted(format!("{err}（仍可从本地 zip 安装）")).color(cx.theme().warning))
                    .into_any_element(),
            )
        } else {
            None
        };

        let content: AnyElement = if initial_loading {
            div()
                .py(px(SPACE_3))
                .child(ListSkeleton::new(5))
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

    /// 在线系列筛选：全部 / 3.x / 4.x。
    fn render_family_chips(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.pending.is_some();
        let mut chips: Vec<AnyElement> = [(None, "全部"), (Some(3), "3.x"), (Some(4), "4.x")]
            .into_iter()
            .map(|(family, label)| {
                let active = self.selected_family == family;
                Button::new(format!("maven-family-{label}"))
                    .ghost()
                    .xsmall()
                    .label(label)
                    .when(active, |b| b.primary())
                    .disabled(busy || self.catalog_loading)
                    .on_click(cx.listener(move |this, _, _, cx| this.select_family(family, cx)))
                    .into_any_element()
            })
            .collect();
        chips.push(caption(format!("{} 个版本", self.visible_releases().len())).into_any_element());

        h_flex()
            .items_center()
            .gap(px(SPACE_1))
            .children(chips)
            .into_any_element()
    }

    /// 无数据时按当前视图给出对应空态。
    fn render_empty(&self, mode: ListViewMode, cx: &mut Context<Self>) -> AnyElement {
        match mode {
            ListViewMode::Installed => EmptyState::new("尚未安装 Maven")
                .description("下载官方 Maven 归档，或引用本机已有的 Maven。")
                .action(
                    Button::new("maven-empty-online")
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
                .description("切换系列或刷新目录重试，也可从本地 zip 安装。")
                .compact()
                .into_any_element(),
            ListViewMode::All => EmptyState::new("没有可显示的 Maven")
                .description("下载在线版本，或引用本机 Maven。")
                .action(
                    Button::new("maven-empty-online-all")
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
