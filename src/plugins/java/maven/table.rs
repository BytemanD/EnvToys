//! Maven 在线版本与已安装列表的 DataTable 代理：定义列布局、单元格渲染与按钮点击回调。
//!
//! 通过 `WeakEntity<MavenPanel>` 回读面板数据，按钮点击时再 `update` 回调到 `MavenPanel`。

use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable, StyledExt as _,
    button::{Button, ButtonVariants},
    h_flex,
    menu::{DropdownMenu, PopupMenuItem},
    spinner::Spinner,
    table::{Column, TableDelegate, TableState},
};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Div, Stateful, WeakEntity, Window, div, px};

use crate::components::design::{
    SharedRowSelection, StatusBadge, TEXT_BASE, TEXT_SM, TEXT_XS, table_row, tabular_nums,
};
use crate::plugins::java::jdk::models::size_label;
use crate::plugins::java::maven::feed;
use crate::plugins::java::maven::view::MavenPanel;

/// 在线版本表的数据代理。
#[derive(Clone)]
pub struct MavenCatalogTableDelegate {
    panel: WeakEntity<MavenPanel>,
    selection: SharedRowSelection,
}

impl MavenCatalogTableDelegate {
    pub fn new(panel: WeakEntity<MavenPanel>, selection: SharedRowSelection) -> Self {
        Self { panel, selection }
    }
}

impl TableDelegate for MavenCatalogTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        5
    }

    fn rows_count(&self, cx: &App) -> usize {
        let Some(panel) = self.panel.upgrade() else {
            return 0;
        };
        panel.read_with(cx, |panel, _| panel.visible_releases().len())
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        match col_ix {
            0 => Column::new("version", "版本").width(px(170.)),
            1 => Column::new("family", "系列").width(px(70.)),
            2 => Column::new("size", "大小").width(px(80.)),
            3 => Column::new("mirrors", "下载源（按序回退）").width(px(300.)),
            _ => Column::new("actions", "操作")
                .width(px(90.))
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
        table_row(("maven-catalog-row", row_ix), self.selection.get() == Some(row_ix), cx)
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(panel_entity) = self.panel.upgrade() else {
            return div().into_any_element();
        };
        panel_entity.read_with(cx, |panel, app| {
            let theme = app.theme();
            let Some(release) = panel.visible_releases().get(row_ix).cloned() else {
                return div().into_any_element();
            };
            let installing = panel.pending.as_deref() == Some(release.id.as_str());
            let busy = panel.pending.is_some();
            let weak = self.panel.clone();

            match col_ix {
                0 => div()
                    .text_size(px(TEXT_BASE))
                    .font_medium()
                    .child(release.display_name())
                    .into_any_element(),
                1 => div()
                    .text_size(px(TEXT_SM))
                    .font_features(tabular_nums())
                    .child(format!("{}.x", release.family))
                    .into_any_element(),
                2 => div()
                    .text_size(px(TEXT_SM))
                    .font_features(tabular_nums())
                    .child(size_label(release.size))
                    .into_any_element(),
                3 => div()
                    .text_size(px(TEXT_XS))
                    .text_color(theme.muted_foreground)
                    .text_ellipsis()
                    .child(feed::source_priority_label())
                    .into_any_element(),
                _ => div()
                    .child(
                        Button::new(("maven-catalog-install", row_ix))
                            .outline()
                            .xsmall()
                            .label(if installing { "安装中" } else { "安装" })
                            .disabled(busy)
                            .when(installing, |b| b.child(Spinner::new().xsmall()))
                            .on_click(move |_event, _window, cx| {
                                if let Some(panel) = weak.upgrade() {
                                    let _ = panel.update(cx, |panel, cx| {
                                        panel.install_release(release.clone(), cx);
                                    });
                                }
                            }),
                    )
                    .into_any_element(),
            }
        })
    }
}

/// 已安装 / 已导入列表的数据代理。
#[derive(Clone)]
pub struct MavenInstalledTableDelegate {
    panel: WeakEntity<MavenPanel>,
    selection: SharedRowSelection,
}

impl MavenInstalledTableDelegate {
    pub fn new(panel: WeakEntity<MavenPanel>, selection: SharedRowSelection) -> Self {
        Self { panel, selection }
    }
}

impl TableDelegate for MavenInstalledTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        5
    }

    fn rows_count(&self, cx: &App) -> usize {
        let Some(panel) = self.panel.upgrade() else {
            return 0;
        };
        panel.read_with(cx, |panel, _| panel.installs.len())
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        match col_ix {
            0 => Column::new("version", "版本").width(px(160.)),
            1 => Column::new("source", "来源").width(px(110.)),
            2 => Column::new("maven_home", "MAVEN_HOME").width(px(390.)),
            3 => Column::new("default", "默认").width(px(80.)),
            _ => Column::new("actions", "操作")
                .width(px(130.))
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
        table_row(("maven-installed-row", row_ix), self.selection.get() == Some(row_ix), cx)
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(panel_entity) = self.panel.upgrade() else {
            return div().into_any_element();
        };
        panel_entity.read_with(cx, |panel, app| {
            let theme = app.theme();
            let Some(install) = panel.installs.get(row_ix) else {
                return div().into_any_element();
            };
            let busy = panel.pending.is_some();
            let id_default = install.id.clone();
            let id_uninstall = install.id.clone();
            let weak_default = self.panel.clone();
            let weak_uninstall = self.panel.clone();

            match col_ix {
                0 => div()
                    .text_size(px(TEXT_BASE))
                    .font_medium()
                    .child(install.display_name())
                    .into_any_element(),
                1 => div()
                    .child(if install.managed {
                        StatusBadge::new(install.source_label(), theme.accent)
                    } else {
                        StatusBadge::new(install.source_label(), theme.muted_foreground)
                    })
                    .into_any_element(),
                2 => div()
                    .text_size(px(TEXT_SM))
                    .text_color(theme.muted_foreground)
                    .text_ellipsis()
                    .child(install.maven_home.clone())
                    .into_any_element(),
                3 => div()
                    .child(if install.is_default {
                        StatusBadge::new("默认", theme.success).into_any_element()
                    } else {
                        div()
                            .text_size(px(TEXT_XS))
                            .text_color(theme.muted_foreground)
                            .child("—")
                            .into_any_element()
                    })
                    .into_any_element(),
                _ => h_flex()
                    .items_center()
                    .gap(px(4.))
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
        })
    }
}
