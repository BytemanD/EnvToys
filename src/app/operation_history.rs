//! 操作历史页面：浏览已落库的用户操作与失败命令，支持仅看异常、复制明细和清空。

use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable, Selectable, StyledExt as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    clipboard::Clipboard,
    dialog::{DialogAction, DialogClose, DialogFooter},
    h_flex,
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Window, div, px};

use crate::components::design::{
    RADIUS_SM, SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_XS, StatusBadge, card_border,
    panel_status_bar,
};
use crate::components::icons;
use crate::components::typography::{body, caption, muted, subtitle, title};
use crate::core::operation_log::{self, OperationLog, format_time};

/// 一次最多展示的历史条数。
const LIST_LIMIT: i64 = 200;

/// 操作历史视图。
pub struct OperationHistoryPanel {
    entries: Vec<OperationLog>,
    only_failures: bool,
    selected_id: Option<i64>,
}

impl OperationHistoryPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            entries: Vec::new(),
            only_failures: false,
            selected_id: None,
        };
        this.refresh(window, cx);
        this
    }

    /// 重新读取 SQLite；按记录 id 保留当前选中项。
    pub fn refresh(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.entries = operation_log::list(LIST_LIMIT, self.only_failures);
        if self
            .selected_id
            .is_some_and(|id| self.entries.iter().any(|e| e.id == id))
        {
            // 保留原选中项。
        } else {
            self.selected_id = self.entries.first().map(|e| e.id);
        }
        cx.notify();
    }

    fn toggle_failures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.only_failures = !self.only_failures;
        self.refresh(window, cx);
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
                    content.child(muted(
                        "将删除本地全部操作记录（含失败命令输出），此操作不可恢复。",
                    ).color(cx.theme().danger))
                })
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.outline().label("取消")))
                        .child(DialogAction::new().child(
                            Button::new("history-clear-confirm")
                                .danger()
                                .label("清空")
                                .on_click(move |_event, window, cx| {
                                    if let Some(this) = weak_c.upgrade() {
                                        this.update(cx, |this, cx| {
                                            operation_log::clear();
                                            this.selected_id = None;
                                            this.entries.clear();
                                            cx.notify();
                                        });
                                    }
                                    window.close_dialog(cx);
                                }),
                        )),
                )
        });
    }

    fn selected_entry(&self) -> Option<&OperationLog> {
        self.entries.iter().find(|e| Some(e.id) == self.selected_id)
    }
}

impl Render for OperationHistoryPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                    .child(
                        h_flex()
                            .flex_1()
                            .min_h_0()
                            .gap(px(SPACE_3))
                            .child(self.render_list(cx))
                            .child(self.render_detail(cx)),
                    ),
            )
            .child(self.render_status_bar(cx))
    }
}

impl OperationHistoryPanel {
    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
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
            .child(
                h_flex()
                    .gap(px(SPACE_2))
                    .child(
                        Button::new("history-only-failures")
                            .outline()
                            .small()
                            .label("仅异常")
                            .selected(self.only_failures)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_failures(window, cx)
                            })),
                    )
                    .child(
                        Button::new("history-refresh")
                            .ghost()
                            .small()
                            .icon(icons::icon_refresh())
                            .label("刷新")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.refresh(window, cx)
                            })),
                    )
                    .child(
                        Button::new("history-clear")
                            .ghost()
                            .small()
                            .label("清空")
                            .disabled(self.entries.is_empty())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_clear_dialog(window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .w(px(430.))
            .flex_shrink_0()
            .min_h_0()
            .gap(px(SPACE_1))
            .p(px(SPACE_2))
            .rounded(px(RADIUS_SM))
            .bg(cx.theme().group_box)
            .border_1()
            .border_color(card_border(cx))
            .overflow_y_scrollbar()
            .children(self.entries.iter().map(|entry| {
                let id = entry.id;
                let selected = self.selected_id == Some(id);
                let outcome = if entry.success { "成功" } else { "异常" };
                Button::new(("history-row", id as u64))
                    .ghost()
                    .xsmall()
                    .w_full()
                    .selected(selected)
                    .label(format!(
                        "{} [{}] {} · {}  {}",
                        format_time(entry.created_at),
                        outcome,
                        entry.module,
                        entry.action,
                        entry.summary
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_id = Some(id);
                        cx.notify();
                    }))
            }))
            .when(self.entries.is_empty(), |this| {
                this.child(
                    crate::components::design::EmptyState::new("暂无操作记录")
                        .description("执行部署、启停等操作或出现命令失败后会显示在这里")
                        .compact(),
                )
            })
            .into_any_element()
    }

    fn render_detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(entry) = self.selected_entry() else {
            return v_flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .items_center()
                .justify_center()
                .rounded(px(RADIUS_SM))
                .bg(cx.theme().group_box)
                .border_1()
                .border_color(card_border(cx))
                .child(
                    crate::components::design::EmptyState::new("选择一条记录查看明细")
                        .compact(),
                )
                .into_any_element();
        };

        let color = if entry.success {
            cx.theme().success
        } else {
            cx.theme().danger
        };
        let detail_text = if entry.detail.is_empty() {
            entry.summary.clone()
        } else {
            format!("{}\n\n{}", entry.summary, entry.detail)
        };

        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap(px(SPACE_3))
            .p(px(SPACE_4))
            .rounded(px(RADIUS_SM))
            .bg(cx.theme().group_box)
            .border_1()
            .border_color(card_border(cx))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_2))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .child(body(format!("{} · {}", entry.module, entry.action)).font_medium())
                            .child(StatusBadge::new(
                                if entry.success { "成功" } else { "异常" },
                                color,
                            )),
                    )
                    .child(
                        Clipboard::new("history-copy-detail")
                            .small()
                            .label("复制明细")
                            .value(detail_text.clone()),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(caption(format!("时间：{}", format_time(entry.created_at))).tabular())
                    .when(!entry.target.is_empty(), |this| {
                        this.child(muted(format!("目标：{}", entry.target)).truncate())
                    }),
            )
            .child(div().h(px(1.)).bg(cx.theme().border))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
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
                    .children(detail_text.lines().map(|line| {
                        div().whitespace_nowrap().child(line.to_string())
                    })),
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
