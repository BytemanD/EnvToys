//! Pip 已安装包列表表格的 DataTable 代理：定义列布局、单元格渲染与按钮点击回调。
//!
//! 通过 `WeakEntity<PipPanel>` 回读面板的包列表与动作状态，
//! 按钮点击时再 `update` 回调到 `PipPanel` 的方法。

use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    spinner::Spinner,
    table::{Column, TableDelegate, TableState},
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, WeakEntity, Window, div, px};

use crate::plugins::pip::models::PackageRow;
use crate::plugins::pip::view::PipPanel;

/// Pip 已安装包列表的数据代理。
#[derive(Clone)]
pub struct PackageTableDelegate {
    panel: WeakEntity<PipPanel>,
}

impl PackageTableDelegate {
    pub fn new(panel: WeakEntity<PipPanel>) -> Self {
        Self { panel }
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
        panel_entity.read_with(cx, |panel, _| panel.packages.len())
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        match col_ix {
            0 => Column::new("name", "名称").width(px(220.)),
            1 => Column::new("version", "版本").width(px(90.)),
            2 => Column::new("latest", "最新版本").width(px(100.)),
            3 => Column::new("location", "位置").width(px(200.)),
            4 => Column::new("status", "状态").width(px(80.)),
            _ => Column::new("actions", "操作")
                .width(px(130.))
                .selectable(false)
                .resizable(false)
                .movable(false),
        }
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
            let Some(pkg) = panel.packages.get(row_ix) else {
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
            let row_busy = upgrading_row || uninstalling_row || panel.busy;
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
                    .text_sm()
                    .child(pkg.name.clone())
                    .into_any_element(),
                1 => div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(pkg.version.clone())
                    .into_any_element(),
                2 => div().text_xs().child(latest).into_any_element(),
                3 => div()
                    .flex_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(location)
                    .into_any_element(),
                4 => {
                    let cell = match row_status {
                        Some(text) => div()
                            .text_xs()
                            .text_color(theme.accent)
                            .child(text)
                            .into_any_element(),
                        None => render_pkg_status(pkg, panel.outdated_busy, theme),
                    };
                    div().child(cell).into_any_element()
                }
                _ => {
                    let weak_upgrade = weak.clone();
                    let weak_detail = weak.clone();
                    h_flex()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            Button::new(("row-upgrade", row_ix))
                                .ghost()
                                .xsmall()
                                .label(if upgrading_row { "升级中" } else { "升级" })
                                .disabled(!upgradable || row_busy)
                                .when(row_busy, |this| {
                                    this.child(Spinner::new().small().color(theme.accent))
                                })
                                .on_click(move |_event, _window, cx| {
                                    if let Some(panel) = weak_upgrade.upgrade() {
                                        let _ = panel.update(cx, |panel, cx| {
                                            panel.upgrade_package_at(row_ix, cx);
                                        });
                                    }
                                }),
                        )
                        .child(
                            Button::new(("row-detail", row_ix))
                                .ghost()
                                .xsmall()
                                .label("详情")
                                .disabled(row_busy)
                                .on_click(move |_event, window, cx| {
                                    if let Some(panel) = weak_detail.upgrade() {
                                        let _ = panel.update(cx, |panel, cx| {
                                            panel.open_detail_at(window, row_ix, cx);
                                        });
                                    }
                                }),
                        )
                        .into_any_element()
                }
            }
        })
    }
}

/// 渲染包状态单元格（可升级 / 核对中 / 最新）。
fn render_pkg_status(pkg: &PackageRow, outdated_busy: bool, theme: &gpui_kit::component::theme::Theme) -> AnyElement {
    let upgradable = pkg.upgradable();
    if upgradable {
        h_flex()
            .items_center()
            .gap_1()
            .text_xs()
            .text_color(theme.warning)
            .child(div().w_2().h_2().rounded_full().bg(theme.warning))
            .child("可升级")
            .into_any_element()
    } else if pkg.latest_version.is_none() && outdated_busy {
        div()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child("核对中…")
            .into_any_element()
    } else {
        div()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child("最新")
            .into_any_element()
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
