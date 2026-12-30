//! Redis 模块界面层：双来源部署弹窗、WinSW 服务生命周期、列表与状态栏。
//!
//! 下载、解包、子进程与文件选择都在后台执行器里跑；耗时操作登记到应用级 TaskCenter，
//! 终态发 Notification 并写 operation_log。

mod deploy_dialog;
mod detail;
mod render;

use std::path::PathBuf;
use std::time::Instant;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::table::TableState;
use gpui_kit::prelude::*;
use gpui_kit::{App, AsyncWindowContext, Context, Entity, Subscription, Window};

use crate::components::design::StatusTone;
use crate::core::elevation::is_elevated;
use crate::core::operation_log;
use crate::core::task_center::TaskCenter;
use crate::core::winsw::{
    POLL_INTERVAL, POLL_TIMEOUT, SETTLE_TIMEOUT, display_status_during_action, first_line,
    is_non_terminal, is_success_terminal, should_continue_polling,
};
use crate::plugins::redis::config_service::RedisConfig;
use crate::plugins::redis::models::{
    ActionOutcome, InstanceAction, RedisInstance, RedisSource, ServiceStatus,
};
use crate::plugins::redis::service::RedisService;
use crate::plugins::redis::table::RedisTableDelegate;

const ADMIN_REQUIRED_MSG: &str = "请以管理员身份运行本应用后再操作服务";

pub struct RedisPanel {
    tasks: Entity<TaskCenter>,
    cfg: RedisConfig,
    service: RedisService,
    instances: Vec<RedisInstance>,
    busy: bool,
    /// 部署任务键：`deploy:<source>:<version>`。
    pub(crate) pending: Option<String>,
    /// (service_id, action)
    pub(crate) row_action: Option<(String, InstanceAction)>,
    /// 列表过滤词（版本 / 来源 / 端口 / 服务 id）。
    query: Entity<gpui_kit::component::input::InputState>,
    _query_events: Subscription,
    table_state: Entity<TableState<RedisTableDelegate>>,
    status: String,
    status_tone: StatusTone,
}

impl RedisPanel {
    pub fn new(tasks: Entity<TaskCenter>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        use gpui_kit::component::input::{InputEvent, InputState};

        let query = cx.new(|cx| InputState::new(window, cx).placeholder("过滤版本 / 来源 / 端口…"));
        let query_events = cx.subscribe_in(
            &query,
            window,
            |this, _input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.refresh_table(cx);
                    cx.notify();
                }
            },
        );
        let panel_entity = cx.entity();
        let table_state = cx.new(|cx| {
            TableState::new(RedisTableDelegate::new(panel_entity.downgrade()), window, cx)
        });

        let mut this = Self {
            tasks,
            cfg: RedisConfig::load(),
            service: RedisService::default(),
            instances: Vec::new(),
            busy: false,
            pending: None,
            row_action: None,
            query,
            _query_events: query_events,
            table_state,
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

    pub(crate) fn status_snapshot(&self) -> (String, StatusTone, bool) {
        (
            self.status.clone(),
            self.status_tone,
            self.busy || self.pending.is_some() || self.row_action.is_some(),
        )
    }

    /// 按过滤词返回当前可见实例。
    pub(super) fn visible_instances(&self, cx: &App) -> Vec<RedisInstance> {
        let query = self.query.read(cx).value().trim().to_ascii_lowercase();
        self.instances
            .iter()
            .filter(|inst| {
                if query.is_empty() {
                    return true;
                }
                format!(
                    "{} {} {} {} {}",
                    inst.version,
                    inst.source.short_label(),
                    inst.source.label(),
                    inst.port,
                    inst.service_id
                )
                .to_ascii_lowercase()
                .contains(&query)
            })
            .cloned()
            .collect()
    }

    fn refresh_table(&mut self, cx: &mut Context<Self>) {
        let _ = self.table_state.update(cx, |table, cx| table.refresh(cx));
    }

    /// 后台自动对账：仅刷新实例状态，不改写状态栏。
    pub(crate) fn refresh_current(&mut self, cx: &mut Context<Self>) {
        self.refresh_inner(true, cx);
    }

    pub(crate) fn refresh_current_force(&mut self, cx: &mut Context<Self>) {
        self.refresh_inner(false, cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_inner(false, cx);
    }

    fn refresh_inner(&mut self, silent: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        if !silent {
            self.set_status("正在读取 Redis 实例…", StatusTone::Working);
        }
        cx.notify();

        self.cfg = RedisConfig::load();
        let cfg = self.cfg.clone();
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            let instances = cx
                .background_executor()
                .spawn(async move { service.list_instances(&cfg) })
                .await;
            let updated = this.update(cx, |this, cx| {
                this.instances = instances;
                if let Some((id, action)) = this.row_action.clone()
                    && action.is_transition()
                {
                    this.apply_row_status(&id, action.transitional_status(), String::new());
                }
                this.busy = false;
                if !silent {
                    this.set_status(
                        format!("共 {} 个 Redis 实例", this.instances.len()),
                        StatusTone::Info,
                    );
                }
                this.refresh_table(cx);
                cx.notify();
            });
            if updated.is_err() {
                tracing::error!("refresh: 更新 Redis 实例列表失败");
            }
        })
        .detach();
    }

    /// 打开部署弹窗：弹窗内选择来源（社区 zip / Memurai MSI）、版本、端口或本地包。
    pub(super) fn open_deploy_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.cfg = RedisConfig::load();
        let tasks = self.tasks.clone();
        let cfg = self.cfg.clone();
        let instances = self.instances.clone();
        let weak = cx.weak_entity();
        let view = cx.new(|cx| {
            deploy_dialog::RedisDeployDialog::new(weak, tasks, cfg, instances, window, cx)
        });
        window.open_dialog(cx, deploy_dialog::build_dialog(view));
    }

    /// 部署：来源由用户选择；本地包不删除用户文件，在线下载包安装后按保留策略处理。
    pub(super) fn deploy(
        &mut self,
        source: RedisSource,
        version: String,
        local_archive: Option<PathBuf>,
        port: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending.is_some() {
            return;
        }
        if !is_elevated() {
            self.set_status(ADMIN_REQUIRED_MSG, StatusTone::Error);
            cx.notify();
            return;
        }
        let key = deploy_task_key(source, &version);
        if self.tasks.read(cx).has_active(&key) {
            self.set_status("该来源版本正在部署中，请稍候", StatusTone::Warning);
            cx.notify();
            return;
        }
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start(
                "Redis",
                format!("部署 {} {version}", source.short_label()),
                key.clone(),
                cx,
            )
        });
        self.pending = Some(key);
        self.set_status(
            format!("正在部署 {} {version}（端口 {port}）…", source.short_label()),
            StatusTone::Working,
        );
        self.refresh_table(cx);
        cx.notify();

        let cfg = self.cfg.clone();
        let service = self.service.clone();
        let tasks = self.tasks.clone();
        let offline = local_archive.is_some();
        cx.spawn_in(window, async move |this, cx| {
            let result: Result<RedisInstance, String> = cx
                .background_executor()
                .spawn(async move {
                    let archive = match local_archive {
                        Some(path) => path,
                        None => service.prepare_online_archive(&cfg, source, &version)?,
                    };
                    let instance = service.deploy(&cfg, &archive, source, port)?;
                    if !offline {
                        crate::core::download_store::delete_after_install(&archive);
                    }
                    Ok(instance)
                })
                .await;
            let (ok, message, err_detail) = match &result {
                Ok(inst) => (
                    true,
                    format!(
                        "已部署 {} {}（{}，端口 {}）",
                        inst.source.short_label(),
                        inst.version,
                        inst.service_id,
                        inst.port
                    ),
                    String::new(),
                ),
                Err(err) => (false, format!("部署失败：{err}"), err.clone()),
            };
            operation_log::record_outcome(
                "Redis",
                if offline { "部署" } else { "在线部署" },
                result.as_ref().map(|i| i.service_id.as_str()).unwrap_or(""),
                ok,
                &message,
                &err_detail,
            );
            finish_task(&tasks, task_id, ok, &message, cx);
            let updated = this.update(cx, |this, cx| {
                this.pending = None;
                this.set_status(
                    message.clone(),
                    if ok { StatusTone::Success } else { StatusTone::Error },
                );
                this.refresh(cx);
                cx.notify();
            });
            if updated.is_err() {
                tracing::error!("deploy: 更新 Redis 部署结果失败");
            }
        })
        .detach();
    }

    pub(super) fn run_action_by_id(
        &mut self,
        service_id: &str,
        action: InstanceAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(idx) = self.instances.iter().position(|i| i.service_id == service_id) {
            self.run_action(idx, action, window, cx);
        }
    }

    pub(super) fn run_action(
        &mut self,
        idx: usize,
        action: InstanceAction,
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
        if instance.xml_path.trim().is_empty()
            && !matches!(action, InstanceAction::Install | InstanceAction::Uninstall)
        {
            self.set_status("缺少 WinSW 配置文件路径", StatusTone::Error);
            cx.notify();
            return;
        }
        if !is_elevated() {
            self.set_status(ADMIN_REQUIRED_MSG, StatusTone::Error);
            cx.notify();
            return;
        }
        let key = instance_task_key(&instance.service_id);
        if self.tasks.read(cx).has_active(&key) {
            self.set_status(
                format!("{} 正在进行其他操作，请稍候", instance.service_id),
                StatusTone::Warning,
            );
            cx.notify();
            return;
        }
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start(
                "Redis",
                format!("{} {}", action.label(), instance.service_id),
                key,
                cx,
            )
        });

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
        self.refresh_table(cx);
        cx.notify();

        let cfg = self.cfg.clone();
        let service = self.service.clone();
        let target_instance = instance.clone();
        let tasks = self.tasks.clone();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = {
                let cfg = cfg.clone();
                let service = service.clone();
                let xml_path = xml_path.clone();
                let target_instance = target_instance.clone();
                cx.background_executor()
                    .spawn(async move {
                        match action {
                            InstanceAction::Start => {
                                ActionOutcome::Detached(service.start(&cfg, &xml_path))
                            }
                            InstanceAction::Stop => {
                                ActionOutcome::Detached(service.stop(&cfg, &xml_path))
                            }
                            InstanceAction::Install => {
                                ActionOutcome::Blocked(service.install(&cfg, &target_instance))
                            }
                            InstanceAction::Uninstall => {
                                ActionOutcome::Blocked(service.uninstall(&cfg, &target_instance))
                            }
                            InstanceAction::Delete => unreachable!("delete goes through delete_instance"),
                        }
                    })
                    .await
            };

            if let ActionOutcome::Blocked(output) = outcome {
                let verb = action.label();
                let ok = output.success();
                let detail = output.summary();
                let message = if ok {
                    format!("{verb} {service_id} 完成")
                } else {
                    format!("{verb} {service_id}：{}", first_line(&detail))
                };
                operation_log::record_outcome("Redis", verb, &service_id, ok, &message, &detail);
                finish_task(&tasks, task_id, ok, &message, cx);
                let updated = this.update(cx, |this, cx| {
                    this.row_action = None;
                    this.set_status(
                        message,
                        if ok { StatusTone::Success } else { StatusTone::Error },
                    );
                    this.refresh(cx);
                });
                if updated.is_err() {
                    tracing::error!("{service_id}: 更新 Redis {} 结果失败", action.label());
                }
                return;
            }

            let spawned = match outcome {
                ActionOutcome::Detached(ok) => ok,
                ActionOutcome::Blocked(_) => unreachable!(),
            };
            if !spawned {
                let reason = "命令进程未能启动";
                operation_log::record_failure("Redis", action.label(), &service_id, reason, reason);
                finish_task(&tasks, task_id, false, reason, cx);
                let updated = this.update(cx, |this, cx| {
                    this.row_action = None;
                    this.apply_row_status(&service_id, ServiceStatus::Unknown, reason.to_string());
                    let tone = match action {
                        InstanceAction::Start => StatusTone::Error,
                        InstanceAction::Stop => StatusTone::Warning,
                        _ => StatusTone::Error,
                    };
                    this.set_status(format!("{}失败：{reason}", action.label()), tone);
                    this.refresh_table(cx);
                    cx.notify();
                });
                if updated.is_err() {
                    tracing::error!("action: 更新 {service_id} spawn 失败状态失败");
                }
                return;
            }

            let started_at = Instant::now();
            let mut last = {
                let cfg = cfg.clone();
                let service = service.clone();
                let xml_path = xml_path.clone();
                cx.background_executor()
                    .spawn(async move { service.check_status(&cfg, &xml_path) })
                    .await
            };

            loop {
                let (status, detail) = last.clone();
                let elapsed = started_at.elapsed();
                if !should_continue_polling(action, status, elapsed, POLL_TIMEOUT) {
                    break;
                }
                let display = display_status_during_action(action, status, elapsed);
                let updated = this.update(cx, |this, cx| {
                    this.apply_row_status(&service_id, display, detail);
                    this.refresh_table(cx);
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
            }

            let (status, detail) = last;
            let final_status =
                display_status_during_action(action, status, started_at.elapsed());
            let detail_summary = first_line(&detail);
            let needs_settle = !is_success_terminal(action, final_status);
            let ok = match action {
                InstanceAction::Start => final_status == ServiceStatus::Running,
                InstanceAction::Stop => final_status == ServiceStatus::Stopped,
                _ => true,
            };
            let message = match action {
                InstanceAction::Start if ok => format!("启动 {service_id} 完成"),
                InstanceAction::Start if final_status == ServiceStatus::Stopped => {
                    let reason = if !detail_summary.is_empty() {
                        detail_summary.clone()
                    } else {
                        "服务未进入运行状态".to_string()
                    };
                    format!("启动失败：{reason}")
                }
                InstanceAction::Start => "启动超时，服务可能仍在启动中".to_string(),
                InstanceAction::Stop if ok => format!("关闭 {service_id} 完成"),
                InstanceAction::Stop if final_status == ServiceStatus::Running => {
                    format!("关闭未完成，{service_id} 仍在运行")
                }
                InstanceAction::Stop => "关闭超时，服务可能仍在停止中".to_string(),
                _ => format!("{} {service_id} 完成", action.label()),
            };
            let tone = if ok {
                StatusTone::Success
            } else if matches!(action, InstanceAction::Stop) {
                StatusTone::Warning
            } else {
                StatusTone::Error
            };
            operation_log::record_outcome(
                "Redis",
                action.label(),
                &service_id,
                ok,
                &message,
                &detail_summary,
            );
            finish_task(&tasks, task_id, ok, &message, cx);
            let updated = this.update(cx, |this, cx| {
                this.row_action = None;
                this.apply_row_status(&service_id, final_status, detail);
                this.set_status(message, tone);
                this.refresh_table(cx);
                if needs_settle {
                    this.spawn_settle_poll(
                        action,
                        service_id.clone(),
                        xml_path.clone(),
                        cfg.clone(),
                        service.clone(),
                        cx,
                    );
                }
                cx.notify();
            });
            if updated.is_err() {
                tracing::error!("action: 更新 {service_id} 终态失败");
            }
        })
        .detach();
    }

    fn spawn_settle_poll(
        &mut self,
        action: InstanceAction,
        service_id: String,
        xml_path: String,
        cfg: RedisConfig,
        service: RedisService,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let deadline = Instant::now() + SETTLE_TIMEOUT;
            loop {
                cx.background_executor().timer(POLL_INTERVAL).await;
                if Instant::now() >= deadline {
                    break;
                }
                let (status, detail) = {
                    let cfg = cfg.clone();
                    let service = service.clone();
                    let xml_path = xml_path.clone();
                    cx.background_executor()
                        .spawn(async move { service.check_status(&cfg, &xml_path) })
                        .await
                };
                let done = is_success_terminal(action, status) || !is_non_terminal(status);
                let updated = this.update(cx, |this, cx| {
                    this.apply_row_status(&service_id, status, detail);
                    this.refresh_table(cx);
                    cx.notify();
                });
                if updated.is_err() || done {
                    break;
                }
            }
        })
        .detach();
    }


    pub(super) fn delete_instance(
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
        if !is_elevated() {
            self.set_status(ADMIN_REQUIRED_MSG, StatusTone::Error);
            cx.notify();
            return;
        }
        let key = instance_task_key(&instance.service_id);
        if self.tasks.read(cx).has_active(&key) {
            self.set_status(
                format!("{} 正在进行其他操作，请稍候", instance.service_id),
                StatusTone::Warning,
            );
            cx.notify();
            return;
        }
        let service_id = instance.service_id.clone();
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start("Redis", format!("删除 {service_id}"), key, cx)
        });
        self.row_action = Some((service_id.clone(), InstanceAction::Delete));
        self.set_status(format!("正在删除 {service_id}…"), StatusTone::Working);
        self.refresh_table(cx);
        cx.notify();

        let cfg = self.cfg.clone();
        let service = self.service.clone();
        let tasks = self.tasks.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.delete_local(&cfg, &instance) })
                .await;
            let (ok, message, err_detail) = match &result {
                Ok(()) => (true, format!("已删除 {service_id}"), String::new()),
                Err(err) => (false, format!("删除失败：{err}"), err.clone()),
            };
            operation_log::record_outcome(
                "Redis",
                "删除实例",
                &service_id,
                ok,
                &message,
                &err_detail,
            );
            finish_task(&tasks, task_id, ok, &message, cx);
            let updated = this.update(cx, |this, cx| {
                this.row_action = None;
                this.set_status(
                    message,
                    if ok { StatusTone::Success } else { StatusTone::Error },
                );
                this.refresh(cx);
            });
            if updated.is_err() {
                tracing::error!("delete: 更新 Redis 删除结果失败");
            }
        })
        .detach();
    }

    fn apply_row_status(&mut self, service_id: &str, status: ServiceStatus, detail: String) {
        if let Some(inst) = self.instances.iter_mut().find(|i| i.service_id == service_id) {
            inst.status = status;
            inst.status_detail = detail;
        }
    }
}

pub(super) fn deploy_task_key(source: RedisSource, version: &str) -> String {
    format!("deploy:{}:{}", source.code(), version)
}

pub(super) fn instance_task_key(service_id: &str) -> String {
    format!("redis:{service_id}")
}

/// 终态统一收尾：更新任务中心并发桌面通知。
fn finish_task(
    tasks: &Entity<TaskCenter>,
    id: u64,
    ok: bool,
    message: &str,
    cx: &mut AsyncWindowContext,
) {
    tasks.update(cx, |tasks, cx| {
        if ok {
            tasks.succeed(id, message.to_string(), cx);
        } else {
            tasks.fail(id, message.to_string(), cx);
        }
    });
    let _ = cx.update(|window, cx| {
        window.push_notification(
            if ok {
                Notification::success(message.to_string())
            } else {
                Notification::error(message.to_string())
            },
            cx,
        );
    });
}

impl Render for RedisPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_view(cx)
    }
}
