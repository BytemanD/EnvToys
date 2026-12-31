//! 任务浮层的内容视图：订阅任务中心，运行中的任务每秒刷新一次耗时。
//!
//! 作为独立 Entity 挂在弹窗里，这样弹窗内容会跟着任务中心的变化重绘，
//! 而不需要把弹窗关掉重开才看到进度。

use std::collections::HashSet;
use std::time::Duration;

use gpui_kit::component::accordion::Accordion;
use gpui_kit::component::{ActiveTheme as _, Sizable, h_flex, tag::Tag, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, SharedString, Window, div, px};

use crate::components::design::{self, RADIUS_MD, SPACE_2, StatusBadge};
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
        let running_only = self.running_only;
        let view_id = if running_only {
            "running-tasks-view"
        } else {
            "all-tasks-view"
        };
        if snapshots.is_empty() {
            let empty = if running_only {
                "暂无运行中的任务"
            } else {
                "暂无任务"
            };
            return v_flex()
                .id(view_id)
                .child(caption(empty).color(cx.theme().muted_foreground))
                .into_any_element();
        }

        // 展开态由手风琴回报的下标回写：Accordion 自身不存展开状态，展开与否完全按 props 渲染。
        let task_ids: Vec<u64> = snapshots.iter().map(|task| task.id).collect();
        let on_toggle = cx.listener(move |this, open: &[usize], _window, cx| {
            this.expanded = open
                .iter()
                .filter_map(|ix| task_ids.get(*ix).copied())
                .collect();
            cx.notify();
        });

        let group_box = cx.theme().group_box;
        let accent = cx.theme().accent;
        let success = cx.theme().success;
        let danger = cx.theme().danger;
        let muted = cx.theme().muted_foreground;
        let normal_border = design::card_border(cx);
        let detail_border = cx.theme().border;
        let expanded = self.expanded.clone();

        let mut accordion = Accordion::new(view_id)
            .multiple(true)
            .on_toggle_click(on_toggle);

        for task in snapshots {
            let id = task.id;
            let state = task.state;
            let (color, running) = match state {
                TaskState::Running => (accent, true),
                TaskState::Done => (success, false),
                TaskState::Failed => (danger, false),
            };
            // 状态色只走描边：运行中强调、失败警示，其余用常规卡片描边，
            // 整卡染色会让一屏多条任务糊成一片。
            let border = match state {
                TaskState::Running => accent.alpha(0.35),
                TaskState::Failed => danger.alpha(0.35),
                TaskState::Done => normal_border,
            };
            // 只有带结果说明的任务才可展开；没有说明的任务保持单行，不给一个点了没反应的箭头。
            let has_message = !task.message.is_empty();
            let is_open = expanded.contains(&id);
            let message = task.message.clone();
            let title = task.title.clone();
            let module = task.module.clone();
            // 同一条任务会出现在「运行中」与「全部任务」两个浮层里，行 id 要带上视图作用域。
            let row_id = SharedString::from(format!(
                "task-row:{}:{}",
                if running_only { "running" } else { "all" },
                id
            ));
            let elapsed = caption(format_elapsed(task.elapsed))
                .tabular()
                .color(muted);

            accordion = accordion.item(move |item| {
                let item = item
                    // 多条任务会同时出现「进行中」、相同耗时等重复文本；
                    // 用任务 id 隔离标题行内部 Label 的 a11y 节点，避免重复 id 崩溃。
                    .title(
                        h_flex()
                            .id(row_id)
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap(px(SPACE_2))
                            .child(Tag::secondary().small().child(div().child(module)))
                            // 标题占满剩余宽度，可换行，长标题不再被裁掉。
                            .child(body(title).color(color).flex_1().min_w_0())
                            .child(elapsed)
                            .child(
                                div().flex_shrink_0().child(
                                    StatusBadge::new(state.label(), color).spinner(running),
                                ),
                            ),
                    )
                    .open(is_open)
                    .disabled(!has_message)
                    .w_full()
                    .mb(px(SPACE_2))
                    .rounded(px(RADIUS_MD))
                    .bg(group_box)
                    .border_1()
                    .border_color(border);
                if has_message {
                    item.child(
                        caption(message)
                            .color(muted)
                            .px(px(SPACE_2))
                            .border_l_2()
                            .border_color(detail_border),
                    )
                } else {
                    item
                }
            });
        }

        // 外面套一层按内容高度收缩的容器：Accordion 自身是 size_full，直接放进定高的
        // 滚动区会被拉满，导致两条任务各占半屏。
        v_flex().w_full().child(accordion).into_any_element()
    }
}
