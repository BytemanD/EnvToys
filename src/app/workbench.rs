//! 工作台外壳：原生标题栏承载品牌图标与应用名，左侧模块导航 + 右侧内容区。
//!
//! 新插件在 `plugins::registry()` 登记后出现在导航中；`built = false` 的模块
//! 只渲染占位卡片，业务按钮后置，不冒充可用。视觉参照本机 Arke 截图的深色紧凑
//! GPUI 质感：中性深色分层、紧凑间距、细边框与选中行层次。

use gpui_kit::component::badge::Badge;
use gpui_kit::component::input::{AnyInputState, Input, InputEvent, InputState};

use std::time::Duration;

use gpui_kit::component::sidebar::{
    Sidebar, SidebarCollapsible, SidebarFooter, SidebarGroup, SidebarItem, SidebarMenu,
    SidebarMenuItem,
};
use gpui_kit::component::{
    ActiveTheme as _, Selectable, Sizable, StyledExt as _, TitleBar, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    hover_card::HoverCard,
    scroll::ScrollableElement as _,
    spinner::Spinner,
    tag::Tag,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, KeyDownEvent, Subscription, Task, Window, div, px,
};

use crate::app::operation_history::OperationHistoryPanel;
use crate::app::preferences::PreferencesPanel;
use crate::app::settings::SettingsPanel;
use crate::app::tasks_view::TasksView;
use crate::components::design::StatusTone;
use crate::components::icons;
use crate::components::theme_toggle::theme_toggle;
use crate::components::typography::{caption, title};
use crate::core::auto_refresh;
use crate::core::download_store;
use crate::core::elevation::is_elevated;
use crate::core::module_prefs::{ModulePref, ModulePrefStore, ModulePrefsState};
use crate::core::paths::AppPaths;
use crate::core::plugin::{GROUP_AI, GROUP_MIDDLEWARE, GROUP_RUNTIME, GROUP_STORAGE, PluginMeta};
use crate::core::task_center::TaskCenter;
use crate::plugins::agent_skill::view::AgentSkillPanel;
use crate::plugins::go::view::GoPanel;
use crate::plugins::java::JavaPanel;
use crate::plugins::mysql::view::MysqlPanel;
use crate::plugins::nacos::view::NacosPanel;
use crate::plugins::pip::view::PipPanel;
use crate::plugins::rabbitmq::view::RabbitPanel;
use crate::plugins::redis::view::RedisPanel;
use crate::plugins::registry;

/// 工作台主视图。
pub struct Workbench {
    selected: String,
    show_settings: bool,
    show_history: bool,
    pip: Entity<PipPanel>,
    /// 其余模块首次切换到时再创建，避免启动时并行执行磁盘/网络扫描。
    nacos: Option<Entity<NacosPanel>>,
    go: Option<Entity<GoPanel>>,
    java: Option<Entity<JavaPanel>>,
    mysql: Option<Entity<MysqlPanel>>,
    redis: Option<Entity<RedisPanel>>,
    rabbitmq: Option<Entity<RabbitPanel>>,
    agent_skill: Option<Entity<AgentSkillPanel>>,
    /// 应用级后台任务中心：全局状态栏与任务浮层都读它。
    tasks: Entity<TaskCenter>,
    /// 状态文字点击后展示的运行中任务；持久持有，避免状态栏刷新时反复创建。
    running_tasks: Entity<TasksView>,
    settings: Entity<SettingsPanel>,
    /// 偏好设置实体：底部状态栏的主题快捷切换与设置页共用同一处状态。
    prefs: Entity<PreferencesPanel>,
    history: Entity<OperationHistoryPanel>,
    search_input: Entity<InputState>,
    _search_events: Subscription,
    /// 定时对账任务；偏好变更或置为关闭时丢弃旧任务即取消。
    auto_refresh_task: Option<Task<()>>,
    /// 下载包过期清理任务：启动即静默执行一次，之后每 24 小时复查。
    _download_cleanup_task: Task<()>,
    module_store: ModulePrefStore,
    module_prefs: ModulePrefsState,
    search_query: String,
}

impl Workbench {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // 任务中心须早于任何接入它的模块创建；Pip 为默认模块且 Ctrl+K 直接聚焦其搜索框。
        let tasks = cx.new(TaskCenter::new);
        // Pip 为默认模块且 Ctrl+K 直接聚焦其搜索框，保持启动时创建；其余按需懒加载。
        let pip = cx.new(|cx| PipPanel::new(tasks.clone(), window, cx));
        let prefs = cx.new(|cx| PreferencesPanel::new(window, cx));
        let workbench_weak = cx.entity().downgrade();
        let settings =
            cx.new(|cx| SettingsPanel::new(prefs.clone(), workbench_weak, cx.weak_entity()));
        let history = cx.new(|cx| OperationHistoryPanel::new(window, cx));
        // 主题切换后状态栏上的模式图标要跟着变。
        cx.observe(&prefs, |_, _, cx| cx.notify()).detach();
        // 当前模块的状态变化只需要重绘工作台底部，不再在各面板里单独渲染状态栏。
        cx.observe(&pip, |_, _, cx| cx.notify()).detach();
        cx.observe(&history, |_, _, cx| cx.notify()).detach();
        let running_tasks = cx.new(|cx| TasksView::new(tasks.clone(), true, cx));
        // 任务开始/结束都要让状态栏重绘，所以工作台订阅任务中心的变化。
        cx.observe(&tasks, |_, _, cx| cx.notify()).detach();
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
        let mut this = Self {
            selected: "pip".into(),
            show_settings: false,
            show_history: false,
            pip,
            nacos: None,
            go: None,
            java: None,
            mysql: None,
            redis: None,
            rabbitmq: None,
            agent_skill: None,
            tasks,
            running_tasks,
            settings,
            prefs,
            history,
            search_input,
            _search_events: search_events,
            auto_refresh_task: None,
            _download_cleanup_task: cx.spawn(async move |_, cx| {
                loop {
                    cx.background_executor()
                        .spawn(async { download_store::cleanup_expired() })
                        .await;
                    cx.background_executor()
                        .timer(download_store::CLEANUP_INTERVAL)
                        .await;
                }
            }),
            module_store,
            module_prefs,
            search_query: String::new(),
        };
        this.restart_auto_refresh(cx);
        this
    }

    fn select_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        self.selected = id.to_string();
        self.show_settings = false;
        self.show_history = false;
        cx.notify();
    }

    /// 侧栏 Java 子菜单：选中 JDK / Maven 子页并同步 JavaPanel 的活动标签。
    fn select_java_tab(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.select_plugin("jdk", cx);
        if self.java.is_none() {
            let tasks = self.tasks.clone();
            let panel = cx.new(|cx| JavaPanel::new(tasks, window, cx));
            cx.observe(&panel, |_, _, cx| cx.notify()).detach();
            self.java = Some(panel);
        }
        self.java
            .as_ref()
            .unwrap()
            .update(cx, |panel, cx| panel.set_active_tab(tab, cx));
    }

    fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.show_settings = true;
        self.show_history = false;
        cx.notify();
    }

    fn open_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_history = true;
        self.show_settings = false;
        self.history
            .update(cx, |history, cx| history.refresh(window, cx));
        cx.notify();
    }

    /// 重新按偏好启动后台定时对账；间隔为 0 时停止轮询。
    pub(crate) fn restart_auto_refresh(&mut self, cx: &mut Context<Self>) {
        self.auto_refresh_task = None;
        let secs = auto_refresh::interval_secs();
        if secs == 0 {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(secs))
                    .await;
                let alive = this.update(cx, |this, cx| this.refresh_visible_loaded(cx));
                if alive.is_err() {
                    break;
                }
            }
        });
        self.auto_refresh_task = Some(task);
    }

    /// 仅对当前可见且已加载的模块做状态对账，不触发懒加载或网络强制刷新。
    fn refresh_visible_loaded(&mut self, cx: &mut Context<Self>) {
        if self.show_settings || self.show_history {
            return;
        }
        match self.selected.as_str() {
            // Pip 无服务状态需要对账，包列表与版本核对保持按需触发。
            "pip" => {}
            "nacos" => {
                if let Some(panel) = &self.nacos {
                    panel.update(cx, |panel, cx| panel.refresh_quiet(cx));
                }
            }
            "go" => {
                if let Some(panel) = &self.go {
                    panel.update(cx, |panel, cx| panel.refresh_current(cx));
                }
            }
            "jdk" | "maven" => {
                if let Some(panel) = &self.java {
                    panel.update(cx, |panel, cx| panel.refresh_current(cx));
                }
            }
            "mysql" => {
                if let Some(panel) = &self.mysql {
                    panel.update(cx, |panel, cx| panel.refresh_current(cx));
                }
            }
            "redis" => {
                if let Some(panel) = &self.redis {
                    panel.update(cx, |panel, cx| panel.refresh_current(cx));
                }
            }
            "rabbitmq" => {
                if let Some(panel) = &self.rabbitmq {
                    panel.update(cx, |panel, cx| panel.refresh_current(cx));
                }
            }
            "agent-skill" => {
                if let Some(panel) = &self.agent_skill {
                    panel.update(cx, |panel, cx| panel.refresh_current(cx));
                }
            }
            _ => {}
        }
    }

    fn active_meta(&self) -> PluginMeta {
        registry()
            .into_iter()
            .find(|meta| meta.id == self.selected)
            .unwrap_or_else(|| registry().into_iter().next().expect("registry 非空"))
    }

    /// 快捷键：`Ctrl+K` 聚焦搜索框。Pip 模块有包搜索时优先聚焦它，其余回落到侧栏模块搜索。
    fn handle_shortcuts(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        if !keystroke.modifiers.control || keystroke.key != "k" {
            return;
        }
        let handle = if !self.show_settings && !self.show_history && self.selected == "pip" {
            self.pip.read(cx).search_focus_handle(cx)
        } else {
            AnyInputState::Input(self.search_input.clone()).focus_handle(cx)
        };
        window.focus(&handle, cx);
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
    pub(crate) fn ordered_modules(&self) -> Vec<(PluginMeta, ModulePref)> {
        sorted_module_pairs(&self.module_prefs, &registry())
    }

    pub(crate) fn can_move_module(&self, id: &str, delta: i32) -> bool {
        swapped_orders(&self.module_prefs, &registry(), id, delta).is_some()
    }

    pub(crate) fn persist_module_prefs(&mut self, cx: &mut Context<Self>) {
        let _ = self.module_store.save(&self.module_prefs);
        cx.notify();
    }

    pub(crate) fn toggle_module_visible(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(pref) = self.module_prefs.modules.iter_mut().find(|p| p.id == id) {
            pref.visible = !pref.visible;
            self.persist_module_prefs(cx);
        }
    }

    pub(crate) fn toggle_module_pinned(&mut self, id: &str, cx: &mut Context<Self>) {
        let entries = registry();
        if let Some(pref) = self.module_prefs.modules.iter_mut().find(|p| p.id == id) {
            pref.pinned = !pref.pinned;
            normalize_orders(&mut self.module_prefs, &entries);
            self.persist_module_prefs(cx);
        }
    }

    pub(crate) fn move_module(&mut self, id: &str, delta: i32, cx: &mut Context<Self>) {
        let Some(orders) = swapped_orders(&self.module_prefs, &registry(), id, delta) else {
            return;
        };
        for (module_id, order) in orders {
            if let Some(pref) = self
                .module_prefs
                .modules
                .iter_mut()
                .find(|p| p.id == module_id)
            {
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
    state
        .modules
        .retain(|pref| valid.contains(&pref.id.as_str()));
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
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.handle_shortcuts(event, window, cx)
            }))
            .child(
                TitleBar::new()
                    .child(icons::app_logo(cx, 96.))
                    .child(self.render_permission_badge(cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .child(self.render_sidebar(window, cx))
                    .child(self.render_content(window, cx)),
            )
            .child(self.render_status_bar(cx))
    }
}

impl Workbench {
    /// 标题栏右侧的权限状态徽标：管理员 / 普通用户。
    fn render_permission_badge(&self, cx: &mut Context<Self>) -> AnyElement {
        let elevated = is_elevated();
        let (icon, label, color) = if elevated {
            (icons::icon_admin(), "管理", cx.theme().success)
        } else {
            (icons::icon_user(), "普通用户", cx.theme().warning)
        };
        h_flex()
            .items_center()
            .gap(px(4.))
            .h(px(22.))
            .px(px(8.))
            .mr(px(8.))
            .rounded_full()
            .bg(color.opacity(0.12))
            .border_1()
            .border_color(color.opacity(0.25))
            .text_color(color)
            .child(icon.size(px(12.)))
            .child(caption(label).font_medium())
            .into_any_element()
    }

    /// 标准 Sidebar：header 真实 Input，主体分组菜单（含操作历史），footer 仅放置设置条目。
    fn render_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // 侧栏按固定分组收纳可见模块；搜索过滤后为空的分组整组隐藏。
        const GROUP_ORDER: [&str; 4] = [GROUP_RUNTIME, GROUP_MIDDLEWARE, GROUP_STORAGE, GROUP_AI];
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

        let mut groups: Vec<SidebarGroup<SidebarMenu>> = buckets
            .into_iter()
            .filter(|(_, metas)| !metas.is_empty())
            .map(|(label, metas)| {
                let mut menu = SidebarMenu::new();
                for meta in metas {
                    let selected =
                        !self.show_settings && !self.show_history && self.selected == meta.id;
                    let id = meta.id;
                    // Java 用侧栏子菜单代替面板内 TabBar：点击父项或 JDK 子项显示 JDK，Maven 子项切换子面板。
                    if id == "jdk" {
                        let java_tab = self
                            .java
                            .as_ref()
                            .map(|panel| panel.read(cx).active_tab())
                            .unwrap_or(0);
                        let java_icon = (meta.icon)();
                        let jdk_item = SidebarMenuItem::new("JDK")
                            .id("nav-jdk")
                            .active(selected && java_tab == 0)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.select_java_tab(0, window, cx)
                            }));
                        let maven_item = SidebarMenuItem::new("Maven")
                            .id("nav-maven")
                            .active(selected && java_tab == 1)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.select_java_tab(1, window, cx)
                            }));
                        menu = menu.child(
                            SidebarMenuItem::new(meta.name)
                                .id(id)
                                .icon(java_icon)
                                .active(selected && java_tab == 0)
                                .default_open(true)
                                .click_to_open(true)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.select_java_tab(0, window, cx)
                                }))
                                .children([jdk_item, maven_item]),
                        );
                        continue;
                    }
                    let nav_icon = (meta.icon)();
                    let mut item = SidebarMenuItem::new(meta.name)
                        .id(id)
                        .icon(nav_icon)
                        .active(selected)
                        .on_click(cx.listener(move |this, _, _, cx| this.select_plugin(id, cx)));
                    if !meta.built {
                        item = item.suffix(|_window, _cx| {
                            Tag::secondary().small().child(div().child("占位"))
                        });
                    }
                    menu = menu.child(item.p(px(4.)));
                }
                SidebarGroup::new(label).child(
                    menu.bg(cx.theme().group_box).rounded_md()
                )
            })
            .collect();

        // 操作历史归入普通分组菜单，选中态由条目自身呈现，不与 Footer 的整块高亮耦合。
        let history_item = SidebarMenuItem::new("操作历史")
            .id("nav-history")
            .icon(icons::icon_history())
            .active(self.show_history)
            .on_click(cx.listener(|this, _, window, cx| this.open_history(window, cx)));
        groups.push(SidebarGroup::new("系统").child(SidebarMenu::new().child(
            history_item.bg(cx.theme().group_box).rounded_md()
        )));

        let settings_item = SidebarMenuItem::new("设置")
            .id("nav-settings")
            .icon(icons::icon_settings())
            .active(self.show_settings)
            .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx)));
        // Footer 只放一个条目，容器级 selected/hover 恰好对应「设置」这一个目标。
        let footer = SidebarFooter::new().selected(self.show_settings).child(
            settings_item
                .render("nav-settings", window, cx)
                .into_any_element(),
        );

        Sidebar::new("workbench-sidebar")
            .collapsible(SidebarCollapsible::None)
            .w(px(186.))
            .header(
                v_flex()
                    .flex_1()
                    .child(Input::new(&self.search_input).aria_label("搜索模块")),
            )
            .children(groups)
            .footer(footer)
            .into_any_element()
    }

    /// 首次展示某模块时才构造其面板，避免启动阶段触发其它模块的扫描与网络请求。
    fn plugin_view(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match id {
            "pip" => self.pip.clone().into_any_element(),
            "nacos" => {
                if self.nacos.is_none() {
                    let tasks = self.tasks.clone();
                    let panel = cx.new(move |cx| NacosPanel::new(tasks, window, cx));
                    cx.observe(&panel, |_, _, cx| cx.notify()).detach();
                    self.nacos = Some(panel);
                }
                self.nacos.as_ref().unwrap().clone().into_any_element()
            }
            "go" => {
                if self.go.is_none() {
                    let tasks = self.tasks.clone();
                    let panel = cx.new(move |cx| GoPanel::new(tasks, window, cx));
                    cx.observe(&panel, |_, _, cx| cx.notify()).detach();
                    self.go = Some(panel);
                }
                self.go.as_ref().unwrap().clone().into_any_element()
            }
            "jdk" => {
                if self.java.is_none() {
                    let tasks = self.tasks.clone();
                    let panel = cx.new(move |cx| JavaPanel::new(tasks, window, cx));
                    cx.observe(&panel, |_, _, cx| cx.notify()).detach();
                    self.java = Some(panel);
                }
                self.java.as_ref().unwrap().clone().into_any_element()
            }
            "mysql" => {
                if self.mysql.is_none() {
                    let tasks = self.tasks.clone();
                    let panel = cx.new(move |cx| MysqlPanel::new(tasks, window, cx));
                    cx.observe(&panel, |_, _, cx| cx.notify()).detach();
                    self.mysql = Some(panel);
                }
                self.mysql.as_ref().unwrap().clone().into_any_element()
            }
            "redis" => {
                if self.redis.is_none() {
                    let tasks = self.tasks.clone();
                    let panel = cx.new(|cx| RedisPanel::new(tasks, window, cx));
                    cx.observe(&panel, |_, _, cx| cx.notify()).detach();
                    self.redis = Some(panel);
                }
                self.redis.as_ref().unwrap().clone().into_any_element()
            }
            "rabbitmq" => {
                if self.rabbitmq.is_none() {
                    let tasks = self.tasks.clone();
                    let panel = cx.new(|cx| RabbitPanel::new(tasks, window, cx));
                    cx.observe(&panel, |_, _, cx| cx.notify()).detach();
                    self.rabbitmq = Some(panel);
                }
                self.rabbitmq.as_ref().unwrap().clone().into_any_element()
            }
            "agent-skill" => {
                if self.agent_skill.is_none() {
                    let tasks = self.tasks.clone();
                    let panel = cx.new(|cx| AgentSkillPanel::new(tasks, window, cx));
                    cx.observe(&panel, |_, _, cx| cx.notify()).detach();
                    self.agent_skill = Some(panel);
                }
                self.agent_skill
                    .as_ref()
                    .unwrap()
                    .clone()
                    .into_any_element()
            }
            _ => self.render_placeholder(&self.active_meta(), cx),
        }
    }

    fn render_content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let body = if self.show_history {
            self.history.clone().into_any_element()
        } else if self.show_settings {
            self.settings.clone().into_any_element()
        } else {
            let meta = self.active_meta();
            if !meta.built {
                self.render_placeholder(&meta, cx)
            } else {
                self.plugin_view(&meta.id, window, cx)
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

    /// 当前可见模块的状态。非当前模块的后台更新不会参与这里，避免互相覆盖。
    fn current_module_status(&self, cx: &App) -> Option<(String, StatusTone, bool)> {
        if self.show_settings {
            return None;
        }
        if self.show_history {
            return Some(self.history.read(cx).status_snapshot());
        }
        match self.selected.as_str() {
            "pip" => Some(self.pip.read(cx).status_snapshot()),
            "nacos" => self
                .nacos
                .as_ref()
                .map(|panel| panel.read(cx).status_snapshot()),
            "go" => self.go.as_ref().map(|panel| panel.read(cx).status_snapshot()),
            "jdk" => self
                .java
                .as_ref()
                .map(|panel| panel.read(cx).status_snapshot(cx)),
            "mysql" => self
                .mysql
                .as_ref()
                .map(|panel| panel.read(cx).status_snapshot()),
            "redis" => self
                .redis
                .as_ref()
                .map(|panel| panel.read(cx).status_snapshot()),
            "rabbitmq" => self
                .rabbitmq
                .as_ref()
                .map(|panel| panel.read(cx).status_snapshot()),
            "agent-skill" => self
                .agent_skill
                .as_ref()
                .map(|panel| panel.read(cx).status_snapshot()),
            _ => None,
        }
    }

    /// 全局状态栏：左侧主题快捷切换，中段是当前模块状态，右侧是任务入口。
    fn render_status_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let running = self.tasks.read(cx).running_count();
        let (text, tone, busy) = self
            .current_module_status(cx)
            .unwrap_or_else(|| ("空闲".to_string(), StatusTone::Info, false));
        let color = tone.color(cx);

        // 有任务在跑时，悬停状态文字展开运行中任务；全部任务仍由右侧「任务」打开。
        let status_text = caption(text).color(color).truncate();
        let status_entry = if running > 0 {
            let running_view = self.running_tasks.clone();
            HoverCard::new("module-status-hover")
                .trigger(div().max_w(px(420.)).child(status_text))
                .content(move |_, _, _| {
                    div()
                        .w(px(520.))
                        .max_h(px(320.))
                        .overflow_y_scrollbar()
                        .child(running_view.clone())
                })
                .into_any_element()
        } else {
            div().max_w(px(420.)).child(status_text).into_any_element()
        };

        h_flex()
            .id("global-status-bar")
            .w_full()
            .h(px(34.))
            .flex_shrink_0()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .bg(cx.theme().background)
            .border_t_1()
            .border_color(cx.theme().border)
            .child(theme_toggle(
                self.prefs.read(cx).mode(),
                cx.listener(|this, _, _, cx| {
                    let prefs = this.prefs.clone();
                    prefs.update(cx, |prefs, cx| prefs.cycle_mode(cx));
                }),
            ))
            .child(div().flex_1())
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(6.))
                    .when(busy, |this| this.child(Spinner::new().small()))
                    .child(div().w(px(6.)).h(px(6.)).rounded_full().bg(color))
                    .child(status_entry),
            )
            .child(div().flex_1())
            .child(
                Badge::new().count(running).color(cx.theme().info).child(
                    Button::new("open-tasks")
                        .ghost()
                        .small()
                        .icon(icons::icon_task())
                        .on_click(cx.listener(|this, _, window, cx| this.open_tasks(window, cx))),
                ),
            )
            .into_any_element()
    }

    /// 全部任务：右侧 Sheet，运行中在前、耗时每秒走字，可清空已结束记录。
    fn open_tasks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tasks = self.tasks.clone();
        let tasks_clear = tasks.clone();
        // 内容做成独立实体，才能随任务中心变化重绘。
        let view = cx.new(|cx| TasksView::new(tasks, false, cx));
        window.open_sheet(cx, move |sheet, _window, _cx| {
            let view = view.clone();
            let tasks_clear = tasks_clear.clone();
            sheet.title("任务").size(px(520.)).child(view).footer(
                h_flex().justify_end().child(
                    Button::new("tasks-clear-finished")
                        .ghost()
                        .small()
                        .label("清除已结束")
                        .on_click(move |_event, _window, cx| {
                            tasks_clear
                                .clone()
                                .update(cx, |tasks, cx| tasks.clear_finished(cx));
                        }),
                ),
            )
        });
    }

    fn render_placeholder(&self, meta: &PluginMeta, _cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_2()
            .p_4()
            .child((meta.icon)().large())
            .child(title(meta.name))
            .child(caption(meta.description))
            .child(Tag::secondary().child(div().child("占位模块")))
            .child(caption("业务功能后置，当前版本仅展示界面布局与导航。"))
            .into_any_element()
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
        assert!(ids.contains(&"mysql"));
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
                ModulePref {
                    id: "pip".into(),
                    visible: true,
                    pinned: false,
                    order: 30,
                },
                ModulePref {
                    id: "nacos".into(),
                    visible: true,
                    pinned: false,
                    order: 10,
                },
                ModulePref {
                    id: "mysql".into(),
                    visible: true,
                    pinned: true,
                    order: 20,
                },
            ],
        };
        let ids: Vec<&str> = sorted_module_pairs(&state, &entries)
            .into_iter()
            .map(|(meta, _)| meta.id)
            .collect();
        assert_eq!(ids, vec!["mysql", "nacos", "pip"]);
    }

    #[test]
    fn swapped_orders_moves_within_pinned_group_only() {
        let entries = registry();
        let state = ModulePrefsState {
            modules: vec![
                ModulePref {
                    id: "pip".into(),
                    visible: true,
                    pinned: false,
                    order: 10,
                },
                ModulePref {
                    id: "nacos".into(),
                    visible: true,
                    pinned: false,
                    order: 20,
                },
                ModulePref {
                    id: "mysql".into(),
                    visible: true,
                    pinned: false,
                    order: 30,
                },
            ],
        };
        let orders = swapped_orders(&state, &entries, "nacos", -1).expect("swap within group");
        assert_eq!(orders[0], ("nacos".to_string(), 10));
        assert_eq!(orders[1], ("pip".to_string(), 20));
        assert_eq!(orders[2], ("mysql".to_string(), 30));

        // 越界不允许。
        assert!(swapped_orders(&state, &entries, "pip", -1).is_none());
        assert!(swapped_orders(&state, &entries, "mysql", 1).is_none());

        // 跨置顶分组移动不允许。
        let mut pinned = state;
        pinned
            .modules
            .iter_mut()
            .find(|p| p.id == "mysql")
            .unwrap()
            .pinned = true;
        assert!(swapped_orders(&pinned, &entries, "mysql", -1).is_none());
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
