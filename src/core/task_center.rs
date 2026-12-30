//! 应用级后台任务中心：所有模块的耗时操作在此登记。
//!
//! 设计取向（参考 VSCode / Zed）：状态与事件分离——模块面板只展示由数据派生的摘要，
//! 运行中的任务由全局状态栏汇总、任务浮层展开，终态由调用方发 Notification。
//! 任务登记在应用级实体上，因此面板被销毁或切走后任务照常完成，回来仍能查到结果。

use std::time::{Duration, Instant};

use gpui_kit::component::notification::Notification;
use gpui_kit::component::WindowExt as _;
use gpui_kit::{AsyncWindowContext, Context, Entity, SharedString};

/// 终态记录保留条数，超出后丢弃最旧的（更早的归档在操作历史里）。
const KEEP_FINISHED: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskState {
    Running,
    Done,
    Failed,
}

impl TaskState {
    pub fn is_running(self) -> bool {
        matches!(self, Self::Running)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "进行中",
            Self::Done => "已完成",
            Self::Failed => "失败",
        }
    }
}

/// 供界面读取的任务快照：只读、可克隆，不暴露内部记录。
#[derive(Clone, Debug)]
pub struct TaskSnapshot {
    pub id: u64,
    pub module: SharedString,
    pub title: SharedString,
    /// 资源键（如 `skill:<folder>`）：同键任务互斥，用来防止「安装中卸载」这类冲突。
    pub key: String,
    pub state: TaskState,
    pub message: String,
    pub elapsed: Duration,
    finished_at: Option<Instant>,
}

struct TaskRecord {
    id: u64,
    module: SharedString,
    title: SharedString,
    key: String,
    state: TaskState,
    message: String,
    started: Instant,
    finished: Option<Instant>,
}

/// 任务中心：一个应用只有一个实例，由工作台持有并向下传给各模块面板。
#[derive(Default)]
pub struct TaskCenter {
    next_id: u64,
    records: Vec<TaskRecord>,
}

impl TaskCenter {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Self::default()
    }
    /// 登记一个刚开始的耗时任务，返回任务 id，用于后续收尾。
    pub fn start(
        &mut self,
        module: impl Into<SharedString>,
        title: impl Into<SharedString>,
        key: impl Into<String>,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.start_record(module, title, key);
        cx.notify();
        id
    }

    /// 标记任务成功结束。
    pub fn succeed(&mut self, id: u64, message: impl Into<String>, cx: &mut Context<Self>) {
        self.finish_record(id, TaskState::Done, message.into());
        cx.notify();
    }

    /// 标记任务失败结束。
    pub fn fail(&mut self, id: u64, message: impl Into<String>, cx: &mut Context<Self>) {
        self.finish_record(id, TaskState::Failed, message.into());
        cx.notify();
    }

    // 以下两个方法不依赖 gpui 上下文，便于单测覆盖状态机。

    fn start_record(
        &mut self,
        module: impl Into<SharedString>,
        title: impl Into<SharedString>,
        key: impl Into<String>,
    ) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.records.push(TaskRecord {
            id,
            module: module.into(),
            title: title.into(),
            key: key.into(),
            state: TaskState::Running,
            message: String::new(),
            started: Instant::now(),
            finished: None,
        });
        self.prune();
        id
    }

    fn finish_record(&mut self, id: u64, state: TaskState, message: String) {
        if let Some(record) = self.records.iter_mut().find(|record| record.id == id) {
            record.state = state;
            record.message = message;
            record.finished = Some(Instant::now());
        }
        self.prune();
    }

    /// 该资源键上是否已有运行中的任务（安装 / 卸载共用一个键即可互斥）。
    pub fn has_active(&self, key: &str) -> bool {
        self.records
            .iter()
            .any(|record| record.state.is_running() && record.key == key)
    }

    pub fn running_count(&self) -> usize {
        self.records
            .iter()
            .filter(|record| record.state.is_running())
            .count()
    }

    /// 丢弃已结束的记录；运行中的永远保留。
    pub fn clear_finished(&mut self, cx: &mut Context<Self>) {
        self.clear_finished_records();
        cx.notify();
    }

    /// 丢弃已结束的记录；运行中的永远保留。
    fn clear_finished_records(&mut self) {
        self.records.retain(|record| record.state.is_running());
    }

    /// 任务快照：运行中在前，其余按最近结束倒序。
    pub fn snapshots(&self) -> Vec<TaskSnapshot> {
        let now = Instant::now();
        let mut list: Vec<TaskSnapshot> = self
            .records
            .iter()
            .map(|record| TaskSnapshot {
                id: record.id,
                module: record.module.clone(),
                title: record.title.clone(),
                key: record.key.clone(),
                state: record.state,
                message: record.message.clone(),
                elapsed: record.finished.unwrap_or(now).duration_since(record.started),
                finished_at: record.finished,
            })
            .collect();
        list.sort_by(|a, b| {
            b.state
                .is_running()
                .cmp(&a.state.is_running())
                .then(b.finished_at.cmp(&a.finished_at))
        });
        list
    }

    fn prune(&mut self) {
        let finished = self.records.iter().filter(|r| !r.state.is_running()).count();
        if finished <= KEEP_FINISHED {
            return;
        }
        let mut excess = finished - KEEP_FINISHED;
        // records 按登记顺序追加，最早的终态在最前面，从头丢即可。
        self.records.retain(|record| {
            if excess > 0 && !record.state.is_running() {
                excess -= 1;
                false
            } else {
                true
            }
        });
    }
}

/// 把耗时格式化成人读的形式：`12s` / `1m 20s` / `1h 05m`。
pub fn format_elapsed(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m {:02}s", secs / 60, secs % 60),
        _ => format!("{}h {:02}m", secs / 3600, secs % 3600 / 60),
    }
}

/// 任务终态统一收尾：更新任务中心并发桌面通知。
///
/// 各模块的异步操作在结束时调用它，避免在散落的终态里各自写 `succeed/fail + push_notification`。
/// 成功与失败都弹通知；状态栏是否回稳定摘要由调用方按「成功 settle / 失败固化」另行处理。
pub fn finish_task(
    tasks: &Entity<TaskCenter>,
    id: u64,
    ok: bool,
    message: impl Into<String>,
    cx: &mut AsyncWindowContext,
) {
    let message = message.into();
    tasks.update(cx, |tasks, cx| {
        if ok {
            tasks.succeed(id, message.clone(), cx);
        } else {
            tasks.fail(id, message.clone(), cx);
        }
    });
    let _ = cx.update(|window, cx| {
        window.push_notification(
            if ok {
                Notification::success(message)
            } else {
                Notification::error(message)
            },
            cx,
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(center: &mut TaskCenter, title: &str, key: &str) -> u64 {
        center.start_record("Agent Skill", title.to_string(), key.to_string())
    }

    #[test]
    fn running_task_only_blocks_its_own_key() {
        let mut center = TaskCenter::default();
        let id = start(&mut center, "安装 demo", "skill:demo");

        assert!(center.has_active("skill:demo"));
        assert!(!center.has_active("skill:other"));
        assert_eq!(center.running_count(), 1);

        center.finish_record(id, TaskState::Done, "ok".to_string());
        assert!(!center.has_active("skill:demo"));
        assert_eq!(center.running_count(), 0);
    }

    #[test]
    fn snapshots_put_running_before_finished() {
        let mut center = TaskCenter::default();
        let done = start(&mut center, "安装 a", "skill:a");
        center.finish_record(done, TaskState::Done, "ok".to_string());
        start(&mut center, "安装 b", "skill:b");

        let states: Vec<TaskState> = center.snapshots().iter().map(|s| s.state).collect();
        assert_eq!(states, vec![TaskState::Running, TaskState::Done]);
    }

    #[test]
    fn finished_records_are_capped_to_newest() {
        let mut center = TaskCenter::default();
        for index in 0..KEEP_FINISHED + 5 {
            let id = start(&mut center, &format!("t{index}"), &format!("k{index}"));
            center.finish_record(id, TaskState::Done, String::new());
        }

        let snapshots = center.snapshots();
        assert_eq!(snapshots.len(), KEEP_FINISHED);
        // 丢的是最早那几条，最新的仍在。
        assert!(snapshots.iter().all(|s| s.title != SharedString::from("t0")));
        let newest = SharedString::from(format!("t{}", KEEP_FINISHED + 4));
        assert!(snapshots.iter().any(|s| s.title == newest));
    }

    #[test]
    fn clearing_finished_keeps_running() {
        let mut center = TaskCenter::default();
        let done = start(&mut center, "安装 a", "skill:a");
        center.finish_record(done, TaskState::Failed, "boom".to_string());
        start(&mut center, "安装 b", "skill:b");

        center.clear_finished_records();
        let snapshots = center.snapshots();
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0].title, SharedString::from("安装 b"));
    }

    #[test]
    fn elapsed_formatting_is_compact() {
        assert_eq!(format_elapsed(Duration::from_secs(0)), "0s");
        assert_eq!(format_elapsed(Duration::from_secs(12)), "12s");
        assert_eq!(format_elapsed(Duration::from_secs(80)), "1m 20s");
        assert_eq!(format_elapsed(Duration::from_secs(3900)), "1h 05m");
    }
}
