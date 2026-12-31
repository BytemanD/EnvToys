//! Maven 模块界面层：在线归档目录、本地 zip / 本机导入、默认 MAVEN_HOME 切换、
//! 卸载与基础 `settings.xml` 管理。
//!
//! 下载、解压、子进程与数据库操作都在后台执行器里跑，UI 线程不阻塞。

use std::cell::RefCell;
use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    table::TableState,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, Window, div, px};

use crate::components::design::{SPACE_2, SPACE_3, StatusTone};
use crate::components::ModuleStatus;
use crate::components::typography::{caption, label, muted};
use crate::components::view_switch::ListViewMode;
use crate::components::icons;
use crate::core::task_center::{TaskCenter, finish_task};
use crate::plugins::java::maven::feed;
use crate::plugins::java::maven::models::{
    MavenInstall, MavenRelease, MirrorPreset, compare_versions, is_same_version, is_sha512_hex,
    parse_local_repository, version_family,
};
use crate::plugins::java::maven::service::MavenService;
use crate::plugins::java::maven::table::{MavenTableDelegate, MavenVersionRow};

/// Maven 操作台视图。
pub struct MavenPanel {
    service: MavenService,
    tasks: Entity<TaskCenter>,
    pub(super) installs: Vec<MavenInstall>,
    pub(super) releases: Vec<MavenRelease>,
    /// 系列筛选：`None` = 全部 3.x / 4.x。
    selected_family: Option<u32>,
    catalog_loading: bool,
    catalog_error: Option<String>,
    /// 在线目录是否成功加载过（用于开关上的数量展示与懒加载判定）。
    catalog_loaded: bool,
    /// 三态列表视图：默认仅显示已安装，在线目录按需懒加载。
    view_mode: ListViewMode,
    table_state: Entity<TableState<MavenTableDelegate>>,
    /// 合并后的可见行缓存：由 `refresh_table` 失效，按行/列渲染时只读缓存。
    rows_cache: RefCell<Option<Vec<MavenVersionRow>>>,
    /// 正在安装的发行 id 或 `__import__`。
    pub(super) pending: Option<String>,
    /// 本地 zip 的可选 SHA-512 输入框。
    sha_input: Entity<InputState>,
    picked_zip: Option<PathBuf>,
    status: ModuleStatus,
    /// `settings.xml` 编辑弹窗状态。
    settings_text: Entity<TextareaState>,
    settings_repo: Entity<InputState>,
    settings_mirror: MirrorPreset,
    settings_error: Option<String>,
}

impl MavenPanel {
    pub fn new(
        tasks: Entity<TaskCenter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let service = MavenService::default();
        let installs = service.list_installs();
        let sha_input = cx
            .new(|cx| InputState::new(window, cx).placeholder("可选：本地 zip 的 SHA-512 校验值"));
        let settings_text = cx.new(|cx| TextareaState::new(window, cx));
        let settings_repo = cx
            .new(|cx| InputState::new(window, cx).placeholder("可选：如 D:\\m2\\repository"));

        let panel_entity = cx.entity();
        let table_state = cx.new(|cx| {
            TableState::new(
                MavenTableDelegate::new(panel_entity.downgrade()),
                window,
                cx,
            )
            .row_selectable(false)
        });

        Self {
            service,
            tasks,
            installs,
            releases: Vec::new(),
            selected_family: None,
            catalog_loading: false,
            catalog_error: None,
            catalog_loaded: false,
            view_mode: ListViewMode::default(),
            table_state,
            rows_cache: RefCell::new(None),
            pending: None,
            sha_input,
            picked_zip: None,
            status: {
                let mut s = ModuleStatus::idle();
                s.summarize(
                    "就绪 · 国内镜像优先下载，官方 .sha512 校验，归档安装无需管理员权限",
                    StatusTone::Info,
                );
                s
            },
            settings_text,
            settings_repo,
            settings_mirror: MirrorPreset::default(),
            settings_error: None,
        }
    }

    /// 按当前系列筛选后的在线发行列表。
    pub(super) fn visible_releases(&self) -> Vec<MavenRelease> {
        self.releases
            .iter()
            .filter(|r| self.selected_family.is_none_or(|family| r.family == family))
            .cloned()
            .collect()
    }

    /// 合并后的可见行：缓存未就绪时按需计算一次，表格代理按行/列查询不会重复归并。
    pub(super) fn cached_version_rows(&self) -> std::cell::Ref<'_, [MavenVersionRow]> {
        if self.rows_cache.borrow().is_none() {
            *self.rows_cache.borrow_mut() = Some(self.build_version_rows());
        }
        std::cell::Ref::map(self.rows_cache.borrow(), |rows| {
            rows.as_deref().unwrap_or(&[])
        })
    }

    /// 按当前视图模式生成合并后的版本行：同一版本的在线条目与本机副本合为一行。
    ///
    /// 与 JDK 一致，不再区分「在线组 / 已安装组」；安装副本无论当前模式都挂到
    /// 对应在线行，这样「在线」视图也能显示已安装状态并阻止重复安装。
    fn build_version_rows(&self) -> Vec<MavenVersionRow> {
        let show_installed = self.view_mode.includes_installed();
        let show_online = self.view_mode.includes_online();
        let releases = self.visible_releases();

        let mut release_index_of_install: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        if show_online {
            for install in &self.installs {
                let best = releases
                    .iter()
                    .enumerate()
                    .filter_map(|(ix, release)| {
                        crate::plugins::java::maven::models::version_match_score(
                            install.family,
                            &install.version,
                            release.family,
                            &release.version,
                        )
                        .map(|score| {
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

        let mut rows: Vec<MavenVersionRow> = Vec::new();
        if show_online {
            for release in &releases {
                rows.push(MavenVersionRow {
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
            if show_installed {
                if let Some(group) = rows.iter_mut().find(|row| {
                    row.release.is_none()
                        && row.installs.iter().any(|existing| {
                            is_same_version(
                                existing.family,
                                &existing.version,
                                install.family,
                                &install.version,
                            )
                        })
                }) {
                    group.installs.push(install.clone());
                } else {
                    rows.push(MavenVersionRow {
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
            cx.notify();
        }
    }

    fn set_view_mode(&mut self, mode: ListViewMode, cx: &mut Context<Self>) {
        if self.view_mode == mode {
            return;
        }
        self.view_mode = mode;
        // 首次切到含在线的视图时才拉取目录，结果缓存，来回切换不重复请求。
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

    fn select_family(&mut self, family: Option<u32>, cx: &mut Context<Self>) {
        self.selected_family = family;
        self.refresh_table(cx);
        cx.notify();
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
                        this.releases = releases;
                        this.set_status(
                            format!("已加载 Maven 在线归档（3.x / 4.x，共 {} 个稳定版）", this.releases.len()),
                            StatusTone::Info,
                        );
                    }
                    Err(err) => {
                        this.catalog_loaded = false;
                        this.releases.clear();
                        this.catalog_error = Some(err.clone());
                        this.set_status(format!("获取 Maven 目录失败：{err}"), StatusTone::Warning);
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
            .set_title("选择 Maven zip 归档")
            .add_filter("zip", &["zip"])
            .pick_file();
        if let Some(path) = picked {
            self.picked_zip = Some(path.clone());
            self.set_status(
                format!("已选择 {}，可填 SHA-512 后点「安装」", path.display()),
                StatusTone::Info,
            );
            cx.notify();
        }
    }

    pub(super) fn install_release(
        &mut self,
        release: MavenRelease,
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
                "Maven",
                format!("安装 {}", release.display_name()),
                format!("maven:{key}"),
                cx,
            )
        });
        let initial = if release.url.is_empty() {
            format!("正在读取本地归档并校验… {}", release.display_name())
        } else {
            format!("正在下载归档（国内镜像优先）… {}", release.display_name())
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
                        "Maven", "安装", &release2.display_name(), "安装失败", &err,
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
                let source = if prepared.source_url().is_empty() {
                    "本地 zip".to_string()
                } else {
                    feed::source_label(prepared.source_url())
                };
                this.begin_activity(format!("已从 {source} 下载，正在校验并解压安装 Maven…"));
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
                        "安装完成：{}（来源 {}）→ {}",
                        install.display_name(),
                        install.source_label(),
                        install.maven_home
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
                            "Maven", "安装", &install.display_name(), &msg,
                        );
                        this.refresh_installs(cx);
                        this.settle();
                    }
                    Err(err) => {
                        crate::core::operation_log::record_failure(
                            "Maven", "安装", &release_label, "安装失败", &err,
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
            self.set_status("请先选择本地 Maven zip 归档", StatusTone::Warning);
            cx.notify();
            return;
        };
        let sha512 = self.sha_input.read(cx).value().trim().to_ascii_lowercase();
        if !sha512.is_empty() && !is_sha512_hex(&sha512) {
            self.set_status("SHA-512 需为 128 位十六进制；留空则跳过校验", StatusTone::Warning);
            cx.notify();
            return;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("apache-maven-local");
        let version = stem
            .strip_prefix("apache-maven-")
            .unwrap_or(stem)
            .trim_end_matches("-bin")
            .to_string();
        if version.is_empty() {
            self.set_status("无法从文件名识别 Maven 版本，请重命名归档后重试", StatusTone::Warning);
            cx.notify();
            return;
        }
        let family = version_family(&version).unwrap_or(3);
        let archive_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("apache-maven-bin.zip")
            .to_string();
        let release = MavenRelease {
            id: format!("local-{version}"),
            version,
            family,
            sha512,
            size: 0,
            archive_name,
            url: String::new(),
            local_path: Some(path),
        };
        self.install_release(release, window, cx);
    }

    fn import_local(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let Some(dir) = rfd::FileDialog::new()
            .set_title("选择本机已安装 Maven 的 MAVEN_HOME 目录")
            .pick_folder()
        else {
            return;
        };
        self.pending = Some("__import__".to_string());
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start("Maven", "导入本机 Maven", "maven:import", cx)
        });
        self.begin_activity("正在识别本机 Maven…");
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
                    format!("已导入 {} → {}", install.display_name(), install.maven_home),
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

    pub(super) fn set_default(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.service.set_default(id) {
            Ok(()) => {
                self.refresh_installs(cx);
                match self.service.apply_default_to_user_env() {
                    Ok(outcome) => {
                        let path_note = if outcome.path_added {
                            "已追加 %MAVEN_HOME%\\bin 到用户级 PATH"
                        } else {
                            "用户级 PATH 已含 %MAVEN_HOME%\\bin，未重复追加"
                        };
                        self.set_status(
                            format!("已设为默认：MAVEN_HOME={}；{path_note}（新开的终端生效）", outcome.value),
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

    pub(super) fn uninstall(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.pending = Some(id.to_string());
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start("Maven", format!("卸载 {id}"), format!("maven:{id}"), cx)
        });
        self.begin_activity("正在卸载 Maven…");
        cx.notify();
        let tasks = self.tasks.clone();
        let service = self.service.clone();
        let id = id.to_string();
        let id_label = id.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.uninstall(&id) })
                .await;
            let (ok, msg) = match &result {
                Ok(()) => (true, "Maven 已卸载".to_string()),
                Err(err) => (false, format!("卸载失败：{err}")),
            };
            finish_task(&tasks, task_id, ok, msg.clone(), cx);
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                match result {
                    Ok(()) => {
                        crate::core::operation_log::record_success(
                            "Maven", "卸载", &id_label, "Maven 已卸载",
                        );
                        this.refresh_installs(cx);
                        this.settle();
                    }
                    Err(err) => {
                        crate::core::operation_log::record_failure(
                            "Maven", "卸载", &id_label, "卸载失败", &err,
                        );
                        this.settle_to(format!("卸载失败：{err}"), StatusTone::Error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 「从 zip 安装 Maven」弹窗：低频入口，归档与可选 SHA-512 在弹窗里确认。
    fn open_install_zip_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let weak_content = weak.clone();
            dialog
                .title("从 zip 安装 Maven")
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
                                Button::new("maven-dialog-pick")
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
                                None => caption("apache-maven-*-bin.zip")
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
                        .child(caption("SHA-512 可选：留空跳过校验，填写则必须是 128 位十六进制。").color(muted_fg))
                        .child(
                            h_flex()
                                .justify_end()
                                .gap(px(SPACE_2))
                                .child(
                                    Button::new("maven-dialog-cancel")
                                        .outline()
                                        .small()
                                        .label("取消")
                                        .on_click(|_event, window, cx| window.close_dialog(cx)),
                                )
                                .child(
                                    Button::new("maven-dialog-install")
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

    /// 读取 `~/.m2/settings.xml` 到编辑弹窗（不存在时生成默认模板）。
    fn load_settings_into_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let xml = match self.service.read_settings() {
            Ok(text) if !text.trim().is_empty() => text,
            Ok(_) => crate::plugins::java::maven::models::render_settings_xml(MirrorPreset::default(), None),
            Err(err) => {
                self.settings_error = Some(err);
                String::new()
            }
        };
        self.settings_mirror = MirrorPreset::detect(&xml);
        self.settings_repo = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(parse_local_repository(&xml).unwrap_or_default())
                .placeholder("可选：如 D:\\m2\\repository")
        });
        self.settings_text.update(cx, |state, cx| state.set_value(xml, window, cx));
    }

    /// 「settings.xml 管理」弹窗：镜像预设 + 本地仓库 + 文本编辑，保存前自动 `.bak` 备份。
    fn open_settings_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load_settings_into_editor(window, cx);
        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let weak_content = weak.clone();
            dialog
                .title("Maven settings.xml 管理")
                .width(px(640.))
                .content(move |body, _window, cx| {
                    let snapshot = weak_content.upgrade().map(|entity| entity.read(cx));
                    let Some(panel) = snapshot.as_ref() else {
                        return body.child("面板已关闭");
                    };
                    let path = panel.service.settings_file().to_string_lossy().into_owned();
                    let backup_exists = panel.service.settings_backup_file().is_file();
                    let muted_fg = cx.theme().muted_foreground;
                    let weak_reload = weak_content.clone();
                    let weak_save = weak_content.clone();
                    let weak_backup = weak_content.clone();
                    let weak_preset = weak_content.clone();

                    let mut presets = h_flex().gap(px(SPACE_2));
                    for (idx, (preset, label)) in [
                        (MirrorPreset::Aliyun, "阿里云"),
                        (MirrorPreset::Huawei, "华为云"),
                        (MirrorPreset::Tencent, "腾讯云"),
                        (MirrorPreset::Central, "中央仓库"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let weak_preset = weak_preset.clone();
                        presets = presets.child(
                            Button::new(("maven-mirror", idx))
                                .outline()
                                .xsmall()
                                .label(label)
                                .when(panel.settings_mirror == preset, |b| b.primary())
                                .on_click(move |_event, window, cx| {
                                    if let Some(panel) = weak_preset.upgrade() {
                                        panel.update(cx, |panel, cx| {
                                            panel.apply_settings_preset(preset, window, cx)
                                        });
                                    }
                                }),
                        );
                    }

                    body.gap(px(SPACE_3))
                        .child(
                            v_flex()
                                .gap(px(2.))
                                .child(caption("用户级配置文件（保存前自动备份为 .xml.bak）").color(muted_fg))
                                .child(caption(path).truncate()),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .gap(px(SPACE_2))
                                .child(label("镜像预设"))
                                .child(presets),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(SPACE_2))
                                .child(label("本地仓库").w(px(84.)))
                                .child(Input::new(&panel.settings_repo).small().flex_1())
                                .child(
                                    Button::new("maven-settings-generate")
                                        .outline()
                                        .xsmall()
                                        .label("生成模板")
                                        .on_click(move |_event, window, cx| {
                                            if let Some(panel) = weak_preset.upgrade() {
                                                panel.update(cx, |panel, cx| {
                                                    panel.apply_settings_preset(
                                                        panel.settings_mirror,
                                                        window,
                                                        cx,
                                                    )
                                                });
                                            }
                                        }),
                                ),
                        )
                        .child(Textarea::new(&panel.settings_text).h(px(260.)).bordered(true))
                        .when_some(panel.settings_error.clone(), |this, err| {
                            this.child(caption(err).color(cx.theme().danger))
                        })
                        .child(
                            h_flex()
                                .justify_end()
                                .gap(px(SPACE_2))
                                .child(
                                    Button::new("maven-settings-reload")
                                        .outline()
                                        .small()
                                        .label("重新读取")
                                        .on_click(move |_event, window, cx| {
                                            if let Some(panel) = weak_reload.upgrade() {
                                                panel.update(cx, |panel, cx| {
                                                    panel.load_settings_into_editor(window, cx);
                                                });
                                            }
                                        }),
                                )
                                .when(backup_exists, |this| {
                                    this.child(
                                        Button::new("maven-settings-restore")
                                            .outline()
                                            .small()
                                            .label("恢复备份")
                                            .on_click(move |_event, _window, cx| {
                                                if let Some(panel) = weak_backup.upgrade() {
                                                    panel.update(cx, |panel, _cx| {
                                                        panel.restore_settings_backup()
                                                    });
                                                }
                                            }),
                                    )
                                })
                                .child(
                                    Button::new("maven-settings-cancel")
                                        .outline()
                                        .small()
                                        .label("取消")
                                        .on_click(|_event, window, cx| window.close_dialog(cx)),
                                )
                                .child(
                                    Button::new("maven-settings-save")
                                        .primary()
                                        .small()
                                        .label("保存")
                                        .on_click(move |_event, window, cx| {
                                            if let Some(panel) = weak_save.upgrade() {
                                                panel.update(cx, |panel, cx| {
                                                    panel.save_settings(window, cx)
                                                });
                                            }
                                            window.close_dialog(cx);
                                        }),
                                ),
                        )
                })
        });
    }

    fn apply_settings_preset(
        &mut self,
        preset: MirrorPreset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_mirror = preset;
        let repo = self.settings_repo.read(cx).value().to_string();
        let xml = crate::plugins::java::maven::models::render_settings_xml(preset, Some(&repo));
        self.settings_text.update(cx, |state, cx| state.set_value(xml, window, cx));
        self.settings_error = None;
        cx.notify();
    }

    fn save_settings(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let xml = self.settings_text.read(cx).value().to_string();
        match self.service.write_settings(&xml) {
            Ok(()) => {
                self.settings_error = None;
                self.set_status("已保存 ~/.m2/settings.xml（原文件已备份为 .xml.bak）", StatusTone::Success);
            }
            Err(err) => {
                self.settings_error = Some(err.clone());
                self.set_status(format!("保存 settings.xml 失败：{err}"), StatusTone::Error);
            }
        }
        cx.notify();
    }

    fn restore_settings_backup(&mut self) {
        let target = self.service.settings_file();
        let backup = self.service.settings_backup_file();
        match std::fs::copy(&backup, &target) {
            Ok(_) => {
                self.settings_error = None;
                self.set_status("已从 .xml.bak 恢复 settings.xml", StatusTone::Success);
            }
            Err(err) => {
                self.settings_error = Some(format!("恢复备份失败：{err}"));
                self.set_status(format!("恢复备份失败：{err}"), StatusTone::Error);
            }
        }
    }
}

impl Render for MavenPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_view(cx)
    }
}

mod detail;
mod render;
