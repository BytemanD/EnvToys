//! Agent Skill 表格代理：面板只列本机已安装项，在线结果表用于「在线安装」弹窗。

use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu, PopupMenuItem},
    spinner::Spinner,
    table::{Column, TableDelegate, TableState},
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Div, Stateful, WeakEntity, Window, div, px};

use crate::components::design::{SPACE_1, table_row};
use crate::components::typography::{body, caption, muted};
use crate::plugins::agent_skill::models::{InstalledSkill, SkillSearchItem};
use crate::plugins::agent_skill::view::AgentSkillPanel;
use crate::plugins::agent_skill::view::search::SkillSearchView;

/// 面板表格：仅已安装 skill。
pub(crate) struct InstalledTableDelegate {
    panel: WeakEntity<AgentSkillPanel>,
}

impl InstalledTableDelegate {
    pub fn new(panel: WeakEntity<AgentSkillPanel>) -> Self {
        Self { panel }
    }
}

impl TableDelegate for InstalledTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        4
    }

    fn rows_count(&self, cx: &App) -> usize {
        let Some(panel) = self.panel.upgrade() else {
            return 0;
        };
        panel.read_with(cx, |panel, _| panel.installed_rows().len())
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        match col_ix {
            0 => Column::new("name", "名称").width(px(250.)),
            1 => Column::new("source", "来源").width(px(200.)),
            2 => Column::new("installed", "安装时间").width(px(170.)),
            _ => Column::new("actions", "操作")
                .width(px(200.))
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
        table_row(("skill-row", row_ix), false, cx)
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
        let Some(skill) =
            panel_entity.read_with(cx, |panel, _| panel.installed_rows().get(row_ix).cloned())
        else {
            return div().into_any_element();
        };

        match col_ix {
            0 => h_flex()
                .items_center()
                .gap(px(SPACE_1))
                .min_w_0()
                .child(body(skill.name.clone()).font_medium().truncate())
                .into_any_element(),
            1 => div()
                .min_w_0()
                .child(muted(source_label(&skill)).truncate())
                .into_any_element(),
            2 => match skill.installed_at.as_deref() {
                Some(at) => caption(short_time(at)).into_any_element(),
                None => caption("—").into_any_element(),
            },
            _ => self.render_actions(row_ix, skill, cx),
        }
    }
}

impl InstalledTableDelegate {
    fn render_actions(
        &self,
        row_ix: usize,
        skill: InstalledSkill,
        cx: &mut Context<TableState<Self>>,
    ) -> AnyElement {
        let busy = self
            .panel
            .upgrade()
            .is_some_and(|panel| panel.read_with(cx, |panel, _| panel.is_busy()));

        let weak_detail = self.panel.clone();
        let row_for_detail = skill.clone();
        let detail_button = Button::new(("skill-detail", row_ix))
            .ghost()
            .xsmall()
            .label("详情")
            .on_click(move |_event, window, cx| {
                if let Some(panel) = weak_detail.upgrade() {
                    let row = row_for_detail.clone();
                    let _ = panel.update(cx, |panel, cx| {
                        panel.open_detail(row, window, cx);
                    });
                }
            });

        let folder = skill.folder.clone();
        let weak_menu = self.panel.clone();
        let folder_folder = folder.clone();
        let menu = Button::new(("skill-more", row_ix))
            .ghost()
            .xsmall()
            .label("⋯")
            .dropdown_menu(move |menu, _window, _cx| {
                let weak_uninstall = weak_menu.clone();
                let folder_uninstall = folder.clone();
                let weak_open = weak_menu.clone();
                let folder_open = folder_folder.clone();
                menu.min_w(px(150.))
                    .item(
                        PopupMenuItem::new("打开目录").on_click(move |_event, _window, cx| {
                            if let Some(panel) = weak_open.upgrade() {
                                let _ = panel.update(cx, |panel, cx| {
                                    panel.open_folder(&folder_open, cx);
                                });
                            }
                        }),
                    )
                    .item(
                        PopupMenuItem::new("卸载")
                            .danger()
                            .disabled(busy)
                            .on_click(move |_event, window, cx| {
                                if let Some(panel) = weak_uninstall.upgrade() {
                                    let _ = panel.update(cx, |panel, cx| {
                                        panel.open_uninstall_dialog(&folder_uninstall, window, cx);
                                    });
                                }
                            }),
                    )
            });

        h_flex()
            .items_center()
            .gap(px(SPACE_1))
            .child(detail_button)
            .child(menu)
            .into_any_element()
    }
}

/// 弹窗表格：仅在线搜索结果。
pub(crate) struct OnlineTableDelegate {
    view: WeakEntity<SkillSearchView>,
}

impl OnlineTableDelegate {
    pub fn new(view: WeakEntity<SkillSearchView>) -> Self {
        Self { view }
    }
}

impl TableDelegate for OnlineTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        4
    }

    fn rows_count(&self, cx: &App) -> usize {
        let Some(view) = self.view.upgrade() else {
            return 0;
        };
        view.read_with(cx, |view, _| view.rows().len())
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        match col_ix {
            0 => Column::new("name", "名称").width(px(250.)),
            1 => Column::new("source", "来源").width(px(220.)),
            2 => Column::new("installs", "安装量").width(px(90.)),
            _ => Column::new("actions", "操作")
                .width(px(140.))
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
        table_row(("skill-online-row", row_ix), false, cx)
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(view_entity) = self.view.upgrade() else {
            return div().into_any_element();
        };
        let Some(item) = view_entity.read_with(cx, |view, _| view.rows().get(row_ix).cloned()) else {
            return div().into_any_element();
        };

        match col_ix {
            0 => h_flex()
                .items_center()
                .gap(px(SPACE_1))
                .min_w_0()
                .child(body(folder_name(&item)).font_medium().truncate())
                .into_any_element(),
            1 => div()
                .min_w_0()
                .child(muted(item.source.clone()).truncate())
                .into_any_element(),
            2 => caption(format!("{}", item.installs)).into_any_element(),
            _ => {
                let (installed, installing, busy) = view_entity.read_with(cx, |view, _| {
                    (
                        view.is_installed(&folder_name(&item)),
                        view.pending_key() == Some(install_key(&item)),
                        view.is_busy(),
                    )
                });
                if installed {
                    return caption("已安装").color(cx.theme().success).into_any_element();
                }
                let weak = self.view.clone();
                Button::new(("skill-install", row_ix))
                    .outline()
                    .xsmall()
                    .label(if installing { "安装中" } else { "安装" })
                    .disabled(busy)
                    .when(installing, |b| b.child(Spinner::new().xsmall()))
                    .on_click(move |_event, _window, cx| {
                        let item = item.clone();
                        if let Some(view) = weak.upgrade() {
                            let _ = view.update(cx, |view, cx| view.install(item, cx));
                        }
                    })
                    .into_any_element()
            }
        }
    }
}

/// 与弹窗 `pending` 一致的安装任务标识。
pub(crate) fn install_key(item: &SkillSearchItem) -> String {
    format!("install:{}:{}", item.source, item.folder_name())
}

pub(crate) fn folder_name(item: &SkillSearchItem) -> String {
    item.folder_name().to_string()
}

pub(crate) fn source_label(skill: &InstalledSkill) -> String {
    skill
        .source
        .clone()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "本地目录".into())
}

/// 锁文件里的 ISO8601 时间戳只保留到日，避免表格列过宽。
pub(crate) fn short_time(at: &str) -> String {
    at.split('T').next().unwrap_or(at).to_string()
}
