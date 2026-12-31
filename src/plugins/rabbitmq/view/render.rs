use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable, input::Input, table::DataTable, v_flex};
use gpui_kit::{AnyElement, div, px};

use crate::components::design::{
    EmptyState, ListSkeleton, SPACE_2, SPACE_3, TopProgress, panel_toolbar,
};
use crate::components::typography::{caption, muted};
use crate::components::{Panel, StatisticCard, icons};
use crate::plugins::rabbitmq::feed;
use crate::plugins::rabbitmq::models::{EPMD_PORT, ServiceStatus};

use super::*;

impl RabbitPanel {
    pub(super) fn render_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let running = self
            .instances
            .iter()
            .filter(|i| i.status == ServiceStatus::Running)
            .count();
        Panel::new(
            "rabbitmq-panel",
            "RabbitMQ 管理",
            "Erlang/OTP + 官方便携 zip · WinSW 直接托管 erl.exe · 多实例隔离",
        )
        .icon(icons::icon_rabbitmq_with_color().size(px(40.)))
        .stat(
            StatisticCard::new("实例", self.instances.len().to_string())
                .unit("个")
                .compact(),
        )
        .stat(
            StatisticCard::new("运行中", running.to_string())
                .unit("个")
                .compact(),
        )
        .toolbar(self.render_tool(cx))
        .content(
            v_flex()
                .flex_1()
                .min_h_0()
                .gap(px(SPACE_3))
                .child(self.render_notice(cx))
                .child(self.render_list_card(cx)),
        )
        .into_any_element()
    }

    fn render_tool(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.pending.is_some();
        panel_toolbar("rabbitmq-toolbar", cx)
            .content(div().w(px(240.)).child(Input::new(&self.query)))
            .content(div().flex_1())
            .child(
                Button::new("rabbitmq-deploy")
                    .primary()
                    .icon(icons::icon_plus())
                    .label("部署 RabbitMQ")
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.open_deploy_dialog(window, cx))),
            )
            .child(
                Button::new("rabbitmq-refresh")
                    .ghost()
                    .icon(icons::icon_refresh())
                    .disabled(busy || self.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_current_force(cx))),
            )
            .into_any_element()
    }

    /// 如实标注便携 zip + 本地开发用途与端口 / epmd 共享约束。
    fn render_notice(&self, _cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .flex_shrink_0()
            .gap(px(4.))
            .child(caption(format!(
                "• 非官方安装器：使用官方 GitHub Release 的 Erlang/OTP {} 与 RabbitMQ {} 便携 zip，仅用于本机开发测试。",
                feed::ERLANG_VERSION,
                feed::RABBITMQ_VERSION
            )))
            .child(caption(format!(
                "• 仅绑定 127.0.0.1；guest/guest 仅限 localhost；epmd 端口 {EPMD_PORT} 为全机共享，所有 Erlang 节点复用。"
            )))
            .child(caption(
                "• 管理 UI 预启用 rabbitmq_management；默认账号 guest/guest。多实例通过不同 AMQP 端口派生独立管理 / 分发 / CLI 端口。",
            ))
            .child(caption(format!("当前默认 AMQP 端口 {}", self.cfg.default_port)))
            .into_any_element()
    }

    fn render_list_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.visible_instances(cx);
        let content: AnyElement = if self.busy && self.instances.is_empty() {
            div().py(px(SPACE_3)).child(ListSkeleton::new(4)).into_any_element()
        } else if rows.is_empty() {
            let empty = EmptyState::new(if self.instances.is_empty() {
                "尚未部署 RabbitMQ 实例"
            } else {
                "没有匹配的实例"
            })
            .description(if self.instances.is_empty() {
                "准备共享 Erlang/OTP 运行时并部署便携版 RabbitMQ，一键注册为服务。"
            } else {
                "调整上方过滤词后重试。"
            });
            let empty = if self.instances.is_empty() {
                empty.action(
                    Button::new("rabbitmq-empty-deploy")
                        .primary()
                        .icon(icons::icon_plus())
                        .label("部署实例")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_deploy_dialog(window, cx)
                        })),
                )
            } else {
                empty
            };
            empty.compact().into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .child(DataTable::new(&self.table_state).stripe(true).bordered(true))
                .when(self.busy, |this| this.child(TopProgress))
                .into_any_element()
        };

        v_flex()
            .flex_1()
            .min_h_0()
            .gap(px(SPACE_2))
            .child(muted(format!("共 {} 个实例", rows.len())))
            .child(content)
            .into_any_element()
    }
}
