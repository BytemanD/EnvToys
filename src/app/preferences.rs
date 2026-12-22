//! 应用偏好面板：主题模式、强调配色与通用服务运行环境配置，持久化到 SQLite 并即时应用。

use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::component::{
    ActiveTheme as _,
    button::Button,
    h_flex,
    setting::{SettingField, SettingGroup, SettingItem, SettingPage, Settings},
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, SharedString, WeakEntity, Window, div, px};

use crate::app::apply_neutral_palette;
use crate::core::paths::AppPaths;
use crate::core::preferences::{
    ACCENT_PALETTES, PreferencesStore, PrefThemeMode, accent_palette, apply_accent,
};
use crate::core::service_config::ServiceConfig;

/// 通用服务配置项字段标识，用于文件 / 目录选择回调回填。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ServiceField {
    StorageDir,
    WinswExe,
    JavaHome,
}

/// 偏好设置面板。
pub struct PreferencesPanel {
    store: PreferencesStore,
    mode: PrefThemeMode,
    accent_id: String,
    service: ServiceConfig,
}

impl PreferencesPanel {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        let store = PreferencesStore::new(AppPaths::discover().db_file());
        let mode = store.theme_mode();
        let accent_id = store.accent_id();
        let service = ServiceConfig::load();
        Self {
            store,
            mode,
            accent_id,
            service,
        }
    }

    /// 当前主题模式（下拉值）。
    pub fn mode_str(&self) -> SharedString {
        self.mode.as_str().into()
    }

    /// 当前强调色标识（下拉值）。
    pub fn accent_id(&self) -> SharedString {
        self.accent_id.clone().into()
    }

    pub fn select_mode(&mut self, mode: PrefThemeMode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.store.set_theme_mode(mode);
        match mode {
            PrefThemeMode::System => Theme::sync_system_appearance(None, cx),
            PrefThemeMode::Light => Theme::change(ThemeMode::Light, None, cx),
            PrefThemeMode::Dark => Theme::change(ThemeMode::Dark, None, cx),
        }
        // 切换模式后 Kit 会重载对应注册主题，需要把自定义中性分层色板与强调色重新写回。
        let palette = accent_palette(&self.accent_id);
        Theme::update(cx, |theme| {
            apply_neutral_palette(theme);
            apply_accent(theme, palette);
        });
        cx.notify();
    }

    pub fn select_accent(&mut self, id: &str, cx: &mut Context<Self>) {
        self.accent_id = id.to_string();
        self.store.set_accent_id(id);
        let palette = accent_palette(id);
        Theme::update(cx, |theme| apply_accent(theme, palette));
        cx.notify();
    }

    /// 存储目录（供偏好页渲染读取）。
    pub fn storage_dir(&self) -> &str {
        &self.service.storage_dir
    }

    /// WinSW.exe 路径（供偏好页渲染读取）。
    pub fn winsw_exe(&self) -> &str {
        &self.service.winsw_exe
    }

    /// JDK 目录（供偏好页渲染读取）。
    pub fn java_home(&self) -> &str {
        &self.service.java_home
    }

    /// GitHub 加速镜像开关（供偏好页渲染读取）。
    pub fn gh_proxy_enabled(&self) -> bool {
        self.service.gh_proxy_enabled
    }

    /// 切换 GitHub 加速镜像开关并落库。
    pub fn set_gh_proxy(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.service.gh_proxy_enabled = enabled;
        self.service.save();
        cx.notify();
    }

    /// 文件 / 目录选择在后台执行，回填后写回同一 SQLite 键值表。
    pub(crate) fn pick_service(&mut self, field: ServiceField, cx: &mut Context<Self>) {
        let current = match field {
            ServiceField::StorageDir => self.service.storage_dir.clone(),
            ServiceField::WinswExe => self.service.winsw_exe.clone(),
            ServiceField::JavaHome => self.service.java_home.clone(),
        };
        cx.spawn(async move |this, cx| {
            let dialog = rfd::FileDialog::new();
            let dialog = if !current.trim().is_empty() {
                dialog.set_directory(current)
            } else {
                dialog
            };
            let picked = match field {
                ServiceField::StorageDir | ServiceField::JavaHome => dialog.pick_folder(),
                ServiceField::WinswExe => {
                    dialog.add_filter("WinSW 可执行文件", &["exe"]).pick_file()
                }
            };
            let _ = this.update(cx, |this, cx| {
                let Some(path) = picked else {
                    cx.notify();
                    return;
                };
                let value = path.to_string_lossy().into_owned();
                match field {
                    ServiceField::StorageDir => this.service.storage_dir = value,
                    ServiceField::WinswExe => this.service.winsw_exe = value,
                    ServiceField::JavaHome => this.service.java_home = value,
                }
                this.service.save();
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for PreferencesPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.weak_entity();

        let mode_options: Vec<(SharedString, SharedString)> = PrefThemeMode::options()
            .into_iter()
            .map(|(value, label)| (value.into(), label.into()))
            .collect();
        let mode_value = {
            let weak = weak.clone();
            move |app: &App| {
                weak.upgrade()
                    .map(|entity| entity.read(app).mode.as_str().into())
                    .unwrap_or_else(|| SharedString::from("system"))
            }
        };
        let mode_set = {
            let weak = weak.clone();
            move |value: SharedString, cx: &mut App| {
                if let Some(this) = weak.upgrade() {
                    this.update(cx, |this, cx| {
                        this.select_mode(PrefThemeMode::from_str(value.as_ref()), cx);
                    });
                }
            }
        };

        let accent_options: Vec<(SharedString, SharedString)> = ACCENT_PALETTES
            .iter()
            .map(|palette| (palette.id.into(), palette.name.into()))
            .collect();
        let accent_value = {
            let weak = weak.clone();
            move |app: &App| {
                weak.upgrade()
                    .map(|entity| entity.read(app).accent_id.clone().into())
                    .unwrap_or_else(|| SharedString::from("iris"))
            }
        };
        let accent_set = {
            let weak = weak.clone();
            move |value: SharedString, cx: &mut App| {
                if let Some(this) = weak.upgrade() {
                    this.update(cx, |this, cx| {
                        this.select_accent(value.as_ref(), cx);
                    });
                }
            }
        };

        let weak_root = weak.clone();
        let storage_value = self.service.storage_dir.clone();
        let weak_winsw = weak.clone();
        let winsw_value = self.service.winsw_exe.clone();
        let weak_java = weak.clone();
        let java_value = self.service.java_home.clone();
        let weak_proxy = weak.clone();

        let settings = Settings::new("envtoys-preferences")
            .searchable(false)
            .sidebar_width(px(220.))
            .page(
                SettingPage::new("外观")
                    .description("主题模式与强调配色；偏好保存到本地数据库。")
                    .group(
                        SettingGroup::new()
                            .title("主题模式")
                            .item(
                                SettingItem::new(
                                    "外观模式",
                                    SettingField::dropdown(mode_options, mode_value, mode_set),
                                )
                                .description("跟随系统时按系统外观自动切换深浅色"),
                            ),
                    )
                    .group(
                        SettingGroup::new()
                            .title("配色")
                            .item(
                                SettingItem::new(
                                    "强调色",
                                    SettingField::dropdown(accent_options, accent_value, accent_set),
                                )
                                .description("覆盖按钮、链接、焦点环等强调色"),
                            ),
                    ),
            )
            .page(
                SettingPage::new("通用配置")
                    .description("存储目录、服务封装工具与 JDK 等通用运行环境配置；保存到本地数据库。")
                    .group(
                        SettingGroup::new()
                            .title("部署与运行环境")
                            .item(
                                SettingItem::new(
                                    "存储目录",
                                    SettingField::render(move |_opts, _window, cx| {
                                        let value = storage_value.clone();
                                        let weak = weak_root.clone();
                                        service_path_row(
                                            value,
                                            "选择目录",
                                            ServiceField::StorageDir,
                                            "svc-pick-root",
                                            weak,
                                            cx,
                                        )
                                    }),
                                )
                                .description("应用存储根目录；Nacos、JDK 等服务与模块安装在其 apps 子目录下"),
                            )
                            .item(
                                SettingItem::new(
                                    "WinSW.exe",
                                    SettingField::render(move |_opts, _window, cx| {
                                        let value = winsw_value.clone();
                                        let weak = weak_winsw.clone();
                                        service_path_row(
                                            value,
                                            "选择文件",
                                            ServiceField::WinswExe,
                                            "svc-pick-winsw",
                                            weak,
                                            cx,
                                        )
                                    }),
                                )
                                .description("Windows 服务封装工具 WinSW.exe 可执行文件路径"),
                            )
                            .item(
                                SettingItem::new(
                                    "JAVA_HOME",
                                    SettingField::render(move |_opts, _window, cx| {
                                        let value = java_value.clone();
                                        let weak = weak_java.clone();
                                        service_path_row(
                                            value,
                                            "选择目录",
                                            ServiceField::JavaHome,
                                            "svc-pick-java",
                                            weak,
                                            cx,
                                        )
                                    }),
                                )
                                .description("运行服务所需 JDK 目录，写入服务配置 xml"),
                            )
                            .item(
                                SettingItem::new(
                                    "GitHub 加速镜像",
                                    {
                                        let w = weak_proxy.clone();
                                        SettingField::switch(
                                            move |app| w.upgrade().map(|e| e.read(app).gh_proxy_enabled()).unwrap_or(true),
                                            move |enabled, cx| {
                                                if let Some(this) = weak_proxy.upgrade() {
                                                    this.update(cx, |this, cx| this.set_gh_proxy(enabled, cx));
                                                }
                                            },
                                        )
                                    },
                                )
                                .description("从 GitHub Releases 下载归档时优先走加速镜像，失败自动回退原址"),
                            ),
                    ),
            );

        div().size_full().child(settings).into_any_element()
    }
}

/// 路径行：只读路径文本 + 标准选择按钮；回调回填到偏好面板实体。
pub(crate) fn service_path_row(
    value: String,
    button_label: &str,
    field: ServiceField,
    id: &'static str,
    weak: WeakEntity<PreferencesPanel>,
    cx: &mut App,
) -> AnyElement {
    h_flex()
        .gap_2()
        .items_center()
        .child(
            div()
                .flex_1()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(placeholder_or(&value)),
        )
        .child(
            Button::new(id)
                .outline()
                .label(button_label)
                .on_click(move |_event, _window, cx| {
                    if let Some(this) = weak.upgrade() {
                        this.update(cx, |this, cx| this.pick_service(field, cx));
                    }
                }),
        )
        .into_any_element()
}

fn placeholder_or(value: &str) -> String {
    if value.trim().is_empty() {
        "—".into()
    } else {
        value.to_string()
    }
}
