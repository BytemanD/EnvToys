use gpui_kit::component::{Sizable, table::DataTable};

use crate::components::design::{
    EmptyState, ListSkeleton, RADIUS_SM, SPACE_1, SPACE_2, SPACE_3, SPACE_4, TopProgress,
};
use crate::components::typography::{caption, muted, subtitle, title};
use crate::components::view_switch::{ListViewMode, list_view_switch};
use crate::components::{SectionCard, icons};

use super::*;

impl MysqlPanel {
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
                    .child(self.render_config_group(cx))
                    .child(self.render_list_card(cx)),
            )
            .child(self.render_status_bar(cx))
            .into_any_element()
    }

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.pending.is_some();
        let deploying = self.pending.as_deref() == Some("__deploy__");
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
                            .child(icons::icon_mysql().size(px(28.)))
                            .child(title("MySQL 管理")),
                    )
                    .child(subtitle("本地 zip / 在线目录部署 · WinSW 服务管理 · 多版本并存")),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .child(
                        Button::new("mysql-pick-zip")
                            .outline()
                            .icon(icons::icon_folder())
                            .label(
                                self.picked_zip
                                    .as_ref()
                                    .and_then(|p| p.file_name().and_then(|n| n.to_str()))
                                    .unwrap_or("选择 mysql zip 离线包")
                                    .to_string(),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.pick_zip(cx))),
                    )
                    .child(
                        Button::new("mysql-deploy-local")
                            .primary()
                            .label(if deploying { "部署中" } else { "部署本地包" })
                            .disabled(busy || self.picked_zip.is_none())
                            .when(deploying, |b| b.child(Spinner::new().xsmall()))
                            .on_click(cx.listener(|this, _, _, cx| this.deploy(cx))),
                    ),
            )
            .into_any_element()
    }

    fn render_config_group(&self, _cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .flex_shrink_0()
            .gap(px(SPACE_1))
            .child(
                h_flex()
                    .gap(px(SPACE_2))
                    .items_center()
                    .child(label("默认端口").w(px(110.)))
                    .child(div().w(px(120.)).child(Input::new(&self.port_input)))
                    .child(caption("多版本服务请配置不同端口；在线/本地部署都会使用该端口")),
            )
            .child(caption("首次部署会初始化 data 目录（root 初始无密码）并写入 WinSW 服务配置"))
            .into_any_element()
    }

    fn render_list_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let mode = self.view_mode;
        let busy = self.pending.is_some();
        let show_online = mode.includes_online();

        let weak = cx.weak_entity();
        let online_count = if self.catalog_loaded { Some(self.versions.len()) } else { None };
        let switch = list_view_switch(
            "mysql-view-switch",
            mode,
            self.instances.len(),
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

        let trailing = h_flex().items_center().gap(px(SPACE_2)).child(
            Button::new("mysql-refresh")
                .ghost()
                .icon(icons::icon_refresh())
                .disabled(busy || self.catalog_loading || self.busy)
                .on_click(cx.listener(|this, _, _, cx| this.refresh_current(cx))),
        );

        let query = self.version_query.read(cx).value().trim().to_string();
        let rows = self.version_rows(&query);
        let initial_loading =
            show_online && self.catalog_loading && self.versions.is_empty() && rows.is_empty();

        let error_banner = if show_online && self.catalog_error.is_some() && self.versions.is_empty() {
            let err = self.catalog_error.clone().unwrap_or_default();
            Some(
                div()
                    .px(px(SPACE_3))
                    .py(px(SPACE_2))
                    .rounded(px(RADIUS_SM))
                    .bg(cx.theme().warning.opacity(0.10))
                    .border_1()
                    .border_color(cx.theme().warning.opacity(0.25))
                    .child(muted(format!("{err}，可选择本地 zip 部署。")).color(cx.theme().warning))
                    .into_any_element(),
            )
        } else {
            None
        };

        let content: AnyElement = if initial_loading {
            div().py(px(SPACE_3)).child(ListSkeleton::new(5)).into_any_element()
        } else if rows.is_empty() {
            self.render_empty(mode)
        } else {
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .child(DataTable::new(&self.table_state).stripe(true).bordered(true))
                .when((self.catalog_loading && !self.versions.is_empty()) || self.busy, |this| {
                    this.child(TopProgress)
                })
                .into_any_element()
        };

        SectionCard::new("mysql-list")
            .flex_1()
            .min_h_0()
            .title(title_row)
            .trailing(trailing)
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(SPACE_2))
                    .when(show_online, |this| {
                        this.child(
                            h_flex()
                                .gap(px(SPACE_2))
                                .items_center()
                                .child(div().w(px(220.)).child(Input::new(&self.version_query)))
                                .child(caption(format!(
                                    "匹配 {} 个版本 · Windows x64 zip · 可用 SHA-256 时校验",
                                    self.visible_versions(&query).len()
                                ))),
                        )
                    })
                    .when_some(error_banner, |this, banner| this.child(banner))
                    .child(content),
            )
            .into_any_element()
    }

    fn render_family_chips(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.pending.is_some();
        let families = [VersionFamily::V80, VersionFamily::V84, VersionFamily::V9x, VersionFamily::All];
        h_flex()
            .items_center()
            .gap(px(SPACE_1))
            .children(families.into_iter().map(|family| {
                let active = family == self.catalog_family;
                Button::new(format!("mysql-family-{:?}", family))
                    .ghost()
                    .xsmall()
                    .label(family.label())
                    .when(active, |b| b.primary())
                    .disabled(busy || self.catalog_loading)
                    .on_click(cx.listener(move |this, _, _, cx| this.select_family(family, cx)))
                    .into_any_element()
            }))
            .into_any_element()
    }

    fn render_empty(&self, mode: ListViewMode) -> AnyElement {
        match mode {
            ListViewMode::Installed => EmptyState::new("尚未部署 MySQL 实例")
                .description("可从本地 zip 部署，或切换到“在线”加载官方归档版本。")
                .compact()
                .into_any_element(),
            ListViewMode::Online => EmptyState::new("没有可显示的在线版本")
                .description("尝试刷新目录，或调整系列/版本号过滤。")
                .compact()
                .into_any_element(),
            ListViewMode::All => EmptyState::new("没有可显示的 MySQL 版本")
                .description("刷新在线目录或部署一个本地 MySQL 实例。")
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
                            .when(self.busy || self.pending.is_some() || self.row_action.is_some(), |this| {
                                this.child(Spinner::new().xsmall())
                            })
                            .child(div().w(px(6.)).h(px(6.)).rounded_full().bg(status_color))
                            .child(muted(self.status.clone()).color(status_color)),
                    )
                    .right(
                        h_flex()
                            .gap(px(SPACE_2))
                            .child(caption(format!("实例 {}", self.instances.len())))
                            .child(caption(if self.catalog_loaded {
                                format!("在线版本 {}", self.versions.len())
                            } else {
                                "在线版本 未加载".to_string()
                            })),
                    ),
            )
            .into_any_element()
    }
}

impl Render for MysqlPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_view(cx)
    }
}
