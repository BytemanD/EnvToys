//! Go 多版本模块界面层：官方 zip 在线目录、本地 zip / 本机导入、默认 GOROOT 与 GOPROXY 快捷设置。
//!
//! 所有下载、解压、子进程与数据库操作都在后台执行器里跑，UI 线程不阻塞。
//! 安装机制与 JDK 一致：下载 zip → SHA-256 校验 → 解压到指定目录，不运行 msi 安装器。

use std::cell::RefCell;
use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    spinner::Spinner,
    table::TableState,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, Window, div, px};

use crate::components::design::{SPACE_2, SPACE_3, StatusTone};
use crate::components::ModuleStatus;
use crate::components::typography::caption;
use crate::components::view_switch::ListViewMode;
use crate::components::icons;
use crate::core::task_center::{TaskCenter, finish_task};
use crate::core::user_env;
use crate::plugins::go::feed;
use crate::plugins::go::models::{
    GoInstall, GoRelease, compare_versions, is_same_version, parse_version_from_archive,
};
use crate::plugins::go::service::GoService;
use crate::plugins::go::table::{GoTableDelegate, GoVersionRow};

/// Go 操作台视图。
pub struct GoPanel {
    service: GoService,
    tasks: Entity<TaskCenter>,
    installs: Vec<GoInstall>,
    /// 三态列表视图：默认仅显示已安装，在线目录按需懒加载。
    view_mode: ListViewMode,
    table_state: Entity<TableState<GoTableDelegate>>,
    /// 合并后的可见行缓存：由 `refresh_table` 失效，按行/列渲染时只读缓存。
    rows_cache: RefCell<Option<Vec<GoVersionRow>>>,
    releases: Vec<GoRelease>,
    catalog_loading: bool,
    catalog_error: Option<String>,
    /// 在线目录是否成功加载过（用于开关数量与懒加载判定）。
    catalog_loaded: bool,
    /// 当前后台任务对应的行/操作 key；供表格代理判断按钮忙碌态。
    pub(crate) pending: Option<String>,
    /// 本地 zip 的可选 SHA-256 输入框。
    sha_input: Entity<InputState>,
    picked_zip: Option<PathBuf>,
    /// 当前用户级 `GOPROXY`（注册优先，回退进程环境）。
    goproxy_value: Option<String>,
    goproxy_input: Entity<InputState>,
    status: ModuleStatus,
}

impl GoPanel {
    pub fn new(
        tasks: Entity<TaskCenter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let service = GoService::default();
        let installs = service.list_installs();
        let sha_input = cx
            .new(|cx| InputState::new(window, cx).placeholder("可选：本地 zip 的 SHA-256 校验值"));
        let goproxy_value = user_env::read_go_proxy();
        let goproxy_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://goproxy.cn,direct（留空恢复默认）")
                .default_value(goproxy_value.clone().unwrap_or_default())
        });
        let panel_entity = cx.entity();
        let table_state = cx.new(|cx| {
            TableState::new(GoTableDelegate::new(panel_entity.downgrade()), window, cx)
                .row_selectable(false)
        });

        Self {
            service,
            tasks,
            installs,
            view_mode: ListViewMode::default(),
            table_state,
            rows_cache: RefCell::new(None),
            releases: Vec::new(),
            catalog_loading: false,
            catalog_error: None,
            catalog_loaded: false,
            pending: None,
            sha_input,
            picked_zip: None,
            goproxy_value,
            goproxy_input,
            status: {
                let mut s = ModuleStatus::idle();
                s.summarize("就绪 · 官方 zip 归档安装无需管理员权限，不写系统级变量", StatusTone::Info);
                s
            },
        }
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
            self.status.busy() || self.pending.is_some() || self.catalog_loading,
        )
    }

    pub(crate) fn goproxy_label(&self) -> String {
        match self.goproxy_value.as_deref() {
            Some(value) if !value.trim().is_empty() => "已设置".to_string(),
            _ => "默认".to_string(),
        }
    }

    /// 合并后的可见行：缓存未就绪时按需计算一次，表格代理按行/列查询不会重复归并。
    pub(super) fn cached_version_rows(&self) -> std::cell::Ref<'_, [GoVersionRow]> {
        if self.rows_cache.borrow().is_none() {
            *self.rows_cache.borrow_mut() = Some(self.build_version_rows());
        }
        std::cell::Ref::map(self.rows_cache.borrow(), |rows| {
            rows.as_deref().unwrap_or(&[])
        })
    }

    /// 按当前视图模式生成合并后的版本行：同一版本的在线条目与本机副本合为一行。
    fn build_version_rows(&self) -> Vec<GoVersionRow> {
        let show_installed = self.view_mode.includes_installed();
        let show_online = self.view_mode.includes_online();
        let mut rows: Vec<GoVersionRow> = Vec::new();

        if show_online {
            for release in &self.releases {
                rows.push(GoVersionRow {
                    release: Some(release.clone()),
                    installs: Vec::new(),
                });
            }
        }

        for install in &self.installs {
            let matched = if show_online {
                rows.iter_mut().find(|row| {
                    row.release
                        .as_ref()
                        .is_some_and(|release| is_same_version(&release.version, &install.version))
                })
            } else {
                None
            };
            if let Some(group) = matched {
                group.installs.push(install.clone());
                continue;
            }
            if show_installed {
                if let Some(group) = rows.iter_mut().find(|row| {
                    row.release.is_none()
                        && row.installs.iter().any(|existing| {
                            is_same_version(&existing.version, &install.version)
                        })
                }) {
                    group.installs.push(install.clone());
                } else {
                    rows.push(GoVersionRow {
                        release: None,
                        installs: vec![install.clone()],
                    });
                }
            }
        }

        rows.sort_by(|a, b| compare_versions(&b.sort_version(), &a.sort_version()));
        rows
    }

    fn refresh_table(&mut self, cx: &mut Context<Self>) {
        self.rows_cache.take();
        let _ = self.table_state.update(cx, |table, cx| table.refresh(cx));
    }

    /// 后台自动对账：仅刷新本地已安装列表，不改写状态栏或重复拉取目录。
    pub(crate) fn refresh_current(&mut self, cx: &mut Context<Self>) {
        if self.view_mode.includes_installed() {
            self.refresh_installs(cx);
        } else {
            cx.notify();
        }
    }

    /// 手动刷新：跳过目录 TTL 直接请求在线源。
    fn refresh_current_force(&mut self, cx: &mut Context<Self>) {
        if self.view_mode.includes_installed() {
            self.refresh_installs(cx);
        }
        if self.view_mode.includes_online() {
            self.load_catalog_inner(true, cx);
        } else {
            self.goproxy_value = user_env::read_go_proxy();
            cx.notify();
        }
    }

    fn set_view_mode(&mut self, mode: ListViewMode, cx: &mut Context<Self>) {
        if self.view_mode == mode {
            return;
        }
        self.view_mode = mode;
        if mode.includes_online()
            && !self.catalog_loaded
            && !self.catalog_loading
            && self.catalog_error.is_none()
        {
            self.load_catalog_inner(false, cx);
        }
        self.refresh_table(cx);
        cx.notify();
    }

    fn refresh_installs(&mut self, cx: &mut Context<Self>) {
        self.installs = self.service.list_installs();
        self.refresh_table(cx);
    }

    fn load_catalog_inner(&mut self, force: bool, cx: &mut Context<Self>) {
        self.catalog_loading = true;
        self.catalog_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if force {
                        feed::fetch_catalog_fresh()
                    } else {
                        feed::fetch_catalog()
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.catalog_loading = false;
                match result {
                    Ok(releases) => {
                        this.catalog_loaded = true;
                        this.set_status(
                            format!("已加载 {} 个在线 Go 稳定版本（官方 zip）", releases.len()),
                            StatusTone::Info,
                        );
                        this.releases = releases;
                    }
                    Err(err) => {
                        this.catalog_loaded = false;
                        this.releases.clear();
                        this.catalog_error = Some(err.clone());
                        this.set_status(format!("获取在线 Go 目录失败：{err}"), StatusTone::Warning);
                    }
                }
                this.refresh_table(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_zip(&mut self, cx: &mut Context<Self>) {
        let picked = rfd::FileDialog::new()
            .set_title("选择 Go zip 归档")
            .add_filter("zip", &["zip"])
            .pick_file();
        if let Some(path) = picked {
            self.picked_zip = Some(path.clone());
            self.set_status(
                format!("已选择 {}，可填 SHA-256 后点「安装」", path.display()),
                StatusTone::Info,
            );
            cx.notify();
        }
    }

    pub(crate) fn install_release(
        &mut self,
        release: GoRelease,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending.is_some() {
            return;
        }
        let key = release.id.clone();
        self.pending = Some(key.clone());
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start(
                "Go",
                format!("安装 {}", release.display_name()),
                format!("go:{key}"),
                cx,
            )
        });
        let is_local = release.url.is_empty();
        let initial = if is_local {
            format!("正在读取本地归档并校验… {}", release.display_name())
        } else {
            format!("正在下载官方归档… {}", release.display_name())
        };
        self.begin_activity(initial);
        cx.notify();

        let tasks = self.tasks.clone();
        let service1 = self.service.clone();
        let service2 = self.service.clone();
        let release2 = release.clone();
        cx.spawn_in(window, async move |this, cx| {
            let prepared = match cx
                .background_executor()
                .spawn(async move { service1.prepare_archive(&release) })
                .await
            {
                Ok(p) => p,
                Err(err) => {
                    crate::core::operation_log::record_failure(
                        "Go", "安装", &release2.display_name(), "安装失败", &err,
                    );
                    finish_task(&tasks, task_id, false, format!("安装失败：{err}"), cx);
                    let _ = this.update(cx, |this, cx| {
                        this.pending = None;
                        this.settle_to(format!("安装失败：{err}"), StatusTone::Error);
                        cx.notify();
                    });
                    return;
                }
            };

            let _ = this.update(cx, |this, cx| {
                this.begin_activity("正在解压并安装 Go…");
                cx.notify();
            });
            let release_label = release2.display_name();
            let result = cx
                .background_executor()
                .spawn(async move { service2.install_from_archive(&release2, prepared) })
                .await;
            let (ok, msg) = match &result {
                Ok(install) => (
                    true,
                    format!("安装完成：{} → {}", install.display_name(), install.goroot),
                ),
                Err(err) => (false, format!("安装失败：{err}")),
            };
            finish_task(&tasks, task_id, ok, msg.clone(), cx);
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                match result {
                    Ok(install) => {
                        crate::core::operation_log::record_success(
                            "Go", "安装", &install.display_name(), &msg,
                        );
                        this.refresh_installs(cx);
                        this.settle();
                    }
                    Err(err) => {
                        crate::core::operation_log::record_failure(
                            "Go", "安装", &release_label, "安装失败", &err,
                        );
                        this.settle_to(format!("安装失败：{err}"), StatusTone::Error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn install_local_zip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let Some(path) = self.picked_zip.clone() else {
            self.set_status("请先选择本地 Go zip 归档", StatusTone::Warning);
            cx.notify();
            return;
        };
        let sha256 = self.sha_input.read(cx).value().trim().to_ascii_lowercase();
        if !sha256.is_empty() && !feed::is_sha256_hex(&sha256) {
            self.set_status(
                "SHA-256 需为 64 位十六进制；留空则跳过校验",
                StatusTone::Warning,
            );
            cx.notify();
            return;
        }
        let archive_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("go.zip")
            .to_string();
        let version = parse_version_from_archive(&archive_name).unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("local-go")
                .to_string()
        });
        let release = GoRelease {
            id: format!("local-{}", crate::plugins::go::models::install_id(&version)),
            version,
            url: String::new(),
            sha256,
            size: 0,
            archive_name,
            local_path: Some(path),
        };
        self.install_release(release, window, cx);
    }

    /// 自动探测本机 Go；探测不到时弹窗让用户手动选择 GOROOT 目录。
    fn import_local(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let service = self.service.clone();
        self.pending = Some("__import__".to_string());
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start("Go", "导入本机 Go", "go:import", cx)
        });
        self.begin_activity("正在探测本机 Go…");
        cx.notify();

        let tasks = self.tasks.clone();
        let service_import = service.clone();
        cx.spawn_in(window, async move |this, cx| {
            let detected = cx
                .background_executor()
                .spawn(async move { service.detect_local_goroot() })
                .await;
            let dir = match detected {
                Some(path) => path,
                None => {
                    // spawn_in 的任务在主线程运行，可直接弹出文件夹选择器。
                    let Some(path) = rfd::FileDialog::new()
                        .set_title("选择本机已安装 Go 的 GOROOT 目录")
                        .pick_folder()
                    else {
                        let _ = this.update(cx, |this, cx| {
                            this.pending = None;
                            this.settle_to("已取消导入，未找到本机 Go", StatusTone::Info);
                            cx.notify();
                        });
                        finish_task(&tasks, task_id, false, "已取消导入", cx);
                        return;
                    };
                    path
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.begin_activity("正在识别本机 Go…");
                cx.notify();
            });
            let dir_text = dir.to_string_lossy().into_owned();
            let dir_for_import = dir.clone();
            let result = cx
                .background_executor()
                .spawn(async move { service_import.import_local(&dir_for_import) })
                .await;
            let (ok, msg) = match &result {
                Ok(install) => (
                    true,
                    format!("已导入 {} → {}", install.display_name(), install.goroot),
                ),
                Err(err) => (false, format!("导入失败：{err}")),
            };
            finish_task(&tasks, task_id, ok, msg.clone(), cx);
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                match result {
                    Ok(_) => {
                        crate::core::operation_log::record_success("Go", "导入", &dir_text, &msg);
                        this.refresh_installs(cx);
                        this.settle();
                    }
                    Err(err) => {
                        crate::core::operation_log::record_failure(
                            "Go", "导入", &dir_text, "导入失败", &err,
                        );
                        this.settle_to(format!("导入失败：{err}"), StatusTone::Error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 「从 zip 安装」弹窗：低频入口，参数（归档、SHA-256）都在弹窗里确认。
    fn open_install_zip_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let weak_content = weak.clone();
            dialog
                .title("从 zip 安装 Go")
                .width(px(520.))
                .content(move |body, _window, cx| {
                    let snapshot = weak_content.upgrade().map(|entity| entity.read(cx));
                    let picked = snapshot.as_ref().and_then(|panel| panel.picked_zip.clone());
                    let busy = snapshot
                        .as_ref()
                        .map(|panel| panel.pending.is_some())
                        .unwrap_or(false);
                    let install_root = snapshot
                        .as_ref()
                        .map(|panel| panel.service.install_root().to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let muted_fg = cx.theme().muted_foreground;
                    let picked_name = picked
                        .as_ref()
                        .and_then(|path| path.file_name())
                        .and_then(|name| name.to_str())
                        .map(str::to_string);

                    let weak_pick = weak_content.clone();
                    let weak_install = weak_content.clone();

                    let mut content = body.gap(px(SPACE_3)).child(
                        h_flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .child(
                                v_flex()
                                    .gap(px(2.))
                                    .child(caption("安装目录").color(muted_fg))
                                    .child(caption(install_root).truncate()),
                            )
                            .child(
                                Button::new("go-dialog-pick")
                                    .outline()
                                    .small()
                                    .icon(icons::icon_archive())
                                    .label("选择 zip")
                                    .disabled(busy)
                                    .on_click(move |_event, _window, cx| {
                                        if let Some(panel) = weak_pick.upgrade() {
                                            panel.update(cx, |panel, cx| panel.pick_zip(cx));
                                        }
                                    }),
                            )
                            .child(match picked_name {
                                Some(name) => caption(name)
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .into_any_element(),
                                None => caption("go1.xx.x.windows-amd64.zip 或任意 Go 官方 zip")
                                    .color(muted_fg)
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .into_any_element(),
                            }),
                    );

                    if let Some(panel) = snapshot.as_ref() {
                        content = content.child(Input::new(&panel.sha_input).small());
                    }
                    content = content
                        .child(caption("SHA-256 可选：留空跳过校验，填写则必须是 64 位十六进制。").color(muted_fg))
                        .child(
                            h_flex()
                                .justify_end()
                                .gap(px(SPACE_2))
                                .child(
                                    Button::new("go-dialog-cancel")
                                        .outline()
                                        .small()
                                        .label("取消")
                                        .on_click(|_event, window, cx| window.close_dialog(cx)),
                                )
                                .child(
                                    Button::new("go-dialog-install")
                                        .primary()
                                        .small()
                                        .label("安装")
                                        .disabled(busy || picked.is_none())
                                        .on_click(move |_event, window, cx| {
                                            if let Some(panel) = weak_install.upgrade() {
                                                panel.update(cx, |panel, cx| {
                                                    panel.install_local_zip(window, cx)
                                                });
                                            }
                                            window.close_dialog(cx);
                                        }),
                                ),
                        );
                    content
                })
        });
    }

    /// 切换默认 Go，并把结果同步到用户级 `GOROOT` / PATH。
    /// 把当前默认 GOROOT 写进用户级 `GOROOT` / PATH，返回给状态栏的补充提示。
    /// 只改当前用户，无需管理员权限；首次安装成为默认时也会调用，避免单例没有「设为默认」按钮可点。
    fn apply_default_env_note(&self) -> String {
        match self.service.apply_default_to_user_env() {
            Ok(outcome) => {
                let path_note = if outcome.path_added {
                    "已追加 %GOROOT%\\bin 到用户级 PATH"
                } else {
                    "用户级 PATH 已含 %GOROOT%\\bin，未重复追加"
                };
                format!("用户级 GOROOT={}；{path_note}（新开的终端生效）", outcome.value)
            }
            Err(err) => format!("写入用户级 GOROOT / PATH 失败：{err}"),
        }
    }

    pub(crate) fn set_default(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.service.set_default(id) {
            Ok(()) => {
                self.refresh_installs(cx);
                let note = self.apply_default_env_note();
                if note.starts_with("写入用户级") {
                    self.set_status(format!("默认已切换，但{note}"), StatusTone::Warning);
                } else {
                    self.set_status(format!("已设为默认：{note}"), StatusTone::Success);
                }
            }
            Err(err) => self.set_status(format!("切换失败：{err}"), StatusTone::Error),
        }
        cx.notify();
    }

    pub(crate) fn uninstall(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.pending = Some(id.to_string());
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start("Go", format!("卸载 {id}"), format!("go:{id}"), cx)
        });
        self.begin_activity("正在卸载 Go…");
        cx.notify();
        let tasks = self.tasks.clone();
        let service = self.service.clone();
        let previous_default = service.default_goroot();
        let id = id.to_string();
        let id_label = id.clone();
        let service_for_uninstall = service.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service_for_uninstall.uninstall(&id) })
                .await;
            let (ok, msg) = match &result {
                Ok(()) => (true, "Go 已卸载".to_string()),
                Err(err) => (false, format!("卸载失败：{err}")),
            };
            finish_task(&tasks, task_id, ok, msg.clone(), cx);
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                match result {
                    Ok(()) => {
                        crate::core::operation_log::record_success(
                            "Go", "卸载", &id_label, "Go 已卸载",
                        );
                        this.refresh_installs(cx);
                        // 若默认版本被卸载，同步把用户级 GOROOT 指向新的默认版本；
                        // 没有剩余版本且当前用户级 GOROOT 正是被卸载的目录时清除它，避免指向已删除路径。
                        let env_note = match service.apply_default_to_user_env() {
                            Ok(outcome) => format!("；用户级 GOROOT 已更新为 {}", outcome.value),
                            Err(_) => {
                                let same_as_removed = previous_default
                                    .as_deref()
                                    .zip(user_env::read_goroot().as_deref())
                                    .is_some_and(|(a, b)| {
                                        a.trim_end_matches(['\\', '/'])
                                            .eq_ignore_ascii_case(b.trim_end_matches(['\\', '/']))
                                    });
                                if same_as_removed && user_env::clear_goroot().is_ok() {
                                    "；已清除用户级 GOROOT（已无默认 Go）".to_string()
                                } else {
                                    String::new()
                                }
                            }
                        };
                        this.settle_to(format!("Go 已卸载{env_note}"), StatusTone::Success);
                    }
                    Err(err) => {
                        crate::core::operation_log::record_failure(
                            "Go", "卸载", &id_label, "卸载失败", &err,
                        );
                        this.settle_to(format!("卸载失败：{err}"), StatusTone::Error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

mod detail;
mod goproxy_dialog;
mod render;
