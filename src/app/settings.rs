//! 应用设置面板：外观偏好、模块管理、通用配置，统一入口。
//!
//! 由 `Workbench` 调用，持有 `PreferencesPanel` 的弱引用与工作台的弱引用，
//! 外观与通用配置落到 `PreferencesPanel`，模块显隐/置顶/排序落到工作台。

use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable, StyledExt as _,
    button::{Button, ButtonVariants},
    group_box::GroupBoxVariant,
    h_flex,
    setting::{SettingField, SettingGroup, SettingItem, SettingPage, Settings},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, SharedString, WeakEntity, Window, div, px};

use crate::components::ButtonSettingField;
use crate::components::design::{
    RADIUS_LG, SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_5, StatusBadge, card_border, card_shadow,
};
use crate::components::typography::{body, caption, muted};
use crate::{
    app::preferences::{PreferencesPanel, ServiceField, service_pick_button},
    components::icons,
};
use crate::{
    // app::settings_fields::ElementField,
    app::workbench::Workbench,
    core::auto_refresh,
    core::catalog_cache,
    core::preferences::{ACCENT_PALETTES, PrefThemeMode},
};

/// 应用设置面板。
pub struct SettingsPanel {
    prefs: Entity<PreferencesPanel>,
    workbench: WeakEntity<Workbench>,
    /// 最近一次清理目录缓存的反馈。
    cache_message: String,
    /// 缓存跨 render 复用的按钮字段，保持 click 处理中的 busy 状态。
    cache_clear_field: ButtonSettingField,
}

impl SettingsPanel {
    pub fn new(
        prefs: Entity<PreferencesPanel>,
        workbench: WeakEntity<Workbench>,
        weak_self: WeakEntity<Self>,
    ) -> Self {
        let cache_clear_field = ButtonSettingField::new("cache-clear", "清理", {
            let w = weak_self.clone();
            move |_, _, cx| {
                if let Some(e) = w.upgrade() {
                    e.update(cx, |this, cx| this.clear_cache(cx));
                }
            }
        })
        .with(|btn| btn.warning().icon(icons::icon_trash()));
        Self {
            prefs,
            workbench,
            cache_message: String::new(),
            cache_clear_field,
        }
    }

    /// 后台清理目录缓存，期间保持按钮 loading，完成后更新反馈。
    fn clear_cache(&mut self, cx: &mut Context<Self>) {
        self.cache_clear_field.set_busy(true);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let removed = cx
                .background_executor()
                .spawn(async move { catalog_cache::clear() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.cache_clear_field.set_busy(false);
                this.cache_message = format!("已清理 {removed} 个缓存文件");
                cx.notify();
            });
        })
        .detach();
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
        let prefs_proxy = prefs.clone();
        let storage_dir = prefs
            .upgrade()
            .map(|e| e.read(cx).storage_dir().to_string())
            .unwrap_or_default();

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
        let refresh_options: Vec<(SharedString, SharedString)> = auto_refresh::OPTIONS
            .iter()
            .map(|(secs, label)| (secs.to_string().into(), (*label).into()))
            .collect();
        let refresh_value = |_app: &App| -> SharedString {
            let secs = auto_refresh::interval_secs();
            auto_refresh::OPTIONS
                .iter()
                .find(|(v, _)| *v == secs)
                .map(|(_, label)| SharedString::from(*label))
                .unwrap_or_else(|| SharedString::from("60 秒"))
        };
        let refresh_set = {
            let w = weak.clone();
            move |value: SharedString, cx: &mut App| {
                if let Some((secs, _)) = auto_refresh::OPTIONS
                    .iter()
                    .find(|(_, label)| *label == value.as_ref())
                {
                    auto_refresh::set_interval_secs(*secs);
                    if let Some(wb) = w.upgrade() {
                        wb.update(cx, |wb, cx| wb.restart_auto_refresh(cx));
                    }
                }
            }
        };
        // 从 Workbench 读取模块列表，构建模块管理行。
        let modules = weak.upgrade().map_or(Vec::new(), |wb| {
            wb.read_with(cx, |wb, _| wb.ordered_modules().clone())
        });
        let module_rows: Vec<SettingItem> = modules
            .into_iter()
            .enumerate()
            .map(|(idx, (meta, pref))| {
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

                SettingItem::render(move |_opts, _window, _cx| {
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
                        .gap(px(SPACE_2))
                        .py(px(SPACE_1))
                        .child(
                            v_flex()
                                .flex_1()
                                .gap(px(2.))
                                .child(body(meta_name.clone()).font_medium())
                                .child(caption(meta_desc.clone())),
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
                })
            })
            .collect();

        let settings = Settings::new("envtoys-settings")
            .searchable(false)
            .sidebar_width(px(160.))
            .with_group_variant(GroupBoxVariant::Fill)
            .page(
                SettingPage::new("外观")
                    .icon(icons::icon_appearance())
                    .description("主题模式与强调配色；偏好保存到本地数据库。")
                    .group(
                        SettingGroup::new().items([
                            SettingItem::new(
                                "主题色",
                                SettingField::dropdown(
                                    accent_options,
                                    accent_value,
                                    accent_set,
                                ),
                            )
                            .description("覆盖按钮、链接、焦点环等强调色"),
                        SettingItem::new(
                                "模式",
                                SettingField::dropdown(mode_options, mode_value, mode_set),
                            )
                            .description("跟随系统时按系统外观自动切换深浅色"),

                        ])
                    ),
            )
            .page(
                SettingPage::new("模块管理")
                    .icon(icons::icon_modules())
                    .description("控制侧栏模块的显隐、置顶与顺序；偏好保存到本地数据库。")
                    .group(SettingGroup::new().title("内置模块").items(module_rows)),
            )
            .page(
                SettingPage::new("通用配置")
                    .icon(icons::icon_general())
                    .description(
                        "存储目录、服务封装工具与 JDK 等通用运行环境配置；保存到本地数据库。",
                    )
                    .group(
                        SettingGroup::new()
                            .title("存储")
                            .items([
                                SettingItem::new(
                                    "存储目录",
                                    SettingField::render({
                                        let w = prefs_root.clone();
                                        move |_opts, _window, _cx| {
                                            service_pick_button(
                                                ServiceField::StorageDir,
                                                "svc-pick-root",
                                                w.clone(),
                                            )
                                        }
                                    }),
                                ).description(storage_dir),
                                SettingItem::new(
                                    "目录缓存",
                                    SettingField::element(self.cache_clear_field.clone()),
                                ).description(catalog_cache::cache_dir().display().to_string()),
                            ])
                    )
                    .group(
                        SettingGroup::new()
                        .title("运行")
                        .items([
                            SettingItem::new(
                                "自动状态对账",
                                SettingField::dropdown(
                                    refresh_options,
                                    refresh_value,
                                    refresh_set,
                                ),
                            )
                            .description(
                                "定时对账当前可见且已加载模块的本地状态，不改写状态栏；手动刷新会强制请求在线源",
                            ),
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
                        ])
                    ),
            )
            .page(
                SettingPage::new("关于")
                    .icon(icons::icon_about())
                    .description("EnvToys 应用程序信息")
                    .group(
                        SettingGroup::new()
                            // .title("关于")
                            .items([SettingItem::render(move |_opts, _window, cx: &mut gpui::App| {
                                let _ = (_opts, _window);
                                v_flex().items_center()
                                    .gap(px(SPACE_4))
                                    .px(px(SPACE_4))
                                    .py(px(SPACE_5))
                                    // .rounded(px(RADIUS_LG))
                                    // .border_1()
                                    // .border_color(card_border(cx))
                                    // .bg(cx.theme().group_box)
                                    // .shadow(card_shadow(cx))
                                    .child(icons::app_logo(cx, 180.))
                                    .child(
                                        StatusBadge::new(
                                            concat!("v", env!("CARGO_PKG_VERSION")),
                                            cx.theme().accent,
                                        )
                                        .into_any_element(),

                                    )
                                    .child(muted("开发者基础设施管理器，基于 Rust 和 GPUI Kit 构建"))
                                    .child(div().h(px(1.)).bg(cx.theme().border))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_2))
                                            .child(icons::icon_github().large())
                                            .child(muted("github.com/byteman/EnvToys")),
                                    )
                                    .child(
                                        caption("© 2026 EnvToys. All rights reserved.")
                                    )
                                    .into_any_element()
                            })]),
                    ),
            );

        div().size_full().child(settings).into_any_element()
    }
}
