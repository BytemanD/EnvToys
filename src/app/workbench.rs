//! 工作台外壳：原生标题栏承载品牌图标与应用名，左侧模块导航 + 右侧内容区。
//!
//! 新插件在 `plugins::registry()` 登记后出现在导航中；`built = false` 的模块
//! 只渲染占位卡片，业务按钮后置，不冒充可用。视觉参照本机 Arke 截图的深色紧凑
//! GPUI 质感：中性深色分层、紧凑间距、细边框与选中行层次。

use gpui_kit::component::input::{Input, InputState};
// use gpui_kit::component::separator::Separator;
use gpui_kit::component::setting::{
    SettingField, SettingGroup, SettingItem, SettingPage, Settings,
};
use gpui_kit::component::sidebar::{
    Sidebar, SidebarCollapsible, SidebarFooter, SidebarGroup, SidebarItem, SidebarMenu,
    SidebarMenuItem,
};
use gpui_kit::component::{ActiveTheme as _, Icon, Selectable, Sizable, h_flex, tag::Tag, v_flex};
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Window, div, px};
use gpui_kit::{hsla, prelude::*};
// use rusqlite::types::Type::Text;

use crate::app::preferences::{service_path_row, ServiceField, PreferencesPanel};
use crate::core::elevation::is_elevated;
use crate::core::plugin::PluginMeta;
use crate::core::preferences::{ACCENT_PALETTES, PrefThemeMode};
use crate::plugins::nacos::view::NacosPanel;
use crate::plugins::pip::view::PipPanel;
use crate::plugins::registry;

/// 工作台主视图。
pub struct Workbench {
    selected: String,
    show_settings: bool,
    pip: Entity<PipPanel>,
    nacos: Entity<NacosPanel>,
    prefs: Entity<PreferencesPanel>,
    search_input: Entity<InputState>,
}

impl Workbench {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pip = cx.new(|cx| PipPanel::new(window, cx));
        let nacos = cx.new(|cx| NacosPanel::new(window, cx));
        let prefs = cx.new(|cx| PreferencesPanel::new(window, cx));
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索模块（占位）"));
        Self {
            selected: "pip".into(),
            show_settings: false,
            pip,
            nacos,
            prefs,
            search_input,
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                    .child(self.render_sidebar(window, cx))
                    .child(self.render_content(cx)),
            )
    }
}

impl Workbench {
    /// 标准 Sidebar：header 真实 Input，主体分组菜单，footer 放置设置条目。
    fn render_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut menu = SidebarMenu::new();
        for meta in registry() {
            let selected = !self.show_settings && self.selected == meta.id;
            let id = meta.id;
            let mut item = SidebarMenuItem::new(meta.name)
                .id(id)
                .icon(Icon::new(meta.icon).size(px(15.)))
                .active(selected)
                .on_click(cx.listener(move |this, _, _, cx| this.select_plugin(id, cx)));
            if !meta.built {
                item =
                    item.suffix(|_window, _cx| Tag::secondary().small().child(div().child("占位")));
            }
            menu = menu.child(item);
        }

        let elevated = is_elevated();
        let permission_tag = move |_window: &mut Window, _cx: &mut App| {
            let (icon, label) = if elevated {
                (gpui_kit::assets::IconName::ShieldCheck, "管理员")
            } else {
                (gpui_kit::assets::IconName::ShieldOff, "普通用户")
            };
            Tag::secondary().small().child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(Icon::new(icon).size(px(12.)))
                    .child(div().child(label)),
            )
        };

        let settings_item = SidebarMenuItem::new("设置")
            .id("nav-settings")
            .icon(Icon::new(gpui_kit::assets::IconName::Settings).size(px(15.)))
            .active(self.show_settings)
            .suffix(permission_tag)
            .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx)));
        let footer = SidebarFooter::new().selected(self.show_settings).child(
            settings_item
                .render("nav-settings", window, cx)
                .into_any_element(),
        );

        Sidebar::new("workbench-sidebar")
            .collapsible(SidebarCollapsible::None)
            .w(px(216.))
            .header(
                div()
                    .flex_1()
                    .child(Input::new(&self.search_input).aria_label("搜索模块")),
            )
            .child(SidebarGroup::new("模块").child(menu))
            .footer(footer)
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
                    "nacos" => self.nacos.clone().into_any_element(),
                    _ => self.render_placeholder(&meta, cx),
                }
            }
        };
        // 包裹层必须占满侧栏之外的剩余空间并给出确定高度，否则内部 Entity 视图按内容高布局，底部状态栏被挤出可视区。
        v_flex()
            .flex_1()
            .min_h_0()
            .size_full()
            .overflow_hidden()
            .child(body)
            .into_any_element()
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
        let prefs_root = prefs.clone();
        let prefs_winsw = prefs.clone();
        let prefs_java = prefs.clone();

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
                                cx.theme().success,
                            )
                            .child(div().child("已接通"))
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
                                    SettingField::dropdown(
                                        accent_options,
                                        accent_value,
                                        accent_set,
                                    ),
                                )
                                .description("覆盖按钮、链接、焦点环等强调色"),
                            ),
                    ),
            )
            .page(
                SettingPage::new("模块管理")
                    .description("内置模块的接通状态；显隐与排序为后续功能，当前版本占位。")
                    .group(SettingGroup::new().title("内置模块").items(module_rows)),
            )
            .page(
                SettingPage::new("通用配置")
                    .description("部署目录、服务封装工具与 JDK 等通用运行环境配置；保存到本地数据库。")
                    .group(
                        SettingGroup::new()
                            .title("部署与运行环境")
                            .item(
                                SettingItem::new(
                                    "部署根目录",
                                    SettingField::render(move |_opts, _window, cx| {
                                        let w = prefs_root.clone();
                                        let value = w
                                            .upgrade()
                                            .map(|e| e.read(cx).deploy_root().to_string())
                                            .unwrap_or_default();
                                        service_path_row(
                                            value,
                                            "选择目录",
                                            ServiceField::DeployRoot,
                                            "svc-pick-root",
                                            w,
                                            cx,
                                        )
                                    }),
                                )
                                .description("各服务版本解压到该目录下的独立子目录"),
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
                                .description("运行服务所需 JDK 目录，写入服务配置 xml"),
                            ),
                    ),
            );

        div().size_full().child(settings).into_any_element()
    }
}
