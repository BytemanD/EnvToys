//! GOPROXY 快捷设置弹窗：只写当前用户 `HKCU\Environment` 的 `GOPROXY`，不动系统级变量。

use gpui_kit::component::{Sizable, WindowExt as _};
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex, input::Input, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Window, px};

use crate::components::design::SPACE_3;
use crate::components::typography::{caption, muted};
use crate::components::icons;
use crate::core::operation_log;
use crate::core::user_env;
use crate::plugins::go::view::GoPanel;

const PRESETS: &[(&str, &str)] = &[
    ("goproxy.cn（国内推荐）", "https://goproxy.cn,direct"),
    ("官方默认", "https://proxy.golang.org,direct"),
    ("直连", "direct"),
];

impl GoPanel {
    /// 打开 GOPROXY 快捷设置弹窗；文本框初值同步当前用户级配置。
    pub(crate) fn open_goproxy_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = user_env::read_go_proxy().unwrap_or_default();
        let _ = self
            .goproxy_input
            .update(cx, |input, cx| input.set_value(current.clone(), window, cx));
        self.goproxy_value = (!current.trim().is_empty()).then_some(current);
        cx.notify();

        let weak = cx.weak_entity();
        let goproxy_input = self.goproxy_input.clone();
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let weak_content = weak.clone();
            let input = goproxy_input.clone();
            dialog
                .title("GOPROXY 快捷设置")
                .width(px(560.))
                .content(move |body, _window, cx| {
                    let weak_save = weak_content.clone();
                    let weak_clear = weak_content.clone();
                    let weak_preset = weak_content.clone();
                    let input_preset = input.clone();
                    let current_value = weak_content
                        .upgrade()
                        .and_then(|entity| entity.read(cx).goproxy_value.clone())
                        .unwrap_or_default();

                    let mut content = body.gap(px(SPACE_3)).child(
                        v_flex().gap(px(8.)).child(caption("GOPROXY")).child(Input::new(&input)),
                    );

                    let mut presets = h_flex().gap(px(8.)).flex_wrap();
                    for (index, (label, value)) in PRESETS.iter().enumerate() {
                        let value = (*value).to_string();
                        let weak = weak_preset.clone();
                        let target = input_preset.clone();
                        presets = presets.child(
                            Button::new(("go-goproxy-preset", index))
                                .outline()
                                .small()
                                .label(*label)
                                .on_click(move |_event, window, cx| {
                                    let _ = target.update(cx, |state, cx| {
                                        state.set_value(value.clone(), window, cx)
                                    });
                                    if let Some(panel) = weak.upgrade() {
                                        panel.update(cx, |panel, cx| {
                                            panel.set_status("已填入预设，点「保存」生效", crate::components::design::StatusTone::Info);
                                            cx.notify();
                                        });
                                    }
                                }),
                        );
                    }
                    content = content
                        .child(presets)
                        .child(
                            muted(
                                "逗号分隔的 http(s) 代理地址，或 direct / off；只写当前用户环境变量，新开的终端生效。",
                            )
                            .whitespace_normal(),
                        )
                        .child(
                            h_flex()
                                .justify_between()
                                .items_center()
                                .child(caption(format!("当前：{}", if current_value.is_empty() { "默认（未设置）".to_string() } else { current_value })).truncate())
                                .child(
                                    h_flex()
                                        .gap(px(SPACE_3))
                                        .child(
                                            Button::new("go-goproxy-clear")
                                                .outline()
                                                .small()
                                                .icon(icons::icon_trash())
                                                .label("清除")
                                                .on_click(move |_event, window, cx| {
                                                    if let Some(panel) = weak_clear.upgrade() {
                                                        panel.update(cx, |panel, cx| {
                                                            panel.clear_goproxy(window, cx)
                                                        });
                                                    }
                                                    window.close_dialog(cx);
                                                }),
                                        )
                                        .child(
                                            Button::new("go-goproxy-save")
                                                .primary()
                                                .small()
                                                .label("保存")
                                                .on_click(move |_event, window, cx| {
                                                    if let Some(panel) = weak_save.upgrade() {
                                                        panel.update(cx, |panel, cx| {
                                                            panel.save_goproxy(cx)
                                                        });
                                                    }
                                                    window.close_dialog(cx);
                                                }),
                                        ),
                                ),
                        );
                    content
                })
        });
    }

    fn save_goproxy(&mut self, cx: &mut Context<Self>) {
        let value = self.goproxy_input.read(cx).value().trim().to_string();
        match user_env::apply_go_proxy(&value) {
            Ok(saved) => {
                self.goproxy_value = Some(saved.clone());
                operation_log::record_success("Go", "设置 GOPROXY", &saved, &format!("GOPROXY = {saved}"));
                self.set_status(
                    format!("已设置用户级 GOPROXY = {saved}（新开的终端生效）"),
                    crate::components::design::StatusTone::Success,
                );
            }
            Err(err) => {
                operation_log::record_failure("Go", "设置 GOPROXY", &value, "设置失败", &err);
                self.set_status(format!("设置 GOPROXY 失败：{err}"), crate::components::design::StatusTone::Error);
            }
        }
        cx.notify();
    }

    fn clear_goproxy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match user_env::clear_go_proxy() {
            Ok(()) => {
                self.goproxy_value = user_env::read_go_proxy();
                let _ = self
                    .goproxy_input
                    .update(cx, |input, cx| input.set_value("", window, cx));
                operation_log::record_success("Go", "清除 GOPROXY", "用户环境变量", "已恢复 Go 默认代理");
                self.set_status(
                    "已清除用户级 GOPROXY，恢复默认（新开的终端生效）",
                    crate::components::design::StatusTone::Success,
                );
            }
            Err(err) => {
                operation_log::record_failure("Go", "清除 GOPROXY", "用户环境变量", "清除失败", &err);
                self.set_status(format!("清除 GOPROXY 失败：{err}"), crate::components::design::StatusTone::Error);
            }
        }
        cx.notify();
    }
}
