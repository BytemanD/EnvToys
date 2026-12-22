//! Nacos 模块界面层：部署配置、离线包部署、服务生命周期操作与多版本列表。
//!
//! 业务规则复用 `service` / `config_service`；本文件只维护视图状态、后台任务调度
//! 与标准组件渲染。所有子进程 / 文件选择都在后台执行器里跑，UI 线程不阻塞。

use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement,
    spinner::Spinner,
    status_bar::StatusBar,
    tag::Tag,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, Subscription, Window, div, px};

use crate::core::elevation::is_elevated;
use crate::core::command::CommandOutput;
use crate::plugins::nacos::config_service::NacosConfig;
use crate::plugins::nacos::models::{NacosInstance, ServiceStatus};
use crate::plugins::nacos::service::NacosService;

/// 状态栏消息语气。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum StatusTone {
    #[default]
    Info,
    Working,
    Success,
    Warning,
    Error,
}

/// 启停轮询间隔与最大轮次（2s × 15 = 30s 上限）。
const POLL_INTERVAL: Duration = Duration::from_secs(2);
const POLL_MAX_ROUNDS: u32 = 15;

/// 非提权下执行服务写操作时的提示文案。
const ADMIN_REQUIRED_MSG: &str = "请以管理员身份运行本应用后再操作服务";

/// Nacos 操作台视图。
pub struct NacosPanel {
    cfg: NacosConfig,
    service: NacosService,
    instances: Vec<NacosInstance>,
    selected: Option<usize>,
    /// 整表扫描 / 部署进行中（仅用于命令栏与空态提示，不再锁行按钮）。
    busy: bool,
    /// 部署阶段标记（`__deploy__`）。
    pending: Option<String>,
    /// 单行进行中的操作（服务 id + 动作）；启动 / 关闭期间承载过渡态，卸载 / 删除期间承载短时行锁。
    row_action: Option<(String, InstanceAction)>,
    /// 已选择的离线 nacos zip 包。
    picked_zip: Option<PathBuf>,
    /// 鉴权三项输入框（模块内配置，落 `app_prefs` 的 `nacos.auth.*` 键）。
    auth_key_input: Entity<InputState>,
    auth_value_input: Entity<InputState>,
    auth_secret_input: Entity<InputState>,
    _auth_events: Vec<Subscription>,
    status: String,
    status_tone: StatusTone,
}

impl NacosPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let cfg = NacosConfig::load();

        let auth_key_input = cx.new(|cx| {
            InputState::new(window, cx).default_value(cfg.auth_identity_key.clone())
        });
        let auth_value_input = cx.new(|cx| {
            InputState::new(window, cx).default_value(cfg.auth_identity_value.clone())
        });
        let auth_secret_input = cx.new(|cx| {
            InputState::new(window, cx).default_value(cfg.auth_token_secret.clone())
        });

        let auth_events = vec![
            cx.subscribe_in(
                &auth_key_input,
                window,
                |this, input, _event: &InputEvent, _window, cx| {
                    this.cfg.auth_identity_key = input.read(cx).value().trim().to_string();
                    this.cfg.save();
                    cx.notify();
                },
            ),
            cx.subscribe_in(
                &auth_value_input,
                window,
                |this, input, _event: &InputEvent, _window, cx| {
                    this.cfg.auth_identity_value = input.read(cx).value().trim().to_string();
                    this.cfg.save();
                    cx.notify();
                },
            ),
            cx.subscribe_in(
                &auth_secret_input,
                window,
                |this, input, _event: &InputEvent, _window, cx| {
                    this.cfg.auth_token_secret = input.read(cx).value().trim().to_string();
                    this.cfg.save();
                    cx.notify();
                },
            ),
        ];

        let mut this = Self {
            cfg,
            service: NacosService::default(),
            instances: Vec::new(),
            selected: None,
            busy: false,
            pending: None,
            row_action: None,
            picked_zip: None,
            auth_key_input,
            auth_value_input,
            auth_secret_input,
            _auth_events: auth_events,
            status: "就绪".into(),
            status_tone: StatusTone::Info,
        };
        this.refresh(cx);
        this
    }

    fn set_status(&mut self, text: impl Into<String>, tone: StatusTone) {
        self.status = text.into();
        self.status_tone = tone;
    }

    /// 后台扫描部署目录并查询各版本服务状态。
    ///
    /// 刷新结果以 SCM 真实状态为准：不用本地过渡态（Starting/Stopping）覆盖
    /// 实时查询到的终态；进行中行的过渡展示由动作轮询按 service_id 单行回写。
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.set_status("正在读取 Nacos 实例…", StatusTone::Working);
        cx.notify();

        self.cfg = NacosConfig::load();
        let cfg = self.cfg.clone();
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            let instances = cx
                .background_executor()
                .spawn(async move { service.list_instances(&cfg) })
                .await;
            let updated = this.update(cx, |this, cx| {
                this.instances = instances;
                this.selected = match this.selected {
                    Some(idx) if idx < this.instances.len() => Some(idx),
                    Some(_) => this.instances.len().checked_sub(1),
                    None => (!this.instances.is_empty()).then_some(0),
                };
                this.busy = false;
                this.set_status(
                    format!("共 {} 个 Nacos 实例", this.instances.len()),
                    StatusTone::Info,
                );
                cx.notify();
            });
            if updated.is_err() {
                tracing::error!("refresh: 更新 Nacos 实例列表失败");
            }
        })
        .detach();
    }

    /// 选择离线 nacos zip 压缩包（文件选择对话框，后台执行）。
    fn pick_zip(&mut self, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let picked = rfd::FileDialog::new()
                .add_filter("Nacos 离线包", &["zip"])
                .pick_file();
            let _ = this.update(cx, |this, cx| match picked {
                Some(path) => {
                    this.picked_zip = Some(path.clone());
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or_default();
                    this.set_status(format!("已选择离线包：{name}"), StatusTone::Info);
                    cx.notify();
                }
                None => {
                    this.set_status("已取消选择压缩包", StatusTone::Info);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 部署选中的离线包：解压 → 生成 xml → 安装服务。
    fn deploy(&mut self, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let Some(zip_path) = self.picked_zip.clone() else {
            self.set_status("请先选择离线 nacos zip 包", StatusTone::Info);
            cx.notify();
            return;
        };
        self.cfg = NacosConfig::load();
        if let Some(missing) = self.cfg.missing_required() {
            self.set_status(missing, StatusTone::Error);
            cx.notify();
            return;
        }
        if !is_elevated() {
            self.set_status(ADMIN_REQUIRED_MSG, StatusTone::Error);
            cx.notify();
            return;
        }

        self.pending = Some("__deploy__".to_string());
        self.set_status("正在部署 Nacos 实例…", StatusTone::Working);
        cx.notify();

        let cfg = self.cfg.clone();
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.deploy(&cfg, &zip_path) })
                .await;
            let updated = this.update(cx, |this, cx| {
                this.pending = None;
                match result {
                    Ok(instance) => {
                        this.set_status(
                            format!("已部署 Nacos {}（{}）", instance.version, instance.service_id),
                            StatusTone::Success,
                        );
                        this.refresh(cx);
                    }
                    Err(err) => {
                        this.set_status(format!("部署失败：{err}"), StatusTone::Error);
                        cx.notify();
                    }
                }
            });
            if updated.is_err() {
                tracing::error!("deploy: 更新部署结果失败");
            }
        })
        .detach();
    }

    /// 对指定实例执行 WinSW 生命周期命令（start / stop / uninstall）。
    ///
    /// 启动 / 关闭先置本地过渡态，命令成功后立即跑第一轮 status；未到终态再按
    /// 2s 间隔轮询，上限 30s。卸载不轮询，命令结束后整表刷新。
    fn run_action(&mut self, idx: usize, action: InstanceAction, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let Some(instance) = self.instances.get(idx).cloned() else {
            return;
        };
        if self.row_action.as_ref().is_some_and(|(id, _)| id == &instance.service_id) {
            return;
        }
        if instance.xml_path.trim().is_empty() {
            self.set_status("缺少 WinSW 配置文件路径", StatusTone::Error);
            cx.notify();
            return;
        }
        if !is_elevated() {
            self.set_status(ADMIN_REQUIRED_MSG, StatusTone::Error);
            cx.notify();
            return;
        }

        let xml_path = instance.xml_path.clone();
        let service_id = instance.service_id.clone();
        self.row_action = Some((service_id.clone(), action));
        let initial = match action {
            InstanceAction::Start => ServiceStatus::Starting,
            InstanceAction::Stop => ServiceStatus::Stopping,
            _ => instance.status,
        };
        self.apply_row_status(&service_id, initial, String::new());
        self.set_status(
            format!("正在 {} {}…", action.label(), service_id),
            StatusTone::Working,
        );
        cx.notify();

        let cfg = self.cfg.clone();
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            // 执行命令。Start/Stop 为 fire-and-forget：拉起后不等 CLI 收尾，终态由
            // 后续 status 轮询收敛；Uninstall 仍走阻塞封装，带回退出码与输出。
            let outcome = {
                let cfg = cfg.clone();
                let service = service.clone();
                let xml_path = xml_path.clone();
                cx.background_executor()
                    .spawn(async move {
                        match action {
                            InstanceAction::Start => {
                                ActionOutcome::Detached(service.start(&cfg, &xml_path))
                            }
                            InstanceAction::Stop => {
                                ActionOutcome::Detached(service.stop(&cfg, &xml_path))
                            }
                            InstanceAction::Uninstall => {
                                ActionOutcome::Blocked(service.uninstall(&cfg, &xml_path))
                            }
                            InstanceAction::Delete => {
                                unreachable!("delete goes through delete_instance")
                            }
                        }
                    })
                    .await
            };

            // 卸载：不轮询，命令成败直接定性，结束后整表刷新。
            if let ActionOutcome::Blocked(output) = outcome {
                let updated = this.update(cx, |this, cx| {
                    this.row_action = None;
                    if output.success() {
                        this.set_status(format!("卸载 {service_id} 完成"), StatusTone::Success);
                    } else {
                        let summary = first_line(&output.summary());
                        this.set_status(format!("卸载 {service_id}：{summary}"), StatusTone::Error);
                    }
                    cx.notify();
                    this.refresh(cx);
                });
                if updated.is_err() {
                    tracing::error!("uninstall: 更新卸载结果失败");
                }
                return;
            }

            // Start/Stop：spawn 失败仅作兜底提示，不进入终态判定。
            let spawned = match outcome {
                ActionOutcome::Detached(ok) => ok,
                ActionOutcome::Blocked(_) => unreachable!(),
            };
            let cmd_error = (!spawned).then(|| "命令进程未能启动".to_string());

            // 首轮 status 即时检测（不等轮询间隔）。
            let mut last = {
                let cfg = cfg.clone();
                let service = service.clone();
                let xml_path = xml_path.clone();
                cx.background_executor()
                    .spawn(async move { service.check_status(&cfg, &xml_path) })
                    .await
            };
            let mut rounds = 1u32;

            loop {
                let (status, detail) = last.clone();
                if is_terminal(status) || rounds >= POLL_MAX_ROUNDS {
                    break;
                }
                let updated = this.update(cx, |this, cx| {
                    this.apply_row_status(&service_id, status, detail);
                    cx.notify();
                });
                if updated.is_err() {
                    tracing::error!("poll: 更新 {service_id} 状态失败");
                }
                cx.background_executor().timer(POLL_INTERVAL).await;
                last = {
                    let cfg = cfg.clone();
                    let service = service.clone();
                    let xml_path = xml_path.clone();
                    cx.background_executor()
                        .spawn(async move { service.check_status(&cfg, &xml_path) })
                        .await
                };
                rounds += 1;
            }

            let (status, detail) = last;
            let detail_summary = first_line(&detail);
            let updated = this.update(cx, |this, cx| {
                this.row_action = None;
                this.apply_row_status(&service_id, status, detail);
                match action {
                    InstanceAction::Start => match status {
                        ServiceStatus::Running => {
                            this.set_status(format!("启动 {service_id} 完成"), StatusTone::Success)
                        }
                        ServiceStatus::Stopped => {
                            let reason = if !detail_summary.is_empty() {
                                detail_summary.clone()
                            } else if let Some(err) = cmd_error.as_ref() {
                                err.clone()
                            } else {
                                "服务未进入运行状态".to_string()
                            };
                            this.set_status(format!("启动失败：{reason}"), StatusTone::Error)
                        }
                        _ => this.set_status("启动超时，服务可能仍在启动中", StatusTone::Warning),
                    },
                    InstanceAction::Stop => match status {
                        ServiceStatus::Stopped => {
                            this.set_status(format!("关闭 {service_id} 完成"), StatusTone::Success)
                        }
                        ServiceStatus::Unknown if cmd_error.is_some() => {
                            this.set_status(
                                format!("关闭结果未知：{}", cmd_error.as_deref().unwrap_or_default()),
                                StatusTone::Warning,
                            )
                        }
                        _ => this.set_status("关闭超时，服务可能仍在停止中", StatusTone::Warning),
                    },
                    InstanceAction::Uninstall | InstanceAction::Delete => unreachable!(),
                }
                cx.notify();
            });
            if updated.is_err() {
                tracing::error!("action: 更新 {service_id} 终态失败");
            }
        })
        .detach();
    }

    /// 删除实例：先尽力卸载服务，再移除本地目录与 xml。
    fn delete_instance(&mut self, idx: usize, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let Some(instance) = self.instances.get(idx).cloned() else {
            return;
        };
        if self.row_action.as_ref().is_some_and(|(id, _)| id == &instance.service_id) {
            return;
        }
        if !is_elevated() {
            self.set_status(ADMIN_REQUIRED_MSG, StatusTone::Error);
            cx.notify();
            return;
        }
        let service_id = instance.service_id.clone();
        self.row_action = Some((service_id.clone(), InstanceAction::Delete));
        self.set_status(format!("正在删除 {}…", service_id), StatusTone::Working);
        cx.notify();

        let cfg = self.cfg.clone();
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.delete_local(&cfg, &instance) })
                .await;
            let updated = this.update(cx, |this, cx| {
                this.row_action = None;
                match result {
                    Ok(_) => this.set_status(format!("已删除 {service_id}"), StatusTone::Success),
                    Err(err) => this.set_status(format!("删除失败：{err}"), StatusTone::Error),
                }
                cx.notify();
                this.refresh(cx);
            });
            if updated.is_err() {
                tracing::error!("delete: 更新删除结果失败");
            }
        })
        .detach();
    }

    /// 按服务 id 匹配更新单行状态（轮询回写不整表覆盖）；实例已不在列表则忽略。
    fn apply_row_status(&mut self, service_id: &str, status: ServiceStatus, detail: String) {
        if let Some(inst) = self
            .instances
            .iter_mut()
            .find(|i| i.service_id == service_id)
        {
            inst.status = status;
            inst.status_detail = detail;
        }
    }

    fn select_instance(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx >= self.instances.len() {
            return;
        }
        self.selected = Some(idx);
        cx.notify();
    }
}

/// 实例生命周期操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InstanceAction {
    Start,
    Stop,
    Uninstall,
    Delete,
}

/// 命令执行结果：start/stop 为 fire-and-forget（只记 spawn 成败）；
/// uninstall 仍走阻塞封装，带回命令输出与退出码。
enum ActionOutcome {
    Detached(bool),
    Blocked(CommandOutput),
}

impl InstanceAction {
    fn label(self) -> &'static str {
        match self {
            Self::Start => "启动",
            Self::Stop => "关闭",
            Self::Uninstall => "卸载",
            Self::Delete => "删除",
        }
    }
}

impl Render for NacosPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("nacos-panel")
            .size_full()
            .flex_col()
            .overflow_hidden()
            .p_3()
            .gap_2()
            .child(self.render_command_bar(cx))
            .child(self.render_auth_group(cx))
            .child(self.render_instance_pane(cx))
            .child(self.render_status_bar(cx))
    }
}

impl NacosPanel {
    /// 命令栏：选择离线包 + 部署；右侧刷新。
    fn render_command_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let picked_label = self
            .picked_zip
            .as_ref()
            .and_then(|path| path.file_name().and_then(|n| n.to_str()).map(str::to_string))
            .unwrap_or_else(|| "选择 nacos zip 离线包".to_string());

        h_flex()
            .gap_2()
            .items_center()
            .child(
                Button::new("pick-zip")
                    .outline()
                    .icon(gpui_kit::assets::IconName::Folder)
                    .label(picked_label)
                    .on_click(cx.listener(|this, _, _, cx| this.pick_zip(cx))),
            )
            .child(
                Button::new("deploy-nacos")
                    .primary()
                    .label("部署")
                    .disabled(self.pending.is_some() || self.picked_zip.is_none())
                    .when(self.pending.as_deref() == Some("__deploy__"), |this| {
                        this.child(Spinner::new().xsmall())
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.deploy(cx))),
            )
            .child(div().flex_1())
            .child(
                Button::new("refresh-nacos")
                    .ghost()
                    .icon(gpui_kit::assets::IconName::RefreshCw)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .into_any_element()
    }

    /// 鉴权配置区块：模块内维护身份 key / value 与令牌密钥，改动即落库。
    fn render_auth_group(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .flex_shrink_0()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("鉴权配置（写入部署目录 conf/application.properties）"),
            )
            .child(auth_field("身份 Key", &self.auth_key_input))
            .child(auth_field("身份 Value", &self.auth_value_input))
            .child(auth_field("令牌密钥", &self.auth_secret_input))
            .into_any_element()
    }

    /// 实例列表：版本、服务 id、状态、目录与生命周期操作。
    fn render_instance_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut empty_text: Option<&str> = None;

        if self.busy {
            empty_text = Some("正在读取 Nacos 实例…");
        } else if self.instances.is_empty() {
            empty_text = Some("尚未部署 Nacos 实例，选择离线包后点击「部署」");
        } else {
            for (idx, instance) in self.instances.iter().enumerate() {
                rows.push(self.render_instance_row(idx, instance, cx).into_any_element());
            }
        }

        if let Some(text) = empty_text {
            rows.push(
                div()
                    .p_3()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(text)
                    .into_any_element(),
            );
        }

        v_flex()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .gap_0()
            .child(self.render_table_header(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .id("nacos-list")
                    .overflow_y_scrollbar()
                    .children(rows),
            )
            .into_any_element()
    }

    fn render_table_header(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .gap_2()
            .px_2()
            .py_0p5()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(div().w(px(110.)).child("版本"))
            .child(div().w(px(160.)).child("服务 id"))
            .child(div().w(px(80.)).child("状态"))
            .child(div().flex_1().child("部署目录"))
            .child(div().w(px(220.)).child("操作"))
            .into_any_element()
    }

    fn render_instance_row(
        &self,
        idx: usize,
        instance: &NacosInstance,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.selected == Some(idx);
        let row_busy = self
            .row_action
            .as_ref()
            .is_some_and(|(id, _)| id == &instance.service_id);
        let start_disabled = start_disabled(row_busy, instance.status);
        let stop_disabled = stop_disabled(row_busy, instance.status);
        let row_action_disabled = row_action_disabled(row_busy, instance.status);

        h_flex()
            .id(("nacos", idx))
            .gap_2()
            .px_2()
            .py_1p5()
            .items_center()
            .rounded_md()
            .border_b_1()
            .border_color(cx.theme().border)
            .when(selected, |this| this.bg(cx.theme().accent.opacity(0.12)))
            .on_click(cx.listener(move |this, _, _, cx| this.select_instance(idx, cx)))
            .child(
                div()
                    .w(px(110.))
                    .child(Tag::secondary().small().child(div().child(instance.version.clone()))),
            )
            .child(
                div()
                    .w(px(160.))
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(instance.service_id.clone()),
            )
            .child(div().w(px(80.)).child(self.render_status_tag(instance.status, cx)))
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(instance.install_dir.clone()),
            )
            .child(
                div()
                    .w(px(220.))
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new(("row-start", idx))
                            .ghost()
                            .xsmall()
                            .label("启动")
                            .disabled(start_disabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.run_action(idx, InstanceAction::Start, cx);
                            })),
                    )
                    .child(
                        Button::new(("row-stop", idx))
                            .ghost()
                            .xsmall()
                            .label("关闭")
                            .disabled(stop_disabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.run_action(idx, InstanceAction::Stop, cx);
                            })),
                    )
                    .child(
                        Button::new(("row-uninstall", idx))
                            .ghost()
                            .xsmall()
                            .label("卸载")
                            .disabled(row_action_disabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.run_action(idx, InstanceAction::Uninstall, cx);
                            })),
                    )
                    .child(
                        Button::new(("row-delete", idx))
                            .danger()
                            .xsmall()
                            .label("删除")
                            .disabled(row_action_disabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.delete_instance(idx, cx);
                            })),
                    ),
            )
    }

    fn render_status_tag(&self, status: ServiceStatus, cx: &mut Context<Self>) -> AnyElement {
        match status {
            ServiceStatus::Running => Tag::custom(
                cx.theme().success.opacity(0.15),
                cx.theme().success,
                cx.theme().success,
            )
            .child(div().child(status.label()))
            .into_any_element(),
            ServiceStatus::Starting | ServiceStatus::Stopping => Tag::custom(
                cx.theme().accent.opacity(0.15),
                cx.theme().accent,
                cx.theme().accent,
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(Spinner::new().xsmall().color(cx.theme().accent))
                    .child(div().child(status.label())),
            )
            .into_any_element(),
            ServiceStatus::Stopped => Tag::secondary()
                .child(div().child(status.label()))
                .into_any_element(),
            ServiceStatus::Unknown => Tag::custom(
                cx.theme().warning.opacity(0.15),
                cx.theme().warning,
                cx.theme().warning,
            )
            .child(div().child(status.label()))
            .into_any_element(),
        }
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let status_color = match self.status_tone {
            StatusTone::Error => cx.theme().danger,
            StatusTone::Success => cx.theme().success,
            StatusTone::Working => cx.theme().accent,
            StatusTone::Warning => cx.theme().warning,
            StatusTone::Info => cx.theme().muted_foreground,
        };
        div()
            .h(px(28.))
            .flex_shrink_0()
            .child(
                StatusBar::new()
                    .size_full()
                    .left(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .when(self.busy || self.pending.is_some() || self.row_action.is_some(), |this| {
                                this.child(Spinner::new().xsmall())
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(status_color)
                                    .child(self.status.clone()),
                            ),
                    )
                    .right(
                        h_flex()
                            .gap_2()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(div().child(format!("实例 {}", self.instances.len()))),
                    ),
            )
            .into_any_element()
    }
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().trim().to_string()
}

/// 终态：服务已运行或已停止；过渡态与未知态继续轮询。
fn is_terminal(status: ServiceStatus) -> bool {
    matches!(status, ServiceStatus::Running | ServiceStatus::Stopped)
}

/// 启动按钮禁用：本行进行中，或服务已运行 / 处于启停过渡态。
fn start_disabled(row_busy: bool, status: ServiceStatus) -> bool {
    row_busy
        || matches!(
            status,
            ServiceStatus::Running | ServiceStatus::Starting | ServiceStatus::Stopping
        )
}

/// 关闭按钮禁用：本行进行中，或服务已停止 / 处于启停过渡态。
fn stop_disabled(row_busy: bool, status: ServiceStatus) -> bool {
    row_busy
        || matches!(
            status,
            ServiceStatus::Stopped | ServiceStatus::Starting | ServiceStatus::Stopping
        )
}

/// 卸载 / 删除按钮禁用：本行进行中，或处于启停过渡态。
fn row_action_disabled(row_busy: bool, status: ServiceStatus) -> bool {
    row_busy || matches!(status, ServiceStatus::Starting | ServiceStatus::Stopping)
}

/// 鉴权输入行：固定宽度标签 + 标准输入框。
fn auth_field(label: &str, state: &Entity<InputState>) -> AnyElement {
    h_flex()
        .gap_2()
        .items_center()
        .child(div().w(px(110.)).text_xs().child(label.to_string()))
        .child(div().flex_1().child(Input::new(state)))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_matrix_by_status() {        // 本行进行中：所有行按钮均禁用，与服务状态无关。
        for status in [
            ServiceStatus::Unknown,
            ServiceStatus::Running,
            ServiceStatus::Stopped,
            ServiceStatus::Starting,
            ServiceStatus::Stopping,
        ] {
            assert!(start_disabled(true, status));
            assert!(stop_disabled(true, status));
            assert!(row_action_disabled(true, status));
        }

        // Running：启动禁用，关闭可点，卸载 / 删除可点。
        assert!(start_disabled(false, ServiceStatus::Running));
        assert!(!stop_disabled(false, ServiceStatus::Running));
        assert!(!row_action_disabled(false, ServiceStatus::Running));

        // Stopped：关闭禁用，启动可点，卸载 / 删除可点。
        assert!(!start_disabled(false, ServiceStatus::Stopped));
        assert!(stop_disabled(false, ServiceStatus::Stopped));
        assert!(!row_action_disabled(false, ServiceStatus::Stopped));

        // Unknown：启动 / 关闭 / 卸载 / 删除均可点。
        assert!(!start_disabled(false, ServiceStatus::Unknown));
        assert!(!stop_disabled(false, ServiceStatus::Unknown));
        assert!(!row_action_disabled(false, ServiceStatus::Unknown));

        // 过渡态：启停与卸载 / 删除全部禁用。
        for status in [ServiceStatus::Starting, ServiceStatus::Stopping] {
            assert!(start_disabled(false, status));
            assert!(stop_disabled(false, status));
            assert!(row_action_disabled(false, status));
        }
    }

    #[test]
    fn terminal_state_recognized_only_for_running_or_stopped() {
        assert!(is_terminal(ServiceStatus::Running));
        assert!(is_terminal(ServiceStatus::Stopped));
        assert!(!is_terminal(ServiceStatus::Starting));
        assert!(!is_terminal(ServiceStatus::Stopping));
        assert!(!is_terminal(ServiceStatus::Unknown));
    }
}
