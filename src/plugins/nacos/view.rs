//! Nacos 模块界面层：部署配置、离线包部署、服务生命周期操作与多版本列表。
//!
//! 业务规则复用 `service` / `config_service`；本文件只维护视图状态、后台任务调度
//! 与标准组件渲染。所有子进程 / 文件选择都在后台执行器里跑，UI 线程不阻塞。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable,
    button::{Button, ButtonVariants as _},
    dialog::{DialogAction, DialogClose, DialogFooter},
    h_flex,
    input::{Input, InputEvent, InputState},
    spinner::Spinner,
    table::{DataTable, TableEvent, TableState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, Subscription, Window, div, px};

use crate::components::design::{
    EmptyState, ListSkeleton, RADIUS_SM, SPACE_1, SPACE_2, SPACE_3, SharedRowSelection,
    StatusTone, TopProgress, row_selection,
};
use crate::components::ModuleStatus;
use crate::components::typography::{caption, label, muted};
use crate::components::icons;
use crate::core::debounce::{DebouncedSave, DebouncedSaveHost, schedule_debounced_save};
use crate::core::elevation::is_elevated;
use crate::core::task_center::{TaskCenter, finish_task};
use crate::core::winsw::{
    POLL_INTERVAL, POLL_TIMEOUT, SETTLE_TIMEOUT, display_status_during_action,
    is_non_terminal, is_success_terminal, should_continue_polling,
};
use crate::plugins::nacos::config_service::NacosConfig;
use crate::plugins::nacos::models::{ActionOutcome, InstanceAction, NacosInstance, ServiceStatus};
use crate::plugins::nacos::service::NacosService;
use crate::plugins::nacos::table::NacosTableDelegate;

/// 非提权下执行服务写操作时的提示文案。
const ADMIN_REQUIRED_MSG: &str = "请以管理员身份运行本应用后再操作服务";
/// 鉴权输入框编辑后的落盘防抖时长。
const SAVE_DEBOUNCE: Duration = Duration::from_millis(300);

/// Nacos 操作台视图。
pub struct NacosPanel {
    cfg: NacosConfig,
    service: NacosService,
    tasks: Entity<TaskCenter>,
    pub(super) instances: Vec<NacosInstance>,
    /// 整表扫描 / 部署进行中（仅用于命令栏与空态提示，不再锁行按钮）。
    pub(super) busy: bool,
    /// 部署阶段标记（`__deploy__`）。
    pub(super) pending: Option<String>,
    /// 单行进行中的操作（服务 id + 动作）；启动 / 关闭期间承载过渡态，卸载 / 删除期间承载短时行锁。
    pub(super) row_action: Option<(String, InstanceAction)>,
    /// 已选择的离线 nacos zip 包。
    picked_zip: Option<PathBuf>,
    /// 表格状态（DataTable 管理行渲染、选中与滚动）。
    table_state: Entity<TableState<NacosTableDelegate>>,
    /// 行点击的选中行号，与表格委托共享。
    table_selection: SharedRowSelection,
    _table_events: Subscription,
    /// 鉴权三项输入框（模块内配置，落 `app_prefs` 的 `nacos.auth.*` 键）。
    auth_key_input: Entity<InputState>,
    auth_value_input: Entity<InputState>,
    auth_secret_input: Entity<InputState>,
    _auth_events: Vec<Subscription>,
    status: ModuleStatus,
    debounced_save: DebouncedSave,
}

impl DebouncedSaveHost for NacosPanel {
    fn debounced_save(&self) -> &DebouncedSave {
        &self.debounced_save
    }
}

impl NacosPanel {
    pub fn new(tasks: Entity<TaskCenter>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let cfg = NacosConfig::load();

        let auth_key_input =
            cx.new(|cx| InputState::new(window, cx).default_value(cfg.auth_identity_key.clone()));
        let auth_value_input =
            cx.new(|cx| InputState::new(window, cx).default_value(cfg.auth_identity_value.clone()));
        let auth_secret_input =
            cx.new(|cx| InputState::new(window, cx).default_value(cfg.auth_token_secret.clone()));

        let auth_events = vec![
            cx.subscribe_in(
                &auth_key_input,
                window,
                |this, input, event: &InputEvent, _window, cx| {
                    let flush = matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. });
                    if !flush && !matches!(event, InputEvent::Change) {
                        return;
                    }
                    this.cfg.auth_identity_key = input.read(cx).value().to_string();
                    schedule_debounced_save(
                        &mut this.debounced_save,
                        cx,
                        if flush { Duration::ZERO } else { SAVE_DEBOUNCE },
                        |this| this.cfg.clone(),
                        |cfg| cfg.save(),
                    );
                    cx.notify();
                },
            ),
            cx.subscribe_in(
                &auth_value_input,
                window,
                |this, input, event: &InputEvent, _window, cx| {
                    let flush = matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. });
                    if !flush && !matches!(event, InputEvent::Change) {
                        return;
                    }
                    this.cfg.auth_identity_value = input.read(cx).value().to_string();
                    schedule_debounced_save(
                        &mut this.debounced_save,
                        cx,
                        if flush { Duration::ZERO } else { SAVE_DEBOUNCE },
                        |this| this.cfg.clone(),
                        |cfg| cfg.save(),
                    );
                    cx.notify();
                },
            ),
            cx.subscribe_in(
                &auth_secret_input,
                window,
                |this, input, event: &InputEvent, _window, cx| {
                    let flush = matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. });
                    if !flush && !matches!(event, InputEvent::Change) {
                        return;
                    }
                    this.cfg.auth_token_secret = input.read(cx).value().to_string();
                    schedule_debounced_save(
                        &mut this.debounced_save,
                        cx,
                        if flush { Duration::ZERO } else { SAVE_DEBOUNCE },
                        |this| this.cfg.clone(),
                        |cfg| cfg.save(),
                    );
                    cx.notify();
                },
            ),
        ];

        let panel_entity = cx.entity();
        let table_selection: SharedRowSelection = row_selection();
        let table_state = cx.new(|cx| {
            TableState::new(
                NacosTableDelegate::new(panel_entity.downgrade(), table_selection.clone()),
                window,
                cx,
            )
            .row_selectable(true)
        });
        let table_events = cx.subscribe_in(
            &table_state,
            window,
            |this, _table, event: &TableEvent, _window, cx| {
                match event {
                    TableEvent::SelectRow(ix) => this.table_selection.set(Some(*ix)),
                    TableEvent::ClearSelection => this.table_selection.set(None),
                    _ => {}
                }
                cx.notify();
            },
        );

        let mut this = Self {
            cfg,
            service: NacosService::default(),
            tasks,
            instances: Vec::new(),
            busy: false,
            pending: None,
            row_action: None,
            picked_zip: None,
            table_state,
            table_selection,
            _table_events: table_events,
            auth_key_input,
            auth_value_input,
            auth_secret_input,
            _auth_events: auth_events,
            status: ModuleStatus::idle(),
            debounced_save: DebouncedSave::default(),
        };
        this.refresh(cx);
        this
    }

    fn set_status(&mut self, text: impl Into<String>, tone: StatusTone) {
        self.status.summarize(text, tone);
    }

    fn begin_activity(&mut self, text: impl Into<String>) {
        self.status.begin(text);
    }

    fn settle(&mut self) {
        self.status.settle();
    }

    fn settle_to(&mut self, text: impl Into<String>, tone: StatusTone) {
        self.status.settle_to(text, tone);
    }

    pub(crate) fn status_snapshot(&self) -> (String, StatusTone, bool) {
        (
            self.status.text().to_string(),
            self.status.tone(),
            self.status.busy() || self.busy || self.pending.is_some() || self.row_action.is_some(),
        )
    }

    /// 后台扫描部署目录并查询各版本服务状态。
    ///
    /// 刷新结果以 SCM 真实状态为准：不用本地过渡态（Starting/Stopping）覆盖
    /// 实时查询到的终态；进行中行的过渡展示由动作轮询按 service_id 单行回写。
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_inner(false, cx);
    }

    /// 后台自动对账：刷新实例状态但不改写状态栏文案。
    pub(crate) fn refresh_quiet(&mut self, cx: &mut Context<Self>) {
        self.refresh_inner(true, cx);
    }

    fn refresh_inner(&mut self, silent: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        if !silent {
            self.set_status("正在读取 Nacos 实例…", StatusTone::Working);
        }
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
                this.instances = instances.clone();
                // 刷新整表时若启停动作仍在进行，以本地过渡态覆盖实时快照，
                // 避免旧状态提前放开按钮或与动作轮询互相打架。
                if let Some((id, action)) = this.row_action.clone() {
                    if action.is_transition() {
                        this.apply_row_status(&id, action.transitional_status(), String::new());
                    }
                }
                this.busy = false;
                if !silent {
                    this.set_status(
                        format!("共 {} 个 Nacos 实例", this.instances.len()),
                        StatusTone::Info,
                    );
                }
                // 通知 DataTable 重新渲染；行数据由 delegate 通过 WeakEntity 回读 NacosPanel。
                let _ = this.table_state.update(cx, |table, cx| {
                    table.refresh(cx);
                });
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
    fn deploy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let Some(zip_path) = self.picked_zip.clone() else {
            self.set_status("请先选择离线 nacos zip 包", StatusTone::Info);
            cx.notify();
            return;
        };
        self.cfg = NacosConfig::load();
        if !is_elevated() {
            self.set_status(ADMIN_REQUIRED_MSG, StatusTone::Error);
            cx.notify();
            return;
        }

        self.pending = Some("__deploy__".to_string());
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start("Nacos", "部署 Nacos 实例", "nacos:deploy", cx)
        });
        self.begin_activity("正在部署 Nacos 实例…");
        cx.notify();

        let cfg = self.cfg.clone();
        let service = self.service.clone();
        let tasks = self.tasks.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.deploy(&cfg, &zip_path) })
                .await;
            let (ok, msg) = match &result {
                Ok(instance) => {
                    let summary = format!(
                        "已部署 Nacos {}（{}）",
                        instance.version, instance.service_id
                    );
                    crate::core::operation_log::record_outcome(
                        "Nacos",
                        "部署",
                        &instance.service_id,
                        true,
                        &summary,
                        &instance.install_dir,
                    );
                    (true, summary)
                }
                Err(err) => {
                    crate::core::operation_log::record_outcome(
                        "Nacos", "部署", "", false, "部署失败", err,
                    );
                    (false, format!("部署失败：{err}"))
                }
            };
            finish_task(&tasks, task_id, ok, msg.clone(), cx);
            let updated = this.update(cx, |this, cx| {
                this.pending = None;
                match result {
                    Ok(_) => {
                        this.settle();
                        this.refresh(cx);
                    }
                    Err(_) => {
                        this.settle_to(msg, StatusTone::Error);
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
        // 安装支持按实例记录重建 xml，卸载支持 SCM 兜底，不要求 xml 路径非空；
        // 启动 / 关闭仍必须有 xml。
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

        let xml_path = instance.xml_path.clone();
        let service_id = instance.service_id.clone();
        let key = format!("nacos:{service_id}");
        if self.tasks.read(cx).has_active(&key) {
            self.set_status(
                format!("{service_id} 正在进行其他操作，请稍候"),
                StatusTone::Warning,
            );
            cx.notify();
            return;
        }
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start(
                "Nacos",
                format!("{} {}", action.label(), service_id),
                key,
                cx,
            )
        });
        self.row_action = Some((service_id.clone(), action));
        let initial = match action {
            InstanceAction::Start => ServiceStatus::Starting,
            InstanceAction::Stop => ServiceStatus::Stopping,
            _ => instance.status,
        };
        self.apply_row_status(&service_id, initial, String::new());
        self.begin_activity(format!("正在 {} {}…", action.label(), service_id));
        cx.notify();

        let cfg = self.cfg.clone();
        let service = self.service.clone();
        let target_instance = instance.clone();
        let tasks = self.tasks.clone();
        cx.spawn_in(window, async move |this, cx| {
            // 执行命令。Start/Stop 为 fire-and-forget：拉起后不等 CLI 收尾，终态由
            // 后续 status 轮询收敛；Install / Uninstall 走阻塞封装，带回退出码与输出。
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
                            InstanceAction::Delete => {
                                unreachable!("delete goes through delete_instance")
                            }
                        }
                    })
                    .await
            };

            // 安装 / 卸载：不轮询，命令成败直接定性，结束后整表刷新。
            if let ActionOutcome::Blocked(output) = outcome {
                let verb = action.label();
                let ok = output.success();
                let detail = output.summary();
                let message = if ok {
                    format!("{verb} {service_id} 完成")
                } else {
                    format!("{verb} {service_id}：{}", first_line(&detail))
                };
                crate::core::operation_log::record_outcome(
                    "Nacos", verb, &service_id, ok, &message, &detail,
                );
                finish_task(&tasks, task_id, ok, message.clone(), cx);
                let updated = this.update(cx, |this, cx| {
                    this.row_action = None;
                    if ok {
                        this.settle();
                    } else {
                        this.settle_to(message, StatusTone::Error);
                    }
                    cx.notify();
                    this.refresh(cx);
                });
                if updated.is_err() {
                    tracing::error!("uninstall: 更新卸载结果失败");
                }
                return;
            }

            // Start/Stop：spawn 失败直接定性，不进入状态轮询。
            let spawned = match outcome {
                ActionOutcome::Detached(ok) => ok,
                ActionOutcome::Blocked(_) => unreachable!(),
            };
            if !spawned {
                let reason = "命令进程未能启动";
                let (message, tone) = match action {
                    InstanceAction::Start => (format!("启动失败：{reason}"), StatusTone::Error),
                    InstanceAction::Stop => {
                        (format!("关闭结果未知：{reason}"), StatusTone::Warning)
                    }
                    _ => (format!("{}失败：{reason}", action.label()), StatusTone::Error),
                };
                crate::core::operation_log::record_failure(
                    "Nacos", action.label(), &service_id, &message, reason,
                );
                finish_task(&tasks, task_id, false, message.clone(), cx);
                let updated = this.update(cx, |this, cx| {
                    this.row_action = None;
                    this.apply_row_status(
                        &service_id,
                        ServiceStatus::Unknown,
                        reason.to_string(),
                    );
                    this.settle_to(message, tone);
                    cx.notify();
                });
                if updated.is_err() {
                    tracing::error!("action: 更新 {service_id} spawn 失败状态失败");
                }
                return;
            }

            let started_at = Instant::now();
            // 首轮 status 即时检测（不等轮询间隔）。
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
                // 宽限期内仍报旧终态时，界面维持过渡态，不提前放开启停按钮。
                let display = display_status_during_action(action, status, elapsed);
                let updated = this.update(cx, |this, cx| {
                    this.apply_row_status(&service_id, display, detail);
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
            let final_status = display_status_during_action(action, status, started_at.elapsed());
            let detail_summary = first_line(&detail);
            let needs_settle = !is_success_terminal(action, final_status);
            let (ok, message, tone) = match action {
                InstanceAction::Start => match final_status {
                    ServiceStatus::Running => (
                        true,
                        format!("启动 {service_id} 完成"),
                        StatusTone::Success,
                    ),
                    ServiceStatus::Stopped => {
                        let reason = if !detail_summary.is_empty() {
                            detail_summary.clone()
                        } else {
                            "服务未进入运行状态".to_string()
                        };
                        (false, format!("启动失败：{reason}"), StatusTone::Error)
                    }
                    _ => (
                        false,
                        "启动超时，服务可能仍在启动中".to_string(),
                        StatusTone::Warning,
                    ),
                },
                InstanceAction::Stop => match final_status {
                    ServiceStatus::Stopped => (
                        true,
                        format!("关闭 {service_id} 完成"),
                        StatusTone::Success,
                    ),
                    ServiceStatus::Running => (
                        false,
                        format!("关闭未完成，{service_id} 仍在运行"),
                        StatusTone::Warning,
                    ),
                    _ => (
                        false,
                        "关闭超时，服务可能仍在停止中".to_string(),
                        StatusTone::Warning,
                    ),
                },
                InstanceAction::Install
                | InstanceAction::Uninstall
                | InstanceAction::Delete => unreachable!(),
            };
            crate::core::operation_log::record_outcome(
                "Nacos",
                action.label(),
                &service_id,
                ok,
                &message,
                &detail_summary,
            );
            finish_task(&tasks, task_id, ok, message.clone(), cx);
            let updated = this.update(cx, |this, cx| {
                this.row_action = None;
                this.apply_row_status(&service_id, final_status, detail);
                if ok {
                    this.settle();
                } else {
                    this.settle_to(message, tone);
                }
                // 未到达目标终态时后台继续校准单行状态，避免服务稍后真正启停完成后
                // 界面长期停留在旧状态；不锁按钮、不覆盖状态栏消息。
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

    /// 动作预算耗尽后的单行状态校准：只更新对应行的状态标签，
    /// 不锁按钮、不改状态栏消息；到达目标终态或校准超时即结束。
    fn spawn_settle_poll(
        &mut self,
        action: InstanceAction,
        service_id: String,
        xml_path: String,
        cfg: NacosConfig,
        service: NacosService,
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
                // 此时已过宽限期，任一确定终态都可结束校准（目标终态也算）。
                let done = is_success_terminal(action, status) || !is_non_terminal(status);
                let updated = this.update(cx, |this, cx| {
                    this.apply_row_status(&service_id, status, detail);
                    cx.notify();
                });
                if updated.is_err() || done {
                    break;
                }
            }
        })
        .detach();
    }

    /// 删除实例：先尽力卸载服务，再移除本地目录与 xml。
    pub(super) fn delete_instance(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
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
        let service_id = instance.service_id.clone();
        let key = format!("nacos:{service_id}");
        if self.tasks.read(cx).has_active(&key) {
            self.set_status(
                format!("{service_id} 正在进行其他操作，请稍候"),
                StatusTone::Warning,
            );
            cx.notify();
            return;
        }
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start("Nacos", format!("删除 {service_id}"), key, cx)
        });
        self.row_action = Some((service_id.clone(), InstanceAction::Delete));
        self.begin_activity(format!("正在删除 {service_id}…"));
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
            crate::core::operation_log::record_outcome(
                "Nacos", "删除实例", &service_id, ok, &message, &err_detail,
            );
            finish_task(&tasks, task_id, ok, message.clone(), cx);
            let updated = this.update(cx, |this, cx| {
                this.row_action = None;
                if ok {
                    this.settle();
                } else {
                    this.settle_to(message, StatusTone::Error);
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
}


fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().trim().to_string()
}


mod dialogs;
mod render;

#[cfg(test)]
mod tests;
