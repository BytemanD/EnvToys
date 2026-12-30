//! 「在线安装」弹窗：在弹窗内搜索 skills.sh、浏览结果并安装到全局 `.agents/skills`。
//!
//! 该视图自成实体，弹窗内容只是它的宿主，因此搜索进度、结果与安装状态都能独立刷新。

use std::collections::BTreeSet;

use gpui_kit::component::input::{AnyInputState, Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable, Sizable, WindowExt as _, button::{Button, ButtonVariants as _}, h_flex,
    spinner::Spinner, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, Subscription, WeakEntity, Window, div, px};

use crate::components::design::{EmptyState, ListSkeleton, RADIUS_SM, SPACE_2, SPACE_3, StatusTone, TopProgress};
use crate::components::typography::{caption, muted};
use crate::core::task_center::TaskCenter;
use crate::core::operation_log;
use crate::plugins::agent_skill::feed;
use crate::plugins::agent_skill::models::{InstalledSkill, SkillSearchItem, install_target};
use crate::plugins::agent_skill::service::AgentSkillService;
use crate::plugins::agent_skill::table::{OnlineTableDelegate, install_key};
use crate::plugins::agent_skill::view::{AgentSkillPanel, skill_task_key};

pub(crate) struct SkillSearchView {
    panel: WeakEntity<AgentSkillPanel>,
    tasks: Entity<TaskCenter>,
    search_input: Entity<InputState>,
    _search_events: Subscription,
    table_state: Entity<TableState<OnlineTableDelegate>>,
    rows: Vec<SkillSearchItem>,
    installed: Vec<InstalledSkill>,
    pending: BTreeSet<String>,
    loading: bool,
    error: Option<String>,
    searched: bool,
}

impl SkillSearchView {
    /// `installed` 由调用方在面板更新上下文里传入：此处不能反读面板实体，
    /// 否则会在面板 `update` 期间触发 gpui 的 double lease panic。
    pub fn new(
        panel: WeakEntity<AgentSkillPanel>,
        tasks: Entity<TaskCenter>,
        installed: Vec<InstalledSkill>,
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
        // 打开即聚焦搜索框：Enter 才能直接触发搜索，而不是落到底层弹窗上。
        let focus = AnyInputState::Input(search_input.clone()).focus_handle(cx);
        window.focus(&focus, cx);

        Self {
            panel,
            tasks,
            search_input,
            _search_events,
            table_state,
            rows: Vec::new(),
            installed,
            pending: BTreeSet::new(),
            loading: false,
            error: None,
            searched: false,
        }
    }

    pub(crate) fn rows(&self) -> Vec<SkillSearchItem> {
        self.rows.clone()
    }

    pub(crate) fn is_installing(&self, item: &SkillSearchItem, cx: &gpui_kit::App) -> bool {
        self.pending.contains(&install_key(item))
            || self
                .tasks
                .read(cx)
                .has_active(&skill_task_key(&install_target(item, &self.installed)))
    }

    /// 已安装判定按「目标目录 + 来源」比对：同名 skill 来自不同仓库时，
    /// 装其中一个不会把另一个也标成已安装。
    pub(crate) fn is_installed(&self, item: &SkillSearchItem) -> bool {
        let target = install_target(item, &self.installed);
        self.installed.iter().any(|skill| {
            skill.folder.eq_ignore_ascii_case(&target)
                && skill
                    .source
                    .as_deref()
                    .is_some_and(|source| source.eq_ignore_ascii_case(&item.source))
        })
    }

    fn refresh_table(&mut self, cx: &mut Context<Self>) {
        let _ = self.table_state.update(cx, |table, cx| table.refresh(cx));
    }

    /// 同步提示回写：作为稳定摘要展示，直到下一次操作改写。
    fn report_status(
        panel: &WeakEntity<AgentSkillPanel>,
        text: impl Into<String>,
        tone: StatusTone,
        cx: &mut gpui_kit::App,
    ) {
        if let Some(panel) = panel.upgrade() {
            let text = text.into();
            let _ = panel.update(cx, |panel, cx| {
                panel.set_status(text, tone);
                cx.notify();
            });
        }
    }

    /// 安装活动开始：回写面板进入忙碌态。
    fn report_activity(
        panel: &WeakEntity<AgentSkillPanel>,
        text: impl Into<String>,
        cx: &mut gpui_kit::App,
    ) {
        if let Some(panel) = panel.upgrade() {
            let text = text.into();
            let _ = panel.update(cx, |panel, cx| {
                panel.begin_activity(text);
                cx.notify();
            });
        }
    }

    /// 安装终态回写：成功回到稳定摘要，失败把错误固化为摘要；结果另由 Notification 弹出。
    fn report_result(
        panel: &WeakEntity<AgentSkillPanel>,
        text: impl Into<String>,
        ok: bool,
        cx: &mut gpui_kit::App,
    ) {
        if let Some(panel) = panel.upgrade() {
            let text = text.into();
            let _ = panel.update(cx, |panel, cx| {
                if ok {
                    panel.settle();
                } else {
                    panel.settle_to(text, StatusTone::Error);
                }
                cx.notify();
            });
        }
    }

    /// 执行搜索：空关键词不请求网络。
    pub(crate) fn search(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let query = self.search_input.read(cx).text().to_string();
        let query = query.trim().to_string();
        if query.is_empty() {
            return;
        }
        self.loading = true;
        self.error = None;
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
                        // 结果按安装量从高到低排，最常用的排在最前面。
                        let mut skills = skills;
                        skills.sort_by(|a, b| b.installs.cmp(&a.installs));
                        this.rows = skills;
                        this.searched = true;
                    }
                    Err(err) => {
                        this.rows.clear();
                        this.searched = true;
                        this.error = Some(err);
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
        self.refresh_table(cx);
        cx.notify();
    }

    /// 安装在线结果：按 Skill 加锁，不同 Skill 可并行；终态回写面板并进入任务中心。
    pub(crate) fn install(&mut self, item: SkillSearchItem, window: &mut Window, cx: &mut Context<Self>) {
        // 目录被别的来源占用时会换成 `<目录>-<owner>`，任务键、标题与提示都用这个目标名。
        let folder = install_target(&item, &self.installed);
        let pending_key = install_key(&item);
        let key = skill_task_key(&folder);
        if self.is_installed(&item) {
            Self::report_status(
                &self.panel,
                format!("{folder} 已安装，未覆盖"),
                StatusTone::Info,
                cx,
            );
            return;
        }
        if self.pending.contains(&pending_key) || self.tasks.read(cx).has_active(&key) {
            Self::report_status(
                &self.panel,
                format!("{folder} 已有任务在进行中"),
                StatusTone::Warning,
                cx,
            );
            return;
        }

        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start("Agent Skill", format!("安装 {folder}"), key, cx)
        });
        self.pending.insert(pending_key.clone());
        Self::report_activity(
            &self.panel,
            format!("正在安装 {folder}（来源 {}）...", item.source),
            cx,
        );
        cx.notify();

        let panel = self.panel.clone();
        let tasks = self.tasks.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { AgentSkillService::default().install(&item) })
                .await;
            let outcome = match &result {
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
                    format!("已安装 {}", installed.name)
                }
                Err(err) => {
                    operation_log::record_failure(
                        "Agent Skill",
                        "安装",
                        &folder,
                        &format!("安装 {folder} 失败：{err}"),
                        err,
                    );
                    format!("安装 {folder} 失败：{err}")
                }
            };
            let ok = result.is_ok();
            tasks.update(cx, |tasks, cx| {
                if ok {
                    tasks.succeed(task_id, outcome.clone(), cx);
                } else {
                    tasks.fail(task_id, outcome.clone(), cx);
                }
            });
            let _ = cx.update(|window, cx| {
                window.push_notification(
                    if ok {
                        Notification::success(outcome.clone())
                    } else {
                        Notification::error(outcome.clone())
                    },
                    cx,
                );
                // 弹窗可能已经关闭：面板状态与列表刷新不能依赖搜索视图仍然存活。
                Self::report_result(&panel, outcome, ok, cx);
                if ok {
                    if let Some(panel) = panel.upgrade() {
                        let _ = panel.update(cx, |panel, cx| panel.reload_installed(cx));
                    }
                }
            });
            let _ = this.update(cx, |this, cx| {
                this.pending.remove(&pending_key);
                if let Ok(installed) = result {
                    this.installed.push(installed);
                }
                this.refresh_table(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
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
                    .disabled(self.loading)
                    .when(self.loading, |b| b.child(Spinner::new().xsmall()))
                    .on_click(cx.listener(|this, _, _, cx| this.search(cx))),
            )
            .child(
                Button::new("skill-online-clear")
                    .ghost()
                    .small()
                    .label("清空")
                    .disabled(self.loading)
                    .on_click(cx.listener(|this, _, window, cx| this.clear(window, cx))),
            )
            .children(self.render_count(cx))
            .into_any_element()
    }

    /// 结果条数：作为信息展示贴在工具栏右侧，不承担状态提示。
    fn render_count(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        (self.searched && !self.loading).then(|| {
            caption(format!("{} 个结果", self.rows.len()))
                .color(cx.theme().muted_foreground)
                .into_any_element()
        })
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
                    .description("安装后写入全局 .agents/skills 目录。")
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

}

impl Render for SkillSearchView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w_full()
            .gap(px(SPACE_2))
            .child(self.render_toolbar(cx))
            .child(self.render_results(cx))
    }
}
