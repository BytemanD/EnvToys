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
use crate::components::icons;
use crate::components::typography::{body, caption, muted};
use crate::plugins::mysql::feed;
use crate::plugins::mysql::models::{InstanceAction, MysqlInstance, ServiceStatus};
use crate::plugins::mysql::view::MysqlPanel;

/// 合并后的一行：一个在线版本（可选）+ 与之匹配的本机实例（0..n）。
#[derive(Clone)]
pub(crate) struct MysqlVersionRow {
    pub version: String,
    pub release: Option<String>,
    pub installs: Vec<MysqlInstance>,
}

impl MysqlVersionRow {
    pub fn archive_name(&self) -> String {
        feed::archive_name(&self.version)
    }

    fn source_label(&self) -> String {
        if self.release.is_some() {
            return "官方归档".to_string();
        }
        if let Some(inst) = self.installs.first() {
            let canonical = feed::archive_name(&self.version);
            if inst.source_zip.eq_ignore_ascii_case(&canonical) {
                return "官方归档".to_string();
            }
            return "本地压缩包".to_string();
        }
        "官方归档".to_string()
    }
}

/// MySQL 版本/实例列表的 DataTable 代理。
#[derive(Clone)]
pub struct MysqlTableDelegate {
    panel: WeakEntity<MysqlPanel>,
}

impl MysqlTableDelegate {
    pub fn new(panel: WeakEntity<MysqlPanel>) -> Self {
        Self { panel }
    }

    fn render_status(
        &self,
        row: &MysqlVersionRow,
        deploying: bool,
        theme: &gpui_kit::component::theme::Theme,
    ) -> AnyElement {
        if deploying {
            return StatusBadge::new("部署中", theme.accent).spinner(true).into_any_element();
        }
        if row.installs.is_empty() {
            return caption("可安装").into_any_element();
        }

        let running = row.installs.iter().any(|i| i.status == ServiceStatus::Running);
        let stopped = row.installs.iter().any(|i| {
            matches!(
                i.status,
                ServiceStatus::Stopped | ServiceStatus::Unknown | ServiceStatus::NotInstalled
            )
        });
        let copies = row.installs.len();
        h_flex()
            .items_center()
            .gap(px(SPACE_1))
            .when(running, |this| this.child(StatusBadge::new("运行中", theme.success)))
            .when(stopped && !running, |this| {
                this.child(StatusBadge::new("已停止", theme.warning))
            })
            .when(copies > 1, |this| {
                this.child(StatusBadge::new(format!("{} 份", copies), theme.muted_foreground))
            })
            .into_any_element()
    }

    fn render_actions(
        &self,
        row_ix: usize,
        row: MysqlVersionRow,
        cx: &mut Context<TableState<Self>>,
    ) -> AnyElement {
        let busy = self
            .panel
            .upgrade()
            .is_some_and(|panel| panel.read_with(cx, |panel, _| panel.pending.is_some()));
        let deploying = row.release.as_ref().is_some_and(|version| {
            self.panel.upgrade().is_some_and(|panel| {
                panel.read_with(cx, |panel, _| {
                    panel.pending.as_deref() == Some(format!("online:{version}").as_str())
                })
            })
        });
        let weak_detail = self.panel.clone();
        let row_for_detail = row.clone();
        let detail_button = Button::new(("mysql-detail", row_ix))
            .ghost()
            .xsmall()
            .label("详情")
            .on_click(move |_event, window, cx| {
                if let Some(panel) = weak_detail.upgrade() {
                    let row = row_for_detail.clone();
                    let _ = panel.update(cx, |panel, cx| {
                        panel.open_version_detail(row, window, cx);
                    });
                }
            });

        if row.installs.is_empty() {
            if let Some(version) = row.release.clone() {
                let weak_install = self.panel.clone();
                return h_flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .child(
                        Button::new(("mysql-install", row_ix))
                            .outline()
                            .xsmall()
                            .label(if deploying { "部署中" } else { "下载并部署" })
                            .disabled(busy)
                            .loading(deploying)
                            .on_click(move |_event, window, cx| {
                                if let Some(panel) = weak_install.upgrade() {
                                    let _ = panel.update(cx, |panel, cx| {
                                        panel.open_online_deploy_dialog(version.clone(), window, cx);
                                    });
                                }
                            }),
                    )
                    .child(detail_button)
                    .into_any_element();
            }
        }

        let mut actions = h_flex().items_center().gap(px(SPACE_1));
        if row.installs.len() == 1 {
            let install = row.installs[0].clone();
            let weak = self.panel.clone();
            let install_main = install.clone();
            let row_busy = self.panel.upgrade().is_some_and(|panel| {
                panel.read_with(cx, |panel, _| {
                    panel
                        .row_action
                        .as_ref()
                        .is_some_and(|(id, _)| id == &install_main.service_id)
                })
            });
            let main_action = main_action_button(row_ix, &install, row_busy, weak.clone());
            actions = actions
                .child(main_action)
                .child(detail_button)
                .child(more_menu(row_ix, &install, row_busy, weak));
        } else {
            let weak_menu = self.panel.clone();
            let copies = row.installs.clone();
            actions = actions.child(detail_button).child(
                Button::new(("mysql-more-copies", row_ix))
                    .ghost()
                    .xsmall()
                    .label("⋯")
                    .dropdown_menu(move |menu, _window, _cx| {
                        let weak = weak_menu.clone();
                        let copies = copies.clone();
                        let mut menu = menu.min_w(px(320.));
                        for copy in copies {
                            let sid = copy.service_id.clone();
                            let port = copy.port;
                            let row_busy = false;
                            let weak_start = weak.clone();
                            let sid_start = sid.clone();
                            let weak_stop = weak.clone();
                            let sid_stop = sid.clone();
                            let weak_log = weak.clone();
                            let sid_log = sid.clone();
                            let weak_uninstall = weak.clone();
                            let sid_uninstall = sid.clone();
                            let weak_delete = weak.clone();
                            let sid_delete = sid.clone();
                            let status = copy.status;
                            let title = format!("{sid}  :{port}");
                            menu = menu.item(
                                PopupMenuItem::new(format!("日志：{title}")).on_click(
                                    move |_event, window, cx| {
                                        if let Some(panel) = weak_log.upgrade() {
                                            let _ = panel.update(cx, |panel, cx| {
                                                panel.open_service_log_by_id(&sid_log, window, cx);
                                            });
                                        }
                                    },
                                ),
                            );
                            if status == ServiceStatus::NotInstalled {
                                menu = menu.item(
                                    PopupMenuItem::new(format!("安装：{title}")).on_click(
                                        move |_event, window, cx| {
                                            if let Some(panel) = weak_start.upgrade() {
                                                let _ = panel.update(cx, |panel, cx| {
                                                    panel.run_action_by_id(
                                                        &sid_start,
                                                        InstanceAction::Install,
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            }
                                        },
                                    ),
                                );
                            } else if matches!(
                                status,
                                ServiceStatus::Running
                                    | ServiceStatus::Starting
                                    | ServiceStatus::Stopping
                            ) {
                                menu = menu.item(
                                    PopupMenuItem::new(format!("关闭：{title}"))
                                        .disabled(stop_disabled(row_busy, status))
                                        .on_click(move |_event, window, cx| {
                                            if let Some(panel) = weak_stop.upgrade() {
                                                let _ = panel.update(cx, |panel, cx| {
                                                    panel.run_action_by_id(
                                                        &sid_stop,
                                                        InstanceAction::Stop,
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            }
                                        }),
                                );
                            } else {
                                menu = menu.item(
                                    PopupMenuItem::new(format!("启动：{title}"))
                                        .disabled(start_disabled(row_busy, status))
                                        .on_click(move |_event, window, cx| {
                                            if let Some(panel) = weak_start.upgrade() {
                                                let _ = panel.update(cx, |panel, cx| {
                                                    panel.run_action_by_id(
                                                        &sid_start,
                                                        InstanceAction::Start,
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            }
                                        }),
                                );
                            }
                            if status != ServiceStatus::NotInstalled {
                                menu = menu.item(
                                    PopupMenuItem::new(format!("卸载：{title}"))
                                        .disabled(row_action_disabled(row_busy, status))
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
                            menu = menu.item(
                                PopupMenuItem::new(format!("删除：{title}"))
                                    .danger()
                                    .disabled(row_action_disabled(row_busy, status))
                                    .on_click(move |_event, window, cx| {
                                        if let Some(panel) = weak_delete.upgrade() {
                                            let _ = panel.update(cx, |panel, cx| {
                                                panel.open_delete_dialog_by_id(&sid_delete, window, cx);
                                            });
                                        }
                                    }),
                            );
                        }
                        menu
                    }),
            );
        }

        actions.into_any_element()
    }
}

fn main_action_button(
    row_ix: usize,
    install: &MysqlInstance,
    row_busy: bool,
    weak: WeakEntity<MysqlPanel>,
) -> Button {
    let sid = install.service_id.clone();
    let status = install.status;
    let not_installed = status == ServiceStatus::NotInstalled;
    let running = matches!(
        status,
        ServiceStatus::Running | ServiceStatus::Starting | ServiceStatus::Stopping
    );
    if not_installed {
        Button::new(("mysql-row-install", row_ix))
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
    } else if running {
        Button::new(("mysql-row-stop", row_ix))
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
        Button::new(("mysql-row-start", row_ix))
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
    install: &MysqlInstance,
    row_busy: bool,
    weak: WeakEntity<MysqlPanel>,
) -> AnyElement {
    let sid = install.service_id.clone();
    let status = install.status;
    let not_installed = status == ServiceStatus::NotInstalled;
    Button::new(("mysql-row-more", row_ix))
        .ghost()
        .xsmall()
        .label("⋯")
        .dropdown_menu(move |menu, _window, _cx| {
            let weak_log = weak.clone();
            let weak_uninstall = weak.clone();
            let weak_delete = weak.clone();
            let sid_log = sid.clone();
            let sid_uninstall = sid.clone();
            let sid_delete = sid.clone();
            let mut menu = menu.min_w(px(140.));
            menu = menu.item(
                PopupMenuItem::new("查看日志").on_click(move |_event, window, cx| {
                    if let Some(panel) = weak_log.upgrade() {
                        let _ = panel.update(cx, |panel, cx| {
                            panel.open_service_log_by_id(&sid_log, window, cx);
                        });
                    }
                }),
            );
            if !not_installed {
                menu = menu.item(
                    PopupMenuItem::new("卸载")
                        .disabled(row_action_disabled(row_busy, status))
                        .on_click(move |_event, window, cx| {
                            if let Some(panel) = weak_uninstall.upgrade() {
                                let _ = panel.update(cx, |panel, cx| {
                                    panel.run_action_by_id(&sid_uninstall, InstanceAction::Uninstall, window, cx);
                                });
                            }
                        }),
                );
            }
            menu.item(
                PopupMenuItem::new("删除")
                    .danger()
                    .disabled(row_action_disabled(row_busy, status))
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

impl TableDelegate for MysqlTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        4
    }

    fn rows_count(&self, cx: &App) -> usize {
        let Some(panel) = self.panel.upgrade() else {
            return 0;
        };
        panel.read_with(cx, |panel, app| {
            let query = panel.version_query.read(app).value().trim().to_string();
            panel.cached_version_rows(&query).len()
        })
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        match col_ix {
            0 => Column::new("version", "版本").width(px(220.)),
            1 => Column::new("source", "来源").width(px(120.)),
            2 => Column::new("status", "状态").width(px(150.)),
            _ => Column::new("actions", "操作")
                .width(px(220.))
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
        table_row(("mysql-row", row_ix), false, cx)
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
        let Some(row) = panel_entity.read_with(cx, |panel, app| {
            let query = panel.version_query.read(app).value().trim().to_string();
            panel.cached_version_rows(&query).get(row_ix).cloned()
        }) else {
            return div().into_any_element();
        };

        match col_ix {
            0 => {
                let installed = !row.installs.is_empty();
                let mut meta = Vec::new();
                if row.installs.len() == 1 {
                    let inst = &row.installs[0];
                    meta.push(format!("{}  :{}", inst.service_id, inst.port));
                } else if row.installs.len() > 1 {
                    meta.push(format!("{} 个实例", row.installs.len()));
                }
                h_flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .child(body(format!("MySQL {}", row.version)).font_medium())
                    .when(installed, |this| {
                        this.child(icons::icon_installed_check().text_color(cx.theme().success))
                    })
                    .when(!meta.is_empty(), |this| this.child(muted(meta.join(" · ")).truncate()))
                    .into_any_element()
            }
            1 => {
                let theme = cx.theme();
                div()
                    .child(StatusBadge::new(
                        row.source_label(),
                        if row.release.is_some() {
                            theme.accent
                        } else {
                            theme.muted_foreground
                        },
                    ))
                    .into_any_element()
            }
            2 => {
                let deploying = row.release.as_ref().is_some_and(|version| {
                    self.panel.upgrade().is_some_and(|panel| {
                        panel.read_with(cx, |panel, _| {
                            panel.pending.as_deref()
                                == Some(format!("online:{version}").as_str())
                        })
                    })
                });
                self.render_status(&row, deploying, cx.theme())
            }
            _ => self.render_actions(row_ix, row, cx),
        }
    }
}

pub fn start_disabled(row_busy: bool, status: ServiceStatus) -> bool {
    row_busy
        || matches!(
            status,
            ServiceStatus::Running | ServiceStatus::Starting | ServiceStatus::Stopping
        )
}

pub fn stop_disabled(row_busy: bool, status: ServiceStatus) -> bool {
    row_busy
        || matches!(
            status,
            ServiceStatus::Stopped | ServiceStatus::Starting | ServiceStatus::Stopping
        )
}

pub fn row_action_disabled(row_busy: bool, status: ServiceStatus) -> bool {
    row_busy || matches!(status, ServiceStatus::Starting | ServiceStatus::Stopping)
}
