//! 「在线安装」弹窗：在弹窗内搜索 skills.sh、浏览结果并安装到全局 `.agents/skills`。
//!
//! 该视图自成实体，弹窗内容只是它的宿主，因此搜索进度、结果与安装状态都能独立刷新。

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable, button::{Button, ButtonVariants as _}, h_flex,
    spinner::Spinner, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, Subscription, WeakEntity, Window, div, px};

use crate::components::design::{EmptyState, ListSkeleton, RADIUS_SM, SPACE_1, SPACE_2, SPACE_3, StatusTone, TopProgress};
use crate::components::typography::{caption, muted};
use crate::core::operation_log;
use crate::plugins::agent_skill::feed;
use crate::plugins::agent_skill::models::SkillSearchItem;
use crate::plugins::agent_skill::service::AgentSkillService;
use crate::plugins::agent_skill::table::{OnlineTableDelegate, folder_name, install_key};
use crate::plugins::agent_skill::view::AgentSkillPanel;

pub(crate) struct SkillSearchView {
    panel: WeakEntity<AgentSkillPanel>,
    search_input: Entity<InputState>,
    _search_events: Subscription,
    table_state: Entity<TableState<OnlineTableDelegate>>,
    rows: Vec<SkillSearchItem>,
    installed: Vec<String>,
    pending: Option<String>,
    loading: bool,
    error: Option<String>,
    searched: bool,
    status: String,
    status_tone: StatusTone,
}

impl SkillSearchView {
    /// `installed` 由调用方在面板更新上下文里传入：此处不能反读面板实体，
    /// 否则会在面板 `update` 期间触发 gpui 的 double lease panic。
    pub fn new(
        panel: WeakEntity<AgentSkillPanel>,
        installed: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx
            .new(|cx| InputState::new(window, cx).placeholder("搜索 skill，如 rust / logo / pdf"));
        let view_entity = cx.entity();
        let table_state = cx.new(|cx| {
            TableState::new(OnlineTableDelegate::new(view_entity.downgrade()), window, cx)
                .row_selectable(false)
        });
        let _search_events = cx.subscribe_in(
            &search_input,
            window,
            |this, _input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.search(cx);
                }
            },
        );

        Self {
            panel,
            search_input,
            _search_events,
            table_state,
            rows: Vec::new(),
            installed,
            pending: None,
            loading: false,
            error: None,
            searched: false,
            status: "输入关键词后按回车，从 skills.sh 搜索在线 Skill".into(),
            status_tone: StatusTone::Info,
        }
    }

    pub(crate) fn rows(&self) -> Vec<SkillSearchItem> {
        self.rows.clone()
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.pending.is_some() || self.loading
    }

    pub(crate) fn pending_key(&self) -> Option<String> {
        self.pending.clone()
    }

    pub(crate) fn is_installed(&self, folder: &str) -> bool {
        self.installed
            .iter()
            .any(|name| name.eq_ignore_ascii_case(folder))
    }

    fn set_status(&mut self, text: impl Into<String>, tone: StatusTone) {
        self.status = text.into();
        self.status_tone = tone;
    }

    fn refresh_table(&mut self, cx: &mut Context<Self>) {
        let _ = self.table_state.update(cx, |table, cx| table.refresh(cx));
    }

    /// 执行搜索：空关键词时不发请求，只提示输入。
    pub(crate) fn search(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let query = self.search_input.read(cx).text().to_string();
        let query = query.trim().to_string();
        if query.is_empty() {
            self.set_status("请输入关键词后再搜索", StatusTone::Warning);
            cx.notify();
            return;
        }
        self.loading = true;
        self.error = None;
        self.set_status(format!("正在搜索「{query}」..."), StatusTone::Working);
        cx.notify();

        let task_query = query.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { feed::search_catalog(&task_query, false) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(skills) => {
                        let count = skills.len();
                        this.rows = skills;
                        this.searched = true;
                        this.set_status(format!("「{query}」共 {count} 个结果"), StatusTone::Info);
                    }
                    Err(err) => {
                        this.rows.clear();
                        this.searched = true;
                        this.error = Some(err.clone());
                        this.set_status(format!("搜索失败：{err}"), StatusTone::Error);
                    }
                }
                this.refresh_table(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// 清空输入与结果。
    pub(crate) fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.rows.clear();
        self.searched = false;
        self.error = None;
        self.set_status("输入关键词后按回车，从 skills.sh 搜索在线 Skill", StatusTone::Info);
        self.refresh_table(cx);
        cx.notify();
    }

    /// 安装在线结果；成功后同步面板的已安装列表。
    pub(crate) fn install(&mut self, item: SkillSearchItem, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        let folder = folder_name(&item);
        if self.is_installed(&folder) {
            self.set_status(format!("{folder} 已安装，未执行覆盖"), StatusTone::Info);
            cx.notify();
            return;
        }
        self.pending = Some(install_key(&item));
        self.set_status(
            format!("正在安装 {folder}（来源 {}）...", item.source),
            StatusTone::Working,
        );
        cx.notify();

        let panel = self.panel.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { AgentSkillService::default().install(&item) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                match result {
                    Ok(installed) => {
                        operation_log::record_success(
                            "Agent Skill",
                            "安装",
                            &installed.name,
                            &format!(
                                "从 {} 安装到 {}",
                                installed.source.as_deref().unwrap_or(""),
                                installed.path.display()
                            ),
                        );
                        this.installed.push(installed.folder.clone());
                        this.set_status(
                            format!("已安装 {} → {}", installed.name, installed.path.display()),
                            StatusTone::Success,
                        );
                        if let Some(panel) = panel.upgrade() {
                            let _ = panel.update(cx, |panel, cx| panel.reload_installed(cx));
                        }
                    }
                    Err(err) => {
                        operation_log::record_failure(
                            "Agent Skill",
                            "安装",
                            &folder,
                            &format!("安装 {folder} 失败：{err}"),
                            &err,
                        );
                        this.set_status(format!("安装 {folder} 失败：{err}"), StatusTone::Error);
                    }
                }
                this.refresh_table(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.is_busy();
        h_flex()
            .items_center()
            .gap(px(SPACE_2))
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.search_input)
                        .aria_label("搜索在线 Skill")
                        .w_full(),
                ),
            )
            .child(
                Button::new("skill-online-search")
                    .primary()
                    .small()
                    .label(if self.loading { "搜索中" } else { "搜索" })
                    .disabled(busy)
                    .when(self.loading, |b| b.child(Spinner::new().xsmall()))
                    .on_click(cx.listener(|this, _, _, cx| this.search(cx))),
            )
            .child(
                Button::new("skill-online-clear")
                    .ghost()
                    .small()
                    .label("清空")
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.clear(window, cx))),
            )
            .into_any_element()
    }

    fn render_results(&self, cx: &mut Context<Self>) -> AnyElement {
        let banner = self.error.as_ref().map(|err| {
            div()
                .px(px(SPACE_3))
                .py(px(SPACE_2))
                .rounded(px(RADIUS_SM))
                .bg(cx.theme().danger.opacity(0.10))
                .border_1()
                .border_color(cx.theme().danger.opacity(0.25))
                .child(muted(err.clone()).color(cx.theme().danger))
                .into_any_element()
        });

        let content: AnyElement = if self.loading && self.rows.is_empty() {
            div().py(px(SPACE_3)).child(ListSkeleton::new(4)).into_any_element()
        } else if self.rows.is_empty() {
            if self.searched {
                EmptyState::new("没有匹配的在线 Skill")
                    .description("换个关键词再试，或到 skills.sh 上确认名称。")
                    .compact()
                    .into_any_element()
            } else {
                EmptyState::new("输入关键词开始搜索")
                    .description("结果只做展示，点「安装」后才会写入全局 .agents/skills。")
                    .compact()
                    .into_any_element()
            }
        } else {
            div()
                .h(px(340.))
                .relative()
                .child(DataTable::new(&self.table_state).stripe(true).bordered(true))
                .when(self.loading, |this| this.child(TopProgress))
                .into_any_element()
        };

        v_flex()
            .gap(px(SPACE_2))
            .when_some(banner, |this, banner| this.child(banner))
            .child(content)
            .into_any_element()
    }

    fn render_status(&self, cx: &mut Context<Self>) -> AnyElement {
        let tone = match self.status_tone {
            StatusTone::Success => cx.theme().success,
            StatusTone::Warning => cx.theme().warning,
            StatusTone::Error => cx.theme().danger,
            _ => cx.theme().muted_foreground,
        };
        let busy = self.is_busy();
        h_flex()
            .items_center()
            .gap(px(SPACE_1))
            .child(
                caption(self.status.clone())
                    .color(tone)
                    .min_w_0()
                    .truncate(),
            )
            .when(busy, |this| this.child(Spinner::new().xsmall()))
            .into_any_element()
    }
}

impl Render for SkillSearchView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w_full()
            .gap(px(SPACE_2))
            .child(self.render_toolbar(cx))
            .child(self.render_results(cx))
            .child(self.render_status(cx))
    }
}
