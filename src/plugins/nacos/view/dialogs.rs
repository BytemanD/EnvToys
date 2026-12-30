//! Nacos 视图弹窗：删除实例确认。
//!
//! 方法挂在 [`super::NacosPanel`] 上，只负责弹窗内容与确认回调。

use super::*;

impl NacosPanel {
    /// 查看指定实例的 WinSW stdout / stderr 尾部日志。
    pub(crate) fn open_service_log(
        &self,
        service_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(instance) = self.instances.iter().find(|i| i.service_id == service_id) else {
            return;
        };
        crate::app::service_log_dialog::open_service_log_dialog(
            "Nacos 服务日志",
            &instance.service_id,
            &instance.install_dir,
            window,
            cx,
        );
    }

    /// 删除实例确认弹窗：确认后才卸载服务并删除本地目录。
    pub(crate) fn open_delete_dialog(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending.is_some() {
            return;
        }
        let Some(instance) = self.instances.get(idx).cloned() else {
            return;
        };
        if self
            .row_action
            .as_ref()
            .is_some_and(|(id, _)| id == &instance.service_id)
        {
            return;
        }
        let weak = cx.weak_entity();
        let service_id = instance.service_id.clone();
        let install_dir = instance.install_dir.clone();
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let weak_c = weak.clone();
            let service_id_content = service_id.clone();
            let service_id_confirm = service_id.clone();
            let install_dir_content = install_dir.clone();
            dialog
                .title("确认删除实例")
                .width(px(460.))
                .content(move |content, _window, cx| {
                    content.gap(px(SPACE_3))
                        .child(
                            div()
                                .px(px(SPACE_3))
                                .py(px(SPACE_2))
                                .rounded(px(RADIUS_SM))
                                .bg(cx.theme().danger.opacity(0.10))
                                .border_1()
                                .border_color(cx.theme().danger.opacity(0.25))
                                .child(muted(format!(
                                    "将卸载服务 {service_id_content} 并删除本地部署目录，此操作不可恢复。"
                                )).color(cx.theme().danger)),
                        )
                        .child(muted(install_dir_content.clone()))
                })
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.outline().label("取消")))
                        .child(DialogAction::new().child(
                            Button::new("nacos-delete-confirm")
                                .danger()
                                .label("删除")
                                .on_click(move |_event, window, cx| {
                                    if let Some(this) = weak_c.upgrade() {
                                        this.update(cx, |this, cx| {
                                            // 弹窗期间列表可能已刷新，按服务 id 重新定位目标行。
                                            if let Some(pos) = this
                                                .instances
                                                .iter()
                                                .position(|i| i.service_id == service_id_confirm)
                                            {
                                                this.delete_instance(pos, window, cx);
                                            }
                                        });
                                    }
                                    window.close_dialog(cx);
                                }),
                        )),
                )
        });
    }
}
