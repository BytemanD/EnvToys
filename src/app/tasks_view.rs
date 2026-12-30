//! 任务浮层的内容视图：订阅任务中心，运行中的任务每秒刷新一次耗时。
//!
//! 作为独立 Entity 挂在弹窗里，这样弹窗内容会跟着任务中心的变化重绘，
//! 而不需要把弹窗关掉重开才看到进度。

use std::collections::HashSet;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::collapsible::Collapsible;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable, h_flex, tag::Tag, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, ElementId, Entity, SharedString, Window, div, percentage, px};

use crate::components::design::{self, RADIUS_MD, SPACE_2, SPACE_3, StatusBadge};
use crate::components::typography::{body, caption};
use crate::core::task_center::{TaskCenter, TaskState, format_elapsed};

/// 任务列表：运行中在前，终态附结果说明。
pub(crate) struct TasksView {
    tasks: Entity<TaskCenter>,
    running_only: bool,
    /// 已展开详情（错误信息）的任务 id，按需展开避免长错误把列表撑到一屏只剩一两条。
    expanded: HashSet<u64>,
}

impl TasksView {
    pub(crate) fn new(tasks: Entity<TaskCenter>, running_only: bool, cx: &mut Context<Self>) -> Self {
        cx.observe(&tasks, |_, _, cx| cx.notify()).detach();

        // 运行中的任务耗时需要自己走字：只要还没结束就每秒唤醒一次。
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_secs(1))
                .await;
            let alive = this.update(cx, |this, cx| {
                if this.tasks.read(cx).running_count() > 0 {
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        })
        .detach();

        Self {
            tasks,
            running_only,
            expanded: HashSet::new(),
        }
    }
}

impl Render for TasksView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshots: Vec<_> = self
            .tasks
            .read(cx)
            .snapshots()
            .into_iter()
            .filter(|task| !self.running_only || task.state.is_running())
            .collect();
        let view_id = if self.running_only {
            "running-tasks-view"
        } else {
            "all-tasks-view"
        };
        if snapshots.is_empty() {
            let empty = if self.running_only {
                "暂无运行中的任务"
            } else {
                "暂无任务"
            };
            return v_flex()
                .id(view_id)
                .child(caption(empty).color(cx.theme().muted_foreground));
        }

        v_flex().id(view_id).gap(px(SPACE_2)).children(
            snapshots
                .into_iter()
                .map(|task| {
                    let id = task.id;
                    let state = task.state;
                    let (color, running) = match state {
                        TaskState::Running => (cx.theme().accent, true),
                        TaskState::Done => (cx.theme().success, false),
                        TaskState::Failed => (cx.theme().danger, false),
                    };
                    // 状态色只走描边：运行中强调、失败警示，其余用常规卡片描边，
                    // 整卡染色会让一屏多条任务糊成一片。
                    let border = match state {
                        TaskState::Running => cx.theme().accent.alpha(0.35),
                        TaskState::Failed => cx.theme().danger.alpha(0.35),
                        TaskState::Done => design::card_border(cx),
                    };
                    // 只有带结果说明的任务才可折叠展开；没有说明的任务保持单行，不给一个点了没反应的箭头。
                    let has_message = !task.message.is_empty();
                    let is_open = self.expanded.contains(&id);

                    v_flex()
                        // 多条任务会同时出现「进行中」、相同耗时等重复文本；
                        // 用任务 id 隔离各行内部 Label 的 a11y 节点，避免重复 id 崩溃。
                        .id(ElementId::Name(SharedString::from(format!(
                            "task-row:{}:{}",
                            if self.running_only { "running" } else { "all" },
                            id
                        ))))
                        .w_full()
                        .gap(px(SPACE_2))
                        .p(px(SPACE_3))
                        .rounded(px(RADIUS_MD))
                        .bg(cx.theme().group_box)
                        .border_1()
                        .border_color(border)
                        .when(has_message, |this| {
                            // 整卡可点：展开/收起错误详情，与箭头联动。
                            this.on_click(cx.listener(move |this, _event, _window, cx| {
                                if this.expanded.contains(&id) {
                                    this.expanded.remove(&id);
                                } else {
                                    this.expanded.insert(id);
                                }
                                cx.notify();
                            }))
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap(px(SPACE_2))
                                .child(
                                    Tag::secondary()
                                        .small()
                                        .child(div().child(task.module.clone())),
                                )
                                // 标题占满剩余宽度，可换行，长标题不再被裁掉。
                                .child(body(task.title.clone()).color(color).flex_1().min_w_0())
                                .child(
                                    caption(format_elapsed(task.elapsed))
                                        .tabular()
                                        .color(cx.theme().muted_foreground),
                                )
                                .child(
                                    div().flex_shrink_0().child(
                                        StatusBadge::new(state.label(), color).spinner(running),
                                    ),
                                )
                                .when(has_message, |this| {
                                    this.child(
                                        Icon::new(IconName::ChevronDown)
                                            .xsmall()
                                            .flex_none()
                                            .text_color(cx.theme().muted_foreground)
                                            .rotate(percentage(if is_open { 0.5 } else { 0. })),
                                    )
                                }),
                        )
                        .when(has_message, |this| {
                            this.child(
                                Collapsible::new()
                                    .open(is_open)
                                    .motion_id(ElementId::Name(SharedString::from(format!(
                                        "task-detail:{id}"
                                    ))))
                                    .content(
                                        caption(task.message.clone())
                                            .color(cx.theme().muted_foreground)
                                            .px(px(SPACE_2))
                                            .border_l_2()
                                            .border_color(cx.theme().border),
                                    ),
                            )
                        })
                })
                .collect::<Vec<_>>(),
        )
    }
}
