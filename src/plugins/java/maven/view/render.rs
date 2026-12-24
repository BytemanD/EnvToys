//! Maven 视图渲染：页头（settings.xml / 离线入口）、合并后的单表
//! （全部 / 在线 / 已安装）与状态栏。
//!
//! 在线目录与本机归档共用一个 `DataTable`，行代理见 [`super::table`]；
//! 系列筛选只在包含在线内容的视图下出现。

use gpui_kit::component::{Sizable, table::DataTable};

use crate::components::design::{
    EmptyState, ListSkeleton, RADIUS_SM, SPACE_1, SPACE_2, SPACE_3, SPACE_4, TopProgress,
};
use crate::components::typography::{caption, muted, subtitle, title};
use crate::components::view_switch::{ListViewMode, list_view_switch};
use crate::components::{SectionCard, icons};

use super::*;

impl MavenPanel {
    pub(super) fn render_view(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .size_full()
            .overflow_hidden()
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p(px(SPACE_4))
                    .gap(px(SPACE_3))
                    .child(self.render_header(cx))
                    .child(self.render_list_card(cx)),
            )
            .child(self.render_status_bar(cx))
            .into_any_element()
    }

    /// 页头：模块说明、settings.xml 管理与低频离线入口。
    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.pending.is_some();
        let installing_zip = self
            .pending
            .as_deref()
            .is_some_and(|key| key.starts_with("local-"));
        let importing = self.pending.as_deref() == Some("__import__");
        h_flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_2))
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .child(icons::img_maven().size(px(28.)))
                            .child(title("Maven 管理")),
                    )
                    .child(subtitle(
                        "国内镜像优先 · Apache 官方 .sha512 校验 · 默认 MAVEN_HOME 与 settings.xml 管理",
                    )),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .child(
                        Button::new("maven-open-settings-dialog")
                            .outline()
                            .icon(icons::icon_settings())
                            .label("settings.xml")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings_dialog(window, cx)
                            })),
                    )
                    .child(
                        Button::new("maven-open-zip-dialog")
                            .outline()
                            .icon(icons::icon_archive())
                            .label(if installing_zip { "安装中" } else { "离线安装" })
                            .disabled(busy)
                            .when(installing_zip, |button| {
                                button.child(Spinner::new().xsmall())
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_install_zip_dialog(window, cx)
                            })),
                    )
                    .child(
                        Button::new("maven-import-local-btn")
                            .outline()
                            .icon(icons::icon_folder())
                            .label(if importing { "识别中" } else { "引用本机 Maven" })
                            .disabled(busy)
                            .when(importing, |button| button.child(Spinner::new().xsmall()))
                            .on_click(cx.listener(|this, _, _, cx| this.import_local(cx))),
                    ),
            )
            .into_any_element()
    }

    /// 合并列表卡片：三段开关 + 在线系列筛选 + 单张 DataTable。
    fn render_list_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let mode = self.view_mode;
        let busy = self.pending.is_some();
        let show_installed = mode.includes_installed();
        let show_online = mode.includes_online();

        let weak = cx.weak_entity();
        // 目录未成功加载前不显示「在线 (0)」，避免首屏误导。
        let online_count = if self.catalog_loaded {
            Some(self.releases.len())
        } else {
            None
        };
        let switch = list_view_switch(
            "maven-view-switch",
            mode,
            self.installs.len(),
            online_count,
            move |next, cx| {
                if let Some(panel) = weak.upgrade() {
                    panel.update(cx, |this, cx| this.set_view_mode(next, cx));
                }
            },
        );

        let mut title_row = h_flex().items_center().gap(px(SPACE_3)).child(switch);
        if show_online {
            title_row = title_row.child(self.render_family_chips(cx));
        }

        let mut trailing = h_flex().items_center().gap(px(SPACE_2));
        if show_installed {
            trailing = trailing.child(
                Button::new("maven-refresh-installed")
                    .ghost()
                    .icon(icons::icon_refresh())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_installs(cx);
                        cx.notify();
                    })),
            );
        }
        if show_online {
            trailing = trailing.child(
                Button::new("maven-refresh-catalog")
                    .ghost()
                    .icon(icons::icon_refresh())
                    .disabled(busy || self.catalog_loading)
                    .on_click(cx.listener(|this, _, _, cx| this.load_catalog(cx))),
            );
        }

        let has_installed = show_installed && !self.installs.is_empty();
        let has_online = show_online && !self.visible_releases().is_empty();
        let has_rows = has_installed || has_online;
        let initial_loading = show_online
            && self.catalog_loading
            && self.releases.is_empty()
            && !has_installed;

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
                    .child(
                        muted(format!("{err}（仍可从本地 zip 安装）"))
                            .color(cx.theme().warning),
                    )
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
            self.render_empty(mode)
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

        SectionCard::new("maven-list")
            .flex_1()
            .min_h_0()
            .title(title_row)
            .trailing(trailing)
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(SPACE_2))
                    .when_some(error_banner, |this, banner| this.child(banner))
                    .child(content),
            )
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
        chips.push(
            caption(format!("{} 个版本", self.visible_releases().len())).into_any_element(),
        );

        h_flex()
            .items_center()
            .gap(px(SPACE_1))
            .children(chips)
            .into_any_element()
    }

    /// 无数据时按当前视图给出对应空态。
    fn render_empty(&self, mode: ListViewMode) -> AnyElement {
        match mode {
            ListViewMode::Installed => EmptyState::new("尚未安装 Maven")
                .description("右上角可离线安装、引用本机 Maven，或切到「在线」下载归档。")
                .compact()
                .into_any_element(),
            ListViewMode::Online => EmptyState::new("暂无可安装版本")
                .description("切换系列或点击刷新按钮重试，也可以从本地 zip 安装。")
                .compact()
                .into_any_element(),
            ListViewMode::All => EmptyState::new("没有可显示的 Maven")
                .description("安装本机 Maven，或切到「在线」浏览可下载版本。")
                .compact()
                .into_any_element(),
        }
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let status_color = match self.status_tone {
            StatusTone::Error => cx.theme().danger,
            StatusTone::Success => cx.theme().success,
            StatusTone::Working => cx.theme().accent,
            StatusTone::Warning => cx.theme().warning,
            StatusTone::Info => cx.theme().muted_foreground,
        };
        div()
            .h(px(30.))
            .flex_shrink_0()
            .child(
                StatusBar::new()
                    .size_full()
                    .left(
                        h_flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .when(self.pending.is_some() || self.catalog_loading, |this| {
                                this.child(Spinner::new().xsmall())
                            })
                            .child(div().w(px(6.)).h(px(6.)).rounded_full().bg(status_color))
                            .child(muted(self.status.clone()).color(status_color)),
                    )
                    .right(
                        h_flex()
                            .gap(px(SPACE_2))
                            .child(caption(format!("已安装 {}", self.installs.len()))),
                    ),
            )
            .into_any_element()
    }
}
