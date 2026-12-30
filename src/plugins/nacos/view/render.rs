//! Nacos 视图渲染：操作栏、鉴权配置与实例表。

use crate::components::design::panel_toolbar;
use crate::components::{Panel, StatisticCard};

use super::*;

impl Render for NacosPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        Panel::new("nacos-panel", "Nacos", "离线 zip 部署 · WinSW 服务管理 · 多版本共存")
            .icon(icons::icon_nacos_with_color().size(px(40.)))
            .stat(
                StatisticCard::new("实例", self.instances.len().to_string())
                    .unit("个")
                    .compact(),
            )
            .toolbar(self.render_tool(cx))
            .content(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(SPACE_3))
                    .child(self.render_auth_group(cx))
                    .child(self.render_instance_pane(cx)),
            )
    }
}

impl NacosPanel {

    /// 操作栏：选择离线包、部署与刷新。
    fn render_tool(&self, cx: &mut Context<Self>) -> AnyElement {
        let picked_label = self
            .picked_zip
            .as_ref()
            .and_then(|path| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "选择 nacos zip 离线包".to_string());

        panel_toolbar("nacos-toolbar", cx)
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
                    .on_click(cx.listener(|this, _, window, cx| this.deploy(window, cx))),
            )
            .content(div().flex_1())
            .child(
                Button::new("refresh-nacos")
                    .ghost()
                    .icon(icons::icon_refresh())
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .into_any_element()
    }

    /// 鉴权配置区块：模块内维护身份 key / value 与令牌密钥，改动即落库。
    fn render_auth_group(&self, _cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .flex_shrink_0()
            .gap(px(SPACE_1))
            .child(caption("鉴权配置（写入部署目录 conf/application.properties）"))
            .child(auth_field("身份 Key", &self.auth_key_input))
            .child(auth_field("身份 Value", &self.auth_value_input))
            .child(auth_field("令牌密钥", &self.auth_secret_input))
            .into_any_element()
    }

    /// 实例列表：版本、服务 id、状态、目录与生命周期操作（DataTable）。
    fn render_instance_pane(&self, cx: &mut Context<Self>) -> AnyElement {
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
                // 还没选离线包时把「选择包」放到空态里，选好直接部署。
                let action = if self.picked_zip.is_some() {
                    Button::new("nacos-empty-deploy")
                        .primary()
                        .label("部署")
                        .disabled(self.pending.is_some())
                        .on_click(cx.listener(|this, _, window, cx| this.deploy(window, cx)))
                } else {
                    Button::new("nacos-empty-pick")
                        .primary()
                        .icon(icons::icon_folder())
                        .label("选择离线包")
                        .on_click(cx.listener(|this, _, _, cx| this.pick_zip(cx)))
                };
                this.child(
                    EmptyState::new("尚未部署 Nacos 实例")
                        .description("选择 nacos-server zip 包，填入鉴权配置后一键部署。")
                        .action(action)
                        .compact(),
                )
            })
            .when(self.busy, |this| this.child(TopProgress))
            .into_any_element()
    }

}

/// 鉴权输入行：固定宽度标签 + 标准输入框。
fn auth_field(name: &str, state: &Entity<InputState>) -> AnyElement {
    h_flex()
        .gap(px(SPACE_2))
        .items_center()
        .child(label(name).w(px(110.)))
        .child(div().flex_1().child(Input::new(state)))
        .into_any_element()
}
