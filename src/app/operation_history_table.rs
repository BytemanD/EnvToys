//! 操作历史列表的 DataTable 代理：定义列布局、单元格渲染与详情按钮回调。

use gpui_kit::component::{
    ActiveTheme as _, Sizable,
    button::Button,
    table::{Column, TableDelegate, TableState},
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Div, Stateful, WeakEntity, Window, div, px};

use crate::app::operation_history::OperationHistoryPanel;
use crate::components::design::{SharedRowSelection, StatusBadge, table_row};
use crate::components::typography::{body, caption, muted};
use crate::core::operation_log::format_time;

/// 操作历史表格的数据代理，通过 `WeakEntity<OperationHistoryPanel>` 回读记录。
#[derive(Clone)]
pub struct HistoryTableDelegate {
    panel: WeakEntity<OperationHistoryPanel>,
    selection: SharedRowSelection,
}

impl HistoryTableDelegate {
    pub fn new(panel: WeakEntity<OperationHistoryPanel>, selection: SharedRowSelection) -> Self {
        Self { panel, selection }
    }
}

impl TableDelegate for HistoryTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        7
    }

    fn rows_count(&self, cx: &App) -> usize {
        self.panel
            .upgrade()
            .map_or(0, |panel| panel.read_with(cx, |panel, _| panel.entries.len()))
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        match col_ix {
            0 => Column::new("created_at", "时间").width(px(100.)),
            1 => Column::new("outcome", "结果").width(px(72.)),
            2 => Column::new("module", "模块").width(px(90.)),
            3 => Column::new("action", "操作").width(px(84.)),
            4 => Column::new("target", "目标").width(px(140.)),
            5 => Column::new("summary", "摘要").width(px(280.)),
            _ => Column::new("actions", "操作")
                .width(px(80.))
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
            let Some(entry) = panel.entries.get(row_ix) else {
                return div().into_any_element();
            };
            let theme = app.theme();
            let cell: AnyElement = match col_ix {
                0 => caption(format_time(entry.created_at)).tabular().into_any_element(),
                1 => {
                    let badge = if entry.success {
                        StatusBadge::new("成功", theme.success)
                    } else {
                        StatusBadge::new("异常", theme.danger)
                    };
                    div().child(badge).into_any_element()
                }
                2 => body(entry.module.clone()).into_any_element(),
                3 => muted(entry.action.clone()).into_any_element(),
                4 => muted(entry.target.clone()).truncate().into_any_element(),
                5 => body(entry.summary.clone()).truncate().into_any_element(),
                _ => {
                    if self.selection.get() != Some(row_ix) {
                        return div().into_any_element();
                    }
                    let weak = self.panel.clone();
                    Button::new(("history-detail", row_ix))
                        .outline()
                        .small()
                        .label("详情")
                        .on_click(move |_event, window, cx| {
                            if let Some(panel) = weak.upgrade() {
                                let _ = panel.update(cx, |panel, cx| {
                                    panel.open_detail_at(window, row_ix, cx);
                                });
                            }
                        })
                        .into_any_element()
                }
            };
            cell
        })
    }
}
