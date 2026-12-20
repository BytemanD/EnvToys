//! 工作台外壳：原生标题栏承载品牌图标与应用名，左侧模块导航 + 右侧内容区。
//!
//! 新插件在 `plugins::registry()` 登记后出现在导航中；`built = false` 的模块
//! 只渲染占位卡片，业务按钮后置，不冒充可用。视觉参照本机 Arke 截图的深色紧凑
//! GPUI 质感：中性深色分层、紧凑间距、细边框与选中行层次。

use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable, h_flex, tag::Tag, v_flex,
};
use gpui_kit::component::setting::{
    SettingField, SettingGroup, SettingItem, SettingPage, Settings,
};
use gpui_kit::{StatefulInteractiveElement as _, hsla, prelude::*};
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Window, div, px};

use crate::app::preferences::PreferencesPanel;
use crate::core::plugin::PluginMeta;
use crate::core::preferences::{ACCENT_PALETTES, PrefThemeMode};
use crate::plugins::pip::view::PipPanel;
use crate::plugins::registry;

/// 工作台主视图。
pub struct Workbench {
    selected: String,
    show_settings: bool,
    pip: Entity<PipPanel>,
    prefs: Entity<PreferencesPanel>,
}

impl Workbench {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pip = cx.new(|cx| PipPanel::new(window, cx));
        let prefs = cx.new(|cx| PreferencesPanel::new(window, cx));
        Self {
            selected: "pip".into(),
            show_settings: false,
            pip,
            prefs,
        }
    }

    fn select_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        self.selected = id.to_string();
        self.show_settings = false;
        cx.notify();
    }

    fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.show_settings = true;
        cx.notify();
    }

    fn active_meta(&self) -> PluginMeta {
        registry()
            .into_iter()
            .find(|meta| meta.id == self.selected)
            .unwrap_or_else(|| registry().into_iter().next().expect("registry 非空"))
    }
}

impl Render for Workbench {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("workbench")
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .child(self.render_sidebar(cx))
                    .child(self.render_content(cx)),
            )
            .child(self.render_settings_footer(cx))
    }
}

impl Workbench {
    fn render_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let nav: Vec<AnyElement> = registry()
            .into_iter()
            .map(|meta| self.render_nav_item(&meta, cx))
            .collect();

        v_flex()
            .w(px(216.))
            .h_full()
            .flex_shrink_0()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().sidebar_border)
            .p_2()
            .gap_1()
            .child(self.render_sidebar_search(cx))
            .child(
                div()
                    .px_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("模块"),
            )
            .child(div().flex_1().min_h_0().children(nav))
            .into_any_element()
    }

    /// 侧栏底部固定的「配置」条目：作为根列 flex_1 内容区之后的固定兄弟，模块滚动不跟随。
    fn render_settings_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .w(px(216.))
            .flex_shrink_0()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_t_1()
            .border_color(cx.theme().sidebar_border)
            .p_2()
            .child(self.render_settings_entry(cx))
            .into_any_element()
    }

    /// 左侧导航顶部的模块搜索占位框（搜索过滤逻辑后置，不接通子进程）。
    fn render_sidebar_search(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .w_full()
            .h(px(28.))
            .items_center()
            .gap_2()
            .px_2()
            .rounded_md()
            .bg(cx.theme().muted)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(gpui_kit::assets::IconName::Search).size(px(14.)))
            .child(div().flex_1().child("搜索模块（占位）"))
            .into_any_element()
    }

    fn render_nav_item(&self, meta: &PluginMeta, cx: &mut Context<Self>) -> AnyElement {
        let selected = !self.show_settings && self.selected == meta.id;
        let id = meta.id;
        h_flex()
            .id(format!("nav-{id}"))
            .items_center()
            .gap_2()
            .px_2()
            .py_1p5()
            .rounded_md()
            .cursor_pointer()
            .when(selected, |this| this.bg(cx.theme().list_active))
            .on_click(cx.listener(move |this, _, _, cx| this.select_plugin(id, cx)))
            .child(
                Icon::new(meta.icon)
                    .size(px(15.))
                    .text_color(if selected { cx.theme().accent } else { cx.theme().muted_foreground }),
            )
            .child(div().flex_1().text_sm().child(meta.name))
            .when(!meta.built, |this| {
                this.child(Tag::secondary().small().child(div().child("占位")))
            })
            .into_any_element()
    }

    fn render_settings_entry(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .id("nav-settings")
            .w_full()
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .px_2()
            .py_1p5()
            .rounded_md()
            .cursor_pointer()
            .when(self.show_settings, |this| this.bg(cx.theme().list_active))
            .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx)))
            .child(Icon::new(gpui_kit::assets::IconName::Settings).size(px(15.)))
            .child(div().text_sm().child("配置"))
            .into_any_element()
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let body = if self.show_settings {
            self.render_settings(cx)
        } else {
            let meta = self.active_meta();
            if !meta.built {
                self.render_placeholder(&meta, cx)
            } else {
                match meta.id {
                    "pip" => self.pip.clone().into_any_element(),
                    _ => self.render_placeholder(&meta, cx),
                }
            }
        };
        v_flex().size_full().child(body).into_any_element()
    }

    fn render_placeholder(&self, meta: &PluginMeta, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_2()
            .p_4()
            .child(
                Icon::new(meta.icon)
                    .size(px(36.))
                    .text_color(cx.theme().muted_foreground),
            )
            .child(div().text_lg().child(meta.name))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(meta.description),
            )
            .child(Tag::secondary().child(div().child("占位模块")))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("业务功能后置，当前版本仅展示界面布局与导航。"),
            )
            .into_any_element()
    }

    /// 统一「配置」入口：外观偏好 + 模块管理同处一个 Settings，分两页。
    fn render_settings(&self, _cx: &mut Context<Self>) -> AnyElement {
        let prefs = self.prefs.downgrade();

        let mode_options: Vec<(SharedString, SharedString)> = PrefThemeMode::options()
            .into_iter()
            .map(|(value, label)| (value.into(), label.into()))
            .collect();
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

        let accent_options: Vec<(SharedString, SharedString)> = ACCENT_PALETTES
            .iter()
            .map(|palette| (palette.id.into(), palette.name.into()))
            .collect();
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

        let module_rows: Vec<SettingItem> = registry()
            .into_iter()
            .map(|meta| {
                let built = meta.built;
                let meta = meta.clone();
                SettingItem::render(move |_opts, _window, cx| {
                    h_flex()
                        .items_center()
                        .gap_3()
                        .py_1p5()
                        .child(
                            v_flex()
                                .flex_1()
                                .gap_0p5()
                                .child(div().text_sm().child(meta.name))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(meta.description),
                                ),
                        )
                        .child(if built {
                            Tag::custom(
                                cx.theme().success,
                                hsla(0.0, 0.0, 1.0, 1.0),
                                cx.theme().success
                            ).child(div().child("已接通"))
                        } else {
                            Tag::secondary().child(div().child("占位"))
                        })
                })
            })
            .collect();

        let settings = Settings::new("envtoys-settings")
            .searchable(false)
            .sidebar_width(px(220.))
            .page(
                SettingPage::new("外观")
                    .description("主题模式与强调配色；偏好保存到本地数据库。")
                    .group(
                        SettingGroup::new()
                            .item(
                                SettingItem::new(
                                    "外观模式",
                                    SettingField::dropdown(mode_options, mode_value, mode_set),
                                )
                                .description("跟随系统时按系统外观自动切换深浅色"),
                            )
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
                SettingPage::new("模块管理")
                    .description("内置模块的接通状态；显隐与排序为后续功能，当前版本占位。")
                    .group(SettingGroup::new().title("内置模块").items(module_rows)),
            );

        div().size_full().child(settings).into_any_element()
    }
}
