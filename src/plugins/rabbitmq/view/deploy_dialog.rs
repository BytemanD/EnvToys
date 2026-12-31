//! 「部署 RabbitMQ 实例」弹窗：在线下载或选择本地 RabbitMQ zip + Erlang/OTP zip，
//! 指定 AMQP 端口并实时展示派生端口；弹窗自成实体，与面板异步解耦。

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _, Toggle, ToggleGroup, ToggleVariants};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Window, div, px};

use crate::components::design::{RADIUS_SM, SPACE_2, SPACE_3};
use crate::components::typography::{caption, label, muted};
use crate::core::task_center::TaskCenter;
use crate::plugins::rabbitmq::config_service::RabbitConfig;
use crate::plugins::rabbitmq::feed::{self, ArchiveKind};
use crate::plugins::rabbitmq::models::{EPMD_PORT, RabbitInstance, derived_ports};
use crate::plugins::rabbitmq::view::{RabbitPanel, deploy_task_key};

pub(super) const RMQ_KIND: ArchiveKind = ArchiveKind::RabbitMq;
pub(super) const OTP_KIND: ArchiveKind = ArchiveKind::Erlang;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeployMode {
    Online,
    Local,
}

pub(crate) struct RabbitDeployDialog {
    panel: gpui_kit::WeakEntity<RabbitPanel>,
    tasks: Entity<TaskCenter>,
    instances: Vec<RabbitInstance>,
    mode: DeployMode,
    erlang_ready: bool,
    amqp_port_input: Entity<InputState>,
    local_rabbitmq: Option<PathBuf>,
    local_erlang: Option<PathBuf>,
    error: Option<String>,
}

impl RabbitDeployDialog {
    pub fn new(
        panel: gpui_kit::WeakEntity<RabbitPanel>,
        tasks: Entity<TaskCenter>,
        cfg: RabbitConfig,
        instances: Vec<RabbitInstance>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let port = suggest_port(&cfg, &instances);
        let amqp_port_input =
            cx.new(|cx| InputState::new(window, cx).default_value(port.to_string()));
        Self {
            panel,
            tasks,
            instances,
            mode: DeployMode::Online,
            erlang_ready: cfg.erlang_ready(),
            amqp_port_input,
            local_rabbitmq: None,
            local_erlang: None,
            error: None,
        }
    }

    fn select_mode(&mut self, mode: DeployMode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.error = None;
        cx.notify();
    }

    fn pick_local(&mut self, which: LocalArchive, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = rfd::FileDialog::new()
                .add_filter("zip 归档", &["zip"])
                .pick_file();
            let _ = this.update(cx, |this, cx| match picked {
                Some(path) => {
                    match which {
                        LocalArchive::RabbitMq => this.local_rabbitmq = Some(path),
                        LocalArchive::Erlang => this.local_erlang = Some(path),
                    }
                    this.error = None;
                    cx.notify();
                }
                None => cx.notify(),
            });
        })
        .detach();
    }

    /// 校验输入并提交部署；返回 `true` 表示可以关闭弹窗。
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.error = None;
        let text = self.amqp_port_input.read(cx).value().trim().to_string();
        let port: u16 = match text.parse() {
            Ok(port) if port > 0 => port,
            _ => {
                self.error = Some("请输入 1~65535 之间的 AMQP 端口号".to_string());
                cx.notify();
                return false;
            }
        };
        if port == EPMD_PORT {
            self.error = Some(format!("{EPMD_PORT} 为 epmd 共享端口，请换一个 AMQP 端口"));
            cx.notify();
            return false;
        }
        let Some(derived) = derived_ports(port) else {
            self.error = Some("端口超出可用范围，无法派生管理 UI / 分发 / CLI 端口".to_string());
            cx.notify();
            return false;
        };
        if let Some(err) = check_port_conflict(&self.instances, port, derived) {
            self.error = Some(err);
            cx.notify();
            return false;
        }
        let (local_rabbitmq, local_erlang) = match self.mode {
            DeployMode::Online => (None, None),
            DeployMode::Local => {
                if self.local_rabbitmq.is_none()
                    || (!self.erlang_ready && self.local_erlang.is_none())
                {
                    self.error = Some(if self.erlang_ready {
                        "请先选择 RabbitMQ 便携 zip".to_string()
                    } else {
                        "请同时选择 RabbitMQ 便携 zip 与 Erlang/OTP zip".to_string()
                    });
                    cx.notify();
                    return false;
                }
                (self.local_rabbitmq.clone(), self.local_erlang.clone())
            }
        };
        if self.tasks.read(cx).has_active(&deploy_task_key(port)) {
            self.error = Some("该 AMQP 端口正在部署中，请勿重复操作".to_string());
            cx.notify();
            return false;
        }
        if let Some(panel) = self.panel.upgrade() {
            panel.update(cx, |panel, cx| {
                panel.deploy(port, local_rabbitmq, local_erlang, window, cx);
            });
        }
        true
    }
}

#[derive(Clone, Copy)]
enum LocalArchive {
    RabbitMq,
    Erlang,
}

fn check_port_conflict(
    instances: &[RabbitInstance],
    amqp_port: u16,
    derived: crate::plugins::rabbitmq::models::DerivedPorts,
) -> Option<String> {
    let mut used: Vec<(u16, u16)> = vec![(EPMD_PORT, EPMD_PORT)];
    for inst in instances {
        if let Some(d) = derived_ports(inst.amqp_port) {
            used.extend(d.ranges(inst.amqp_port));
        }
    }
    for (new_start, new_end) in derived.ranges(amqp_port) {
        for (start, end) in &used {
            if new_start <= *end && *start <= new_end {
                return Some(format!(
                    "端口区间 {new_start}-{new_end} 与已占用端口 {start}-{end} 冲突，请换一个 AMQP 端口"
                ));
            }
        }
    }
    None
}

fn suggest_port(cfg: &RabbitConfig, instances: &[RabbitInstance]) -> u16 {
    let mut port = cfg.default_port.max(1);
    loop {
        if port != EPMD_PORT
            && let Some(derived) = derived_ports(port)
            && check_port_conflict(instances, port, derived).is_none()
        {
            return port;
        }
        if port == u16::MAX {
            return cfg.default_port;
        }
        port += 1;
    }
}

impl Render for RabbitDeployDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = self.mode;
        let erlang_ready = self.erlang_ready;
        let port_text = self.amqp_port_input.read(cx).value().trim().to_string();
        let derived = port_text.parse::<u16>().ok().and_then(derived_ports);
        let derived_line = match derived {
            Some(d) => format!(
                "派生端口：管理 UI {} · 节点分发 {} · CLI 分发 {}-{}",
                d.mgmt_port, d.dist_port, d.ctl_min, d.ctl_max
            ),
            None => "派生端口：输入有效 AMQP 端口后自动计算".to_string(),
        };
        let error = self.error.clone();
        let rmq_name = file_name(&self.local_rabbitmq);
        let otp_name = file_name(&self.local_erlang);
        let weak_mode = cx.weak_entity();
        let weak_rmq = cx.weak_entity();
        let weak_otp = cx.weak_entity();

        v_flex()
            .gap(px(SPACE_3))
            .child(
                v_flex()
                    .gap(px(SPACE_2))
                    .child(label("获取方式"))
                    .child(
                        ToggleGroup::new("rabbitmq-mode-group")
                            .segmented()
                            .single()
                            .outline()
                            .small()
                            .on_click(move |states, _, cx| {
                                if let Some(ix) = states.iter().position(|&checked| checked) {
                                    let next = if ix == 0 {
                                        DeployMode::Online
                                    } else {
                                        DeployMode::Local
                                    };
                                    if let Some(view) = weak_mode.upgrade() {
                                        let _ = view.update(cx, |view, cx| {
                                            view.select_mode(next, cx);
                                        });
                                    }
                                }
                            })
                            .child(
                                Toggle::new("rabbitmq-mode-online")
                                    .label("在线下载")
                                    .checked(mode == DeployMode::Online),
                            )
                            .child(
                                Toggle::new("rabbitmq-mode-local")
                                    .label("本地离线包")
                                    .checked(mode == DeployMode::Local),
                            ),
                    )
                    .child(
                        div()
                            .px(px(SPACE_3))
                            .py(px(SPACE_2))
                            .rounded(px(RADIUS_SM))
                            .bg(cx.theme().warning.opacity(0.10))
                            .border_1()
                            .border_color(cx.theme().warning.opacity(0.25))
                            .child(muted(format!(
                                "非官方安装器：首次在线下载或提供 Erlang/OTP {} 与 RabbitMQ {} 便携 zip，仅用于本机开发测试。",
                                feed::ERLANG_VERSION,
                                feed::RABBITMQ_VERSION
                            ))
                            .color(cx.theme().warning)),
                    ),
            )
            .when(mode == DeployMode::Local, |this| {
                this.child(
                    v_flex()
                        .gap(px(SPACE_2))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(SPACE_2))
                                .child(label("RabbitMQ").w(px(100.)))
                                .child(
                                    Button::new("rabbitmq-pick-rmq")
                                        .outline()
                                        .small()
                                        .label(format!("选择包：{rmq_name}"))
                                        .on_click(move |_event, _window, cx| {
                                            if let Some(view) = weak_rmq.upgrade() {
                                                let _ = view.update(cx, |view, cx| {
                                                    view.pick_local(LocalArchive::RabbitMq, cx);
                                                });
                                            }
                                        }),
                                ),
                        )
                        .when(!erlang_ready, |this| {
                            this.child(
                                h_flex()
                                    .items_center()
                                    .gap(px(SPACE_2))
                                    .child(label("Erlang/OTP").w(px(100.)))
                                    .child(
                                        Button::new("rabbitmq-pick-otp")
                                            .outline()
                                            .small()
                                            .label(format!("选择包：{otp_name}"))
                                            .on_click(move |_event, _window, cx| {
                                                if let Some(view) = weak_otp.upgrade() {
                                                    let _ = view.update(cx, |view, cx| {
                                                        view.pick_local(LocalArchive::Erlang, cx);
                                                    });
                                                }
                                            }),
                                    ),
                            )
                        })
                        .when(erlang_ready, |this| {
                            this.child(caption(format!(
                                "共享 Erlang/OTP {} 运行时已就绪，无需再提供 Erlang 包",
                                feed::ERLANG_VERSION
                            )))
                        }),
                )
            })
            .child(
                v_flex()
                    .gap(px(SPACE_2))
                    .child(label("AMQP 端口"))
                    .child(div().w(px(140.)).child(Input::new(&self.amqp_port_input)))
                    .child(caption(derived_line))
                    .child(caption(format!(
                        "仅绑定 127.0.0.1；epmd 端口 {EPMD_PORT} 全机共享，所有实例派生端口须互不冲突"
                    ))),
            )
            .when_some(error, |this, err| {
                this.child(
                    div()
                        .px(px(SPACE_3))
                        .py(px(SPACE_2))
                        .rounded(px(RADIUS_SM))
                        .bg(cx.theme().danger.opacity(0.10))
                        .border_1()
                        .border_color(cx.theme().danger.opacity(0.25))
                        .child(muted(err).color(cx.theme().danger)),
                )
            })
            .child(muted(
                "部署仅解包并生成 WinSW 服务配置与 rabbitmq.conf；不修改系统 PATH、不注册 Erlang 原生服务。",
            ))
    }
}

fn file_name(path: &Option<PathBuf>) -> String {
    path.as_ref()
        .and_then(|p| p.file_name().and_then(|n| n.to_str()))
        .unwrap_or("未选择")
        .to_string()
}

/// 提供给弹窗 footer 的工厂：组合确认与取消按钮，Enter 也可触发确认。
pub(crate) fn build_dialog(
    view: Entity<RabbitDeployDialog>,
) -> impl Fn(gpui_kit::component::dialog::Dialog, &mut Window, &mut App) -> gpui_kit::component::dialog::Dialog
       + 'static {
    move |dialog, _window, _cx| {
        let view_ok = view.clone();
        let view_content = view.clone();
        let view_confirm = view.clone();
        dialog
            .title("部署 RabbitMQ 实例")
            .width(px(600.))
            .on_ok(move |_event, window, cx| {
                view_ok.update(cx, |view, cx| view.confirm(window, cx))
            })
            .content(move |body, _window, _cx| body.child(view_content.clone()))
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|b| b.outline().small().label("取消")))
                    .child(DialogAction::new().child(
                        Button::new("rabbitmq-deploy-confirm")
                            .primary()
                            .small()
                            .label("部署")
                            .on_click(move |_event, window, cx| {
                                let ok = view_confirm.update(cx, |view, cx| view.confirm(window, cx));
                                if ok {
                                    window.close_dialog(cx);
                                }
                            }),
                    )),
            )
    }
}
