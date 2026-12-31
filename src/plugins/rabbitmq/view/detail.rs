use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::description_list::{DescriptionItem, DescriptionList};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme as _, Sizable, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Window, div, px};

use crate::components::design::{RADIUS_SM, SPACE_2, SPACE_3, StatusTone};
use crate::components::typography::{caption, muted};
use crate::core::paths::open_in_explorer;
use crate::plugins::rabbitmq::models::{EPMD_PORT, RabbitInstance};
use crate::plugins::rabbitmq::view::RabbitPanel;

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

fn build_lines(inst: &RabbitInstance) -> Vec<DetailLine> {
    [
        ("服务 ID", inst.service_id.clone()),
        ("版本", format!("RabbitMQ {}", inst.version)),
        ("Erlang/OTP", inst.erlang_version.clone()),
        ("服务名称", inst.service_name.clone()),
        ("AMQP", format!("127.0.0.1:{}", inst.amqp_port)),
        ("管理 UI", format!("http://127.0.0.1:{}", inst.mgmt_port)),
        ("节点分发", format!("{} / epmd {}", inst.dist_port, EPMD_PORT)),
        (
            "CLI 分发端口区间",
            format!(
                "{}-{}",
                crate::plugins::rabbitmq::models::derived_ports(inst.amqp_port)
                    .map(|d| d.ctl_min)
                    .unwrap_or(0),
                crate::plugins::rabbitmq::models::derived_ports(inst.amqp_port)
                    .map(|d| d.ctl_max)
                    .unwrap_or(0)
            ),
        ),
        ("节点名前缀", format!("rabbit_{}", inst.amqp_port)),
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

impl RabbitPanel {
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
                .title("RabbitMQ 实例详情")
                .width(px(620.))
                .content(move |body, _window, _cx| {
                    let items = lines.iter().map(|DetailLine::Field(label, value)| {
                        DescriptionItem::new(*label).value(long_value(value.clone()))
                    });
                    let list = DescriptionList::horizontal()
                        .columns(1)
                        .label_width(px(110.))
                        .small()
                        .children(items);
                    body.gap(px(SPACE_3))
                        .child(v_flex().max_h(px(440.)).overflow_y_scrollbar().child(list))
                        .child(
                            h_flex().justify_end().child(
                                Button::new("rabbitmq-detail-close")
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
            "RabbitMQ 服务日志",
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
                    Ok(()) => this.set_status("已打开部署目录", StatusTone::Info),
                    Err(err) => this.set_status(format!("打开目录失败：{err}"), StatusTone::Error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn open_management_ui_by_id(
        &self,
        service_id: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(instance) = self.instances.iter().find(|i| i.service_id == service_id) else {
            return;
        };
        let url = format!("http://127.0.0.1:{}", instance.mgmt_port);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { open_url(&url) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.set_status("已打开 RabbitMQ 管理界面", StatusTone::Info),
                    Err(err) => this.set_status(format!("打开管理界面失败：{err}"), StatusTone::Error),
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
                .title("确认删除 RabbitMQ 实例")
                .width(px(480.))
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
                                        "将卸载服务 {service_id_content} 并删除本地部署目录（含 RabbitMQ 消息与 Mnesia 数据），此操作不可恢复。"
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
                            Button::new("rabbitmq-delete-confirm")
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

fn open_url(url: &str) -> Result<(), String> {
    #[cfg(windows)]
    let result = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
    #[cfg(not(windows))]
    let result = std::process::Command::new("xdg-open").arg(url).spawn();
    result
        .map(|_| ())
        .map_err(|err| format!("启动浏览器失败：{err}"))
}
