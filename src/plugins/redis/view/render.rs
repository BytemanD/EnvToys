use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable, input::Input, table::DataTable, v_flex};
use gpui_kit::{AnyElement, div, px};

use crate::components::design::{
    EmptyState, ListSkeleton, SPACE_2, SPACE_3, TopProgress, panel_toolbar,
};
use crate::components::typography::{caption, muted};
use crate::components::{Panel, StatisticCard, icons};
use crate::plugins::redis::models::{RedisSource, ServiceStatus};

use super::*;

impl RedisPanel {
    pub(super) fn render_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let running = self
            .instances
            .iter()
            .filter(|i| i.status == ServiceStatus::Running)
            .count();
        Panel::new(
            "redis-panel",
            "Redis 管理",
            "双来源可选 · WinSW 服务托管 · 多版本 / 多端口并存",
        )
        .icon(icons::icon_redis_with_color().size(px(40.)))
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
        panel_toolbar("redis-toolbar", cx)
            .content(div().w(px(240.)).child(Input::new(&self.query)))
            .content(div().flex_1())
            .child(
                Button::new("redis-deploy")
                    .primary()
                    .icon(icons::icon_plus())
                    .label("部署 Redis")
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.open_deploy_dialog(window, cx))),
            )
            .child(
                Button::new("redis-refresh")
                    .ghost()
                    .icon(icons::icon_refresh())
                    .disabled(busy || self.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_current_force(cx))),
            )
            .into_any_element()
    }

    /// 如实标注两个来源的非官方属性与开发用途限制。
    fn render_notice(&self, _cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .flex_shrink_0()
            .gap(px(4.))
            .child(caption(format!("• 社区版：{}", RedisSource::Community.notice())))
            .child(caption(format!("• Memurai：{}", RedisSource::Memurai.notice())))
            .child(caption(
                "部署会写入 WinSW 服务配置并监听 127.0.0.1；多个实例须使用不同端口，注册服务需以管理员身份运行本应用。",
            ))
            .child(caption(format!(
                "当前默认端口 {} · 默认来源 {}",
                self.cfg.default_port,
                self.cfg.default_source.short_label()
            )))
            .into_any_element()
    }

    fn render_list_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.visible_instances(cx);
        let content: AnyElement = if self.busy && self.instances.is_empty() {
            div().py(px(SPACE_3)).child(ListSkeleton::new(4)).into_any_element()
        } else if rows.is_empty() {
            let empty = EmptyState::new(if self.instances.is_empty() {
                "尚未部署 Redis 实例"
            } else {
                "没有匹配的实例"
            })
            .description(if self.instances.is_empty() {
                "选择来源与版本，一键部署到本机并注册为服务。"
            } else {
                "调整上方过滤词后重试。"
            });
            let empty = if self.instances.is_empty() {
                empty.action(
                    Button::new("redis-empty-deploy")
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
