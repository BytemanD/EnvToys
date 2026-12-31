//! JDK 单表 DataTable 代理：按「版本」合并在线条目与本机副本。
//!
//! 同一版本的在线发行与安装记录合并为一行，不再区分在线 / 已安装分组；
//! 主表只保留 版本 / 来源 / 状态 / 操作，路径、SHA 等长字段进详情弹窗。
//! 历史遗留的同版本多副本挂在同一行，通过行尾菜单分别管理。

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
use crate::components::typography::body;
use crate::plugins::java::jdk::models::{JdkInstall, JdkRelease};
use crate::plugins::java::jdk::view::JdkPanel;

/// 合并后的一行：一个在线版本（可选）+ 与之匹配的本机副本（0..n）。
#[derive(Clone)]
pub(crate) struct JdkVersionRow {
    pub release: Option<JdkRelease>,
    pub installs: Vec<JdkInstall>,
}

impl JdkVersionRow {
    /// 排序 / 展示用版本字符串。
    pub fn sort_version(&self) -> String {
        if let Some(release) = &self.release {
            release.version.clone()
        } else {
            self.installs
                .first()
                .map(|install| install.version.clone())
                .unwrap_or_default()
        }
    }

    fn display_name(&self) -> String {
        if let Some(release) = &self.release {
            release.display_name()
        } else if let Some(install) = self.installs.first() {
            install.display_name()
        } else {
            "未知版本".to_string()
        }
    }

    fn vendor(&self) -> String {
        if let Some(release) = &self.release {
            release.vendor.clone()
        } else {
            self.installs
                .first()
                .map(|install| install.vendor.clone())
                .unwrap_or_else(|| "本机".to_string())
        }
    }
}

/// JDK 版本列表的 DataTable 代理。
#[derive(Clone)]
pub struct JdkTableDelegate {
    panel: WeakEntity<JdkPanel>,
}

impl JdkTableDelegate {
    pub fn new(panel: WeakEntity<JdkPanel>) -> Self {
        Self { panel }
    }

    fn render_status(
        &self,
        row: &JdkVersionRow,
        installing: bool,
        theme: &gpui_kit::component::theme::Theme,
    ) -> AnyElement {
        if installing {
            return StatusBadge::new("安装中", theme.accent).into_any_element();
        }
        if row.installs.is_empty() {
            return div().into_any_element();
        }

        let has_default = row.installs.iter().any(|install| install.is_default);
        let copies = row.installs.len();
        h_flex()
            .items_center()
            .gap(px(SPACE_1))
            .when(has_default, |this| {
                this.child(StatusBadge::new("默认", theme.success))
            })
            .when(copies > 1, |this| {
                this.child(StatusBadge::new(
                    format!("已安装 {} 份", copies),
                    theme.warning,
                ))
            })
            .into_any_element()
    }

    fn render_actions(
        &self,
        row_ix: usize,
        row: JdkVersionRow,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> AnyElement {
        let busy = self
            .panel
            .upgrade()
            .is_some_and(|panel| panel.read_with(cx, |panel, _| panel.pending.is_some()));
        let installing = row
            .release
            .as_ref()
            .and_then(|release| self.panel.upgrade().map(|p| (p, release.id.clone())))
            .map(|(panel, id)| {
                panel.read_with(cx, |panel, _| panel.pending.as_deref() == Some(id.as_str()))
            })
            .unwrap_or(false);

        let weak_detail = self.panel.clone();
        let row_for_detail = row.clone();
        let detail_button = Button::new(("jdk-detail", row_ix))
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

        // 未安装：安装 + 详情。
        if row.installs.is_empty() {
            if let Some(release) = row.release.clone() {
                let weak_install = self.panel.clone();
                return h_flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .child(
                        Button::new(("jdk-install", row_ix))
                            .outline()
                            .xsmall()
                            .label(if installing { "安装中" } else { "安装" })
                            .disabled(busy)
                            .loading(installing)
                            .on_click(move |_event, window, cx| {
                                if let Some(panel) = weak_install.upgrade() {
                                    let _ = panel.update(cx, |panel, cx| {
                                        panel.install_release(release.clone(), window, cx);
                                    });
                                }
                            }),
                    )
                    .child(detail_button)
                    .into_any_element();
            }
        }

        // 已安装：单副本给直接操作；多副本收进 ⋯ 菜单分别管理。
        let mut actions = h_flex().items_center().gap(px(SPACE_1));
        if row.installs.len() == 1 {
            let install = row.installs[0].clone();
            // 安装不自动设默认，非默认行给出「设为默认」：默认 JDK 与用户级 JAVA_HOME / PATH 由它一并写入。
            if !install.is_default {
                let weak_default = self.panel.clone();
                let id_default = install.id.clone();
                actions = actions.child(
                    Button::new(("jdk-set-default", row_ix))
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
                );
            }
            let weak_uninstall = self.panel.clone();
            let id_uninstall = install.id.clone();
            actions = actions.child(detail_button).child(
                Button::new(("jdk-more", row_ix))
                    .ghost()
                    .xsmall()
                    .label("⋯")
                    .dropdown_menu(move |menu, _window, _cx| {
                        let weak_uninstall = weak_uninstall.clone();
                        let id_uninstall = id_uninstall.clone();
                        menu.min_w(px(140.)).item(
                            PopupMenuItem::new("卸载")
                                .danger()
                                .disabled(busy)
                                .on_click(move |_event, window, cx| {
                                    if let Some(panel) = weak_uninstall.upgrade() {
                                        let _ = panel.update(cx, |panel, cx| {
                                            panel.uninstall(&id_uninstall, window, cx);
                                        });
                                    }
                                }),
                        )
                    }),
            );
        } else {
            let weak_menu = self.panel.clone();
            let copies = row.installs.clone();
            actions = actions.child(detail_button).child(
                Button::new(("jdk-more-copies", row_ix))
                    .ghost()
                    .xsmall()
                    .label("⋯")
                    .dropdown_menu(move |menu, _window, _cx| {
                        let weak = weak_menu.clone();
                        let copies = copies.clone();
                        let mut menu = menu.min_w(px(280.));
                        for copy in copies {
                            let dir_label = copy
                                .java_home
                                .rsplit(['\\', '/'])
                                .find(|s| !s.is_empty())
                                .unwrap_or(&copy.java_home)
                                .to_string();
                            if !copy.is_default {
                                let weak_default = weak.clone();
                                let id_default = copy.id.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(format!("设为默认：{dir_label}")).on_click(
                                        move |_event, _window, cx| {
                                            if let Some(panel) = weak_default.upgrade() {
                                                let _ = panel.update(cx, |panel, cx| {
                                                    panel.set_default(&id_default, cx);
                                                });
                                            }
                                        },
                                    ),
                                );
                            }
                            let weak_uninstall = weak.clone();
                            let id_uninstall = copy.id.clone();
                            menu = menu.item(
                                PopupMenuItem::new(format!("卸载：{dir_label}"))
                                    .danger()
                                    .disabled(busy)
                                    .on_click(move |_event, window, cx| {
                                        if let Some(panel) = weak_uninstall.upgrade() {
                                            let _ = panel.update(cx, |panel, cx| {
                                                panel.uninstall(&id_uninstall, window, cx);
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

impl TableDelegate for JdkTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        4
    }

    fn rows_count(&self, cx: &App) -> usize {
        let Some(panel) = self.panel.upgrade() else {
            return 0;
        };
        panel.read_with(cx, |panel, _| panel.cached_version_rows().len())
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        match col_ix {
            0 => Column::new("version", "版本").width(px(240.)),
            1 => Column::new("source", "来源").width(px(120.)),
            2 => Column::new("status", "状态").width(px(150.)),
            _ => Column::new("actions", "操作")
                .width(px(210.))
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
        table_row(("jdk-row", row_ix), false, cx)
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
            panel_entity.read_with(cx, |panel, _| panel.cached_version_rows().get(row_ix).cloned())
        else {
            return div().into_any_element();
        };

        match col_ix {
            0 => {
                let installed = !row.installs.is_empty();
                h_flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .child(body(row.display_name()).font_medium())
                    .when(installed, |this| {
                        this.child(
                            icons::icon_installed_check().text_color(cx.theme().success),
                        )
                    })
                    .into_any_element()
            }
            1 => {
                let managed = row.installs.iter().any(|install| install.managed);
                let theme = cx.theme();
                div()
                    .child(StatusBadge::new(
                        row.vendor(),
                        if row.release.is_some() || managed {
                            theme.accent
                        } else {
                            theme.muted_foreground
                        },
                    ))
                    .into_any_element()
            }
            2 => {
                let installing = row.release.as_ref().is_some_and(|release| {
                    self.panel.upgrade().is_some_and(|panel| {
                        panel.read_with(cx, |panel, _| {
                            panel.pending.as_deref() == Some(release.id.as_str())
                        })
                    })
                });
                self.render_status(&row, installing, cx.theme())
                    .into_any_element()
            }
            _ => self.render_actions(row_ix, row, window, cx),
        }
    }
}
