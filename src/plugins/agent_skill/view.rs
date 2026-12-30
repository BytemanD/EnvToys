//! Agent Skill 模块界面层：面板只管理本机已安装 skill，在线搜索与安装走弹窗。
//!
//! 网络与文件操作全部在后台执行器里完成，UI 线程只维护状态与表格缓存。

mod detail;
mod render;
pub(crate) mod search;

use gpui_kit::component::notification::Notification;
use gpui_kit::component::table::TableState;
use gpui_kit::component::WindowExt as _;
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Window, px};

use crate::components::design::StatusTone;
use crate::components::ModuleStatus;
use crate::core::task_center::TaskCenter;
use crate::core::{operation_log, paths};
use crate::plugins::agent_skill::models::InstalledSkill;
use crate::plugins::agent_skill::service::AgentSkillService;
use crate::plugins::agent_skill::table::InstalledTableDelegate;

pub struct AgentSkillPanel {
    /// 应用级任务中心：安装/卸载登记在这里，供全局状态栏与任务浮层读取。
    tasks: Entity<TaskCenter>,
    installed: Vec<InstalledSkill>,
    table_state: Entity<TableState<InstalledTableDelegate>>,
    pending: Option<String>,
    error: Option<String>,
    status: ModuleStatus,
}

impl AgentSkillPanel {
    pub fn new(tasks: Entity<TaskCenter>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let service = AgentSkillService::default();
        // 首次进入模块时清一次异常退出留下的中转/回收目录。
        service.cleanup_stale();
        let installed = service.list_installed().unwrap_or_else(|err| {
            tracing::warn!(error = %err, "agent_skill: 扫描已安装 skill 失败");
            Vec::new()
        });
        let panel_entity = cx.entity();
        // 任务变化会影响行内按钮的可用状态，面板跟着任务中心刷新。
        cx.observe(&tasks, |this, _, cx| {
            this.refresh_table(cx);
            cx.notify();
        })
        .detach();
        let table_state = cx.new(|cx| {
            TableState::new(
                InstalledTableDelegate::new(panel_entity.downgrade()),
                window,
                cx,
            )
            .row_selectable(false)
        });

        let installed_count = installed.len();
        let mut status = ModuleStatus::idle();
        status.summarize(
            format!("就绪 · 已安装 {installed_count} 个 Skill"),
            StatusTone::Info,
        );
        Self {
            tasks,
            installed,
            table_state,
            pending: None,
            error: None,
            status,
        }
    }

    pub(super) fn set_status(&mut self, text: impl Into<String>, tone: StatusTone) {
        self.status.summarize(text, tone);
    }

    /// 开始一个进行中的活动（如安装/卸载）；底栏进入忙碌态。
    pub(super) fn begin_activity(&mut self, text: impl Into<String>) {
        self.status.begin(text);
    }

    /// 结束活动并回写稳定摘要（任务终态的一步收尾）。
    pub(super) fn settle_to(&mut self, text: impl Into<String>, tone: StatusTone) {
        self.status.settle_to(text, tone);
    }

    /// 结束活动，回到稳定摘要（任务成功时，结果由 Notification 表达）。
    pub(super) fn settle(&mut self) {
        self.status.settle();
    }

    /// 表格读取的已安装行。
    pub(super) fn installed_rows(&self) -> Vec<InstalledSkill> {
        self.installed.clone()
    }

    /// 该 skill 上是否有占用它的任务（安装与卸载共用 `skill:<folder>` 键，天然互斥）。
    pub(super) fn is_row_busy(&self, folder: &str, cx: &gpui_kit::App) -> bool {
        self.pending.is_some() || self.tasks.read(cx).has_active(&skill_task_key(folder))
    }

    pub(super) fn has_error(&self) -> bool {
        self.error.is_some()
    }

    pub(crate) fn status_snapshot(&self) -> (String, StatusTone, bool) {
        (
            self.status.text().to_string(),
            self.status.tone(),
            self.status.busy() || self.pending.is_some(),
        )
    }

    fn refresh_table(&mut self, cx: &mut Context<Self>) {
        let _ = self.table_state.update(cx, |table, cx| table.refresh(cx));
    }

    /// 后台重新扫描本机目录；完成后刷新表格。
    pub(crate) fn reload_installed(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async { AgentSkillService::default().list_installed() })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(list) => {
                        this.installed = list;
                        this.error = None;
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "agent_skill: 刷新已安装列表失败");
                        this.error = Some(err);
                    }
                }
                this.refresh_table(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// 后台定时对账：只刷新本机目录，不改写状态栏或重复联网。
    pub(crate) fn refresh_current(&mut self, cx: &mut Context<Self>) {
        if self.pending.is_none() {
            self.reload_installed(cx);
        }
    }

    /// 手动刷新：重扫本机目录并更新状态栏。
    pub(crate) fn refresh_manual(&mut self, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.begin_activity("正在重新扫描全局 .agents/skills ...");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async { AgentSkillService::default().list_installed() })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(list) => {
                        let count = list.len();
                        this.installed = list;
                        this.error = None;
                        this.settle_to(format!("已扫描到 {count} 个已安装 Skill"), StatusTone::Info);
                    }
                    Err(err) => {
                        this.error = Some(err.clone());
                        this.settle_to(format!("扫描失败：{err}"), StatusTone::Error);
                    }
                }
                this.refresh_table(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// 打开「在线安装」弹窗：搜索、浏览与安装都在弹窗内完成。
    pub(crate) fn open_search_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 已安装列表在面板上下文里取快照：弹窗视图不能反读正在更新的面板实体。
        // 传完整条目而不只是目录名——同名 skill 来自不同仓库时要按来源区分。
        let installed = self.installed.clone();
        let panel = cx.weak_entity();
        let tasks = self.tasks.clone();
        let view = cx.new(|cx| search::SkillSearchView::new(panel, tasks, installed, window, cx));
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let view = view.clone();
            let view_enter = view.clone();
            dialog
                .title("在线安装 Skill")
                .width(px(760.))
                // 弹窗默认把 Enter 绑定为「确认并关闭」：这里改成执行搜索并返回
                // false，Enter 不再关闭弹窗；搜索本身对重复触发是幂等的。
                .on_ok(move |_, _, cx| {
                    let _ = view_enter.update(cx, |view, cx| view.search(cx));
                    false
                })
                .content(move |body, _window, _cx| body.child(view.clone()))
        });
    }

    /// 卸载确认后执行的实际删除。
    pub(crate) fn uninstall_confirm(
        &mut self,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = skill_task_key(folder);
        // 同一个 skill 上的安装还没结束就删，会撞上正在写入的目录。
        if self.tasks.read(cx).has_active(&key) {
            self.set_status(
                format!("{folder} 正在安装，完成后再卸载"),
                StatusTone::Warning,
            );
            cx.notify();
            return;
        }
        let folder = folder.to_string();
        let task_id = self.tasks.update(cx, |tasks, cx| {
            tasks.start("Agent Skill", format!("卸载 {folder}"), key, cx)
        });
        self.begin_activity(format!("正在卸载 {folder} ..."));
        cx.notify();

        let task_folder = folder.clone();
        let tasks = self.tasks.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { AgentSkillService::default().uninstall(&task_folder) })
                .await;
            let outcome = match &result {
                Ok(name) => {
                    operation_log::record_success(
                        "Agent Skill",
                        "卸载",
                        name,
                        &format!("已删除全局目录 {folder}"),
                    );
                    format!("已卸载 {name}")
                }
                Err(err) => {
                    operation_log::record_failure(
                        "Agent Skill",
                        "卸载",
                        &folder,
                        &format!("卸载 {folder} 失败：{err}"),
                        err,
                    );
                    format!("卸载 {folder} 失败：{err}")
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
            });
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                // 结果由 Notification 弹出；底栏只在失败时把错误固化为摘要，成功回到稳定态。
                if ok {
                    this.status.settle();
                } else {
                    this.settle_to(outcome, StatusTone::Error);
                }
                this.reload_installed(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// 在文件管理器中打开某个已安装 skill 的目录。
    pub(crate) fn open_folder(&mut self, folder: &str, cx: &mut Context<Self>) {
        match AgentSkillService::skills_root() {
            Ok(root) => {
                let path = root.join(folder);
                match paths::open_in_explorer(&path) {
                    Ok(()) => self.set_status(format!("已打开目录 {}", path.display()), StatusTone::Info),
                    Err(err) => self.set_status(err, StatusTone::Error),
                }
            }
            Err(err) => self.set_status(err, StatusTone::Error),
        }
        cx.notify();
    }

    /// 打开全局 skills 根目录。
    pub(crate) fn open_root(&mut self, cx: &mut Context<Self>) {
        match AgentSkillService::skills_root() {
            Ok(root) => match paths::open_in_explorer(&root) {
                Ok(()) => self.set_status(format!("已打开 {}", root.display()), StatusTone::Info),
                Err(err) => self.set_status(err, StatusTone::Error),
            },
            Err(err) => self.set_status(err, StatusTone::Error),
        }
        cx.notify();
    }
}

impl Render for AgentSkillPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_view(cx)
    }
}

/// 任务中心的资源键：安装与卸载共用，保证同一个 skill 上的两类操作互斥。
pub(super) fn skill_task_key(folder: &str) -> String {
    format!("skill:{folder}")
}
