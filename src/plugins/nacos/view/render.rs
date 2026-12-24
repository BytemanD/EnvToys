//! Nacos 视图渲染：页头、命令栏、鉴权配置、实例表与状态栏。

use super::*;

impl Render for NacosPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("nacos-panel")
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
                    .child(self.render_command_bar(cx))
                    .child(self.render_auth_group(cx))
                    .child(self.render_instance_pane(cx)),
            )
            .child(self.render_status_bar(cx))
    }
}

impl NacosPanel {
    /// 页头：模块标题、说明与刷新入口。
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
                            .child("Nacos"),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_SM))
                            .text_color(cx.theme().muted_foreground)
                            .child("离线 zip 部署 · WinSW 服务管理 · 多版本共存"),
                    ),
            )
            .child(
                Button::new("refresh-nacos")
                    .ghost()
                    .icon(icons::icon_refresh())
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .into_any_element()
    }

    /// 命令栏：选择离线包 + 部署。
    fn render_command_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let picked_label = self
            .picked_zip
            .as_ref()
            .and_then(|path| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "选择 nacos zip 离线包".to_string());

        h_flex()
            .gap(px(SPACE_2))
            .items_center()
            .child(
                Button::new("pick-zip")
                    .outline()
                    .icon(icons::icon_folder())
                    .label(picked_label)
                    .on_click(cx.listener(|this, _, _, cx| this.pick_zip(cx))),
            )
            .child(
                Button::new("deploy-nacos")
                    .primary()
                    .label("部署")
                    .disabled(self.pending.is_some() || self.picked_zip.is_none())
                    .when(self.pending.as_deref() == Some("__deploy__"), |this| {
                        this.child(Spinner::new().xsmall())
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.deploy(cx))),
            )
            .into_any_element()
    }

    /// 鉴权配置区块：模块内维护身份 key / value 与令牌密钥，改动即落库。
    fn render_auth_group(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .flex_shrink_0()
            .gap(px(SPACE_1))
            .child(
                div()
                    .text_size(px(TEXT_XS))
                    .text_color(cx.theme().muted_foreground)
                    .child("鉴权配置（写入部署目录 conf/application.properties）"),
            )
            .child(auth_field("身份 Key", &self.auth_key_input))
            .child(auth_field("身份 Value", &self.auth_value_input))
            .child(auth_field("令牌密钥", &self.auth_secret_input))
            .into_any_element()
    }

    /// 实例列表：版本、服务 id、状态、目录与生命周期操作（DataTable）。
    fn render_instance_pane(&self, _cx: &mut Context<Self>) -> AnyElement {
        // 首次加载尚无数据时用骨架屏；已有数据时保留旧行，只在顶部扫一条细进度条。
        if self.busy && self.instances.is_empty() {
            return v_flex()
                .flex_1()
                .min_h_0()
                .p(px(SPACE_3))
                .child(ListSkeleton::new(5))
                .into_any_element();
        }
        v_flex()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .relative()
            .gap_0()
            .child(
                DataTable::new(&self.table_state)
                .stripe(true)
                .bordered(true),
            )
            .when(self.instances.is_empty(), |this| {
                this.child(
                    EmptyState::new("尚未部署 Nacos 实例")
                        .description("选择 nacos-server zip 离线包后点击「部署」")
                        .compact(),
                )
            })
            .when(self.busy, |this| this.child(TopProgress))
            .into_any_element()
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let status_color = match self.status_tone {
            StatusTone::Error => cx.theme().danger,
            StatusTone::Success => cx.theme().success,
            StatusTone::Working => cx.theme().accent,
            StatusTone::Warning => cx.theme().warning,
            StatusTone::Info => cx.theme().muted_foreground,
        };
        div()
            .h(px(30.))
            .flex_shrink_0()
            .child(
                StatusBar::new()
                    .size_full()
                    .left(
                        h_flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .when(
                                self.busy || self.pending.is_some() || self.row_action.is_some(),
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
                            .child(div().child(format!("实例 {}", self.instances.len()))),
                    ),
            )
            .into_any_element()
    }
}

/// 鉴权输入行：固定宽度标签 + 标准输入框。
fn auth_field(label: &str, state: &Entity<InputState>) -> AnyElement {
    h_flex()
        .gap(px(SPACE_2))
        .items_center()
        .child(
            div()
                .w(px(110.))
                .text_size(px(TEXT_SM))
                .child(label.to_string()),
        )
        .child(div().flex_1().child(Input::new(state)))
        .into_any_element()
}
