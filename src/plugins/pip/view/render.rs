//! Pip 视图渲染：操作栏、环境选择与包表格。

use gpui_kit::component::Sizable;

use crate::components::design::{EmptyState, ListSkeleton, SPACE_2, SPACE_3, TopProgress, panel_toolbar};
use crate::components::{Panel, StatisticCard};

use super::*;

impl Render for PipPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        Panel::new("pip-panel", "Python 环境", "uv 优先 · 环境与已安装包管理")
            .stat(
                StatisticCard::new("环境", self.envs.len().to_string())
                    .unit("个")
                    .compact(),
            )
            .stat(
                StatisticCard::new("包", self.packages.len().to_string())
                    .unit("个")
                    .compact(),
            )
            .toolbar(self.render_tool(cx))
            .content(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(SPACE_3))
                    .child(self.render_package_pane(cx)),
            )
    }
}

impl PipPanel {

    /// 操作栏：导入虚拟环境、配置、缓存、环境信息与移除入口。
    fn render_tool(&self, cx: &mut Context<Self>) -> AnyElement {
        panel_toolbar("pip-toolbar", cx)
            .content(label("当前环境"))
            .content(self.render_env_selector(cx))
            .content(div().flex_1())
            .child(
                Button::new("refresh-envs")
                    .ghost()
                    .icon(icons::icon_refresh())
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_envs(cx))),
            )
            .child(
                Button::new("import-env")
                    .ghost()
                    .label("导入虚拟环境")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.import_environment(window, cx)
                    })),
            )
            .child(
                Button::new("config-env")
                    .ghost()
                    .label("配置")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_config_dialog(window, cx)
                    })),
            )
            .child(
                Button::new("cache-env")
                    .ghost()
                    .label("缓存")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_cache_dialog(window, cx)
                    })),
            )
            .child(
                Button::new("info-env")
                    .ghost()
                    .label("环境信息")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_env_info_dialog(window, cx)
                    })),
            )
            .child(
                Button::new("remove-env")
                    .warning()
                    .label("移除")
                    .disabled(self.selected_env.is_none())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.remove_selected(window, cx)
                    })),
            )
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
            !query.is_empty() && self.cached_filtered_indices(cx).is_empty();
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
                    .description("从上方下拉选择已发现环境，或导入一个虚拟环境。")
                    .action(
                        Button::new("pip-empty-import-env")
                            .primary()
                            .icon(icons::icon_plus())
                            .label("导入环境")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.import_environment(window, cx)
                            })),
                    )
                    .compact(),
            );
        } else if self.busy && self.packages.is_empty() {
            pane = pane.child(div().p(px(SPACE_3)).child(ListSkeleton::new(5)));
        } else if self.packages.is_empty() {
            pane = pane.child(
                EmptyState::new("该环境没有已安装的包")
                    .description("安装一个包，或切换到其他环境。")
                    .action(
                        Button::new("pip-empty-install")
                            .primary()
                            .icon(icons::icon_plus())
                            .label("安装包")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_install_dialog(window, cx)
                            })),
                    )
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

}
