//! MySQL 模块界面层：在线目录 + 本地 zip/在线一键部署、默认端口配置、
//! WinSW 服务生命周期与版本/实例列表。
//!
//! 下载、解压、子进程与文件选择都在后台执行器里跑，UI 线程不阻塞。

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::{
    Disableable,
    alert::Alert,
    button::{Button, ButtonVariants as _},
    dialog::{DialogAction, DialogClose, DialogFooter},
    h_flex,
    input::{Input, InputEvent, InputState},
    table::TableState,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, Subscription, Window, div, px};

use crate::components::design::StatusTone;
use crate::components::ModuleStatus;
use crate::components::typography::label;
use crate::components::view_switch::ListViewMode;
use crate::core::debounce::{DebouncedSave, DebouncedSaveHost, schedule_debounced_save};
use crate::core::elevation::is_elevated;
use crate::core::task_center::{TaskCenter, finish_task};
use crate::core::winsw::{
    POLL_INTERVAL, POLL_TIMEOUT, SETTLE_TIMEOUT, display_status_during_action, is_non_terminal,
    is_success_terminal, should_continue_polling,
};
use crate::plugins::mysql::config_service::MysqlConfig;
use crate::plugins::mysql::feed::{self, VersionFamily};
use crate::plugins::mysql::models::{ActionOutcome, InstanceAction, MysqlInstance, ServiceStatus};
use crate::plugins::mysql::service::MysqlService;
use crate::plugins::mysql::table::{MysqlTableDelegate, MysqlVersionRow};

const ADMIN_REQUIRED_MSG: &str = "请以管理员身份运行本应用后再操作服务";
/// 端口输入框编辑后的落盘防抖时长。
const SAVE_DEBOUNCE: Duration = Duration::from_millis(300);

pub struct MysqlPanel {
    cfg: MysqlConfig,
    service: MysqlService,
    tasks: Entity<TaskCenter>,
    pub(super) instances: Vec<MysqlInstance>,
    pub(super) busy: bool,
    /// `__deploy__` / `online:<version>`
    pub(super) pending: Option<String>,
    /// (service_id, action)
    pub(super) row_action: Option<(String, InstanceAction)>,
    picked_zip: Option<PathBuf>,
    port_input: Entity<InputState>,
    _port_events: Subscription,

    catalog_family: VersionFamily,
    pub(super) version_query: Entity<InputState>,
    _version_query_events: Subscription,
    pub(super) versions: Vec<String>,
    pub(super) checksums: HashMap<String, String>,
    pub(super) catalog_loading: bool,
    pub(super) catalog_loaded: bool,
    pub(super) catalog_error: Option<String>,

    pub(super) view_mode: ListViewMode,
    table_state: Entity<TableState<MysqlTableDelegate>>,
    /// 合并后的可见行缓存：键为当前版本过滤词，由 `refresh_table` 失效。
    rows_cache: RefCell<Option<(String, Vec<MysqlVersionRow>)>>,

    status: ModuleStatus,
    debounced_save: DebouncedSave,
}

impl DebouncedSaveHost for MysqlPanel {
    fn debounced_save(&self) -> &DebouncedSave {
        &self.debounced_save
    }
}

impl MysqlPanel {
    pub fn new(tasks: Entity<TaskCenter>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let cfg = MysqlConfig::load();
        let port_input =
            cx.new(|cx| InputState::new(window, cx).default_value(cfg.default_port.to_string()));
        let port_events = cx.subscribe_in(
            &port_input,
            window,
            |this, input, event: &InputEvent, _window, cx| {
                let flush = matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. });
                if !flush && !matches!(event, InputEvent::Change) {
                    return;
                }
                // 仅接受合法端口，不把输入中的中间态覆盖成默认值；防抖后落盘。
                let Some(port) = input
                    .read(cx)
                    .value()
                    .trim()
                    .parse::<u16>()
                    .ok()
                    .filter(|p| *p > 0)
                else {
                    return;
                };
                this.cfg.default_port = port;
                schedule_debounced_save(
                    &mut this.debounced_save,
                    cx,
                    if flush { Duration::ZERO } else { SAVE_DEBOUNCE },
                    |this| this.cfg.clone(),
                    |cfg| cfg.save(),
                );
                cx.notify();
            },
        );

        let version_query =
            cx.new(|cx| InputState::new(window, cx).placeholder("过滤版本号，如 8.0.40"));
        let version_query_events = cx.subscribe_in(
            &version_query,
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
            TableState::new(MysqlTableDelegate::new(panel_entity.downgrade()), window, cx)
        });

        let mut this = Self {
            cfg,
            service: MysqlService::default(),
            tasks,
            instances: Vec::new(),
            busy: false,
            pending: None,
            row_action: None,
            picked_zip: None,
            port_input,
            _port_events: port_events,
            catalog_family: VersionFamily::All,
            version_query,
            _version_query_events: version_query_events,
            versions: Vec::new(),
            checksums: HashMap::new(),
            catalog_loading: false,
            catalog_loaded: false,
            catalog_error: None,
            view_mode: ListViewMode::default(),
            table_state,
            rows_cache: RefCell::new(None),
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

    fn refresh_table(&mut self, cx: &mut Context<Self>) {
        self.rows_cache.take();
        let _ = self.table_state.update(cx, |table, cx| table.refresh(cx));
    }

    /// 后台自动对账：仅刷新本地实例状态，不改写状态栏或重复拉取目录。
    pub(crate) fn refresh_current(&mut self, cx: &mut Context<Self>) {
        if self.view_mode.includes_installed() {
            self.refresh_quiet(cx);
        } else {
            cx.notify();
        }
    }

    /// 手动刷新：跳过目录 TTL 直接请求在线源。
    fn refresh_current_force(&mut self, cx: &mut Context<Self>) {
        if self.view_mode.includes_installed() {
            self.refresh(cx);
        }
        if self.view_mode.includes_online() {
            self.load_catalog_inner(true, cx);
        }
        if !self.view_mode.includes_installed() && !self.view_mode.includes_online() {
            cx.notify();
        }
    }

    pub(super) fn set_view_mode(&mut self, mode: ListViewMode, cx: &mut Context<Self>) {
        if self.view_mode == mode {
            return;
        }
        self.view_mode = mode;
        self.refresh_table(cx);
        if mode.includes_online() && !self.catalog_loaded && !self.catalog_loading {
            self.load_catalog_inner(false, cx);
        }
        cx.notify();
    }

    pub(super) fn visible_versions(&self, query: &str) -> Vec<String> {
        feed::filter_versions(&self.versions, self.catalog_family, query)
    }

    /// 合并后的可见行：缓存未就绪或过滤词变化时按需计算一次。
    pub(super) fn cached_version_rows(&self, query: &str) -> std::cell::Ref<'_, [MysqlVersionRow]> {
        let stale = !self
            .rows_cache
            .borrow()
            .as_ref()
            .is_some_and(|(cached_query, _)| cached_query == query);
        if stale {
            *self.rows_cache.borrow_mut() = Some((query.to_string(), self.build_version_rows(query)));
        }
        std::cell::Ref::map(self.rows_cache.borrow(), |cached| {
            cached
                .as_ref()
                .map(|(_, rows)| rows.as_slice())
                .unwrap_or(&[])
        })
    }

    fn version_rows(&self, query: &str) -> Vec<MysqlVersionRow> {
        self.cached_version_rows(query).to_vec()
    }

    fn build_version_rows(&self, query: &str) -> Vec<MysqlVersionRow> {
        let show_installed = self.view_mode.includes_installed();
        let show_online = self.view_mode.includes_online();
        let releases = if show_online {
            self.visible_versions(query)
        } else {
            Vec::new()
        };

        let mut release_index_of_install: HashMap<String, usize> = HashMap::new();
        if show_online {
            for inst in &self.instances {
                if let Some(ix) = releases.iter().position(|v| v == &inst.version) {
                    release_index_of_install.insert(inst.service_id.clone(), ix);
                }
            }
        }

        let mut rows: Vec<MysqlVersionRow> = Vec::new();
        if show_online {
            for version in &releases {
                rows.push(MysqlVersionRow {
                    version: version.clone(),
                    release: Some(version.clone()),
                    installs: Vec::new(),
                });
            }
        }

        for inst in &self.instances {
            let release_ix = if show_online {
                release_index_of_install.get(&inst.service_id).copied()
            } else {
                None
            };
            if let Some(ix) = release_ix {
                if let Some(group) = rows.get_mut(ix) {
                    group.installs.push(inst.clone());
                    continue;
                }
            }
            if show_installed {
                if let Some(group) = rows.iter_mut().find(|row| row.version == inst.version) {
                    group.installs.push(inst.clone());
                } else {
                    rows.push(MysqlVersionRow {
                        version: inst.version.clone(),
                        release: None,
                        installs: vec![inst.clone()],
                    });
                }
            }
        }

        rows.sort_by(|a, b| feed_version_cmp(&b.version, &a.version));
        rows
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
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
            self.set_status("正在读取 MySQL 实例…", StatusTone::Working);
        }
        cx.notify();

        self.cfg = MysqlConfig::load();
        let cfg = self.cfg.clone();
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            let instances = cx
                .background_executor()
                .spawn(async move { service.list_instances(&cfg) })
                .await;
            let updated = this.update(cx, |this, cx| {
                this.instances = instances;
                if let Some((id, action)) = this.row_action.clone() {
                    if action.is_transition() {
                        this.apply_row_status(&id, action.transitional_status(), String::new());
                    }
                }
                this.busy = false;
                if !silent {
                    this.set_status(format!("共 {} 个 MySQL 实例", this.instances.len()), StatusTone::Info);
                }
                this.refresh_table(cx);
                cx.notify();
            });
            if updated.is_err() {
                tracing::error!("refresh: 更新 MySQL 实例列表失败");
            }
        })
        .detach();
    }

    fn pick_zip(&mut self, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let picked = rfd::FileDialog::new()
                .add_filter("MySQL 离线包", &["zip"])
                .pick_file();
            let _ = this.update(cx, |this, cx| match picked {
                Some(path) => {
                    this.picked_zip = Some(path.clone());
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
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

    fn deploy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let Some(zip_path) = self.picked_zip.clone() else {
            self.set_status("请先选择离线 MySQL zip 包", StatusTone::Info);
            cx.notify();
            return;
        };
        self.cfg = MysqlConfig::load();
        if !is_elevated() {
            self.set_status(ADMIN_REQUIRED_MSG, StatusTone::Error);
            cx.notify();
            return;
        }

        let port = self.cfg.default_port;
        self.pending = Some("__deploy__".to_string());
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start("MySQL", "部署 MySQL 实例", "mysql:deploy", cx)
        });
        self.begin_activity(format!("正在部署 MySQL 实例（端口 {port}）…"));
        self.refresh_table(cx);
        cx.notify();

        let cfg = self.cfg.clone();
        let service = self.service.clone();
        let tasks = self.tasks.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.deploy(&cfg, &zip_path, port) })
                .await;
            let (ok, msg) = match &result {
                Ok(instance) => {
                    let msg = format!(
                        "已部署 MySQL {}（{}，端口 {}，root 初始无密码）",
                        instance.version, instance.service_id, instance.port
                    );
                    crate::core::operation_log::record_outcome(
                        "MySQL", "部署", &instance.service_id, true, &msg, &instance.install_dir,
                    );
                    (true, msg)
                }
                Err(err) => {
                    crate::core::operation_log::record_outcome(
                        "MySQL", "部署", "", false, "部署失败", err,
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
                        this.refresh_table(cx);
                        cx.notify();
                    }
                }
            });
            if updated.is_err() {
                tracing::error!("deploy: 更新 MySQL 部署结果失败");
            }
        })
        .detach();
    }

    fn load_catalog_inner(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.catalog_loading {
            return;
        }
        self.catalog_loading = true;
        self.catalog_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let versions = if force {
                        feed::fetch_versions_fresh()?
                    } else {
                        feed::fetch_versions()?
                    };
                    let checksums = if force {
                        feed::fetch_checksums_fresh()
                    } else {
                        feed::fetch_checksums()
                    };
                    Ok::<_, String>((versions, checksums))
                })
                .await;
            let updated = this.update(cx, |this, cx| {
                this.catalog_loading = false;
                match result {
                    Ok((versions, checksums)) => {
                        this.versions = versions;
                        this.checksums = checksums;
                        this.catalog_loaded = true;
                        this.set_status(format!("已加载 {} 个 MySQL 在线版本", this.versions.len()), StatusTone::Info);
                    }
                    Err(err) => {
                        this.catalog_error = Some(err.clone());
                        this.set_status(format!("获取在线版本失败：{err}，可改用本地 zip。"), StatusTone::Warning);
                    }
                }
                this.refresh_table(cx);
                cx.notify();
            });
            if updated.is_err() {
                tracing::error!("load_catalog: 更新 MySQL 在线目录失败");
            }
        })
        .detach();
    }

    fn select_family(&mut self, family: VersionFamily, cx: &mut Context<Self>) {
        self.catalog_family = family;
        self.refresh_table(cx);
        cx.notify();
    }

    pub(super) fn deploy_online(
        &mut self,
        version: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending.is_some() {
            return;
        }
        self.cfg = MysqlConfig::load();
        if !is_elevated() {
            self.set_status(ADMIN_REQUIRED_MSG, StatusTone::Error);
            cx.notify();
            return;
        }

        let port = self.cfg.default_port;
        let checksum = self.checksums.get(&feed::archive_name(&version)).cloned();
        self.pending = Some(format!("online:{version}"));
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start(
                "MySQL",
                format!("在线部署 MySQL {version}"),
                format!("mysql:online:{version}"),
                cx,
            )
        });
        self.begin_activity(format!("正在下载并部署 MySQL {version}（端口 {port}）…"));
        self.refresh_table(cx);
        cx.notify();

        let cfg = self.cfg.clone();
        let service = self.service.clone();
        let version_label = version.clone();
        let tasks = self.tasks.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result: Result<MysqlInstance, String> = cx
                .background_executor()
                .spawn(async move {
                    let zip_path = service.prepare_online_archive(&cfg, &version, checksum.as_deref())?;
                    let instance = service.deploy(&cfg, &zip_path, port)?;
                    crate::core::download_store::delete_after_install(&zip_path);
                    Ok(instance)
                })
                .await;
            let (ok, msg) = match &result {
                Ok(instance) => {
                    let msg = format!(
                        "已部署 MySQL {}（{}，端口 {}，root 初始无密码）",
                        instance.version, instance.service_id, instance.port
                    );
                    crate::core::operation_log::record_outcome(
                        "MySQL", "在线部署", &instance.service_id, true, &msg, &instance.install_dir,
                    );
                    (true, msg)
                }
                Err(err) => {
                    crate::core::operation_log::record_outcome(
                        "MySQL", "在线部署", &version_label, false, "在线部署失败", err,
                    );
                    (false, format!("在线部署失败：{err}"))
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
                        this.refresh_table(cx);
                        cx.notify();
                    }
                }
            });
            if updated.is_err() {
                tracing::error!("deploy_online: 更新 MySQL 在线部署结果失败");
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

        let xml_path = instance.xml_path.clone();
        let service_id = instance.service_id.clone();
        let key = format!("mysql:{service_id}");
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
                "MySQL",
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
                            InstanceAction::Start => ActionOutcome::Detached(service.start(&cfg, &xml_path)),
                            InstanceAction::Stop => ActionOutcome::Detached(service.stop(&cfg, &xml_path)),
                            InstanceAction::Install => ActionOutcome::Blocked(service.install(&cfg, &target_instance)),
                            InstanceAction::Uninstall => ActionOutcome::Blocked(service.uninstall(&cfg, &target_instance)),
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
                crate::core::operation_log::record_outcome(
                    "MySQL", verb, &service_id, ok, &message, &detail,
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
                    tracing::error!("{service_id}: 更新 MySQL {} 结果失败", action.label());
                }
                return;
            }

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
                    "MySQL", action.label(), &service_id, &message, reason,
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
                _ => (
                    true,
                    format!("{} {service_id} 完成", action.label()),
                    StatusTone::Success,
                ),
            };
            crate::core::operation_log::record_outcome(
                "MySQL",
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
        cfg: MysqlConfig,
        service: MysqlService,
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

    pub(super) fn open_delete_dialog_by_id(&mut self, service_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(idx) = self.instances.iter().position(|i| i.service_id == service_id) {
            self.open_delete_dialog(idx, window, cx);
        }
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
        if self.row_action.as_ref().is_some_and(|(id, _)| id == &instance.service_id) {
            return;
        }
        if !is_elevated() {
            self.set_status(ADMIN_REQUIRED_MSG, StatusTone::Error);
            cx.notify();
            return;
        }
        let service_id = instance.service_id.clone();
        let key = format!("mysql:{service_id}");
        if self.tasks.read(cx).has_active(&key) {
            self.set_status(
                format!("{service_id} 正在进行其他操作，请稍候"),
                StatusTone::Warning,
            );
            cx.notify();
            return;
        }
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start("MySQL", format!("删除 {service_id}"), key, cx)
        });
        self.row_action = Some((service_id.clone(), InstanceAction::Delete));
        self.begin_activity(format!("正在删除 {service_id}…"));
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
            crate::core::operation_log::record_outcome(
                "MySQL", "删除实例", &service_id, ok, &message, &err_detail,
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
                tracing::error!("delete: 更新 MySQL 删除结果失败");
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

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().trim().to_string()
}

fn feed_version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    // feed sorts desc by version_sort_key; reproduce simple numeric comparison.
    let parse = |s: &str| -> Vec<u64> {
        s.split(|c: char| !c.is_ascii_digit())
            .filter(|p| !p.is_empty())
            .filter_map(|p| p.parse::<u64>().ok())
            .collect()
    };
    let aa = parse(a);
    let bb = parse(b);
    for (x, y) in aa.iter().zip(bb.iter()) {
        match x.cmp(y) {
            std::cmp::Ordering::Equal => continue,
            other => return other,
        }
    }
    aa.len().cmp(&bb.len())
}

mod detail;
mod dialogs;
mod render;

#[cfg(test)]
mod tests;


