//! 操作历史页面：以 DataTable 浏览已落库的用户操作与失败命令，逐行打开详情弹窗。

use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable, WindowExt as _,
    button::{Button, ButtonVariants as _, Toggle, ToggleVariants as _},
    clipboard::Clipboard,
    dialog::{DialogAction, DialogClose, DialogFooter},
    h_flex,
    scroll::ScrollableElement as _,
    table::{DataTable, TableEvent, TableState},
    toolbar::Toolbar,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, KeyDownEvent, Subscription, Window, div, px};

use crate::components::design::{
    EmptyState, RADIUS_SM, SPACE_2, SPACE_3, SPACE_4, SharedRowSelection, StatusBadge, TEXT_XS,
    card_border, panel_status_bar, row_selection,
};
use crate::components::icons;
use crate::components::typography::{caption, muted, subtitle, title};
use crate::core::operation_log::{self, OperationLog, format_time};
use crate::{app::operation_history_table::HistoryTableDelegate};

/// 一次最多展示的历史条数。
const LIST_LIMIT: i64 = 200;

/// 操作历史视图。
pub struct OperationHistoryPanel {
    pub(super) entries: Vec<OperationLog>,
    only_failures: bool,
    /// 表格状态（DataTable 管理列布局、虚拟化行渲染、选中与滚动）。
    table_state: Entity<TableState<HistoryTableDelegate>>,
    table_selection: SharedRowSelection,
    _table_events: Subscription,
}

impl OperationHistoryPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let table_selection = row_selection();
        let weak = cx.weak_entity();
        let table_state = cx.new(|cx| {
            TableState::new(
                HistoryTableDelegate::new(weak, table_selection.clone()),
                window,
                cx,
            )
            .row_selectable(true)
        });
        let table_events = cx.subscribe_in(
            &table_state,
            window,
            |this, _table, event: &TableEvent, window, cx| {
                match event {
                    TableEvent::SelectRow(ix) => this.table_selection.set(Some(*ix)),
                    TableEvent::ClearSelection => this.table_selection.set(None),
                    TableEvent::DoubleClickedRow(ix) => this.open_detail_at(window, *ix, cx),
                    _ => {}
                }
                cx.notify();
            },
        );

        let mut this = Self {
            entries: Vec::new(),
            only_failures: false,
            table_state,
            table_selection,
            _table_events: table_events,
        };
        this.refresh(window, cx);
        this
    }

    /// 重新读取 SQLite 并刷新表格。
    pub fn refresh(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.entries = operation_log::list(LIST_LIMIT, self.only_failures);
        self.table_selection.set(None);
        let _ = self.table_state.update(cx, |table, cx| table.refresh(cx));
        cx.notify();
    }

    fn open_clear_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.entries.is_empty() {
            return;
        }
        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let weak_c = weak.clone();
            dialog
                .title("清空操作历史？")
                .width(px(420.))
                .content(move |content, _window, cx| {
                    content.child(
                        muted("将删除本地全部操作记录（含失败命令输出），此操作不可恢复。")
                            .color(cx.theme().danger),
                    )
                })
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.outline().label("取消")))
                        .child(
                            DialogAction::new().child(
                                Button::new("history-clear-confirm")
                                    .danger()
                                    .label("清空")
                                    .on_click(move |_event, window, cx| {
                                        if let Some(this) = weak_c.upgrade() {
                                            this.update(cx, |this, cx| {
                                                operation_log::clear();
                                                this.entries.clear();
                                                this.table_selection.set(None);
                                                let _ = this
                                                    .table_state
                                                    .update(cx, |table, cx| table.refresh(cx));
                                                cx.notify();
                                            });
                                        }
                                        window.close_dialog(cx);
                                    }),
                            ),
                        ),
                )
        });
    }

    /// 按可见行号打开详情弹窗：由 DataTable 的「详情」按钮调用。
    pub(super) fn open_detail_at(
        &mut self,
        window: &mut Window,
        row_ix: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.entries.get(row_ix).cloned() else {
            return;
        };
        let title = format!("{} · {}", entry.module, entry.action);
        let time = format_time(entry.created_at);
        let outcome = if entry.success { "成功" } else { "异常" };
        let detail_text = if entry.detail.is_empty() {
            entry.summary.clone()
        } else {
            format!("{}\n\n{}", entry.summary, entry.detail)
        };
        let target = entry.target.clone();

        window.open_dialog(cx, move |dialog, _window, cx| {
            let color = if entry.success {
                cx.theme().success
            } else {
                cx.theme().danger
            };
            let title_text = title.clone();
            let outcome_text = outcome;
            let time_text = time.clone();
            let target_text = target.clone();
            let detail_body = detail_text.clone();
            dialog
                .title(title_text)
                .width(px(760.))
                .content(move |content, _window, cx| {
                    content
                        .gap(px(SPACE_3))
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .gap(px(SPACE_2))
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(SPACE_2))
                                        .child(StatusBadge::new(outcome_text, color))
                                        .child(caption(format!("时间：{time_text}")).tabular())
                                        .when(!target_text.is_empty(), |this| {
                                            this.child(
                                                muted(format!("目标：{target_text}")).truncate(),
                                            )
                                        }),
                                )
                                .child(
                                    Clipboard::new("history-detail-copy")
                                        .small()
                                        .label("复制明细")
                                        .value(detail_body.clone()),
                                ),
                        )
                        .child(
                            div()
                                .h(px(420.))
                                .overflow_y_scrollbar()
                                .p(px(SPACE_3))
                                .rounded(px(RADIUS_SM))
                                .bg(cx.theme().background)
                                .border_1()
                                .border_color(card_border(cx))
                                .font_family("Consolas")
                                .text_size(px(TEXT_XS))
                                .line_height(px(16.))
                                .text_color(cx.theme().foreground)
                                .children(
                                    detail_body.lines().map(|line| {
                                        div().whitespace_nowrap().child(line.to_string())
                                    }),
                                ),
                        )
                })
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.outline().small().label("关闭"))),
                )
        });
    }
}

impl Render for OperationHistoryPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("operation-history-panel")
            .size_full()
            .flex_col()
            .overflow_hidden()
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p(px(SPACE_4))
                    .gap(px(SPACE_3))
                    .child(self.render_header(cx))
                    .child(self.render_tool(cx))
                    .child(self.render_table(window, cx)),
            )
            .child(self.render_status_bar(cx))
    }
}

impl OperationHistoryPanel {
    fn render_header(&self, _cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_2))
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(title("操作历史"))
                    .child(subtitle("部署、启停与失败命令记录 · 最多保留 500 条")),
            )
            .into_any_element()
    }

    fn render_tool(&self, cx: &mut Context<Self>) -> AnyElement {
        return Toolbar::new("toolbar").border_1().rounded_sm().border_color(
            cx.theme().border
        )
            // .child(typography::title("筛选："))
            .child(
                Toggle::new("history-only-failures")
                    .ghost()
                    .label("仅异常")
                    .tooltip("查看异常项")
                    .checked(self.only_failures)
                    .when(self.only_failures, |this| this.icon(icons::icon_checked()))
                    .on_click(cx.listener(|this, checked, window, cx| {
                        this.only_failures = *checked;
                        this.refresh(window, cx);
                    })),
            )
            // .content(Separator::vertical().h_5())
            // .child(
            // )
            .content(div().flex_1())
            .child(
                Button::new("history-refresh")
                    .ghost()
                    .icon(icons::icon_refresh())
                    .on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx))),
            )
            .child(
                Button::new("history-clear")
                    .ghost()
                    .warning()
                    .label("清空")
                    .disabled(self.entries.is_empty())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open_clear_dialog(window, cx)),
                    ),
            )
            .into_any_element();
        // return h_flex()
        //     .w_full()
        //     .p_2()
        //     .bg(cx.theme().group_box).border_2()
        //     .gap(px(SPACE_2))
        //     .child(
        //         Toggle::new("history-only-failures")
        //             .outline()
        //             .label("仅异常")
        //             .checked(self.only_failures)
        //             .when(self.only_failures, |this| this.icon(icons::icon_checked()))
        //             .on_click(cx.listener(|this, checked, window, cx| {
        //                 this.only_failures = *checked;
        //                 this.refresh(window, cx);
        //             })),
        //     )
        //     .child(div().flex_1())
        //     .child(
        //         Button::new("history-refresh")
        //             .ghost()
        //             .icon(icons::icon_refresh())
        //             .on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx))),
        //     )
        //     .child(
        //         Button::new("history-clear")
        //             .ghost()
        //             .warning()
        //             .label("清空")
        //             .disabled(self.entries.is_empty())
        //             .on_click(
        //                 cx.listener(|this, _, window, cx| this.open_clear_dialog(window, cx)),
        //             ),
        //     )
        //     .into_any_element();
    }

    fn render_table(&self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.entries.is_empty() {
            return v_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .rounded(px(RADIUS_SM))
                .bg(cx.theme().group_box)
                .border_1()
                .border_color(card_border(cx))
                .child(
                    EmptyState::new("暂无操作记录")
                        .description("执行部署、启停等操作或出现命令失败后会显示在这里")
                        .compact(),
                )
                .into_any_element();
        }
        v_flex()
            .flex_1()
            .min_h_0()
            .gap_0()
            // 双击由 TableEvent::DoubleClickedRow 处理；Enter 为键盘触发路径。
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter"
                    && !event.keystroke.modifiers.modified()
                    && !event.is_held
                {
                    if let Some(row_ix) = this.table_selection.get() {
                        this.open_detail_at(window, row_ix, cx);
                        cx.stop_propagation();
                    }
                }
            }))
            .child(
                DataTable::new(&self.table_state)
                    .stripe(true)
                    .bordered(true),
            )
            .into_any_element()
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        panel_status_bar(
            if self.only_failures {
                format!("异常 {} 条", self.entries.len())
            } else {
                format!("共 {} 条记录", self.entries.len())
            },
            crate::components::design::StatusTone::Info,
            false,
            h_flex().gap(px(SPACE_2)).child(caption("本地数据库")),
            cx,
        )
    }
}
