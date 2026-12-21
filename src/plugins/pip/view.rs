//! Pip 模块界面层：顶部环境下拉 + 包列表操作台。
//!
//! 业务规则全部复用 `env_service` / `package_service` / `config_service`；本文件只负责
//! 视图状态、交互回调整编与异步任务调度。后续新插件在 `plugins/` 下独立分目录，不堆积在此。
//!
//! 性能约束（硬约束）：所有子进程操作都在后台执行器里跑，UI 线程不阻塞；
//! 已安装列表先回包渲染，最新版本核对作为后台第二阶段补全，界面始终可响应。

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable,
    button::{Button, ButtonVariants as _},
    description_list::{DescriptionItem, DescriptionList},
    dialog::{DialogAction, DialogClose, DialogFooter},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
    scroll::ScrollableElement,
    spinner::Spinner,
    status_bar::StatusBar,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, SharedString, Subscription, Window, div, px};

use crate::plugins::pip::cache_service::UvCacheService;
use crate::plugins::pip::config_service::{UV_MIRRORS, UvConfigService, UvIndexConfig};
use crate::plugins::pip::detail::PackageDetailPanel;
use crate::plugins::pip::env_service::PythonEnvService;
use crate::plugins::pip::models::{PackageRow, PythonEnvironment};
use crate::plugins::pip::package_service::{EnvInspect, PipPackageService};

/// 状态栏消息的语气，决定文字颜色。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum StatusTone {
    #[default]
    Info,
    Working,
    Success,
    Error,
}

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
    envs: Vec<PythonEnvironment>,
    selected_env: Option<usize>,
    packages: Vec<PackageRow>,
    selected_package: Option<usize>,
    /// 已安装包扫描进行中（阻塞性较强的第一步）。
    busy: bool,
    /// 最新版本核对进行中（后台第二阶段，不阻塞已安装列表）。
    outdated_busy: bool,
    /// 正在升级的包名，仅该行进入忙碌态；不阻塞整表。
    upgrading: Option<String>,
    /// 正在安装 / 卸载的包名或规格，仅对应行与操作按钮进入忙碌态；不阻塞整表。
    installing: Option<String>,
    status: String,
    status_tone: StatusTone,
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
}

impl PipPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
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
            cx.subscribe_in(&query_input, window, |_this, _input, event, _window, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            });

        let mut this = Self {
            env_service,
            package_service,
            envs,
            selected_env,
            packages: Vec::new(),
            selected_package: None,
            busy: false,
            outdated_busy: false,
            upgrading: None,
            installing: None,
            status: "就绪".into(),
            status_tone: StatusTone::Info,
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
        };
        this.refresh_envs(cx);
        this
    }

    fn current_env(&self) -> Option<&PythonEnvironment> {
        self.selected_env.and_then(|idx| self.envs.get(idx))
    }

    fn set_status(&mut self, text: impl Into<String>, tone: StatusTone) {
        self.status = text.into();
        self.status_tone = tone;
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
                this.selected_package = None;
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
    fn import_environment(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.set_status("正在选择要导入的目录…", StatusTone::Working);
        cx.notify();

        let service = self.env_service.clone();
        cx.spawn(async move |this, cx| {
            let picked = rfd::FileDialog::new().pick_folder();
            let result = match picked {
                Some(dir) => service.import_from_path(dir.to_string_lossy().trim()),
                None => Err("已取消选择目录".to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(env) => {
                        let path = env.python_path.clone();
                        this.envs = this.env_service.add_imported(env);
                        this.selected_env = this
                            .envs
                            .iter()
                            .position(|item| same_path(&item.python_path, &path));
                        let name = this
                            .selected_env
                            .and_then(|idx| this.envs.get(idx))
                            .map(|env| env.name.clone())
                            .unwrap_or_default();
                        this.set_status(format!("已导入环境：{name}"), StatusTone::Info);
                        this.load_packages(cx);
                    }
                    Err(err) => {
                        this.set_status(err, StatusTone::Error);
                    }
                }
                this.busy = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// 移除当前选中的环境。
    fn remove_selected(&mut self, cx: &mut Context<Self>) {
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
        cx.notify();

        let service = self.env_service.clone();
        cx.spawn(async move |this, cx| {
            let envs = cx
                .background_executor()
                .spawn(async move { service.remove_imported(&env.python_path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.envs = envs;
                this.selected_env = if idx < this.envs.len() {
                    Some(idx)
                } else {
                    this.envs.len().checked_sub(1)
                };
                this.packages.clear();
                this.selected_package = None;
                this.busy = false;
                this.set_status(format!("已移除环境：{}", env.name), StatusTone::Info);
                cx.notify();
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
        self.selected_package = None;
        cx.notify();
        self.load_packages(cx);
    }

    /// 分两阶段后台加载：先回已安装列表，再补最新版本核对。
    fn load_packages(&mut self, cx: &mut Context<Self>) {
        let Some(env) = self.current_env().cloned() else {
            return;
        };
        if self.busy {
            return;
        }
        self.busy = true;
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
                    return; // 环境已切换，丢弃过期结果
                }
                match installed {
                    Ok(rows) => {
                        this.packages = rows;
                        this.selected_package = None;
                        this.set_status(
                            format!("已安装 {} 个包，正在核对最新版本…", this.packages.len()),
                            StatusTone::Working,
                        );
                        this.check_outdated(&check_path, &check_manager, cx);
                    }
                    Err(err) => {
                        this.packages.clear();
                        this.selected_package = None;
                        this.set_status(format!("读取已安装包失败：{err}"), StatusTone::Error);
                    }
                }
                this.busy = false;
                cx.notify();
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
        self.set_status("正在核对最新版本…", StatusTone::Working);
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
                cx.notify();
            });
        })
        .detach();
    }

    /// 安装弹窗：重置表单后打开。
    fn open_install_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self
            .install_pkg_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.versions.clear();
        self.version_error = None;
        self.selected_version = None;
        self.version_busy = false;

        let weak = cx.weak_entity();
        let pkg_input = self.install_pkg_input.clone();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let weak_c = weak.clone();
            let pkg_c = pkg_input.clone();
            let pkg_f = pkg_c.clone();
            let weak_f = weak.clone();
            dialog
                .title("安装包")
                .width(px(460.))
                .content(move |body, window, cx| {
                    let pkg_input = pkg_c.clone();
                    let snapshot = weak_c.upgrade().map(|entity| entity.read(cx));
                    let versions = snapshot
                        .as_ref()
                        .map(|s| s.versions.clone())
                        .unwrap_or_default();
                    let version_busy = snapshot.as_ref().map(|s| s.version_busy).unwrap_or(false);
                    let version_error = snapshot.as_ref().and_then(|s| s.version_error.clone());
                    let selected = snapshot.as_ref().and_then(|s| s.selected_version.clone());
                    let name_empty = pkg_input.read(cx).value().trim().is_empty();

                    let mut content = body.gap_3().child(config_field("包名".into(), &pkg_input));

                    // 版本查询动作行：查询按钮 + 加载态。
                    let query_weak = weak_c.clone();
                    content = content.child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("query-versions")
                                    .ghost()
                                    // .xsmall()
                                    .label(if version_busy {
                                        "查询中…"
                                    } else {
                                        "查询可用版本"
                                    })
                                    .disabled(name_empty || version_busy)
                                    .on_click(move |_event, window, cx| {
                                        if let Some(this) = query_weak.upgrade() {
                                            this.update(cx, |this, cx| {
                                                this.query_install_versions(window, cx);
                                            });
                                        }
                                    }),
                            )
                            .when(version_busy, |this| this.child(Spinner::new().xsmall())),
                    );

                    if let Some(err) = version_error {
                        content = content.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .child(format!("版本查询不可用：{err}，仍可按包名直接安装")),
                        );
                    } else if version_busy {
                        content = content.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("正在查询版本…"),
                        );
                    } else if !versions.is_empty() {
                        let rows: Vec<AnyElement> = versions
                            .iter()
                            .cloned()
                            .enumerate()
                            .map(|(idx, version)| {
                                let row_weak = weak_c.clone();
                                let selected_row = selected.as_deref() == Some(version.as_str());
                                let label = version.clone();
                                h_flex()
                                    .id(("version-row", idx))
                                    .px_2()
                                    .py_1p5()
                                    .rounded_md()
                                    .when(selected_row, |this| {
                                        this.bg(cx.theme().accent.opacity(0.12))
                                    })
                                    .on_click(move |_event, window, cx| {
                                        if let Some(this) = row_weak.upgrade() {
                                            this.update(cx, |this, cx| {
                                                this.select_version(label.clone(), cx);
                                            });
                                        }
                                        let _ = window;
                                    })
                                    .child(div().text_xs().child(version))
                                    .into_any_element()
                            })
                            .collect();
                        content = content.child(
                            v_flex()
                                .gap_0p5()
                                .h(px(160.))
                                .overflow_y_scrollbar()
                                .children(rows),
                        );
                    }

                    let _ = window;
                    content
                })
                .footer({
                    let snapshot = weak_f.upgrade().map(|entity| entity.read(cx));
                    let busy = snapshot
                        .as_ref()
                        .map(|s| s.busy || s.installing.is_some())
                        .unwrap_or(false);
                    let name_empty = pkg_f.read(cx).value().trim().is_empty();
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.outline().label("取消")))
                        .child(
                            DialogAction::new().child(
                                Button::new("install-confirm")
                                    .primary()
                                    .label("安装")
                                    .disabled(name_empty || busy)
                                    .on_click(move |_event, window, cx| {
                                        if let Some(this) = weak_f.upgrade() {
                                            this.update(cx, |this, cx| {
                                                this.confirm_install_dialog(window, cx);
                                            });
                                        }
                                        window.close_dialog(cx);
                                    }),
                            ),
                        )
                })
        });
    }

    /// 后台按已配置的 uv 源查询包可用版本，结果回填弹窗。
    fn query_install_versions(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let name = self.install_pkg_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.version_error = Some("请先输入包名".to_string());
            cx.notify();
            return;
        }
        if self.version_busy {
            return;
        }
        self.version_busy = true;
        self.version_error = None;
        self.versions.clear();
        self.selected_version = None;
        cx.notify();

        let service = self.package_service.clone();
        cx.spawn(async move |this, cx| {
            let config = UvConfigService::load().unwrap_or_default();
            let index = if config.default_index.is_empty() {
                crate::plugins::pip::package_service::DEFAULT_INDEX.to_string()
            } else {
                config.default_index
            };
            let result = cx
                .background_executor()
                .spawn(async move { service.query_index_versions(&index, &name) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.version_busy = false;
                match result {
                    Ok(versions) => {
                        this.selected_version = versions.first().cloned();
                        this.versions = versions;
                    }
                    Err(err) => this.version_error = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select_version(&mut self, version: String, cx: &mut Context<Self>) {
        self.selected_version = Some(version);
        cx.notify();
    }

    /// 弹窗确认安装：选中版本时拼 `name==version`，否则按裸包名安装。
    fn confirm_install_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.install_pkg_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let spec = match &self.selected_version {
            Some(version) if !version.is_empty() => format!("{name}=={version}"),
            _ => name,
        };
        let Some(env) = self.current_env().cloned() else {
            self.set_status("请先选择一个环境", StatusTone::Info);
            cx.notify();
            return;
        };
        self.install_spec(env, spec, cx);
        let _ = window;
    }

    /// 按安装规格在当前环境安装；子进程在后台执行，仅安装项进入忙碌态，UI 不阻塞整表。
    fn install_spec(&mut self, env: PythonEnvironment, spec: String, cx: &mut Context<Self>) {
        if self.busy || self.installing.is_some() {
            return;
        }
        self.installing = Some(spec.clone());
        self.set_status(format!("正在安装 {spec}…"), StatusTone::Working);
        cx.notify();

        let service = self.package_service.clone();
        let spec_label = spec.clone();
        cx.spawn(async move |this, cx| {
            let output = cx
                .background_executor()
                .spawn(async move { service.install(&env.python_path, &spec, &env.manager) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.installing = None;
                if output.success() {
                    this.set_status(format!("安装完成：{spec_label}"), StatusTone::Info);
                    this.load_packages(cx);
                } else {
                    this.set_status(
                        format!("安装失败：{}", first_line(&output.summary())),
                        StatusTone::Error,
                    );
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
        cx: &mut Context<Self>,
    ) {
        let pkg_name = pkg.name.clone();
        if self.upgrading.is_some() {
            return;
        }
        self.upgrading = Some(pkg_name.clone());
        self.set_status(format!("正在升级 {pkg_name}…"), StatusTone::Working);
        cx.notify();

        let service = self.package_service.clone();
        let env_path = env_path.to_string();
        let manager = manager.to_string();
        let pkg_label = pkg_name.clone();
        let read_env_path = env_path.clone();
        let read_manager = manager.clone();
        let read_pkg = pkg_label.clone();
        let read_service = service.clone();
        cx.spawn(async move |this, cx| {
            let output = cx
                .background_executor()
                .spawn(async move { service.upgrade(&env_path, &pkg_label, &manager) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.upgrading = None;
                if !output.success() {
                    this.set_status(
                        format!("升级失败：{}", first_line(&output.summary())),
                        StatusTone::Error,
                    );
                    cx.notify();
                    return;
                }
                // 仅更新该行：拉取该环境已装版本，命中同名包则替换版本，不整表清空。
                let rows = read_service.list_installed(&read_env_path, &read_manager);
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
                    this.set_status(format!("升级完成：{read_pkg}"), StatusTone::Info);
                } else {
                    this.set_status(
                        format!("升级完成：{read_pkg}（版本回读失败）"),
                        StatusTone::Info,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 卸载当前选中的包。
    fn uninstall_package(&mut self, cx: &mut Context<Self>) {
        let Some(pkg) = self
            .selected_package
            .and_then(|idx| self.packages.get(idx))
            .cloned()
        else {
            self.set_status("请先选择要卸载的包", StatusTone::Info);
            cx.notify();
            return;
        };
        let Some(env) = self.current_env().cloned() else {
            self.set_status("请先选择环境", StatusTone::Info);
            cx.notify();
            return;
        };
        if self.busy || self.installing.is_some() {
            return;
        }
        let pkg_name = pkg.name.clone();
        self.installing = Some(pkg_name.clone());
        self.set_status(format!("正在卸载 {pkg_name}…"), StatusTone::Working);
        cx.notify();

        let service = self.package_service.clone();
        cx.spawn(async move |this, cx| {
            let output = cx
                .background_executor()
                .spawn(async move { service.uninstall(&env.python_path, &pkg.name, &env.manager) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.installing = None;
                if output.success() {
                    this.set_status(format!("已卸载：{pkg_name}"), StatusTone::Info);
                    this.load_packages(cx);
                } else {
                    this.set_status(
                        format!("卸载失败：{}", first_line(&output.summary())),
                        StatusTone::Error,
                    );
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn select_package(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx >= self.packages.len() {
            return;
        }
        self.selected_package = Some(idx);
        cx.notify();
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
                    Ok(_) => this.set_status("uv 配置已保存", StatusTone::Info),
                    Err(err) => {
                        this.set_status(format!("uv 配置保存失败：{err}"), StatusTone::Error)
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 打开包详情对话框：后台执行 `uv pip show`，面板内展示加载态 / 元数据 / 错误。
    fn open_detail_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        env: PythonEnvironment,
        row: PackageRow,
    ) {
        let service = self.package_service.clone();
        let detail = cx.new(|cx| {
            PackageDetailPanel::new(cx, env.python_path, env.manager, row.name.clone(), service)
        });
        let title = format!("包详情 · {}", row.name);
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let detail = detail.clone();
            let title = title.clone();
            dialog
                .title(title)
                .width(px(560.))
                .content(move |body, _window, _cx| body.child(detail.clone().into_any_element()))
        });
    }

    /// 打开 uv 缓存对话框：展示目录 / 大小，提供清空与清理过期两个操作。
    fn open_cache_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cache_dir = String::new();
        self.cache_size = String::new();
        self.cache_busy = true;
        self.cache_message = None;
        self.refresh_cache_info(cx);

        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let weak_c = weak.clone();
            let weak_f = weak.clone();

            dialog
                .title("uv 缓存")
                .width(px(460.))
                .content(move |body, _window, cx| {
                    let snapshot = weak_c.upgrade().map(|entity| entity.read(cx));
                    let dir = snapshot
                        .as_ref()
                        .map(|s| s.cache_dir.clone())
                        .unwrap_or_default();
                    let size = snapshot
                        .as_ref()
                        .map(|s| s.cache_size.clone())
                        .unwrap_or_default();
                    let busy = snapshot.as_ref().map(|s| s.cache_busy).unwrap_or(false);
                    let message = snapshot.as_ref().and_then(|s| s.cache_message.clone());

                    let mut content = body.gap_3();
                    content = content.child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(64.))
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("目录"),
                            )
                            .child(div().flex_1().text_xs().child(dir_or_placeholder(&dir))),
                    );
                    content = content.child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(64.))
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("大小"),
                            )
                            .child(div().flex_1().text_xs().child(dir_or_placeholder(&size))),
                    );

                    if busy && dir.is_empty() && size.is_empty() {
                        content = content.child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(Spinner::new().xsmall())
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child("正在读取缓存信息…"),
                                ),
                        );
                    }

                    if let Some((text, tone)) = message {
                        let color = match tone {
                            StatusTone::Error => cx.theme().danger,
                            StatusTone::Success => cx.theme().success,
                            StatusTone::Working => cx.theme().accent,
                            StatusTone::Info => cx.theme().muted_foreground,
                        };
                        content = content.child(div().text_xs().text_color(color).child(text));
                    }
                    content
                })
                .footer({
                    let snapshot = weak_f.upgrade().map(|entity| entity.read(cx));
                    let busy = snapshot.as_ref().map(|s| s.cache_busy).unwrap_or(false);
                    let prune_weak = weak_f.clone();
                    let clean_weak = weak_f.clone();
                    DialogFooter::new()
                        // .child(DialogClose::new().trigger(|b| b.outline().label("关闭")))
                        .child(
                            Button::new("cache-prune")
                                .primary()
                                .label("清理过期")
                                .disabled(busy)
                                .on_click(move |_event, _window, cx| {
                                    if let Some(this) = prune_weak.upgrade() {
                                        this.update(cx, |this, cx| {
                                            this.run_cache_action(CacheAction::Prune, cx);
                                        });
                                    }
                                }),
                        )
                        .child(
                            Button::new("cache-clean")
                                .danger()
                                .label("清理全部")
                                .disabled(busy)
                                .on_click(move |_event, _window, cx| {
                                    if let Some(this) = clean_weak.upgrade() {
                                        this.update(cx, |this, cx| {
                                            this.run_cache_action(CacheAction::Clean, cx);
                                        });
                                    }
                                }),
                        )
                })
        });
    }

    /// 打开环境信息对话框：后台自省解释器与 uv 版本，结构化展示。
    fn open_env_info_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(env) = self.current_env().cloned() else {
            self.set_status("请先选择环境", StatusTone::Info);
            cx.notify();
            return;
        };
        self.info_busy = true;
        self.info = None;
        self.info_uv = String::new();
        self.info_error = None;

        let service = self.package_service.clone();
        let env_path = env.python_path.clone();
        cx.spawn(async move |this, cx| {
            let inspect = service.inspect(&env_path);
            let uv = service.uv_version();
            let _ = this.update(cx, |this, cx| {
                let mut errors: Vec<String> = Vec::new();
                match inspect {
                    Ok(inspect) => this.info = Some(inspect),
                    Err(err) => errors.push(err),
                }
                this.info_uv = non_blank(&uv.stdout)
                    .or_else(|| non_blank(&uv.stderr))
                    .unwrap_or_default()
                    .to_string();
                if !uv.success() && this.info_uv.is_empty() {
                    errors.push("uv 版本不可用".to_string());
                }
                this.info_error = if errors.is_empty() {
                    None
                } else {
                    Some(errors.join("；"))
                };
                this.info_busy = false;
                cx.notify();
            });
        })
        .detach();

        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let weak_c = weak.clone();
            dialog
                .title("环境信息")
                .width(px(660.))
                .content(move |body, _window, cx| {
                    let snapshot = weak_c.upgrade().map(|entity| entity.read(cx));
                    let busy = snapshot.as_ref().map(|s| s.info_busy).unwrap_or(true);
                    let info = snapshot.as_ref().and_then(|s| s.info.clone());
                    let uv = snapshot
                        .as_ref()
                        .map(|s| s.info_uv.clone())
                        .unwrap_or_default();
                    let error = snapshot.as_ref().and_then(|s| s.info_error.clone());
                    let env_name = snapshot
                        .as_ref()
                        .and_then(|s| s.current_env().map(|e| e.name.clone()))
                        .unwrap_or_default();

                    let mut content = body.gap_3();
                    if busy && info.is_none() {
                        content = content.child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(Spinner::new().xsmall())
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child("正在读取环境信息…"),
                                ),
                        );
                    }
                    if let Some(err) = error {
                        content =
                            content.child(div().text_xs().text_color(cx.theme().danger).child(err));
                    }
                    if let Some(info) = info {
                        content = content.child(Self::render_info_fields(&info, &env_name, &uv));
                    }
                    content
                })
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.outline().label("关闭"))),
                )
        });
    }

    /// 环境信息键值行：字段与来源见调研结论；拿不到的值显示占位，不编造。
    fn render_info_fields(info: &EnvInspect, env_name: &str, uv: &str) -> AnyElement {
        // let index = UvConfigService::load()
        //     .map(|cfg| cfg.default_index)
        //     .unwrap_or_default();
        let is_venv = info.is_virtual_env();
        let arch_bits = format!("{} · {} 位", info.architecture, info.pointer_bits);
        let rows = vec![
            DescriptionItem::new("名  称").value(env_name.to_string()),
            DescriptionItem::new("解释器").value(info.executable.clone()),
            DescriptionItem::new("实  现").value(display_impl(&info.implementation)),
            DescriptionItem::new("版  本").value(info.python_version.clone()),
            DescriptionItem::new("架构/位数").value(arch_bits),
            DescriptionItem::new("目  录").value(if is_venv {
                info.prefix.clone()
            } else {
                "—（系统环境）".into()
            }),
            DescriptionItem::new("是否系统环境").value(if is_venv { "否" } else { "是" }),
            DescriptionItem::new("uv 版本").value(if uv.trim().is_empty() {
                "不可用".into()
            } else {
                uv.to_string()
            }),
            // DescriptionItem::new("当前主镜像 index-url").value(
            //     if index.trim().is_empty() { "未配置".into() } else { index }
            // ),
        ];
        DescriptionList::horizontal()
            // .bordered(false)
            .columns(1)
            .children(rows)
            .into_any_element()
    }

    /// 后台读取缓存目录与大小，回写对话框状态。
    fn refresh_cache_info(&mut self, cx: &mut Context<Self>) {
        self.cache_busy = true;
        self.cache_message = None;
        cx.notify();

        let service = UvCacheService::default();
        cx.spawn(async move |this, cx| {
            let dir = service.dir();
            let size = service.size();
            let _ = this.update(cx, |this, cx| {
                let mut errors: Vec<String> = Vec::new();
                match dir {
                    Ok(d) => this.cache_dir = d,
                    Err(e) => {
                        this.cache_dir = String::new();
                        errors.push(e);
                    }
                }
                match size {
                    Ok(s) => this.cache_size = s,
                    Err(e) => {
                        this.cache_size = String::new();
                        errors.push(e);
                    }
                }
                this.cache_message = if errors.is_empty() {
                    None
                } else {
                    Some((errors.join("；"), StatusTone::Error))
                };
                this.cache_busy = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// 后台执行缓存清理（clean / prune），成功后回读大小，失败如实透出错误。
    fn run_cache_action(&mut self, action: CacheAction, cx: &mut Context<Self>) {
        if self.cache_busy {
            return;
        }
        self.cache_busy = true;
        let pending = match action {
            CacheAction::Clean => "正在清空全部缓存…",
            CacheAction::Prune => "正在清理过期缓存…",
        };
        self.cache_message = Some((pending.into(), StatusTone::Working));
        cx.notify();

        let service = UvCacheService::default();
        cx.spawn(async move |this, cx| {
            let res = match action {
                CacheAction::Clean => service.clean(),
                CacheAction::Prune => service.prune(),
            };
            let outcome = if res.success() {
                Ok(match action {
                    CacheAction::Clean => "已清空全部缓存",
                    CacheAction::Prune => "已清理过期缓存条目",
                })
            } else {
                Err(first_line(&res.summary()))
            };
            let size = service.size();
            let _ = this.update(cx, |this, cx| {
                if let Ok(s) = size {
                    this.cache_size = s;
                }
                this.cache_message = Some(match outcome {
                    Ok(msg) => (msg.into(), StatusTone::Success),
                    Err(err) => (err, StatusTone::Error),
                });
                this.cache_busy = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// 打开 uv 源配置对话框：读写用户级 uv.toml，界面不暴露源文件。
    fn open_config_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let config = UvConfigService::load().unwrap_or_default();
        let config_path =
            UvConfigService::config_path().unwrap_or_else(|_| PathBuf::from("uv.toml"));
        let extra_initial = config.extra_indexes.first().cloned().unwrap_or_default();

        let index_url =
            cx.new(|cx| InputState::new(window, cx).default_value(config.default_index));
        let extra_url = cx.new(|cx| InputState::new(window, cx).default_value(extra_initial));

        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let index_c = index_url.clone();
            let extra_c = extra_url.clone();
            let path_c = config_path.clone();
            let weak_c = weak.clone();
            let index_f = index_c.clone();
            let extra_f = extra_c.clone();

            dialog
                .title("uv 源配置")
                .width(px(560.))
                .content(move |body, _window, _cx| {
                    body.gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(_cx.theme().muted_foreground)
                                .child(format!(
                                    "配置文件：{}\n用户级配置，对 uv / uv pip 命令生效",
                                    path_c.display()
                                )),
                        )
                        .child(config_field("主源（默认索引）".into(), &index_c))
                        .child(mirror_preset_field(&index_c))
                        .child(config_field("附加源（可选）".into(), &extra_c))
                })
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.outline().label("取消")))
                        .child(DialogAction::new().child(
                            Button::new("config-save").primary().label("保存").on_click(
                                move |_event, window, cx| {
                                    let read = |state: &Entity<InputState>| {
                                        state.read(cx).value().trim().to_string()
                                    };
                                    let main = read(&index_f);
                                    let extra = read(&extra_f);
                                    let extra_indexes = if extra.is_empty() {
                                        Vec::new()
                                    } else {
                                        vec![extra]
                                    };
                                    let config = UvIndexConfig {
                                        default_index: main,
                                        extra_indexes,
                                    };
                                    if let Some(this) = weak_c.upgrade() {
                                        this.update(cx, |this, cx| {
                                            this.apply_uv_config(config, cx)
                                        });
                                    }
                                    window.close_dialog(cx);
                                },
                            ),
                        )),
                )
        });
    }
}

/// 镜像预设下拉：选中后回填主源 URL。
fn mirror_preset_field(index: &Entity<InputState>) -> AnyElement {
    let index_c = index.clone();
    let trigger = Button::new("mirror-preset")
        .outline()
        .label("选择镜像预设")
        .dropdown_caret(true);

    h_flex()
        .gap_2()
        .items_center()
        .child(div().w(px(150.)).child(""))
        .child(trigger.dropdown_menu(move |menu, _window, _cx| {
            let mut menu = menu.min_w(px(220.));
            for mirror in UV_MIRRORS {
                let index_c = index_c.clone();
                let url = mirror.index_url;
                menu = menu.item(
                    PopupMenuItem::new(mirror.name).on_click(move |_, window, cx| {
                        index_c.update(cx, |state, cx| state.set_value(url, window, cx));
                    }),
                );
            }
            menu
        }))
        .into_any_element()
}

fn config_field(label: SharedString, state: &Entity<InputState>) -> AnyElement {
    h_flex()
        .gap_2()
        .items_center()
        .child(div().w(px(150.)).child(label))
        .child(div().flex_1().child(Input::new(state)))
        .into_any_element()
}

impl Render for PipPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("pip-panel")
            .size_full()
            .flex_col()
            .overflow_hidden()
            .p_3()
            .gap_2()
            .child(self.render_header(cx))
            .child(self.render_package_pane(cx))
            .child(self.render_status_bar(cx))
    }
}

impl PipPanel {
    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .items_center()
            .gap_2()
            .child("环境".into_any_element())
            .child(self.render_env_selector(cx))
            .child(div().flex_1())
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(
                        Button::new("refresh-envs")
                            .ghost()
                            .icon(IconName::RefreshCw)
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_envs(cx))),
                    )
                    .child(
                        Button::new("import-env")
                            .ghost()
                            .label("导入虚拟环境")
                            .on_click(cx.listener(|this, _, _, cx| this.import_environment(cx))),
                    )
                    .child(Button::new("config-env").ghost().label("配置").on_click(
                        cx.listener(|this, _, window, cx| this.open_config_dialog(window, cx)),
                    ))
                    .child(
                        Button::new("remove-env")
                            .danger()
                            .label("移除")
                            .disabled(self.selected_env.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.remove_selected(cx))),
                    )
                    .child(Button::new("cache-env").ghost().label("缓存").on_click(
                        cx.listener(|this, _, window, cx| this.open_cache_dialog(window, cx)),
                    ))
                    .child(Button::new("info-env").ghost().label("环境信息").on_click(
                        cx.listener(|this, _, window, cx| this.open_env_info_dialog(window, cx)),
                    )),
            )
    }

    /// 环境下拉：替换旧的左侧环境列表。
    fn render_env_selector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.current_env();
        let label = current
            .map(|env| env.name.clone())
            .unwrap_or_else(|| "选择 Python 环境".to_string());
        let env_count = self.envs.len();

        let trigger = Button::new("env-selector")
            .primary()
            .large()
            .min_w(px(260.))
            .label(label)
            .disabled(self.envs.is_empty())
            .dropdown_caret(true);

        let items: Vec<(usize, PythonEnvironment)> =
            self.envs.iter().cloned().enumerate().collect();
        let weak = cx.weak_entity();
        trigger.dropdown_menu(move |menu, _window, _cx| {
            let mut menu = menu.min_w(px(260.)).max_w(px(360.));
            for (idx, env) in items.iter().cloned() {
                let checked = weak
                    .upgrade()
                    .map(|e| e.read(_cx).selected_env == Some(idx))
                    .unwrap_or(false);
                let env_clone = env.clone();
                let weak = weak.clone();
                menu = menu.item(
                    PopupMenuItem::new(env_clone.name.clone())
                        .checked(checked)
                        .on_click(move |_event, window, cx| {
                            if let Some(this) = weak.upgrade() {
                                this.update(cx, |this, cx| this.select_env(idx, cx));
                            }
                            let _ = window;
                        }),
                );
            }
            let _ = env_count;
            menu
        })
    }

    /// 包列表操作台：在表头命令行与底部状态栏之间占满剩余高度，列表内部滚动。
    fn render_package_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .gap_2()
            .child(self.render_command_bar(cx))
            .child(self.render_package_table(cx))
    }

    fn render_command_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_2()
            .items_center()
            .child(
                div().flex_1().child(
                    Input::new(&self.query_input)
                        // .small()
                        .aria_label("搜索已安装包"),
                ),
            )
            .child(
                Button::new("install-pkg")
                    .primary()
                    .label("安装")
                    .disabled(self.selected_env.is_none() || self.busy || self.installing.is_some())
                    .when(self.installing.is_some(), |this| {
                        this.child(Spinner::new().xsmall())
                    })
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open_install_dialog(window, cx)),
                    ),
            )
            .child(
                Button::new("upgrade-pkg")
                    .ghost()
                    .label("升级")
                    .disabled(
                        self.selected_package.is_none() || self.busy || self.upgrading.is_some(),
                    )
                    .when(self.upgrading.is_some(), |this| {
                        this.child(Spinner::new().xsmall())
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        let Some(idx) = this.selected_package else {
                            return;
                        };
                        let Some(pkg) = this.packages.get(idx).cloned() else {
                            return;
                        };
                        let Some(env) = this.current_env().cloned() else {
                            return;
                        };
                        this.upgrade_package(&env.python_path, &env.manager, &pkg, cx);
                    })),
            )
            .child(
                Button::new("uninstall-pkg")
                    .danger()
                    .label("卸载")
                    .disabled(
                        self.selected_package.is_none() || self.busy || self.installing.is_some(),
                    )
                    .when(self.installing.is_some(), |this| {
                        this.child(Spinner::new().xsmall())
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.uninstall_package(cx))),
            )
    }

    fn render_package_table(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.query_input.read(cx).value().trim().to_lowercase();

        let mut rows: Vec<AnyElement> = Vec::new();
        let mut empty_text: Option<&str> = None;

        if self.selected_env.is_none() {
            empty_text = Some("请先选择环境");
        } else if self.busy {
            empty_text = Some("正在读取已安装包…");
        } else if self.packages.is_empty() {
            empty_text = Some("该环境没有已安装的包");
        } else if query.is_empty() {
            for (idx, pkg) in self.packages.iter().enumerate() {
                rows.push(self.render_package_row(idx, pkg, cx).into_any_element());
            }
        } else {
            for (idx, pkg) in self.packages.iter().enumerate() {
                if pkg.name.to_lowercase().contains(&query) {
                    rows.push(self.render_package_row(idx, pkg, cx).into_any_element());
                }
            }
            if rows.is_empty() {
                empty_text = Some("没有匹配搜索的包");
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
                    .id("pkg-list")
                    .overflow_y_scrollbar()
                    .children(rows),
            )
    }

    fn render_table_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_2()
            .px_2()
            .py_0p5()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(div().w(px(220.)).child("名称"))
            .child(div().w(px(90.)).child("版本"))
            .child(div().w(px(100.)).child("最新版本"))
            .child(div().flex_1().child("位置"))
            .child(div().w(px(80.)).child("状态"))
            .child(div().w(px(130.)).child("操作"))
    }

    fn render_package_row(
        &self,
        idx: usize,
        pkg: &PackageRow,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.selected_package == Some(idx);
        let upgradable = pkg.upgradable();
        let latest = pkg.latest_version.clone().unwrap_or_else(|| "—".into());
        let location = pkg.location.clone().unwrap_or_else(|| "—".into());
        let upgrading_row = self
            .upgrading
            .as_deref()
            .map(|name| same_path(name, &pkg.name))
            .unwrap_or(false);
        let uninstalling_row = self
            .installing
            .as_deref()
            .map(|name| same_path(name, &pkg.name))
            .unwrap_or(false);
        let row_busy = upgrading_row || uninstalling_row;
        let row_status = if upgrading_row {
            Some("升级中")
        } else if uninstalling_row {
            Some("卸载中")
        } else {
            None
        };

        h_flex()
            .id(("pkg", idx))
            .gap_2()
            .px_2()
            .py_1p5()
            .items_center()
            .rounded_md()
            .border_b_1()
            .border_color(cx.theme().border)
            .when(selected, |this| this.bg(cx.theme().accent.opacity(0.12)))
            .on_click(cx.listener(move |this, _, _, cx| this.select_package(idx, cx)))
            .child(div().w(px(220.)).text_sm().child(pkg.name.clone()))
            .child(
                div()
                    .w(px(90.))
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(pkg.version.clone()),
            )
            .child(div().w(px(100.)).text_xs().child(latest))
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(location),
            )
            .child(
                div().w(px(80.)).child(match row_status {
                    Some(text) => div()
                        .text_xs()
                        .text_color(cx.theme().accent)
                        .child(text)
                        .into_any_element(),
                    None => self.render_status(pkg, cx),
                }),
            )
            .child(
                div()
                    .w(px(130.))
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new(("row-upgrade", idx))
                            .ghost()
                            .xsmall()
                            .label(if upgrading_row { "升级中" } else { "升级" })
                            .disabled(!upgradable || row_busy || self.busy)
                            .when(row_busy, |this| this.child(Spinner::new().xsmall()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_package(idx, cx);
                                let Some(env) = this.current_env().cloned() else {
                                    return;
                                };
                                let Some(row) = this.packages.get(idx).cloned() else {
                                    return;
                                };
                                this.upgrade_package(&env.python_path, &env.manager, &row, cx);
                            })),
                    )
                    .child(
                        Button::new(("row-detail", idx))
                            .ghost()
                            .xsmall()
                            .label("详情")
                            .disabled(row_busy || self.busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_package(idx, cx);
                                let Some(env) = this.current_env().cloned() else {
                                    return;
                                };
                                let Some(row) = this.packages.get(idx).cloned() else {
                                    return;
                                };
                                this.open_detail_dialog(window, cx, env, row);
                            })),
                    ),
            )
    }

    fn render_status(&self, pkg: &PackageRow, cx: &mut Context<Self>) -> AnyElement {
        let upgradable = pkg.upgradable();
        if upgradable {
            h_flex()
                .items_center()
                .gap_1()
                .text_xs()
                .text_color(cx.theme().warning)
                .child(div().w_2().h_2().rounded_full().bg(cx.theme().warning))
                .child("可升级")
                .into_any_element()
        } else if pkg.latest_version.is_none() && self.outdated_busy {
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("核对中…")
                .into_any_element()
        } else {
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("最新")
                .into_any_element()
        }
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let status_color = match self.status_tone {
            StatusTone::Error => cx.theme().danger,
            StatusTone::Success => cx.theme().success,
            StatusTone::Working => cx.theme().accent,
            StatusTone::Info => cx.theme().muted_foreground,
        };
        // 底部栏需要显式高度并禁止收缩：本布局引擎中自适应高度的 flex 子项会被压缩到 0，
        // 参考 GPUI 自带的 BottomBarDemo（h(40) + size_full）。
        div().h(px(28.)).flex_shrink_0().child(
            StatusBar::new()
                .size_full()
                .left(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .when(
                            self.busy
                                || self.outdated_busy
                                || self.upgrading.is_some()
                                || self.installing.is_some(),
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
                        .child(div().child(format!("环境 {}", self.envs.len())))
                        .child(div().child(format!("包 {}", self.packages.len()))),
                ),
        )
    }
}

fn same_path(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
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
