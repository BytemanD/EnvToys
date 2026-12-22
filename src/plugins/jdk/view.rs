//! JDK 多版本模块界面层：在线目录（Temurin zip）、本地 zip / 本机导入、默认 JAVA_HOME 与卸载。
//!
//! 所有下载、解压、子进程与数据库操作都在后台执行器里跑，UI 线程不阻塞。
//! 安装机制与 JetBrains 一致：下载 zip → SHA-256 校验 → 解压到指定目录，不运行 exe 安装器。

use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    scroll::ScrollableElement,
    spinner::Spinner,
    status_bar::StatusBar,
    tag::Tag,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, Window, div, px};

use crate::plugins::jdk::feed::{self, MIN_MAJOR};
use crate::plugins::jdk::models::{JdkInstall, JdkRelease, parse_major, size_label};
use crate::plugins::jdk::service::JdkService;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum StatusTone {
    #[default]
    Info,
    Working,
    Success,
    Warning,
    Error,
}

/// JDK 操作台视图。
pub struct JdkPanel {
    service: JdkService,
    installs: Vec<JdkInstall>,
    selected: Option<usize>,
    /// 可用主版本（降序，含低于 `MIN_MAJOR` 的旧版本）。
    majors: Vec<u32>,
    /// 是否展开显示旧版本（低于 `MIN_MAJOR`）。
    majors_expanded: bool,
    selected_major: u32,
    releases: Vec<JdkRelease>,
    catalog_loading: bool,
    catalog_error: Option<String>,
    /// 正在安装的发行 id 或 `__local__` / `__import__`。
    pending: Option<String>,
    /// 本地 zip 的可选 SHA-256 输入框。
    sha_input: Entity<InputState>,
    picked_zip: Option<PathBuf>,
    status: String,
    status_tone: StatusTone,
}

impl JdkPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let service = JdkService::default();
        let installs = service.list_installs();
        let sha_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("可选：本地 zip 的 SHA-256 校验值")
        });

        let mut this = Self {
            service,
            installs,
            selected: None,
            majors: Vec::new(),
            majors_expanded: false,
            selected_major: 21,
            releases: Vec::new(),
            catalog_loading: false,
            catalog_error: None,
            pending: None,
            sha_input,
            picked_zip: None,
            status: "就绪 · 归档安装无需管理员权限，不写注册表".into(),
            status_tone: StatusTone::Info,
        };
        this.load_majors(cx);
        this
    }

    fn set_status(&mut self, text: impl Into<String>, tone: StatusTone) {
        self.status = text.into();
        self.status_tone = tone;
    }

    fn refresh_installs(&mut self) {
        self.installs = self.service.list_installs();
        self.selected = match self.selected {
            Some(idx) if idx < self.installs.len() => Some(idx),
            Some(_) => self.installs.len().checked_sub(1),
            None => (!self.installs.is_empty()).then_some(0),
        };
    }

    fn load_majors(&mut self, cx: &mut Context<Self>) {
        self.catalog_loading = true;
        self.catalog_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async { feed::fetch_available_majors() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.catalog_loading = false;
                match result {
                    Ok(majors) => {
                        this.majors = majors;
                        this.selected_major = if this.majors.contains(&21) {
                            21
                        } else {
                            this.majors.first().copied().unwrap_or(21)
                        };
                        cx.notify();
                        this.load_releases(cx);
                    }
                    Err(err) => {
                        this.catalog_error = Some(err.clone());
                        this.set_status(format!("获取在线版本失败：{err}"), StatusTone::Warning);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn select_major(&mut self, major: u32, cx: &mut Context<Self>) {
        if self.selected_major == major && !self.releases.is_empty() {
            return;
        }
        self.selected_major = major;
        self.load_releases(cx);
    }

    fn toggle_majors_expanded(&mut self, cx: &mut Context<Self>) {
        self.majors_expanded = !self.majors_expanded;
        cx.notify();
    }

    fn load_releases(&mut self, cx: &mut Context<Self>) {
        let major = self.selected_major;
        self.catalog_loading = true;
        self.catalog_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { feed::fetch_releases(major) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.catalog_loading = false;
                match result {
                    Ok(releases) => {
                        this.releases = releases;
                        this.set_status(
                            format!("已加载 JDK {major} 在线版本（Temurin zip）"),
                            StatusTone::Info,
                        );
                    }
                    Err(err) => {
                        this.releases.clear();
                        this.catalog_error = Some(err.clone());
                        this.set_status(format!("获取 JDK {major} 目录失败：{err}"), StatusTone::Warning);
                    }
                }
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
                format!("已选择 {}，可填 SHA-256 后点「安装本地 zip」", path.display()),
                StatusTone::Info,
            );
            cx.notify();
        }
    }

    fn install_release(&mut self, release: JdkRelease, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let key = release.id.clone();
        self.pending = Some(key.clone());
        let is_local = release.url.is_empty();
        let initial = if is_local {
            format!("正在读取本地归档并校验… {}", release.display_name())
        } else {
            format!("正在下载归档（镜像加速）… {}", release.display_name())
        };
        self.set_status(initial, StatusTone::Working);
        cx.notify();

        let service1 = self.service.clone();
        let service2 = self.service.clone();
        let release2 = release.clone();
        cx.spawn(async move |this, cx| {
            // 第一阶段：下载 / 读取并校验归档。
            let prepared = match cx
                .background_executor()
                .spawn(async move { service1.prepare_archive(&release) })
                .await
            {
                Ok(p) => p,
                Err(err) => {
                    let _ = this.update(cx, |this, cx| {
                        this.pending = None;
                        this.set_status(format!("安装失败：{err}"), StatusTone::Error);
                        cx.notify();
                    });
                    return;
                }
            };

            // 第二阶段：校验通过后解压、探测版本并落盘。
            let _ = this.update(cx, |this, cx| {
                this.set_status("正在解压并安装 JDK…", StatusTone::Working);
                cx.notify();
            });
            let result = cx
                .background_executor()
                .spawn(async move { service2.install_from_archive(&release2, prepared) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                match result {
                    Ok(install) => {
                        this.refresh_installs();
                        this.set_status(
                            format!("安装完成：{} → {}", install.display_name(), install.java_home),
                            StatusTone::Success,
                        );
                    }
                    Err(err) => {
                        this.set_status(format!("安装失败：{err}"), StatusTone::Error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn install_local_zip(&mut self, cx: &mut Context<Self>) {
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
            self.set_status("SHA-256 需为 64 位十六进制；留空则跳过校验", StatusTone::Warning);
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
        self.install_release(release, cx);
    }

    fn import_local(&mut self, cx: &mut Context<Self>) {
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
        self.set_status("正在识别本机 JDK…", StatusTone::Working);
        cx.notify();

        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.import_local(&dir) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                match result {
                    Ok(install) => {
                        this.refresh_installs();
                        this.set_status(
                            format!("已导入 {} → {}", install.display_name(), install.java_home),
                            StatusTone::Success,
                        );
                    }
                    Err(err) => this.set_status(format!("导入失败：{err}"), StatusTone::Error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_default(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.service.set_default(id) {
            Ok(()) => {
                self.refresh_installs();
                self.set_status("已切换默认 JAVA_HOME", StatusTone::Success);
            }
            Err(err) => self.set_status(format!("切换失败：{err}"), StatusTone::Error),
        }
        cx.notify();
    }

    fn apply_to_nacos(&mut self, cx: &mut Context<Self>) {
        match self.service.apply_default_to_service_config() {
            Ok(home) => self.set_status(format!("已将默认 JAVA_HOME 应用到 Nacos：{home}"), StatusTone::Success),
            Err(err) => self.set_status(format!("应用失败：{err}"), StatusTone::Warning),
        }
        cx.notify();
    }

    fn uninstall(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.pending = Some(id.to_string());
        self.set_status("正在卸载 JDK…", StatusTone::Working);
        cx.notify();
        let service = self.service.clone();
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.uninstall(&id) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                match result {
                    Ok(()) => {
                        this.refresh_installs();
                        this.set_status("JDK 已卸载", StatusTone::Success);
                    }
                    Err(err) => this.set_status(format!("卸载失败：{err}"), StatusTone::Error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_view(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .size_full()
            .gap_0()
            .child(self.render_command_bar(cx))
            .child(self.render_catalog(cx))
            .child(self.render_installed(cx))
            .child(self.render_status_bar(cx))
            .into_any_element()
    }

    fn render_command_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.pending.is_some();
        v_flex()
            .flex_shrink_0()
            .gap_1p5()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().w(px(72.)).text_xs().child("安装目录"))
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(self.service.install_root().to_string_lossy().to_string()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("跟随「设置 → 通用配置 → 存储目录」的 apps\\jdks，每个版本独立子目录"),
                    )
                    .child(
                        Button::new("jdk-import-local")
                            .outline()
                            .xsmall()
                            .label("导入本机 JDK")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.import_local(cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().w(px(72.)).text_xs().child("本地归档"))
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(
                                self.picked_zip
                                    .as_ref()
                                    .and_then(|p| p.file_name().and_then(|n| n.to_str()))
                                    .map(str::to_string)
                                    .unwrap_or_else(|| {
                                        "选择任意厂商的 JDK zip 离线包（Oracle / Temurin / Corretto 等）".to_string()
                                    }),
                            ),
                    )
                    .child(div().w(px(260.)).child(Input::new(&self.sha_input)))
                    .child(
                        Button::new("jdk-pick-zip")
                            .outline()
                            .small()
                            .label("选择 zip")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.pick_zip(cx))),
                    )
                    .child(
                        Button::new("jdk-install-local")
                            .primary()
                            .small()
                            .label("安装本地 zip")
                            .disabled(busy || self.picked_zip.is_none())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.install_local_zip(cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_catalog(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.pending.is_some();
        let visible: Vec<u32> = if self.majors_expanded {
            self.majors.clone()
        } else {
            self.majors.iter().copied().filter(|&m| m >= MIN_MAJOR).collect()
        };
        let old_count = self.majors.iter().filter(|&&m| m < MIN_MAJOR).count();
        v_flex()
            .flex_shrink_0()
            .h(px(210.))
            .gap_0()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .px_3()
                    .py_1()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(div().text_xs().child("在线版本(Temurin)"))
                    .child(
                        h_flex()
                            .gap_1()
                            .children({
                                let mut chips: Vec<AnyElement> = visible
                                    .iter()
                                    .map(|&major| {
                                        let active = major == self.selected_major;
                                        Button::new(format!("jdk-major-{major}"))
                                            .ghost()
                                            .xsmall()
                                            .label(format!("{major}"))
                                            .when(active, |b| b.primary())
                                            .disabled(busy || self.catalog_loading)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.select_major(major, cx)
                                            }))
                                            .into_any_element()
                                    })
                                    .collect();
                                if old_count > 0 {
                                    let label = if self.majors_expanded {
                                        "收起".to_string()
                                    } else {
                                        format!("更多… ({old_count})")
                                    };
                                    chips.push(
                                        Button::new("jdk-majors-toggle")
                                            .ghost()
                                            .xsmall()
                                            .label(label)
                                            .disabled(self.catalog_loading)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_majors_expanded(cx)
                                            }))
                                            .into_any_element(),
                                    );
                                }
                                chips
                            }),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("jdk-refresh-catalog")
                            .outline()
                            .small()
                            .label("刷新目录")
                            .disabled(busy || self.catalog_loading)
                            .on_click(cx.listener(|this, _, _, cx| this.load_releases(cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .px_3()
                    .py_0p5()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(div().w(px(210.)).child("版本"))
                    .child(div().w(px(80.)).child("大小"))
                    .child(div().flex_1().child("SHA-256"))
                    .child(div().w(px(80.)).child("操作")),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .id("jdk-catalog-list")
                    .overflow_y_scrollbar()
                    .children(self.render_catalog_rows(cx)),
            )
            .into_any_element()
    }

    fn render_catalog_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.catalog_loading {
            return vec![
                h_flex()
                    .gap_2()
                    .px_3()
                    .py_1p5()
                    .child(Spinner::new().xsmall())
                    .child(div().text_xs().child("正在读取在线版本…"))
                    .into_any_element(),
            ];
        }
        if let Some(err) = &self.catalog_error {
            return vec![div()
                .px_3()
                .py_1p5()
                .text_xs()
                .text_color(cx.theme().warning)
                .child(format!("{err}（仍可从本地 zip 安装）"))
                .into_any_element()];
        }
        if self.releases.is_empty() {
            return vec![div()
                .px_3()
                .py_1p5()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("暂无可安装版本")
                .into_any_element()];
        }
        self.releases
            .iter()
            .enumerate()
            .map(|(idx, release)| {
                let installing = self.pending.as_deref() == Some(release.id.as_str());
                let busy = self.pending.is_some();
                let label = release.display_name();
                let size = size_label(release.size);
                let sha = if release.sha256.len() >= 12 {
                    format!("{}…", &release.sha256[..12])
                } else {
                    release.sha256.clone()
                };
                let release_for_click = release.clone();
                h_flex()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .items_center()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(div().w(px(210.)).text_xs().child(label))
                    .child(div().w(px(80.)).text_xs().child(size))
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(sha),
                    )
                    .child(div().w(px(80.)).child(
                        Button::new(("jdk-install", idx))
                            .outline()
                            .xsmall()
                            .label(if installing { "安装中" } else { "安装" })
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.install_release(release_for_click.clone(), cx)
                            })),
                    ))
                    .into_any_element()
            })
            .collect()
    }

    fn render_installed(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .flex_1()
            .min_h_0()
            .gap_0()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .px_3()
                    .py_1()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(div().text_xs().child("已安装 / 已导入的 JDK"))
                    .child(div().flex_1())
                    .child(
                        Button::new("jdk-apply-nacos")
                            .ghost()
                            .xsmall()
                            .label("默认 JDK 应用到 Nacos")
                            .disabled(self.installs.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| this.apply_to_nacos(cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .px_3()
                    .py_0p5()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(div().w(px(210.)).child("版本"))
                    .child(div().w(px(90.)).child("来源"))
                    .child(div().flex_1().child("JAVA_HOME"))
                    .child(div().w(px(160.)).child("操作")),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .id("jdk-installed-list")
                    .overflow_y_scrollbar()
                    .children(self.render_installed_rows(cx)),
            )
            .into_any_element()
    }

    fn render_installed_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.installs.is_empty() {
            return vec![div()
                .px_3()
                .py_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("尚未安装 JDK：从上方在线版本安装、选择本地 zip，或导入本机已有 JDK")
                .into_any_element()];
        }
        self.installs
            .iter()
            .enumerate()
            .map(|(idx, install)| {
                let selected = self.selected == Some(idx);
                let busy = self.pending.is_some();
                let id = install.id.clone();
                let id_default = id.clone();
                let id_uninstall = id.clone();
                h_flex()
                    .id(("jdk-installed", idx))
                    .gap_2()
                    .px_3()
                    .py_1p5()
                    .items_center()
                    .rounded_md()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .when(selected, |this| this.bg(cx.theme().accent.opacity(0.12)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(idx);
                        cx.notify();
                    }))
                    .child(div().w(px(210.)).text_xs().child(install.display_name()))
                    .child(
                        div().w(px(90.)).child(
                            if install.managed {
                                Tag::custom(
                                    cx.theme().accent.opacity(0.15),
                                    cx.theme().accent,
                                    cx.theme().accent,
                                )
                                .child(div().child(install.vendor.clone()))
                            } else {
                                Tag::secondary().child(div().child(install.vendor.clone()))
                            },
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(install.java_home.clone()),
                    )
                    .child(
                        div()
                            .w(px(160.))
                            .flex()
                            .items_center()
                            .gap_1()
                            .when(install.is_default, |this| {
                                this.child(Tag::custom(
                                    cx.theme().success.opacity(0.15),
                                    cx.theme().success,
                                    cx.theme().success,
                                ).child(div().child("默认")))
                            })
                            .child(
                                Button::new(("jdk-set-default", idx))
                                    .ghost()
                                    .xsmall()
                                    .label("设为默认")
                                    .disabled(busy || install.is_default)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_default(&id_default, cx)
                                    })),
                            )
                            .child(
                                Button::new(("jdk-uninstall", idx))
                                    .danger()
                                    .xsmall()
                                    .label("卸载")
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.uninstall(&id_uninstall, cx)
                                    })),
                            ),
                    )
                    .into_any_element()
            })
            .collect()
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
                            .when(self.pending.is_some() || self.catalog_loading, |this| {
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
                            .child(div().child(format!("已安装 {}", self.installs.len()))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for JdkPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_view(cx)
    }
}
