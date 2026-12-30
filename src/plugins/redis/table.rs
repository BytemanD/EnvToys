use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable, StyledExt as _,
    button::{Button, ButtonVariants},
    h_flex,
    menu::{DropdownMenu, PopupMenuItem},
    table::{Column, TableDelegate, TableState},
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Div, Stateful, WeakEntity, Window, div, px};

use crate::components::design::{SPACE_1, StatusBadge, table_row};
use crate::components::typography::{body, caption};
use crate::plugins::redis::models::{InstanceAction, RedisInstance, ServiceStatus};
use crate::plugins::redis::view::RedisPanel;

/// Redis 实例列表的 DataTable 代理。
#[derive(Clone)]
pub struct RedisTableDelegate {
    panel: WeakEntity<RedisPanel>,
}

impl RedisTableDelegate {
    pub fn new(panel: WeakEntity<RedisPanel>) -> Self {
        Self { panel }
    }

    fn render_status(
        &self,
        instance: &RedisInstance,
        busy: bool,
        theme: &gpui_kit::component::theme::Theme,
    ) -> AnyElement {
        if busy {
            return StatusBadge::new("处理中", theme.accent).spinner(true).into_any_element();
        }
        let (label, color) = match instance.status {
            ServiceStatus::Running => ("运行中", theme.success),
            ServiceStatus::Starting => ("启动中", theme.accent),
            ServiceStatus::Stopping => ("关闭中", theme.accent),
            ServiceStatus::Stopped => ("已停止", theme.warning),
            ServiceStatus::NotInstalled => ("未安装", theme.muted_foreground),
            ServiceStatus::Unknown => ("未知", theme.danger),
        };
        StatusBadge::new(label, color).into_any_element()
    }

    fn render_actions(
        &self,
        row_ix: usize,
        inst: &RedisInstance,
        cx: &mut Context<TableState<Self>>,
    ) -> AnyElement {
        let weak = self.panel.clone();
        let panel_busy = self
            .panel
            .upgrade()
            .is_some_and(|panel| panel.read_with(cx, |panel, _| panel.pending.is_some()));
        let row_busy = self.panel.upgrade().is_some_and(|panel| {
            panel.read_with(cx, |panel, _| {
                panel
                    .row_action
                    .as_ref()
                    .is_some_and(|(id, _)| id == &inst.service_id)
            })
        });
        let sid = inst.service_id.clone();

        let detail = Button::new(("redis-detail", row_ix))
            .ghost()
            .xsmall()
            .label("详情")
            .on_click(move |_event, window, cx| {
                if let Some(panel) = weak.upgrade() {
                    let _ = panel.update(cx, |panel, cx| {
                        panel.open_detail_dialog_by_id(&sid, window, cx);
                    });
                }
            });

        let mut actions = h_flex().items_center().gap(px(SPACE_1));
        actions = actions
            .child(main_action_button(row_ix, inst, row_busy, self.panel.clone()))
            .child(detail)
            .child(more_menu(row_ix, inst, row_busy, panel_busy, self.panel.clone()));
        actions.into_any_element()
    }
}

fn main_action_button(
    row_ix: usize,
    inst: &RedisInstance,
    row_busy: bool,
    weak: WeakEntity<RedisPanel>,
) -> Button {
    let sid = inst.service_id.clone();
    let status = inst.status;
    if status == ServiceStatus::NotInstalled {
        Button::new(("redis-row-install", row_ix))
            .outline()
            .xsmall()
            .label("安装")
            .disabled(row_action_disabled(row_busy, status))
            .on_click(move |_event, window, cx| {
                if let Some(panel) = weak.upgrade() {
                    let _ = panel.update(cx, |panel, cx| {
                        panel.run_action_by_id(&sid, InstanceAction::Install, window, cx);
                    });
                }
            })
    } else if matches!(
        status,
        ServiceStatus::Running | ServiceStatus::Starting | ServiceStatus::Stopping
    ) {
        Button::new(("redis-row-stop", row_ix))
            .outline()
            .xsmall()
            .label("关闭")
            .disabled(stop_disabled(row_busy, status))
            .on_click(move |_event, window, cx| {
                if let Some(panel) = weak.upgrade() {
                    let _ = panel.update(cx, |panel, cx| {
                        panel.run_action_by_id(&sid, InstanceAction::Stop, window, cx);
                    });
                }
            })
    } else {
        Button::new(("redis-row-start", row_ix))
            .outline()
            .xsmall()
            .label("启动")
            .disabled(start_disabled(row_busy, status))
            .on_click(move |_event, window, cx| {
                if let Some(panel) = weak.upgrade() {
                    let _ = panel.update(cx, |panel, cx| {
                        panel.run_action_by_id(&sid, InstanceAction::Start, window, cx);
                    });
                }
            })
    }
}

fn more_menu(
    row_ix: usize,
    inst: &RedisInstance,
    row_busy: bool,
    panel_busy: bool,
    weak: WeakEntity<RedisPanel>,
) -> AnyElement {
    let sid = inst.service_id.clone();
    let status = inst.status;
    let disabled = row_busy || panel_busy;
    Button::new(("redis-row-more", row_ix))
        .ghost()
        .xsmall()
        .label("⋯")
        .dropdown_menu(move |menu, _window, _cx| {
            let weak_log = weak.clone();
            let weak_open = weak.clone();
            let weak_uninstall = weak.clone();
            let weak_delete = weak.clone();
            let sid_log = sid.clone();
            let sid_open = sid.clone();
            let sid_uninstall = sid.clone();
            let sid_delete = sid.clone();
            let mut menu = menu.min_w(px(160.));
            menu = menu.item(
                PopupMenuItem::new("服务日志").on_click(move |_event, window, cx| {
                    if let Some(panel) = weak_log.upgrade() {
                        let _ = panel.update(cx, |panel, cx| {
                            panel.open_service_log_by_id(&sid_log, window, cx);
                        });
                    }
                }),
            );
            menu = menu.item(
                PopupMenuItem::new("打开目录").on_click(move |_event, _window, cx| {
                    if let Some(panel) = weak_open.upgrade() {
                        let _ = panel.update(cx, |panel, cx| {
                            panel.open_folder_by_id(&sid_open, cx);
                        });
                    }
                }),
            );
            if status != ServiceStatus::NotInstalled {
                menu = menu.item(
                    PopupMenuItem::new("卸载")
                        .disabled(row_action_disabled(disabled, status))
                        .on_click(move |_event, window, cx| {
                            if let Some(panel) = weak_uninstall.upgrade() {
                                let _ = panel.update(cx, |panel, cx| {
                                    panel.run_action_by_id(
                                        &sid_uninstall,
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
                    .disabled(row_action_disabled(disabled, status))
                    .on_click(move |_event, window, cx| {
                        if let Some(panel) = weak_delete.upgrade() {
                            let _ = panel.update(cx, |panel, cx| {
                                panel.open_delete_dialog_by_id(&sid_delete, window, cx);
                            });
                        }
                    }),
            )
        })
        .into_any_element()
}

impl TableDelegate for RedisTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        4
    }

    fn rows_count(&self, cx: &App) -> usize {
        let Some(panel) = self.panel.upgrade() else {
            return 0;
        };
        panel.read_with(cx, |panel, app| panel.visible_instances(app).len())
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        match col_ix {
            0 => Column::new("version", "版本 / 来源").width(px(260.)),
            1 => Column::new("port", "端口").width(px(90.)),
            2 => Column::new("status", "状态").width(px(130.)),
            _ => Column::new("actions", "操作")
                .width(px(260.))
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
        table_row(("redis-row", row_ix), false, cx)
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
        let Some(inst) = panel_entity.read_with(cx, |panel, app| {
            panel.visible_instances(app).into_iter().nth(row_ix)
        }) else {
            return div().into_any_element();
        };

        match col_ix {
            0 => h_flex()
                .items_center()
                .gap(px(SPACE_1))
                .child(body(format!("Redis {}", inst.version)).font_medium())
                .child(StatusBadge::new(
                    inst.source.short_label(),
                    cx.theme().muted_foreground,
                ))
                .into_any_element(),
            1 => caption(format!(":{}", inst.port)).into_any_element(),
            2 => {
                let busy = self.panel.upgrade().is_some_and(|panel| {
                    panel.read_with(cx, |panel, _| {
                        panel
                            .row_action
                            .as_ref()
                            .is_some_and(|(id, _)| id == &inst.service_id)
                    })
                });
                self.render_status(&inst, busy, cx.theme())
            }
            _ => self.render_actions(row_ix, &inst, cx),
        }
    }
}

fn start_disabled(row_busy: bool, status: ServiceStatus) -> bool {
    row_busy
        || matches!(
            status,
            ServiceStatus::Running | ServiceStatus::Starting | ServiceStatus::Stopping
        )
}

fn stop_disabled(row_busy: bool, status: ServiceStatus) -> bool {
    row_busy
        || matches!(
            status,
            ServiceStatus::Stopped | ServiceStatus::Starting | ServiceStatus::Stopping
        )
}

fn row_action_disabled(row_busy: bool, status: ServiceStatus) -> bool {
    row_busy || matches!(status, ServiceStatus::Starting | ServiceStatus::Stopping)
}
