//! 应用设置面板：外观偏好、模块管理、通用配置，统一入口。
//!
//! 由 `Workbench` 调用，持有 `PreferencesPanel` 的弱引用与工作台的弱引用，
//! 外观与通用配置落到 `PreferencesPanel`，模块显隐/置顶/排序落到工作台。

use gpui_kit::component::{
    ActiveTheme as _, Disableable, IconName, Sizable,
    button::{Button, ButtonVariants},
    h_flex,
    setting::{SettingField, SettingGroup, SettingItem, SettingPage, Settings},
    tag::Tag,
    v_flex,
};
use gpui_kit::{App, Context, Entity, SharedString, WeakEntity, Window, div, px};
use gpui_kit::{hsla, prelude::*};

use crate::{app::workbench::Workbench, core::preferences::{ACCENT_PALETTES, PrefThemeMode}};
use crate::{
    app::preferences::{PreferencesPanel, ServiceField, service_path_row},
    components::logo,
};

/// 应用设置面板。
pub struct SettingsPanel {
    prefs: Entity<PreferencesPanel>,
    workbench: WeakEntity<Workbench>,
}

impl SettingsPanel {
    pub fn new(prefs: Entity<PreferencesPanel>, workbench: WeakEntity<Workbench>) -> Self {
        Self { prefs, workbench }
    }

    fn mode_options() -> Vec<(SharedString, SharedString)> {
        PrefThemeMode::options()
            .into_iter()
            .map(|(value, label)| (value.into(), label.into()))
            .collect()
    }

    fn accent_options() -> Vec<(SharedString, SharedString)> {
        ACCENT_PALETTES
            .iter()
            .map(|palette| (palette.id.into(), palette.name.into()))
            .collect()
    }
}

impl Render for SettingsPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prefs = self.prefs.downgrade();
        let prefs_root = prefs.clone();
        let prefs_winsw = prefs.clone();
        let prefs_java = prefs.clone();
        let prefs_proxy = prefs.clone();

        let mode_options = Self::mode_options();
        let mode_value = {
            let w = prefs.clone();
            move |app: &App| {
                w.upgrade()
                    .map(|e| e.read(app).mode_str())
                    .unwrap_or_else(|| SharedString::from("system"))
            }
        };
        let mode_set = {
            let w = prefs.clone();
            move |value: SharedString, cx: &mut App| {
                if let Some(e) = w.upgrade() {
                    e.update(cx, |this, cx| {
                        this.select_mode(PrefThemeMode::from_str(value.as_ref()), cx);
                    });
                }
            }
        };

        let accent_options = Self::accent_options();
        let accent_value = {
            let w = prefs.clone();
            move |app: &App| {
                w.upgrade()
                    .map(|e| e.read(app).accent_id())
                    .unwrap_or_else(|| SharedString::from("iris"))
            }
        };
        let accent_set = {
            let w = prefs.clone();
            move |value: SharedString, cx: &mut App| {
                if let Some(e) = w.upgrade() {
                    e.update(cx, |this, cx| this.select_accent(value.as_ref(), cx));
                }
            }
        };

        let weak = self.workbench.clone();
        // 从 Workbench 读取模块列表，构建模块管理行。
        let modules = weak.upgrade().map_or(Vec::new(), |wb| {
            wb.read_with(cx, |wb, _| wb.ordered_modules().clone())
        });
        let module_rows: Vec<SettingItem> = modules
            .into_iter()
            .enumerate()
            .map(|(idx, (meta, pref))| {
                let built = meta.built;
                let id = meta.id.to_string();
                let visible = pref.visible;
                let pinned = pref.pinned;
                let w_visible = weak.clone();
                let w_pinned = weak.clone();
                let w_up = weak.clone();
                let w_down = weak.clone();
                let id_visible = id.clone();
                let id_pinned = id.clone();
                let id_up = id.clone();
                let id_down = id.clone();
                let meta_name = meta.name.to_string();
                let meta_desc = meta.description.to_string();

                // 在闭包里通过 WeakEntity 回读 workbench，决定按钮启用状态与执行操作。
                let up_enabled = weak.upgrade().map_or(false, |wb| {
                    wb.read_with(cx, |wb, _| wb.can_move_module(&id, -1))
                });
                let down_enabled = weak.upgrade().map_or(false, |wb| {
                    wb.read_with(cx, |wb, _| wb.can_move_module(&id, 1))
                });

                SettingItem::render(move |_opts, _window, cx| {
                    let w_visible = w_visible.clone();
                    let w_pinned = w_pinned.clone();
                    let w_up = w_up.clone();
                    let w_down = w_down.clone();
                    let id_visible = id_visible.clone();
                    let id_pinned = id_pinned.clone();
                    let id_up = id_up.clone();
                    let id_down = id_down.clone();

                    h_flex()
                        .items_center()
                        .gap_2()
                        .py_1p5()
                        .child(
                            v_flex()
                                .flex_1()
                                .gap_0p5()
                                .child(div().text_sm().child(meta_name.clone()))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(meta_desc.clone()),
                                ),
                        )
                        .child(if built {
                            Tag::custom(
                                cx.theme().success,
                                hsla(0.0, 0.0, 1.0, 1.0),
                                cx.theme().success,
                            )
                            .child(div().child("已接通"))
                        } else {
                            Tag::secondary().child(div().child("占位"))
                        })
                        .child(
                            Button::new(("module-up", idx))
                                .ghost()
                                .xsmall()
                                .label("↑")
                                .disabled(!up_enabled)
                                .on_click(move |_event, _window, cx| {
                                    if let Some(wb) = w_up.upgrade() {
                                        wb.update(cx, |wb, cx| {
                                            wb.move_module(&id_up, -1, cx);
                                        });
                                    }
                                }),
                        )
                        .child(
                            Button::new(("module-down", idx))
                                .ghost()
                                .xsmall()
                                .label("↓")
                                .disabled(!down_enabled)
                                .on_click(move |_event, _window, cx| {
                                    if let Some(wb) = w_down.upgrade() {
                                        wb.update(cx, |wb, cx| {
                                            wb.move_module(&id_down, 1, cx);
                                        });
                                    }
                                }),
                        )
                        .child(
                            Button::new(("module-pin", idx))
                                .ghost()
                                .xsmall()
                                .label(if pinned { "取消置顶" } else { "置顶" })
                                .on_click(move |_event, _window, cx| {
                                    if let Some(wb) = w_pinned.upgrade() {
                                        wb.update(cx, |wb, cx| {
                                            wb.toggle_module_pinned(&id_pinned, cx);
                                        });
                                    }
                                }),
                        )
                        .child(
                            Button::new(("module-visible", idx))
                                .outline()
                                .xsmall()
                                .label(if visible { "显示" } else { "隐藏" })
                                .on_click(move |_event, _window, cx| {
                                    if let Some(wb) = w_visible.upgrade() {
                                        wb.update(cx, |wb, cx| {
                                            wb.toggle_module_visible(&id_visible, cx);
                                        });
                                    }
                                }),
                        )
                })
            })
            .collect();

        let settings = Settings::new("envtoys-settings")
            .searchable(false)
            .sidebar_width(px(160.))
            .page(
                SettingPage::new("外观")
                    .icon(IconName::Palette)
                    .description("主题模式与强调配色；偏好保存到本地数据库。")
                    .group(
                        SettingGroup::new()
                            .item(
                                SettingItem::new(
                                    "主题色",
                                    SettingField::dropdown(
                                        accent_options,
                                        accent_value,
                                        accent_set,
                                    ),
                                )
                                .description("覆盖按钮、链接、焦点环等强调色"),
                            )
                            .item(
                                SettingItem::new(
                                    "模式",
                                    SettingField::dropdown(mode_options, mode_value, mode_set),
                                )
                                .description("跟随系统时按系统外观自动切换深浅色"),
                            ),
                    ),
            )
            .page(
                SettingPage::new("模块管理")
                    .icon(IconName::Building2)
                    .description("控制侧栏模块的显隐、置顶与顺序；偏好保存到本地数据库。")
                    .group(SettingGroup::new().title("内置模块").items(module_rows)),
            )
            .page(
                SettingPage::new("通用配置")
                    .icon(IconName::Settings2)
                    .description(
                        "存储目录、服务封装工具与 JDK 等通用运行环境配置；保存到本地数据库。",
                    )
                    .group(
                        SettingGroup::new()
                            .title("部署与运行环境")
                            .item(
                                SettingItem::new(
                                    "存储目录",
                                    SettingField::render(move |_opts, _window, cx| {
                                        let w = prefs_root.clone();
                                        let value = w
                                            .upgrade()
                                            .map(|e| e.read(cx).storage_dir().to_string())
                                            .unwrap_or_default();
                                        service_path_row(
                                            value,
                                            "选择目录",
                                            ServiceField::StorageDir,
                                            "svc-pick-root",
                                            w,
                                            cx,
                                        )
                                    }),
                                )
                                .description(
                                    "应用存储根目录；Nacos、JDK 等服务与模块安装在其 apps 子目录下",
                                ),
                            )
                            .item(
                                SettingItem::new(
                                    "WinSW.exe",
                                    SettingField::render(move |_opts, _window, cx| {
                                        let w = prefs_winsw.clone();
                                        let value = w
                                            .upgrade()
                                            .map(|e| e.read(cx).winsw_exe().to_string())
                                            .unwrap_or_default();
                                        service_path_row(
                                            value,
                                            "选择文件",
                                            ServiceField::WinswExe,
                                            "svc-pick-winsw",
                                            w,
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
                                        let w = prefs_java.clone();
                                        let value = w
                                            .upgrade()
                                            .map(|e| e.read(cx).java_home().to_string())
                                            .unwrap_or_default();
                                        service_path_row(
                                            value,
                                            "选择目录",
                                            ServiceField::JavaHome,
                                            "svc-pick-java",
                                            w,
                                            cx,
                                        )
                                    }),
                                )
                                .description("运行服务所需 JDK 目录，写入服务配置 xml")
                                ,
                            )
                            .item(
                                SettingItem::new("GitHub 加速镜像", {
                                    let w = prefs_proxy.clone();
                                    SettingField::switch(
                                        move |app| {
                                            w.upgrade()
                                                .map(|e| e.read(app).gh_proxy_enabled())
                                                .unwrap_or(true)
                                        },
                                        move |enabled, cx| {
                                            if let Some(prefs) = prefs_proxy.upgrade() {
                                                prefs.update(cx, |p, cx| {
                                                    p.set_gh_proxy(enabled, cx)
                                                });
                                            }
                                        },
                                    )
                                })
                                .description(
                                    "从 GitHub Releases 下载归档时优先走加速镜像，失败自动回退原址",
                                ),
                            ),
                    ),
            )
            .page(
                SettingPage::new("关于")
                    .icon(IconName::Info)
                    .description("EnvToys 应用程序信息")
                    .group(
                        SettingGroup::new()
                            // .title("关于")
                            .items([SettingItem::render(move |_opts, _window, cx: &mut gpui::App| {
                                let _ = (_opts, _window);
                                v_flex()
                                    .gap_4()
                                    .px_4()
                                    .py_6()
                                    .rounded_xl()
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .bg(cx.theme().group_box)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_3()
                                            .child(logo::app_logo(cx))
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child("v0.1.2"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(cx.theme().muted_foreground)
                                            .child("桌面开发者基础设施管理器，基于 Rust 和 GPUI Kit 构建"),
                                    )
                                    .child(div().h(px(1.)))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .text_sm()
                                            .child(
                                                div()
                                                    // .text_xs()
                                                    // .text_color(cx.theme().accent)
                                                    .child(logo::img_github())
                                            )
                                            .child(
                                                div()
                                                    // .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child("github.com/byteman/EnvToys"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .text_sm()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child("© 2026"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child("EnvToys. All rights reserved."),
                                            ),
                                    )
                                    .into_any_element()
                            })]),
                    ),
            );

        div().size_full().child(settings).into_any_element()
    }
}
