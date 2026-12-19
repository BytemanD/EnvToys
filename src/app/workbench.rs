//! Dayboard 式工作台外壳：顶栏 + 左侧模块导航 + 右侧内容区。
//!
//! 新插件在 `plugins::registry()` 登记后出现在导航中；`built = false` 的模块
//! 只渲染占位卡片，业务按钮后置，不冒充可用。视觉参照本机 Arke 截图的深色紧凑
//! GPUI 质感：中性深色分层、紧凑间距、细边框与选中行层次。

use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable, StyledExt, h_flex, scroll::ScrollableElement, tag::Tag, v_flex,
};
use gpui_kit::component::setting::{
    SettingField, SettingGroup, SettingItem, SettingPage, Settings,
};
use gpui_kit::{StatefulInteractiveElement as _, prelude::*};
use gpui_kit::{AnyElement, Context, Entity, Window, div, img, px};

use crate::app::preferences::PreferencesPanel;
use crate::core::plugin::PluginMeta;
use crate::plugins::pip::view::PipPanel;
use crate::plugins::registry;

/// 工作台主视图。
pub struct Workbench {
    selected: String,
    show_manager: bool,
    show_prefs: bool,
    pip: Entity<PipPanel>,
    prefs: Entity<PreferencesPanel>,
}

impl Workbench {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pip = cx.new(|cx| PipPanel::new(window, cx));
        let prefs = cx.new(|cx| PreferencesPanel::new(window, cx));
        Self {
            selected: "pip".into(),
            show_manager: false,
            show_prefs: false,
            pip,
            prefs,
        }
    }

    fn select_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        self.selected = id.to_string();
        self.show_manager = false;
        self.show_prefs = false;
        cx.notify();
    }

    fn open_manager(&mut self, cx: &mut Context<Self>) {
        self.show_manager = true;
        self.show_prefs = false;
        cx.notify();
    }

    fn open_prefs(&mut self, cx: &mut Context<Self>) {
        self.show_prefs = true;
        self.show_manager = false;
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
            .child(self.render_top_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .child(self.render_sidebar(cx))
                    .child(self.render_content(cx)),
            )
    }
}

impl Workbench {
    fn render_top_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .items_center()
            .justify_between()
            .h(px(44.))
            .px_3()
            .gap_3()
            .bg(cx.theme().title_bar)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(img(self.logo_path()).size(px(20.)))
                    .child(div().text_sm().font_semibold().child("EnvToys"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("开发基础设施"),
                    ),
            )
            .child(
                div()
                    .w(px(240.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .px_2()
                    .rounded_md()
                    .bg(cx.theme().muted)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("搜索模块（占位）"),
            )
            .into_any_element()
    }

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
            .child(
                div()
                    .px_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("模块"),
            )
            .child(div().flex_1().min_h_0().overflow_y_scrollbar().children(nav))
            .child(self.render_prefs_entry(cx))
            .child(self.render_manager_entry(cx))
            .into_any_element()
    }

    fn logo_path(&self) -> PathBuf {
        PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/logo/icons/envtoys-symbol-color-app-icon-64.png"
        ))
    }

    fn render_nav_item(&self, meta: &PluginMeta, cx: &mut Context<Self>) -> AnyElement {
        let selected = !self.show_manager && self.selected == meta.id;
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

    fn render_manager_entry(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .id("nav-manager")
            .items_center()
            .gap_2()
            .px_2()
            .py_1p5()
            .rounded_md()
            .cursor_pointer()
            .when(self.show_manager, |this| this.bg(cx.theme().list_active))
            .on_click(cx.listener(|this, _, _, cx| this.open_manager(cx)))
            .child(Icon::new(gpui_kit::assets::IconName::Settings).size(px(15.)))
            .child(div().text_sm().child("模块管理"))
            .into_any_element()
    }

    fn render_prefs_entry(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .id("nav-preferences")
            .items_center()
            .gap_2()
            .px_2()
            .py_1p5()
            .rounded_md()
            .cursor_pointer()
            .when(self.show_prefs, |this| this.bg(cx.theme().list_active))
            .on_click(cx.listener(|this, _, _, cx| this.open_prefs(cx)))
            .child(Icon::new(gpui_kit::assets::IconName::Settings2).size(px(15.)))
            .child(div().text_sm().child("偏好设置"))
            .into_any_element()
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let body = if self.show_prefs {
            self.prefs.clone().into_any_element()
        } else if self.show_manager {
            self.render_manager()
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

    fn render_manager(&self) -> AnyElement {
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
                            Tag::success().child(div().child("已接通"))
                        } else {
                            Tag::secondary().child(div().child("占位"))
                        })
                })
            })
            .collect();

        let settings = Settings::new("envtoys-manager")
            .searchable(false)
            .sidebar_width(px(220.))
            .page(
                SettingPage::new("模块")
                    .description("控制模块的显示、星标与顺序；显隐与排序为后续功能，当前版本占位。")
                    .group(SettingGroup::new().title("内置模块").items(module_rows)),
            )
            .page(
                SettingPage::new("偏好")
                    .description("启动与后台行为偏好，当前版本为占位。")
                    .group(
                        SettingGroup::new()
                            .title("启动与后台")
                            .item(
                                SettingItem::new(
                                    "启动时自动检测环境",
                                    SettingField::switch(|_| false, |_, _| {}),
                                )
                                .description("后台检测系统 Python 与虚拟环境（占位）")
                                .disabled(true),
                            )
                            .item(
                                SettingItem::new(
                                    "关闭窗口后后台驻留",
                                    SettingField::switch(|_| false, |_, _| {}),
                                )
                                .description("保持索引与服务在后台运行（占位）")
                                .disabled(true),
                            ),
                    ),
            );

        div().size_full().child(settings).into_any_element()
    }
}
