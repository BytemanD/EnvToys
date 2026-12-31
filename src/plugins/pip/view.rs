//! Pip 模块界面层：顶部环境下拉 + 包列表操作台。
//!
//! 业务规则全部复用 `env_service` / `package_service` / `config_service`；本文件只负责
//! 视图状态、交互回调整编与异步任务调度。后续新插件在 `plugins/` 下独立分目录，不堆积在此。
//!
//! 性能约束（硬约束）：所有子进程操作都在后台执行器里跑，UI 线程不阻塞；
//! 已安装列表先回包渲染，最新版本核对作为后台第二阶段补全，界面始终可响应。

use std::cell::RefCell;
use std::path::PathBuf;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable,
    alert::Alert,
    button::{Button, ButtonVariants as _},
    description_list::{DescriptionItem, DescriptionList},
    dialog::{DialogAction, DialogClose, DialogFooter},
    h_flex,
    input::{AnyInputState, Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
    scroll::ScrollableElement,
    spinner::Spinner,
    table::{DataTable, TableEvent, TableState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, FocusHandle, SharedString, Subscription, Window, div, px};

use crate::components::design::{SharedRowSelection, StatusTone, row_selection};
use crate::components::ModuleStatus;
use crate::components::typography::{caption, label};
use crate::components::icons;
use crate::core::task_center::{TaskCenter, finish_task};
use crate::plugins::pip::cache_service::UvCacheService;
use crate::plugins::pip::config_service::{UV_MIRRORS, UvConfigService, UvIndexConfig};
use crate::plugins::pip::detail::PackageDetailPanel;
use crate::plugins::pip::env_service::PythonEnvService;
use crate::plugins::pip::models::{PackageRow, PythonEnvironment};
use crate::plugins::pip::package_service::{EnvInspect, PipPackageService};
use crate::plugins::pip::table::{PackageTableDelegate, same_path};

/// 状态栏消息的语气，决定文字颜色。
/// 缓存清理动作：清空全部 / 只清过期条目。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CacheAction {
    Clean,
    Prune,
}

/// Pip 操作台视图。
pub struct PipPanel {
    env_service: PythonEnvService,
    package_service: PipPackageService,
    tasks: Entity<TaskCenter>,
    envs: Vec<PythonEnvironment>,
    selected_env: Option<usize>,
    pub(super) packages: Vec<PackageRow>,
    selected_package: Option<usize>,
    /// 已安装包扫描进行中（阻塞性较强的第一步）。
    pub(super) busy: bool,
    /// 列表加载期间又有新的加载请求（例如安装/卸载/切换环境），完成后补一次加载。
    reload_pending: bool,
    /// 目录选择器 / 导入流程进行中，仅用于防重入，不参与按钮禁用与加载图标。
    importing: bool,
    /// 最新版本核对进行中（后台第二阶段，不阻塞已安装列表）。
    pub(super) outdated_busy: bool,
    /// 正在升级的包名，仅该行进入忙碌态；不阻塞整表。
    pub(super) upgrading: Option<String>,
    /// 正在安装 / 卸载的包名或规格，仅对应行与操作按钮进入忙碌态；不阻塞整表。
    pub(super) installing: Option<String>,
    status: ModuleStatus,
    /// 安装弹窗：包名输入框。
    install_pkg_input: Entity<InputState>,
    _install_pkg_events: Subscription,
    /// 弹窗内在线查到的可用版本（降序）。
    versions: Vec<String>,
    /// 版本查询进行中。
    version_busy: bool,
    /// 版本查询错误信息（未查到 / 网络失败）。
    version_error: Option<String>,
    /// 弹窗内当前选中的版本；为空时按裸包名安装。
    selected_version: Option<String>,
    query_input: Entity<InputState>,
    _query_events: Subscription,
    /// 缓存对话框：目录、大小、忙碌态与结果提示。
    cache_dir: String,
    cache_size: String,
    cache_busy: bool,
    cache_message: Option<(String, StatusTone)>,
    /// 环境信息对话框：自省结果、uv 版本、忙碌态与错误。
    info_busy: bool,
    info: Option<EnvInspect>,
    info_uv: String,
    info_error: Option<String>,
    /// 过滤后的包索引缓存：键为当前搜索词，由 `refresh_table` 失效。
    indices_cache: RefCell<Option<(String, Vec<usize>)>>,
    /// 包列表表格状态（DataTable 管理行渲染、选中与滚动）。
    table_state: Entity<TableState<PackageTableDelegate>>,
    /// 行点击的选中行号（可见列表下标），与表格委托共享。
    table_selection: SharedRowSelection,
    _table_events: Subscription,
}

impl PipPanel {
    pub fn new(tasks: Entity<TaskCenter>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let env_service = PythonEnvService::default();
        let envs = env_service.load_imported();
        let selected_env = (!envs.is_empty()).then_some(0);
        let package_service = PipPackageService;

        let install_pkg_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("包名，如 requests"));
        let install_events = cx.subscribe_in(
            &install_pkg_input,
            window,
            |this, _input, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.query_install_versions(window, cx);
                }
            },
        );

        let query_input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索已安装包…"));
        let query_events =
            cx.subscribe_in(&query_input, window, |this, _input, event, _window, cx| {
                if let InputEvent::Change = event {
                    this.clear_package_selection();
                    this.refresh_table(cx);
                    cx.notify();
                }
            });

        let panel_entity = cx.entity();
        let table_selection: SharedRowSelection = row_selection();
        let table_state = cx.new(|cx| {
            TableState::new(
                PackageTableDelegate::new(panel_entity.downgrade(), table_selection.clone()),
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
                    TableEvent::SelectRow(ix) => {
                        this.table_selection.set(Some(*ix));
                        // 行号来自过滤后的可见列表，需要映射回真实包索引。
                        let pkg_ix = this.cached_filtered_indices(cx).get(*ix).copied();
                        this.selected_package = pkg_ix;
                    }
                    TableEvent::ClearSelection => {
                        this.clear_package_selection();
                    }
                    _ => {}
                }
                cx.notify();
            },
        );

        let mut this = Self {
            env_service,
            package_service,
            tasks,
            envs,
            selected_env,
            packages: Vec::new(),
            selected_package: None,
            busy: false,
            reload_pending: false,
            importing: false,
            outdated_busy: false,
            upgrading: None,
            installing: None,
            status: ModuleStatus::idle(),
            install_pkg_input,
            _install_pkg_events: install_events,
            versions: Vec::new(),
            version_busy: false,
            version_error: None,
            selected_version: None,
            query_input,
            _query_events: query_events,
            cache_dir: String::new(),
            cache_size: String::new(),
            cache_busy: false,
            cache_message: None,
            info_busy: false,
            info: None,
            info_uv: String::new(),
            info_error: None,
            indices_cache: RefCell::new(None),
            table_state,
            table_selection,
            _table_events: table_events,
        };
        this.refresh_envs(cx);
        this
    }

    /// 搜索框的焦点句柄：供工作台 `Ctrl+K` 快捷键聚焦。
    pub(crate) fn search_focus_handle(&self, cx: &App) -> FocusHandle {
        AnyInputState::Input(self.query_input.clone()).focus_handle(cx)
    }

    fn current_env(&self) -> Option<&PythonEnvironment> {
        self.selected_env.and_then(|idx| self.envs.get(idx))
    }

    /// 当前搜索关键字（已去除首尾空白并转小写）。
    pub(super) fn package_query(&self, cx: &App) -> String {
        self.query_input.read(cx).value().trim().to_lowercase()
    }

    /// 过滤后的包索引：缓存未就绪或搜索词变化时按需计算一次。
    pub(super) fn cached_filtered_indices(&self, cx: &App) -> std::cell::Ref<'_, [usize]> {
        let query = self.package_query(cx);
        if self
            .indices_cache
            .borrow()
            .as_ref()
            .is_none_or(|(cached_query, _)| cached_query != &query)
        {
            let indices = self
                .packages
                .iter()
                .enumerate()
                .filter(|(_, pkg)| query.is_empty() || pkg.name.to_lowercase().contains(&query))
                .map(|(idx, _)| idx)
                .collect();
            *self.indices_cache.borrow_mut() = Some((query, indices));
        }
        std::cell::Ref::map(self.indices_cache.borrow(), |cached| {
            cached
                .as_ref()
                .map(|(_, indices)| indices.as_slice())
                .unwrap_or(&[])
        })
    }

    /// 失效可见行缓存并刷新表格。包列表或搜索词变更时调用。
    fn refresh_table(&mut self, cx: &mut Context<Self>) {
        self.indices_cache.take();
        let _ = self.table_state.update(cx, |table, cx| table.refresh(cx));
    }

    /// 清空行选中态：同时清除面板选中的包与表格高亮行。
    fn clear_package_selection(&mut self) {
        self.selected_package = None;
        self.table_selection.set(None);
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
            self.status.busy() || self.upgrading.is_some() || self.installing.is_some(),
        )
    }

    /// 检测系统 Python 环境，与已导入环境合并并持久化，然后刷新包列表。
    fn refresh_envs(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.set_status("正在检测系统 Python 环境…", StatusTone::Working);
        cx.notify();

        let service = self.env_service.clone();
        cx.spawn(async move |this, cx| {
            let detected = cx
                .background_executor()
                .spawn(async move { service.detect_system_envs() })
                .await;
            let _ = this.update(cx, |this, cx| {
                let mut merged = this.env_service.load_imported();
                for env in detected {
                    if let Some(existing) = merged
                        .iter_mut()
                        .find(|item| same_path(&item.python_path, &env.python_path))
                    {
                        *existing = env;
                    } else {
                        merged.push(env);
                    }
                }
                this.env_service.save_imported(&merged);
                this.envs = merged;

                this.selected_env = match this.selected_env {
                    Some(idx) if idx < this.envs.len() => Some(idx),
                    Some(_) => this.envs.len().checked_sub(1),
                    None => (!this.envs.is_empty()).then_some(0),
                };
                this.packages.clear();
                this.clear_package_selection();
                this.refresh_table(cx);
                this.busy = false;

                if this.selected_env.is_some() {
                    this.set_status("环境列表已刷新", StatusTone::Info);
                    this.load_packages(cx);
                } else {
                    this.set_status("未检测到可用的 Python 环境", StatusTone::Info);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 通过目录选择器导入一个虚拟环境并持久化。
    fn import_environment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.importing {
            return;
        }
        self.importing = true;
        self.set_status("请选择要导入的虚拟环境目录…", StatusTone::Info);
        cx.notify();

        let service = self.env_service.clone();
        let tasks = self.tasks.clone();
        cx.spawn_in(window, async move |this, cx| {
            // 目录选择器放在后台线程执行，避免阻塞 UI 线程。
            let picked = cx
                .background_executor()
                .spawn(async move { rfd::FileDialog::new().pick_folder() })
                .await;
            let Some(dir) = picked else {
                let _ = this.update(cx, |this, cx| {
                    this.importing = false;
                    this.set_status("已取消导入", StatusTone::Info);
                    cx.notify();
                });
                return;
            };
            let path = dir.to_string_lossy().trim().to_string();
            let import_path = path.clone();
            let task_id = tasks.update(cx, |tasks, cx| {
                tasks.start("Pip", "导入环境", "pip:import-env", cx)
            });
            let _ = this.update(cx, |this, cx| {
                this.begin_activity("正在导入环境…");
                cx.notify();
            });
            let result = cx
                .background_executor()
                .spawn(async move { service.import_from_path(&import_path) })
                .await;
            let (ok, msg, target) = match &result {
                Ok(env) => (
                    true,
                    format!("已导入环境：{}", env.name),
                    env.python_path.clone(),
                ),
                Err(err) => (false, format!("导入失败：{err}"), path.clone()),
            };
            if ok {
                crate::core::operation_log::record_success("Pip", "导入环境", &target, &msg);
            } else {
                crate::core::operation_log::record_failure(
                    "Pip", "导入环境", &target, "导入环境失败", &msg,
                );
            }
            finish_task(&tasks, task_id, ok, msg.clone(), cx);
            let _ = this.update(cx, |this, cx| {
                this.importing = false;
                match result {
                    Ok(env) => {
                        let env_path = env.python_path.clone();
                        this.envs = this.env_service.add_imported(env);
                        this.selected_env = this
                            .envs
                            .iter()
                            .position(|item| same_path(&item.python_path, &env_path));
                        this.packages.clear();
                        this.clear_package_selection();
                        this.refresh_table(cx);
                        this.settle();
                        this.load_packages(cx);
                    }
                    Err(_) => {
                        this.settle_to(msg, StatusTone::Error);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// 移除当前选中的环境。
    fn remove_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(idx) = self.selected_env else {
            return;
        };
        let Some(env) = self.envs.get(idx).cloned() else {
            return;
        };
        if self.busy {
            return;
        }
        self.busy = true;
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start("Pip", format!("移除环境 {}", env.name), "pip:remove-env", cx)
        });
        self.begin_activity(format!("正在移除环境 {}…", env.name));
        cx.notify();

        let service = self.env_service.clone();
        let env_path = env.python_path.clone();
        let tasks = self.tasks.clone();
        cx.spawn_in(window, async move |this, cx| {
            let envs = cx
                .background_executor()
                .spawn(async move { service.remove_imported(&env.python_path) })
                .await;
            let msg = format!("已移除环境：{}", env.name);
            crate::core::operation_log::record_success("Pip", "移除环境", &env_path, &msg);
            finish_task(&tasks, task_id, true, msg.clone(), cx);
            let _ = this.update(cx, |this, cx| {
                this.envs = envs;
                this.selected_env = if idx < this.envs.len() {
                    Some(idx)
                } else {
                    this.envs.len().checked_sub(1)
                };
                this.packages.clear();
                this.clear_package_selection();
                this.refresh_table(cx);
                this.busy = false;
                this.settle();
                if this.selected_env.is_some() {
                    this.load_packages(cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 切换当前环境并加载其包列表。
    fn select_env(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx >= self.envs.len() || self.selected_env == Some(idx) {
            return;
        }
        self.selected_env = Some(idx);
        self.packages.clear();
        self.clear_package_selection();
        self.refresh_table(cx);
        cx.notify();
        self.load_packages(cx);
    }

    /// 分两阶段后台加载：先回已安装列表，再补最新版本核对。
    fn load_packages(&mut self, cx: &mut Context<Self>) {
        let Some(env) = self.current_env().cloned() else {
            return;
        };
        if self.busy {
            self.reload_pending = true;
            return;
        }
        self.busy = true;
        self.reload_pending = false;
        self.set_status(
            format!("正在读取「{}」的已安装包…", env.name),
            StatusTone::Working,
        );
        cx.notify();

        let service = self.package_service.clone();
        let env_path = env.python_path.clone();
        let env_manager = env.manager.clone();
        let check_path = env_path.clone();
        let check_manager = env_manager.clone();
        cx.spawn(async move |this, cx| {
            let installed = cx
                .background_executor()
                .spawn(async move { service.list_installed(&env_path, &env_manager) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.current_env().map(|e| e.python_path.clone()) != Some(check_path.clone()) {
                    // 环境已切换，丢弃过期结果并释放忙碌态，再为当前环境重新加载。
                    this.busy = false;
                    if this.current_env().is_some() {
                        this.load_packages(cx);
                    } else {
                        cx.notify();
                    }
                    return;
                }
                match installed {
                    Ok(rows) => {
                        this.packages = rows;
                        this.clear_package_selection();
                        this.set_status(
                            format!("已安装 {} 个包，正在核对最新版本…", this.packages.len()),
                            StatusTone::Working,
                        );
                        this.check_outdated(&check_path, &check_manager, cx);
                    }
                    Err(err) => {
                        this.packages.clear();
                        this.clear_package_selection();
                        this.set_status(format!("读取已安装包失败：{err}"), StatusTone::Error);
                    }
                }
                this.busy = false;
                this.refresh_table(cx);
                cx.notify();
                if this.reload_pending {
                    this.reload_pending = false;
                    this.load_packages(cx);
                }
            });
        })
        .detach();
    }

    /// 后台第二阶段：核对最新版本，补全 `latest_version`；不阻塞已安装列表。
    fn check_outdated(&mut self, env_path: &str, manager: &str, cx: &mut Context<Self>) {
        if self.outdated_busy {
            return;
        }
        self.outdated_busy = true;
        self.set_status("正在核对最新版本…", StatusTone::Info);
        cx.notify();

        let service = self.package_service.clone();
        let env_path = env_path.to_string();
        let manager = manager.to_string();
        let check_path = env_path.clone();
        cx.spawn(async move |this, cx| {
            let outdated = cx
                .background_executor()
                .spawn(async move { service.list_outdated_map(&env_path, &manager) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.outdated_busy = false;
                if this.current_env().map(|e| e.python_path.clone()) != Some(check_path) {
                    return;
                }
                match outdated {
                    Ok(map) => {
                        for row in &mut this.packages {
                            row.latest_version = map.get(&row.name.to_lowercase()).cloned();
                        }
                        this.set_status(
                            format!("共 {} 个包 · 最新版本已核对", this.packages.len()),
                            StatusTone::Info,
                        );
                    }
                    Err(_) => {
                        this.set_status(
                            format!("共 {} 个包（最新版本核对不可用）", this.packages.len()),
                            StatusTone::Info,
                        );
                    }
                }
                this.refresh_table(cx);
                cx.notify();
            });
        })
        .detach();
    }


    /// 按安装规格在当前环境安装；子进程在后台执行，仅安装项进入忙碌态，UI 不阻塞整表。
    fn install_spec(
        &mut self,
        env: PythonEnvironment,
        spec: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.installing.is_some() {
            return;
        }
        self.installing = Some(spec.clone());
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start("Pip", format!("安装 {spec}"), "pip:install", cx)
        });
        self.begin_activity(format!("正在安装 {spec}…"));
        cx.notify();

        let service = self.package_service.clone();
        let spec_label = spec.clone();
        let tasks = self.tasks.clone();
        cx.spawn_in(window, async move |this, cx| {
            let output = cx
                .background_executor()
                .spawn(async move { service.install(&env.python_path, &spec, &env.manager) })
                .await;
            let success = output.success();
            let (ok, msg, err_detail) = if success {
                (true, format!("安装完成：{spec_label}"), String::new())
            } else {
                let detail = output.summary();
                (false, format!("安装失败：{}", first_line(&detail)), detail)
            };
            if ok {
                crate::core::operation_log::record_success("Pip", "安装", &spec_label, &msg);
            } else {
                crate::core::operation_log::record_failure(
                    "Pip",
                    "安装",
                    &spec_label,
                    &format!("安装失败：{}", first_line(&err_detail)),
                    &err_detail,
                );
            }
            finish_task(&tasks, task_id, ok, msg.clone(), cx);
            let _ = this.update(cx, |this, cx| {
                this.installing = None;
                if ok {
                    this.settle();
                    this.load_packages(cx);
                } else {
                    this.settle_to(msg, StatusTone::Error);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 升级指定包；只刷新该行版本，不整表重载。
    fn upgrade_package(
        &mut self,
        env_path: &str,
        manager: &str,
        pkg: &PackageRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pkg_name = pkg.name.clone();
        if self.upgrading.is_some() {
            return;
        }
        self.upgrading = Some(pkg_name.clone());
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start("Pip", format!("升级 {pkg_name}"), "pip:upgrade", cx)
        });
        self.begin_activity(format!("正在升级 {pkg_name}…"));
        cx.notify();

        let service = self.package_service.clone();
        let env_path = env_path.to_string();
        let manager = manager.to_string();
        let pkg_label = pkg_name.clone();
        let read_env_path = env_path.clone();
        let read_manager = manager.clone();
        let read_pkg = pkg_label.clone();
        let read_service = service.clone();
        let tasks = self.tasks.clone();
        cx.spawn_in(window, async move |this, cx| {
            let output = cx
                .background_executor()
                .spawn(async move { service.upgrade(&env_path, &pkg_label, &manager) })
                .await;
            if !output.success() {
                let detail = output.summary();
                let msg = format!("升级失败：{}", first_line(&detail));
                crate::core::operation_log::record_failure(
                    "Pip",
                    "升级",
                    &read_pkg,
                    &format!("升级失败：{}", first_line(&detail)),
                    &detail,
                );
                finish_task(&tasks, task_id, false, msg.clone(), cx);
                let _ = this.update(cx, |this, cx| {
                    this.upgrading = None;
                    this.settle_to(msg, StatusTone::Error);
                    cx.notify();
                });
                return;
            }
            // 升级成功，仅回读该行版本，不整表清空。
            let rows = cx
                .background_executor()
                .spawn(async move { read_service.list_installed(&read_env_path, &read_manager) })
                .await;
            let msg = match &rows {
                Ok(rows) if rows.iter().any(|r| same_path(&r.name, &read_pkg)) => {
                    format!("升级完成：{read_pkg}")
                }
                _ => format!("升级完成：{read_pkg}（版本回读失败）"),
            };
            crate::core::operation_log::record_success("Pip", "升级", &read_pkg, &msg);
            finish_task(&tasks, task_id, true, msg.clone(), cx);
            let _ = this.update(cx, |this, cx| {
                this.upgrading = None;
                if let Ok(rows) = rows {
                    if let Some(row) = rows.iter().find(|r| same_path(&r.name, &read_pkg)) {
                        if let Some(local) = this
                            .packages
                            .iter_mut()
                            .find(|r| same_path(&r.name, &read_pkg))
                        {
                            local.version = row.version.clone();
                            local.latest_version = row.latest_version.clone();
                            local.location = row.location.clone();
                        }
                    }
                }
                this.settle();
                cx.notify();
            });
        })
        .detach();
    }

    /// 按索引打开包详情：供 DataTable 行按钮回调。
    pub(super) fn open_detail_at(
        &mut self,
        window: &mut Window,
        idx: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(env) = self.current_env().cloned() else {
            self.set_status("请先选择环境", StatusTone::Info);
            cx.notify();
            return;
        };
        let Some(row) = self.packages.get(idx).cloned() else {
            return;
        };
        self.open_detail_dialog(window, cx, env, row);
    }

    /// 执行卸载（由确认弹窗调用）：解绑指定环境中的指定包。
    pub(super) fn uninstall_package_confirm(
        &mut self,
        env: PythonEnvironment,
        pkg_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.installing.is_some() {
            return;
        }
        self.installing = Some(pkg_name.clone());
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start("Pip", format!("卸载 {pkg_name}"), "pip:uninstall", cx)
        });
        self.begin_activity(format!("正在卸载 {pkg_name}…"));
        cx.notify();

        let service = self.package_service.clone();
        let pkg_label = pkg_name.clone();
        let tasks = self.tasks.clone();
        cx.spawn_in(window, async move |this, cx| {
            let output = cx
                .background_executor()
                .spawn(async move { service.uninstall(&env.python_path, &pkg_name, &env.manager) })
                .await;
            let success = output.success();
            let (ok, msg, err_detail) = if success {
                (true, format!("已卸载：{pkg_label}"), String::new())
            } else {
                let detail = output.summary();
                (false, format!("卸载失败：{}", first_line(&detail)), detail)
            };
            if ok {
                crate::core::operation_log::record_success("Pip", "卸载", &pkg_label, &msg);
            } else {
                crate::core::operation_log::record_failure(
                    "Pip",
                    "卸载",
                    &pkg_label,
                    &format!("卸载失败：{}", first_line(&err_detail)),
                    &err_detail,
                );
            }
            finish_task(&tasks, task_id, ok, msg.clone(), cx);
            let _ = this.update(cx, |this, cx| {
                this.installing = None;
                if ok {
                    this.settle();
                    this.load_packages(cx);
                } else {
                    this.settle_to(msg, StatusTone::Error);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 后台保存 uv 源配置：文件读写在后台执行，结果回到 UI 线程写状态。
    fn apply_uv_config(&mut self, config: UvIndexConfig, cx: &mut Context<Self>) {
        self.set_status("正在保存 uv 配置…", StatusTone::Working);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_executor()
                .spawn(async move {
                    let service = UvConfigService;
                    service.save(&config)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match saved {
                    Ok(_) => {
                        crate::core::operation_log::record_success(
                            "Pip", "uv 配置", "", "uv 配置已保存",
                        );
                        this.set_status("uv 配置已保存", StatusTone::Info)
                    }
                    Err(err) => {
                        crate::core::operation_log::record_failure(
                            "Pip", "uv 配置", "", "uv 配置保存失败", &err,
                        );
                        this.set_status(format!("uv 配置保存失败：{err}"), StatusTone::Error)
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

}


fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().trim().to_string()
}

fn dir_or_placeholder(value: &str) -> String {
    if value.trim().is_empty() {
        "—".into()
    } else {
        value.to_string()
    }
}

fn non_blank(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// 自省拿到的实现名映射为可读名称；未识别的原样保留。
fn display_impl(raw: &str) -> String {
    match raw {
        "cpython" => "CPython".into(),
        "pypy" => "PyPy".into(),
        other => other.to_string(),
    }
}

mod dialogs;
mod install_dialog;
mod confirm_dialogs;
mod form;
mod render;
