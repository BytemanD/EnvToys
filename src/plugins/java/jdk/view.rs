//! JDK 多版本模块界面层：在线目录（Temurin zip）、本地 zip / 本机导入、默认 JAVA_HOME 与卸载。
//!
//! 所有下载、解压、子进程与数据库操作都在后台执行器里跑，UI 线程不阻塞。
//! 安装机制与 JetBrains 一致：下载 zip → SHA-256 校验 → 解压到指定目录，不运行 exe 安装器。

use std::cell::RefCell;
use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    table::TableState,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, Window, div, px};

use crate::components::design::{SPACE_2, SPACE_3, StatusTone};
use crate::components::ModuleStatus;
use crate::components::typography::{caption, muted};
use crate::components::view_switch::ListViewMode;
use crate::components::icons;
use crate::core::task_center::{TaskCenter, finish_task};
use crate::core::user_env;
use crate::plugins::java::jdk::feed;
use crate::plugins::java::jdk::models::{
    JdkInstall, JdkRelease, compare_versions, is_same_version, parse_major,
};
use crate::plugins::java::jdk::service::JdkService;
use crate::plugins::java::jdk::table::{JdkTableDelegate, JdkVersionRow};

/// JDK 操作台视图。
pub struct JdkPanel {
    service: JdkService,
    tasks: Entity<TaskCenter>,
    installs: Vec<JdkInstall>,
    /// 三态列表视图：默认仅显示已安装，在线目录按需懒加载。
    view_mode: ListViewMode,
    table_state: Entity<TableState<JdkTableDelegate>>,
    /// 合并后的可见行缓存：由 `refresh_table` 失效，按行/列渲染时只读缓存。
    rows_cache: RefCell<Option<Vec<JdkVersionRow>>>,
    releases: Vec<JdkRelease>,
    catalog_loading: bool,
    catalog_error: Option<String>,
    /// 在线目录是否成功加载过（用于开关数量与懒加载判定）。
    catalog_loaded: bool,
    /// 正在安装的发行 id 或 `__local__` / `__import__`。
    /// 当前后台任务对应的行/操作 key；供表格代理判断按钮忙碌态。
    pub(crate) pending: Option<String>,
    /// 本地 zip 的可选 SHA-256 输入框。
    sha_input: Entity<InputState>,
    picked_zip: Option<PathBuf>,
    status: ModuleStatus,
}

impl JdkPanel {
    pub fn new(
        tasks: Entity<TaskCenter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let service = JdkService::default();
        let installs = service.list_installs();
        let sha_input = cx
            .new(|cx| InputState::new(window, cx).placeholder("可选：本地 zip 的 SHA-256 校验值"));
        let panel_entity = cx.entity();
        let table_state = cx.new(|cx| {
            TableState::new(JdkTableDelegate::new(panel_entity.downgrade()), window, cx)
                .row_selectable(false)
        });

        let this = Self {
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
            status: {
                let mut s = ModuleStatus::idle();
                s.summarize("就绪 · 归档安装无需管理员权限，不写注册表", StatusTone::Info);
                s
            },
        };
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
            self.status.busy() || self.pending.is_some() || self.catalog_loading,
        )
    }

    /// 合并后的可见行：缓存未就绪时按需计算一次，表格代理按行/列查询不会重复归并。
    pub(super) fn cached_version_rows(&self) -> std::cell::Ref<'_, [JdkVersionRow]> {
        if self.rows_cache.borrow().is_none() {
            *self.rows_cache.borrow_mut() = Some(self.build_version_rows());
        }
        std::cell::Ref::map(self.rows_cache.borrow(), |rows| {
            rows.as_deref().unwrap_or(&[])
        })
    }

    /// 按当前视图模式生成合并后的版本行：同一版本的在线条目与本机副本合为一行，
    /// 不再区分「在线组 / 已安装组」。历史遗留的同版本多副本挂在同一行。
    fn build_version_rows(&self) -> Vec<JdkVersionRow> {
        let show_installed = self.view_mode.includes_installed();
        let show_online = self.view_mode.includes_online();

        // 每条安装记录最多匹配一个最接近的在线版本，避免前缀匹配同时挂到相邻点版本。
        let mut release_index_of_install: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        if show_online {
            for install in &self.installs {
                let best = self
                    .releases
                    .iter()
                    .enumerate()
                    .filter_map(|(ix, release)| {
                        crate::plugins::java::jdk::models::version_match_score(
                            install.major,
                            &install.version,
                            release.major,
                            &release.version,
                        )
                        .map(|score| {
                            // 前缀长度相同时，段数差更小（通常是探测版本省略了构建号）的优先。
                            let len_gap = install
                                .version
                                .split(|c: char| !c.is_ascii_digit())
                                .filter(|s| !s.is_empty())
                                .count()
                                .abs_diff(
                                    release
                                        .version
                                        .split(|c: char| !c.is_ascii_digit())
                                        .filter(|s| !s.is_empty())
                                        .count(),
                                );
                            (score, usize::MAX - len_gap, ix)
                        })
                    })
                    .max();
                if let Some((_, _, ix)) = best {
                    release_index_of_install.insert(install.id.clone(), ix);
                }
            }
        }

        let mut rows: Vec<JdkVersionRow> = Vec::new();

        // 在线行先建好；安装副本无论当前模式都挂到对应在线行，
        // 这样「在线」视图也能显示已安装状态并阻止重复安装。
        if show_online {
            for release in &self.releases {
                rows.push(JdkVersionRow {
                    release: Some(release.clone()),
                    installs: Vec::new(),
                });
            }
        }

        for install in &self.installs {
            let release_ix = if show_online {
                release_index_of_install.get(&install.id).copied()
            } else {
                None
            };
            if let Some(ix) = release_ix {
                if let Some(group) = rows.get_mut(ix) {
                    group.installs.push(install.clone());
                    continue;
                }
            }
            // 未匹配到在线条目（或当前只看已安装）时，按版本归并成本地组。
            if show_installed {
                if let Some(group) = rows.iter_mut().find(|row| {
                    row.release.is_none()
                        && row.installs.iter().any(|existing| {
                            is_same_version(
                                existing.major,
                                &existing.version,
                                install.major,
                                &install.version,
                            )
                        })
                }) {
                    group.installs.push(install.clone());
                } else {
                    rows.push(JdkVersionRow {
                        release: None,
                        installs: vec![install.clone()],
                    });
                }
            }
        }

        // 统一按展示版本降序，本地导入与在线条目混排。
        rows.sort_by(|a, b| {
            compare_versions(&b.sort_version(), &a.sort_version())
        });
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
            cx.notify();
        }
    }

    fn set_view_mode(&mut self, mode: ListViewMode, cx: &mut Context<Self>) {
        if self.view_mode == mode {
            return;
        }
        self.view_mode = mode;
        // 首次切到含在线的视图时才拉取目录，结果缓存到面板中，来回切换不重复请求。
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
                            format!("已加载 {} 个在线 JDK 版本（Temurin zip）", releases.len()),
                            StatusTone::Info,
                        );
                        this.releases = releases;
                    }
                    Err(err) => {
                        this.catalog_loaded = false;
                        this.releases.clear();
                        this.catalog_error = Some(err.clone());
                        this.set_status(format!("获取在线 JDK 目录失败：{err}"), StatusTone::Warning);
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
            .set_title("选择 JDK zip 归档")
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
        release: JdkRelease,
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
                "JDK",
                format!("安装 {}", release.display_name()),
                format!("jdk:{key}"),
                cx,
            )
        });
        let is_local = release.url.is_empty();
        let initial = if is_local {
            format!("正在读取本地归档并校验… {}", release.display_name())
        } else {
            format!("正在下载归档（镜像加速）… {}", release.display_name())
        };
        self.begin_activity(initial);
        cx.notify();

        let tasks = self.tasks.clone();
        let service1 = self.service.clone();
        let service2 = self.service.clone();
        let release2 = release.clone();
        cx.spawn_in(window, async move |this, cx| {
            // 第一阶段：下载 / 读取并校验归档。
            let prepared = match cx
                .background_executor()
                .spawn(async move { service1.prepare_archive(&release) })
                .await
            {
                Ok(p) => p,
                Err(err) => {
                    crate::core::operation_log::record_failure(
                        "JDK", "安装", &release2.display_name(), "安装失败", &err,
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

            // 第二阶段：校验通过后解压、探测版本并落盘。
            let _ = this.update(cx, |this, cx| {
                this.begin_activity("正在解压并安装 JDK…");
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
                    format!(
                        "安装完成：{} → {}",
                        install.display_name(),
                        install.java_home
                    ),
                ),
                Err(err) => (false, format!("安装失败：{err}")),
            };
            finish_task(&tasks, task_id, ok, msg.clone(), cx);
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                match result {
                    Ok(install) => {
                        crate::core::operation_log::record_success(
                            "JDK", "安装", &install.display_name(), &msg,
                        );
                        this.refresh_installs(cx);
                        this.settle();
                    }
                    Err(err) => {
                        crate::core::operation_log::record_failure(
                            "JDK", "安装", &release_label, "安装失败", &err,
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
            self.set_status("请先选择本地 JDK zip 归档", StatusTone::Warning);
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
        let version = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("local-jdk")
            .to_string();
        let major = parse_major(&version).unwrap_or(0);
        let archive_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("jdk.zip")
            .to_string();
        let release = JdkRelease {
            id: format!("local-{version}"),
            vendor: "本地归档".to_string(),
            version,
            major,
            url: String::new(),
            sha256,
            size: 0,
            archive_name,
            local_path: Some(path),
        };
        self.install_release(release, window, cx);
    }

    fn import_local(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let Some(dir) = rfd::FileDialog::new()
            .set_title("选择本机已安装 JDK 的 JAVA_HOME 目录")
            .pick_folder()
        else {
            return;
        };
        self.pending = Some("__import__".to_string());
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start("JDK", "导入本机 JDK", "jdk:import", cx)
        });
        self.begin_activity("正在识别本机 JDK…");
        cx.notify();

        let tasks = self.tasks.clone();
        let service = self.service.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.import_local(&dir) })
                .await;
            let (ok, msg) = match &result {
                Ok(install) => (
                    true,
                    format!("已导入 {} → {}", install.display_name(), install.java_home),
                ),
                Err(err) => (false, format!("导入失败：{err}")),
            };
            finish_task(&tasks, task_id, ok, msg.clone(), cx);
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                match result {
                    Ok(_) => {
                        this.refresh_installs(cx);
                        this.settle();
                    }
                    Err(err) => this.settle_to(format!("导入失败：{err}"), StatusTone::Error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 「导入 zip」弹窗：低频入口，参数（归档、SHA-256、目标目录）都在弹窗里确认。
    fn open_install_zip_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let weak_content = weak.clone();
            dialog
                .title("从 zip 安装 JDK")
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
                                Button::new("jdk-dialog-pick")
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
                                Some(name) => muted(name)
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .into_any_element(),
                                None => caption("任意厂商 JDK zip（Temurin / Corretto / Oracle）")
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
                                    Button::new("jdk-dialog-cancel")
                                        .outline()
                                        .small()
                                        .label("取消")
                                        .on_click(|_event, window, cx| window.close_dialog(cx)),
                                )
                                .child(
                                    Button::new("jdk-dialog-install")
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

    /// 切换默认 JDK，并把结果同步到用户级 `JAVA_HOME` / PATH。
    pub(crate) fn set_default(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.service.set_default(id) {
            Ok(()) => {
                self.refresh_installs(cx);
                match self.service.apply_default_to_user_env() {
                    Ok(outcome) => {
                        let path_note = if outcome.path_added {
                            "已追加 %JAVA_HOME%\\bin 到用户级 PATH"
                        } else {
                            "用户级 PATH 已含 %JAVA_HOME%\\bin，未重复追加"
                        };
                        self.set_status(
                            format!(
                                "已设为默认：JAVA_HOME={}；{path_note}（新开的终端生效）",
                                outcome.java_home
                            ),
                            StatusTone::Success,
                        );
                    }
                    Err(err) => self.set_status(
                        format!("默认已切换，但写入用户环境变量失败：{err}"),
                        StatusTone::Warning,
                    ),
                }
            }
            Err(err) => self.set_status(format!("切换失败：{err}"), StatusTone::Error),
        }
        cx.notify();
    }

    fn apply_to_nacos(&mut self, cx: &mut Context<Self>) {
        match self.service.apply_default_to_service_config() {
            Ok(home) => self.set_status(
                format!("已将默认 JAVA_HOME 应用到 Nacos：{home}"),
                StatusTone::Success,
            ),
            Err(err) => self.set_status(format!("应用失败：{err}"), StatusTone::Warning),
        }
        cx.notify();
    }

    pub(crate) fn uninstall(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.pending = Some(id.to_string());
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start("JDK", format!("卸载 {id}"), format!("jdk:{id}"), cx)
        });
        self.begin_activity("正在卸载 JDK…");
        cx.notify();
        let tasks = self.tasks.clone();
        let service = self.service.clone();
        let previous_default = service.default_java_home();
        let id = id.to_string();
        let id_label = id.clone();
        let service_for_uninstall = service.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service_for_uninstall.uninstall(&id) })
                .await;
            let (ok, msg) = match &result {
                Ok(()) => (true, "JDK 已卸载".to_string()),
                Err(err) => (false, format!("卸载失败：{err}")),
            };
            finish_task(&tasks, task_id, ok, msg.clone(), cx);
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                match result {
                    Ok(()) => {
                        crate::core::operation_log::record_success(
                            "JDK", "卸载", &id_label, "JDK 已卸载",
                        );
                        this.refresh_installs(cx);
                        // 默认项被卸载后同步用户级 JAVA_HOME，避免继续指向已删除目录。
                        let env_note = match service.apply_default_to_user_env() {
                            Ok(outcome) => {
                                format!("；用户级 JAVA_HOME 已更新为 {}", outcome.java_home)
                            }
                            Err(_) => {
                                let same_as_removed = previous_default
                                    .as_deref()
                                    .zip(user_env::read_java_home().as_deref())
                                    .is_some_and(|(a, b)| {
                                        a.trim_end_matches(['\\', '/'])
                                            .eq_ignore_ascii_case(b.trim_end_matches(['\\', '/']))
                                    });
                                if same_as_removed && user_env::clear_java_home().is_ok() {
                                    "；已清除用户级 JAVA_HOME（已无默认 JDK）".to_string()
                                } else {
                                    String::new()
                                }
                            }
                        };
                        this.settle_to(format!("JDK 已卸载{env_note}"), StatusTone::Success);
                    }
                    Err(err) => {
                        crate::core::operation_log::record_failure(
                            "JDK", "卸载", &id_label, "卸载失败", &err,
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
mod render;
