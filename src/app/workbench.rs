//! 工作台外壳：原生标题栏承载品牌图标与应用名，左侧模块导航 + 右侧内容区。
//!
//! 新插件在 `plugins::registry()` 登记后出现在导航中；`built = false` 的模块
//! 只渲染占位卡片，业务按钮后置，不冒充可用。视觉参照本机 Arke 截图的深色紧凑
//! GPUI 质感：中性深色分层、紧凑间距、细边框与选中行层次。

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
// use gpui_kit::component::separator::Separator;
use gpui_kit::component::setting::{
    SettingField, SettingGroup, SettingItem, SettingPage, Settings,
};
use gpui_kit::component::sidebar::{
    Sidebar, SidebarCollapsible, SidebarFooter, SidebarGroup, SidebarItem, SidebarMenu,
    SidebarMenuItem,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable, Icon, Selectable, Sizable, h_flex, tag::Tag, v_flex,
};
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Subscription, Window, div, px};
use gpui_kit::{hsla, prelude::*};
// use rusqlite::types::Type::Text;

use crate::app::preferences::{service_path_row, ServiceField, PreferencesPanel};
use crate::core::elevation::is_elevated;
use crate::core::module_prefs::{ModulePref, ModulePrefStore, ModulePrefsState};
use crate::core::paths::AppPaths;
use crate::core::plugin::{
    GROUP_MIDDLEWARE, GROUP_RUNTIME, GROUP_STORAGE, PluginIcon, PluginMeta,
};
use crate::core::preferences::{ACCENT_PALETTES, PrefThemeMode};
use crate::plugins::jdk::view::JdkPanel;
use crate::plugins::nacos::view::NacosPanel;
use crate::plugins::pip::view::PipPanel;
use crate::plugins::registry;

/// 工作台主视图。
pub struct Workbench {
    selected: String,
    show_settings: bool,
    pip: Entity<PipPanel>,
    nacos: Entity<NacosPanel>,
    jdk: Entity<JdkPanel>,
    prefs: Entity<PreferencesPanel>,
    search_input: Entity<InputState>,
    _search_events: Subscription,
    module_store: ModulePrefStore,
    module_prefs: ModulePrefsState,
    search_query: String,
}

impl Workbench {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pip = cx.new(|cx| PipPanel::new(window, cx));
        let nacos = cx.new(|cx| NacosPanel::new(window, cx));
        let jdk = cx.new(|cx| JdkPanel::new(window, cx));
        let prefs = cx.new(|cx| PreferencesPanel::new(window, cx));
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索模块…"));
        let search_events = cx.subscribe_in(
            &search_input,
            window,
            |this, input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.search_query = input.read(cx).value().trim().to_ascii_lowercase();
                    cx.notify();
                }
            },
        );
        let module_store = ModulePrefStore::new(AppPaths::discover().db_file());
        let module_prefs = sync_module_prefs(&module_store);
        Self {
            selected: "pip".into(),
            show_settings: false,
            pip,
            nacos,
            jdk,
            prefs,
            search_input,
            _search_events: search_events,
            module_store,
            module_prefs,
            search_query: String::new(),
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

    /// 侧栏可见模块：按置顶 / 排序权重排列，并按搜索词过滤。
    fn sidebar_modules(&self) -> Vec<PluginMeta> {
        sorted_module_pairs(&self.module_prefs, &registry())
            .into_iter()
            .filter(|(meta, pref)| pref.visible && matches_search(meta, &self.search_query))
            .map(|(meta, _)| meta)
            .collect()
    }

    /// 模块管理页用的全量有序列表（含隐藏项，便于重新显示）。
    fn ordered_modules(&self) -> Vec<(PluginMeta, ModulePref)> {
        sorted_module_pairs(&self.module_prefs, &registry())
    }

    fn can_move_module(&self, id: &str, delta: i32) -> bool {
        swapped_orders(&self.module_prefs, &registry(), id, delta).is_some()
    }

    fn persist_module_prefs(&mut self, cx: &mut Context<Self>) {
        let _ = self.module_store.save(&self.module_prefs);
        cx.notify();
    }

    fn toggle_module_visible(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(pref) = self.module_prefs.modules.iter_mut().find(|p| p.id == id) {
            pref.visible = !pref.visible;
            self.persist_module_prefs(cx);
        }
    }

    fn toggle_module_pinned(&mut self, id: &str, cx: &mut Context<Self>) {
        let entries = registry();
        if let Some(pref) = self.module_prefs.modules.iter_mut().find(|p| p.id == id) {
            pref.pinned = !pref.pinned;
            normalize_orders(&mut self.module_prefs, &entries);
            self.persist_module_prefs(cx);
        }
    }

    fn move_module(&mut self, id: &str, delta: i32, cx: &mut Context<Self>) {
        let Some(orders) = swapped_orders(&self.module_prefs, &registry(), id, delta) else {
            return;
        };
        for (module_id, order) in orders {
            if let Some(pref) = self.module_prefs.modules.iter_mut().find(|p| p.id == module_id) {
                pref.order = order;
            }
        }
        self.persist_module_prefs(cx);
    }
}

/// 注册表与 SQLite 偏好对齐：剔除已下线模块、补默认偏好，并归一化排序值后落盘。
fn sync_module_prefs(store: &ModulePrefStore) -> ModulePrefsState {
    let entries = registry();
    let mut state = store.load();
    let valid: Vec<&str> = entries.iter().map(|meta| meta.id).collect();
    state.modules.retain(|pref| valid.contains(&pref.id.as_str()));
    let known: Vec<String> = state.modules.iter().map(|pref| pref.id.clone()).collect();
    for (idx, meta) in entries.iter().enumerate() {
        if !known.iter().any(|id| id == meta.id) {
            state.modules.push(ModulePref {
                id: meta.id.to_string(),
                visible: true,
                pinned: false,
                order: (idx as i32 + 1) * 10,
            });
        }
    }
    normalize_orders(&mut state, &entries);
    let _ = store.save(&state);
    state
}

/// 按图标来源构建 Kit `Icon`：品牌 SVG 走裸字节数据，其余走内置 Lucide。
fn plugin_icon(icon: PluginIcon) -> Icon {
    match icon {
        PluginIcon::Kit(name) => Icon::new(name),
        PluginIcon::Brand(bytes) => Icon::default().data(bytes),
    }
}

/// 按「置顶优先 → 排序值 → 注册表默认顺序」排列所有已登记模块。
fn sorted_module_pairs(
    state: &ModulePrefsState,
    entries: &[PluginMeta],
) -> Vec<(PluginMeta, ModulePref)> {
    let mut pairs: Vec<(PluginMeta, ModulePref)> = entries
        .iter()
        .filter_map(|meta| {
            state
                .modules
                .iter()
                .find(|pref| pref.id == meta.id)
                .map(|pref| (meta.clone(), pref.clone()))
        })
        .collect();
    pairs.sort_by(|(a, pa), (b, pb)| {
        (!pa.pinned)
            .cmp(&!pb.pinned)
            .then(pa.order.cmp(&pb.order))
            .then(a.order.cmp(&b.order))
    });
    pairs
}

fn normalize_orders(state: &mut ModulePrefsState, entries: &[PluginMeta]) {
    let sorted = sorted_module_pairs(state, entries);
    for (i, (_, pref)) in sorted.iter().enumerate() {
        if let Some(target) = state.modules.iter_mut().find(|p| p.id == pref.id) {
            target.order = (i as i32 + 1) * 10;
        }
    }
}

/// 计算与相邻同置顶分组模块交换顺序后的排序值；越界或跨置顶分组返回 `None`。
fn swapped_orders(
    state: &ModulePrefsState,
    entries: &[PluginMeta],
    id: &str,
    delta: i32,
) -> Option<Vec<(String, i32)>> {
    let mut sorted = sorted_module_pairs(state, entries);
    let idx = sorted.iter().position(|(meta, _)| meta.id == id)? as i32;
    let target = idx + delta;
    if target < 0 || target as usize >= sorted.len() {
        return None;
    }
    if sorted[idx as usize].1.pinned != sorted[target as usize].1.pinned {
        return None;
    }
    sorted.swap(idx as usize, target as usize);
    Some(
        sorted
            .iter()
            .enumerate()
            .map(|(i, (_, pref))| (pref.id.clone(), (i as i32 + 1) * 10))
            .collect(),
    )
}

fn matches_search(meta: &PluginMeta, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    meta.name.to_lowercase().contains(&query)
        || meta.description.to_lowercase().contains(&query)
        || meta.id.contains(&query)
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
        // 侧栏按固定分组收纳可见模块；搜索过滤后为空的分组整组隐藏。
        const GROUP_ORDER: [&str; 3] = [GROUP_RUNTIME, GROUP_MIDDLEWARE, GROUP_STORAGE];
        let mut buckets: Vec<(&'static str, Vec<PluginMeta>)> = GROUP_ORDER
            .iter()
            .map(|group| (*group, Vec::new()))
            .collect();
        for meta in self.sidebar_modules() {
            if let Some(bucket) = buckets.iter_mut().find(|(group, _)| *group == meta.group) {
                bucket.1.push(meta);
            } else {
                buckets.push((meta.group, vec![meta]));
            }
        }

        let groups: Vec<SidebarGroup<SidebarMenu>> = buckets
            .into_iter()
            .filter(|(_, metas)| !metas.is_empty())
            .map(|(label, metas)| {
                let mut menu = SidebarMenu::new();
                for meta in metas {
                    let selected = !self.show_settings && self.selected == meta.id;
                    let id = meta.id;
                    let mut item = SidebarMenuItem::new(meta.name)
                        .id(id)
                        .icon(plugin_icon(meta.icon).size(px(15.)))
                        .active(selected)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_plugin(id, cx)
                        }));
                    if !meta.built {
                        item = item
                            .suffix(|_window, _cx| Tag::secondary().small().child(div().child("占位")));
                    }
                    menu = menu.child(item);
                }
                SidebarGroup::new(label).child(menu)
            })
            .collect();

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
            .children(groups)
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
                    "jdk" => self.jdk.clone().into_any_element(),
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
                plugin_icon(meta.icon)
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
    fn render_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let prefs = self.prefs.downgrade();
        let prefs_root = prefs.clone();
        let prefs_winsw = prefs.clone();
        let prefs_java = prefs.clone();
        let prefs_proxy = prefs.clone();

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

        let weak = cx.weak_entity();
        let module_rows: Vec<SettingItem> = self
            .ordered_modules()
            .into_iter()
            .enumerate()
            .map(|(idx, (meta, pref))| {
                let built = meta.built;
                let id = meta.id.to_string();
                let visible = pref.visible;
                let pinned = pref.pinned;
                let up_enabled = self.can_move_module(meta.id, -1);
                let down_enabled = self.can_move_module(meta.id, 1);
                let w_visible = weak.clone();
                let w_pinned = weak.clone();
                let w_up = weak.clone();
                let w_down = weak.clone();
                let id_visible = id.clone();
                let id_pinned = id.clone();
                let id_up = id.clone();
                let id_down = id.clone();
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
                        .child(
                            Button::new(("module-up", idx))
                                .ghost()
                                .xsmall()
                                .label("↑")
                                .disabled(!up_enabled)
                                .on_click(move |_event, _window, cx| {
                                    if let Some(this) = w_up.upgrade() {
                                        this.update(cx, |this, cx| {
                                            this.move_module(&id_up, -1, cx)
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
                                    if let Some(this) = w_down.upgrade() {
                                        this.update(cx, |this, cx| {
                                            this.move_module(&id_down, 1, cx)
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
                                    if let Some(this) = w_pinned.upgrade() {
                                        this.update(cx, |this, cx| {
                                            this.toggle_module_pinned(&id_pinned, cx)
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
                                    if let Some(this) = w_visible.upgrade() {
                                        this.update(cx, |this, cx| {
                                            this.toggle_module_visible(&id_visible, cx)
                                        });
                                    }
                                }),
                        )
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
                    .description("控制侧栏模块的显隐、置顶与顺序；偏好保存到本地数据库。")
                    .group(SettingGroup::new().title("内置模块").items(module_rows)),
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
                                .description("应用存储根目录；Nacos、JDK 等服务与模块安装在其 apps 子目录下"),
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
                            )
                            .item(
                                SettingItem::new(
                                    "GitHub 加速镜像",
                                    {
                                        let w = prefs_proxy.clone();
                                        SettingField::switch(
                                            move |app| w.upgrade().map(|e| e.read(app).gh_proxy_enabled()).unwrap_or(true),
                                            move |enabled, cx| {
                                                if let Some(prefs) = prefs_proxy.upgrade() {
                                                    prefs.update(cx, |p, cx| p.set_gh_proxy(enabled, cx));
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!(
            "envtoys-workbench-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn sync_module_prefs_fills_registry_and_drops_stale_entries() {
        let dir = temp_dir("sync");
        let path = dir.join("envtoys.db");
        let store = ModulePrefStore::new(&path);
        store
            .save(&ModulePrefsState {
                modules: vec![
                    ModulePref {
                        id: "pip".into(),
                        visible: false,
                        pinned: true,
                        order: 5,
                    },
                    ModulePref {
                        id: "removed-module".into(),
                        visible: true,
                        pinned: false,
                        order: 1,
                    },
                ],
            })
            .expect("save initial");

        let synced = sync_module_prefs(&store);
        let ids: Vec<&str> = synced.modules.iter().map(|p| p.id.as_str()).collect();
        assert!(ids.contains(&"pip"));
        assert!(ids.contains(&"nacos"));
        assert!(ids.contains(&"db"));
        assert!(!ids.contains(&"removed-module"));
        let pip = synced.modules.iter().find(|p| p.id == "pip").unwrap();
        assert!(!pip.visible);
        assert!(pip.pinned);
        assert!(path.exists());

        // 再次同步保持幂等。
        assert_eq!(sync_module_prefs(&store), synced);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sorting_respects_pinned_then_order_then_registry_order() {
        let entries = registry();
        let state = ModulePrefsState {
            modules: vec![
                ModulePref { id: "pip".into(), visible: true, pinned: false, order: 30 },
                ModulePref { id: "nacos".into(), visible: true, pinned: false, order: 10 },
                ModulePref { id: "db".into(), visible: true, pinned: true, order: 20 },
            ],
        };
        let ids: Vec<&str> = sorted_module_pairs(&state, &entries)
            .into_iter()
            .map(|(meta, _)| meta.id)
            .collect();
        assert_eq!(ids, vec!["db", "nacos", "pip"]);
    }

    #[test]
    fn swapped_orders_moves_within_pinned_group_only() {
        let entries = registry();
        let state = ModulePrefsState {
            modules: vec![
                ModulePref { id: "pip".into(), visible: true, pinned: false, order: 10 },
                ModulePref { id: "nacos".into(), visible: true, pinned: false, order: 20 },
                ModulePref { id: "db".into(), visible: true, pinned: false, order: 30 },
            ],
        };
        let orders = swapped_orders(&state, &entries, "nacos", -1).expect("swap within group");
        assert_eq!(orders[0], ("nacos".to_string(), 10));
        assert_eq!(orders[1], ("pip".to_string(), 20));
        assert_eq!(orders[2], ("db".to_string(), 30));

        // 越界不允许。
        assert!(swapped_orders(&state, &entries, "pip", -1).is_none());
        assert!(swapped_orders(&state, &entries, "db", 1).is_none());

        // 跨置顶分组移动不允许。
        let mut pinned = state;
        pinned.modules.iter_mut().find(|p| p.id == "db").unwrap().pinned = true;
        assert!(swapped_orders(&pinned, &entries, "db", -1).is_none());
        assert!(swapped_orders(&pinned, &entries, "nacos", 1).is_none());
    }

    #[test]
    fn search_matches_name_description_and_id_case_insensitively() {
        let entries = registry();
        let pip = entries.iter().find(|m| m.id == "pip").unwrap();
        let nacos = entries.iter().find(|m| m.id == "nacos").unwrap();
        assert!(matches_search(pip, ""));
        assert!(matches_search(pip, "python"));
        assert!(matches_search(pip, "PYTHON"));
        assert!(matches_search(pip, "uv"));
        assert!(matches_search(pip, "pip"));
        assert!(!matches_search(pip, "nacos"));
        assert!(matches_search(nacos, "服务部署"));
    }
}
