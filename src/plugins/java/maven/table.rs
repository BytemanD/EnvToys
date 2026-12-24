//! Maven 单表 DataTable 代理：按视图模式生成「已安装 / 在线」行序列。
//!
//! 与 JDK 同构：主表只保留 版本 / 来源 / 状态 / 操作，
//! MAVEN_HOME、SHA-512、下载地址等长字段放到「详情」弹窗。
//! 「全部」模式下用分组行分隔两段。

use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable, StyledExt as _,
    button::{Button, ButtonVariants},
    h_flex,
    menu::{DropdownMenu, PopupMenuItem},
    spinner::Spinner,
    table::{Column, TableDelegate, TableState},
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Div, Stateful, WeakEntity, Window, div, px};

use crate::components::design::{SPACE_1, StatusBadge, table_row};
use crate::components::typography::{body, caption, section_title};
use crate::plugins::java::jdk::models::size_label;
use crate::plugins::java::maven::models::{MavenInstall, MavenRelease};
use crate::plugins::java::maven::view::MavenPanel;

/// 表格中的一行：分组标题 / 本机安装 / 在线发行。
#[derive(Clone)]
pub(super) enum MavenTableRow {
    Group(String),
    Installed(MavenInstall),
    Online(MavenRelease),
}

impl MavenTableRow {
    pub(super) fn is_group(&self) -> bool {
        matches!(self, Self::Group(_))
    }
}

/// Maven 版本列表的 DataTable 代理。
#[derive(Clone)]
pub struct MavenTableDelegate {
    panel: WeakEntity<MavenPanel>,
}

impl MavenTableDelegate {
    pub fn new(panel: WeakEntity<MavenPanel>) -> Self {
        Self { panel }
    }

    fn render_installed_cell(
        &self,
        row_ix: usize,
        col_ix: usize,
        install: MavenInstall,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> AnyElement {
        let theme = cx.theme();
        let busy = self
            .panel
            .upgrade()
            .is_some_and(|panel| panel.read_with(cx, |panel, _| panel.pending.is_some()));
        let id_default = install.id.clone();
        let id_uninstall = install.id.clone();
        let install_detail = install.clone();
        let weak_default = self.panel.clone();
        let weak_detail = self.panel.clone();
        let weak_uninstall = self.panel.clone();

        match col_ix {
            0 => body(install.display_name()).font_medium().into_any_element(),
            1 => div()
                .child(StatusBadge::new(
                    install.source_label(),
                    if install.managed {
                        theme.accent
                    } else {
                        theme.muted_foreground
                    },
                ))
                .into_any_element(),
            2 => div()
                .child(if install.is_default {
                    StatusBadge::new("默认", theme.success).into_any_element()
                } else {
                    caption("—").into_any_element()
                })
                .into_any_element(),
            _ => h_flex()
                .items_center()
                .gap(px(SPACE_1))
                .when(!install.is_default, |this| {
                    this.child(
                        Button::new(("maven-set-default", row_ix))
                            .outline()
                            .xsmall()
                            .label("设为默认")
                            .disabled(busy)
                            .on_click(move |_event, _window, cx| {
                                if let Some(panel) = weak_default.upgrade() {
                                    let _ = panel.update(cx, |panel, cx| {
                                        panel.set_default(&id_default, cx);
                                    });
                                }
                            }),
                    )
                })
                .child(
                    Button::new(("maven-installed-detail", row_ix))
                        .ghost()
                        .xsmall()
                        .label("详情")
                        .on_click(move |_event, window, cx| {
                            if let Some(panel) = weak_detail.upgrade() {
                                let _ = panel.update(cx, |panel, cx| {
                                    panel.open_install_detail(install_detail.clone(), window, cx);
                                });
                            }
                        }),
                )
                .child(
                    Button::new(("maven-more", row_ix))
                        .ghost()
                        .xsmall()
                        .label("⋯")
                        .dropdown_menu(move |menu, _window, _cx| {
                            let weak_uninstall = weak_uninstall.clone();
                            let id_uninstall = id_uninstall.clone();
                            menu.min_w(px(120.)).item(
                                PopupMenuItem::new("卸载")
                                    .danger()
                                    .disabled(busy)
                                    .on_click(move |_event, _window, cx| {
                                        if let Some(panel) = weak_uninstall.upgrade() {
                                            let _ = panel.update(cx, |panel, cx| {
                                                panel.uninstall(&id_uninstall, cx);
                                            });
                                        }
                                    }),
                            )
                        }),
                )
                .into_any_element(),
        }
    }

    fn render_online_cell(
        &self,
        row_ix: usize,
        col_ix: usize,
        release: MavenRelease,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (installing, busy) = self
            .panel
            .upgrade()
            .map(|panel| {
                panel.read_with(cx, |panel, _| {
                    (
                        panel.pending.as_deref() == Some(release.id.as_str()),
                        panel.pending.is_some(),
                    )
                })
            })
            .unwrap_or((false, false));
        let release_install = release.clone();
        let release_detail = release.clone();
        let weak_install = self.panel.clone();
        let weak_detail = self.panel.clone();

        match col_ix {
            0 => body(release.display_name()).font_medium().into_any_element(),
            1 => div()
                .child(StatusBadge::new("Apache 归档", theme.accent))
                .into_any_element(),
            2 => div()
                .child(if installing {
                    StatusBadge::new("安装中", theme.accent).into_any_element()
                } else {
                    caption(format!("{}.x · {}", release.family, size_label(release.size)))
                        .into_any_element()
                })
                .into_any_element(),
            _ => h_flex()
                .items_center()
                .gap(px(SPACE_1))
                .child(
                    Button::new(("maven-install", row_ix))
                        .outline()
                        .xsmall()
                        .label(if installing { "安装中" } else { "安装" })
                        .disabled(busy)
                        .when(installing, |b| b.child(Spinner::new().xsmall()))
                        .on_click(move |_event, _window, cx| {
                            if let Some(panel) = weak_install.upgrade() {
                                let _ = panel.update(cx, |panel, cx| {
                                    panel.install_release(release_install.clone(), cx);
                                });
                            }
                        }),
                )
                .child(
                    Button::new(("maven-release-detail", row_ix))
                        .ghost()
                        .xsmall()
                        .label("详情")
                        .on_click(move |_event, window, cx| {
                            if let Some(panel) = weak_detail.upgrade() {
                                let _ = panel.update(cx, |panel, cx| {
                                    panel.open_release_detail(release_detail.clone(), window, cx);
                                });
                            }
                        }),
                )
                .into_any_element(),
        }
    }
}

impl TableDelegate for MavenTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        4
    }

    fn rows_count(&self, cx: &App) -> usize {
        let Some(panel) = self.panel.upgrade() else {
            return 0;
        };
        panel.read_with(cx, |panel, _| panel.table_rows().len())
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        match col_ix {
            0 => Column::new("version", "版本").width(px(220.)),
            1 => Column::new("source", "来源").width(px(130.)),
            2 => Column::new("status", "状态").width(px(150.)),
            _ => Column::new("actions", "操作")
                .width(px(190.))
                .selectable(false)
                .resizable(false)
                .movable(false),
        }
    }

    fn render_tr(
        &mut self,
        row_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        let group = self
            .panel
            .upgrade()
            .and_then(|panel| {
                panel.read_with(cx, |panel, _| panel.table_rows().get(row_ix).cloned())
            })
            .is_some_and(|row| row.is_group());
        let row = table_row(("maven-row", row_ix), false, cx);
        if group {
            row.bg(cx.theme().group_box)
        } else {
            row
        }
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(panel_entity) = self.panel.upgrade() else {
            return div().into_any_element();
        };
        let Some(row) =
            panel_entity.read_with(cx, |panel, _| panel.table_rows().get(row_ix).cloned())
        else {
            return div().into_any_element();
        };

        match row {
            MavenTableRow::Group(title) => {
                if col_ix == 0 {
                    section_title(title).into_any_element()
                } else {
                    div().into_any_element()
                }
            }
            MavenTableRow::Installed(install) => {
                self.render_installed_cell(row_ix, col_ix, install, window, cx)
            }
            MavenTableRow::Online(release) => {
                self.render_online_cell(row_ix, col_ix, release, window, cx)
            }
        }
    }
}
