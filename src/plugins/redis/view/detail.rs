use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::description_list::{DescriptionItem, DescriptionList};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme as _, Sizable, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Window, div, px};

use crate::components::design::{RADIUS_SM, SPACE_2, SPACE_3};
use crate::components::typography::{caption, muted};
use crate::core::paths::open_in_explorer;
use crate::plugins::redis::models::RedisInstance;
use crate::plugins::redis::view::RedisPanel;

#[derive(Clone)]
enum DetailLine {
    Field(&'static str, String),
}

fn long_value(text: impl Into<String>) -> AnyElement {
    caption(text.into())
        .w_full()
        .min_w_0()
        .whitespace_normal()
        .into_any_element()
}

fn field(label: &'static str, value: String) -> Option<DetailLine> {
    let value = value.trim().to_string();
    (!value.is_empty()).then(|| DetailLine::Field(label, value))
}

fn build_lines(inst: &RedisInstance) -> Vec<DetailLine> {
    [
        ("服务 ID", inst.service_id.clone()),
        ("版本", format!("Redis {}", inst.version)),
        ("来源", inst.source.label().to_string()),
        ("授权说明", inst.source.notice().to_string()),
        ("服务名称", inst.service_name.clone()),
        ("监听端口", format!("127.0.0.1:{}", inst.port)),
        ("状态", inst.status.label().to_string()),
        ("部署目录", inst.install_dir.clone()),
        ("WinSW 配置", inst.xml_path.clone()),
        ("离线包", inst.source_archive.clone()),
        ("状态详情", inst.status_detail.clone()),
    ]
    .into_iter()
    .filter_map(|(label, value)| field(label, value))
    .collect()
}

impl RedisPanel {
    pub(crate) fn open_detail_dialog_by_id(
        &mut self,
        service_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(inst) = self.instances.iter().find(|i| i.service_id == service_id).cloned() else {
            return;
        };
        let lines = build_lines(&inst);
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let lines = lines.clone();
            dialog
                .title("Redis 实例详情")
                .width(px(580.))
                .content(move |body, _window, _cx| {
                    let items = lines.iter().map(|DetailLine::Field(label, value)| {
                        DescriptionItem::new(*label).value(long_value(value.clone()))
                    });
                    let list = DescriptionList::horizontal()
                        .columns(1)
                        .label_width(px(96.))
                        .small()
                        .children(items);
                    body.gap(px(SPACE_3))
                        .child(v_flex().max_h(px(420.)).overflow_y_scrollbar().child(list))
                        .child(
                            h_flex().justify_end().child(
                                Button::new("redis-detail-close")
                                    .outline()
                                    .small()
                                    .label("关闭")
                                    .on_click(|_event, window, cx| window.close_dialog(cx)),
                            ),
                        )
                })
        });
    }

    pub(crate) fn open_service_log_by_id(
        &self,
        service_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(instance) = self.instances.iter().find(|i| i.service_id == service_id) else {
            return;
        };
        crate::app::service_log_dialog::open_service_log_dialog(
            "Redis 服务日志",
            &instance.service_id,
            &instance.install_dir,
            window,
            cx,
        );
    }

    pub(crate) fn open_folder_by_id(&self, service_id: &str, cx: &mut Context<Self>) {
        let Some(instance) = self.instances.iter().find(|i| i.service_id == service_id) else {
            return;
        };
        let dir = instance.install_dir.clone();
        cx.spawn(async move |this, cx| {
            let path = std::path::PathBuf::from(&dir);
            let result = cx
                .background_executor()
                .spawn(async move { open_in_explorer(&path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.set_status("已打开部署目录", crate::components::design::StatusTone::Info),
                    Err(err) => this.set_status(format!("打开目录失败：{err}"), crate::components::design::StatusTone::Error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn open_delete_dialog_by_id(
        &mut self,
        service_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(idx) = self.instances.iter().position(|i| i.service_id == service_id) else {
            return;
        };
        self.open_delete_dialog(idx, window, cx);
    }

    pub(crate) fn open_delete_dialog(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending.is_some() {
            return;
        }
        let Some(instance) = self.instances.get(idx).cloned() else {
            return;
        };
        if self
            .row_action
            .as_ref()
            .is_some_and(|(id, _)| id == &instance.service_id)
        {
            return;
        }
        let weak = cx.weak_entity();
        let service_id = instance.service_id.clone();
        let install_dir = instance.install_dir.clone();
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let weak_c = weak.clone();
            let service_id_content = service_id.clone();
            let service_id_confirm = service_id.clone();
            let install_dir_content = install_dir.clone();
            dialog
                .title("确认删除 Redis 实例")
                .width(px(460.))
                .content(move |content, _window, cx| {
                    content
                        .gap(px(SPACE_3))
                        .child(
                            div()
                                .px(px(SPACE_3))
                                .py(px(SPACE_2))
                                .rounded(px(RADIUS_SM))
                                .bg(cx.theme().danger.opacity(0.10))
                                .border_1()
                                .border_color(cx.theme().danger.opacity(0.25))
                                .child(
                                    muted(format!(
                                        "将卸载服务 {service_id_content} 并删除本地部署目录（含 data 数据），此操作不可恢复。"
                                    ))
                                    .color(cx.theme().danger),
                                ),
                        )
                        .child(muted(install_dir_content.clone()))
                })
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.outline().small().label("取消")))
                        .child(DialogAction::new().child(
                            Button::new("redis-delete-confirm")
                                .danger()
                                .small()
                                .label("删除")
                                .on_click(move |_event, window, cx| {
                                    if let Some(this) = weak_c.upgrade() {
                                        this.update(cx, |this, cx| {
                                            if let Some(pos) = this
                                                .instances
                                                .iter()
                                                .position(|i| i.service_id == service_id_confirm)
                                            {
                                                this.delete_instance(pos, window, cx);
                                            }
                                        });
                                    }
                                    window.close_dialog(cx);
                                }),
                        )),
                )
        });
    }
}
