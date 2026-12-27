//! 输入编辑的防抖落盘：短时间连续输入只保留最后一次写入，写库放到后台执行器，
//! 避免每次按键都同步写 SQLite 或阻塞 UI 线程。

use std::time::Duration;

use gpui_kit::Context;

/// 宿主面板嵌入此状态，配合 [`schedule_debounced_save`] 使用。
#[derive(Default)]
pub struct DebouncedSave {
    generation: u64,
}

impl DebouncedSave {
    fn bump(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    fn is_current(&self, generation: u64) -> bool {
        self.generation == generation
    }
}

pub trait DebouncedSaveHost {
    fn debounced_save(&self) -> &DebouncedSave;
}

/// 延迟 `delay` 后取一次配置快照并在后台线程持久化；期间若再次调用则取消前一次。
pub fn schedule_debounced_save<T, S>(
    saver: &mut DebouncedSave,
    cx: &mut Context<T>,
    delay: Duration,
    snapshot: impl Fn(&T) -> S + Send + Sync + 'static,
    persist: impl Fn(S) + Send + Sync + 'static,
) where
    T: DebouncedSaveHost + 'static,
    S: Send + 'static,
{
    let generation = saver.bump();
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(delay).await;
        let Ok(Some(value)) = this.update(cx, |this, _| {
            this.debounced_save()
                .is_current(generation)
                .then(|| snapshot(this))
        }) else {
            return;
        };
        cx.background_executor()
            .spawn(async move { persist(value) })
            .await;
    })
    .detach();
}
