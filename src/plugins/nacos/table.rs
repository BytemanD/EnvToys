//! Nacos 实例列表表格的 DataTable 代理：定义列布局、单元格渲染与按钮点击回调。
//!
//! 通过 `WeakEntity<NacosPanel>` 回读面板的实例列表与动作状态，
//! 按钮点击时再 `update` 回调到 `NacosPanel` 的方法。

use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable, StyledExt as _,
    button::{Button, ButtonVariants},
    h_flex,
    menu::{DropdownMenu, PopupMenuItem},
    table::{Column, TableDelegate, TableState},
};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Div, Stateful, WeakEntity, Window, div, px};

use crate::components::design::{SharedRowSelection, StatusBadge, table_row};
use crate::components::typography::{body, muted};
use crate::plugins::nacos::models::{InstanceAction, ServiceStatus};
use crate::plugins::nacos::view::NacosPanel;

/// Nacos 实例表格的数据代理。
#[derive(Clone)]
pub struct NacosTableDelegate {
    panel: WeakEntity<NacosPanel>,
    /// 选中行号，由面板在 `TableEvent` 回调中写入。
    selection: SharedRowSelection,
}

impl NacosTableDelegate {
    pub fn new(panel: WeakEntity<NacosPanel>, selection: SharedRowSelection) -> Self {
        Self { panel, selection }
    }
}

impl TableDelegate for NacosTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        5
    }

    fn rows_count(&self, cx: &App) -> usize {
        let Some(panel_entity) = self.panel.upgrade() else {
            return 0;
        };
        panel_entity.read_with(cx, |panel, _| panel.instances.len())
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        match col_ix {
            0 => Column::new("version", "版本").width(px(110.)),
            1 => Column::new("service_id", "服务 id").width(px(160.)),
            2 => Column::new("status", "状态").width(px(100.)),
            3 => Column::new("install_dir", "部署目录").width(px(260.)),
            _ => Column::new("actions", "操作")
                .width(px(150.))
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
            let Some(instance) = panel.instances.get(row_ix) else {
                return div().into_any_element();
            };
            let row_busy = panel
                .row_action
                .as_ref()
                .is_some_and(|(id, _)| id == &instance.service_id);

            let start_disabled = start_disabled(row_busy, instance.status);
            let stop_disabled = stop_disabled(row_busy, instance.status);
            let row_action_disabled = row_action_disabled(row_busy, instance.status);
            let not_installed = instance.status == ServiceStatus::NotInstalled;

            let weak = self.panel.clone();

            match col_ix {
                0 => body(instance.version.clone())
                    .font_medium()
                    .tabular()
                    .into_any_element(),
                1 => muted(instance.service_id.clone())
                    .truncate()
                    .into_any_element(),
                2 => {
                    let badge = match instance.status {
                        ServiceStatus::Running => {
                            StatusBadge::new(instance.status.label(), theme.success)
                        }
                        ServiceStatus::Stopped => {
                            StatusBadge::new(instance.status.label(), theme.warning)
                        }
                        ServiceStatus::Starting | ServiceStatus::Stopping => {
                            StatusBadge::new(instance.status.label(), theme.accent).spinner(true)
                        }
                        ServiceStatus::NotInstalled => {
                            StatusBadge::new(instance.status.label(), theme.muted_foreground)
                        }
                        ServiceStatus::Unknown => {
                            StatusBadge::new(instance.status.label(), theme.warning)
                        }
                    };
                    div().child(badge).into_any_element()
                }
                3 => muted(instance.install_dir.clone())
                    .truncate()
                    .into_any_element(),
                _ => {
                    let weak_main = weak.clone();
                    let weak_more = weak.clone();
                    let sid_log = instance.service_id.clone();
                    let running = matches!(
                        instance.status,
                        ServiceStatus::Running
                            | ServiceStatus::Starting
                            | ServiceStatus::Stopping
                    );
                    // 主操作：未安装→安装；运行中→关闭；其余→启动。
                    let main_action = if not_installed {
                        Button::new(("row-install", row_ix))
                            .primary()
                            .xsmall()
                            .label("安装")
                            .disabled(row_action_disabled)
                            .on_click(move |_event, window, cx| {
                                if let Some(panel) = weak_main.upgrade() {
                                    let _ = panel.update(cx, |panel, cx| {
                                        panel.run_action(row_ix, InstanceAction::Install, window, cx);
                                    });
                                }
                            })
                    } else if running {
                        Button::new(("row-stop", row_ix))
                            .outline()
                            .xsmall()
                            .label("关闭")
                            .disabled(stop_disabled)
                            .on_click(move |_event, window, cx| {
                                if let Some(panel) = weak_main.upgrade() {
                                    let _ = panel.update(cx, |panel, cx| {
                                        panel.run_action(row_ix, InstanceAction::Stop, window, cx);
                                    });
                                }
                            })
                    } else {
                        Button::new(("row-start", row_ix))
                            .outline()
                            .xsmall()
                            .label("启动")
                            .disabled(start_disabled)
                            .on_click(move |_event, window, cx| {
                                if let Some(panel) = weak_main.upgrade() {
                                    let _ = panel.update(cx, |panel, cx| {
                                        panel.run_action(row_ix, InstanceAction::Start, window, cx);
                                    });
                                }
                            })
                    };

                    let more_menu = Button::new(("row-more", row_ix))
                        .ghost()
                        .xsmall()
                        .label("⋯")
                        .dropdown_menu(move |menu, _window, _cx| {
                            let weak_log = weak_more.clone();
                            let weak_uninstall = weak_more.clone();
                            let weak_delete = weak_more.clone();
                            let log_sid = sid_log.clone();
                            let mut menu = menu.min_w(px(120.));
                            menu = menu.item(
                                PopupMenuItem::new("查看日志").on_click(move |_event, window, cx| {
                                    if let Some(panel) = weak_log.upgrade() {
                                        let _ = panel.update(cx, |panel, cx| {
                                            panel.open_service_log(&log_sid, window, cx);
                                        });
                                    }
                                }),
                            );
                            if !not_installed {
                                menu = menu.item(
                                    PopupMenuItem::new("卸载")
                                        .disabled(row_action_disabled)
                                        .on_click(move |_event, window, cx| {
                                            if let Some(panel) = weak_uninstall.upgrade() {
                                                let _ = panel.update(cx, |panel, cx| {
                                                    panel.run_action(
                                                        row_ix,
                                                        InstanceAction::Uninstall,
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            }
                                        }),
                                );
                            }
                            menu.item(
                                PopupMenuItem::new("删除")
                                    .danger()
                                    .disabled(row_action_disabled)
                                    .on_click(move |_event, window, cx| {
                                        if let Some(panel) = weak_delete.upgrade() {
                                            let _ = panel.update(cx, |panel, cx| {
                                                panel.open_delete_dialog(row_ix, window, cx);
                                            });
                                        }
                                    }),
                            )
                        });

                    h_flex()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(main_action)
                        .child(more_menu)
                        .into_any_element()
                }
            }
        })
    }
}

/// 启动按钮禁用：本行进行中，或服务已运行 / 处于启停过渡态。
pub fn start_disabled(row_busy: bool, status: ServiceStatus) -> bool {
    row_busy
        || matches!(
            status,
            ServiceStatus::Running | ServiceStatus::Starting | ServiceStatus::Stopping
        )
}

/// 关闭按钮禁用：本行进行中，或服务已停止 / 处于启停过渡态。
pub fn stop_disabled(row_busy: bool, status: ServiceStatus) -> bool {
    row_busy
        || matches!(
            status,
            ServiceStatus::Stopped | ServiceStatus::Starting | ServiceStatus::Stopping
        )
}

/// 卸载 / 删除按钮禁用：本行进行中，或处于启停过渡态。
pub fn row_action_disabled(row_busy: bool, status: ServiceStatus) -> bool {
    row_busy || matches!(status, ServiceStatus::Starting | ServiceStatus::Stopping)
}
