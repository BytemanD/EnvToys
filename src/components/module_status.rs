//! 模块状态栏的统一模型：稳定摘要与进行中活动分离。
//!
//! 各模块原先用单个 `status` 字符串同时承载「稳定摘要」和「单次操作的反馈」，
//! 导致两类问题：异步任务结束后的消息常驻不消失；后台任务运行时被刷新操作覆盖。
//! 这里把它们拆成两个字段，由统一的 `ModuleStatus` 维护。

use crate::components::design::StatusTone;

/// 模块状态：稳定摘要与进行中活动分离。
///
/// - `summary`：稳定摘要，描述模块的持久状态（如「已装 16 个」「共 3 个实例」），
///   任务结束不会被覆盖。
/// - `activity`：进行中的活动提示（如「正在安装 xxx…」），结束即清空回到摘要。
#[derive(Clone, Debug)]
pub struct ModuleStatus {
    summary: String,
    summary_tone: StatusTone,
    activity: Option<String>,
}

impl ModuleStatus {
    /// 空闲态。
    pub fn idle() -> Self {
        Self {
            summary: "空闲".to_string(),
            summary_tone: StatusTone::Info,
            activity: None,
        }
    }

    /// 更新稳定摘要，用于模块持久状态变化或需要用户注意的错误。
    pub fn summarize(&mut self, text: impl Into<String>, tone: StatusTone) {
        self.summary = text.into();
        self.summary_tone = tone;
    }

    /// 开始一个进行中的活动；底栏显示该活动并进入忙碌态。
    pub fn begin(&mut self, text: impl Into<String>) {
        self.activity = Some(text.into());
    }

    /// 结束活动，回到稳定摘要。
    pub fn settle(&mut self) {
        self.activity = None;
    }

    /// 结束活动并同时更新稳定摘要：任务终态的一步收尾。
    pub fn settle_to(&mut self, text: impl Into<String>, tone: StatusTone) {
        self.summary = text.into();
        self.summary_tone = tone;
        self.activity = None;
    }

    /// 底栏展示的文本：活动优先，否则摘要。
    pub fn text(&self) -> &str {
        self.activity.as_deref().unwrap_or(&self.summary)
    }

    /// 底栏语气：活动中为 Working，否则为摘要语气。
    pub fn tone(&self) -> StatusTone {
        if self.activity.is_some() {
            StatusTone::Working
        } else {
            self.summary_tone
        }
    }

    /// 是否处于进行中（有活动）。
    pub fn busy(&self) -> bool {
        self.activity.is_some()
    }
}

impl Default for ModuleStatus {
    fn default() -> Self {
        Self::idle()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_overrides_summary_until_settled() {
        let mut status = ModuleStatus::idle();
        status.summarize("已装 16 个", StatusTone::Info);
        assert_eq!(status.text(), "已装 16 个");
        assert_eq!(status.tone(), StatusTone::Info);
        assert!(!status.busy());

        status.begin("正在安装 xxx");
        assert_eq!(status.text(), "正在安装 xxx");
        assert_eq!(status.tone(), StatusTone::Working);
        assert!(status.busy());

        // 任务结束回到稳定摘要，活动消息不常驻。
        status.settle();
        assert_eq!(status.text(), "已装 16 个");
        assert!(!status.busy());
    }

    #[test]
    fn settle_to_updates_summary_in_one_step() {
        let mut status = ModuleStatus::idle();
        status.begin("正在部署");
        status.settle_to("部署失败：端口被占用", StatusTone::Error);
        assert_eq!(status.text(), "部署失败：端口被占用");
        assert_eq!(status.tone(), StatusTone::Error);
        assert!(!status.busy());
    }
}
