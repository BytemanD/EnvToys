//! MySQL 实例列表表格的 DataTable 代理：定义列布局、单元格渲染与按钮点击回调。
//!
//! 通过 `WeakEntity<MysqlPanel>` 回读面板的实例列表与动作状态，
//! 按钮点击时再 `update` 回调到 `MysqlPanel` 的方法。

use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    spinner::Spinner,
    table::{Column, TableDelegate, TableState},
    tag::Tag,
};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, WeakEntity, Window, div, px};

use crate::components::icons;
use crate::plugins::mysql::models::{InstanceAction, ServiceStatus};
use crate::plugins::mysql::view::MysqlPanel;

/// MySQL 实例表格的数据代理。
#[derive(Clone)]
pub struct MysqlTableDelegate {
    panel: WeakEntity<MysqlPanel>,
}

impl MysqlTableDelegate {
    pub fn new(panel: WeakEntity<MysqlPanel>) -> Self {
        Self { panel }
    }
}

impl TableDelegate for MysqlTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        6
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
            2 => Column::new("port", "端口").width(px(70.)),
            3 => Column::new("status", "状态").width(px(100.)),
            4 => Column::new("install_dir", "部署目录").width(px(240.)),
            _ => Column::new("actions", "操作")
                .width(px(220.))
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
                0 => div()
                    .text_xs()
                    .child(instance.version.clone())
                    .into_any_element(),
                1 => div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(instance.service_id.clone())
                    .into_any_element(),
                2 => div()
                    .text_xs()
                    .child(instance.port.to_string())
                    .into_any_element(),
                3 => {
                    let tag = match instance.status {
                        ServiceStatus::Running => icons::icon_running()
                            .text_color(theme.success)
                            .size(px(20.))
                            .into_any_element(),
                        ServiceStatus::Stopped => icons::icon_stopped()
                            .text_color(theme.warning)
                            .size(px(20.))
                            .into_any_element(),
                        ServiceStatus::Starting | ServiceStatus::Stopping => {
                            Tag::custom(theme.accent.opacity(0.15), theme.accent, theme.accent)
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_1()
                                        .child(Spinner::new().xsmall().color(theme.accent))
                                        .child(div().child(instance.status.label())),
                                )
                                .into_any_element()
                        }
                        ServiceStatus::NotInstalled | ServiceStatus::Unknown => {
                            Tag::custom(theme.warning.opacity(0.15), theme.warning, theme.warning)
                                .child(div().child(instance.status.label()))
                                .into_any_element()
                        }
                    };
                    div().child(tag).into_any_element()
                }
                4 => div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(instance.install_dir.clone())
                    .into_any_element(),
                _ => {
                    let weak_start = weak.clone();
                    let weak_stop = weak.clone();
                    let weak_install = weak.clone();
                    let weak_uninstall = weak.clone();
                    let weak_delete = weak.clone();
                    let mut actions = h_flex().flex().items_center().gap_1();
                    if not_installed {
                        // 卸载只移除服务注册，本地目录与配置仍在，可直接重新安装。
                        actions = actions.child(
                            Button::new(("row-install", row_ix))
                                .outline()
                                .xsmall()
                                .label("安装")
                                .disabled(row_action_disabled)
                                .on_click(move |_event, _window, cx| {
                                    if let Some(panel) = weak_install.upgrade() {
                                        let _ = panel.update(cx, |panel, cx| {
                                            panel.run_action(row_ix, InstanceAction::Install, cx);
                                        });
                                    }
                                }),
                        );
                    } else {
                        actions = actions
                            .child(
                                Button::new(("row-start", row_ix))
                                    .ghost()
                                    .xsmall()
                                    .label("启动")
                                    .disabled(start_disabled)
                                    .on_click(move |_event, _window, cx| {
                                        if let Some(panel) = weak_start.upgrade() {
                                            let _ = panel.update(cx, |panel, cx| {
                                                panel.run_action(row_ix, InstanceAction::Start, cx);
                                            });
                                        }
                                    }),
                            )
                            .child(
                                Button::new(("row-stop", row_ix))
                                    .ghost()
                                    .xsmall()
                                    .label("关闭")
                                    .disabled(stop_disabled)
                                    .on_click(move |_event, _window, cx| {
                                        if let Some(panel) = weak_stop.upgrade() {
                                            let _ = panel.update(cx, |panel, cx| {
                                                panel.run_action(row_ix, InstanceAction::Stop, cx);
                                            });
                                        }
                                    }),
                            )
                            .child(
                                Button::new(("row-uninstall", row_ix))
                                    .ghost()
                                    .xsmall()
                                    .label("卸载")
                                    .disabled(row_action_disabled)
                                    .on_click(move |_event, _window, cx| {
                                        if let Some(panel) = weak_uninstall.upgrade() {
                                            let _ = panel.update(cx, |panel, cx| {
                                                panel.run_action(
                                                    row_ix,
                                                    InstanceAction::Uninstall,
                                                    cx,
                                                );
                                            });
                                        }
                                    }),
                            );
                    }
                    actions
                        .child(
                            Button::new(("row-delete", row_ix))
                                .danger()
                                .xsmall()
                                .label("删除")
                                .disabled(row_action_disabled)
                                .on_click(move |_event, window, cx| {
                                    if let Some(panel) = weak_delete.upgrade() {
                                        let _ = panel.update(cx, |panel, cx| {
                                            panel.open_delete_dialog(row_ix, window, cx);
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
