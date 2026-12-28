//! WinSW 服务日志弹窗：只读展示 `<部署目录>/logs/<service_id>.{out,err}.log` 尾部。
//!
//! 支持 stdout / stderr / 全部切换、关键字过滤、刷新与复制；不修改日志文件。

use std::path::Path;

use gpui_kit::component::{
    ActiveTheme as _, Selectable, Sizable, StyledExt as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    clipboard::Clipboard,
    dialog::{DialogClose, DialogFooter},
    h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, SharedString, Subscription, Window, div, px};

use crate::components::design::{
    RADIUS_SM, SPACE_1, SPACE_2, SPACE_3, TEXT_XS, card_border,
};
use crate::components::typography::{caption, muted};
use crate::core::service_log::{self, DEFAULT_MAX_BYTES, DEFAULT_MAX_LINES};

/// 日志流选择。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LogStream {
    Out,
    Err,
    Both,
}

impl LogStream {
    const OPTIONS: [(Self, &'static str); 3] = [
        (Self::Out, "stdout"),
        (Self::Err, "stderr"),
        (Self::Both, "全部"),
    ];
}

/// 弹窗内部状态，作为独立 Entity 渲染以保存过滤词与流选择。
pub struct ServiceLogState {
    service_id: String,
    install_dir: std::path::PathBuf,
    out_text: String,
    err_text: String,
    stream: LogStream,
    filter_input: Entity<InputState>,
    _filter_events: Subscription,
}

impl ServiceLogState {
    fn new(
        service_id: String,
        install_dir: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter_input = cx.new(|cx| InputState::new(window, cx).placeholder("过滤关键字…"));
        let filter_events = cx.subscribe_in(
            &filter_input,
            window,
            |_this, _input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let mut this = Self {
            service_id,
            install_dir,
            out_text: String::new(),
            err_text: String::new(),
            stream: LogStream::Both,
            filter_input,
            _filter_events: filter_events,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (out_path, err_path) = service_log::log_paths(&self.install_dir, &self.service_id);
        self.out_text = service_log::tail_lines(&out_path, DEFAULT_MAX_LINES, DEFAULT_MAX_BYTES);
        self.err_text = service_log::tail_lines(&err_path, DEFAULT_MAX_LINES, DEFAULT_MAX_BYTES);
        cx.notify();
    }

    fn filter_query(&self, cx: &App) -> String {
        self.filter_input.read(cx).value().trim().to_ascii_lowercase()
    }

    /// 当前流与过滤条件下展示的行（含区块标题）。
    fn visible_lines(&self, cx: &App) -> Vec<String> {
        let query = self.filter_query(cx);
        let matches = |line: &str| query.is_empty() || line.to_ascii_lowercase().contains(&query);
        let mut lines = Vec::new();
        for (label, text) in [
            ("stdout", self.out_text.as_str()),
            ("stderr", self.err_text.as_str()),
        ] {
            let include = match self.stream {
                LogStream::Out => label == "stdout",
                LogStream::Err => label == "stderr",
                LogStream::Both => true,
            };
            if !include {
                continue;
            }
            let body: Vec<&str> = text.lines().filter(|line| matches(line)).collect();
            if body.is_empty() && !query.is_empty() {
                continue;
            }
            lines.push(format!("[{label}]"));
            if body.is_empty() {
                lines.push("（暂无日志）".to_string());
            } else {
                lines.extend(body.into_iter().map(str::to_string));
            }
        }
        if lines.is_empty() && !query.is_empty() {
            lines.push("没有匹配的关键字".to_string());
        }
        lines
    }

}

impl Render for ServiceLogState {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lines = self.visible_lines(cx);
        let copy_text = lines.join("\n");
        let active_stream = self.stream;

        v_flex()
            .gap(px(SPACE_3))
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(caption(format!(
                        "服务 {} · 尾部最多 {} 行 / {} KB",
                        self.service_id,
                        DEFAULT_MAX_LINES,
                        DEFAULT_MAX_BYTES / 1024
                    )))
                    .child(muted(self.install_dir.display().to_string()).truncate()),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .child(div().flex_1().child(Input::new(&self.filter_input)))
                    .child(
                        h_flex().gap(px(SPACE_1)).children(
                            LogStream::OPTIONS.into_iter().map(|(stream, label)| {
                                Button::new(("service-log-stream", stream as usize))
                                    .small()
                                    .outline()
                                    .label(label)
                                    .selected(active_stream == stream)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.stream = stream;
                                        cx.notify();
                                    }))
                            }),
                        ),
                    )
                    .child(
                        Button::new("service-log-refresh")
                            .small()
                            .ghost()
                            .icon(crate::components::icons::icon_refresh())
                            .label("刷新")
                            .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                    )
                    .child(
                        Clipboard::new("service-log-copy")
                            .small()
                            .label("复制")
                            .value(copy_text),
                    ),
            )
            .child(
                div()
                    .h(px(420.))
                    .overflow_y_scrollbar()
                    .p(px(SPACE_3))
                    .rounded(px(RADIUS_SM))
                    .bg(cx.theme().group_box)
                    .border_1()
                    .border_color(card_border(cx))
                    .font_family("Consolas")
                    .text_size(px(TEXT_XS))
                    .line_height(px(16.))
                    .text_color(cx.theme().foreground)
                    .children(lines.into_iter().map(|line| {
                        div()
                            .whitespace_nowrap()
                            .when(line.starts_with('['), |this| {
                                this.font_medium().text_color(cx.theme().accent)
                            })
                            .child(line)
                    })),
            )
    }
}

/// 打开指定实例的服务日志弹窗（Nacos / MySQL 共用）。
pub fn open_service_log_dialog(
    title: impl Into<SharedString>,
    service_id: &str,
    install_dir: impl AsRef<Path>,
    window: &mut Window,
    cx: &mut App,
) {
    let state = cx.new(|cx| {
        ServiceLogState::new(
            service_id.to_string(),
            install_dir.as_ref().to_path_buf(),
            window,
            cx,
        )
    });
    let title = title.into();
    window.open_dialog(cx, move |dialog, _window, _cx| {
        let state = state.clone();
        dialog
            .title(title.clone())
            .width(px(860.))
            .content(move |content, _window, _cx| content.child(state.clone().into_any_element()))
            .footer(DialogFooter::new().child(
                DialogClose::new().trigger(|b| b.outline().label("关闭")),
            ))
    });
}
