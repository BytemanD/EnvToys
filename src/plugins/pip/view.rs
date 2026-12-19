//! Pip 模块界面层：左侧环境列表 + 右侧包列表操作台。
//!
//! 业务规则全部复用 `env_service` / `package_service`；本文件只负责视图状态、
//! 交互回调整编与异步任务调度。后续新插件在 `plugins/` 下独立分目录，不堆积在此。
//!
//! 性能约束（硬约束）：所有子进程操作都在后台执行器里跑，UI 线程不阻塞；
//! 已安装列表先回包渲染，最新版本核对作为后台第二阶段补全，界面始终可响应。

use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable, StyledExt,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement,
    status_bar::StatusBar,
    spinner::Spinner,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, Subscription, Window, div, px};

use crate::plugins::pip::env_service::PythonEnvService;
use crate::plugins::pip::models::{PackageRow, PythonEnvironment};
use crate::plugins::pip::package_service::PipPackageService;

/// 状态栏消息的语气，决定文字颜色。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum StatusTone {
    #[default]
    Info,
    Working,
    Error,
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
    status: String,
    status_tone: StatusTone,
    install_input: Entity<InputState>,
    _install_events: Subscription,
    query_input: Entity<InputState>,
    _query_events: Subscription,
}

impl PipPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let env_service = PythonEnvService::default();
        let envs = env_service.load_imported();
        let selected_env = (!envs.is_empty()).then_some(0);
        let package_service = PipPackageService;

        let install_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("包名或安装规格，如 requests==2.32.3")
        });
        let install_events = cx.subscribe_in(
            &install_input,
            window,
            |this, _input, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.install(window, cx);
                }
            },
        );

        let query_input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索已安装包…"));
        let query_events = cx.subscribe_in(
            &query_input,
            window,
            |_this, _input, event, _window, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            },
        );

        let mut this = Self {
            env_service,
            package_service,
            envs,
            selected_env,
            packages: Vec::new(),
            selected_package: None,
            busy: false,
            outdated_busy: false,
            status: "就绪".into(),
            status_tone: StatusTone::Info,
            install_input,
            _install_events: install_events,
            query_input,
            _query_events: query_events,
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
        self.set_status(format!("正在读取「{}」的已安装包…", env.name), StatusTone::Working);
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
    fn check_outdated(
        &mut self,
        env_path: &str,
        manager: &str,
        cx: &mut Context<Self>,
    ) {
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

    /// 安装输入框中的包名或规格。
    fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let spec = self.install_input.read(cx).value().trim().to_string();
        if spec.is_empty() {
            self.set_status("请输入包名或安装规格", StatusTone::Info);
            cx.notify();
            return;
        }
        let Some(env) = self.current_env().cloned() else {
            self.set_status("请先选择一个环境", StatusTone::Info);
            cx.notify();
            return;
        };
        if self.busy {
            return;
        }

        // 在 UI 上下文内清空输入框，避免把窗口句柄带进异步任务。
        let _ = self.install_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });

        self.busy = true;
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
                this.busy = false;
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

    /// 升级当前选中的包。
    fn upgrade_package(&mut self, cx: &mut Context<Self>) {
        let Some(pkg) = self
            .selected_package
            .and_then(|idx| self.packages.get(idx))
            .cloned()
        else {
            self.set_status("请先选择要升级的包", StatusTone::Info);
            cx.notify();
            return;
        };
        let Some(env) = self.current_env().cloned() else {
            self.set_status("请先选择环境", StatusTone::Info);
            cx.notify();
            return;
        };
        if self.busy {
            return;
        }
        let pkg_name = pkg.name.clone();
        self.busy = true;
        self.set_status(format!("正在升级 {pkg_name}…"), StatusTone::Working);
        cx.notify();

        let service = self.package_service.clone();
        cx.spawn(async move |this, cx| {
            let output = cx
                .background_executor()
                .spawn(async move { service.upgrade(&env.python_path, &pkg.name, &env.manager) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if output.success() {
                    this.set_status(format!("升级完成：{pkg_name}"), StatusTone::Info);
                    this.load_packages(cx);
                } else {
                    this.set_status(
                        format!("升级失败：{}", first_line(&output.summary())),
                        StatusTone::Error,
                    );
                    cx.notify();
                }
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
        if self.busy {
            return;
        }
        let pkg_name = pkg.name.clone();
        self.busy = true;
        self.set_status(format!("正在卸载 {pkg_name}…"), StatusTone::Working);
        cx.notify();

        let service = self.package_service.clone();
        cx.spawn(async move |this, cx| {
            let output = cx
                .background_executor()
                .spawn(async move { service.uninstall(&env.python_path, &pkg.name, &env.manager) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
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
}

impl Render for PipPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("pip-panel")
            .size_full()
            .p_3()
            .gap_2()
            .child(self.render_header(cx))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .gap_2()
                    .child(self.render_env_pane(cx))
                    .child(self.render_package_pane(cx)),
            )
            .child(self.render_status_bar(cx))
    }
}

impl PipPanel {
    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let subtitle = match self.current_env() {
            Some(env) => format!(
                "{} · Python {} · {}",
                env.name, env.python_version, env.manager
            ),
            None => "未选择环境".to_string(),
        };
        h_flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                v_flex()
                    .gap_0p5()
                    .child(div().text_sm().font_semibold().child("Python 包管理"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(subtitle),
                    ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(
                        Button::new("refresh-envs")
                            .ghost()
                            .xsmall()
                            .label("刷新")
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_envs(cx))),
                    )
                    .child(
                        Button::new("import-env")
                            .ghost()
                            .xsmall()
                            .label("导入虚拟环境")
                            .on_click(cx.listener(|this, _, _, cx| this.import_environment(cx))),
                    )
                    .child(
                        Button::new("remove-env")
                            .danger()
                            .ghost()
                            .xsmall()
                            .label("移除")
                            .disabled(self.selected_env.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.remove_selected(cx))),
                    )
                    // 以下按钮业务后置，明确标注占位，不接通子进程。
                    .child(
                        Button::new("cache-env")
                            .ghost()
                            .xsmall()
                            .disabled(true)
                            .label("缓存 · 占位"),
                    )
                    .child(
                        Button::new("config-env")
                            .ghost()
                            .xsmall()
                            .disabled(true)
                            .label("配置 · 占位"),
                    )
                    .child(
                        Button::new("info-env")
                            .ghost()
                            .xsmall()
                            .disabled(true)
                            .label("环境信息 · 占位"),
                    ),
            )
    }

    fn render_env_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        for (idx, env) in self.envs.iter().enumerate() {
            rows.push(self.render_env_row(idx, env, cx).into_any_element());
        }
        let mut body = div()
            .flex_1()
            .min_h_0()
            .id("env-list")
            .overflow_y_scrollbar();
        if self.envs.is_empty() {
            body = body.child(
                div()
                    .p_3()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        "暂无环境。点击「刷新」检测系统 Python，或「导入虚拟环境」添加本地 venv。",
                    ),
            );
        } else {
            body = body.children(rows);
        }
        v_flex()
            .w(px(200.))
            .h_full()
            .min_h_0()
            .gap_1()
            .child(
                div()
                    .px_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("环境"),
            )
            .child(body)
    }

    fn render_env_row(
        &self,
        idx: usize,
        env: &PythonEnvironment,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.selected_env == Some(idx);
        h_flex()
            .id(("env", idx))
            .px_2()
            .py_1p5()
            .gap_2()
            .items_center()
            .cursor_pointer()
            .rounded_md()
            .when(selected, |this| this.bg(cx.theme().list_active))
            .on_click(cx.listener(move |this, _, _, cx| this.select_env(idx, cx)))
            .child(
                v_flex()
                    .gap_0p5()
                    .flex_1()
                    .child(div().text_sm().child(env.name.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(env.python_version.clone()),
                    ),
            )
    }

    fn render_package_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .flex_1()
            .h_full()
            .min_h_0()
            .gap_2()
            .child(self.render_command_bar(cx))
            .child(self.render_package_table(cx))
    }

    fn render_command_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_2()
            .items_center()
            .child(div().flex_1().child(
                Input::new(&self.query_input)
                    .small()
                    .aria_label("搜索已安装包"),
            ))
            .child(div().w(px(200.)).child(
                Input::new(&self.install_input)
                    .small()
                    .aria_label("安装包名或规格"),
            ))
            .child(
                Button::new("install-pkg")
                    .primary()
                    .xsmall()
                    .label("安装")
                    .disabled(self.selected_env.is_none() || self.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.install(window, cx))),
            )
            .child(
                Button::new("upgrade-pkg")
                    .ghost()
                    .xsmall()
                    .label("升级")
                    .disabled(self.selected_package.is_none() || self.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.upgrade_package(cx))),
            )
            .child(
                Button::new("uninstall-pkg")
                    .danger()
                    .ghost()
                    .xsmall()
                    .label("卸载")
                    .disabled(self.selected_package.is_none() || self.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.uninstall_package(cx))),
            )
    }

    fn render_package_table(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self
            .query_input
            .read(cx)
            .value()
            .trim()
            .to_lowercase();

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
            .gap_0()
            .child(self.render_table_header(cx))
            .child(div().flex_1().min_h_0().id("pkg-list").overflow_y_scrollbar().children(rows))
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

        h_flex()
            .id(("pkg", idx))
            .gap_2()
            .px_2()
            .py_1p5()
            .items_center()
            .cursor_pointer()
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
            .child(div().w(px(80.)).child(self.render_status(pkg, cx)))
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
                            .label("升级")
                            .disabled(!upgradable || self.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_package(idx, cx);
                                this.upgrade_package(cx);
                            })),
                    )
                    .child(
                        Button::new(("row-detail", idx))
                            .ghost()
                            .xsmall()
                            .disabled(true)
                            .label("详情"),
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
            StatusTone::Working => cx.theme().accent,
            StatusTone::Info => cx.theme().muted_foreground,
        };
        StatusBar::new()
            .left(
                h_flex()
                    .items_center()
                    .gap_2()
                    .when(self.busy || self.outdated_busy, |this| {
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
                    .child(div().child(format!("环境 {}", self.envs.len())))
                    .child(div().child(format!("包 {}", self.packages.len()))),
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
