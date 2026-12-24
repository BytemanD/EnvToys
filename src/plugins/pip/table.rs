//! Pip 已安装包列表表格的 DataTable 代理：定义列布局、单元格渲染与按钮点击回调。
//!
//! 通过 `WeakEntity<PipPanel>` 回读面板的包列表与动作状态，
//! 按钮点击时再 `update` 回调到 `PipPanel` 的方法。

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

use crate::components::design::{
    SPACE_1, SharedRowSelection, StatusBadge, TEXT_SM, TEXT_XS, table_row, tabular_nums,
};
use crate::plugins::pip::models::PackageRow;
use crate::plugins::pip::view::PipPanel;

/// Pip 已安装包列表的数据代理。
#[derive(Clone)]
pub struct PackageTableDelegate {
    panel: WeakEntity<PipPanel>,
    /// 选中行号（可见列表下标），由面板在 `TableEvent` 回调中写入。
    selection: SharedRowSelection,
}

impl PackageTableDelegate {
    pub fn new(panel: WeakEntity<PipPanel>, selection: SharedRowSelection) -> Self {
        Self { panel, selection }
    }
}

impl TableDelegate for PackageTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        6
    }

    fn rows_count(&self, cx: &App) -> usize {
        let Some(panel_entity) = self.panel.upgrade() else {
            return 0;
        };
        panel_entity.read_with(cx, |panel, app| panel.filtered_package_indices(app).len())
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        match col_ix {
            0 => Column::new("name", "名称").width(px(220.)),
            1 => Column::new("version", "版本").width(px(90.)),
            2 => Column::new("latest", "最新版本").width(px(100.)),
            3 => Column::new("location", "位置").width(px(200.)),
            4 => Column::new("status", "状态").width(px(96.)),
            _ => Column::new("actions", "操作")
                .width(px(110.))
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
        table_row(("row", row_ix), self.selection.get() == Some(row_ix), cx)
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
            let Some(pkg_ix) = panel.filtered_package_indices(app).get(row_ix).copied() else {
                return div().into_any_element();
            };
            let Some(pkg) = panel.packages.get(pkg_ix) else {
                return div().into_any_element();
            };
            let upgradable = pkg.upgradable();
            let latest = pkg.latest_version.clone().unwrap_or_else(|| "—".into());
            let location = pkg.location.clone().unwrap_or_else(|| "—".into());

            let upgrading_row = panel
                .upgrading
                .as_deref()
                .map(|name| same_path(name, &pkg.name))
                .unwrap_or(false);
            let uninstalling_row = panel
                .installing
                .as_deref()
                .map(|name| same_path(name, &pkg.name))
                .unwrap_or(false);
            let row_busy = upgrading_row || uninstalling_row;
            let row_status = if upgrading_row {
                Some("升级中")
            } else if uninstalling_row {
                Some("卸载中")
            } else {
                None
            };

            let weak = self.panel.clone();

            match col_ix {
                0 => div()
                    .text_size(px(TEXT_SM))
                    .font_medium()
                    .child(pkg.name.clone())
                    .into_any_element(),
                1 => div()
                    .text_size(px(TEXT_SM))
                    .text_color(theme.muted_foreground)
                    .font_features(tabular_nums())
                    .child(pkg.version.clone())
                    .into_any_element(),
                2 => div()
                    .text_size(px(TEXT_SM))
                    .font_features(tabular_nums())
                    .child(latest)
                    .into_any_element(),
                3 => div()
                    .flex_1()
                    .text_size(px(TEXT_XS))
                    .text_color(theme.muted_foreground)
                    .child(location)
                    .into_any_element(),
                4 => {
                    let cell = match row_status {
                        Some(text) => {
                            StatusBadge::new(text, theme.accent).into_any_element()
                        }
                        None => render_pkg_status(pkg, panel.outdated_busy, theme),
                    };
                    div().child(cell).into_any_element()
                }
                _ => {
                    let weak_upgrade = weak.clone();
                    let weak_more = weak.clone();
                    h_flex()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_1))
                        .child(
                            Button::new(("row-upgrade", row_ix))
                                .outline()
                                .xsmall()
                                .label(if upgrading_row { "升级中" } else { "升级" })
                                .disabled(!upgradable || row_busy)
                                .when(upgrading_row, |this| {
                                    this.child(Spinner::new().small().color(theme.accent))
                                })
                                .on_click(move |_event, window, cx| {
                                    if let Some(panel) = weak_upgrade.upgrade() {
                                        let _ = panel.update(cx, |panel, cx| {
                                            panel.open_upgrade_dialog_at(window, pkg_ix, cx);
                                        });
                                    }
                                }),
                        )
                        .child(
                            Button::new(("row-more", row_ix))
                                .ghost()
                                .xsmall()
                                .label("⋯")
                                .dropdown_menu(move |menu, _window, _cx| {
                                    let weak_detail = weak_more.clone();
                                    menu.min_w(px(120.)).item(
                                        PopupMenuItem::new("详情")
                                            .disabled(row_busy)
                                            .on_click(move |_event, window, cx| {
                                                if let Some(panel) = weak_detail.upgrade() {
                                                    let _ = panel.update(cx, |panel, cx| {
                                                        panel.open_detail_at(window, pkg_ix, cx);
                                                    });
                                                }
                                            }),
                                    )
                                }),
                        )
                        .into_any_element()
                }
            }
        })
    }
}

/// 渲染包状态单元格（可升级 / 核对中 / 最新）。
fn render_pkg_status(
    pkg: &PackageRow,
    outdated_busy: bool,
    theme: &gpui_kit::component::theme::Theme,
) -> AnyElement {
    if pkg.upgradable() {
        StatusBadge::new("可升级", theme.warning).into_any_element()
    } else if pkg.latest_version.is_none() && outdated_busy {
        StatusBadge::new("核对中", theme.accent)
            .spinner(true)
            .into_any_element()
    } else {
        StatusBadge::new("最新", theme.muted_foreground).into_any_element()
    }
}

/// 比较两个包名是否指向同一个包（Windows 不区分大小写）。
pub fn same_path(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}
