//! Pip 视图确认弹窗：升级包与卸载包前的二次确认。

use super::*;

use crate::components::design::{RADIUS_SM, SPACE_2, SPACE_3, TEXT_SM};

impl PipPanel {
    /// 升级当前选中的包前弹出确认框。
    pub(super) fn open_upgrade_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(idx) = self.selected_package else {
            self.set_status("请先选择要升级的包", StatusTone::Info);
            cx.notify();
            return;
        };
        self.open_upgrade_dialog_at(window, idx, cx);
    }

    /// 按行索引打开升级确认框：供 DataTable 行按钮与工具栏共用。
    pub(crate) fn open_upgrade_dialog_at(
        &mut self,
        window: &mut Window,
        idx: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(env) = self.current_env().cloned() else {
            self.set_status("请先选择环境", StatusTone::Info);
            cx.notify();
            return;
        };
        let Some(pkg) = self.packages.get(idx).cloned() else {
            return;
        };
        let latest = pkg.latest_version.clone().unwrap_or_else(|| "最新".into());
        let name = pkg.name.clone();
        let current = pkg.version.clone();
        let env_name = env.name.clone();

        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let weak_confirm = weak.clone();
            let env_confirm = env.clone();
            let pkg_confirm = pkg.clone();
            let name_content = name.clone();
            let current_content = current.clone();
            let latest_content = latest.clone();
            let env_name_content = env_name.clone();
            dialog
                .title("确认升级包")
                .width(px(440.))
                .content(move |body, _window, cx| {
                    body.gap(px(SPACE_3))
                        .child(
                            div()
                                .px(px(SPACE_3))
                                .py(px(SPACE_2))
                                .rounded(px(RADIUS_SM))
                                .bg(cx.theme().accent.opacity(0.10))
                                .border_1()
                                .border_color(cx.theme().accent.opacity(0.25))
                                .text_size(px(TEXT_SM))
                                .text_color(cx.theme().foreground)
                                .child(format!(
                                    "将把 {name_content} 从 {current_content} 升级到 {latest_content}。"
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_SM))
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("环境：{env_name_content}")),
                        )
                })
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.outline().label("取消")))
                        .child(DialogAction::new().child(
                            Button::new("pip-upgrade-confirm")
                                .primary()
                                .label("升级")
                                .on_click(move |_event, window, cx| {
                                    if let Some(this) = weak_confirm.upgrade() {
                                        this.update(cx, |this, cx| {
                                            this.upgrade_package(
                                                &env_confirm.python_path,
                                                &env_confirm.manager,
                                                &pkg_confirm,
                                                cx,
                                            );
                                        });
                                    }
                                    window.close_dialog(cx);
                                }),
                        )),
                )
        });
    }

    /// 卸载当前选中的包前弹出确认框。
    pub(super) fn open_uninstall_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pkg) = self
            .selected_package
            .and_then(|idx| self.packages.get(idx))
            .cloned()
        else {
            self.set_status("请先选择要卸载的包", StatusTone::Info);
            cx.notify();
            return;
        };
        let Some(env) = self.current_env().cloned() else {
            self.set_status("请先选择环境", StatusTone::Info);
            cx.notify();
            return;
        };
        let name = pkg.name.clone();
        let version = pkg.version.clone();
        let env_name = env.name.clone();

        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let weak_confirm = weak.clone();
            let env_confirm = env.clone();
            let name_confirm = name.clone();
            let name_content = name.clone();
            let version_content = version.clone();
            let env_name_content = env_name.clone();
            dialog
                .title("确认卸载包")
                .width(px(440.))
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
                                    "将卸载包 {name_content}（{version_content}），此操作不可恢复。"
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_SM))
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("环境：{env_name_content}")),
                        )
                })
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.outline().label("取消")))
                        .child(DialogAction::new().child(
                            Button::new("pip-uninstall-confirm")
                                .danger()
                                .label("卸载")
                                .on_click(move |_event, window, cx| {
                                    if let Some(this) = weak_confirm.upgrade() {
                                        this.update(cx, |this, cx| {
                                            this.uninstall_package_confirm(
                                                env_confirm.clone(),
                                                name_confirm.clone(),
                                                cx,
                                            );
                                        });
                                    }
                                    window.close_dialog(cx);
                                }),
                        )),
                )
        });
    }
}
