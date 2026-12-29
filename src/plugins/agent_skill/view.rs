//! Agent Skill 模块界面层：面板只管理本机已安装 skill，在线搜索与安装走弹窗。
//!
//! 网络与文件操作全部在后台执行器里完成，UI 线程只维护状态与表格缓存。

mod detail;
mod render;
pub(crate) mod search;

use gpui_kit::component::table::TableState;
use gpui_kit::component::WindowExt as _;
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Window, px};

use crate::components::design::StatusTone;
use crate::core::{operation_log, paths};
use crate::plugins::agent_skill::models::InstalledSkill;
use crate::plugins::agent_skill::service::AgentSkillService;
use crate::plugins::agent_skill::table::InstalledTableDelegate;

pub struct AgentSkillPanel {
    installed: Vec<InstalledSkill>,
    table_state: Entity<TableState<InstalledTableDelegate>>,
    pending: Option<String>,
    error: Option<String>,
    status: String,
    status_tone: StatusTone,
}

impl AgentSkillPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let installed = AgentSkillService::default().list_installed().unwrap_or_else(|err| {
            tracing::warn!(error = %err, "agent_skill: 扫描已安装 skill 失败");
            Vec::new()
        });
        let panel_entity = cx.entity();
        let table_state = cx.new(|cx| {
            TableState::new(
                InstalledTableDelegate::new(panel_entity.downgrade()),
                window,
                cx,
            )
            .row_selectable(false)
        });

        Self {
            installed,
            table_state,
            pending: None,
            error: None,
            status: "就绪 · 已扫描全局 .agents/skills · 在线安装在弹窗内完成".into(),
            status_tone: StatusTone::Info,
        }
    }

    pub(super) fn set_status(&mut self, text: impl Into<String>, tone: StatusTone) {
        self.status = text.into();
        self.status_tone = tone;
    }

    /// 表格读取的已安装行。
    pub(super) fn installed_rows(&self) -> Vec<InstalledSkill> {
        self.installed.clone()
    }

    pub(super) fn is_busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn has_error(&self) -> bool {
        self.error.is_some()
    }

    pub(super) fn status_text(&self) -> (&str, StatusTone) {
        (&self.status, self.status_tone)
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
        self.set_status("正在重新扫描全局 .agents/skills ...", StatusTone::Working);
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
                        this.set_status(format!("已扫描到 {count} 个已安装 Skill"), StatusTone::Info);
                    }
                    Err(err) => {
                        this.error = Some(err.clone());
                        this.set_status(format!("扫描失败：{err}"), StatusTone::Error);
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
        // 已安装目录名在面板上下文里取快照：弹窗视图不能反读正在更新的面板实体。
        let installed = self
            .installed
            .iter()
            .map(|skill| skill.folder.clone())
            .collect::<Vec<_>>();
        let panel = cx.weak_entity();
        let view = cx.new(|cx| search::SkillSearchView::new(panel, installed, window, cx));
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let view = view.clone();
            dialog
                .title("在线安装 Skill")
                .width(px(760.))
                .content(move |body, _window, _cx| body.child(view.clone()))
        });
    }

    /// 卸载确认后执行的实际删除。
    pub(crate) fn uninstall_confirm(&mut self, folder: &str, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let folder = folder.to_string();
        self.pending = Some(format!("uninstall:{folder}"));
        self.set_status(format!("正在卸载 {folder} ..."), StatusTone::Working);
        cx.notify();

        let task_folder = folder.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { AgentSkillService::default().uninstall(&task_folder) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                match result {
                    Ok(name) => {
                        operation_log::record_success(
                            "Agent Skill",
                            "卸载",
                            &name,
                            &format!("已删除全局目录 {folder}"),
                        );
                        this.set_status(format!("已卸载 {name}（{folder}）"), StatusTone::Success);
                    }
                    Err(err) => {
                        operation_log::record_failure(
                            "Agent Skill",
                            "卸载",
                            &folder,
                            &format!("卸载 {folder} 失败：{err}"),
                            &err,
                        );
                        this.set_status(format!("卸载 {folder} 失败：{err}"), StatusTone::Error);
                    }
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
