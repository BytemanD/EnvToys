//! MySQL 模块界面层：离线包部署、端口配置、服务生命周期操作与多版本列表。
//!
//! 业务规则复用 `service` / `config_service`；本文件只维护视图状态、后台任务调度
//! 与标准组件渲染。所有子进程 / 文件选择都在后台执行器里跑，UI 线程不阻塞。

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable,
    button::{Button, ButtonVariants as _},
    dialog::{DialogAction, DialogClose, DialogFooter},
    h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement,
    spinner::Spinner,
    status_bar::StatusBar,
    table::{DataTable, TableState},
    tag::Tag,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, Subscription, Window, div, px};

use crate::components::{SectionCard, icons};
use crate::core::elevation::is_elevated;
use crate::core::winsw::{
    POLL_INTERVAL, POLL_TIMEOUT, SETTLE_TIMEOUT, display_status_during_action, is_non_terminal,
    is_success_terminal, should_continue_polling,
};
use crate::plugins::mysql::config_service::{DEFAULT_PORT, MysqlConfig};
use crate::plugins::mysql::feed::{self, VersionFamily};
use crate::plugins::mysql::models::{ActionOutcome, InstanceAction, MysqlInstance, ServiceStatus};
use crate::plugins::mysql::service::MysqlService;
use crate::plugins::mysql::table::MysqlTableDelegate;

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

/// 非提权下执行服务写操作时的提示文案。
const ADMIN_REQUIRED_MSG: &str = "请以管理员身份运行本应用后再操作服务";

/// MySQL 操作台视图。
pub struct MysqlPanel {
    cfg: MysqlConfig,
    service: MysqlService,
    pub(super) instances: Vec<MysqlInstance>,
    /// 整表扫描 / 部署进行中（仅用于命令栏与空态提示，不再锁行按钮）。
    pub(super) busy: bool,
    /// 部署阶段标记（`__deploy__`）。
    pub(super) pending: Option<String>,
    /// 单行进行中的操作（服务 id + 动作）；启动 / 关闭期间承载过渡态，卸载 / 删除期间承载短时行锁。
    pub(super) row_action: Option<(String, InstanceAction)>,
    /// 已选择的离线 MySQL zip 包。
    picked_zip: Option<PathBuf>,
    /// 部署端口输入框（落 `app_prefs` 的 `mysql.default_port` 键）。
    port_input: Entity<InputState>,
    _port_events: Subscription,
    /// 在线版本目录：筛选系列、版本号搜索、已加载版本与 SHA-256 清单。
    catalog_family: VersionFamily,
    version_query: Entity<InputState>,
    _version_query_events: Subscription,
    versions: Vec<String>,
    checksums: HashMap<String, String>,
    catalog_loading: bool,
    catalog_error: Option<String>,
    /// 表格状态（DataTable 管理行渲染、选中与滚动）。
    table_state: Entity<TableState<MysqlTableDelegate>>,
    status: String,
    status_tone: StatusTone,
}

impl MysqlPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let cfg = MysqlConfig::load();
        let port_input = cx.new(|cx| {
            InputState::new(window, cx).default_value(cfg.default_port.to_string())
        });
        let port_events = cx.subscribe_in(
            &port_input,
            window,
            |this, input, _event: &InputEvent, _window, cx| {
                this.cfg.default_port = input
                    .read(cx)
                    .value()
                    .trim()
                    .parse::<u16>()
                    .ok()
                    .filter(|p| *p > 0)
                    .unwrap_or(DEFAULT_PORT);
                this.cfg.save();
                cx.notify();
            },
        );

        let version_query = cx.new(|cx| InputState::new(window, cx).placeholder("过滤版本号，如 8.0.40"));
        let version_query_events = cx.subscribe_in(
            &version_query,
            window,
            |_this, _input, _event: &InputEvent, _window, cx| {
                cx.notify();
            },
        );

        let panel_entity = cx.entity();
        let table_state = cx.new(|cx| {
            TableState::new(
                MysqlTableDelegate::new(panel_entity.downgrade()),
                window,
                cx,
            )
            .row_selectable(true)
        });

        let mut this = Self {
            cfg,
            service: MysqlService::default(),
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
            catalog_error: None,
            table_state,
            status: "就绪".into(),
            status_tone: StatusTone::Info,
        };
        this.refresh(cx);
        this.load_catalog(cx);
        this
    }

    fn set_status(&mut self, text: impl Into<String>, tone: StatusTone) {
        self.status = text.into();
        self.status_tone = tone;
    }

    /// 后台扫描实例记录并查询各版本 WinSW 状态。
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.set_status("正在读取 MySQL 实例…", StatusTone::Working);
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
                this.set_status(
                    format!("共 {} 个 MySQL 实例", this.instances.len()),
                    StatusTone::Info,
                );
                let _ = this.table_state.update(cx, |table, cx| {
                    table.refresh(cx);
                });
                cx.notify();
            });
            if updated.is_err() {
                tracing::error!("refresh: 更新 MySQL 实例列表失败");
            }
        })
        .detach();
    }

    /// 选择离线 MySQL Windows zip 压缩包（文件选择对话框，后台执行）。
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

    /// 部署选中的离线包：解压 → 写 my.ini → 初始化 data → 生成 xml → 安装服务。
    fn deploy(&mut self, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let Some(zip_path) = self.picked_zip.clone() else {
            self.set_status("请先选择离线 MySQL zip 包", StatusTone::Info);
            cx.notify();
            return;
        };
        self.cfg = MysqlConfig::load();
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

        let port = self.cfg.default_port;
        self.pending = Some("__deploy__".to_string());
        self.set_status(
            format!("正在部署 MySQL 实例（端口 {port}）…"),
            StatusTone::Working,
        );
        cx.notify();

        let cfg = self.cfg.clone();
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.deploy(&cfg, &zip_path, port) })
                .await;
            let updated = this.update(cx, |this, cx| {
                this.pending = None;
                match result {
                    Ok(instance) => {
                        this.set_status(
                            format!(
                                "已部署 MySQL {}（{}，端口 {}，root 初始空密码）",
                                instance.version, instance.service_id, instance.port
                            ),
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
                tracing::error!("deploy: 更新 MySQL 部署结果失败");
            }
        })
        .detach();
    }

    /// 后台拉取在线版本目录与可选 SHA-256 清单，不阻塞 UI。
    fn load_catalog(&mut self, cx: &mut Context<Self>) {
        self.catalog_loading = true;
        self.catalog_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async {
                    let versions = feed::fetch_versions()?;
                    let checksums = feed::fetch_checksums();
                    Ok::<_, String>((versions, checksums))
                })
                .await;
            let updated = this.update(cx, |this, cx| {
                this.catalog_loading = false;
                match result {
                    Ok((versions, checksums)) => {
                        this.versions = versions;
                        this.checksums = checksums;
                        this.set_status(
                            format!("已加载 {} 个 MySQL 在线版本", this.versions.len()),
                            StatusTone::Info,
                        );
                    }
                    Err(err) => {
                        this.catalog_error = Some(err.clone());
                        this.set_status(
                            format!("获取在线版本失败：{err}（仍可选择本地 zip）"),
                            StatusTone::Warning,
                        );
                    }
                }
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
        cx.notify();
    }

    /// 在线一键部署：按版本下载 zip（官方 CDN → 镜像 → 归档，带 SHA-256 校验）后走本地部署流程。
    fn deploy_online(&mut self, version: String, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.cfg = MysqlConfig::load();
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

        let port = self.cfg.default_port;
        let checksum = self
            .checksums
            .get(&feed::archive_name(&version))
            .cloned();
        self.pending = Some(format!("online:{version}"));
        self.set_status(
            format!("正在下载并部署 MySQL {version}（端口 {port}）…"),
            StatusTone::Working,
        );
        cx.notify();

        let cfg = self.cfg.clone();
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let zip_path =
                        service.prepare_online_archive(&cfg, &version, checksum.as_deref())?;
                    service.deploy(&cfg, &zip_path, port)
                })
                .await;
            let updated = this.update(cx, |this, cx| {
                this.pending = None;
                match result {
                    Ok(instance) => {
                        this.set_status(
                            format!(
                                "已部署 MySQL {}（{}，端口 {}，root 初始空密码）",
                                instance.version, instance.service_id, instance.port
                            ),
                            StatusTone::Success,
                        );
                        this.refresh(cx);
                    }
                    Err(err) => {
                        this.set_status(format!("在线部署失败：{err}"), StatusTone::Error);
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

    /// 在线下载并部署确认弹窗：确认后才开始下载 zip 并走部署流程。
    fn open_online_deploy_dialog(
        &mut self,
        version: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending.is_some() {
            return;
        }
        self.cfg = MysqlConfig::load();
        let port = self.cfg.default_port;
        let name = feed::archive_name(&version);
        let has_checksum = self.checksums.contains_key(&name);
        let weak = cx.weak_entity();
        let version_for_factory = version.clone();
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let weak_c = weak.clone();
            let version_content = version_for_factory.clone();
            let version_confirm = version_for_factory.clone();
            let name_content = name.clone();
            dialog
                .title("确认下载并部署")
                .width(px(460.))
                .content(move |body, _window, cx| {
                    body.gap_2()
                        .child(
                            div()
                                .text_xs()
                                .child(format!("将下载 MySQL {version_content} 并部署为本地服务：")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!(
                                    "· 文件：{name_content}\n· 端口：{port}（多版本共存须互不相同）\n· 来源：官方 CDN / 国内镜像，失败自动回退\n· 校验：{}",
                                    if has_checksum {
                                        "SHA-256 校验（可用）"
                                    } else {
                                        "无 SHA-256 清单，仅校验归档体积与包内容"
                                    }
                                )),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().warning)
                                .child("部署会初始化 data 目录（root 初始空密码）并注册 WinSW 服务。"),
                        )
                })
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.outline().label("取消")))
                        .child(DialogAction::new().child(
                            Button::new("mysql-online-deploy-confirm")
                                .primary()
                                .label("下载并部署")
                                .on_click(move |_event, window, cx| {
                                    if let Some(this) = weak_c.upgrade() {
                                        this.update(cx, |this, cx| {
                                            this.deploy_online(version_confirm.clone(), cx);
                                        });
                                    }
                                    window.close_dialog(cx);
                                }),
                        )),
                )
        });
    }

    /// 删除实例确认弹窗：确认后才卸载服务并删除本地目录。
    pub(super) fn open_delete_dialog(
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
                .title("确认删除实例")
                .width(px(460.))
                .content(move |body, _window, cx| {
                    body.gap_2()
                        .child(div().text_xs().child(format!(
                            "将卸载服务 {service_id_content} 并删除本地部署目录（含 data 数据），此操作不可恢复："
                        )))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(install_dir_content.clone()),
                        )
                })
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.outline().label("取消")))
                        .child(DialogAction::new().child(
                            Button::new("mysql-delete-confirm")
                                .danger()
                                .label("删除")
                                .on_click(move |_event, window, cx| {
                                    if let Some(this) = weak_c.upgrade() {
                                        this.update(cx, |this, cx| {
                                            // 弹窗期间列表可能已刷新，按服务 id 重新定位目标行。
                                            if let Some(pos) = this
                                                .instances
                                                .iter()
                                                .position(|i| i.service_id == service_id_confirm)
                                            {
                                                this.delete_instance(pos, cx);
                                            }
                                        });
                                    }
                                    window.close_dialog(cx);
                                }),
                        )),
                )
        });
    }

    /// 对指定实例执行 WinSW 生命周期命令（start / stop / uninstall）。
    pub(super) fn run_action(&mut self, idx: usize, action: InstanceAction, cx: &mut Context<Self>) {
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
        let target_instance = instance.clone();
        cx.spawn(async move |this, cx| {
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
                let updated = this.update(cx, |this, cx| {
                    this.row_action = None;
                    let verb = action.label();
                    if output.success() {
                        this.set_status(format!("{verb} {service_id} 完成"), StatusTone::Success);
                    } else {
                        let summary = first_line(&output.summary());
                        this.set_status(format!("{verb} {service_id}：{summary}"), StatusTone::Error);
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
                let updated = this.update(cx, |this, cx| {
                    this.row_action = None;
                    this.apply_row_status(
                        &service_id,
                        ServiceStatus::Unknown,
                        "命令进程未能启动".to_string(),
                    );
                    match action {
                        InstanceAction::Start => {
                            this.set_status("启动失败：命令进程未能启动", StatusTone::Error)
                        }
                        InstanceAction::Stop => {
                            this.set_status("关闭结果未知：命令进程未能启动", StatusTone::Warning)
                        }
                        InstanceAction::Install
                        | InstanceAction::Uninstall
                        | InstanceAction::Delete => unreachable!(),
                    }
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
            let updated = this.update(cx, |this, cx| {
                this.row_action = None;
                this.apply_row_status(&service_id, final_status, detail);
                match action {
                    InstanceAction::Start => match final_status {
                        ServiceStatus::Running => {
                            this.set_status(format!("启动 {service_id} 完成"), StatusTone::Success)
                        }
                        ServiceStatus::Stopped => {
                            let reason = if !detail_summary.is_empty() {
                                detail_summary.clone()
                            } else {
                                "服务未进入运行状态".to_string()
                            };
                            this.set_status(format!("启动失败：{reason}"), StatusTone::Error)
                        }
                        _ => this.set_status("启动超时，服务可能仍在启动中", StatusTone::Warning),
                    },
                    InstanceAction::Stop => match final_status {
                        ServiceStatus::Stopped => {
                            this.set_status(format!("关闭 {service_id} 完成"), StatusTone::Success)
                        }
                        ServiceStatus::Running => this.set_status(
                            format!("关闭未完成，{service_id} 仍在运行"),
                            StatusTone::Warning,
                        ),
                        _ => this.set_status("关闭超时，服务可能仍在停止中", StatusTone::Warning),
                    },
                    InstanceAction::Install
                    | InstanceAction::Uninstall
                    | InstanceAction::Delete => unreachable!(),
                }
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
                    cx.notify();
                });
                if updated.is_err() || done {
                    break;
                }
            }
        })
        .detach();
    }

    /// 删除实例：先尽力卸载服务，再移除本地目录（含 data）与 xml。
    pub(super) fn delete_instance(&mut self, idx: usize, cx: &mut Context<Self>) {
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
                tracing::error!("delete: 更新 MySQL 删除结果失败");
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

impl Render for MysqlPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("mysql-panel")
            .size_full()
            .flex_col()
            .overflow_hidden()
            .p_3()
            .gap_2()
            .child(self.render_command_bar(cx))
            .child(self.render_config_group(cx))
            .child(self.render_catalog(cx))
            .child(self.render_instance_pane(cx))
            .child(self.render_status_bar(cx))
    }
}

impl MysqlPanel {
    /// 命令栏：选择离线包 + 部署；右侧刷新。
    fn render_command_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let picked_label = self
            .picked_zip
            .as_ref()
            .and_then(|path| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "选择 mysql zip 离线包".to_string());

        h_flex()
            .gap_2()
            .items_center()
            .child(
                Button::new("pick-zip")
                    .outline()
                    .icon(icons::icon_folder())
                    .label(picked_label)
                    .on_click(cx.listener(|this, _, _, cx| this.pick_zip(cx))),
            )
            .child(
                Button::new("deploy-mysql")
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
                Button::new("refresh-mysql")
                    .ghost()
                    .icon(icons::icon_refresh())
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .into_any_element()
    }

    /// 部署配置区块：端口（多版本共存须互不相同）与初始化说明。
    fn render_config_group(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .flex_shrink_0()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().w(px(110.)).text_xs().child("部署端口"))
                    .child(div().w(px(120.)).child(Input::new(&self.port_input)))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("多版本共存须分配不同端口"),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("首次部署自动初始化 data 目录（root 初始空密码），并写入 WinSW 服务"),
            )
            .into_any_element()
    }

    /// 在线版本目录：系列筛选 + 版本号过滤 + 一键下载并部署。
    fn render_catalog(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.pending.is_some();
        let families = [
            VersionFamily::V80,
            VersionFamily::V84,
            VersionFamily::V9x,
            VersionFamily::All,
        ];
        let chips: Vec<AnyElement> = families
            .into_iter()
            .map(|family| {
                let active = family == self.catalog_family;
                Button::new(format!("mysql-family-{:?}", family))
                    .ghost()
                    .xsmall()
                    .label(family.label())
                    .when(active, |b| b.primary())
                    .disabled(busy || self.catalog_loading)
                    .on_click(cx.listener(move |this, _, _, cx| this.select_family(family, cx)))
                    .into_any_element()
            })
            .collect();

        let query = self.version_query.read(cx).value().trim().to_string();
        let visible = feed::filter_versions(&self.versions, self.catalog_family, &query);

        SectionCard::new("mysql-catalog")
            .h(px(210.))
            .title(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().child("在线版本"))
                    .child(h_flex().gap_1().children(chips)),
            )
            .trailing(
                Button::new("mysql-refresh-catalog")
                    .outline()
                    .small()
                    .label("刷新目录")
                    .disabled(busy || self.catalog_loading)
                    .on_click(cx.listener(|this, _, _, cx| this.load_catalog(cx))),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().w(px(220.)).child(Input::new(&self.version_query)))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "匹配 {} 个版本 · Windows x64 zip · 在线下载带 SHA-256 校验（可用时）",
                                visible.len()
                            )),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .id("mysql-catalog-list")
                    .overflow_y_scrollbar()
                    .children(self.render_catalog_rows(cx, &visible)),
            )
            .into_any_element()
    }

    fn render_catalog_rows(&self, cx: &mut Context<Self>, visible: &[String]) -> Vec<AnyElement> {
        if self.catalog_loading {
            return vec![
                h_flex()
                    .gap_2()
                    .py_1p5()
                    .child(Spinner::new().xsmall())
                    .child(div().text_xs().child("正在读取在线版本…"))
                    .into_any_element(),
            ];
        }
        if let Some(err) = &self.catalog_error {
            return vec![
                div()
                    .py_1p5()
                    .text_xs()
                    .text_color(cx.theme().warning)
                    .child(format!("{err}（仍可选择本地 zip 部署）"))
                    .into_any_element(),
            ];
        }
        if visible.is_empty() {
            return vec![
                div()
                    .py_1p5()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("没有匹配的 MySQL 版本")
                    .into_any_element(),
            ];
        }

        let busy = self.pending.is_some();
        visible
            .iter()
            .enumerate()
            .map(|(idx, version)| {
                let deploying = self.pending.as_deref() == Some(format!("online:{version}").as_str());
                let checksum = self.checksums.contains_key(&feed::archive_name(version));
                let version_for_click = version.clone();
                h_flex()
                    .gap_2()
                    .py_1()
                    .items_center()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(div().w(px(140.)).text_xs().child(version.clone()))
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(feed::archive_name(version)),
                    )
                    .when(checksum, |this| {
                        this.child(
                            Tag::custom(
                                cx.theme().success.opacity(0.15),
                                cx.theme().success,
                                cx.theme().success,
                            )
                            .child("SHA-256"),
                        )
                    })
                    .child(
                        div().w(px(110.)).child(
                            Button::new(("mysql-online-deploy", idx))
                                .outline()
                                .xsmall()
                                .label(if deploying { "下载中" } else { "下载并部署" })
                                .disabled(busy)
                                .when(deploying, |b| b.child(Spinner::new().xsmall()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_online_deploy_dialog(
                                        version_for_click.clone(),
                                        window,
                                        cx,
                                    )
                                })),
                        ),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// 实例列表：版本、服务 id、端口、状态、目录与生命周期操作（DataTable）。
    fn render_instance_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .gap_0()
            .child(DataTable::new(&self.table_state).stripe(true).bordered(true))
            .when(self.instances.is_empty(), |this| {
                this.child(
                    div()
                        .p_3()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("尚未部署 MySQL 实例，选择离线包后点击「部署」"),
                )
            })
            .into_any_element()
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
                            .when(
                                self.busy || self.pending.is_some() || self.row_action.is_some(),
                                |this| this.child(Spinner::new().xsmall()),
                            )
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::mysql::table::{row_action_disabled, start_disabled, stop_disabled};

    #[test]
    fn disabled_matrix_by_status() {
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

        assert!(start_disabled(false, ServiceStatus::Running));
        assert!(!stop_disabled(false, ServiceStatus::Running));
        assert!(!row_action_disabled(false, ServiceStatus::Running));

        assert!(!start_disabled(false, ServiceStatus::Stopped));
        assert!(stop_disabled(false, ServiceStatus::Stopped));
        assert!(!row_action_disabled(false, ServiceStatus::Stopped));

        assert!(!start_disabled(false, ServiceStatus::Unknown));
        assert!(!stop_disabled(false, ServiceStatus::Unknown));
        assert!(!row_action_disabled(false, ServiceStatus::Unknown));

        for status in [ServiceStatus::Starting, ServiceStatus::Stopping] {
            assert!(start_disabled(false, status));
            assert!(stop_disabled(false, status));
            assert!(row_action_disabled(false, status));
        }
    }
}
