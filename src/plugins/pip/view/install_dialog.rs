//! Pip 安装弹窗：包名搜索、版本查询、版本选择与确认安装。

use super::*;
use super::form::config_field;

impl PipPanel {
    /// 安装弹窗：重置表单后打开。
    pub(super) fn open_install_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self
            .install_pkg_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.versions.clear();
        self.version_error = None;
        self.selected_version = None;
        self.version_busy = false;

        let weak = cx.weak_entity();
        let pkg_input = self.install_pkg_input.clone();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let weak_c = weak.clone();
            let pkg_c = pkg_input.clone();
            let pkg_f = pkg_c.clone();
            let weak_f = weak.clone();
            dialog
                .title("安装包")
                .width(px(460.))
                .content(move |body, window, cx| {
                    let pkg_input = pkg_c.clone();
                    let snapshot = weak_c.upgrade().map(|entity| entity.read(cx));
                    let versions = snapshot
                        .as_ref()
                        .map(|s| s.versions.clone())
                        .unwrap_or_default();
                    let version_busy = snapshot.as_ref().map(|s| s.version_busy).unwrap_or(false);
                    let version_error = snapshot.as_ref().and_then(|s| s.version_error.clone());
                    let selected = snapshot.as_ref().and_then(|s| s.selected_version.clone());
                    let name_empty = pkg_input.read(cx).value().trim().is_empty();

                    let mut content = body.gap_3().child(config_field("包名".into(), &pkg_input));

                    // 版本查询动作行：查询按钮 + 加载态。
                    let query_weak = weak_c.clone();
                    content = content.child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("query-versions")
                                    .ghost()
                                    // .xsmall()
                                    .label(if version_busy {
                                        "查询中…"
                                    } else {
                                        "查询可用版本"
                                    })
                                    .disabled(name_empty || version_busy)
                                    .on_click(move |_event, window, cx| {
                                        if let Some(this) = query_weak.upgrade() {
                                            this.update(cx, |this, cx| {
                                                this.query_install_versions(window, cx);
                                            });
                                        }
                                    }),
                            )
                            .when(version_busy, |this| this.child(Spinner::new().xsmall())),
                    );

                    if let Some(err) = version_error {
                        content = content.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .child(format!("版本查询不可用：{err}，仍可按包名直接安装")),
                        );
                    } else if version_busy {
                        content = content.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("正在查询版本…"),
                        );
                    } else if !versions.is_empty() {
                        let rows: Vec<AnyElement> = versions
                            .iter()
                            .cloned()
                            .enumerate()
                            .map(|(idx, version)| {
                                let row_weak = weak_c.clone();
                                let selected_row = selected.as_deref() == Some(version.as_str());
                                let label = version.clone();
                                h_flex()
                                    .id(("version-row", idx))
                                    .px_2()
                                    .py_1p5()
                                    .rounded_md()
                                    .when(selected_row, |this| {
                                        this.bg(cx.theme().accent.opacity(0.12))
                                    })
                                    .on_click(move |_event, window, cx| {
                                        if let Some(this) = row_weak.upgrade() {
                                            this.update(cx, |this, cx| {
                                                this.select_version(label.clone(), cx);
                                            });
                                        }
                                        let _ = window;
                                    })
                                    .child(div().text_xs().child(version))
                                    .into_any_element()
                            })
                            .collect();
                        content = content.child(
                            v_flex()
                                .gap_0p5()
                                .h(px(160.))
                                .overflow_y_scrollbar()
                                .children(rows),
                        );
                    }

                    let _ = window;
                    content
                })
                .footer({
                    let snapshot = weak_f.upgrade().map(|entity| entity.read(cx));
                    let busy = snapshot
                        .as_ref()
                        .map(|s| s.installing.is_some())
                        .unwrap_or(false);
                    let name_empty = pkg_f.read(cx).value().trim().is_empty();
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.outline().label("取消")))
                        .child(
                            DialogAction::new().child(
                                Button::new("install-confirm")
                                    .primary()
                                    .label("安装")
                                    .disabled(name_empty || busy)
                                    .on_click(move |_event, window, cx| {
                                        if let Some(this) = weak_f.upgrade() {
                                            this.update(cx, |this, cx| {
                                                this.confirm_install_dialog(window, cx);
                                            });
                                        }
                                        window.close_dialog(cx);
                                    }),
                            ),
                        )
                })
        });
    }

    /// 后台按已配置的 uv 源查询包可用版本，结果回填弹窗。
    pub(super) fn query_install_versions(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let name = self.install_pkg_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.version_error = Some("请先输入包名".to_string());
            cx.notify();
            return;
        }
        if self.version_busy {
            return;
        }
        self.version_busy = true;
        self.version_error = None;
        self.versions.clear();
        self.selected_version = None;
        cx.notify();

        let service = self.package_service.clone();
        cx.spawn(async move |this, cx| {
            let config = UvConfigService::load().unwrap_or_default();
            let index = if config.default_index.is_empty() {
                crate::plugins::pip::package_service::DEFAULT_INDEX.to_string()
            } else {
                config.default_index
            };
            let result = cx
                .background_executor()
                .spawn(async move { service.query_index_versions(&index, &name) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.version_busy = false;
                match result {
                    Ok(versions) => {
                        this.selected_version = versions.first().cloned();
                        this.versions = versions;
                    }
                    Err(err) => this.version_error = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select_version(&mut self, version: String, cx: &mut Context<Self>) {
        self.selected_version = Some(version);
        cx.notify();
    }

    /// 弹窗确认安装：选中版本时拼 `name==version`，否则按裸包名安装。
    fn confirm_install_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.install_pkg_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let spec = match &self.selected_version {
            Some(version) if !version.is_empty() => format!("{name}=={version}"),
            _ => name,
        };
        let Some(env) = self.current_env().cloned() else {
            self.set_status("请先选择一个环境", StatusTone::Info);
            cx.notify();
            return;
        };
        self.install_spec(env, spec, cx);
        let _ = window;
    }
}
