//! 任务浮层的内容视图：订阅任务中心，运行中的任务每秒刷新一次耗时。
//!
//! 作为独立 Entity 挂在弹窗里，这样弹窗内容会跟着任务中心的变化重绘，
//! 而不需要把弹窗关掉重开才看到进度。

use std::time::Duration;

use gpui_kit::component::{
    ActiveTheme as _, Sizable, h_flex, spinner::Spinner, tag::Tag, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{Context, ElementId, Entity, SharedString, Window, div, px};

use crate::components::design::{SPACE_1, SPACE_2};
use crate::components::typography::caption;
use crate::core::task_center::{TaskCenter, TaskState, format_elapsed};

/// 任务列表：运行中在前，终态附结果说明。
pub(crate) struct TasksView {
    tasks: Entity<TaskCenter>,
    running_only: bool,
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

        v_flex()
            .id(view_id)
            .gap(px(SPACE_2)).children(
            snapshots
                .into_iter()
                .map(|task| {
                    let (color, running) = match task.state {
                        TaskState::Running => (cx.theme().foreground, true),
                        TaskState::Done => (cx.theme().success, false),
                        TaskState::Failed => (cx.theme().danger, false),
                    };
                    let message = (!task.message.is_empty()).then(|| {
                        caption(task.message.clone())
                            .color(cx.theme().muted_foreground)
                            .truncate()
                    });

                    v_flex()
                        // 多条任务会同时出现「进行中」、相同耗时等重复文本；
                        // 用任务 id 隔离各行内部 Label 的 a11y 节点，避免重复 id 崩溃。
                        .id(ElementId::Name(SharedString::from(format!(
                            "task-row:{}:{}",
                            if self.running_only { "running" } else { "all" },
                            task.id
                        ))))
                        .gap(px(SPACE_1))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(SPACE_2))
                                .child(
                                    Tag::secondary()
                                        .small()
                                        .child(div().child(task.module.clone())),
                                )
                                .child(caption(task.title.clone()).color(color).truncate())
                                .child(div().flex_1())
                                .when(running, |this| this.child(Spinner::new().xsmall()))
                                .child(
                                    caption(format_elapsed(task.elapsed))
                                        .color(cx.theme().muted_foreground),
                                )
                                .child(caption(task.state.label()).color(color)),
                        )
                        .when_some(message, |this, message| this.child(message))
                })
                .collect::<Vec<_>>(),
        )
    }
}
