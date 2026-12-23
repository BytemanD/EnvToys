//! MySQL 视图弹窗：在线下载部署确认与删除确认。
//!
//! 方法挂在 [`super::MysqlPanel`] 上，只负责弹窗内容与确认回调。

use super::*;

impl MysqlPanel {
    /// 在线下载并部署确认弹窗：确认后才开始下载 zip 并走部署流程。
    pub(crate) fn open_online_deploy_dialog(
        &mut self,
        version: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending.is_some() {
            return;
        }
        self.cfg = MysqlConfig::load();
        let port = self.cfg.default_port;
        let name = feed::archive_name(&version);
        let has_checksum = self.checksums.contains_key(&name);
        let weak = cx.weak_entity();
        let version_for_factory = version.clone();
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let weak_c = weak.clone();
            let version_content = version_for_factory.clone();
            let version_confirm = version_for_factory.clone();
            let name_content = name.clone();
            dialog
                .title("确认下载并部署")
                .width(px(460.))
                .content(move |body, _window, cx| {
                    body.gap(px(SPACE_3))
                        .child(
                            div()
                                .text_size(px(TEXT_BASE))
                                .child(format!("将下载 MySQL {version_content} 并部署为本地服务：")),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_SM))
                                .text_color(cx.theme().muted_foreground)
                                .child(format!(
                                    "· 文件：{name_content}\n· 端口：{port}（多版本共存须互不相同）\n· 来源：官方 CDN / 国内镜像，失败自动回退\n· 校验：{}",
                                    if has_checksum {
                                        "SHA-256 校验（可用）"
                                    } else {
                                        "无 SHA-256 清单，仅校验归档体积与包内容"
                                    }
                                )),
                        )
                        .child(
                            div()
                                .px(px(SPACE_3))
                                .py(px(SPACE_2))
                                .rounded(px(RADIUS_SM))
                                .bg(cx.theme().warning.opacity(0.10))
                                .border_1()
                                .border_color(cx.theme().warning.opacity(0.25))
                                .text_size(px(TEXT_SM))
                                .text_color(cx.theme().warning)
                                .child("部署会初始化 data 目录（root 初始空密码）并注册 WinSW 服务。"),
                        )
                })
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.outline().label("取消")))
                        .child(DialogAction::new().child(
                            Button::new("mysql-online-deploy-confirm")
                                .primary()
                                .label("下载并部署")
                                .on_click(move |_event, window, cx| {
                                    if let Some(this) = weak_c.upgrade() {
                                        this.update(cx, |this, cx| {
                                            this.deploy_online(version_confirm.clone(), cx);
                                        });
                                    }
                                    window.close_dialog(cx);
                                }),
                        )),
                )
        });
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
                .content(move |body, _window, cx| {
                    body.gap(px(SPACE_3))
                        .child(
                            div()
                                .px(px(SPACE_3))
                                .py(px(SPACE_2))
                                .rounded(px(RADIUS_SM))
                                .bg(cx.theme().danger.opacity(0.10))
                                .border_1()
                                .border_color(cx.theme().danger.opacity(0.25))
                                .text_size(px(TEXT_SM))
                                .text_color(cx.theme().danger)
                                .child(format!(
                                    "将卸载服务 {service_id_content} 并删除本地部署目录（含 data 数据），此操作不可恢复。"
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_SM))
                                .text_color(cx.theme().muted_foreground)
                                .child(install_dir_content.clone()),
                        )
                })
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.outline().label("取消")))
                        .child(DialogAction::new().child(
                            Button::new("mysql-delete-confirm")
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
                                                this.delete_instance(pos, cx);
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
