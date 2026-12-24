//! Pip 视图渲染：页头、环境选择、包表格与状态栏。

use gpui_kit::component::{Sizable, StyledExt as _};

use crate::components::design::{
    EmptyState, ListSkeleton, SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_LG, TEXT_SM, TEXT_XS,
    TopProgress,
};

use super::*;

impl Render for PipPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("pip-panel")
            .size_full()
            .flex_col()
            .overflow_hidden()
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p(px(SPACE_4))
                    .gap(px(SPACE_3))
                    .child(self.render_header(cx))
                    .child(self.render_env_bar(cx))
                    .child(self.render_package_pane(cx)),
            )
            .child(self.render_status_bar(cx))
    }
}

impl PipPanel {
    /// 页头：模块标题、说明与全局操作。
    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_2))
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(TEXT_LG))
                            .font_medium()
                            .child("Python 环境"),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_SM))
                            .text_color(cx.theme().muted_foreground)
                            .child("uv 优先 · 环境与已安装包管理"),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(SPACE_1))
                    .items_center()
                    .child(
                        Button::new("refresh-envs")
                            .ghost()
                            .icon(icons::icon_refresh())
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_envs(cx))),
                    )
                    .child(
                        Button::new("import-env")
                            .ghost()
                            .small()
                            .label("导入虚拟环境")
                            .on_click(cx.listener(|this, _, _, cx| this.import_environment(cx))),
                    )
                    .child(
                        Button::new("config-env")
                            .ghost()
                            .small()
                            .label("配置")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_config_dialog(window, cx)
                            })),
                    )
                    .child(
                        Button::new("cache-env")
                            .ghost()
                            .small()
                            .label("缓存")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_cache_dialog(window, cx)
                            })),
                    )
                    .child(
                        Button::new("info-env")
                            .ghost()
                            .small()
                            .label("环境信息")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_env_info_dialog(window, cx)
                            })),
                    )
                    .child(
                        Button::new("remove-env")
                            .danger()
                            .small()
                            .label("移除")
                            .disabled(self.selected_env.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.remove_selected(cx))),
                    ),
            )
            .into_any_element()
    }

    /// 环境选择行：当前环境下拉。
    fn render_env_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .items_center()
            .gap(px(SPACE_2))
            .child(
                div()
                    .text_size(px(TEXT_SM))
                    .text_color(cx.theme().muted_foreground)
                    .child("当前环境"),
            )
            .child(self.render_env_selector(cx))
            .into_any_element()
    }

    /// 环境下拉：替换旧的左侧环境列表。
    fn render_env_selector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.current_env();
        let label = current
            .map(|env| env.name.clone())
            .unwrap_or_else(|| "选择 Python 环境".to_string());

        let trigger = Button::new("env-selector")
            .primary()
            .min_w(px(240.))
            .label(label)
            .disabled(self.envs.is_empty())
            .dropdown_caret(true);

        let items: Vec<(usize, PythonEnvironment)> =
            self.envs.iter().cloned().enumerate().collect();
        let weak = cx.weak_entity();
        trigger.dropdown_menu(move |menu, _window, _cx| {
            let mut menu = menu.min_w(px(240.)).max_w(px(360.));
            for (idx, env) in items.iter().cloned() {
                let checked = weak
                    .upgrade()
                    .map(|e| e.read(_cx).selected_env == Some(idx))
                    .unwrap_or(false);
                let env_clone = env.clone();
                let weak = weak.clone();
                menu = menu.item(
                    PopupMenuItem::new(env_clone.name.clone())
                        .checked(checked)
                        .on_click(move |_event, window, cx| {
                            if let Some(this) = weak.upgrade() {
                                this.update(cx, |this, cx| this.select_env(idx, cx));
                            }
                            let _ = window;
                        }),
                );
            }
            menu
        })
    }

    /// 包列表操作台：在表头命令行与底部状态栏之间占满剩余高度，列表内部滚动。
    fn render_package_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .gap(px(SPACE_2))
            .child(self.render_command_bar(cx))
            .child(self.render_package_table(cx))
    }

    fn render_command_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap(px(SPACE_2))
            .items_center()
            .child(
                div().flex_1().child(
                    Input::new(&self.query_input)
                        .aria_label("搜索已安装包"),
                ),
            )
            .child(
                Button::new("install-pkg")
                    .primary()
                    .label("安装")
                    .disabled(self.selected_env.is_none() || self.installing.is_some())
                    .when(self.installing.is_some(), |this| {
                        this.child(Spinner::new().xsmall())
                    })
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open_install_dialog(window, cx)),
                    ),
            )
            .child(
                Button::new("upgrade-pkg")
                    .ghost()
                    .label("升级")
                    .disabled(self.selected_package.is_none() || self.upgrading.is_some())
                    .when(self.upgrading.is_some(), |this| {
                        this.child(Spinner::new().xsmall())
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_upgrade_dialog(window, cx);
                    })),
            )
            .child(
                Button::new("uninstall-pkg")
                    .danger()
                    .label("卸载")
                    .disabled(self.selected_package.is_none() || self.installing.is_some())
                    .when(self.installing.is_some(), |this| {
                        this.child(Spinner::new().xsmall())
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_uninstall_dialog(window, cx);
                    })),
            )
    }

    /// 包列表表格：使用 DataTable 渲染，查询过滤由 delegate 的行数据决定。
    fn render_package_table(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.package_query(cx);
        let filtered_empty =
            !query.is_empty() && self.filtered_package_indices(cx).is_empty();
        let mut pane = v_flex()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .relative()
            .gap_0()
            .child(DataTable::new(&self.table_state).stripe(true).bordered(true));

        if self.selected_env.is_none() {
            pane = pane.child(
                EmptyState::new("请先选择 Python 环境")
                    .description("从上方下拉选择已发现环境，或导入虚拟环境")
                    .compact(),
            );
        } else if self.busy && self.packages.is_empty() {
            pane = pane.child(div().p(px(SPACE_3)).child(ListSkeleton::new(5)));
        } else if self.packages.is_empty() {
            pane = pane.child(
                EmptyState::new("该环境没有已安装的包")
                    .description("点击「安装」添加包，或切换其他环境")
                    .compact(),
            );
        } else if filtered_empty {
            pane = pane.child(
                EmptyState::new("没有匹配的已安装包")
                    .description(format!("未找到包含「{}」的包，调整关键字后重试", query.trim()))
                    .compact(),
            );
        }
        // 重新扫描时保留旧列表，只在顶部扫一条细进度条。
        if self.busy && !self.packages.is_empty() {
            pane = pane.child(TopProgress);
        }
        pane
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let status_color = match self.status_tone {
            StatusTone::Error => cx.theme().danger,
            StatusTone::Success => cx.theme().success,
            StatusTone::Working => cx.theme().accent,
            StatusTone::Info => cx.theme().muted_foreground,
        };
        div().h(px(30.)).flex_shrink_0().child(
            StatusBar::new()
                .size_full()
                .left(
                    h_flex()
                        .items_center()
                        .gap(px(SPACE_2))
                        .when(
                            self.upgrading.is_some() || self.installing.is_some(),
                            |this| this.child(Spinner::new().xsmall()),
                        )
                        .child(
                            div()
                                .w(px(6.))
                                .h(px(6.))
                                .rounded_full()
                                .bg(status_color),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_SM))
                                .text_color(status_color)
                                .child(self.status.clone()),
                        ),
                )
                .right(
                    h_flex()
                        .gap(px(SPACE_2))
                        .text_size(px(TEXT_XS))
                        .text_color(cx.theme().muted_foreground)
                        .child(div().child(format!("环境 {}", self.envs.len())))
                        .child(div().child(format!("包 {}", self.packages.len()))),
                ),
        )
    }
}
